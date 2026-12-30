use crate::service::Service;
#[cfg(target_os = "linux")]
use makepad_widgets::{log, SignalToUI};
use serde_json::Value;
#[cfg(any(target_os = "linux", test))]
use std::sync::mpsc;
use std::sync::mpsc::{Receiver, TryRecvError};

#[cfg(target_os = "linux")]
const HELPER: &str = "hardware-settings.py";

/// The request that reads the status of all the hardware.
pub const REFRESH: &str = "refresh";

#[derive(Default)]
pub struct HardwareSettings {
    /// What was asked and has no answer yet.
    pending: Vec<(String, Receiver<Result<String, String>>)>,
    radios: Service,
}

impl HardwareSettings {
    pub fn request(&mut self, action: &str, value: &str, secret: &str) -> Result<(), String> {
        // Reading the status can take long and changes nothing. No button has to wait for it.
        if self.pending.iter().any(|(other, _)| (other == REFRESH) == (action == REFRESH)) {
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
            use std::process::{Command, Stdio};
            let helper = crate::service::helper(HELPER);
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
                        log!("mobile-os-shell: hardware result receiver closed");
                    }
                    SignalToUI::set_ui_signal();
                })
                .map_err(|error| format!("Cannot start hardware worker: {error}"))?;
            self.pending.push((action.to_string(), receiver));
            Ok(())
        }
    }

    /// What was asked, with its answer, if one has arrived.
    pub fn poll(&mut self) -> Option<(String, Result<String, String>)> {
        for place in 0..self.pending.len() {
            let result = match self.pending[place].1.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => continue,
                Err(TryRecvError::Disconnected) => Err("Hardware settings worker stopped.".into()),
            };
            return Some((self.pending.remove(place).0, result));
        }
        None
    }

    /// Keeps following Wi-Fi, the mobile network, Bluetooth and the others for Home.
    pub fn watch_radios(&mut self) -> Result<(), String> {
        #[cfg(target_os = "linux")]
        return self.radios.keep_running(HELPER, &["watch"]);
        #[cfg(not(target_os = "linux"))]
        Ok(())
    }

    /// The state of each radio, if it is news. It is null when nothing follows them any more.
    pub fn radios(&mut self) -> Option<Value> {
        let (mut events, stopped) = self.radios.events();
        if stopped {
            events.push(Value::Null);
        }
        events.pop()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn waiting(actions: &[&str]) -> (HardwareSettings, Vec<mpsc::Sender<Result<String, String>>>) {
        let mut settings = HardwareSettings::default();
        let mut senders = Vec::new();
        for action in actions {
            let (sender, receiver) = mpsc::channel();
            settings.pending.push((action.to_string(), receiver));
            senders.push(sender);
        }
        (settings, senders)
    }

    #[test]
    fn requests_do_not_overlap() {
        for (running, next) in [(REFRESH, REFRESH), ("wifi-on", "data-on")] {
            let (mut settings, _senders) = waiting(&[running]);
            assert!(settings.request(next, "", "").unwrap_err().contains("wait"));
        }
    }

    #[test]
    fn a_button_does_not_wait_until_the_status_is_read() {
        let (mut settings, senders) = waiting(&[REFRESH]);
        // The helper refuses an unknown request, without touching anything.
        settings.request("nothing", "", "").unwrap();
        let (action, result) = loop {
            if let Some(answer) = settings.poll() {
                break answer;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        assert_eq!(action, "nothing");
        assert!(result.unwrap_err().contains("Unknown hardware setting"));
        senders[0].send(Ok("Wi-Fi".into())).unwrap();
        assert_eq!(settings.poll(), Some((REFRESH.to_string(), Ok("Wi-Fi".into()))));
        assert_eq!(settings.poll(), None);
    }

    #[test]
    fn the_latest_radio_state_counts_and_none_is_left_when_the_helper_ends() {
        let script = std::env::temp_dir().join(format!("tabula-radios-{}.py", std::process::id()));
        std::fs::write(&script, "print('{\"wifi\": 1}\\n{\"wifi\": 2}')\n").unwrap();
        let mut settings = HardwareSettings::default();
        assert_eq!(settings.radios(), None);
        settings.radios.keep_running(script.to_str().unwrap(), &[]).unwrap();
        let mut seen = Vec::new();
        while seen.last() != Some(&Value::Null) {
            seen.extend(settings.radios());
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        std::fs::remove_file(&script).unwrap();
        assert!(seen.len() == 1 || seen[seen.len() - 2]["wifi"] == 2);
        assert_eq!(settings.radios(), None);
    }

    #[test]
    fn disconnected_worker_reports_failure() {
        let (mut settings, senders) = waiting(&["volume"]);
        drop(senders);
        assert!(settings.poll().unwrap().1.is_err());
        assert!(settings.pending.is_empty());
    }
}
