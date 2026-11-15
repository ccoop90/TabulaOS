#[cfg(any(target_os = "linux", test))]
use std::sync::mpsc;
use std::sync::mpsc::{Receiver, TryRecvError};

#[derive(Default)]
pub struct HardwareSettings {
    pending: Option<Receiver<Result<String, String>>>,
}

impl HardwareSettings {
    pub fn request(&mut self, action: &str, value: &str, secret: &str) -> Result<(), String> {
        if self.pending.is_some() {
            return Err("A hardware request is still running. Please wait.".into());
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (action, value, secret);
            Err("Hardware settings require Linux.".into())
        }
        #[cfg(target_os = "linux")]
        {
            use std::io::Write;
            use std::path::PathBuf;
            use std::process::{Command, Stdio};
            let installed =
                PathBuf::from("/usr/local/lib/mobile-os-shell/runtime/hardware-settings.py");
            let helper = if installed.is_file() {
                installed
            } else {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scripts/hardware-settings.py")
            };
            let request = serde_json::to_vec(&serde_json::json!({
                "action": action, "value": value, "secret": secret,
            }))
            .map_err(|error| format!("Cannot encode hardware request: {error}"))?;
            let (sender, receiver) = mpsc::channel();
            std::thread::Builder::new()
                .name("hardware-settings".into())
                .spawn(move || {
                    let result = (|| {
                        let mut child = Command::new("/usr/bin/python3")
                            .arg(helper)
                            .stdin(Stdio::piped())
                            .stdout(Stdio::piped())
                            .stderr(Stdio::piped())
                            .spawn()
                            .map_err(|error| format!("Cannot start hardware settings: {error}"))?;
                        let write_result = child
                            .stdin
                            .take()
                            .ok_or_else(|| "Hardware request pipe is unavailable.".to_string())
                            .and_then(|mut stdin| {
                                stdin.write_all(&request).map_err(|error| {
                                    format!("Cannot send hardware request: {error}")
                                })
                            });
                        if let Err(error) = write_result {
                            let _ = child.kill();
                            let _ = child.wait();
                            return Err(error);
                        }
                        let output = child
                            .wait_with_output()
                            .map_err(|error| format!("Cannot read hardware result: {error}"))?;
                        if !output.status.success() {
                            return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
                        }
                        let value: serde_json::Value = serde_json::from_slice(&output.stdout)
                            .map_err(|error| format!("Invalid hardware response: {error}"))?;
                        value["summary"]
                            .as_str()
                            .map(str::to_string)
                            .ok_or_else(|| "Hardware response has no summary.".into())
                    })();
                    if sender.send(result).is_err() {
                        eprintln!("mobile-os-shell: hardware result receiver closed");
                    }
                    makepad_widgets::makepad_platform::thread::SignalToUI::set_ui_signal();
                })
                .map_err(|error| format!("Cannot start hardware worker: {error}"))?;
            self.pending = Some(receiver);
            Ok(())
        }
    }

    pub fn poll(&mut self) -> Option<Result<String, String>> {
        let result = match self.pending.as_ref()?.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err("Hardware settings worker stopped.".into()),
        };
        self.pending = None;
        Some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_do_not_overlap() {
        let (_sender, receiver) = mpsc::channel();
        let mut settings = HardwareSettings {
            pending: Some(receiver),
        };
        assert!(settings
            .request("refresh", "", "")
            .unwrap_err()
            .contains("wait"));
    }

    #[test]
    fn disconnected_worker_reports_failure() {
        let (sender, receiver) = mpsc::channel();
        drop(sender);
        let mut settings = HardwareSettings {
            pending: Some(receiver),
        };
        assert!(settings.poll().unwrap().is_err());
        assert!(settings.pending.is_none());
    }
}
