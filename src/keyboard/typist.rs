//! Turns taps and drawn words into text, as a typist who knows the language would.
//!
//! What is typed goes to the app at once. A correction takes the word back and types another.

use super::glide::{self, Point};
use super::words::{capital, exact, key, Tap, Words, BEGIN};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// Two taps within this time belong together.
const DOUBLE: Duration = Duration::from_millis(350);
const DOUBLE_SPACE: Duration = Duration::from_millis(900);
const MOST_KNOWN: usize = 240;
/// A word is replaced up to this cost, and a long one a little above it.
const REPLACE: f32 = 7.2;
const REPLACE_LETTER: f32 = 0.35;
/// How much of it is for being a rare word. What was typed counts more.
const RARE: f32 = 0.4;
/// Who writes a capital in the middle of a sentence means a name.
const NAME: f32 = 3.0;
pub const OFFERS: usize = 3;

/// What a field is for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Text,
    /// Names, where each word has a capital.
    Names,
    Search,
    /// An address of the web, or words to search for.
    Address,
    /// Letters that mean nothing, such as the name of a network.
    Plain,
    Email,
    Password,
    Number,
    Phone,
}

impl Kind {
    pub fn from_name(name: &str) -> Self {
        match name {
            "names" => Self::Names,
            "search" => Self::Search,
            "url" => Self::Address,
            "email" => Self::Email,
            "password" => Self::Password,
            "number" => Self::Number,
            "phone" => Self::Phone,
            "text" => Self::Text,
            _ => Self::Plain,
        }
    }

