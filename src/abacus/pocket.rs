//! The pocket calculator. As on any simple one, each sign is worked out as soon as the next follows.

use super::eval::show;
use serde_json::{json, Value};

/// How many digits the display has.
pub const DIGITS: usize = 12;
/// What fits into the exponent of its display.
const LARGEST: f64 = 9.999_999_999_99e99;
const MOST_LINES: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sign {
    Plus,
    Minus,
    Times,
    Over,
}

impl Sign {
    pub fn text(self) -> &'static str {
        match self {
            Self::Plus => "+",
            Self::Minus => "−",
            Self::Times => "×",
            Self::Over => "÷",
        }
    }

    fn of(self, a: f64, b: f64) -> f64 {
        match self {
            Self::Plus => a + b,
            Self::Minus => a - b,
            Self::Times => a * b,
            Self::Over => a / b,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Digit(u8),
    Point,
    Sign(Sign),
    Equals,
    Percent,
    Root,
    Negate,
    Back,
    /// The number on the display only.
    ClearEntry,
    /// Everything but the memory.
    Clear,
    MemoryAdd,
    MemorySubtract,
    MemoryRecall,
    MemoryClear,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pocket {
    /// What is being typed. Empty while a result is shown.
    typed: String,
    shown: f64,
    /// The number and the sign that wait for the next one.
    waiting: Option<(f64, Sign)>,
    /// What = does again when it is pressed again.
    last: Option<(Sign, f64)>,
    /// The number on the display is new since the last sign.
    fresh: bool,
    memory: f64,
    failed: bool,
    /// What was calculated so far, above the display.
    line: String,
    /// Finished calculations, the newest last.
    pub tape: Vec<(String, f64)>,
}

impl Default for Pocket {
    fn default() -> Self {
        Self {
            typed: String::new(),
            shown: 0.0,
            waiting: None,
            last: None,
            fresh: true,
            memory: 0.0,
            failed: false,
            line: String::new(),
            tape: Vec::new(),
        }
    }
}

/// Binary numbers cannot hold 0.1, so what is beyond the 14th digit is an error and not a value.
fn tidy(value: f64) -> f64 {
    format!("{value:.13e}").parse().unwrap_or(value)
}

/// Puts commas between the thousands.
pub fn grouped(text: &str) -> String {
    let (sign, text) = text.strip_prefix('−').map_or(("", text), |rest| ("−", rest));
    let end = text.find(|sign: char| !sign.is_ascii_digit()).unwrap_or(text.len());
    let (whole, rest) = text.split_at(end);
    let mut out = sign.to_string();
    for (place, digit) in whole.chars().enumerate() {
        if place > 0 && (whole.len() - place) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    out + rest
}

impl Pocket {
    pub fn press(&mut self, key: Key) {
        if self.failed && !matches!(key, Key::Clear | Key::ClearEntry | Key::MemoryClear) {
            return;
        }
        match key {
            Key::Digit(digit) => {
                self.begin();
                let digits = self.typed.chars().filter(char::is_ascii_digit).count();
                if self.typed == "0" {
                    self.typed.clear();
                } else if self.typed == "−0" {
                    self.typed = "−".to_string();
                }
                if digits < DIGITS {
                    self.typed.push((b'0' + digit.min(9)) as char);
                }
                self.read();
            }
            Key::Point => {
                self.begin();
                if self.typed.is_empty() {
                    self.typed.push('0');
                }
                if !self.typed.contains('.') {
                    self.typed.push('.');
                }
                self.read();
            }
            Key::Back => {
                if !self.typed.is_empty() {
                    self.typed.pop();
                    if self.typed.is_empty() || self.typed == "−" {
                        self.typed = "0".to_string();
                    }
                    self.read();
                }
            }
            Key::Negate => {
                if self.typed.is_empty() {
                    self.change(-self.shown);
                } else {
                    self.typed = self.typed.strip_prefix('−').map_or_else(|| format!("−{}", self.typed), str::to_string);
                    self.read();
                }
            }
            Key::Root => self.change(self.shown.sqrt()),
            Key::Percent => {
                // 200 + 10 % adds a tenth of 200. 200 × 10 % is a tenth of it.
                let part = match self.waiting {
                    Some((base, Sign::Plus | Sign::Minus)) => base * self.shown / 100.0,
                    _ => self.shown / 100.0,
                };
                self.change(part);
            }
            Key::Sign(sign) => {
                if self.waiting.is_some() && !self.fresh {
                    // A second sign takes the place of the first.
                    let end = self.line.trim_end().char_indices().last().map_or(0, |(at, _)| at);
                    self.line.truncate(end);
                } else {
                    let shown = self.number();
                    if let Some((before, last)) = self.waiting.take() {
                        // The brackets show that what was there is worked out first.
                        let closes = matches!(last, Sign::Plus | Sign::Minus) && matches!(sign, Sign::Times | Sign::Over);
                        self.line = if closes { format!("({}{shown}) ", self.line) } else { format!("{}{shown} ", self.line) };
                        self.set(last.of(before, self.shown));
                    } else {
                        self.line = format!("{shown} ");
                    }
                }
                if !self.failed {
                    self.line = format!("{} {} ", self.line.trim_end(), sign.text());
                    self.waiting = Some((self.shown, sign));
                    self.rest();
                }
            }
            Key::Equals => {
                let shown = self.number();
                let (line, value) = match (self.waiting.take(), self.last) {
                    (Some((before, sign)), _) => {
                        self.last = Some((sign, self.shown));
                        (format!("{}{shown}", self.line), sign.of(before, self.shown))
                    }
                    (None, Some((sign, again))) => {
                        (format!("{shown} {} {}", sign.text(), grouped(&show(again, DIGITS))), sign.of(self.shown, again))
                    }
                    (None, None) => return,
                };
                self.set(value);
                self.line = format!("{line} =");
                if !self.failed {
                    self.tape.push((line, self.shown));
                    let over = self.tape.len().saturating_sub(MOST_LINES);
                    self.tape.drain(..over);
                }
                self.rest();
                self.fresh = true;
            }
            Key::ClearEntry if !self.failed => {
                self.typed = "0".to_string();
                self.read();
            }
            Key::Clear | Key::ClearEntry => {
                let (memory, tape) = (self.memory, std::mem::take(&mut self.tape));
                *self = Self { memory, tape, ..Self::default() };
            }
            Key::MemoryAdd | Key::MemorySubtract => {
                let way = if key == Key::MemoryAdd { self.shown } else { -self.shown };
                self.memory = tidy(self.memory + way);
                self.typed.clear();
            }
            Key::MemoryRecall => self.change(self.memory),
            Key::MemoryClear => self.memory = 0.0,
        }
    }

    /// A new number begins: after a result, also a new calculation.
    fn begin(&mut self) {
        if self.typed.is_empty() && self.waiting.is_none() {
            self.line.clear();
            self.last = None;
        }
        self.fresh = true;
    }

    fn read(&mut self) {
        self.shown = self.typed.replace('−', "-").parse().unwrap_or(0.0);
        self.fresh = true;
    }

    fn rest(&mut self) {
        self.typed.clear();
        self.fresh = false;
    }

    /// Puts a number in the place of the one on the display.
    fn change(&mut self, value: f64) {
        if self.waiting.is_none() {
            self.line.clear();
        }
        self.set(value);
        self.fresh = true;
    }

    fn set(&mut self, value: f64) {
        self.typed.clear();
        self.failed = !value.is_finite() || value.abs() > LARGEST;
        self.shown = if self.failed { 0.0 } else { tidy(value) };
    }

    fn number(&self) -> String {
        let text = grouped(&show(self.shown, DIGITS));
        if self.waiting.is_some() && text.starts_with('−') { format!("({text})") } else { text }
    }

    /// What the display says.
    pub fn display(&self) -> String {
        if self.failed {
            "Error".to_string()
        } else if self.typed.is_empty() {
            grouped(&show(self.shown, DIGITS))
        } else {
            grouped(&self.typed)
        }
    }

    pub fn line(&self) -> &str {
        &self.line
    }

    pub fn has_memory(&self) -> bool {
        self.memory != 0.0
    }

    /// Goes on with a number from the tape.
    pub fn take(&mut self, value: f64) {
        if !self.failed {
            self.change(value);
        }
    }

    pub fn write(&self) -> Value {
        json!({"shown": self.shown, "memory": self.memory, "tape": self.tape})
    }

    pub fn read_saved(saved: &Value) -> Self {
        let number = |name: &str| saved[name].as_f64().filter(|value| value.is_finite()).unwrap_or(0.0);
        let tape = serde_json::from_value(saved["tape"].clone()).unwrap_or_default();
        Self { shown: number("shown"), memory: number("memory"), tape, ..Self::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Presses keys: digits and signs, s for the root, n for ±, < for back, c for C, e for CE, and
    /// p, m, r, z for the memory.
    fn press(pocket: &mut Pocket, keys: &str) -> String {
        for key in keys.chars() {
            pocket.press(match key {
                '0'..='9' => Key::Digit(key as u8 - b'0'),
                '.' => Key::Point,
                '+' => Key::Sign(Sign::Plus),
                '-' => Key::Sign(Sign::Minus),
                '*' => Key::Sign(Sign::Times),
                '/' => Key::Sign(Sign::Over),
                '=' => Key::Equals,
                '%' => Key::Percent,
                's' => Key::Root,
                'n' => Key::Negate,
                '<' => Key::Back,
                'c' => Key::Clear,
                'e' => Key::ClearEntry,
                'p' => Key::MemoryAdd,
                'm' => Key::MemorySubtract,
                'r' => Key::MemoryRecall,
                'z' => Key::MemoryClear,
                other => panic!("{other}"),
            });
        }
        pocket.display()
    }

    fn after(keys: &str) -> String {
        press(&mut Pocket::default(), keys)
    }

    #[test]
    fn it_calculates_like_one_from_a_drawer() {
        for (keys, display) in [
            ("2+3*4=", "20"),
            ("7+8=", "15"),
            (".1+.2=", "0.3"),
            (".3-.1-.1-.1=", "0"),
            ("1/3*3=", "1"),
            ("200+10%=", "220"),
            ("200-10%=", "180"),
            ("200*10%=", "20"),
            ("9s", "3"),
            ("2+9s=", "5"),
            ("5+===", "20"),
            ("2*3===", "54"),
            ("5+3=*2=", "16"),
            ("5+3=7", "7"),
            ("5+3=7+1=", "8"),
            ("5+-3=", "2"),
            ("5*3n=", "−15"),
            ("5n+7=", "2"),
            ("12<3", "13"),
            ("1<", "0"),
            ("5+12e3=", "8"),
            ("1234567", "1,234,567"),
            ("1234567890123", "123,456,789,012"),
            ("999999999999+1=", "1E12"),
            ("1/3=", "0.333333333333"),
            ("0.050", "0.050"),
            ("..5", "0.5"),
            ("1/0=", "Error"),
            ("1/0=5+5=", "Error"),
            ("1/0=c5+5=", "10"),
            ("4ns", "Error"),
        ] {
            assert_eq!(after(keys), display, "{keys}");
        }
    }

    #[test]
    fn the_memory_survives_a_clear() {
        let mut pocket = Pocket::default();
        assert_eq!(press(&mut pocket, "5p3pc"), "0");
        assert!(pocket.has_memory());
        assert_eq!(press(&mut pocket, "2*r="), "16");
        assert_eq!(press(&mut pocket, "1mr"), "7");
        assert_eq!(press(&mut pocket, "zr"), "0");
        // A number that was added to the memory is finished.
        assert_eq!(press(&mut pocket, "12p3"), "3");
    }

    #[test]
    fn the_line_shows_in_which_order() {
        let mut pocket = Pocket::default();
        press(&mut pocket, "2+3*4");
        assert_eq!(pocket.line(), "(2 + 3) × ");
        press(&mut pocket, "=");
        assert_eq!(pocket.line(), "(2 + 3) × 4 =");
        assert_eq!(pocket.tape, [("(2 + 3) × 4".to_string(), 20.0)]);
        press(&mut pocket, "c2*3+4-5/6+");
        assert_eq!(pocket.line(), "(2 × 3 + 4 − 5) ÷ 6 + ");
        press(&mut pocket, "c5+-");
        assert_eq!(pocket.line(), "5 − ");
        press(&mut pocket, "c5-3n=");
        assert_eq!(pocket.tape.last().unwrap(), &("5 − (−3)".to_string(), 8.0));
    }

    #[test]
    fn it_remembers_what_was_on_it() {
        let mut pocket = Pocket::default();
        press(&mut pocket, "5p2*3=");
        let again = Pocket::read_saved(&pocket.write());
        assert_eq!((again.display(), again.has_memory(), again.tape), ("6".into(), true, pocket.tape));
        assert_eq!(Pocket::read_saved(&Value::Null), Pocket::default());
    }
}
