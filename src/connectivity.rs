use std::fs;
use std::path::Path;

fn has_entries(path: &Path) -> bool {
    fs::read_dir(path)
        .map(|mut entries| entries.next().is_some())
        .unwrap_or(false)
}

fn wifi_interface_present() -> bool {
    let interfaces = match fs::read_dir("/sys/class/net") {
        Ok(interfaces) => interfaces,
        Err(_) => return false,
    };

    interfaces
        .flatten()
        .any(|interface| interface.path().join("wireless").exists())
}

fn modem_interface_present() -> bool {
    if has_entries(Path::new("/sys/class/wwan")) {
        return true;
    }

    fs::read_dir("/dev")
        .map(|entries| {
            entries.flatten().any(|entry| {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                name.starts_with("cdc-wdm") || name.starts_with("wwan")
            })
        })
        .unwrap_or(false)
}

fn detected<'a>(present: bool, available: &'a str, absent: &'a str) -> &'a str {
    if present {
        available
    } else {
        absent
    }
}

pub fn status_report() -> String {
    let wifi = detected(
        wifi_interface_present(),
        "interface detected; service unverified",
        "no interface detected",
    );
    let bluetooth = detected(
        has_entries(Path::new("/sys/class/bluetooth")),
        "controller detected; service unverified",
        "no controller detected",
    );
    let sms = detected(
        modem_interface_present(),
        "modem interface detected; SMS unverified",
        "no modem interface detected",
    );
    let nfc = detected(
        has_entries(Path::new("/sys/bus/nfc/devices")),
        "device detected; protocol unverified",
        "no device detected",
    );

    format!("Wi-Fi: {wifi}\nBluetooth: {bluetooth}\nSMS: {sms} · NFC: {nfc}\nRCS: not implemented")
}

#[cfg(test)]
mod tests {
    use super::detected;

    #[test]
    fn detected_reports_presence_without_claiming_service_support() {
        assert_eq!(
            detected(
                true,
                "interface detected; service unverified",
                "no interface"
            ),
            "interface detected; service unverified"
        );
        assert_eq!(
            detected(
                false,
                "interface detected; service unverified",
                "no interface"
            ),
            "no interface"
        );
    }
}
