#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PowerAction {
    Restart,
    Shutdown,
}

/// Requests a restart or the end of the device. True means that the shell has to end for it.
pub fn execute(action: PowerAction) -> Result<bool, String> {
    #[cfg(target_os = "linux")]
    {
        // Its folder in /run does not tell: NetworkManager's helper netplan creates that too.
        let first_process = std::fs::read_to_string("/proc/1/comm").unwrap_or_default();
        if first_process.trim() != "systemd" {
            return end_session(action, std::env::var_os("TABULA_POWER_OFF"));
        }
        let operation = match action {
            PowerAction::Restart => "reboot",
            PowerAction::Shutdown => "poweroff",
        };
        let output = std::process::Command::new("/usr/bin/systemctl")
            .args(["--no-ask-password", operation])
            .output()
            .map_err(|error| format!("Cannot request {operation}: {error}"))?;
        if output.status.success() {
            Ok(false)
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

/// The phone's own first process, `native-init.c`, restarts the phone when the shell has
/// ended. If it finds this file then, it switches the phone off instead.
#[cfg(target_os = "linux")]
fn end_session(action: PowerAction, switch_off: Option<std::ffi::OsString>) -> Result<bool, String> {
    if action == PowerAction::Shutdown {
        let file = switch_off.ok_or("This phone cannot switch itself off yet. It can restart.")?;
        std::fs::write(file, b"").map_err(|error| format!("Cannot switch off: {error}"))?;
    }
    Ok(true)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn without_systemd_the_shell_ends_and_leaves_a_note_to_switch_off() {
        let file = std::env::temp_dir().join(format!("tabula-power-{}", std::process::id()));
        let note = || Some(file.clone().into_os_string());
        assert_eq!(end_session(PowerAction::Restart, note()), Ok(true));
        assert!(!file.exists());
        assert_eq!(end_session(PowerAction::Shutdown, note()), Ok(true));
        assert!(file.exists());
        std::fs::remove_file(file).unwrap();
        // An older boot image would restart the phone instead.
        assert!(end_session(PowerAction::Shutdown, None).is_err());
        assert!(end_session(PowerAction::Shutdown, Some("/nowhere/at/all".into())).is_err());
    }
}
