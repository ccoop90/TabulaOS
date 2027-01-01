//! What fingers do on the keyboard, and what it shows. Measures are as in `layout`.

use super::emoji::Group;
use super::glide::{length, Point};
use super::layout::{self, key_at, Act, Edit, Habit, Key, Page, Rect, FOOT, KEY, SIDE, STRIP, WIDTH};
use super::paint::{Color, Font, Item, Shape, Side};
use super::typist::{Field, Kind, Offer, Press, Shift, Typist, OFFERS};
use super::words::Tap;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const HOLD: Duration = Duration::from_millis(330);
const HOLD_LONGER: Duration = Duration::from_millis(600);
const REPEAT: Duration = Duration::from_millis(55);
const REPEAT_WORDS: Duration = Duration::from_millis(190);
/// After so many letters, Backspace takes whole words.
const WORDS_AFTER: u32 = 22;
const FRAME: Duration = Duration::from_millis(16);
/// A finger that has gone this far draws a word.
const DRAWS: f32 = 30.0;
/// A finger that was down so shortly and went no further has tapped after all.
const SLIPS: (Duration, f32) = (Duration::from_millis(120), 42.0);
/// A finger that goes further than this is on its way: it does not rest on its key.
const RESTS: f32 = 6.0;
/// A finger that is so far from the characters over its key wanted to draw.
const LEAVES: f32 = 36.0;
/// Of a finger's way on the space bar for each letter that the cursor goes.
const CURSOR: f32 = 11.0;
const WORD_ERASE: f32 = 34.0;
/// The finger has moved instead of tapping.
const MOVED: f32 = 14.0;
/// How exact fingers are, in widths of a key.
const AIM: f32 = 0.42;
const MOST_RECENT: usize = 32;
const COLUMNS: usize = 8;
const EMOJI_ROW: f32 = 54.0;

const BACK: Color = 0x14161b;
const KEYS: Color = 0x2b2f37;
const QUIET: Color = 0x1e2128;
const PRESSED: Color = 0x4b515d;
const RAISED: Color = 0x3b414c;
const TEXT: Color = 0xf3f4f6;
const FAINT: Color = 0x8f95a1;
const GOLD: Color = 0xd49a42;
const DARK: Color = 0x14161b;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Begin,
    Move,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Height {
    Low,
    Normal,
    Tall,
}

/// What the user has chosen.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub correct: bool,
    pub suggest: bool,
    pub capitals: bool,
    pub glide: bool,
    pub digits: bool,
    pub vibrate: bool,
    pub popups: bool,
    pub height: Height,
    /// Emoji, the last one first.
    pub recent: Vec<String>,
}

impl Settings {
    pub fn from_value(value: &Value) -> Self {
        let on = |name: &str, usual: bool| value[name].as_bool().unwrap_or(usual);
        let recent = value["recent"].as_array().into_iter().flatten().filter_map(Value::as_str);
        Self {
            correct: on("correct", true),
            suggest: on("suggest", true),
            capitals: on("capitals", true),
            glide: on("glide", true),
            digits: on("digits", false),
            vibrate: on("vibrate", true),
            popups: on("popups", true),
            height: match value["height"].as_str() {
                Some("low") => Height::Low,
                Some("tall") => Height::Tall,
                _ => Height::Normal,
            },
            recent: recent.map(str::to_string).take(MOST_RECENT).collect(),
        }
    }

    pub fn as_value(&self) -> Value {
        json!({
            "correct": self.correct, "suggest": self.suggest, "capitals": self.capitals, "glide": self.glide,
            "digits": self.digits, "vibrate": self.vibrate, "popups": self.popups,
            "height": match self.height { Height::Low => "low", Height::Normal => "normal", Height::Tall => "tall" },
            "recent": self.recent,
        })
    }

    fn row(&self) -> f32 {
        match self.height {
            Height::Low => 57.0,
            Height::Normal => 65.0,
            Height::Tall => 73.0,
        }
    }
}

/// What a finger is on.
#[derive(Clone, Debug, PartialEq)]
enum On {
    Key(Key),
    Offer(usize),
    /// The buttons at the ends of the strip.
    Edge(Page),
    Group(usize),
    Emoji(usize),
    Nothing,
}

/// What a finger is doing.
#[derive(Clone, Debug, PartialEq)]
enum Doing {
    Tap,
    /// Everything that it could do is done.
    Done,
    Draw,
    /// It chooses among the characters that a long press offers.
    Choose { texts: Vec<String>, place: usize, left: f32, top: f32, wide: f32 },
    /// It moves the cursor; the value is where it did last.
    Cursor(f32),
    Repeat { next: Instant, count: u32 },
    EraseWords(f32),
    /// It came from the key for another page, and that page goes again with it.
    Borrow(Page),
    Scroll { last: f32, speed: f32, time: Instant },
}

struct Finger {
    id: u64,
    start: Point,
    at: Point,
    down: Instant,
    /// Where it rests, and since when.
    rest: Point,
    since: Instant,
    way: Vec<Point>,
    on: On,
    doing: Doing,
}

pub struct Board {
    pub typist: Typist,
    pub settings: Settings,
    /// Something in `settings` has changed.
    pub changed: bool,
    vibrate: bool,
    can_vibrate: bool,
    page: Page,
    keys: Vec<Key>,
    letters: Option<[Point; 26]>,
    fingers: Vec<Finger>,
    groups: Vec<Group>,
    /// Places in `groups`, in rows; recent ones come before.
    rows: Vec<Vec<(usize, usize)>>,
    recent: Vec<String>,
    scroll: f32,
    speed: f32,
    rolled: Instant,
    selecting: bool,
    sure: bool,
    note: String,
}

impl Board {
    pub fn new(typist: Typist, groups: Vec<Group>, settings: Settings, can_vibrate: bool) -> Self {
        let mut board = Self {
            typist,
            settings,
            changed: false,
            vibrate: false,
            can_vibrate,
            page: Page::Letters,
            keys: Vec::new(),
            letters: None,
            fingers: Vec::new(),
            groups,
            rows: Vec::new(),
            recent: Vec::new(),
            scroll: 0.0,
            speed: 0.0,
            rolled: Instant::now(),
            selecting: false,
            sure: false,
            note: String::new(),
        };
        board.follow_settings();
        board
    }

    fn follow_settings(&mut self) {
        self.typist.habits = super::typist::Habits {
            correct: self.settings.correct,
            suggest: self.settings.suggest,
            capitals: self.settings.capitals,
        };
        self.typist.refresh();
        self.lay_out();
    }

    /// Whether the letters have a row of digits. Passwords are full of them.
    fn digits(&self) -> bool {
        self.settings.digits || self.typist.field().kind == Kind::Password
    }

    pub fn height(&self) -> f32 {
        layout::height(self.settings.row(), self.digits())
    }

    fn lay_out(&mut self) {
        let comma = match self.typist.field().kind {
            Kind::Address => "/",
            Kind::Email => "@",
            _ => ",",
        };
        self.keys = layout::keys(self.page, self.settings.row(), self.digits(), comma);
        self.letters = layout::letters(&self.keys);
    }

    fn open(&mut self, page: Page) {
        self.page = page;
        self.sure = false;
        self.note.clear();
        self.selecting = false;
        if page == Page::Emoji {
            self.recent = self.settings.recent.clone();
            self.rows = (0..self.recent.len()).collect::<Vec<_>>().chunks(COLUMNS)
                .map(|row| row.iter().map(|place| (usize::MAX, *place)).collect())
                .collect();
            for (group, list) in self.groups.iter().enumerate() {
                let places: Vec<_> = (0..list.emoji.len()).map(|place| (group, place)).collect();
                self.rows.extend(places.chunks(COLUMNS).map(<[_]>::to_vec));
            }
            self.scroll = 0.0;
            self.speed = 0.0;
        }
        self.lay_out();
    }

    pub fn enter_field(&mut self, field: Field) {
        self.typist.enter_field(field);
        self.fingers.clear();
        let number = matches!(field.kind, Kind::Number | Kind::Phone);
        self.open(if number { Page::Numbers } else { Page::Letters });
    }

    /// The keyboard has been hidden.
    pub fn rest(&mut self) {
        self.fingers.clear();
        if !matches!(self.page, Page::Letters | Page::Numbers) {
            self.open(Page::Letters);
        }
    }

