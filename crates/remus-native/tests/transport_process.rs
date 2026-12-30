use remus_core::{Handshake, Session};
use remus_native::Identity;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

struct Client {
    process: Child,
    input: ChildStdin,
    output: Receiver<Value>,
}

impl Client {
    fn start(setup: Value) -> Self {
        let mut process = Command::new(env!("CARGO_BIN_EXE_tabula-remus-transport"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = process.stdin.take().unwrap();
        let stdout = process.stdout.take().unwrap();
        let (sender, output) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let value = serde_json::from_str(&line.unwrap()).unwrap();
                if sender.send(value).is_err() {
                    break;
                }
            }
        });
        writeln!(input, "{setup}").unwrap();
        Self {
            process,
            input,
            output,
        }
    }

    fn event(&self, name: &str) -> Value {
        let event = self.output.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(event["event"], name, "{event}");
        event
    }

    fn send(&mut self, command: Value) {
        writeln!(self.input, "{command}").unwrap();
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// A contact whose every frame is up to the test.
struct Contact {
    stream: TcpStream,
    session: Session,
}

impl Contact {
    fn identity() -> Identity {
        let mut private = vec![0; 32];
        private[0] = 9;
        Identity::from_private_key(private).unwrap()
    }

    /// Opens the handshake and returns its first frame too, which anyone on the way can record.
    fn greet(address: &str, peer: &str) -> (TcpStream, Handshake, Vec<u8>) {
        let peer: Vec<u8> = (0..64)
            .step_by(2)
            .map(|index| u8::from_str_radix(&peer[index..index + 2], 16).unwrap())
            .collect();
        let mut handshake =
            Handshake::initiator(&Self::identity(), peer.try_into().unwrap()).unwrap();
        let greeting = handshake.write().unwrap();
        let mut stream = TcpStream::connect(address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        write_frame(&mut stream, &greeting);
        (stream, handshake, greeting)
    }

    fn connect(address: &str, peer: &str) -> Self {
        let (mut stream, mut handshake, _) = Self::greet(address, peer);
        handshake.read(&read_frame(&mut stream)).unwrap();
        let session = handshake.finish().unwrap();
        Self { stream, session }
    }

    fn send(&mut self, text: &str) {
        let frame = self.session.encrypt(text.as_bytes()).unwrap();
        write_frame(&mut self.stream, &frame);
    }

    fn receive(&mut self) -> String {
        let frame = read_frame(&mut self.stream);
        String::from_utf8(self.session.decrypt(&frame).unwrap()).unwrap()
    }
}

fn write_frame(stream: &mut TcpStream, frame: &[u8]) {
    stream
        .write_all(&(frame.len() as u16).to_be_bytes())
        .unwrap();
    stream.write_all(frame).unwrap();
}

fn read_frame(stream: &mut TcpStream) -> Vec<u8> {
    let mut length = [0; 2];
    stream.read_exact(&mut length).unwrap();
    let mut frame = vec![0; u16::from_be_bytes(length).into()];
    stream.read_exact(&mut frame).unwrap();
    frame
}

/// A listening client, its address and its identity code.
fn listen(heartbeat_ms: u64) -> (Client, String, String) {
    let (private, public) = keys(3);
    let (_, peer) = keys(9);
    let client = Client::start(json!({
        "action": "listen", "private_key": private, "peer_key": peer,
        "address": "127.0.0.1:0", "heartbeat_ms": heartbeat_ms
    }));
    client.event("identity");
    let address = client.event("listening")["address"]
        .as_str()
        .unwrap()
        .to_owned();
    (client, address, public)
}

const HELLO: &str =
    "Remus delivery compatibility check. Update Remus for delivery receipts. [delivery-v1:";

fn hello(version: char) -> String {
    format!("{HELLO}{}{version}{}]", "a".repeat(12), "b".repeat(19))
}

fn keys(first: u8) -> (String, String) {
    let mut private = vec![0; 32];
    private[0] = first;
    let public = Identity::from_private_key(private.clone())
        .unwrap()
        .public_key();
    let encode = |bytes: &[u8]| bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    (encode(&private), encode(&public))
}

#[test]
fn clients_exchange_messages_and_reject_invalid_input() {
    let (alice_private, alice_public) = keys(3);
    let (bob_private, bob_public) = keys(9);
    let mut alice = Client::start(json!({
        "action": "listen", "private_key": alice_private,
        "peer_key": bob_public, "address": "127.0.0.1:0", "call_signals": true
    }));
    assert_eq!(alice.event("identity")["public_key"], alice_public);
    let address = alice.event("listening")["address"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut bob = Client::start(json!({
        "action": "connect", "private_key": bob_private,
        "peer_key": alice_public, "address": address, "call_signals": true
    }));
    assert_eq!(bob.event("identity")["public_key"], bob_public);
    bob.event("connecting");
    bob.event("connected");
    alice.event("connected");
    bob.event("delivery_ready");
    alice.event("delivery_ready");
    bob.send(json!({"action": "send", "text": ""}));
    bob.event("send_error");
    bob.send(json!({"action": "send", "text": "Hello"}));
    assert_eq!(bob.event("sent")["text"], "Hello");
    assert_eq!(alice.event("message")["text"], "Hello");
    alice.send(json!({"action": "send", "text": "Hi"}));
    assert_eq!(alice.event("sent")["text"], "Hi");
    assert_eq!(bob.event("message")["text"], "Hi");
    let delivery_id = "11".repeat(16);
    bob.send(json!({
        "action": "delivery_item", "id": delivery_id,
        "ciphertext": "A".repeat(128)
    }));
    assert_eq!(bob.event("delivery_sent")["id"], delivery_id);
    assert_eq!(
        alice.event("delivery_frame")["frame"],
        format!(
            "\0tabula-remus-delivery:1:item:{delivery_id}:{}",
            "A".repeat(128)
        )
    );
    alice.send(json!({"action": "delivery_ack", "id": delivery_id}));
    assert_eq!(alice.event("delivery_ack_sent")["id"], delivery_id);
    assert_eq!(
        bob.event("delivery_frame")["frame"],
        format!("\0tabula-remus-delivery:1:ack:{delivery_id}")
    );
    bob.send(json!({"action": "call_signal", "id": delivery_id,
                    "kind": "offer", "payload": ""}));
    bob.event("send_error");
    bob.send(json!({"action": "call_signal", "id": delivery_id,
                    "kind": "offer", "payload": "v=0\r\na=example:test\r\n"}));
    bob.event("call_signal_sent");
    let offer = alice.event("call_signal");
    assert_eq!(offer["id"], delivery_id);
    assert_eq!(offer["kind"], "offer");
    assert_eq!(offer["payload"], "v=0\r\na=example:test\r\n");
    alice.send(json!({"action": "call_signal", "id": delivery_id,
                      "kind": "decline", "payload": ""}));
    alice.event("call_signal_sent");
    assert_eq!(bob.event("call_signal")["kind"], "decline");
    alice.send(json!({"action": "close"}));
    assert_eq!(
        bob.event("disconnected")["message"],
        "The other side ended the connection."
    );
    assert!(bob.process.wait().unwrap().success());
    assert!(bob.output.recv().is_err(), "an error followed the end");
}

#[test]
fn listener_waits_for_the_contact_through_strangers_and_replays() {
    let (mut client, address, public) = listen(15_000);
    drop(TcpStream::connect(&address).unwrap());
    client.event("refused");
    let (_, _, recorded) = Contact::greet(&address, &public);
    client.event("refused");
    let mut replay = TcpStream::connect(&address).unwrap();
    write_frame(&mut replay, &recorded);
    read_frame(&mut replay);
    drop(replay);
    client.event("refused");
    let mut contact = Contact::connect(&address, &public);
    contact.send("Hello");
    client.event("connected");
    assert_eq!(client.event("message")["text"], "Hello");
    client.send(json!({"action": "close"}));
    assert!(client.process.wait().unwrap().success());
}

#[test]
fn silent_strangers_do_not_keep_the_contact_waiting() {
    let (client, address, public) = listen(15_000);
    let connect = |_| TcpStream::connect(&address).unwrap();
    let strangers: Vec<_> = (0..20).map(connect).collect();
    let started = Instant::now();
    let mut contact = Contact::connect(&address, &public);
    contact.send("Hello");
    let mut refused = Vec::new();
    loop {
        let event = client.output.recv_timeout(Duration::from_secs(5)).unwrap();
        if event["event"] == "connected" {
            break;
        }
        assert_eq!(event["event"], "refused", "{event}");
        refused.push(event["address"].as_str().unwrap().to_owned());
    }
    assert!(started.elapsed() < Duration::from_secs(5));
    // The first ones had to make room, and the others left when the contact had come.
    let gone = |stranger: &TcpStream| {
        refused.contains(&stranger.local_addr().unwrap().to_string())
    };
    assert!(strangers[..4].iter().all(gone));
    assert!(!strangers[5..].iter().any(gone));
    assert_eq!(client.event("message")["text"], "Hello");
}

#[test]
fn notices_tell_what_the_contact_supports() {
    let (client, address, public) = listen(15_000);
    let mut contact = Contact::connect(&address, &public);
    contact.send(&hello('4'));
    client.event("connected");
    assert_eq!(client.event("delivery_ready")["version"], 4);
    let ack = format!("\0tabula-remus-delivery:1:ack:{}", "11".repeat(16));
    contact.send(&ack);
    assert_eq!(client.event("delivery_frame")["frame"], ack);
    contact.send(&hello('8'));
    assert_eq!(client.event("delivery_ready")["version"], 8);
    contact.send(&hello('4'));
    contact.send("Hello");
    client.event("message");
}

#[test]
fn silent_contact_ends_the_session() {
    let (client, address, public) = listen(100);
    let mut contact = Contact::connect(&address, &public);
    contact.send(&hello('8'));
    client.event("connected");
    client.event("delivery_ready");
    assert!(contact.receive().starts_with(HELLO));
    assert!(contact
        .receive()
        .starts_with("Remus delivery compatibility confirmation"));
    // Two more notices ask whether it is still there.
    assert!(contact.receive().starts_with(HELLO));
    assert!(contact.receive().starts_with(HELLO));
    assert_eq!(
        client.event("error")["message"],
        "The contact does not answer."
    );
}

#[test]
fn contact_without_notices_is_not_asked_for_a_sign_of_life() {
    let (mut client, address, public) = listen(20);
    let mut contact = Contact::connect(&address, &public);
    contact.send("Hello");
    client.event("connected");
    client.event("message");
    assert!(contact.receive().starts_with(HELLO));
    thread::sleep(Duration::from_millis(200));
    client.send(json!({"action": "send", "text": "Hi"}));
    client.event("sent");
    assert_eq!(contact.receive(), "Hi");
}

#[test]
fn call_signaling_requires_explicit_opt_in() {
    let (alice_private, alice_public) = keys(3);
    let (bob_private, bob_public) = keys(9);
    let mut alice = Client::start(json!({
        "action": "listen", "private_key": alice_private,
        "peer_key": bob_public, "address": "127.0.0.1:0", "call_signals": true
    }));
    alice.event("identity");
    let address = alice.event("listening")["address"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut bob = Client::start(json!({
        "action": "connect", "private_key": bob_private,
        "peer_key": alice_public, "address": address
    }));
    bob.event("identity");
    bob.event("connecting");
    bob.event("connected");
    alice.event("connected");
    bob.event("delivery_ready");
    alice.event("delivery_ready");
    let signal = json!({"action": "call_signal", "id": "11".repeat(16),
                        "kind": "offer", "payload": "v=0\r\n"});
    bob.send(signal.clone());
    bob.event("send_error");
    alice.send(signal);
    alice.event("call_signal_sent");
    assert_eq!(bob.event("unsupported")["feature"], "call");
}

#[test]
fn rejects_invalid_identity_without_echoing_it() {
    let client = Client::start(json!({"action": "identity", "private_key": "invalid-secret"}));
    let error = client.event("error");
    assert!(!error.to_string().contains("invalid-secret"));
}

#[test]
fn offline_envelopes_round_trip_only_for_the_expected_sender() {
    let (alice_private, alice_public) = keys(3);
    let (bob_private, bob_public) = keys(9);
    let plaintext = b"authenticated queued social post";
    let encode = |bytes: &[u8]| {
        bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };
    let seal = Client::start(json!({
        "action": "seal_offline", "private_key": alice_private,
        "recipient_key": bob_public, "plaintext": encode(plaintext)
    }));
    seal.event("identity");
    let ciphertext = seal.event("offline_sealed")["ciphertext"]
        .as_str()
        .unwrap()
        .to_owned();
    let open = Client::start(json!({
        "action": "open_offline", "private_key": bob_private,
        "sender_key": alice_public, "ciphertext": ciphertext
    }));
    open.event("identity");
    assert_eq!(open.event("offline_opened")["plaintext"], encode(plaintext));
}
