//! The connection to a helper in `scripts/` that runs next to the shell.
//!
//! Both sides write one JSON object per line. An event with a `bytes` number is followed by
//! that many bytes.

use makepad_widgets::{log, SignalToUI};
use serde_json::Value;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const RESTART_AFTER: Duration = Duration::from_secs(10);
/// More than any picture that a helper sends.
const MAX_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Default)]
pub struct Service {
    running: Option<Running>,
    last_start: Option<Instant>,
}

type Data = Option<(Value, Vec<u8>)>;

struct Running {
    process: Child,
    input: ChildStdin,
    events: Receiver<Value>,
    /// The newest event that came with bytes. Older ones are of no use.
    data: Arc<Mutex<Data>>,
}

/// Where a helper is installed or, in development, where its source is.
pub fn helper(name: &str) -> PathBuf {
    let installed = Path::new("/usr/local/lib/mobile-os-shell/runtime").join(name);
    if installed.is_file() {
        installed
    } else {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts").join(name)
    }
}

/// Reads events until the helper closes its output or nobody listens any more.
fn read_events(
    output: impl Read,
    data: &Mutex<Data>,
    mut tell: impl FnMut(Value) -> bool,
) -> io::Result<()> {
    let mut output = BufReader::with_capacity(64 * 1024, output);
    let mut line = String::new();
    loop {
        line.clear();
        if output.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let event: Value = match serde_json::from_str(&line) {
            Ok(event) => event,
            Err(error) => {
                log!("mobile-os-shell: bad event from a service: {error}");
                continue;
            }
        };
        if let Some(size) = event["bytes"].as_u64() {
            if size > MAX_BYTES {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "too many bytes"));
            }
            let mut bytes = Vec::with_capacity(size as usize);
            if output.by_ref().take(size).read_to_end(&mut bytes)? as u64 != size {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            *data.lock().unwrap_or_else(|lock| lock.into_inner()) = Some((event, bytes));
        } else if !tell(event) {
            return Ok(());
        }
        SignalToUI::set_ui_signal();
    }
}

impl Service {
    /// Starts the service, or starts it again after it stopped.
    pub fn keep_running(&mut self, name: &str, arguments: &[&str]) -> Result<(), String> {
        let mut command = Command::new("/usr/bin/python3");
        command.arg(helper(name)).args(arguments);
        self.keep_program_running(name, command)
    }

    /// The same for a program that is no script of ours.
    pub fn keep_program_running(&mut self, name: &str, mut command: Command) -> Result<(), String> {
        if self.running.is_some()
            || self.last_start.is_some_and(|start| start.elapsed() < RESTART_AFTER)
        {
            return Ok(());
        }
        self.last_start = Some(Instant::now());
        let mut process = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|error| format!("{name} cannot start: {error}"))?;
        let (Some(input), Some(output)) = (process.stdin.take(), process.stdout.take()) else {
            return Err(format!("{name} has no connection."));
        };
        let (sender, events) = mpsc::channel();
        let data = Arc::new(Mutex::new(None));
        let (shared, script) = (data.clone(), name.to_string());
        std::thread::Builder::new()
            .name("service-events".to_string())
            .spawn(move || {
                if let Err(error) = read_events(output, &shared, |event| sender.send(event).is_ok()) {
                    log!("mobile-os-shell: {script}: {error}");
                }
                drop(sender);
                SignalToUI::set_ui_signal();
            })
            .map_err(|error| format!("{name} has no reader: {error}"))?;
        self.running = Some(Running { process, input, events, data });
        Ok(())
    }

    /// Returns what happened, and whether the service has just stopped.
    pub fn events(&mut self) -> (Vec<Value>, bool) {
        let Some(running) = &mut self.running else {
            return (Vec::new(), false);
        };
        let mut events = Vec::new();
        loop {
            match running.events.try_recv() {
                Ok(event) => events.push(event),
                Err(TryRecvError::Empty) => return (events, false),
                Err(TryRecvError::Disconnected) => {
                    if let Some(mut running) = self.running.take() {
                        // It closed its output, so it has ended or is of no use.
                        let _ = running.process.kill();
                        let _ = running.process.wait();
                    }
                    return (events, true);
                }
            }
        }
    }

    /// The newest event that came with bytes, once.
    pub fn take_data(&mut self) -> Data {
        let data = &self.running.as_ref()?.data;
        data.lock().unwrap_or_else(|lock| lock.into_inner()).take()
    }

    pub fn ask(&mut self, request: Value) -> Result<(), String> {
        let running = self
            .running
            .as_mut()
            .ok_or("The service is not running. It will be started again shortly.")?;
        writeln!(running.input, "{request}")
            .and_then(|()| running.input.flush())
            .map_err(|error| format!("The service does not answer: {error}"))
    }

    /// For a helper that tells the time. One that is started later has the zone from the shell.
    pub fn tell_zone(&mut self, zone: &str) {
        let _ = self.ask(serde_json::json!({"do": "zone", "zone": zone}));
    }

    /// Ends the service in the middle of what it does. It can be started again right away.
    pub fn cut_off(&mut self) {
        if let Some(running) = &mut self.running {
            let _ = running.process.kill();
        }
        self.stop();
    }

    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    /// Lets the service finish what it is doing and end. It can be started again right away.
    pub fn stop(&mut self) {
        self.last_start = None;
        let Some(Running { mut process, input, events, .. }) = self.running.take() else {
            return;
        };
        // The end of its input tells it to stop.
        drop(input);
        let waiting = std::thread::Builder::new().name("service-end".to_string()).spawn(move || {
            while events.recv().is_ok() {}
            let _ = process.wait();
        });
        if let Err(error) = waiting {
            log!("mobile-os-shell: a service is left to itself: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_and_bytes_are_told_apart() {
        let output = b"{\"event\":\"a\"}\n{\"event\":\"frame\",\"bytes\":3}\n{\n}nonsense\n{\"event\":\"b\"}\n";
        let (data, mut told) = (Mutex::new(None), Vec::new());
        read_events(&output[..], &data, |event| {
            told.push(event["event"].as_str().unwrap().to_string());
            true
        })
        .unwrap();
        assert_eq!(told, ["a", "b"]);
        assert_eq!(data.lock().unwrap().take().unwrap().1, b"{\n}");
    }

    #[test]
    fn a_picture_that_is_cut_off_or_absurd_is_an_error() {
        for output in ["{\"bytes\":9}\nabc", "{\"bytes\":99999999999}\nabc"] {
            assert!(read_events(output.as_bytes(), &Mutex::new(None), |_| true).is_err());
        }
    }
}
