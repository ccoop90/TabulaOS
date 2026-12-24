//! Native TCP transport for the experimental Remus session protocol.
//!
//! Voice media and call management are not implemented here.

pub mod relay;

pub use remus_core::Identity;
use remus_core::{Handshake, Session};
use std::fs::File;
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MAX_MESSAGE: usize = 4096;
const MAX_DELIVERY_FRAME: usize = 24_576;
const MAX_CALL_FRAME: usize = 16_384;
const MAX_FRAME: usize = u16::MAX as usize;
const CALL_PREFIX: &str = "\0tabula-remus-call:1:";
const DELIVERY_PREFIX: &str = "\0tabula-remus-delivery:1:";
const SOCIAL_PREFIX: &str = "\0tabula-remus-social:1:";
const HELLO: &str =
    "Remus delivery compatibility check. Update Remus for delivery receipts. [delivery-v1:";
const READY: &str = "Remus delivery compatibility confirmation [delivery-v1:";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Role {
    Initiator,
    Responder,
}

#[derive(Debug, Eq, PartialEq)]
pub enum Incoming {
    Message(String),
    CompatibilityNotice,
    CompatibilityHello {
        challenge: String,
    },
    CallSignal {
        id: String,
        kind: String,
        payload: String,
    },
    UnsupportedDelivery,
    DeliveryFrame(String),
    Social {
        timestamp: u64,
        text: String,
    },
}

pub struct Sender {
    stream: TransportStream,
    session: Arc<Mutex<Session>>,
}

pub struct Receiver {
    stream: TransportStream,
    session: Arc<Mutex<Session>>,
}

/// Establish an authenticated session with a previously verified peer key.
///
/// The returned sender and receiver can be used from separate threads. Any
/// transport or session failure shuts down both directions.
pub fn establish(
    stream: TcpStream,
    identity: &Identity,
    peer: [u8; 32],
    role: Role,
    timeout: Duration,
) -> io::Result<(Sender, Receiver)> {
    establish_stream(TransportStream::Tcp(stream), identity, peer, role, timeout)
}

/// Establish a session over a local stream connected to a verified TLS bridge.
pub fn establish_local(
    stream: UnixStream,
    identity: &Identity,
    peer: [u8; 32],
    role: Role,
    timeout: Duration,
) -> io::Result<(Sender, Receiver)> {
    establish_stream(
        TransportStream::Local(stream),
        identity,
        peer,
        role,
        timeout,
    )
}

enum TransportStream {
    Tcp(TcpStream),
    Local(UnixStream),
}

impl TransportStream {
    fn try_clone(&self) -> io::Result<Self> {
        match self {
            Self::Tcp(stream) => Ok(Self::Tcp(stream.try_clone()?)),
            Self::Local(stream) => Ok(Self::Local(stream.try_clone()?)),
        }
    }

    fn shutdown(&self, how: Shutdown) -> io::Result<()> {
        match self {
            Self::Tcp(stream) => stream.shutdown(how),
            Self::Local(stream) => stream.shutdown(how),
        }
    }

    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        match self {
            Self::Tcp(stream) => stream.set_read_timeout(timeout),
            Self::Local(stream) => stream.set_read_timeout(timeout),
        }
    }

    fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        match self {
            Self::Tcp(stream) => stream.set_write_timeout(timeout),
            Self::Local(stream) => stream.set_write_timeout(timeout),
        }
    }
}

impl Read for TransportStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(stream) => stream.read(buf),
            Self::Local(stream) => stream.read(buf),
        }
    }
}

impl Write for TransportStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(stream) => stream.write(buf),
            Self::Local(stream) => stream.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Tcp(stream) => stream.flush(),
            Self::Local(stream) => stream.flush(),
        }
    }
}

