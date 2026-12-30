use std::fs;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Band {
    Green,
    Yellow,
    Red,
    Purple,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct State {
    pub percentage: u8,
    pub charging: bool,
}

pub fn display(state: Option<State>) -> (f32, Band) {
    match state {
        Some(State {
            percentage: value @ 0..=100,
            charging: true,
        }) => (f32::from(value) / 100.0, Band::Purple),
        Some(State {
            percentage: value @ 51..=100,
            ..
        }) => (f32::from(value) / 100.0, Band::Green),
        Some(State {
            percentage: value @ 20..=50,
            ..
        }) => (f32::from(value) / 100.0, Band::Yellow),
        Some(State {
            percentage: value @ 0..=19,
            ..
        }) => (f32::from(value) / 100.0, Band::Red),
        _ => (0.0, Band::Unknown),
    }
}

pub fn read_state(root: &Path) -> Result<Option<State>, String> {
    let devices = match fs::read_dir(root) {
        Ok(devices) => devices,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("Cannot read battery devices: {error}")),
    };
    let mut phone: Option<State> = None;
    let mut failure = None;
    for entry in devices {
        let device = entry.map_err(|error| format!("Cannot read battery entry: {error}"))?;
        match read_battery(&device.path()) {
            Ok(Some(state)) => {
                phone = Some(phone.map_or(state, |other| State {
                    percentage: other.percentage.min(state.percentage),
                    charging: other.charging || state.charging,
                }));
            }
            Ok(None) => {}
            Err(error) => failure = Some(error),
        }
    }
    // A supply that has just gone away does not hide the battery.
    match failure {
        Some(error) if phone.is_none() => Err(error),
        _ => Ok(phone),
    }
}

/// The state of a power supply, if it is a battery of the phone.
fn read_battery(path: &Path) -> Result<Option<State>, String> {
    let kind = fs::read_to_string(path.join("type"))
        .map_err(|error| format!("Cannot read {} battery type: {error}", path.display()))?;
    // Headsets, pens and mice have batteries too.
    let of_a_device = fs::read_to_string(path.join("scope"))
        .is_ok_and(|scope| scope.trim() == "Device");
    if kind.trim() != "Battery" || of_a_device {
        return Ok(None);
    }
    let value = fs::read_to_string(path.join("capacity"))
        .map_err(|error| format!("Cannot read {} battery capacity: {error}", path.display()))?;
    let percentage = value
        .trim()
        .parse::<u8>()
        .ok()
        .filter(|value| *value <= 100)
        .ok_or_else(|| format!("Invalid battery capacity in {}", path.display()))?;
    let status = fs::read_to_string(path.join("status"))
        .map_err(|error| format!("Cannot read {} battery status: {error}", path.display()))?;
    let charging = match status.trim() {
        "Charging" => true,
        "Discharging" | "Not charging" | "Full" | "Unknown" => false,
        _ => return Err(format!("Invalid battery status in {}", path.display())),
    };
    Ok(Some(State { percentage, charging }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    #[test]
    fn exact_color_boundaries_and_widths() {
        for (value, band) in [
            (0, Band::Red),
            (19, Band::Red),
            (20, Band::Yellow),
            (50, Band::Yellow),
            (51, Band::Green),
            (100, Band::Green),
        ] {
            let (fraction, actual) = display(Some(State {
                percentage: value,
                charging: false,
            }));
            assert_eq!(actual, band);
            assert_eq!(fraction, f32::from(value) / 100.0);
        }
        assert_eq!(display(None), (0.0, Band::Unknown));
        for charging in [false, true] {
            assert_eq!(
                display(Some(State {
                    percentage: 101,
                    charging
                })),
                (0.0, Band::Unknown)
            );
        }
    }

    #[test]
    fn charging_overrides_bands_and_width_grows_and_shrinks() {
        for percentage in [0, 15, 20, 50, 51, 80, 100, 80, 20, 0] {
            assert_eq!(
                display(Some(State {
                    percentage,
                    charging: true
                })),
                (f32::from(percentage) / 100.0, Band::Purple)
            );
        }
    }

    #[test]
    fn battery_reading_excludes_chargers_and_rejects_invalid_values() {
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "mobile-os-battery-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join("usb")).unwrap();
        fs::write(root.join("usb/type"), "USB\n").unwrap();
        assert_eq!(read_state(&root).unwrap(), None);
        fs::create_dir(root.join("battery")).unwrap();
        fs::write(root.join("battery/type"), "Battery\n").unwrap();
        fs::write(root.join("battery/capacity"), "42\n").unwrap();
        for (status, charging) in [
            ("Charging\n", true),
            ("Discharging\n", false),
            ("Full\n", false),
            ("Not charging\n", false),
            ("Unknown\n", false),
        ] {
            fs::write(root.join("battery/status"), status).unwrap();
            assert_eq!(
                read_state(&root).unwrap(),
                Some(State {
                    percentage: 42,
                    charging
                })
            );
        }
        fs::write(root.join("battery/status"), "invalid").unwrap();
        assert!(read_state(&root).is_err());
        fs::remove_file(root.join("battery/status")).unwrap();
        assert!(read_state(&root).is_err());
        fs::write(root.join("battery/status"), "Charging").unwrap();
        fs::write(root.join("battery/capacity"), "101").unwrap();
        assert!(read_state(&root).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn other_supplies_do_not_hide_the_battery_of_the_phone() {
        let root = std::env::temp_dir().join(format!("mobile-os-supplies-{}", std::process::id()));
        for (supply, file, text) in [
            ("battery", "type", "Battery\n"),
            ("battery", "scope", "System\n"),
            ("battery", "capacity", "80\n"),
            ("battery", "status", "Discharging\n"),
            ("headset", "type", "Battery\n"),
            ("headset", "scope", "Device\n"),
            ("headset", "capacity", "5\n"),
            ("headset", "status", "Charging\n"),
        ] {
            fs::create_dir_all(root.join(supply)).unwrap();
            fs::write(root.join(supply).join(file), text).unwrap();
        }
        // This one goes away while it is read.
        fs::create_dir(root.join("adapter")).unwrap();
        let state = read_state(&root);
        fs::remove_dir_all(root).unwrap();
        assert_eq!(state, Ok(Some(State { percentage: 80, charging: false })));
    }
}
