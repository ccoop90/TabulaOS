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
