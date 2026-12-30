use makepad_widgets::{log, SignalToUI};
use serde_json::Value;
use std::sync::mpsc::{self, Receiver, Sender};
#[cfg(target_os = "linux")]
use std::time::{SystemTime, UNIX_EPOCH};

pub struct ClockStatus {
    pub alarm: Option<String>,
    pub remaining: Option<u64>,
    pub warning: Option<String>,
}

/// What was asked, with its answer.
type Answer = (&'static str, Result<ClockStatus, String>);

/// Asks `clock-service.py` one thing after another. The shell does not wait for the answers.
pub struct ClockService {
    questions: Sender<(&'static str, String)>,
    answers: Receiver<Answer>,
    unanswered: usize,
}

impl Default for ClockService {
    fn default() -> Self {
        Self::new(request)
    }
}

impl ClockService {
    fn new(
        request: impl Fn(&str, &str) -> Result<ClockStatus, String> + Send + 'static,
    ) -> Self {
        let (questions, asked) = mpsc::channel::<(&'static str, String)>();
        let (sender, answers) = mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("clock-service".to_string())
            .spawn(move || {
                for (action, argument) in asked {
                    if sender.send((action, request(action, &argument))).is_err() {
                        return;
                    }
                    SignalToUI::set_ui_signal();
                }
            });
        if let Err(error) = worker {
            log!("mobile-os-shell: cannot start the clock worker: {error}");
        }
        Self { questions, answers, unanswered: 0 }
    }

    pub fn ask(&mut self, action: &'static str, argument: &str) -> Result<(), String> {
        self.questions
            .send((action, argument.to_string()))
            .map_err(|_| "The clock worker is not running.".to_string())?;
        self.unanswered += 1;
        Ok(())
    }

    pub fn is_busy(&self) -> bool {
        self.unanswered > 0
    }

    pub fn poll(&mut self) -> Option<Answer> {
        let answer = self.answers.try_recv().ok()?;
        self.unanswered -= 1;
        Some(answer)
    }
}

#[cfg(target_os = "linux")]
fn request(action: &str, argument: &str) -> Result<ClockStatus, String> {
    let mut command = std::process::Command::new("/usr/bin/python3");
    command.arg(crate::service::helper("clock-service.py"));
    command.arg(action);
    if !argument.is_empty() {
        command.arg(argument);
    }
    let output = command
        .output()
        .map_err(|error| format!("Clock service unavailable: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "Clock service error: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let state: Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("Invalid clock service response: {error}"))?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| format!("System clock error: {error}"))?
        .as_secs_f64();
    Ok(status_from_state(&state, now))
}

#[cfg(not(target_os = "linux"))]
fn request(_action: &str, _argument: &str) -> Result<ClockStatus, String> {
    Err("System clock service is available only in the Linux deployment.".to_string())
}

fn status_from_state(state: &Value, now: f64) -> ClockStatus {
    let healthy = |name| {
        state[name]
            .as_f64()
            .is_some_and(|seen| (0.0..=5.0).contains(&(now - seen)))
    };
    let mut warnings = Vec::new();
    if !healthy("worker_seen") {
        warnings.push("Clock scheduler unavailable; alerts will not run.".to_string());
    } else if !healthy("presenter_seen") {
        warnings.push("Alert display unavailable; alerts will wait for a session.".to_string());
    }
    if let Some(error) = state["audio_error"]
        .as_str()
        .filter(|error| !error.is_empty())
    {
        warnings.push(format!("Alert sound failed: {error}"));
    }
    ClockStatus {
        alarm: state["alarm"].as_str().map(str::to_owned),
        remaining: state["timer_due"]
            .as_f64()
            .map(|due| (due - now).ceil().max(0.0) as u64),
        warning: (!warnings.is_empty()).then(|| warnings.join("\n")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_shell_does_not_wait_and_the_answers_keep_their_order() {
        let (go, wait) = mpsc::channel::<()>();
        let mut clock = ClockService::new(move |action, argument| {
            wait.recv().unwrap();
            Err(format!("{action} {argument}"))
        });
        assert!(!clock.is_busy());
        clock.ask("set-alarm", "07:30").unwrap();
        clock.ask("status", "").unwrap();
        assert!(clock.is_busy() && clock.poll().is_none());
        for asked in [("set-alarm", "set-alarm 07:30"), ("status", "status ")] {
            go.send(()).unwrap();
            let (action, answer) = loop {
                if let Some(answer) = clock.poll() {
                    break answer;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            };
            assert_eq!((action, answer.err().unwrap().as_str()), asked);
        }
        assert!(!clock.is_busy());
    }

    #[test]
    fn status_reports_deadline_and_unavailable_services() {
        let state =
            json!({"alarm":"07:30", "timer_due":110.2, "worker_seen":99, "presenter_seen":97});
        let status = status_from_state(&state, 100.0);
        assert_eq!(status.remaining, Some(11));
        assert_eq!(status.alarm.as_deref(), Some("07:30"));
        assert_eq!(status.warning, None);
        assert!(status_from_state(&state, 106.0)
            .warning
            .unwrap()
            .contains("scheduler"));
        let state = json!({"worker_seen":100, "presenter_seen":90});
        assert!(status_from_state(&state, 100.0)
            .warning
            .unwrap()
            .contains("display"));
    }

    #[test]
    fn sound_failure_is_visible_with_other_warnings() {
        let state = json!({"audio_error":"paplay exited with status 1"});
        let warning = status_from_state(&state, 100.0).warning.unwrap();
        assert!(warning.contains("scheduler"));
        assert!(warning.contains("sound"));
        assert!(warning.contains("status 1"));
    }
}
