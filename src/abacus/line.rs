//! The text that is typed, with a cursor in it.

use super::catalog::{self, Entry};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    signs: Vec<char>,
    cursor: usize,
}

/// Signs that go on with the last answer when they come first. Minus may also begin a number.
const GOES_ON: [&str; 9] = ["+", "−", "×", "÷", "^", "²", "!", "%", "→"];

impl Line {
    pub fn new(text: &str) -> Self {
        let signs: Vec<char> = text.chars().collect();
        Self { cursor: signs.len(), signs }
    }

    pub fn text(&self) -> String {
        self.signs.iter().collect()
    }

    pub fn is_empty(&self) -> bool {
        self.signs.is_empty()
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn put(&mut self, text: &str) {
        let new: Vec<char> = text.chars().collect();
        let count = new.len();
        self.signs.splice(self.cursor..self.cursor, new);
        self.cursor += count;
    }

    /// The same where there may be an answer to go on with. A second minus takes it away again.
    pub fn put_after_answer(&mut self, text: &str) {
        if self.is_empty() && GOES_ON.contains(&text) {
            self.put("ans");
        } else if text == "−" && self.text() == "ans−" {
            self.clear();
        }
        self.put(text);
    }

    /// Takes away the sign before the cursor, and a function with its bracket as a whole.
    pub fn back(&mut self) {
        let mut from = self.cursor.saturating_sub(1);
        if self.signs.get(from) == Some(&'(') && from < self.cursor {
            let start = self.name_before(from);
            let name: String = self.signs[start..from].iter().collect();
            if catalog::find(&name).is_some() || matches!(name.as_str(), "√" | "∫" | "Σ") {
                from = start;
            }
        }
        self.signs.drain(from..self.cursor);
        self.cursor = from;
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn step(&mut self, by: isize) {
        self.go_to(self.cursor.saturating_add_signed(by));
    }

    pub fn go_to(&mut self, place: usize) {
        self.cursor = place.min(self.signs.len());
    }

    /// Where the name that ends there begins.
    fn name_before(&self, end: usize) -> usize {
        if end > 0 && matches!(self.signs[end - 1], '√' | '∫' | 'Σ') {
            return end - 1;
        }
        let signs = self.signs[..end].iter().rev().take_while(|sign| sign.is_alphanumeric()).count();
        // In 2sin( the number is not a part of it, in chi2cdf( it is.
        let digits = self.signs[end - signs..end].iter().take_while(|sign| sign.is_ascii_digit()).count();
        end - signs + digits
    }

    /// The function in whose brackets the cursor is.
    pub fn function(&self) -> Option<&'static Entry> {
        let mut depth = 0;
        for place in (0..self.cursor).rev() {
            match self.signs[place] {
                ')' | ']' | '}' => depth += 1,
                '[' | '{' if depth > 0 => depth -= 1,
                '(' if depth > 0 => depth -= 1,
                '(' => {
                    let name: String = self.signs[self.name_before(place)..place].iter().collect();
                    let name = match name.as_str() {
                        "√" => "sqrt",
                        "∫" => "integrate",
                        "Σ" => "sum",
                        name => name,
                    };
                    // Around it there may be another: in solve((x+1 it is solve.
                    if let Some(entry) = catalog::find(name) {
                        return Some(entry);
                    }
                }
                _ => {}
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signs_go_in_and_out_at_the_cursor() {
        let mut line = Line::new("2sin(");
        line.put("x");
        assert_eq!((line.text().as_str(), line.cursor()), ("2sin(x", 6));
        line.back();
        line.back();
        assert_eq!(line.text(), "2");
        line.put("×√(");
        line.back();
        assert_eq!(line.text(), "2×");
        line.step(-1);
        line.put("3");
        assert_eq!(line.text(), "23×");
        line.step(-9);
        line.back();
        line.step(9);
        line.back();
        assert_eq!(line.text(), "23");
        // A bracket after something else goes alone.
        let mut line = Line::new("3a(");
        line.back();
        assert_eq!(line.text(), "3a");
    }

    #[test]
    fn a_sign_that_comes_first_goes_on_with_the_answer() {
        let typed = |keys: &[&str]| {
            let mut line = Line::default();
            keys.iter().for_each(|key| line.put_after_answer(key));
            line.text()
        };
        assert_eq!(typed(&["+", "1"]), "ans+1");
        assert_eq!(typed(&["−", "5"]), "ans−5");
        assert_eq!(typed(&["−", "−", "5"]), "−5");
        assert_eq!(typed(&["3", "−", "5"]), "3−5");
    }

    #[test]
    fn the_function_around_the_cursor_is_found() {
        let found = |text: &str| Line::new(text).function().map(|entry| entry.name);
        assert_eq!(found("solve(x^2=(1+"), Some("solve"));
        assert_eq!(found("solve(sin(x)=1,"), Some("solve"));
        assert_eq!(found("∫({1,2"), Some("integrate"));
        assert_eq!(found("2∫(x"), Some("integrate"));
        assert_eq!(found("sin(x)+"), None);
        assert_eq!(found("(2+3"), None);
    }
}