    pub fn take_vibration(&mut self) -> bool {
        std::mem::take(&mut self.vibrate) && self.settings.vibrate
    }

    /// What lies under a point.
    fn on(&self, (x, y): Point) -> On {
        if y < STRIP {
            return match self.page {
                Page::Emoji => On::Group((x / WIDTH * (self.groups.len() + 1) as f32) as usize),
                Page::Habits | Page::Editing => {
                    if x < SIDE { On::Edge(Page::Letters) } else if x > WIDTH - SIDE { On::Edge(self.other_side()) } else { On::Nothing }
                }
                _ if x < SIDE => On::Edge(Page::Editing),
                _ if x > WIDTH - SIDE => On::Edge(Page::Habits),
                _ => {
                    let place = ((x - SIDE) / (WIDTH - 2.0 * SIDE) * OFFERS as f32) as usize;
                    self.offer_places().iter().find(|(at, _)| *at == place.min(OFFERS - 1)).map_or(On::Nothing, |(_, offer)| On::Offer(*offer))
                }
            };
        }
        if self.page == Page::Emoji && y < self.grid().y + self.grid().h {
            return self.emoji_at(x, y).map_or(On::Nothing, On::Emoji);
        }
        key_at(&self.keys, x, y).map_or(On::Nothing, |key| On::Key(*key))
    }

    fn other_side(&self) -> Page {
        if self.page == Page::Habits { Page::Editing } else { Page::Habits }
    }

    /// In which third of the strip each offer is. One alone is in the middle.
    fn offer_places(&self) -> Vec<(usize, usize)> {
        let offers = self.typist.offers();
        if !self.settings.suggest {
            return Vec::new();
        }
        match offers.len() {
            1 => vec![(1, 0)],
            count => (0..count).map(|place| (place, place)).collect(),
        }
    }

    fn offer_area(place: usize) -> Rect {
        let wide = (WIDTH - 2.0 * SIDE) / OFFERS as f32;
        Rect::new(SIDE + wide * place as f32, 0.0, wide, STRIP)
    }

    fn grid(&self) -> Rect {
        let keys = self.height() - STRIP - FOOT;
        Rect::new(0.0, STRIP, WIDTH, keys * 0.75)
    }

    fn most_scroll(&self) -> f32 {
        (self.rows.len() as f32 * EMOJI_ROW - self.grid().h).max(0.0)
    }

    /// The number of an emoji: its row times the columns, and its column.
    fn emoji_at(&self, x: f32, y: f32) -> Option<usize> {
        let row = ((y - STRIP + self.scroll) / EMOJI_ROW) as usize;
        let column = ((x / WIDTH * COLUMNS as f32) as usize).min(COLUMNS - 1);
        self.rows.get(row)?.get(column)?;
        Some(row * COLUMNS + column)
    }

    fn emoji_area(&self, number: usize) -> Rect {
        let wide = WIDTH / COLUMNS as f32;
        let y = STRIP + (number / COLUMNS) as f32 * EMOJI_ROW - self.scroll;
        Rect::new((number % COLUMNS) as f32 * wide, y, wide, EMOJI_ROW)
    }

    fn emoji(&self, number: usize) -> (String, &[String]) {
        match self.rows.get(number / COLUMNS).and_then(|row| row.get(number % COLUMNS)) {
            Some((usize::MAX, place)) => (self.recent[*place].clone(), &[]),
            Some((group, place)) => {
                let emoji = &self.groups[*group].emoji[*place];
                (emoji.text.clone(), &emoji.tones)
            }
            None => (String::new(), &[]),
        }
    }

    /// The first row of each group, with the recent ones as the first group.
    fn group_row(&self, group: usize) -> usize {
        match group.checked_sub(1) {
            None => 0,
            Some(group) => self.rows.iter().position(|row| row.first().is_some_and(|(of, _)| *of == group)).unwrap_or(0),
        }
    }

    fn shown_group(&self) -> usize {
        let row = ((self.scroll + 1.0) / EMOJI_ROW) as usize;
        match self.rows.get(row).and_then(|row| row.first()) {
            Some((usize::MAX, _)) | None => 0,
            Some((group, _)) => group + 1,
        }
    }

    /// How far a finger was from each letter.
    fn tap(&self, at: Point) -> Option<Tap> {
        let letters = self.letters?;
        let row = self.settings.row();
        Some(letters.map(|(x, y)| {
            let (across, down) = ((at.0 - x) / KEY, (at.1 - y) / row * 1.15);
            ((across * across + down * down) / (2.0 * AIM * AIM)).min(6.0)
        }))
    }

    pub fn touch(&mut self, id: u64, phase: Phase, at: Point, now: Instant) {
        match phase {
            Phase::Begin => self.begin(id, at, now),
            Phase::Move => self.go(id, at, now),
            Phase::End => self.end(id, at, now),
        }
    }

    fn begin(&mut self, id: u64, at: Point, now: Instant) {
        // Who types with two thumbs puts one down before the other goes up.
        for place in 0..self.fingers.len() {
            let finger = &mut self.fingers[place];
            match (&finger.doing, &finger.on) {
                (Doing::Tap, On::Key(key)) if key.types() => {
                    let (key, at) = (*key, finger.at);
                    finger.doing = Doing::Done;
                    self.press(key, at, now);
                }
                (Doing::Draw, _) => {
                    finger.doing = Doing::Done;
                    let way = std::mem::take(&mut finger.way);
                    self.draw(&way);
                }
                _ => {}
            }
        }
        self.fingers.retain(|finger| finger.id != id);
        let on = self.on(at);
        self.vibrate = on != On::Nothing && !matches!(on, On::Emoji(_));
        let mut doing = Doing::Tap;
        self.speed = 0.0;
        match &on {
            On::Key(key) => match key.act {
                Act::Backspace | Act::Edit(Edit::Left | Edit::Right | Edit::Up | Edit::Down) => {
                    self.press(*key, at, now);
                    doing = Doing::Repeat { next: now + Duration::from_millis(400), count: 0 };
                }
                Act::Shift => {
                    self.typist.press_shift(now);
                    doing = Doing::Done;
                }
                Act::Page(page) => {
                    let from = self.page;
                    self.open(page);
                    let signs = matches!(page, Page::Signs | Page::MoreSigns | Page::Letters);
                    doing = if signs && matches!(from, Page::Letters | Page::Signs | Page::MoreSigns) { Doing::Borrow(from) } else { Doing::Done };
                }
                _ => {}
            },
            On::Nothing => doing = Doing::Done,
            _ => {}
        }
        self.fingers.push(Finger { id, start: at, at, down: now, rest: at, since: now, way: vec![at], on, doing });
    }