fn establish_stream(
    mut stream: TransportStream,
    identity: &Identity,
    peer: [u8; 32],
    role: Role,
    timeout: Duration,
) -> io::Result<(Sender, Receiver)> {
    if timeout.is_zero() {
        return Err(invalid("Handshake timeout must be nonzero"));
    }
    let deadline = Instant::now()
        .checked_add(timeout)
        .ok_or_else(|| invalid("Handshake timeout is too large"))?;
    (|| {
        let mut handshake = match role {
            Role::Initiator => Handshake::initiator(identity, peer),
            Role::Responder => Handshake::responder(identity, peer),
        }
        .map_err(protocol_error)?;
        match role {
            Role::Initiator => {
                write_handshake_frame(
                    &mut stream,
                    &handshake.write().map_err(protocol_error)?,
                    deadline,
                )?;
                handshake
                    .read(&read_handshake_frame(&mut stream, deadline)?)
                    .map_err(protocol_error)?;
            }
            Role::Responder => {
                handshake
                    .read(&read_handshake_frame(&mut stream, deadline)?)
                    .map_err(protocol_error)?;
                write_handshake_frame(
                    &mut stream,
                    &handshake.write().map_err(protocol_error)?,
                    deadline,
                )?;
            }
        }
        let session = Arc::new(Mutex::new(handshake.finish().map_err(protocol_error)?));
        stream.set_read_timeout(None)?;
        stream.set_write_timeout(None)?;
        Ok((
            Sender {
                stream: stream.try_clone()?,
                session: Arc::clone(&session),
            },
            Receiver { stream, session },
        ))
    })()
}

impl Sender {
    pub fn send(&mut self, message: &str) -> io::Result<()> {
        if message.is_empty() || message.len() > MAX_MESSAGE || reserved(message) {
            return Err(invalid(
                "Message must be 1 to 4096 bytes and not a reserved protocol frame",
            ));
        }
        self.send_frame(message)
    }

    pub fn send_social(&mut self, timestamp: u64, text: &str) -> io::Result<()> {
        if timestamp == 0 || text.is_empty() {
            return Err(invalid(
                "Social posts require a timestamp and nonempty text",
            ));
        }
        let frame = format!("{SOCIAL_PREFIX}{timestamp}:{text}");
        if frame.len() > MAX_MESSAGE {
            return Err(invalid("Social post exceeds 4096 bytes"));
        }
        self.send_frame(&frame)
    }

    pub fn send_delivery_item(&mut self, id: &str, ciphertext: &str) -> io::Result<()> {
        let frame = format!("{DELIVERY_PREFIX}item:{id}:{ciphertext}");
        if !valid_delivery_frame(&frame) {
            return Err(invalid("Invalid social delivery frame"));
        }
        self.send_frame(&frame)
    }

    pub fn send_delivery_ack(&mut self, id: &str) -> io::Result<()> {
        let frame = format!("{DELIVERY_PREFIX}ack:{id}");
        if !valid_delivery_frame(&frame) {
            return Err(invalid("Invalid social delivery acknowledgement"));
        }
        self.send_frame(&frame)
    }

    pub fn send_call_signal(&mut self, id: &str, kind: &str, payload: &str) -> io::Result<()> {
        let frame = format!("{CALL_PREFIX}{id}:{kind}:{payload}");
        if parse_call_signal(&frame).is_none() {
            return Err(invalid("Invalid call signal"));
        }
        self.send_frame(&frame)
    }

    pub fn advertise_social(&mut self) -> io::Result<()> {
        let challenge = social_challenge()?;
        self.send_frame(&format!("{HELLO}{challenge}]"))
    }

    pub fn confirm_compatibility(&mut self, challenge: &str) -> io::Result<()> {
        if !valid_challenge(challenge) {
            return Err(invalid("Invalid compatibility challenge"));
        }
        self.send_frame(&format!("{READY}{challenge}]"))
    }

    fn send_frame(&mut self, message: &str) -> io::Result<()> {
        let result = (|| {
            let ciphertext = self
                .session
                .lock()
                .map_err(|_| invalid("Session lock poisoned"))?
                .encrypt(message.as_bytes())
                .map_err(protocol_error)?;
            write_frame(&mut self.stream, &ciphertext)
        })();
        if result.is_err() {
            let _ = self.stream.shutdown(Shutdown::Both);
        }
        result
    }

    pub fn close(&self) -> io::Result<()> {
        self.stream.shutdown(Shutdown::Both)
    }
}

