//! Lets other apps hand Vision a photo or video, as `native-app-open.py` does.

use super::library::kind_of;
use crate::folders::runtime_folder;
use makepad_widgets::{log, SignalToUI};
use serde_json::{json, Value};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

const MAX_REQUEST: u64 = 16 * 1024;

pub fn listen() -> Result<Receiver<PathBuf>, String> {
    let path = runtime_folder()?.join("tabula-vision.sock");
    let fail = |error: io::Error| format!("Other apps cannot open files in Vision: {error}");
    match std::fs::remove_file(&path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(fail(error)),
        _ => {}
    }
    let listener = UnixListener::bind(&path).map_err(fail)?;
    let (sender, files) = mpsc::channel();
    std::thread::Builder::new()
        .name("vision-door".to_string())
        .spawn(move || {
            for client in listener.incoming().flatten() {
                if let Err(error) = answer(client, &sender) {
                    log!("mobile-os-shell: Vision: {error}");
                }
            }
        })
        .map_err(fail)?;
    Ok(files)
}

fn answer(mut client: UnixStream, sender: &Sender<PathBuf>) -> io::Result<()> {
    client.set_read_timeout(Some(Duration::from_secs(5)))?;
    client.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut request = Vec::new();
    BufReader::new((&client).take(MAX_REQUEST)).read_until(b'\n', &mut request)?;
    let reply = match file_in(&request) {
        Ok(path) if sender.send(path.clone()).is_ok() => {
            SignalToUI::set_ui_signal();
            json!({"status": "accepted"})
        }
        Ok(_) => json!({"error": "Vision has stopped."}),
        Err(error) => json!({"error": error}),
    };
    client.write_all(format!("{reply}\n").as_bytes())
}

fn file_in(request: &[u8]) -> Result<PathBuf, &'static str> {
    let request: Value = serde_json::from_slice(request).map_err(|_| "The request is not valid.")?;
    let path = request["file"].as_str().map(PathBuf::from).ok_or("The request names no file.")?;
    if !path.is_absolute() || !path.is_file() {
        return Err("The file is not there.");
    }
    if kind_of(&path).is_none() {
        return Err("Vision cannot show this kind of file.");
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_pictures_that_are_there_are_accepted() {
        let path = std::env::temp_dir().join(format!("vision-door-{}.png", std::process::id()));
        std::fs::write(&path, b"x").unwrap();
        let ask = |request: String| {
            let (mut client, server) = UnixStream::pair().unwrap();
            let (sender, files) = mpsc::channel();
            client.write_all(request.as_bytes()).unwrap();
            answer(server, &sender).unwrap();
            let mut reply = String::new();
            client.read_to_string(&mut reply).unwrap();
            (reply, files.try_recv().ok())
        };
        let (reply, file) = ask(format!("{}\n", json!({"kind": "vision", "file": path})));
        assert_eq!((reply.as_str(), file), ("{\"status\":\"accepted\"}\n", Some(path.clone())));
        for bad in ["nonsense\n", "{}\n", "{\"file\":\"a.png\"}\n", "{\"file\":\"/etc/passwd\"}\n"] {
            let (reply, file) = ask(bad.to_string());
            assert!(reply.contains("error") && file.is_none(), "{bad}");
        }
        std::fs::remove_file(path).unwrap();
    }
}
