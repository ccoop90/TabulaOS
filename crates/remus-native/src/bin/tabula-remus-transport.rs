use remus_core::offline;
use remus_native::mailbox::{self, Answer, Cursor, Entry, Request};
use remus_native::{establish, establish_local, relay, Identity, Incoming, Receiver, Role, Sender};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, SocketAddrV4, TcpListener, TcpStream};
use std::os::unix::net::UnixStream;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

const MAX_INPUT: u64 = 32_768;
const HEARTBEAT_MS: u64 = 15_000;
/// How long both sides may take to prove who they are.
const PROOF_TIME: Duration = Duration::from_secs(10);
/// How long the relay's mailbox may take for an answer, with the connection to the relay.
const MAILBOX_TIME: Duration = Duration::from_secs(30);
/// How many may try at once to prove that they are the contact.
const MAX_CANDIDATES: usize = 16;

type Connection = (Sender, Receiver, Value);

enum Event {
    Command(io::Result<Option<Value>>),
    Incoming(io::Result<Incoming>),
}

fn main() {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--version")) {
        println!("{}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if let Err(error) = run() {
        let message = match error.downcast_ref::<io::Error>() {
            Some(error) => reason(error),
            None => error.to_string(),
        };
        let _ = emit(json!({"event": "error", "message": message}));
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let stdin = io::stdin();
    let mut input = BufReader::new(stdin);
    let mut setup = read_input(&mut input)?.ok_or("Missing setup")?;
    let private = setup
        .as_object_mut()
        .and_then(|object| object.remove("private_key"))
        .and_then(|value| match value {
            Value::String(text) => Some(Zeroizing::new(text)),
            _ => None,
        })
        .ok_or("Missing private key")?;
    let private_bytes = Zeroizing::new(parse_key(&private)?);
    let identity = Identity::from_private_key(private_bytes.to_vec())?;
    drop(private_bytes);
    drop(private);
    emit(json!({"event": "identity", "public_key": hex(&identity.public_key())}))?;

    let action = field(&setup, "action")?;
    if action == "identity" {
        return Ok(());
    }
    if action == "seal_offline" {
        let recipient = parse_key(field(&setup, "recipient_key")?)?;
        let plaintext = parse_hex(field(&setup, "plaintext")?)?;
        let ciphertext = offline::seal(&identity, recipient, &plaintext)?;
        emit(json!({"event": "offline_sealed", "ciphertext": hex(&ciphertext)}))?;
        return Ok(());
    }
    if action == "open_offline" {
        let sender = parse_key(field(&setup, "sender_key")?)?;
        let ciphertext = parse_hex(field(&setup, "ciphertext")?)?;
        let plaintext = offline::open(&identity, sender, &ciphertext)?;
        emit(json!({"event": "offline_opened", "plaintext": hex(&plaintext)}))?;
        return Ok(());
    }
    if action == "mailbox" {
        return ask_mailbox(&identity, &setup);
    }
    let peer = parse_key(field(&setup, "peer_key")?)?;
    let call_signals = match setup.get("call_signals") {
        None => false,
        Some(Value::Bool(value)) => *value,
        Some(_) => return Err("Invalid call signaling setting".into()),
    };
    if peer == identity.public_key() {
        return Err("Cannot connect to this identity".into());
    }
    let (mut sender, mut receiver, connection_info) = match action {
        "connect" => {
            let address: SocketAddrV4 = field(&setup, "address")?.parse()?;
            if address.port() == 0 || address.ip().is_unspecified() {
                return Err("Invalid remote address".into());
            }
            emit(json!({"event": "connecting"}))?;
            let stream = TcpStream::connect_timeout(&address.into(), Duration::from_secs(10))?;
            let local_address = stream.local_addr()?.to_string();
            let remote_address = stream.peer_addr()?.to_string();
            let (sender, receiver) =
                establish(stream, &identity, peer, Role::Initiator, PROOF_TIME)?;
            (
                sender,
                receiver,
                json!({
                    "mode": "direct", "local_address": local_address,
                    "remote_address": remote_address
                }),
            )
        }
        "listen" => {
            let address: SocketAddrV4 = field(&setup, "address")?.parse()?;
            let listener = TcpListener::bind(address)?;
            listener.set_nonblocking(true)?;
            emit(json!({"event": "listening", "address": listener.local_addr()?.to_string()}))?;
            wait_for_contact(&listener, &identity, peer)?
        }
        "relay" => {
            emit(json!({"event": "connecting"}))?;
            let mut stream = UnixStream::connect(field(&setup, "bridge_path")?)?;
            stream.set_read_timeout(Some(Duration::from_secs(130)))?;
            stream.set_write_timeout(Some(Duration::from_secs(10)))?;
            let (role, credentials) = match relay::pair(&mut stream, &identity, peer) {
                Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
                    return Err(
                        "The relay closed the connection before your contact arrived.".into(),
                    )
                }
                result => result?,
            };
            let turn_address = field(&setup, "turn_address")?;
            let (sender, receiver) = establish_local(stream, &identity, peer, role, PROOF_TIME)?;
            (
                sender,
                receiver,
                json!({
                    "mode": "relay", "turn_address": turn_address, "turn_port": 3479,
                    "turn_username": credentials.username.as_str(),
                    "turn_password": credentials.password.as_str()
                }),
            )
        }
        _ => return Err("Invalid action".into()),
    };
    emit(json!({"event": "connected", "connection": connection_info}))?;
    sender.send_hello()?;
    let (events, incoming) = mpsc::sync_channel(128);
    let heartbeat = Duration::from_millis(match setup.get("heartbeat_ms") {
        None => HEARTBEAT_MS,
        Some(value) => value.as_u64().ok_or("Invalid heartbeat")?,
    });
    let commands = events.clone();
    thread::spawn(move || loop {
        let result = read_input(&mut input);
        let finished = !matches!(&result, Ok(Some(_)));
        if commands.send(Event::Command(result)).is_err() || finished {
            break;
        }
    });
    thread::spawn(move || loop {
        let result = receiver.receive();
        let finished = result.is_err();
        if events.send(Event::Incoming(result)).is_err() || finished {
            break;
        }
    });
    let mut contact_version = 0;
    let mut heard = Instant::now();
    let mut unanswered = 0;
    loop {
        let next = heard + heartbeat * (unanswered + 1);
        let event = match incoming.recv_timeout(next.saturating_duration_since(Instant::now())) {
            Ok(event) => event,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            // A contact that sends no notices would show ours as messages.
            Err(mpsc::RecvTimeoutError::Timeout) if contact_version == 0 => {
                heard = Instant::now();
                continue;
            }
            Err(mpsc::RecvTimeoutError::Timeout) if unanswered < 2 => {
                unanswered += 1;
                sender.send_hello()?;
                continue;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                return Err(io::Error::from(io::ErrorKind::TimedOut).into())
            }
        };
        if matches!(event, Event::Incoming(_)) {
            heard = Instant::now();
            unanswered = 0;
        }
        match event {
            Event::Command(Ok(Some(command))) => match field(&command, "action")? {
                "send" => {
                    let text = field(&command, "text")?;
                    match sender.send(text) {
                        Ok(()) => emit(json!({"event": "sent", "text": text}))?,
                        Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                            emit(json!({"event": "send_error", "message": error.to_string()}))?
                        }
                        Err(error) => return Err(error.into()),
                    }
                }
                "delivery_item" => {
                    let id = field(&command, "id")?;
                    let ciphertext = field(&command, "ciphertext")?;
                    match sender.send_delivery_item(id, ciphertext) {
                        Ok(()) => emit(json!({"event": "delivery_sent", "id": id}))?,
                        Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                            emit(json!({"event": "send_error", "message": error.to_string()}))?
                        }
                        Err(error) => return Err(error.into()),
                    }
                }
                "delivery_ack" => {
                    let id = field(&command, "id")?;
                    match sender.send_delivery_ack(id) {
                        Ok(()) => emit(json!({"event": "delivery_ack_sent", "id": id}))?,
                        Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                            emit(json!({"event": "send_error", "message": error.to_string()}))?
                        }
                        Err(error) => return Err(error.into()),
                    }
                }
                "call_signal" => {
                    if !call_signals {
                        emit(
                            json!({"event": "send_error", "message": "Call signaling is disabled"}),
                        )?;
                        continue;
                    }
                    let id = field(&command, "id")?;
                    let kind = field(&command, "kind")?;
                    let payload = field(&command, "payload")?;
                    match sender.send_call_signal(id, kind, payload) {
                        Ok(()) => {
                            emit(json!({"event": "call_signal_sent", "id": id, "kind": kind}))?
                        }
                        Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                            emit(json!({"event": "send_error", "message": error.to_string()}))?
                        }
                        Err(error) => return Err(error.into()),
                    }
                }
                "close" => break,
                _ => return Err("Invalid command".into()),
            },
            Event::Command(Ok(None)) => break,
            Event::Command(Err(error)) => return Err(error.into()),
            Event::Incoming(Ok(Incoming::Message(text))) => {
                emit(json!({"event": "message", "text": text}))?
            }
            Event::Incoming(Ok(Incoming::Social { timestamp, text })) => {
                emit(json!({"event": "social", "timestamp": timestamp, "text": text}))?
            }
            Event::Incoming(Ok(Incoming::CompatibilityHello { challenge })) => {
                sender.confirm_compatibility(&challenge)?;
                let version = match challenge.as_bytes()[12] {
                    b'8' => 8,
                    b'9' => 9,
                    _ => 4,
                };
                // Heartbeats may carry a lower version than the first notice.
                if version > contact_version {
                    contact_version = version;
                    emit(json!({"event": "delivery_ready", "version": version}))?;
                }
            }
            Event::Incoming(Ok(Incoming::CompatibilityNotice)) => {}
            Event::Incoming(Ok(Incoming::CallSignal { id, kind, payload })) => {
                if call_signals {
                    emit(
                        json!({"event": "call_signal", "id": id, "kind": kind, "payload": payload}),
                    )?
                } else {
                    emit(json!({"event": "unsupported", "feature": "call"}))?
                }
            }
            Event::Incoming(Ok(Incoming::DeliveryFrame(frame))) => {
                emit(json!({"event": "delivery_frame", "frame": frame}))?
            }
            Event::Incoming(Err(error)) => {
                emit(json!({"event": "disconnected", "message": reason(&error)}))?;
                break;
            }
        }
    }
    // The contact may have closed the connection already.
    let _ = sender.close();
    Ok(())
}