    fn go(&mut self, id: u64, at: Point, now: Instant) {
        let alone = self.fingers.iter().filter(|finger| finger.doing != Doing::Done).count() == 1;
        let draws = self.settings.glide && self.letters.is_some() && self.typist.field().kind.has_words() && alone;
        let Some(place) = self.fingers.iter().position(|finger| finger.id == id) else { return };
        let on = self.on(at);
        let finger = &mut self.fingers[place];
        let before = finger.at;
        finger.at = at;
        let far = (at.0 - finger.start.0).hypot(at.1 - finger.start.1);
        let act = match &finger.on {
            On::Key(key) => Some(key.act),
            _ => None,
        };
        match &mut finger.doing {
            Doing::Tap => {
                finger.way.push(at);
                if (at.0 - finger.rest.0).hypot(at.1 - finger.rest.1) > RESTS && now < finger.since + HOLD {
                    (finger.rest, finger.since) = (at, now);
                }
                match act {
                    Some(Act::Letter(_)) if draws => {
                        if far > DRAWS {
                            finger.doing = Doing::Draw;
                        }
                    }
                    Some(Act::Space) if (at.0 - finger.start.0).abs() > MOVED => finger.doing = Doing::Cursor(at.0),
                    Some(_) => {
                        // It looks for its key.
                        if let (On::Key(key), true) = (&on, far > MOVED) {
                            if matches!(key.act, Act::Letter(_) | Act::Sign(_)) {
                                finger.on = On::Key(*key);
                            }
                        }
                    }
                    None => {
                        if matches!(finger.on, On::Emoji(_)) && far > MOVED {
                            finger.doing = Doing::Scroll { last: at.1, speed: 0.0, time: now };
                        } else if far > MOVED && on != finger.on {
                            finger.doing = Doing::Done;
                        }
                    }
                }
            }
            Doing::Draw => {
                if (at.0 - before.0).hypot(at.1 - before.1) > 0.5 {
                    finger.way.push(at);
                }
            }
            Doing::Choose { texts, place, left, wide, .. } => {
                finger.way.push(at);
                let right = *left + *wide * texts.len() as f32;
                let below = matches!(finger.on, On::Key(key) if at.1 > key.area.y + key.area.h + LEAVES);
                if matches!(act, Some(Act::Letter(_))) && draws && (at.0 < *left - LEAVES || at.0 > right + LEAVES || below) {
                    finger.doing = Doing::Draw;
                    return;
                }
                *place = (((at.0 - *left) / *wide).max(0.0) as usize).min(texts.len() - 1);
            }
            Doing::Cursor(last) => {
                let steps = ((at.0 - *last) / CURSOR) as i32;
                *last += steps as f32 * CURSOR;
                for _ in 0..steps.abs() {
                    self.typist.press(if steps > 0 { Press::Right } else { Press::Left }, false, false);
                }
            }
            Doing::Repeat { .. } => {
                if act == Some(Act::Backspace) && finger.start.0 - at.0 > KEY {
                    finger.doing = Doing::EraseWords(at.0);
                    self.typist.erase_word();
                    self.vibrate = true;
                }
            }
            Doing::EraseWords(last) => {
                if *last - at.0 > WORD_ERASE {
                    *last -= WORD_ERASE;
                    self.typist.erase_word();
                    self.vibrate = true;
                }
            }
            Doing::Scroll { last, speed, time } => {
                let step = *last - at.1;
                let passed = now.duration_since(*time).as_secs_f32().max(0.004);
                *speed = *speed * 0.6 + step / passed * 0.4;
                (*last, *time) = (at.1, now);
                self.scroll = (self.scroll + step).clamp(0.0, self.most_scroll());
            }
            Doing::Done | Doing::Borrow(_) => {}
        }
    }

    fn end(&mut self, id: u64, at: Point, now: Instant) {
        self.go(id, at, now);
        let Some(place) = self.fingers.iter().position(|finger| finger.id == id) else { return };
        let mut finger = self.fingers.remove(place);
        let far = |way: &[Point]| way.iter().any(|at| (at.0 - finger.start.0).hypot(at.1 - finger.start.1) > SLIPS.1);
        if finger.doing == Doing::Draw && now < finger.down + SLIPS.0 && !far(&finger.way) {
            finger.doing = Doing::Tap;
        }
        match finger.doing {
            Doing::Tap => match finger.on {
                On::Key(key) => self.press(key, finger.start, now),
                On::Offer(place) => self.typist.pick(place),
                On::Edge(page) => self.open(page),
                On::Group(group) => {
                    self.scroll = (self.group_row(group) as f32 * EMOJI_ROW).min(self.most_scroll());
                }
                On::Emoji(number) => {
                    let (text, _) = self.emoji(number);
                    self.type_emoji(&text);
                    self.vibrate = true;
                }
                On::Nothing => {}
            },
            Doing::Draw => self.draw(&finger.way),
            Doing::Choose { texts, place, .. } => {
                let text = &texts[place];
                if matches!(finger.on, On::Emoji(_)) {
                    self.type_emoji(text);
                } else if text == "⚙" {
                    self.open(Page::Habits);
                } else {
                    self.type_text(text);
                }
            }
            Doing::Borrow(from) => {
                if let On::Key(key) = self.on(at) {
                    let gone = (at.0 - finger.start.0).hypot(at.1 - finger.start.1) > KEY * 0.8;
                    if gone && key.types() && at.1 > STRIP {
                        self.press(key, at, now);
                        self.open(from);
                    }
                }
            }
            Doing::Scroll { speed, time, .. } => {
                if now.duration_since(time) < Duration::from_millis(60) && speed.abs() > 60.0 {
                    self.speed = speed;
                    self.rolled = now;
                }
            }
            Doing::Done | Doing::Cursor(_) | Doing::Repeat { .. } | Doing::EraseWords(_) => {}
        }
    }

    fn draw(&mut self, way: &[Point]) {
        let Some(letters) = self.letters else { return };
        let small = |(x, y): Point| (x / KEY, y / KEY);
        let way: Vec<Point> = way.iter().copied().map(small).collect();
        self.typist.draw(&letters.map(small), &way);
    }

    fn type_text(&mut self, text: &str) {
        let mut letters = text.chars();
        match (letters.next(), letters.next()) {
            (Some(letter), None) if letter.is_alphanumeric() => self.typist.letter(letter, None),
            _ => self.typist.sign(text),
        }
    }

    fn type_emoji(&mut self, text: &str) {
        self.typist.sign(text);
        self.settings.recent.retain(|known| known != text);
        self.settings.recent.insert(0, text.to_string());
        self.settings.recent.truncate(MOST_RECENT);
        self.changed = true;
    }

    fn press(&mut self, key: Key, at: Point, now: Instant) {
        if key.act != Act::Habit(Habit::Forget) {
            self.sure = false;
        }
        match key.act {
            Act::Letter(letter) => {
                let tap = self.tap(at);
                self.typist.letter(letter, tap);
            }
            Act::Sign(sign) => {
                self.type_text(sign);
                // An apostrophe belongs to a word, which goes on with letters.
                if sign == "'" && matches!(self.page, Page::Signs | Page::MoreSigns) {
                    self.open(Page::Letters);
                }
            }
            Act::Space => {
                self.typist.space(now);
                if matches!(self.page, Page::Signs | Page::MoreSigns) {
                    self.open(Page::Letters);
                }
            }
            Act::Enter => self.typist.enter(),
            Act::Backspace => self.typist.backspace(),
            Act::Shift => self.typist.press_shift(now),
            Act::Page(page) => self.open(page),
            Act::Edit(edit) => self.edit(edit),
            Act::Habit(habit) => self.choose(habit),
        }
    }

    fn edit(&mut self, edit: Edit) {
        let with = self.selecting;
        let (key, shift, control) = match edit {
            Edit::Left => (Press::Left, with, false),
            Edit::Right => (Press::Right, with, false),
            Edit::Up => (Press::Up, with, false),
            Edit::Down => (Press::Down, with, false),
            Edit::Start => (Press::Home, with, false),
            Edit::End => (Press::End, with, false),
            Edit::Select => {
                self.selecting = !with;
                return;
            }
            Edit::SelectAll => (Press::Letter('a'), false, true),
            Edit::Cut => (Press::Letter('x'), false, true),
            Edit::Copy => (Press::Letter('c'), false, true),
            Edit::Paste => (Press::Letter('v'), false, true),
            Edit::Undo => (Press::Letter('z'), false, true),
        };
        if matches!(edit, Edit::Cut | Edit::Copy | Edit::Paste) {
            self.selecting = false;
        }
        self.typist.press(key, shift, control);
    }

    fn choose(&mut self, habit: Habit) {
        let settings = &mut self.settings;
        let switch = |on: &mut bool| *on = !*on;
        match habit {
            Habit::Correct => switch(&mut settings.correct),
            Habit::Suggest => switch(&mut settings.suggest),
            Habit::Capitals => switch(&mut settings.capitals),
            Habit::Glide => switch(&mut settings.glide),
            Habit::Digits => switch(&mut settings.digits),
            Habit::Popups => switch(&mut settings.popups),
            Habit::Vibrate => {
                switch(&mut settings.vibrate);
                self.vibrate = true;
            }
            Habit::Height => {
                settings.height = match settings.height {
                    Height::Low => Height::Normal,
                    Height::Normal => Height::Tall,
                    Height::Tall => Height::Low,
                }
            }
            Habit::Forget => {
                if self.sure {
                    self.typist.words.own.forget_all();
                    self.note = "FORGOTTEN".to_string();
                }
                self.sure = !self.sure;
                return;
            }
        }
        self.changed = true;
        self.follow_settings();
    }

