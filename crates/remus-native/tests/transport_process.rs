use remus_native::Identity;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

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
    bob.send(
        json!({"action": "social", "timestamp": 1_800_000_000_000_u64,
                    "text": "Hello contacts"}),
    );
    assert_eq!(bob.event("social_sent")["timestamp"], 1_800_000_000_000_u64);
    let post = alice.event("social");
    assert_eq!(post["timestamp"], 1_800_000_000_000_u64);
    assert_eq!(post["text"], "Hello contacts");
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
    bob.event("disconnected");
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