/// Connections that may be the contact. They end with this list.
#[derive(Default)]
struct Candidates(VecDeque<(SocketAddr, TcpStream)>);

impl Drop for Candidates {
    fn drop(&mut self) {
        for (_, stream) in &self.0 {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

/// Waits for the contact. Anyone can connect here, so several may try at once. When there are too
/// many, the one that has tried longest must go: the contact needs only a moment.
fn wait_for_contact(
    listener: &TcpListener,
    identity: &Identity,
    peer: [u8; 32],
) -> Result<Connection, Box<dyn std::error::Error>> {
    let deadline = Instant::now() + Duration::from_secs(120);
    let (finished, results) = mpsc::channel();
    thread::scope(|scope| {
        let mut candidates = Candidates::default();
        let mut pause = Duration::ZERO;
        while Instant::now() < deadline {
            if let Ok((address, result)) = results.recv_timeout(pause) {
                candidates.0.retain(|(candidate, _)| *candidate != address);
                match result {
                    Ok(connection) => return Ok(connection),
                    // The contact may still come.
                    Err(_) => emit(json!({"event": "refused", "address": address.to_string()}))?,
                }
                pause = Duration::ZERO;
                continue;
            }
            let (stream, address) = match listener.accept() {
                Ok(accepted) => accepted,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    pause = Duration::from_millis(100);
                    continue;
                }
                Err(error) => return Err(error.into()),
            };
            let info = json!({
                "mode": "direct", "local_address": stream.local_addr()?.to_string(),
                "remote_address": address.to_string()
            });
            candidates.0.push_back((address, stream.try_clone()?));
            if candidates.0.len() > MAX_CANDIDATES {
                if let Some((_, longest)) = candidates.0.pop_front() {
                    let _ = longest.shutdown(Shutdown::Both);
                }
            }
            let finished = finished.clone();
            scope.spawn(move || {
                let result = establish(stream, identity, peer, Role::Responder, PROOF_TIME)
                    .map(|(sender, receiver)| (sender, receiver, info));
                let _ = finished.send((address, result));
            });
        }
        Err("Your contact did not connect within two minutes.".into())
    })
}

/// Asks the mailbox of the relay at the other end of the bridge for one thing.
fn ask_mailbox(identity: &Identity, setup: &Value) -> Result<(), Box<dyn std::error::Error>> {
    let ciphertext;
    let contacts: Vec<_>;
    let request = match field(setup, "operation")? {
        "put" => {
            ciphertext = parse_hex(field(setup, "ciphertext")?)?;
            Request::Put {
                recipient: parse_key(field(setup, "recipient")?)?,
                id: parse_id(field(setup, "id")?)?,
                ciphertext: &ciphertext,
            }
        }
        "fetch" => Request::Fetch(match setup.get("after") {
            None | Some(Value::Null) => None,
            Some(after) => Some(Cursor {
                created: after["created"].as_u64().ok_or("Invalid cursor")?,
                sender: parse_key(field(after, "sender")?)?,
                id: parse_id(field(after, "id")?)?,
            }),
        }),
        "acknowledge" => Request::Acknowledge {
            sender: parse_key(field(setup, "sender")?)?,
            id: parse_id(field(setup, "id")?)?,
        },
        "contacts" => {
            let keys = setup["contacts"].as_array().ok_or("Missing contacts")?;
            contacts = keys
                .iter()
                .map(|key| parse_key(key.as_str().unwrap_or_default()))
                .collect::<Result<_, _>>()?;
            Request::SetContacts(&contacts)
        }
        _ => return Err("Invalid mailbox operation".into()),
    };
    let mut stream = UnixStream::connect(field(setup, "bridge_path")?)?;
    stream.set_read_timeout(Some(MAILBOX_TIME))?;
    stream.set_write_timeout(Some(MAILBOX_TIME))?;
    let (answer, entries) = match mailbox::ask(&mut stream, identity, request)? {
        Answer::Done(entries) => ("done", entries),
        Answer::NoMailbox => ("none", Vec::new()),
        Answer::Full => ("full", Vec::new()),
        Answer::Conflict => ("conflict", Vec::new()),
        Answer::Busy => ("busy", Vec::new()),
        Answer::NotAllowed => ("not_allowed", Vec::new()),
    };
    let entry = |entry: &Entry| {
        json!({
            "sender": hex(&entry.sender), "id": hex(&entry.id), "created": entry.created,
            "ciphertext": hex(&entry.ciphertext)
        })
    };
    let entries: Vec<_> = entries.iter().map(entry).collect();
    emit(json!({"event": "mailbox", "answer": answer, "entries": entries}))?;
    Ok(())
}

/// What the user is told when a connection has failed.
fn reason(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::UnexpectedEof
        | io::ErrorKind::ConnectionReset
        | io::ErrorKind::BrokenPipe => "The other side ended the connection.".into(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => {
            "The contact does not answer.".into()
        }
        _ => error.to_string(),
    }
}

fn read_input(input: &mut impl BufRead) -> io::Result<Option<Value>> {
    let mut line = Zeroizing::new(Vec::new());
    input.take(MAX_INPUT + 1).read_until(b'\n', &mut line)?;
    if line.is_empty() {
        return Ok(None);
    }
    if line.len() as u64 > MAX_INPUT || !line.ends_with(b"\n") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid command length",
        ));
    }
    serde_json::from_slice(&line)
        .map(Some)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn field<'a>(value: &'a Value, name: &str) -> io::Result<&'a str> {
    value.get(name).and_then(Value::as_str).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Missing or invalid {name}"),
        )
    })
}

fn parse_key(text: &str) -> io::Result<[u8; 32]> {
    let bytes = parse_hex(text)?;
    bytes
        .try_into()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Invalid identity key"))
}

fn parse_id(text: &str) -> io::Result<[u8; 16]> {
    parse_hex(text)?
        .try_into()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Invalid item ID"))
}

fn parse_hex(text: &str) -> io::Result<Vec<u8>> {
    if text.len() % 2 != 0 || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid hexadecimal input",
        ));
    }
    (0..text.len())
        .step_by(2)
        .map(|index| {
            u8::from_str_radix(&text[index..index + 2], 16).map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidData, "Invalid hexadecimal input")
            })
        })
        .collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn emit(value: Value) -> io::Result<()> {
    let mut output = io::stdout().lock();
    serde_json::to_writer(&mut output, &value)?;
    output.write_all(b"\n")?;
    output.flush()
}