impl Receiver {
    pub fn receive(&mut self) -> io::Result<Incoming> {
        let result = (|| {
            let frame = read_frame(&mut self.stream)?;
            let plaintext = self
                .session
                .lock()
                .map_err(|_| invalid("Session lock poisoned"))?
                .decrypt(&frame)
                .map_err(protocol_error)?;
            let text =
                String::from_utf8(plaintext).map_err(|_| invalid("Peer sent invalid UTF-8"))?;
            if let Some(challenge) = notice_id(&text, HELLO) {
                Ok(Incoming::CompatibilityHello {
                    challenge: challenge.to_owned(),
                })
            } else if notice(&text, READY) {
                Ok(Incoming::CompatibilityNotice)
            } else if text.starts_with(CALL_PREFIX) {
                let (id, kind, payload) = parse_call_signal(&text)
                    .ok_or_else(|| invalid("Peer sent an invalid call signal"))?;
                Ok(Incoming::CallSignal {
                    id: id.to_owned(),
                    kind: kind.to_owned(),
                    payload: payload.to_owned(),
                })
            } else if text.starts_with(DELIVERY_PREFIX) {
                if valid_delivery_frame(&text) {
                    Ok(Incoming::DeliveryFrame(text))
                } else {
                    Err(invalid("Peer sent an invalid delivery frame"))
                }
            } else if let Some((timestamp, post)) = social_post(&text) {
                Ok(Incoming::Social {
                    timestamp,
                    text: post,
                })
            } else if text.starts_with(SOCIAL_PREFIX) {
                Err(invalid("Peer sent an invalid social post"))
            } else if text.is_empty() || text.len() > MAX_MESSAGE {
                Err(invalid("Peer sent an invalid message"))
            } else {
                Ok(Incoming::Message(text))
            }
        })();
        if result.is_err() {
            let _ = self.stream.shutdown(Shutdown::Both);
        }
        result
    }
}

fn notice(text: &str, prefix: &str) -> bool {
    notice_id(text, prefix).is_some()
}

fn notice_id<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let id = text.strip_prefix(prefix)?.strip_suffix(']')?;
    valid_challenge(id).then_some(id)
}

fn valid_challenge(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn social_challenge() -> io::Result<String> {
    let mut bytes = [0; 16];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    bytes[6] = (bytes[6] & 0x0f) | 0x90;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn reserved(text: &str) -> bool {
    text.starts_with(CALL_PREFIX)
        || text.starts_with(DELIVERY_PREFIX)
        || text.starts_with(SOCIAL_PREFIX)
        || notice(text, HELLO)
        || notice(text, READY)
}

fn valid_delivery_frame(text: &str) -> bool {
    if text.len() > MAX_DELIVERY_FRAME {
        return false;
    }
    let Some(frame) = text.strip_prefix(DELIVERY_PREFIX) else {
        return false;
    };
    if let Some(id) = frame.strip_prefix("ack:") {
        return valid_delivery_id(id);
    }
    let Some(item) = frame.strip_prefix("item:") else {
        return false;
    };
    let Some((id, ciphertext)) = item.split_once(':') else {
        return false;
    };
    valid_delivery_id(id) && valid_base64(ciphertext)
}

fn valid_delivery_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn parse_call_signal(text: &str) -> Option<(&str, &str, &str)> {
    if text.len() > MAX_CALL_FRAME {
        return None;
    }
    let mut parts = text.strip_prefix(CALL_PREFIX)?.splitn(3, ':');
    let id = parts.next()?;
    let kind = parts.next()?;
    let payload = parts.next()?;
    if !valid_delivery_id(id)
        || payload.contains('\0')
        || match kind {
            "offer" | "answer" => payload.is_empty(),
            "decline" | "hangup" => !payload.is_empty(),
            _ => true,
        }
    {
        return None;
    }
    Some((id, kind, payload))
}

fn valid_base64(value: &str) -> bool {
    if value.len() < 128 || value.len() > 22_000 || value.len() % 4 != 0 {
        return false;
    }
    let padding = value.bytes().rev().take_while(|byte| *byte == b'=').count();
    if padding > 2 {
        return false;
    }
    let body = &value.as_bytes()[..value.len() - padding];
    if !body
        .iter()
        .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'+' || *byte == b'/')
    {
        return false;
    }
    match padding {
        0 => body.len() % 4 == 0,
        1 => body.len() % 4 == 3,
        2 => body.len() % 4 == 2,
        _ => false,
    }
}

fn social_post(text: &str) -> Option<(u64, String)> {
    let post = text.strip_prefix(SOCIAL_PREFIX)?;
    let (timestamp, body) = post.split_once(':')?;
    let timestamp = timestamp.parse::<u64>().ok()?;
    if timestamp == 0 || body.is_empty() || body.len() > MAX_MESSAGE {
        return None;
    }
    Some((timestamp, body.to_owned()))
}

fn write_frame(stream: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
    if bytes.is_empty() || bytes.len() > MAX_FRAME {
        return Err(invalid("Invalid frame length"));
    }
    stream.write_all(&(bytes.len() as u16).to_be_bytes())?;
    stream.write_all(bytes)?;
    stream.flush()
}

fn remaining(deadline: Instant) -> io::Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|duration| !duration.is_zero())
        .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "Handshake timed out"))
}

