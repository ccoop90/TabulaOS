use serde_json::Value;
#[cfg(target_os = "linux")]
use std::time::{SystemTime, UNIX_EPOCH};

pub struct ClockStatus {
    pub alarm: Option<String>,
    pub remaining: Option<u64>,
    pub warning: Option<String>,
}

#[cfg(target_os = "linux")]
pub fn request(action: &str, argument: Option<&str>) -> Result<ClockStatus, String> {
    let mut command = std::process::Command::new("/usr/bin/python3");
    command.arg("/usr/local/lib/mobile-os-shell/runtime/clock-service.py");
    command.arg(action);
    if let Some(argument) = argument {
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
pub fn request(_action: &str, _argument: Option<&str>) -> Result<ClockStatus, String> {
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
    if state["alarm_legacy_invalid"].as_bool() == Some(true) {
        warnings.push("Invalid saved alarm; enter a time or off.".to_string());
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
    fn invalid_legacy_alarm_is_visible_alongside_service_failure() {
        let state = json!({"alarm_legacy_invalid":true});
        let warning = status_from_state(&state, 100.0).warning.unwrap();
        assert!(warning.contains("saved alarm"));
        assert!(warning.contains("scheduler"));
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