    /// Does what time brings, and tells when it has to be asked again.
    pub fn tick(&mut self, now: Instant) -> Option<Instant> {
        for place in 0..self.fingers.len() {
            let finger = &self.fingers[place];
            match (&finger.doing, &finger.on) {
                (Doing::Tap, on) => {
                    let long = if matches!(on, On::Offer(_)) { HOLD_LONGER } else { HOLD };
                    if now < finger.since + long || (finger.at.0 - finger.start.0).hypot(finger.at.1 - finger.start.1) > DRAWS {
                        continue;
                    }
                    let (texts, area) = match on {
                        On::Key(key) => {
                            let others = layout::others(key.act, self.digits());
                            let upper = self.typist.shift() != Shift::Off && matches!(key.act, Act::Letter(_));
                            let dress = |text: char| if upper { text.to_uppercase().collect() } else { text.to_string() };
                            (others.chars().map(dress).collect::<Vec<_>>(), key.area)
                        }
                        On::Emoji(number) => (self.emoji(*number).1.to_vec(), self.emoji_area(*number)),
                        On::Offer(offer) => {
                            let offer = *offer;
                            self.fingers[place].doing = Doing::Done;
                            if let Some(word) = self.typist.forget(offer) {
                                self.note = format!("“{word}” is forgotten");
                                self.vibrate = true;
                            }
                            continue;
                        }
                        _ => continue,
                    };
                    if texts.is_empty() {
                        self.fingers[place].since = now + Duration::from_secs(3600);
                        continue;
                    }
                    self.fingers[place].doing = choice(texts, area);
                    self.vibrate = true;
                }
                (Doing::Repeat { next, count }, On::Key(key)) if now >= *next => {
                    let (key, count) = (*key, count + 1);
                    let words = key.act == Act::Backspace && count > WORDS_AFTER;
                    if words {
                        self.typist.erase_word();
                    } else {
                        self.press(key, (0.0, 0.0), now);
                    }
                    self.fingers[place].doing = Doing::Repeat { next: now + if words { REPEAT_WORDS } else { REPEAT }, count };
                }
                _ => {}
            }
        }
        if self.speed != 0.0 {
            let passed = now.duration_since(self.rolled).as_secs_f32().min(0.05);
            self.rolled = now;
            let to = self.scroll + self.speed * passed;
            self.scroll = to.clamp(0.0, self.most_scroll());
            self.speed *= (-3.2 * passed).exp();
            if self.speed.abs() < 12.0 || self.scroll != to {
                self.speed = 0.0;
            }
        }
        let waits = self.fingers.iter().filter_map(|finger| match (&finger.doing, &finger.on) {
            (Doing::Tap, On::Offer(_)) => Some(finger.since + HOLD_LONGER),
            (Doing::Tap, _) => Some(finger.since + HOLD),
            (Doing::Repeat { next, .. }, _) => Some(*next),
            _ => None,
        });
        let waits = waits.chain((self.speed != 0.0).then(|| now + FRAME));
        // A finger that waits for nothing more is not asked about again and again.
        waits.map(|next| next.max(now + Duration::from_millis(4))).min()
    }

    /// Everything that is to be seen, from the back to the front.
    pub fn scene(&self) -> Vec<Item> {
        let mut scene = Scene { items: Vec::with_capacity(220) };
        // The window may be a little higher for a moment.
        scene.fill(Rect::new(0.0, 0.0, WIDTH, self.height() * 2.0), BACK, 0.0);
        if self.page == Page::Emoji {
            self.show_emoji(&mut scene);
        }
        self.show_strip(&mut scene);
        for key in &self.keys {
            self.show_key(&mut scene, key);
        }
        for finger in &self.fingers {
            self.show_finger(&mut scene, finger);
        }
        scene.items
    }

    fn show_strip(&self, scene: &mut Scene) {
        let side = |page: Page, left: bool| (page, Rect::new(if left { 0.0 } else { WIDTH - SIDE }, 0.0, SIDE, STRIP));
        let held = |on: &On| self.fingers.iter().any(|finger| finger.doing == Doing::Tap && finger.on == *on);
        if self.page == Page::Emoji {
            let wide = WIDTH / (self.groups.len() + 1) as f32;
            let now = self.shown_group();
            for place in 0..=self.groups.len() {
                let area = Rect::new(place as f32 * wide, 0.0, wide, STRIP);
                if place == now {
                    scene.fill(Rect::new(area.x + 8.0, STRIP - 3.0, wide - 16.0, 2.0), GOLD, 0.0);
                }
                match place.checked_sub(1) {
                    None => scene.text(area, "\u{f017}", Font::Icons, 19.0, if now == 0 { GOLD } else { FAINT }),
                    Some(group) => scene.emoji(area, self.groups[group].sign, 24.0),
                }
            }
            return;
        }
        let special = matches!(self.page, Page::Habits | Page::Editing);
        let sides = if special {
            [side(Page::Letters, true), side(self.other_side(), false)]
        } else {
            [side(Page::Editing, true), side(Page::Habits, false)]
        };
        for (page, area) in sides {
            if held(&On::Edge(page)) {
                scene.fill(area.inset(4.0, 5.0), PRESSED, 8.0);
            }
            let (text, font, size) = match page {
                Page::Editing => ("\u{f246}", Font::Icons, 17.0),
                Page::Habits => ("\u{f013}", Font::Icons, 18.0),
                _ => ("←", Font::Plain, 21.0),
            };
            scene.text(area, text, font, size, FAINT);
        }
        let middle = Rect::new(SIDE, 0.0, WIDTH - 2.0 * SIDE, STRIP);
        if special || !self.note.is_empty() {
            let title = if !self.note.is_empty() {
                &self.note
            } else if self.page == Page::Habits {
                "KEYBOARD"
            } else {
                "EDIT TEXT"
            };
            return scene.text(middle, title, Font::Bold, 15.0, FAINT);
        }
        let places = self.offer_places();
        for (place, offer) in &places {
            let (area, offer) = (Self::offer_area(*place), &self.typist.offers()[*offer]);
            if held(&On::Offer(places.iter().position(|(at, _)| at == place).unwrap_or(0))) {
                scene.fill(area.inset(3.0, 5.0), PRESSED, 8.0);
            }
            self.show_offer(scene, area, offer);
        }
        if places.len() > 1 {
            for place in 1..OFFERS {
                scene.fill(Rect::new(Self::offer_area(place).x, 14.0, 1.0, STRIP - 28.0), RAISED, 0.0);
            }
        }
    }

    fn show_offer(&self, scene: &mut Scene, area: Rect, offer: &Offer) {
        if offer.text.chars().all(|letter| !letter.is_alphanumeric()) {
            return scene.emoji(area, &offer.text, 27.0);
        }
        let text = if offer.typed && !offer.best { format!("“{}”", offer.text) } else { offer.text.clone() };
        // What a space would change is golden.
        let color = if offer.best && !offer.typed { GOLD } else { TEXT };
        scene.items.push(Item {
            area: area.inset(7.0, 4.0),
            shape: Shape::Text {
                text, font: if offer.best { Font::Bold } else { Font::Plain }, size: 18.5, color, side: Side::Middle, shrink: true,
            },
        });
    }