fn write_handshake_frame(
    stream: &mut TransportStream,
    bytes: &[u8],
    deadline: Instant,
) -> io::Result<()> {
    if bytes.is_empty() || bytes.len() > MAX_FRAME {
        return Err(invalid("Invalid frame length"));
    }
    let mut frame = Vec::with_capacity(2 + bytes.len());
    frame.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
    frame.extend_from_slice(bytes);
    let mut written = 0;
    while written < frame.len() {
        stream.set_write_timeout(Some(remaining(deadline)?))?;
        match stream.write(&frame[written..]) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "Handshake write failed",
                ))
            }
            Ok(count) => written += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn read_handshake_frame(stream: &mut TransportStream, deadline: Instant) -> io::Result<Vec<u8>> {
    fn read_until(
        stream: &mut TransportStream,
        mut buffer: &mut [u8],
        deadline: Instant,
    ) -> io::Result<()> {
        while !buffer.is_empty() {
            stream.set_read_timeout(Some(remaining(deadline)?))?;
            match stream.read(buffer) {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "Handshake ended early",
                    ))
                }
                Ok(count) => buffer = &mut buffer[count..],
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    let mut length = [0; 2];
    read_until(stream, &mut length, deadline)?;
    let length = u16::from_be_bytes(length) as usize;
    if length == 0 {
        return Err(invalid("Invalid frame length"));
    }
    let mut bytes = vec![0; length];
    read_until(stream, &mut bytes, deadline)?;
    Ok(bytes)
}

