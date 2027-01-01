//! Where the keys are. All measures are in 480ths of the keyboard's width.

pub const WIDTH: f32 = 480.0;
/// The row with the offers, above the keys.
pub const STRIP: f32 = 46.0;
pub const DIGITS: f32 = 48.0;
/// Between the last row and the edge.
pub const FOOT: f32 = 6.0;
/// Most keys are this wide, with their part of the gaps.
pub const KEY: f32 = 48.0;
/// The buttons at both ends of the strip.
pub const SIDE: f32 = 46.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn inset(self, x: f32, y: f32) -> Self {
        Self::new(self.x + x, self.y + y, (self.w - 2.0 * x).max(0.0), (self.h - 2.0 * y).max(0.0))
    }

    pub fn middle(self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    /// The square of the distance to the nearest edge, 0 inside.
    fn off(self, x: f32, y: f32) -> f32 {
        let across = (self.x - x).max(x - self.x - self.w).max(0.0);
        let down = (self.y - y).max(y - self.y - self.h).max(0.0);
        across * across + down * down
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    Letters,
    Signs,
    MoreSigns,
    Numbers,
    Emoji,
    Editing,
    Habits,
}

/// A button that edits the text in the app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edit {
    Left,
    Right,
    Up,
    Down,
    Start,
    End,
    Select,
    SelectAll,
    Cut,
    Copy,
    Paste,
    Undo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Habit {
    Correct,
    Suggest,
    Capitals,
    Glide,
    Digits,
    Vibrate,
    Popups,
    Height,
    Forget,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Letter(char),
    Sign(&'static str),
    Space,
    Enter,
    Backspace,
    Shift,
    Page(Page),
    Edit(Edit),
    Habit(Habit),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Key {
    pub act: Act,
    /// The whole area that belongs to the key. There is no gap between two keys.
    pub area: Rect,
}

impl Key {
    /// Whether it types something, so that the next finger may come before this one goes.
    pub fn types(&self) -> bool {
        matches!(self.act, Act::Letter(_) | Act::Sign(_) | Act::Space)
    }
}

const ROWS: [&str; 3] = ["qwertyuiop", "asdfghjkl", "zxcvbnm"];

/// What a long press offers besides the key itself. The first is the one that the key shows.
pub fn others(act: Act, digits: bool) -> &'static str {
    match act {
        Act::Letter(letter) => match letter {
            // Digits with a row of their own are not needed here.
            'q' if !digits => "1",
            'w' if !digits => "2",
            'e' if digits => "éèêëēę",
            'e' => "3éèêëēę",
            'r' if !digits => "4",
            't' if digits => "þ",
            't' => "5þ",
            'y' if digits => "ýÿ",
            'y' => "6ýÿ",
            'u' if digits => "úùûüū",
            'u' => "7úùûüū",
            'i' if digits => "íìîïī",
            'i' => "8íìîïī",
            'o' if digits => "óòôõöøœ",
            'o' => "9óòôõöøœ",
            'p' if !digits => "0",
            'a' => "@áàâãäåæ",
            's' => "#ßśš",
            'd' => "$ð",
            'f' => "_",
            'g' => "&",
            'h' => "-",
            'j' => "+",
            'k' => "(",
            'l' => ")ł",
            'z' => "*žźż",
            'x' => "\"",
            'c' => "'çćč",
            'v' => ":",
            'b' => ";",
            'n' => "!ñń",
            'm' => "?",
            _ => "",
        },
        Act::Sign(sign) => match sign {
            "." => "?!,'\":;-@/…",
            "," => "⚙",
            "/" => "\\|",
            ":" => "/;",
            "-" => "–—_",
            "+" => "±",
            "(" => "[{<",
            ")" => "]}>",
            "\"" => "“”„«»",
            "'" => "‘’‚",
            "!" => "¡",
            "?" => "¿",
            "$" => "€£¥¢₽₹",
            "1" => "¹½⅓¼⅛",
            "2" => "²⅔",
            "3" => "³¾⅜",
            "4" => "⁴",
            "0" => "⁰∅",
            "%" => "‰",
            "*" => "†‡★",
            "=" => "≠≈∞",
            "#" => "№",
            "•" => "♪♥♠♦♣",
            "<" => "≤«‹",
            ">" => "≥»›",
            _ => "",
        },
        _ => "",
    }
}

/// How many rows above the last one a page has, and how high everything is.
pub fn height(row: f32, digits: bool) -> f32 {
    STRIP + if digits { DIGITS } else { 0.0 } + 4.0 * row + FOOT
}

fn line(keys: &mut Vec<Key>, y: f32, h: f32, acts: &[(Act, f32)]) {
    let wide: f32 = acts.iter().map(|(_, width)| width).sum();
    let mut x = (WIDTH - wide) / 2.0;
    for (act, width) in acts {
        keys.push(Key { act: *act, area: Rect::new(x, y, *width, h) });
        x += width;
    }
}

/// The keys of a page. `comma` is what the key beside the page key types, which depends on the
/// field. `digits` adds a row with digits to the letters.
pub fn keys(page: Page, row: f32, digits: bool, comma: &'static str) -> Vec<Key> {
    use Act::{Backspace, Enter, Letter, Shift, Sign, Space};
    let mut keys = Vec::with_capacity(48);
    let mut top = STRIP;
    let all = height(row, digits) - STRIP - FOOT;
    let signs = |signs: &'static str, width: f32| signs.split(' ').map(move |sign| (Sign(sign), width));
    let wide = 72.0;
    let end = 66.0;
    match page {
        Page::Letters => {
            if digits {
                line(&mut keys, top, DIGITS, &signs("1 2 3 4 5 6 7 8 9 0", KEY).collect::<Vec<_>>());
                top += DIGITS;
            }
            for (place, letters) in ROWS.into_iter().enumerate() {
                let mut acts: Vec<_> = letters.chars().map(|letter| (Letter(letter), KEY)).collect();
                if place == 2 {
                    acts.insert(0, (Shift, wide));
                    acts.push((Backspace, wide));
                }
                line(&mut keys, top + place as f32 * row, row, &acts);
            }
            line(&mut keys, top + 3.0 * row, row, &[
                (Act::Page(Page::Signs), end), (Sign(comma), KEY), (Act::Page(Page::Emoji), KEY),
                (Space, WIDTH - 2.0 * end - 3.0 * KEY), (Sign("."), KEY), (Enter, end),
            ]);
        }
        Page::Signs | Page::MoreSigns => {
            let row = all / 4.0;
            let more = page == Page::MoreSigns;
            let rows = if more {
                ["~ ` | • √ π ÷ × § ∆", "£ ¢ € ¥ ^ ° = { } \\", "% © ® ™ ✓ [ ]"]
            } else {
                ["1 2 3 4 5 6 7 8 9 0", "@ # $ _ & - + ( ) /", "* \" ' : ; ! ?"]
            };
            for (place, row_signs) in rows.into_iter().enumerate() {
                let mut acts: Vec<_> = signs(row_signs, KEY).collect();
                if place == 2 {
                    acts.insert(0, (Act::Page(if more { Page::Signs } else { Page::MoreSigns }), wide));
                    acts.push((Backspace, wide));
                }
                line(&mut keys, top + place as f32 * row, row, &acts);
            }
            line(&mut keys, top + 3.0 * row, row, &[
                (Act::Page(Page::Letters), end), (Sign(if more { "<" } else { "," }), KEY),
                (if more { Sign(">") } else { Act::Page(Page::Numbers) }, KEY),
                (Space, WIDTH - 2.0 * end - 3.0 * KEY), (Sign("."), KEY), (Enter, end),
            ]);
        }
        Page::Numbers => {
            let (row, width) = (all / 4.0, WIDTH / 5.0);
            let rows = [
                [Sign("-"), Sign("1"), Sign("2"), Sign("3"), Backspace],
                [Sign("+"), Sign("4"), Sign("5"), Sign("6"), Space],
                [Sign(":"), Sign("7"), Sign("8"), Sign("9"), Sign(".")],
                [Act::Page(Page::Letters), Sign("*"), Sign("0"), Sign("#"), Enter],
            ];
            for (place, acts) in rows.into_iter().enumerate() {
                line(&mut keys, top + place as f32 * row, row, &acts.map(|act| (act, width)));
            }
        }
        Page::Emoji => {
            let row = all / 4.0;
            line(&mut keys, top + 3.0 * row, row, &[
                (Act::Page(Page::Letters), end), (Space, WIDTH - 2.0 * end - wide), (Backspace, wide), (Enter, end),
            ]);
        }
        Page::Editing => {
            let (row, width) = (all / 4.0, WIDTH / 4.0);
            let rows = [
                [Edit::SelectAll, Edit::Up, Edit::Undo, Edit::Cut],
                [Edit::Left, Edit::Select, Edit::Right, Edit::Copy],
                [Edit::Start, Edit::Down, Edit::End, Edit::Paste],
            ];
            for (place, acts) in rows.into_iter().enumerate() {
                line(&mut keys, top + place as f32 * row, row, &acts.map(|edit| (Act::Edit(edit), width)));
            }
            let last = [Act::Page(Page::Letters), Space, Backspace, Enter];
            line(&mut keys, top + 3.0 * row, row, &last.map(|act| (act, width)));
        }
        Page::Habits => {
            let (row, width) = (all / 5.0, WIDTH / 2.0);
            let rows = [
                [Habit::Correct, Habit::Suggest], [Habit::Capitals, Habit::Glide], [Habit::Digits, Habit::Popups],
                [Habit::Vibrate, Habit::Height],
            ];
            for (place, acts) in rows.into_iter().enumerate() {
                line(&mut keys, top + place as f32 * row, row, &acts.map(|habit| (Act::Habit(habit), width)));
            }
            let last = [Act::Page(Page::Letters), Act::Habit(Habit::Forget)];
            line(&mut keys, top + 4.0 * row, row, &last.map(|act| (act, width)));
        }
    }
    keys
}

/// The key under a finger, or the nearest one below the strip.
pub fn key_at(keys: &[Key], x: f32, y: f32) -> Option<&Key> {
    keys.iter().min_by(|a, b| a.area.off(x, y).total_cmp(&b.area.off(x, y)))
}

/// The middles of the letters a to z.
pub fn letters(keys: &[Key]) -> Option<[(f32, f32); 26]> {
    let mut letters = [None; 26];
    for key in keys {
        if let Act::Letter(letter @ 'a'..='z') = key.act {
            letters[letter as usize - 'a' as usize] = Some(key.area.middle());
        }
    }
    let mut middles = [(0.0, 0.0); 26];
    for (middle, letter) in middles.iter_mut().zip(letters) {
        *middle = letter?;
    }
    Some(middles)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_fill_their_page_without_gaps_or_overlaps() {
        for page in [Page::Letters, Page::Signs, Page::MoreSigns, Page::Numbers, Page::Editing, Page::Habits] {
            for digits in [false, true] {
                let keys = keys(page, 64.0, digits, ",");
                let bottom = keys.iter().map(|key| key.area.y + key.area.h).fold(0.0, f32::max);
                assert!((bottom + FOOT - height(64.0, digits)).abs() < 0.1, "{page:?}");
                let filled: f32 = keys.iter().map(|key| key.area.w * key.area.h).sum();
                let whole = WIDTH * (height(64.0, digits) - STRIP - FOOT);
                // Only the second row of letters is narrower.
                let missing = if page == Page::Letters { 48.0 * 64.0 } else { 0.0 };
                assert!((filled + missing - whole).abs() < 1.0, "{page:?}: {filled} of {whole}");
            }
        }
    }

    #[test]
    fn a_finger_beside_a_key_still_hits_it() {
        let keys = keys(Page::Letters, 64.0, false, ",");
        assert_eq!(key_at(&keys, 2.0, STRIP + 90.0).unwrap().act, Act::Letter('a'));
        assert_eq!(key_at(&keys, 478.0, STRIP + 90.0).unwrap().act, Act::Letter('l'));
        assert_eq!(key_at(&keys, 200.0, 9999.0).unwrap().act, Act::Space);
        assert_eq!(letters(&keys).unwrap()[0], (48.0, STRIP + 96.0));
        assert!(letters(&super::keys(Page::Signs, 64.0, false, ",")).is_none());
    }

    #[test]
    fn a_page_has_every_sign_of_an_american_keyboard() {
        let keys: Vec<Key> = [Page::Signs, Page::MoreSigns]
            .into_iter()
            .flat_map(|page| keys(page, 64.0, false, ","))
            .collect();
        for sign in (b'!'..=b'~').map(char::from).filter(|sign| !sign.is_ascii_alphabetic()) {
            assert!(keys.iter().any(|key| matches!(key.act, Act::Sign(text) if text == sign.to_string())), "{sign}");
        }
    }
}