    fn show_key(&self, scene: &mut Scene, key: &Key) {
        let held = self.fingers.iter().any(|finger| {
            finger.on == On::Key(*key) && matches!(finger.doing, Doing::Tap | Doing::Repeat { .. } | Doing::Cursor(_) | Doing::Choose { .. } | Doing::EraseWords(_))
        });
        let shift = self.typist.shift();
        let row = key.area.h;
        let face = key.area.inset(2.8, if row > 50.0 { 4.6 } else { 3.2 });
        let plain = matches!(key.act, Act::Letter(_) | Act::Sign(_) | Act::Space);
        let on = match key.act {
            Act::Shift => shift != Shift::Off,
            Act::Edit(Edit::Select) => self.selecting,
            _ => false,
        };
        let color = if held {
            PRESSED
        } else if key.act == Act::Enter {
            GOLD
        } else if plain {
            KEYS
        } else {
            QUIET
        };
        let round = if key.act == Act::Enter { face.h / 2.0 } else { 7.0 };
        scene.fill(face, color, round.min(20.0));
        let ink = if on { GOLD } else { TEXT };
        match key.act {
            Act::Letter(letter) => {
                let upper = shift != Shift::Off;
                let text = if upper { letter.to_ascii_uppercase() } else { letter }.to_string();
                scene.text(face, &text, Font::Plain, 25.0, ink);
                let hint = layout::others(key.act, self.digits()).chars().next().filter(|hint| !hint.is_alphabetic());
                if let Some(hint) = hint {
                    self.hint(scene, face, &hint.to_string());
                }
            }
            Act::Sign(sign) => {
                let size = if self.page == Page::Numbers { 27.0 } else { 23.0 };
                scene.text(face, sign, if sign == "✓" { Font::Signs } else { Font::Plain }, size, ink);
                if sign == "," && self.page == Page::Letters {
                    scene.items.push(Item {
                        area: Rect::new(face.x, face.y + 4.0, face.w - 5.0, 11.0),
                        shape: Shape::Text { text: "\u{f013}".into(), font: Font::Icons, size: 9.0, color: FAINT, side: Side::End, shrink: false },
                    });
                }
            }
            Act::Space => {
                if self.page == Page::Numbers {
                    scene.text(face, "SPACE", Font::Bold, 13.0, FAINT);
                }
            }
            Act::Enter => {
                let kind = self.typist.field().kind;
                let (text, font) = match kind {
                    Kind::Search => ("\u{f002}", Font::Icons),
                    Kind::Address => ("→", Font::Signs),
                    _ => ("↵", Font::Signs),
                };
                scene.text(face, text, font, if font == Font::Icons { 19.0 } else { 25.0 }, if held { TEXT } else { DARK });
            }
            Act::Backspace => scene.text(face, "⌫", Font::Signs, 23.0, ink),
            Act::Shift => {
                let text = if shift == Shift::Locked { "⇪" } else { "⇧" };
                scene.text(face, text, Font::Signs, 26.0, ink);
            }
            Act::Page(page) => {
                let (text, font, size) = match page {
                    Page::Letters => ("ABC", Font::Plain, 17.0),
                    Page::Signs => ("?123", Font::Plain, 17.0),
                    Page::MoreSigns => ("=\\<", Font::Plain, 18.0),
                    Page::Numbers => ("12\n34", Font::Plain, 14.0),
                    Page::Emoji => ("\u{f118}", Font::Icons, 20.0),
                    Page::Editing | Page::Habits => ("…", Font::Plain, 18.0),
                };
                scene.text(face, text, font, size, TEXT);
            }
            Act::Edit(edit) => {
                let (text, font, size) = match edit {
                    Edit::Left => ("←", Font::Plain, 25.0),
                    Edit::Right => ("→", Font::Plain, 25.0),
                    Edit::Up => ("↑", Font::Plain, 25.0),
                    Edit::Down => ("↓", Font::Plain, 25.0),
                    Edit::Start => ("START", Font::Bold, 14.0),
                    Edit::End => ("END", Font::Bold, 14.0),
                    Edit::Select => ("SELECT", Font::Bold, 14.0),
                    Edit::SelectAll => ("SELECT ALL", Font::Bold, 14.0),
                    Edit::Cut => ("CUT", Font::Bold, 14.0),
                    Edit::Copy => ("COPY", Font::Bold, 14.0),
                    Edit::Paste => ("PASTE", Font::Bold, 14.0),
                    Edit::Undo => ("UNDO", Font::Bold, 14.0),
                };
                scene.text(face, text, font, size, ink);
            }
            Act::Habit(habit) => {
                let settings = &self.settings;
                let switch = |name: &str, on: bool| format!("{name}: {}", if on { "ON" } else { "OFF" });
                let text = match habit {
                    Habit::Correct => switch("CORRECTIONS", settings.correct),
                    Habit::Suggest => switch("SUGGESTIONS", settings.suggest),
                    Habit::Capitals => switch("AUTO CAPITALS", settings.capitals),
                    Habit::Glide => switch("GLIDE TYPING", settings.glide),
                    Habit::Digits => switch("NUMBER ROW", settings.digits),
                    Habit::Popups => switch("KEY POPUPS", settings.popups),
                    Habit::Vibrate if !self.can_vibrate => "NO VIBRATION".to_string(),
                    Habit::Vibrate => switch("VIBRATION", settings.vibrate),
                    Habit::Height => format!("HEIGHT: {}", match settings.height {
                        Height::Low => "LOW",
                        Height::Normal => "NORMAL",
                        Height::Tall => "TALL",
                    }),
                    Habit::Forget => if self.sure { "TAP AGAIN TO FORGET" } else { "FORGET MY WORDS" }.to_string(),
                };
                scene.text(face, &text, Font::Bold, 13.0, if habit == Habit::Forget && self.sure { GOLD } else { TEXT });
            }
        }
    }

    fn hint(&self, scene: &mut Scene, face: Rect, text: &str) {
        scene.items.push(Item {
            area: Rect::new(face.x, face.y + 3.0, face.w - 5.0, 13.0),
            shape: Shape::Text { text: text.to_string(), font: Font::Plain, size: 11.0, color: FAINT, side: Side::End, shrink: false },
        });
    }

    fn show_emoji(&self, scene: &mut Scene) {
        let grid = self.grid();
        let first = (self.scroll / EMOJI_ROW) as usize;
        for row in first..(first + (grid.h / EMOJI_ROW) as usize + 2).min(self.rows.len()) {
            for column in 0..self.rows[row].len() {
                let number = row * COLUMNS + column;
                let area = self.emoji_area(number);
                let held = self.fingers.iter().any(|finger| finger.on == On::Emoji(number) && finger.doing == Doing::Tap);
                if held {
                    scene.fill(area.inset(4.0, 2.0), PRESSED, 8.0);
                }
                let (text, tones) = self.emoji(number);
                scene.emoji(area, &text, 34.0);
                if !tones.is_empty() {
                    scene.fill(Rect::new(area.x + area.w - 10.0, area.y + area.h - 9.0, 4.0, 4.0), FAINT, 2.0);
                }
            }
        }
        // The rows that stick out are covered.
        scene.fill(Rect::new(0.0, 0.0, WIDTH, STRIP), BACK, 0.0);
        let below = grid.y + grid.h;
        scene.fill(Rect::new(0.0, below, WIDTH, self.height() - below), BACK, 0.0);
    }

    fn show_finger(&self, scene: &mut Scene, finger: &Finger) {
        match (&finger.doing, &finger.on) {
            (Doing::Tap, On::Key(key)) if self.settings.popups && self.typist.field().kind != Kind::Password => {
                let text = match key.act {
                    Act::Letter(letter) if self.typist.shift() != Shift::Off => letter.to_ascii_uppercase().to_string(),
                    Act::Letter(letter) => letter.to_string(),
                    _ => return,
                };
                let wide = KEY * 1.24;
                let x = (key.area.x + key.area.w / 2.0 - wide / 2.0).clamp(1.0, WIDTH - wide - 1.0);
                let high = 56.0_f32.min(key.area.y + 2.0);
                let area = Rect::new(x, key.area.y - high + 2.0, wide, high);
                scene.fill(area, RAISED, 10.0);
                scene.text(area, &text, Font::Plain, 34.0, TEXT);
            }
            (Doing::Choose { texts, place, left, top, wide }, on) => {
                let high = 54.0;
                let all = Rect::new(*left, *top, wide * texts.len() as f32, high);
                scene.fill(Rect::new(all.x - 2.0, all.y - 2.0, all.w + 4.0, all.h + 4.0), DARK, 12.0);
                scene.fill(all, RAISED, 10.0);
                for (at, text) in texts.iter().enumerate() {
                    let area = Rect::new(left + at as f32 * wide, *top, *wide, high);
                    if at == *place {
                        scene.fill(area.inset(2.0, 2.0), GOLD, 8.0);
                    }
                    let ink = if at == *place { DARK } else { TEXT };
                    match (on, text.as_str()) {
                        (On::Emoji(_), _) => scene.emoji(area, text, 32.0),
                        (_, "⚙") => scene.text(area, "\u{f013}", Font::Icons, 20.0, ink),
                        _ => scene.text(area, text, Font::Plain, 25.0, ink),
                    }
                }
            }
            (Doing::Draw, _) => {
                let mut way: Vec<Point> = finger.way.clone();
                // Only the end of a long way is shown.
                while length(&way) > 260.0 && way.len() > 2 {
                    way.drain(..way.len().div_ceil(8));
                }
                scene.items.push(Item { area: Rect::new(0.0, 0.0, WIDTH, self.height()), shape: Shape::Trail { way, color: GOLD } });
            }
            _ => {}
        }
    }
}

