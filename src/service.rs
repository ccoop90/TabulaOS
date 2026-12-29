//! The connection to a helper in `scripts/` that runs as long as the shell does. Both write
//! lines of JSON.

use makepad_widgets::SignalToUI;
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

const RESTART_AFTER: Duration = Duration::from_secs(10);

#[derive(Default)]
pub struct Service {
    running: Option<Running>,
    last_start: Option<Instant>,
}

struct Running {
    process: Child,
    input: ChildStdin,
    events: Receiver<Value>,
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

impl Service {
    /// Starts the service, or starts it again after it stopped.
    pub fn keep_running(&mut self, name: &str, arguments: &[&str]) -> Result<(), String> {
        if self.running.is_some()
            || self.last_start.is_some_and(|start| start.elapsed() < RESTART_AFTER)
        {
            return Ok(());
        }
        self.last_start = Some(Instant::now());
        let mut process = Command::new("/usr/bin/python3")
            .arg(helper(name))
            .args(arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|error| format!("{name} cannot start: {error}"))?;
        let (Some(input), Some(output)) = (process.stdin.take(), process.stdout.take()) else {
            return Err(format!("{name} has no connection."));
        };
        let (sender, events) = mpsc::channel();
        std::thread::Builder::new()
            .name("service-events".to_string())
            .spawn(move || {
                for line in BufReader::new(output).lines().map_while(Result::ok) {
                    match serde_json::from_str(&line) {
                        Ok(event) => {
                            if sender.send(event).is_err() {
                                break;
                            }
                        }
                        Err(error) => eprintln!("mobile-os-shell: bad event from a service: {error}"),
                    }
                    SignalToUI::set_ui_signal();
                }
                drop(sender);
                SignalToUI::set_ui_signal();
            })
            .map_err(|error| format!("{name} has no reader: {error}"))?;
        self.running = Some(Running { process, input, events });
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

    pub fn ask(&mut self, request: Value) -> Result<(), String> {
        let running = self
            .running
            .as_mut()
            .ok_or("The service is not running. It will be started again shortly.")?;
        writeln!(running.input, "{request}")
            .and_then(|()| running.input.flush())
            .map_err(|error| format!("The service does not answer: {error}"))
    }
}
