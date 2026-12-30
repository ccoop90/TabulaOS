use remus_native::{relay, Identity, Role};
use std::io::{self, Read, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::thread;

struct TlsClient {
    child: Child,
    input: ChildStdin,
    output: ChildStdout,
}

impl TlsClient {
    fn connect(port: &str, ca_file: &str) -> Self {
        let mut child = Command::new("openssl")
            .args([
                "s_client",
                "-quiet",
                "-verify_return_error",
                "-verify_hostname",
                "localhost",
                "-servername",
                "localhost",
                "-CAfile",
                ca_file,
                "-connect",
                &format!("127.0.0.1:{port}"),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = child.stdout.take().unwrap();
        Self {
            child,
            input,
            output,
        }
    }
}

impl Read for TlsClient {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.output.read(buf)
    }
}

impl Write for TlsClient {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.input.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.input.flush()
    }
}

impl Drop for TlsClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn identity(seed: u8) -> Identity {
    let mut private = vec![0; 32];
    private[0] = seed;
    Identity::from_private_key(private).unwrap()
}

#[test]
#[ignore = "requires an isolated local Java relay and its test CA certificate"]
fn pairs_with_java_relay_over_verified_tls() {
    let port = std::env::var("REMUS_TEST_RELAY_PORT").unwrap();
    let port_number: u16 = port.parse().unwrap();
    assert_ne!(port_number, 0);
    let ca_file = std::env::var("REMUS_TEST_RELAY_CA").unwrap();
    let alice = identity(3);
    let bob = identity(9);
    let alice_key = alice.public_key();
    let bob_key = bob.public_key();
    let other_port = port.clone();
    let other_ca = ca_file.clone();
    let worker = thread::spawn(move || {
        let mut stream = TlsClient::connect(&other_port, &other_ca);
        let (role, credentials) = relay::pair(&mut stream, &bob, alice_key).unwrap();
        assert_eq!(
            role,
            if bob_key < alice_key {
                Role::Initiator
            } else {
                Role::Responder
            }
        );
        assert!(!credentials.username.is_empty());
        assert!(!credentials.password.is_empty());
        let mut message = [0; 4];
        stream.read_exact(&mut message).unwrap();
        assert_eq!(&message, b"ping");
        stream.write_all(b"pong").unwrap();
        stream.flush().unwrap();
        // Dropping the client too early could lose the answer.
        assert_eq!(stream.read(&mut message).unwrap(), 0);
    });
    let mut stream = TlsClient::connect(&port, &ca_file);
    let (role, credentials) = relay::pair(&mut stream, &alice, bob_key).unwrap();
    assert_eq!(
        role,
        if alice_key < bob_key {
            Role::Initiator
        } else {
            Role::Responder
        }
    );
    assert!(!credentials.username.is_empty());
    assert!(!credentials.password.is_empty());
    stream.write_all(b"ping").unwrap();
    stream.flush().unwrap();
    let mut response = [0; 4];
    stream.read_exact(&mut response).unwrap();
    assert_eq!(&response, b"pong");
    drop(stream);
    worker.join().unwrap();
}