/// Puts the characters above their key, the first right over it if there is room.
fn choice(texts: Vec<String>, key: Rect) -> Doing {
    let wide = 46.0_f32.min((WIDTH - 8.0) / texts.len() as f32);
    let all = wide * texts.len() as f32;
    let middle = key.x + key.w / 2.0;
    let mut left = middle - wide / 2.0;
    let mut texts = texts;
    if left + all > WIDTH - 4.0 {
        // To the left instead, so that the first is still over the key.
        if middle + wide / 2.0 - all >= 4.0 {
            texts.reverse();
            left = middle + wide / 2.0 - all;
        } else {
            left = WIDTH - 4.0 - all;
        }
    }
    let left = left.clamp(4.0, (WIDTH - 4.0 - all).max(4.0));
    let place = (((middle - left) / wide).max(0.0) as usize).min(texts.len() - 1);
    Doing::Choose { texts, place, left, top: (key.y - 56.0).max(1.0), wide }
}

struct Scene {
    items: Vec<Item>,
}

impl Scene {
    fn fill(&mut self, area: Rect, color: Color, round: f32) {
        self.items.push(Item { area, shape: Shape::Fill { color, round } });
    }

    fn text(&mut self, area: Rect, text: &str, font: Font, size: f32, color: Color) {
        let shape = Shape::Text { text: text.to_string(), font, size, color, side: Side::Middle, shrink: false };
        self.items.push(Item { area, shape });
    }

    fn emoji(&mut self, area: Rect, text: &str, size: f32) {
        let (x, y) = area.middle();
        let area = Rect::new(x - size / 2.0, y - size / 2.0, size, size);
        self.items.push(Item { area, shape: Shape::Emoji(text.to_string()) });
    }
}

#[cfg(test)]
mod tests {
    use super::super::typist::Out;
    use super::super::{emoji, words};
    use super::*;

    struct Hand {
        board: Board,
        text: String,
        pressed: Vec<(Press, bool, bool)>,
        now: Instant,
    }

    impl Hand {
        fn new(kind: Kind) -> Self {
            let [list, next, signs] = words::parts().unwrap();
            let typist = Typist::new(words::Words::new(&list, &next), emoji::by_word(&signs));
            let mut board = Board::new(typist, emoji::groups(&signs), Settings::from_value(&Value::Null), true);
            board.enter_field(Field { kind, empty: true, learn: true });
            Self { board, text: String::new(), pressed: Vec::new(), now: Instant::now() }
        }

        fn apply(&mut self) {
            for out in self.board.typist.take_out() {
                match out {
                    Out::Type(text) => self.text.push_str(&text),
                    Out::Erase(count) => (0..count).for_each(|_| drop(self.text.pop())),
                    Out::Press { key, shift, control } => self.pressed.push((key, shift, control)),
                }
            }
        }

        fn middle(&self, act: Act) -> Point {
            let key = self.board.keys.iter().find(|key| key.act == act);
            key.unwrap_or_else(|| panic!("no {act:?} on {:?}", self.board.page)).area.middle()
        }

        fn touch(&mut self, id: u64, phase: Phase, at: Point) {
            self.now += Duration::from_millis(30);
            self.board.touch(id, phase, at, self.now);
            self.apply();
        }

        fn tap(&mut self, act: Act) -> &mut Self {
            let at = self.middle(act);
            self.touch(1, Phase::Begin, at);
            self.touch(1, Phase::End, at);
            self.now += Duration::from_millis(500);
            self
        }

        fn waits(&mut self, milliseconds: u64) {
            for _ in 0..milliseconds / 10 {
                self.now += Duration::from_millis(10);
                self.board.tick(self.now);
            }
            self.apply();
        }

        fn types(&mut self, text: &str) -> &mut Self {
            for letter in text.chars() {
                self.tap(if letter == ' ' { Act::Space } else { Act::Letter(letter) });
            }
            self
        }
    }

    #[test]
    fn two_thumbs_may_overlap() {
        let mut hand = Hand::new(Kind::Search);
        let (a, b, c) = (hand.middle(Act::Letter('a')), hand.middle(Act::Letter('b')), hand.middle(Act::Letter('c')));
        hand.touch(1, Phase::Begin, a);
        hand.touch(2, Phase::Begin, b);
        assert_eq!(hand.text, "a");
        hand.touch(1, Phase::End, a);
        hand.touch(3, Phase::Begin, c);
        hand.touch(3, Phase::End, c);
        hand.touch(2, Phase::End, b);
        assert_eq!(hand.text, "abc");
    }

    #[test]
    fn overlapping_thumbs_type_every_letter_at_any_height() {
        let normal = Hand::new(Kind::Search);
        for height in ["low", "normal", "tall"] {
            let mut hand = Hand::new(Kind::Search);
            hand.board.settings = Settings::from_value(&serde_json::json!({"height": height}));
            hand.board.lay_out();
            let text = "this is quick ";
            let mut last = None;
            for (number, letter) in text.chars().enumerate() {
                let act = if letter == ' ' { Act::Space } else { Act::Letter(letter) };
                // On low keys the fingers go where they are used to, near the edge of the lowest row.
                let at = if height == "low" { normal.middle(act) } else { hand.middle(act) };
                hand.touch(number as u64 % 2, Phase::Begin, at);
                if let Some((id, at)) = last.replace((number as u64 % 2, at)) {
                    hand.touch(id, Phase::End, at);
                }
            }
            let (id, at) = last.unwrap();
            hand.touch(id, Phase::End, at);
            assert_eq!(hand.text, text, "{height}");
        }
    }

    #[test]
    fn a_long_press_offers_other_characters() {
        let mut hand = Hand::new(Kind::Search);
        let e = hand.middle(Act::Letter('e'));
        hand.touch(1, Phase::Begin, e);
        hand.waits(400);
        hand.touch(1, Phase::End, e);
        assert_eq!(hand.text, "3");
        hand.touch(1, Phase::Begin, e);
        hand.waits(400);
        hand.touch(1, Phase::Move, (e.0 + 46.0, e.1 - 20.0));
        hand.touch(1, Phase::End, (e.0 + 46.0, e.1 - 20.0));
        assert_eq!(hand.text, "3é");
        // Near the edge they go to the left.
        let l = hand.middle(Act::Letter('l'));
        hand.touch(1, Phase::Begin, l);
        hand.waits(400);
        hand.touch(1, Phase::End, l);
        assert_eq!(hand.text, "3é)");
    }

    #[test]
    fn a_drawn_word_is_typed() {
        let mut hand = Hand::new(Kind::Text);
        let way: Vec<Point> = "hello".chars().map(|letter| hand.middle(Act::Letter(letter))).collect();
        hand.touch(1, Phase::Begin, way[0]);
        for pair in way.windows(2) {
            for step in 1..=10 {
                let share = step as f32 / 10.0;
                hand.touch(1, Phase::Move, (pair[0].0 + (pair[1].0 - pair[0].0) * share, pair[0].1 + (pair[1].1 - pair[0].1) * share));
            }
        }
        assert!(hand.board.scene().iter().any(|item| matches!(item.shape, Shape::Trail { .. })));
        hand.touch(1, Phase::End, way[4]);
        assert_eq!(hand.text, "Hello");
        hand.types("yes ");
        assert_eq!(hand.text, "Hello yes ");
    }

    #[test]
    fn backspace_repeats_and_then_takes_words() {
        let mut hand = Hand::new(Kind::Search);
        hand.types("one two three four five six seven eight nine ten eleven");
        let at = hand.middle(Act::Backspace);
        hand.touch(1, Phase::Begin, at);
        assert!(hand.text.ends_with("eleve"));
        hand.waits(1000);
        assert!(hand.text.len() < 48 && hand.text.len() > 35, "{}", hand.text);
        hand.waits(3000);
        assert!(hand.text.len() < 12, "{}", hand.text);
        hand.touch(1, Phase::End, at);
        let rest = hand.text.clone();
        hand.waits(1000);
        assert_eq!(hand.text, rest);
    }

