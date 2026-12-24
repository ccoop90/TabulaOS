use remus_core::offline;
use remus_native::{establish, establish_local, relay, Identity, Incoming, Role};
use serde_json::{json, Value};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddrV4, TcpListener, TcpStream};
use std::os::unix::net::UnixStream;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

const MAX_INPUT: u64 = 32_768;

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
        let _ = emit(json!({"event": "error", "message": error.to_string()}));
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
            let (sender, receiver) = establish(
                stream,
                &identity,
                peer,
                Role::Initiator,
                Duration::from_secs(10),
            )?;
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
            let deadline = Instant::now() + Duration::from_secs(120);
            let stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        if Instant::now() >= deadline {
                            return Err("Listening timed out".into());
                        }
                        thread::sleep(Duration::from_millis(100));
                    }
                    Err(error) => return Err(error.into()),
                }
            };
            let local_address = stream.local_addr()?.to_string();
            let remote_address = stream.peer_addr()?.to_string();
            let (sender, receiver) = establish(
                stream,
                &identity,
                peer,
                Role::Responder,
                Duration::from_secs(10),
            )?;
            (
                sender,
                receiver,
                json!({
                    "mode": "direct", "local_address": local_address,
                    "remote_address": remote_address
                }),
            )
        }
        "relay" => {
            emit(json!({"event": "connecting"}))?;
            let mut stream = UnixStream::connect(field(&setup, "bridge_path")?)?;
            stream.set_read_timeout(Some(Duration::from_secs(130)))?;
            stream.set_write_timeout(Some(Duration::from_secs(10)))?;
            let (role, credentials) = relay::pair(&mut stream, &identity, peer)?;
            let turn_address = field(&setup, "turn_address")?;
            let (sender, receiver) =
                establish_local(stream, &identity, peer, role, Duration::from_secs(10))?;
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
    sender.advertise_social()?;
    let (events, incoming) = mpsc::sync_channel(128);
    let mut delivery_compatible = false;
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
    while let Ok(event) = incoming.recv() {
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
                "social" => {
                    let timestamp = command
                        .get("timestamp")
                        .and_then(Value::as_u64)
                        .ok_or("Missing or invalid timestamp")?;
                    let text = field(&command, "text")?;
                    match sender.send_social(timestamp, text) {
                        Ok(()) => emit(json!({"event": "social_sent", "timestamp": timestamp}))?,
                        Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                            emit(json!({"event": "send_error", "message": error.to_string()}))?
                        }
                        Err(error) => return Err(error.into()),
                    }
                }
                "delivery_item" => {
                    if !delivery_compatible {
                        emit(json!({"event": "send_error",
                            "message": "Contact has not advertised social delivery support"}))?;
                        continue;
                    }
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
                if matches!(challenge.as_bytes().get(12), Some(b'8' | b'9')) && !delivery_compatible
                {
                    delivery_compatible = true;
                    emit(json!({"event": "delivery_ready"}))?;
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
            Event::Incoming(Ok(Incoming::UnsupportedDelivery)) => {
                emit(json!({"event": "unsupported", "feature": "delivery"}))?
            }
            Event::Incoming(Ok(Incoming::DeliveryFrame(frame))) => {
                if !delivery_compatible {
                    return Err("Contact sent delivery before advertising support".into());
                }
                emit(json!({"event": "delivery_frame", "frame": frame}))?
            }
            Event::Incoming(Err(error)) => {
                emit(json!({"event": "disconnected", "message": error.to_string()}))?;
                break;
            }
        }
    }
    sender.close()?;
    Ok(())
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
