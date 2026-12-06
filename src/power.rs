#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PowerAction {
    Restart,
    Shutdown,
}

pub fn execute(action: PowerAction) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        let operation = match action {
            PowerAction::Restart => "reboot",
            PowerAction::Shutdown => "poweroff",
        };
        let output = std::process::Command::new("/usr/bin/systemctl")
            .args(["--no-ask-password", operation])
            .output()
            .map_err(|error| format!("Cannot request {operation}: {error}"))?;
        if output.status.success() {
            Ok(())
        } else {
            Err(format!(
                "Power request denied: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ))
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = action;
        Err("Device power controls require the native Linux OS.".to_string())
    }
}