    #[test]
    fn a_finger_on_space_moves_the_cursor() {
        let mut hand = Hand::new(Kind::Text);
        let at = hand.middle(Act::Space);
        hand.touch(1, Phase::Begin, at);
        hand.touch(1, Phase::Move, (at.0 - 20.0, at.1));
        hand.touch(1, Phase::Move, (at.0 - 20.0 - 3.5 * CURSOR, at.1));
        hand.touch(1, Phase::End, (at.0 - 20.0 - 3.5 * CURSOR, at.1));
        assert_eq!(hand.pressed, [(Press::Left, false, false); 3]);
        assert_eq!(hand.text, "");
    }

    #[test]
    fn signs_come_with_a_slide_and_go_again() {
        let mut hand = Hand::new(Kind::Search);
        let from = hand.middle(Act::Page(Page::Signs));
        hand.touch(1, Phase::Begin, from);
        let to = hand.middle(Act::Sign("$"));
        hand.touch(1, Phase::Move, to);
        hand.touch(1, Phase::End, to);
        assert_eq!((hand.text.as_str(), hand.board.page), ("$", Page::Letters));
        hand.tap(Act::Page(Page::Signs)).tap(Act::Sign("5")).tap(Act::Space);
        assert_eq!((hand.text.as_str(), hand.board.page), ("$5 ", Page::Letters));
    }

    #[test]
    fn fields_bring_their_own_keys() {
        assert_eq!(Hand::new(Kind::Number).board.page, Page::Numbers);
        assert!(Hand::new(Kind::Email).board.keys.iter().any(|key| key.act == Act::Sign("@")));
        let normal = Hand::new(Kind::Text).board.height();
        let hand = Hand::new(Kind::Password);
        assert!(hand.board.height() > normal);
        // Nobody reads a password over the shoulder.
        let mut hand = hand;
        let q = hand.middle(Act::Letter('q'));
        let calm = hand.board.scene().len();
        hand.touch(1, Phase::Begin, q);
        assert_eq!(hand.board.scene().len(), calm);
    }

    #[test]
    fn emoji_are_scrolled_typed_and_remembered() {
        let mut hand = Hand::new(Kind::Text);
        hand.tap(Act::Page(Page::Emoji));
        hand.touch(1, Phase::Begin, (30.0, STRIP + 20.0));
        hand.touch(1, Phase::End, (30.0, STRIP + 20.0));
        assert_eq!(hand.text, "😀");
        hand.touch(1, Phase::Begin, (30.0, STRIP + 150.0));
        for step in 1..8 {
            hand.touch(1, Phase::Move, (30.0, STRIP + 150.0 - 15.0 * step as f32));
        }
        hand.touch(1, Phase::End, (30.0, STRIP + 45.0));
        let scrolled = hand.board.scroll;
        assert!(scrolled > 50.0);
        hand.waits(200);
        assert!(hand.board.scroll > scrolled);
        hand.waits(4000);
        assert_eq!((hand.text.as_str(), hand.board.speed), ("😀", 0.0));
        // The people, with the tones of their skin.
        let sign = (WIDTH * 2.5 / 10.0, 20.0);
        hand.touch(1, Phase::Begin, sign);
        hand.touch(1, Phase::End, sign);
        assert_eq!(hand.board.shown_group(), 2);
        hand.touch(1, Phase::Begin, (30.0, STRIP + 20.0));
        hand.waits(400);
        hand.touch(1, Phase::End, (30.0, STRIP + 20.0));
        assert_eq!(hand.text, "😀👋🏻");
        assert_eq!(hand.board.settings.recent, ["👋🏻", "😀"]);
        assert_eq!(Settings::from_value(&hand.board.settings.as_value()), hand.board.settings);
    }

    #[test]
    fn text_is_edited_and_habits_are_changed() {
        let mut hand = Hand::new(Kind::Text);
        hand.touch(1, Phase::Begin, (10.0, 10.0));
        hand.touch(1, Phase::End, (10.0, 10.0));
        hand.tap(Act::Edit(Edit::Select)).tap(Act::Edit(Edit::Left)).tap(Act::Edit(Edit::Copy)).tap(Act::Edit(Edit::Left));
        assert_eq!(hand.pressed, [
            (Press::Left, true, false), (Press::Letter('c'), false, true), (Press::Left, false, false),
        ]);
        hand.board.open(Page::Habits);
        let high = hand.board.height();
        hand.tap(Act::Habit(Habit::Digits)).tap(Act::Habit(Habit::Correct));
        assert!(hand.board.height() > high && hand.board.changed && !hand.board.typist.habits.correct);
        hand.board.typist.words.learn("Xyzzyx", None, true);
        hand.tap(Act::Habit(Habit::Forget));
        assert_eq!(hand.board.typist.words.own.uses("Xyzzyx"), 2);
        hand.tap(Act::Habit(Habit::Forget));
        assert_eq!(hand.board.typist.words.own.uses("Xyzzyx"), 0);
    }

    #[test]
    fn a_resting_finger_does_not_keep_the_phone_busy() {
        let mut hand = Hand::new(Kind::Text);
        let at = hand.middle(Act::Space);
        hand.touch(1, Phase::Begin, at);
        hand.waits(400);
        let next = hand.board.tick(hand.now);
        assert!(next.is_none_or(|next| next > hand.now + Duration::from_secs(60)));
    }

    #[test]
    fn slips_of_the_finger_are_weighed_by_where_it_was() {
        let mut hand = Hand::new(Kind::Text);
        // "hello" with the second letter on the edge between "w" and "e".
        for letter in "hwllo".chars() {
            let (x, y) = hand.middle(Act::Letter(letter));
            let at = if letter == 'w' { (x + 20.0, y) } else { (x, y) };
            hand.touch(1, Phase::Begin, at);
            hand.touch(1, Phase::End, at);
        }
        assert_eq!(hand.text, "Hwllo");
        hand.tap(Act::Space);
        assert_eq!(hand.text, "Hello ");
    }

    /// Draws a word as a hand does: it waits and creeps before it sets off, slows down at each
    /// letter, misses it, cuts the corner and trembles. `slow` is the time for the width of a key.
    fn glide(hand: &mut Hand, word: &str, waits: u64, slow: f32, slip: f32, seed: &mut u32) {
        let mut chance = || {
            *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (*seed >> 8) as f32 / (1 << 23) as f32 - 1.0
        };
        let corners: Vec<Point> = word
            .chars()
            .map(|letter| hand.middle(Act::Letter(letter)))
            .map(|(x, y)| (x + chance() * slip * KEY, y + chance() * slip * KEY))
            .collect();
        let mut way = Vec::new();
        let mut from = corners[0];
        for step in 0..waits / 8 {
            way.push((from.0 + step as f32 * 0.25, from.1));
        }
        from = way.last().copied().unwrap_or(from);
        for &to in &corners[1..] {
            let far = (to.0 - from.0).hypot(to.1 - from.1);
            let steps = ((60.0 + slow * far / KEY) / 8.0).max(2.0) as usize;
            for step in 1..=steps {
                let time = step as f32 / steps as f32;
                let share = time * time * time * (10.0 - 15.0 * time + 6.0 * time * time);
                way.push((from.0 + (to.0 - from.0) * share, from.1 + (to.1 - from.1) * share));
            }
            from = to;
        }
        for place in 3..way.len().saturating_sub(3) {
            let near = &way[place - 3..place + 4];
            way[place] = (near.iter().map(|at| at.0).sum::<f32>() / 7.0, near.iter().map(|at| at.1).sum::<f32>() / 7.0);
        }
        for (place, at) in way.iter().enumerate() {
            let at = (at.0 + chance() * 0.5, at.1 + chance() * 0.5);
            hand.now += Duration::from_millis(8);
            hand.board.touch(1, if place == 0 { Phase::Begin } else { Phase::Move }, at, hand.now);
            hand.board.tick(hand.now);
        }
        hand.board.touch(1, Phase::End, *way.last().unwrap(), hand.now);
        hand.apply();
        hand.now += Duration::from_millis(300);
    }