    /// Whether words are written here.
    pub fn has_words(self) -> bool {
        matches!(self, Self::Text | Self::Names | Self::Search | Self::Address)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Field {
    pub kind: Kind,
    /// Whether nothing stands in it. Otherwise nobody knows what stands before the cursor.
    pub empty: bool,
    /// Whether words that are written here may be remembered.
    pub learn: bool,
}

/// What the app gets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Out {
    Type(String),
    /// So many times Backspace.
    Erase(usize),
    Press { key: Press, shift: bool, control: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    Enter,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    Letter(char),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shift {
    #[default]
    Off,
    /// For one letter; `true` if the sentence asks for it and not the user.
    Once(bool),
    Locked,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub text: String,
    /// What was typed, which a correction would replace.
    pub typed: bool,
    /// What a space would take.
    pub best: bool,
}

/// What Backspace takes back as a whole.
enum Undo {
    Correction { typed: String, fixed: String, after: String },
    Drawn(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Habits {
    pub correct: bool,
    pub suggest: bool,
    pub capitals: bool,
}

pub struct Typist {
    pub words: Words,
    pub habits: Habits,
    emoji: HashMap<String, String>,
    field: Field,
    /// What stands before the cursor, as far as it is known, with the word that is being typed.
    before: String,
    /// Whether that is all.
    whole: bool,
    /// The letters of this word, with where the finger was.
    word: Vec<(char, Option<Tap>)>,
    /// A space comes before the next word.
    gap: bool,
    undo: Option<Undo>,
    /// The user has taken back the correction of this word.
    kept: String,
    /// A word that counts as written once the user goes on: the word, the one before, and
    /// whether the user insisted.
    written: Option<(String, Option<String>, bool)>,
    shift: Shift,
    last_shift: Option<Instant>,
    last_space: Option<Instant>,
    offers: Vec<Offer>,
    /// The offers replace this drawn word.
    drawn: Option<String>,
    out: Vec<Out>,
}

fn in_word(letter: char) -> bool {
    letter.is_alphanumeric() || letter == '\'' || letter == '’'
}

/// Writes a word as the typed one is written.
fn dress(word: &str, like: &str) -> String {
    let mut letters = like.chars().filter(|letter| letter.is_alphabetic());
    let first = letters.next().is_some_and(char::is_uppercase);
    let count = like.chars().filter(|letter| letter.is_alphabetic()).count();
    if first && count > 1 && letters.all(char::is_uppercase) {
        word.to_uppercase()
    } else if first {
        capital(word)
    } else {
        word.to_string()
    }
}

/// The last word of a text whose end is a word or the space behind one. Empty at the beginning of a
/// sentence.
fn last_word(text: &str, whole: bool) -> Option<String> {
    let trimmed = text.trim_end_matches([' ', '\u{a0}']);
    if trimmed.is_empty() {
        return whole.then(String::new);
    }
    if trimmed.ends_with(['.', '!', '?', '\n']) {
        return Some(String::new());
    }
    let start = trimmed.rfind(|letter| !in_word(letter)).map_or(0, |place| place + trimmed[place..].chars().next().map_or(1, char::len_utf8));
    let word = &trimmed[start..];
    (!word.is_empty() && (start > 0 || whole)).then(|| word.to_string())
}

impl Typist {
    pub fn new(words: Words, emoji: HashMap<String, String>) -> Self {
        Self {
            words,
            habits: Habits { correct: true, suggest: true, capitals: true },
            emoji,
            field: Field::default(),
            before: String::new(),
            whole: false,
            word: Vec::new(),
            gap: false,
            undo: None,
            kept: String::new(),
            written: None,
            shift: Shift::Off,
            last_shift: None,
            last_space: None,
            offers: Vec::new(),
            drawn: None,
            out: Vec::new(),
        }
    }

    pub fn field(&self) -> Field {
        self.field
    }

    pub fn shift(&self) -> Shift {
        self.shift
    }

    pub fn offers(&self) -> &[Offer] {
        &self.offers
    }

    pub fn take_out(&mut self) -> Vec<Out> {
        std::mem::take(&mut self.out)
    }

    /// The cursor is in another field.
    pub fn enter_field(&mut self, field: Field) {
        self.settle();
        self.field = field;
        self.shift = Shift::Off;
        self.start_over(field.empty);
    }

    /// The field has been emptied, such as by sending a message.
    pub fn cleared(&mut self) {
        self.settle();
        self.start_over(true);
    }

    /// The cursor has gone somewhere else.
    pub fn moved(&mut self) {
        self.settle();
        self.start_over(false);
    }

    /// Whether the keyboard believes that something stands in the field.
    pub fn has_text(&self) -> bool {
        !self.whole || !self.before.is_empty()
    }

    fn start_over(&mut self, whole: bool) {
        self.before.clear();
        self.whole = whole;
        self.word.clear();
        self.gap = false;
        self.undo = None;
        self.drawn = None;
        self.kept.clear();
        self.refresh();
    }

    /// Habits have changed.
    pub fn refresh(&mut self) {
        self.choose_shift();
        self.look_up();
    }

    fn choose_shift(&mut self) {
        if matches!(self.shift, Shift::Off | Shift::Once(true)) {
            self.shift = if self.wants_capital() { Shift::Once(true) } else { Shift::Off };
        }
    }

    fn wants_capital(&self) -> bool {
        if !self.habits.capitals || !self.word.is_empty() {
            return false;
        }
        let spaced = self.gap || self.before.ends_with(char::is_whitespace);
        match self.field.kind {
            Kind::Names => spaced || self.whole && self.before.is_empty(),
            Kind::Text => {
                let text = self.before.trim_end();
                if text.is_empty() {
                    return self.whole || self.before.ends_with('\n');
                }
                let text = text.trim_end_matches(['"', '”', ')', '\'']);
                self.before.trim_end_matches(' ').ends_with('\n') || spaced && text.ends_with(['.', '!', '?'])
            }
            _ => false,
        }
    }

    pub fn press_shift(&mut self, now: Instant) {
        let double = self.last_shift.is_some_and(|last| now.duration_since(last) < DOUBLE);
        self.shift = match self.shift {
            Shift::Locked => Shift::Off,
            _ if double => Shift::Locked,
            Shift::Off => Shift::Once(false),
            Shift::Once(_) => Shift::Off,
        };
        self.last_shift = if double { None } else { Some(now) };
    }

    fn write(&mut self, text: &str) {
        self.before.push_str(text);
        if self.before.len() > MOST_KNOWN {
            let cut = (self.before.len() - MOST_KNOWN / 2..).find(|place| self.before.is_char_boundary(*place)).unwrap_or(0);
            self.before.drain(..cut);
            self.whole = false;
        }
        if let Some(Out::Type(last)) = self.out.last_mut() {
            last.push_str(text);
        } else {
            self.out.push(Out::Type(text.to_string()));
        }
    }

    fn erase(&mut self, count: usize) {
        if count == 0 {
            return;
        }
        for _ in 0..count {
            self.before.pop();
        }
        self.out.push(Out::Erase(count));
    }

    /// Replaces what stands before the cursor, and leaves alone what both have in common.
    fn replace(&mut self, old: &str, new: &str) {
        let same: usize = old.chars().zip(new.chars()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum();
        self.erase(old[same..].chars().count());
        if !new[same..].is_empty() {
            self.write(&new[same..]);
        }
    }

    fn typed(&self) -> String {
        self.word.iter().map(|(letter, _)| letter).collect()
    }

    /// The word before the one that is being typed.
    fn context(&self) -> Option<String> {
        let length: usize = self.word.iter().map(|(letter, _)| letter.len_utf8()).sum();
        last_word(&self.before[..self.before.len() - length.min(self.before.len())], self.whole)
    }

    /// The user goes on, so the last word was meant.
    fn settle(&mut self) {
        if let Some((word, before, sure)) = self.written.take() {
            if self.field.learn {
                self.words.learn(&word, before.as_deref(), sure);
            }
        }
    }

    fn note(&mut self, word: String, before: Option<String>, sure: bool) {
        self.settle();
        // Only the sentence has given it its capital.
        let low = word.to_lowercase();
        let word = if before.as_deref() == Some("") && self.words.knows(&low) { low } else { word };
        self.written = Some((word, before, sure));
    }

    fn fill_gap(&mut self) {
        if std::mem::take(&mut self.gap) {
            self.write(" ");
        }
    }

    /// A letter or digit, with where the finger was. Shift applies to it.
    pub fn letter(&mut self, letter: char, tap: Option<Tap>) {
        self.settle();
        self.undo = None;
        self.drawn = None;
        self.fill_gap();
        let letter = if self.shift == Shift::Off { letter } else { letter.to_uppercase().next().unwrap_or(letter) };
        if matches!(self.shift, Shift::Once(_)) {
            self.shift = Shift::Off;
        }
        let plain = || key(&letter.to_string()).and_then(|key| key.bytes().next()).map(exact);
        // A word that began before the cursor came here is not known as a whole.
        self.word.push((letter, tap.or_else(plain)));
        self.write(&letter.to_string());
        self.refresh();
    }

    /// Anything else that is typed as it is, such as punctuation or an emoji.
    pub fn sign(&mut self, text: &str) {
        let sign = text.chars().next().unwrap_or(' ');
        if matches!(text, "'" | "’") && !self.word.is_empty() {
            self.word.push((sign, None));
            self.write(text);
            return self.refresh();
        }
        self.settle();
        self.undo = None;
        let closes = matches!(text, "." | "," | "!" | "?" | ";" | ":" | ")" | "…");
        if closes || matches!(text, "\"" | ")") {
            self.finish_word(text);
        } else {
            self.finish_typed();
        }
        if self.gap && !closes {
            let joins = matches!(text, "-" | "/" | "'" | "’" | "@" | "_" | "%" | "\"" | "*");
            if joins {
                self.gap = false;
            } else {
                self.fill_gap();
            }
        }
        self.write(text);
        // In "example.com" no word follows the point.
        self.gap &= self.field.kind != Kind::Address;
        self.drawn = None;
        self.refresh();
    }

    pub fn space(&mut self, now: Instant) {
        self.settle();
        let double = self.last_space.take().is_some_and(|last| now.duration_since(last) < DOUBLE_SPACE);
        let ends = |text: &str| {
            let mut letters = text.chars().rev();
            letters.next() == Some(' ') && letters.next().is_some_and(|letter| letter.is_alphanumeric() || "\"')”".contains(letter))
        };
        if self.gap {
            self.undo = None;
            self.fill_gap();
        } else if double && self.field.kind == Kind::Text && self.word.is_empty() && ends(&self.before) {
            self.undo = None;
            self.erase(1);
            self.write(". ");
            self.drawn = None;
            return self.refresh();
        } else {
            self.undo = None;
            self.finish_word(" ");
            self.write(" ");
        }
        self.drawn = None;
        self.last_space = Some(now);
        self.refresh();
    }

    pub fn enter(&mut self) {
        self.settle();
        self.finish_typed();
        self.settle();
        self.undo = None;
        self.gap = false;
        self.drawn = None;
        self.before.push('\n');
        self.out.push(Out::Press { key: Press::Enter, shift: false, control: false });
        if self.field.kind != Kind::Text {
            // It has sent the field off.
            self.before.clear();
            self.whole = false;
        }
        self.refresh();
    }

    /// Keys that move the cursor or change the text in the app.
    pub fn press(&mut self, key: Press, shift: bool, control: bool) {
        self.moved();
        self.out.push(Out::Press { key, shift, control });
    }

    pub fn backspace(&mut self) {
        self.written = None;
        self.last_space = None;
        let gap = std::mem::take(&mut self.gap);
        self.drawn = None;
        match self.undo.take() {
            Some(Undo::Correction { typed, fixed, after }) if self.before.ends_with(&format!("{fixed}{after}")) => {
                self.replace(&format!("{fixed}{after}"), &format!("{typed}{after}"));
                let context = last_word(&self.before[..self.before.len() - typed.len() - after.len()], self.whole);
                self.kept = typed.clone();
                self.written = Some((typed, context, true));
                self.refresh();
                return;
            }
            Some(Undo::Drawn(word)) if gap && self.before.ends_with(&word) => {
                self.erase(word.chars().count());
                self.refresh();
                return;
            }
            _ => {}
        }
        let simple = self.before.chars().next_back().is_some_and(|letter| (letter as u32) < 0x2000);
        self.out.push(Out::Erase(1));
        if simple {
            self.before.pop();
            self.resume();
        } else {
            // Who knows how much of an emoji the app takes away.
            self.before.clear();
            self.whole = false;
            self.word.clear();
        }
        self.refresh();
    }

    /// The whole word before the cursor, with the spaces behind it.
    pub fn erase_word(&mut self) {
        let text = self.before.trim_end();
        let word = text.chars().rev().take_while(|letter| in_word(*letter)).count().max(usize::from(!text.is_empty()));
        let count = self.before.chars().count() - text.chars().count() + word;
        if count == 0 {
            return self.backspace();
        }
        self.written = None;
        self.undo = None;
        self.drawn = None;
        self.gap = false;
        self.erase(count);
        self.word.clear();
        self.refresh();
    }

    /// The cursor stands behind a word again, which goes on.
    fn resume(&mut self) {
        let word: Vec<char> = self.before.chars().rev().take_while(|letter| in_word(*letter)).collect();
        let all = word.len() == self.before.chars().count();
        if all && !self.whole {
            return self.word.clear();
        }
        if word.len() < self.word.len() {
            self.word.truncate(word.len());
        } else {
            self.word = word
                .into_iter()
                .rev()
                .map(|letter| (letter, key(&letter.to_string()).and_then(|key| key.bytes().next()).map(exact)))
                .collect();
        }
    }

    /// The word is done: corrects it if it has to be. `after` is what comes now.
    fn finish_word(&mut self, after: &str) {
        let typed = self.typed();
        if typed.is_empty() {
            return;
        }
        let context = self.context();
        let best = self.offers.iter().find(|offer| offer.best && !offer.typed).map(|offer| offer.text.clone());
        let sure = self.kept == typed;
        match best.filter(|best| *best != typed) {
            Some(fixed) => {
                self.replace(&typed, &fixed);
                self.note(fixed.clone(), context, false);
                self.undo = Some(Undo::Correction { typed, fixed, after: after.to_string() });
            }
            None => self.note(typed, context, sure),
        }
        self.word.clear();
    }

    /// The word is done and stays as it was typed.
    fn finish_typed(&mut self) {
        let typed = self.typed();
        if !typed.is_empty() {
            let (context, sure) = (self.context(), self.kept == typed);
            self.note(typed, context, sure);
            self.word.clear();
        }
    }

    /// The user takes one of the offers.
    pub fn pick(&mut self, place: usize) {
        let Some(offer) = self.offers.get(place).cloned() else { return };
        self.undo = None;
        let text = offer.text;
        if let Some(drawn) = self.drawn.take() {
            let context = last_word(&self.before[..self.before.len() - drawn.len().min(self.before.len())], self.whole);
            self.replace(&drawn, &text);
            self.written = Some((text, context, false));
        } else if self.word.is_empty() {
            self.settle();
            let context = last_word(&self.before, self.whole);
            if !self.before.is_empty() && !self.before.ends_with(char::is_whitespace) || self.gap {
                self.write(" ");
            }
            self.write(&text);
            self.note(text, context, false);
        } else {
            let (typed, context) = (self.typed(), self.context());
            self.replace(&typed, &text);
            self.word.clear();
            if key(&text).is_some() {
                self.note(text, context, offer.typed);
            }
        }
        if self.shift != Shift::Locked {
            self.shift = Shift::Off;
        }
        self.gap = true;
        self.refresh();
    }

    /// A finger has drawn a word.
    pub fn draw(&mut self, letters: &[Point; 26], way: &[Point]) {
        self.settle();
        if !self.word.is_empty() {
            self.finish_word(" ");
            self.gap = true;
        }
        let context = last_word(&self.before, self.whole);
        let found = glide::find(&self.words, letters, way, context.as_deref(), OFFERS + 3);
        let found = distinct(found.into_iter().map(|word| match self.shift {
                Shift::Off => word,
                Shift::Once(_) => capital(&word),
                Shift::Locked => word.to_uppercase(),
            }));
        let Some(best) = found.first().cloned() else { return };
        if matches!(self.shift, Shift::Once(_)) {
            self.shift = Shift::Off;
        }
        let joined = self.before.ends_with(|letter: char| letter.is_alphanumeric() || ",;:.!?)".contains(letter));
        if self.gap || joined {
            self.gap = false;
            self.write(" ");
        }
        self.write(&best);
        self.note(best.clone(), context, false);
        self.undo = Some(Undo::Drawn(best.clone()));
        self.gap = true;
        self.drawn = Some(best);
        self.choose_shift();
        let others = found.into_iter().skip(1).map(|text| Offer { text, typed: false, best: false });
        self.offers = if self.habits.suggest { others.take(OFFERS).collect() } else { Vec::new() };
    }

    /// Forgets a learned word that is offered.
    pub fn forget(&mut self, place: usize) -> Option<String> {
        let text = self.offers.get(place)?.text.clone();
        let low = text.to_lowercase();
        let known = self.words.own.forget(&text) | self.words.own.forget(&low);
        self.written = None;
        self.refresh();
        known.then_some(text)
    }

    /// Finds what to offer for the word as it is now.
    fn look_up(&mut self) {
        self.offers.clear();
        if !self.field.kind.has_words() {
            return;
        }
        if self.word.is_empty() {
            if self.habits.suggest {
                let sentence = self.gap || self.before.is_empty() || self.before.ends_with(char::is_whitespace);
                let before = last_word(&self.before, self.whole).filter(|_| sentence);
                let next = before.map_or(Vec::new(), |before| self.words.next(&before, OFFERS + 2));
                let next = distinct(next.into_iter().map(|text| if self.shift == Shift::Off { text } else { capital(&text) }));
                self.offers = arrange(next.into_iter().map(|text| Offer { text, typed: false, best: false }).collect());
            }
            return;
        }
        let typed = self.typed();
        let taps: Vec<Tap> = self.word.iter().filter_map(|(_, tap)| *tap).collect();
        let signs = self.word.iter().filter(|(letter, _)| !letter.is_alphabetic()).count();
        let odd = self.word.len() - taps.len() != signs || typed.contains(|letter: char| letter.is_numeric());
        if odd || taps.is_empty() || taps.len() > 24 {
            return;
        }
        let context = self.context();
        let found = self.words.search(&taps, context.as_deref(), OFFERS + 2);
        let known = self.words.knows(&typed) || self.kept == typed;
        let name = typed.starts_with(char::is_uppercase) && context.as_deref() != Some("") && self.field.kind != Kind::Names;
        let most = REPLACE + REPLACE_LETTER * taps.len() as f32 - if name { NAME } else { 0.0 };
        let fixes = self.habits.correct && self.field.kind == Kind::Text && !known;
        let best = found
            .iter()
            .filter(|found| !found.longer && dress(&found.text, &typed) != typed)
            .find(|found| fixes && found.slip + (found.cost - found.slip) * RARE <= most && (taps.len() > 1 || found.text == "I" && typed == "i"))
            .map(|found| dress(&found.text, &typed));
        // Nobody means "slot" with "alot".
        let apart = self.words.apart(&typed).filter(|(_, often)| fixes && (*often || best.is_none()));
        let best = apart.map(|(text, _)| dress(&text, &typed)).or(best);
        let mut offers = Vec::new();
        match &best {
            Some(best) => {
                offers.push(Offer { text: best.clone(), typed: false, best: true });
                offers.push(Offer { text: typed.clone(), typed: true, best: false });
            }
            None => offers.push(Offer { text: typed.clone(), typed: true, best: true }),
        }
        for found in &found {
            let text = dress(&found.text, &typed);
            if offers.iter().all(|offer| offer.text != text) {
                offers.push(Offer { text, typed: false, best: false });
            }
        }
        // Only for the word itself: a guess would take the place of another word.
        if let Some(emoji) = self.emoji.get(&typed.to_lowercase()) {
            offers.truncate(OFFERS - 1);
            offers.push(Offer { text: emoji.clone(), typed: false, best: false });
        }
        if self.habits.suggest {
            self.offers = arrange(offers);
        } else {
            // A correction works without being shown.
            offers.truncate(1);
            self.offers = offers;
        }
    }
}

/// Two words can become the same one by a capital letter.
fn distinct(words: impl Iterator<Item = String>) -> Vec<String> {
    let mut list = Vec::new();
    for word in words {
        if !list.contains(&word) {
            list.push(word);
        }
    }
    list
}

/// Puts the best into the middle.
fn arrange(mut offers: Vec<Offer>) -> Vec<Offer> {
    offers.truncate(OFFERS);
    if offers.len() > 1 {
        offers.swap(0, 1);
    }
    offers
}

const _: () = assert!(BEGIN == 0);

#[cfg(test)]
mod tests {
    use super::super::words::Own;
    use super::*;

    /// An app with one field.
    struct Desk {
        typist: Typist,
        text: String,
        now: Instant,
        entered: usize,
    }

    impl Desk {
        fn new(kind: Kind) -> Self {
            let emoji = HashMap::from([("pizza".to_string(), "🍕".to_string())]);
            let [list, next, _] = super::super::words::parts().unwrap();
            let mut typist = Typist::new(Words::new(&list, &next), emoji);
            typist.enter_field(Field { kind, empty: true, learn: true });
            Self { typist, text: String::new(), now: Instant::now(), entered: 0 }
        }

        fn apply(&mut self) {
            for out in self.typist.take_out() {
                match out {
                    Out::Type(text) => self.text.push_str(&text),
                    Out::Erase(count) => (0..count).for_each(|_| drop(self.text.pop())),
                    Out::Press { .. } => self.entered += 1,
                }
            }
        }

        /// Types as a person would: letters, spaces and signs.
        fn types(&mut self, text: &str) -> &mut Self {
            for letter in text.chars() {
                self.now += Duration::from_millis(400);
                match letter {
                    ' ' => {
                        self.now += Duration::from_secs(2);
                        self.typist.space(self.now);
                    }
                    '<' => self.typist.backspace(),
                    letter if letter.is_alphanumeric() => {
                        if letter.is_uppercase() && self.typist.shift() == Shift::Off {
                            self.typist.press_shift(self.now);
                        }
                        self.typist.letter(letter.to_lowercase().next().unwrap(), None);
                    }
                    sign => self.typist.sign(&sign.to_string()),
                }
                self.apply();
            }
            self
        }

        fn pick(&mut self, text: &str) -> &mut Self {
            let place = self.typist.offers().iter().position(|offer| offer.text == text);
            self.typist.pick(place.unwrap_or_else(|| panic!("{text} is not among {:?}", self.typist.offers())));
            self.apply();
            self
        }
    }

    #[test]
    fn sentences_get_their_capitals_and_corrections() {
        let mut desk = Desk::new(Kind::Text);
        desk.types("teh dog dont bark. i think so, becuase its late! ok ");
        assert_eq!(desk.text, "The dog don't bark. I think so, because its late! Ok ");
    }

    #[test]
    fn backspace_takes_a_correction_back_and_the_word_is_learned() {
        let mut desk = Desk::new(Kind::Text);
        desk.types("we like teh <");
        assert_eq!(desk.text, "We like teh ");
        desk.types("and teh ");
        assert_eq!(desk.text, "We like teh and teh ");
        assert!(desk.typist.words.knows("teh"));
        desk.types("<<<");
        assert_eq!(desk.text, "We like teh and t");
        desk.types("he ");
        assert_eq!(desk.text, "We like teh and the ");
    }

    #[test]
    fn a_picked_word_has_its_space_only_when_something_follows() {
        let mut desk = Desk::new(Kind::Text);
        desk.types("see you tomor").pick("tomorrow");
        assert_eq!(desk.text, "See you tomorrow");
        desk.types(".ok");
        assert_eq!(desk.text, "See you tomorrow. Ok");
        desk.types("  ");
        assert_eq!(desk.text, "See you tomorrow. Ok  ");
        desk.types("pizza").pick("🍕");
        assert!(desk.text.ends_with("  🍕"), "{}", desk.text);
        desk.types("yes");
        assert!(desk.text.ends_with("🍕 yes"), "{}", desk.text);
    }

    #[test]
    fn what_was_typed_can_be_insisted_on() {
        let mut desk = Desk::new(Kind::Text);
        desk.types("my frend").pick("frend");
        desk.types(" ");
        assert_eq!(desk.text, "My frend ");
        desk.types("a frend ");
        assert_eq!(desk.text, "My frend a frend ");
    }

    #[test]
    fn two_quick_spaces_end_a_sentence() {
        let mut desk = Desk::new(Kind::Text);
        desk.types("good");
        desk.typist.space(desk.now);
        desk.typist.space(desk.now + Duration::from_millis(200));
        desk.apply();
        desk.types("so");
        assert_eq!(desk.text, "Good. So");
    }

    #[test]
    fn shift_works_for_one_letter_or_stays() {
        let mut desk = Desk::new(Kind::Search);
        let now = desk.now;
        desk.typist.press_shift(now);
        desk.types("ab");
        assert_eq!(desk.text, "Ab");
        desk.typist.press_shift(now + Duration::from_secs(60));
        desk.typist.press_shift(now + Duration::from_millis(60_200));
        assert_eq!(desk.typist.shift(), Shift::Locked);
        desk.types("cd");
        assert_eq!(desk.text, "AbCD");
        desk.typist.press_shift(now + Duration::from_secs(70));
        assert_eq!(desk.typist.shift(), Shift::Off);
    }

    #[test]
    fn addresses_and_passwords_are_left_alone() {
        for kind in [Kind::Address, Kind::Email, Kind::Password, Kind::Plain] {
            let mut desk = Desk::new(kind);
            desk.types("teh.becuase  i ");
            assert_eq!(desk.text, "teh.becuase  i ", "{kind:?}");
            assert_eq!(desk.typist.offers().is_empty(), kind != Kind::Address);
        }
        let mut desk = Desk::new(Kind::Address);
        desk.types("exampl").pick("example");
        desk.types(".com");
        assert_eq!(desk.text, "example.com");
        let mut desk = Desk::new(Kind::Search);
        desk.types("teh ");
        assert_eq!(desk.text, "teh ");
        let mut desk = Desk::new(Kind::Names);
        desk.types("anna maria");
        assert_eq!(desk.text, "Anna Maria");
    }

    #[test]
    fn nothing_is_learned_where_it_must_not_be() {
        let mut desk = Desk::new(Kind::Text);
        desk.typist.enter_field(Field { kind: Kind::Text, empty: true, learn: false });
        desk.types("Xaquin Xaquin Xaquin ");
        desk.typist.moved();
        assert_eq!(desk.typist.words.own.save(), Own::default().save());
    }

    #[test]
    fn nothing_is_assumed_where_the_cursor_was_put() {
        let mut desk = Desk::new(Kind::Text);
        desk.types("one two");
        desk.typist.moved();
        assert_eq!(desk.typist.shift(), Shift::Off);
        desk.text = "one t|".replace('|', "");
        desk.types("oo");
        desk.types("<");
        assert_eq!(desk.text, "one to");
        desk.typist.cleared();
        assert_eq!(desk.typist.shift(), Shift::Once(true));
    }

    #[test]
    fn a_drawn_word_can_be_exchanged_or_taken_back() {
        let mut letters = [(0.0, 0.0); 26];
        for (row, keys) in ["qwertyuiop", "asdfghjkl", "zxcvbnm"].into_iter().enumerate() {
            for (place, key) in keys.bytes().enumerate() {
                letters[usize::from(key - b'a')] = (place as f32 + [0.5, 1.0, 2.0][row], row as f32 * 1.35 + 0.7);
            }
        }
        let way = |word: &str| word.bytes().map(|key| letters[usize::from(key - b'a')]).collect::<Vec<_>>();
        let mut desk = Desk::new(Kind::Text);
        for word in ["hello", "world"] {
            desk.typist.draw(&letters, &way(word));
            desk.apply();
        }
        assert_eq!(desk.text, "Hello world");
        let other = desk.typist.offers()[0].text.clone();
        desk.pick(&other);
        assert_eq!(desk.text, format!("Hello {other}"));
        desk.typist.draw(&letters, &way("again"));
        desk.apply();
        desk.types("<");
        assert_eq!(desk.text, format!("Hello {other} "));
        desk.types("so,");
        assert_eq!(desk.text, format!("Hello {other} so,"));
    }

    #[test]
    fn next_words_are_offered() {
        let mut desk = Desk::new(Kind::Text);
        desk.types("thank ").pick("you");
        assert_eq!(desk.text, "Thank you");
        assert!(!desk.typist.offers().is_empty());
    }
}
