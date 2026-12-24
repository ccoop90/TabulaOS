use remus_core::Identity;
use remus_native::{establish, Incoming, Role};
use std::io::{self, Write};
use std::net::TcpListener;
use std::time::Duration;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut local = vec![0; 32];
    let mut peer = vec![0; 32];
    local[0] = 3;
    peer[0] = 9;
    let local = Identity::from_private_key(local)?;
    let peer = Identity::from_private_key(peer)?.public_key();
    let listener = TcpListener::bind("127.0.0.1:0")?;
    println!("PORT={}", listener.local_addr()?.port());
    io::stdout().flush()?;
    let (socket, _) = listener.accept()?;
    let (mut send, mut receive) = establish(
        socket,
        &local,
        peer,
        Role::Responder,
        Duration::from_secs(10),
    )?;
    let mut notice = false;
    let mut message = false;
    while !notice || !message {
        match receive.receive()? {
            Incoming::CompatibilityNotice => notice = true,
            Incoming::CompatibilityHello { challenge } => {
                send.confirm_compatibility(&challenge)?;
                notice = true;
            }
            Incoming::Message(text) if text == "Hello from Android" => message = true,
            _ => return Err("Unexpected test message".into()),
        }
    }
    send.send("Hello from Linux")?;
    println!("PASS: native peer exchanged messages with the Android peer");
    Ok(())
}