    #[test]
    fn a_hesitant_finger_can_draw_too() {
        let mut seed = 7;
        for height in ["low", "normal", "tall"] {
            for (waits, slow) in [(0, 40.0), (0, 120.0), (100, 80.0), (200, 100.0), (250, 200.0)] {
                let (mut right, mut all) = (0, 0);
                let mut wrong = Vec::new();
                for text in ["we are going to the store", "please call me when you get home", "what time is dinner tonight",
                             "see you there in ten minutes", "was the weather good today", "that sounds great thanks"] {
                    let mut hand = Hand::new(Kind::Text);
                    hand.board.settings = Settings::from_value(&serde_json::json!({"height": height}));
                    hand.board.lay_out();
                    for word in text.split(' ') {
                        glide(&mut hand, word, waits, slow, 0.25, &mut seed);
                    }
                    for (meant, got) in text.split(' ').zip(hand.text.split(' ').chain(std::iter::repeat("-"))) {
                        all += 1;
                        if got.to_lowercase() == meant {
                            right += 1;
                        } else {
                            wrong.push(format!("{meant}: {got}"));
                        }
                    }
                }
                println!("{height}, waits {waits} ms, {slow} ms a key: {right} of {all} {wrong:?}");
                assert!(right + 2 >= all);
            }
        }
    }

    #[test]
    fn a_finger_that_leaves_the_other_characters_draws() {
        let mut hand = Hand::new(Kind::Text);
        let way: Vec<Point> = "hello".chars().map(|letter| hand.middle(Act::Letter(letter))).collect();
        hand.touch(1, Phase::Begin, way[0]);
        hand.waits(500);
        assert!(matches!(hand.board.fingers[0].doing, Doing::Choose { .. }));
        for pair in way.windows(2) {
            for step in 1..=12 {
                let part = step as f32 / 12.0;
                hand.touch(1, Phase::Move, (pair[0].0 + (pair[1].0 - pair[0].0) * part, pair[0].1 + (pair[1].1 - pair[0].1) * part));
            }
        }
        hand.touch(1, Phase::End, way[4]);
        assert_eq!(hand.text, "Hello");
    }

    #[test]
    fn a_quick_slip_is_still_a_tap() {
        let mut hand = Hand::new(Kind::Text);
        let (x, y) = hand.middle(Act::Letter('h'));
        hand.touch(1, Phase::Begin, (x, y));
        hand.touch(1, Phase::Move, (x + 20.0, y));
        hand.touch(1, Phase::End, (x + 36.0, y));
        assert_eq!(hand.text, "H");
    }

    /// Types a text with fingers that miss the middle of a key by `scatter` keys, and returns how
    /// many of the words come out as they were meant.
    fn words_right(hand: &mut Hand, typed: &str, meant: &str, scatter: f32, seed: &mut u32) -> (usize, String) {
        let mut chance = || {
            // A sum of twelve is as good as a normal distribution.
            let sum: f32 = (0..12).map(|_| {
                *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (*seed >> 8) as f32 / (1 << 24) as f32
            }).sum();
            (sum - 6.0) * scatter * KEY
        };
        hand.board.enter_field(Field { kind: Kind::Text, empty: true, learn: false });
        hand.text.clear();
        for letter in typed.chars() {
            let act = match letter {
                ' ' => Act::Space,
                letter => Act::Letter(letter.to_ascii_lowercase()),
            };
            let (x, y) = hand.middle(act);
            let at = if letter == ' ' { (x, y) } else { (x + chance(), y + chance()) };
            hand.touch(1, Phase::Begin, at);
            hand.touch(1, Phase::End, at);
            hand.now += Duration::from_millis(400);
        }
        let right = meant.split(' ').zip(hand.text.split(' ')).filter(|(meant, got)| meant == got).count();
        (right, hand.text.clone())
    }

    #[test]
    fn everyday_typing_comes_out_as_it_was_meant() {
        let mut hand = Hand::new(Kind::Text);
        let mut seed = 7;
        let (mut right, mut all) = (0, 0);
        for _ in 0..4 {
            for text in [
                "I will be there in about ten minutes", "Can you pick up some milk on the way home", "What time does the movie start tonight",
                "Thank you so much for the birthday present", "The kids are already asleep so please be quiet", "Did you see the game last night",
                "I think we should leave early tomorrow morning", "Sorry I missed your call I was in a meeting", "Let me know when you get to the airport",
                "We need to talk about the trip next weekend", "My phone is almost dead I will call you later", "How was your first day at the new job",
                "The weather looks great for a walk on the beach", "Could you send me the address again", "Dinner is ready come down before it gets cold",
            ] {
                let (good, got) = words_right(&mut hand, &format!("{text} "), text, 0.24, &mut seed);
                let count = text.split(' ').count();
                if good < count {
                    println!("{text}: {got}");
                }
                (right, all) = (right + good, all + count);
            }
        }
        println!("{right} of {all} words with a scattered finger");
        let (mut spelled, mut slips) = (0, 0);
        for (typed, meant) in SLIPS {
            let (good, got) = words_right(&mut hand, &format!("so {typed} "), &format!("So {meant}"), 0.1, &mut seed);
            let same = good == 1 + meant.split(' ').count();
            if !same {
                println!("{typed}, {meant}: {got}");
            }
            (spelled, slips) = (spelled + usize::from(same), slips + 1);
        }
        println!("{spelled} of {slips} slips");
        let kept = ODD.iter().filter(|odd| {
            let odd = odd.to_lowercase();
            let (good, got) = words_right(&mut hand, &format!("so {odd} "), &format!("So {odd}"), 0.0, &mut seed);
            if good < 2 {
                println!("{odd}: {got}");
            }
            good == 2 || got.to_lowercase() == format!("so {odd} ")
        });
        let kept = kept.count();
        println!("{kept} of {} odd words stay", ODD.len());
        assert!(kept * 10 >= ODD.len() * 8);
        assert!(right * 100 >= all * 95 && spelled * 100 >= slips * 95);
    }

    const SLIPS: [(&str, &str); 64] = [
        ("helo", "hello"), ("hapen", "happen"), ("litle", "little"), ("beter", "better"), ("tomorow", "tomorrow"), ("adress", "address"),
        ("finaly", "finally"), ("realy", "really"), ("untill", "until"), ("allways", "always"), ("teh", "the"), ("adn", "and"),
        ("taht", "that"), ("thier", "their"), ("freind", "friend"), ("wierd", "weird"), ("recieve", "receive"), ("beleive", "believe"),
        ("becuase", "because"), ("becase", "because"), ("definately", "definitely"), ("seperate", "separate"), ("tommorow", "tomorrow"), ("gona", "gonna"),
        ("wich", "which"), ("whith", "with"), ("waht", "what"), ("yuo", "you"), ("hte", "the"), ("jsut", "just"),
        ("konw", "know"), ("poeple", "people"), ("peple", "people"), ("shoud", "should"), ("woudl", "would"), ("culd", "could"),
        ("dont", "don't"), ("didnt", "didn't"), ("wasnt", "wasn't"), ("im", "I'm"), ("youre", "you're"), ("isnt", "isn't"),
        ("goverment", "government"), ("enviroment", "environment"), ("neccessary", "necessary"), ("occured", "occurred"), ("begining", "beginning"), ("writting", "writing"),
        ("restarant", "restaurant"), ("calender", "calendar"), ("embarass", "embarrass"), ("suprise", "surprise"), ("probaly", "probably"), ("diferent", "different"),
        ("intresting", "interesting"), ("freinds", "friends"), ("somthing", "something"), ("everthing", "everything"), ("togehter", "together"), ("thnaks", "thanks"),
        ("mornign", "morning"), ("tongiht", "tonight"), ("alot", "a lot"), ("infront", "in front"),
    ];

    /// Names and the like that no dictionary knows.
    const ODD: [&str; 24] = [
        "Kowalczyk", "Nguyet", "Xiaoming", "Okonkwo", "Siobhan", "Zsofia", "Thijs", "Marisol", "Dagny", "Anouk", "Ezgi", "Ravindra",
        "kubectl", "nginx", "wlan", "gdb", "hygge", "umami", "ramen", "bibimbap", "pierogi", "gnocchi", "cortado", "pho",
    ];
}