fn read_frame(stream: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut length = [0; 2];
    stream.read_exact(&mut length)?;
    let length = u16::from_be_bytes(length) as usize;
    if length == 0 {
        return Err(invalid("Invalid frame length"));
    }
    let mut bytes = vec![0; length];
    stream.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn protocol_error(error: remus_core::Error) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn handshake_timeout_covers_the_entire_frame() {
        let identity = Identity::generate().unwrap();
        let peer = Identity::generate().unwrap().public_key();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let remote = thread::spawn(move || {
            let mut socket = TcpStream::connect(address).unwrap();
            for byte in [0, 100].into_iter().chain([1; 20]) {
                if socket.write_all(&[byte]).is_err() {
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
        });
        let (socket, _) = listener.accept().unwrap();
        let started = Instant::now();
        let result = establish(
            socket,
            &identity,
            peer,
            Role::Responder,
            Duration::from_millis(120),
        );
        match result {
            Err(error) => assert!(
                matches!(
                    error.kind(),
                    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                ),
                "unexpected handshake failure: {error}"
            ),
            Ok(_) => panic!("trickled handshake unexpectedly succeeded"),
        }
        assert!(started.elapsed() < Duration::from_millis(700));
        remote.join().unwrap();
    }

    #[test]
    fn authenticated_peers_exchange_messages_both_ways() {
        let first = Identity::generate().unwrap();
        let second = Identity::generate().unwrap();
        let first_key = first.public_key();
        let second_key = second.public_key();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let remote = thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            let (mut send, mut receive) = establish(
                socket,
                &second,
                first_key,
                Role::Responder,
                Duration::from_secs(5),
            )
            .unwrap();
            assert_eq!(
                receive.receive().unwrap(),
                Incoming::Message("Hello".into())
            );
            send.send("Hi").unwrap();
        });
        let socket = TcpStream::connect(address).unwrap();
        let (mut send, mut receive) = establish(
            socket,
            &first,
            second_key,
            Role::Initiator,
            Duration::from_secs(5),
        )
        .unwrap();
        send.send("Hello").unwrap();
        assert_eq!(receive.receive().unwrap(), Incoming::Message("Hi".into()));
        remote.join().unwrap();
    }

    #[test]
    fn rejected_message_does_not_close_the_session() {
        let first = Identity::generate().unwrap();
        let second = Identity::generate().unwrap();
        let first_key = first.public_key();
        let second_key = second.public_key();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let remote = thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            let (_, mut receive) = establish(
                socket,
                &second,
                first_key,
                Role::Responder,
                Duration::from_secs(5),
            )
            .unwrap();
            assert_eq!(
                receive.receive().unwrap(),
                Incoming::Message("valid".into())
            );
        });
        let (mut send, _) = establish(
            TcpStream::connect(address).unwrap(),
            &first,
            second_key,
            Role::Initiator,
            Duration::from_secs(5),
        )
        .unwrap();
        assert!(send.send("").is_err());
        assert!(send.send(&"é".repeat(2049)).is_err());
        assert!(send.send(CALL_PREFIX).is_err());
        assert!(send.send(DELIVERY_PREFIX).is_err());
        send.send("valid").unwrap();
        remote.join().unwrap();
    }

    #[test]
    fn call_signals_validate_payload_and_limits() {
        let id = "a".repeat(32);
        assert!(parse_call_signal(&format!("{CALL_PREFIX}{id}:offer:v=0\r\n")).is_some());
        assert!(parse_call_signal(&format!("{CALL_PREFIX}{id}:hangup:")).is_some());
        assert!(parse_call_signal(&format!("{CALL_PREFIX}{id}:offer:")).is_none());
        assert!(parse_call_signal(&format!("{CALL_PREFIX}{id}:hangup:data")).is_none());
        assert!(parse_call_signal(&format!("{CALL_PREFIX}{id}:unknown:data")).is_none());
        assert!(parse_call_signal(&format!("{CALL_PREFIX}{id}:answer:a\0b")).is_none());
        assert!(parse_call_signal(&format!(
            "{CALL_PREFIX}{id}:offer:{}",
            "a".repeat(MAX_CALL_FRAME)
        ))
        .is_none());
    }

    #[test]
    fn notices_require_exact_format() {
        let valid = format!("{HELLO}{}]", "a".repeat(32));
        assert!(notice(&valid, HELLO));
        assert!(reserved(&valid));
        assert_eq!(
            notice_id(&valid, HELLO),
            Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        );
        assert!(!notice(&format!("{HELLO}{}]", "A".repeat(32)), HELLO));
        assert!(!notice(&format!("{HELLO}{}]", "a".repeat(31)), HELLO));
        assert!(!notice(&format!("{HELLO}{}]x", "a".repeat(32)), HELLO));
    }

    #[test]
    fn social_capability_notice_is_answered_with_its_challenge() {
        let first = Identity::generate().unwrap();
        let second = Identity::generate().unwrap();
        let first_key = first.public_key();
        let second_key = second.public_key();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let remote = thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            let (mut send, mut receive) = establish(
                socket,
                &second,
                first_key,
                Role::Responder,
                Duration::from_secs(5),
            )
            .unwrap();
            let Incoming::CompatibilityHello { challenge } = receive.receive().unwrap() else {
                panic!("expected social capability notice");
            };
            assert_eq!(challenge.as_bytes()[12], b'9');
            send.confirm_compatibility(&challenge).unwrap();
        });
        let (mut send, mut receive) = establish(
            TcpStream::connect(address).unwrap(),
            &first,
            second_key,
            Role::Initiator,
            Duration::from_secs(5),
        )
        .unwrap();
        send.advertise_social().unwrap();
        assert_eq!(receive.receive().unwrap(), Incoming::CompatibilityNotice);
        remote.join().unwrap();
    }

    #[test]
    fn authenticated_peers_exchange_social_posts() {
        let first = Identity::generate().unwrap();
        let second = Identity::generate().unwrap();
        let first_key = first.public_key();
        let second_key = second.public_key();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let remote = thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            let (mut send, mut receive) = establish(
                socket,
                &second,
                first_key,
                Role::Responder,
                Duration::from_secs(5),
            )
            .unwrap();
            assert_eq!(
                receive.receive().unwrap(),
                Incoming::Social {
                    timestamp: 1_800_000_000_000,
                    text: "Hello contacts".into(),
                }
            );
            send.send_social(1_800_000_000_001, "Hello back").unwrap();
        });
        let (mut send, mut receive) = establish(
            TcpStream::connect(address).unwrap(),
            &first,
            second_key,
            Role::Initiator,
            Duration::from_secs(5),
        )
        .unwrap();
        send.send_social(1_800_000_000_000, "Hello contacts")
            .unwrap();
        assert_eq!(
            receive.receive().unwrap(),
            Incoming::Social {
                timestamp: 1_800_000_000_001,
                text: "Hello back".into(),
            }
        );
        assert!(send.send_social(0, "invalid").is_err());
        assert!(send.send_social(1, &"x".repeat(MAX_MESSAGE)).is_err());
        remote.join().unwrap();
    }

    #[test]
    fn authenticated_peers_exchange_queued_social_and_acknowledgements() {
        let first = Identity::generate().unwrap();
        let second = Identity::generate().unwrap();
        let first_key = first.public_key();
        let second_key = second.public_key();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let id = "a".repeat(32);
        let item = format!("{DELIVERY_PREFIX}item:{id}:{}", "A".repeat(128));
        let remote_item = item.clone();
        let remote_id = id.clone();
        let remote = thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            let (mut send, mut receive) = establish(
                socket,
                &second,
                first_key,
                Role::Responder,
                Duration::from_secs(5),
            )
            .unwrap();
            assert_eq!(
                receive.receive().unwrap(),
                Incoming::DeliveryFrame(remote_item)
            );
            send.send_delivery_ack(&remote_id).unwrap();
        });
        let (mut send, mut receive) = establish(
            TcpStream::connect(address).unwrap(),
            &first,
            second_key,
            Role::Initiator,
            Duration::from_secs(5),
        )
        .unwrap();
        send.send_delivery_item(&id, &"A".repeat(128)).unwrap();
        assert_eq!(
            receive.receive().unwrap(),
            Incoming::DeliveryFrame(format!("{DELIVERY_PREFIX}ack:{id}"))
        );
        assert!(send
            .send_delivery_item("A".repeat(32).as_str(), &"A".repeat(128))
            .is_err());
        remote.join().unwrap();
    }

    #[test]
    fn malformed_social_post_is_not_treated_as_chat() {
        assert!(social_post(&format!("{SOCIAL_PREFIX}0:bad")).is_none());
        assert!(social_post(&format!("{SOCIAL_PREFIX}1:")).is_none());
        assert!(social_post(&format!("{SOCIAL_PREFIX}x:bad")).is_none());
        assert!(reserved(&format!("{SOCIAL_PREFIX}1:post")));
    }

    #[test]
    fn wrong_peer_key_fails_the_transport_handshake() {
        let first = Identity::generate().unwrap();
        let second = Identity::generate().unwrap();
        let wrong_peer = Identity::generate().unwrap().public_key();
        let second_key = second.public_key();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let remote = thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            assert!(establish(
                socket,
                &second,
                wrong_peer,
                Role::Responder,
                Duration::from_secs(5)
            )
            .is_err());
        });
        assert!(establish(
            TcpStream::connect(address).unwrap(),
            &first,
            second_key,
            Role::Initiator,
            Duration::from_secs(5)
        )
        .is_err());
        remote.join().unwrap();
    }

    #[test]
    fn malformed_frame_stops_the_handshake() {
        let first = Identity::generate().unwrap();
        let second = Identity::generate().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let remote = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            read_frame(&mut socket).unwrap();
            socket.write_all(&[0, 0]).unwrap();
        });
        assert!(establish(
            TcpStream::connect(address).unwrap(),
            &first,
            second.public_key(),
            Role::Initiator,
            Duration::from_secs(5)
        )
        .is_err());
        remote.join().unwrap();
    }
}
