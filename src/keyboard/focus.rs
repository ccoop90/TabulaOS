//! Which field has the cursor, and whether the keyboard is to be seen.

#[derive(Default)]
pub struct InputState {
    pub visible: bool,
    pub target: String,
    dismissed: String,
    manual: bool,
}

impl InputState {
    pub fn select(&mut self, target: String) {
        self.dismissed.clear();
        self.target = target;
        self.visible = !self.target.is_empty();
    }

    pub fn follow(&mut self, target: String) {
        if self.manual {
            self.target = target;
            return;
        }
        if target != self.target {
            self.dismissed.clear();
            self.target = target;
            self.visible = !self.target.is_empty();
        }
        if !self.target.is_empty() && self.dismissed != self.target {
            self.visible = true;
        }
    }

    pub fn hide(&mut self) {
        self.manual = false;
        self.dismissed = self.target.clone();
        self.visible = false;
    }

    pub fn toggle(&mut self) {
        if self.visible {
            self.hide();
        } else {
            self.dismissed.clear();
            self.manual = true;
            self.visible = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn focus_shows_keyboard_and_blur_hides_it() {
        let mut keyboard = InputState::default();
        keyboard.follow("name".into());
        assert!(keyboard.visible);
        keyboard.follow(String::new());
        assert!(!keyboard.visible);
    }
    #[test]
    fn dismissal_persists_until_focus_changes() {
        let mut keyboard = InputState::default();
        keyboard.follow("name".into());
        keyboard.hide();
        keyboard.follow("name".into());
        assert!(!keyboard.visible);
        keyboard.follow("password".into());
        assert!(keyboard.visible);
    }
    #[test]
    fn selecting_the_same_field_reopens_a_dismissed_keyboard() {
        let mut keyboard = InputState::default();
        keyboard.select("name".into());
        keyboard.hide();
        keyboard.follow("name".into());
        assert!(!keyboard.visible);
        keyboard.select("name".into());
        assert!(keyboard.visible);
    }
    #[test]
    fn manual_toggle_works_without_accessibility() {
        let mut keyboard = InputState::default();
        keyboard.toggle();
        keyboard.follow(String::new());
        assert!(keyboard.visible);
        keyboard.follow("field".into());
        keyboard.follow(String::new());
        assert!(keyboard.visible);
        keyboard.toggle();
        assert!(!keyboard.visible);
    }
}

/// What the host of a GTK app writes down.
#[derive(Debug, PartialEq, Eq)]
pub struct NativeInputFocus {
    pub serial: u64,
    pub editable: bool,
    /// As for the keyboard, or "private" for a text that it may not remember.
    pub kind: &'static str,
    pub empty: bool,
}

impl NativeInputFocus {
    pub fn parse(state: &str) -> Result<Self, String> {
        let fields: Vec<_> = state.split_whitespace().collect();
        if fields.len() != 5 {
            return Err("Invalid native keyboard focus state".into());
        }
        let serial = fields[0]
            .parse()
            .map_err(|_| "Invalid native focus serial")?;
        let answer = |place: usize| match fields[place] {
            "0" => Ok(false),
            "1" => Ok(true),
            _ => Err("Invalid native editable state"),
        };
        let window: u64 = fields[2]
            .parse()
            .map_err(|_| "Invalid native input window")?;
        if window <= 1 {
            return Err("Invalid native input window".into());
        }
        let kind = ["text", "private", "search", "password"]
            .into_iter()
            .find(|kind| *kind == fields[3])
            .ok_or("Invalid kind of native field")?;
        Ok(Self { serial, editable: answer(1)?, kind, empty: answer(4)? })
    }
}

#[cfg(test)]
mod focus_tests {
    use super::*;
    #[test]
    fn focus_ipc_tells_about_the_field_and_not_what_is_in_it() {
        assert_eq!(
            NativeInputFocus::parse("4 1 39845924 text 1").unwrap(),
            NativeInputFocus { serial: 4, editable: true, kind: "text", empty: true }
        );
        assert!(!NativeInputFocus::parse("5 0 39845924 text 0").unwrap().editable);
        assert_eq!(NativeInputFocus::parse("5 1 39845924 password 0").unwrap().kind, "password");
    }
    #[test]
    fn invalid_native_focus_is_explicitly_rejected() {
        for state in [
            "",
            "4 1 123",
            "4 2 123 text 0",
            "4 1 0 text 0",
            "4 1 1 text 0",
            "4 1 -3 text 0",
            "x 1 123 text 0",
            "4 1 123 secret 0",
            "4 1 123 text 0 extra",
        ] {
            assert!(NativeInputFocus::parse(state).is_err(), "{state}");
        }
    }
}
