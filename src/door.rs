//! Lets other apps hand something to one of Tabula's own, as `native-app-open.py` does.

use crate::folders::runtime_folder;
use makepad_widgets::{log, SignalToUI};
use serde_json::{json, Value};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

const MAX_REQUEST: u64 = 16 * 1024;

/// Listens for one app, such as "vision". `read` takes what is wanted out of a request, or says
/// what is wrong with it.
pub fn listen<T: Send + 'static>(
    app: &'static str,
    read: fn(&Value) -> Result<T, &'static str>,
) -> Result<Receiver<T>, String> {
    let path = runtime_folder()?.join(format!("tabula-{app}.sock"));
    let fail = |error: io::Error| format!("Other apps cannot reach {app}: {error}");
    match std::fs::remove_file(&path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(fail(error)),
        _ => {}
    }
    let listener = UnixListener::bind(&path).map_err(fail)?;
    let (sender, wanted) = mpsc::channel();
    std::thread::Builder::new()
        .name(format!("{app}-door"))
        .spawn(move || {
            for client in listener.incoming().flatten() {
                if let Err(error) = answer(client, &sender, read) {
                    log!("mobile-os-shell: {app}: {error}");
                }
            }
        })
        .map_err(fail)?;
    Ok(wanted)
}

pub fn answer<T>(
    mut client: UnixStream,
    sender: &Sender<T>,
    read: fn(&Value) -> Result<T, &'static str>,
) -> io::Result<()> {
    client.set_read_timeout(Some(Duration::from_secs(5)))?;
    client.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut request = Vec::new();
    BufReader::new((&client).take(MAX_REQUEST)).read_until(b'\n', &mut request)?;
    let wanted = serde_json::from_slice(&request)
        .map_err(|_| "The request is not valid.")
        .and_then(|request| read(&request));
    let reply = match wanted {
        Ok(wanted) => match sender.send(wanted) {
            Ok(()) => json!({"status": "accepted"}),
            Err(_) => json!({"error": "The app has stopped."}),
        },
        Err(error) => json!({"error": error}),
    };
    SignalToUI::set_ui_signal();
    client.write_all(format!("{reply}\n").as_bytes())
}
