//! Which files other apps can hand to Vision.

use super::library::kind_of;
use serde_json::Value;
use std::path::PathBuf;

pub fn file_in(request: &Value) -> Result<PathBuf, &'static str> {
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
    use crate::door::answer;
    use serde_json::json;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    use std::sync::mpsc;

    #[test]
    fn only_pictures_that_are_there_are_accepted() {
        let path = std::env::temp_dir().join(format!("vision-door-{}.png", std::process::id()));
        std::fs::write(&path, b"x").unwrap();
        let ask = |request: String| {
            let (mut client, server) = UnixStream::pair().unwrap();
            let (sender, files) = mpsc::channel();
            client.write_all(request.as_bytes()).unwrap();
            answer(server, &sender, file_in).unwrap();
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
