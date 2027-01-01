//! What Abacus draws itself: its keys, the line that is typed, formulas, graphs and tables.

use super::eval::{show, Angle, Memory};
use super::expr::Expr;
use super::keys::{Act, Key, Tone};
use super::layout::{lines, Drawn, Piece};
use super::plot::{self, color_of, grid, Kind, Look, Mark, Scene, Window};
use crate::list::{Pointer, Press, TAP_DISTANCE};
use crate::pinch::Listener;
use crate::vision::grid::DrawPicture;
use crate::vision::stills::free;
use makepad_widgets::*;
use std::cell::RefCell;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Instant;

const INK: Vec4 = vec4(236.0 / 255.0, 234.0 / 255.0, 228.0 / 255.0, 1.0);
const QUIET: Vec4 = vec4(163.0 / 255.0, 168.0 / 255.0, 179.0 / 255.0, 1.0);
const FAINT: Vec4 = vec4(94.0 / 255.0, 99.0 / 255.0, 112.0 / 255.0, 1.0);
const AMBER: Vec4 = vec4(212.0 / 255.0, 154.0 / 255.0, 66.0 / 255.0, 1.0);
const GROUND: Vec4 = vec4(16.0 / 255.0, 17.0 / 255.0, 20.0 / 255.0, 1.0);
const PANEL: Vec4 = vec4(23.0 / 255.0, 25.0 / 255.0, 30.0 / 255.0, 1.0);
const RAISED: Vec4 = vec4(33.0 / 255.0, 36.0 / 255.0, 43.0 / 255.0, 1.0);
const LINE: Vec4 = vec4(46.0 / 255.0, 50.0 / 255.0, 59.0 / 255.0, 1.0);

fn size_of(draw: &mut DrawText, cx: &mut Cx2d, size: f64, text: &str) -> Vec2d {
    draw.text_style.font_size = size as f32;
    // Spaces at the end count too.
    let kept = text.trim_end_matches(' ');
    let size_in_points = |draw: &mut DrawText, cx: &mut Cx2d, text: &str| {
        let size = draw.layout(cx, 0.0, 0.0, None, false, Align::default(), text).size_in_lpxs;
        dvec2(size.width as f64, size.height as f64)
    };
    let mut found = size_in_points(draw, cx, kept);
    found.x += (text.len() - kept.len()) as f64 * size * 0.35;
    found
}

/// Writes a text with its middle line at a height.
fn write_at(draw: &mut DrawText, cx: &mut Cx2d, pos: Vec2d, size: f64, color: Vec4, text: &str) {
    let high = size_of(draw, cx, size, text).y;
    draw.color = color;
    draw.draw_abs(cx, dvec2(pos.x, pos.y - high * 0.5), text);
}

fn write_middle(draw: &mut DrawText, cx: &mut Cx2d, rect: Rect, size: f64, color: Vec4, text: &str) {
    let wide = size_of(draw, cx, size, text).x;
    // A label that is too long gets smaller.
    let size = size * ((rect.size.x - 4.0) / wide.max(1.0)).min(1.0);
    let found = size_of(draw, cx, size, text);
    draw.color = color;
    draw.draw_abs(cx, rect.pos + (rect.size - found) * 0.5, text);
}

fn fill(draw: &mut DrawColor, cx: &mut Cx2d, rect: Rect, color: Vec4) {
    draw.color = color;
    draw.draw_abs(cx, rect);
}

fn tone_of([r, g, b]: [u8; 3]) -> Vec4 {
    vec4(f32::from(r) / 255.0, f32::from(g) / 255.0, f32::from(b) / 255.0, 1.0)
}

// Keys

const GAP: f64 = 4.0;
const REPEATS_AFTER: f64 = 0.45;
const REPEATS_EVERY: f64 = 0.07;

#[derive(Script, ScriptHook, Widget)]
pub struct AbacusKeys {
    #[uid]
    uid: WidgetUid,
    #[source]
    source: ScriptObjectRef,
    #[walk]
    walk: Walk,
    #[live]
    layout: Layout,
    #[redraw]
    #[rust]
    area: Area,
    #[live]
    draw_box: DrawColor,
    #[live]
    draw_label: DrawText,
    #[live(20.0)]
    large: f64,
    #[live(13.0)]
    small: f64,
    #[rust]
    rows: &'static [&'static [Key]],
    #[rust]
    open: Option<Act>,
    /// Letters are written as capitals, and the key for that is lit.
    #[rust]
    shifted: bool,
    #[rust]
    enter: &'static str,
    #[rust]
    down: Option<(usize, usize)>,
    #[rust]
    timer: Timer,
    /// Keys that repeat themselves while they are held.
    #[rust]
    repeated: bool,
}

fn key_rect(rows: &[&[Key]], rect: Rect, row: usize, place: usize) -> Rect {
    let high = (rect.size.y + GAP) / rows.len() as f64;
    let total: f64 = rows[row].iter().map(|key| key.wide).sum();
    let unit = (rect.size.x + GAP) / total;
    let before: f64 = rows[row][..place].iter().map(|key| key.wide).sum();
    Rect {
        pos: rect.pos + dvec2(before * unit, row as f64 * high),
        size: dvec2(rows[row][place].wide * unit - GAP, high - GAP),
    }
}

/// The key at a point. There are no gaps for a finger to fall into.
fn key_at(rows: &[&[Key]], rect: Rect, at: Vec2d) -> Option<(usize, usize)> {
    if !rect.contains(at) || rows.is_empty() {
        return None;
    }
    let row = (((at.y - rect.pos.y) / (rect.size.y + GAP) * rows.len() as f64) as usize).min(rows.len() - 1);
    let place = rows[row].iter().enumerate().position(|(place, _)| {
        let key = key_rect(rows, rect, row, place);
        at.x < key.pos.x + key.size.x + GAP * 0.5
    });
    Some((row, place.unwrap_or(rows[row].len() - 1)))
}

impl AbacusKeys {
    pub fn show(&mut self, cx: &mut Cx, rows: &'static [&'static [Key]], open: Option<Act>, shifted: bool, enter: &'static str, high: f64) {
        if !std::ptr::eq(self.rows, rows) || (self.open, self.shifted, self.enter) != (open, shifted, enter) {
            if !std::ptr::eq(self.rows, rows) {
                self.down = None;
            }
            (self.rows, self.open, self.shifted, self.enter) = (rows, open, shifted, enter);
            self.walk.height = Size::Fixed(high);
            self.area.redraw(cx);
        }
    }

    /// Keys act as soon as they are touched, so that fast fingers lose nothing.
    pub fn follow(&mut self, cx: &mut Cx, pointer: Pointer) -> Option<Act> {
        match pointer {
            Pointer::Down(at) => {
                let (row, place) = key_at(self.rows, self.area.rect(cx), at)?;
                self.down = Some((row, place));
                self.area.redraw(cx);
                let act = self.rows[row][place].act;
                if matches!(act, Act::Back | Act::Left | Act::Right) {
                    self.repeated = false;
                    self.timer = cx.start_timeout(REPEATS_AFTER);
                }
                Some(act)
            }
            Pointer::Move(_) => None,
            Pointer::Up(_) | Pointer::Cancel => {
                if self.down.take().is_some() {
                    cx.stop_timer(std::mem::replace(&mut self.timer, Timer::empty()));
                    self.area.redraw(cx);
                }
                None
            }
        }
    }

    pub fn pass_time(&mut self, cx: &mut Cx, event: &Event) -> Option<Act> {
        self.timer.is_event(event)?;
        let (row, place) = self.down?;
        if !self.repeated {
            self.repeated = true;
            self.timer = cx.start_interval(REPEATS_EVERY);
        }
        Some(self.rows.get(row)?.get(place)?.act)
    }
}

impl Widget for AbacusKeys {
    fn draw_walk(&mut self, cx: &mut Cx2d, _scope: &mut Scope, walk: Walk) -> DrawStep {
        cx.begin_turtle(walk, self.layout);
        let rect = cx.turtle().rect();
        fill(&mut self.draw_box, cx, rect, GROUND);
        for (row, keys) in self.rows.iter().enumerate() {
            for (place, key) in keys.iter().enumerate() {
                let at = key_rect(self.rows, rect, row, place);
                let tone = if Some(key.act) == self.open || key.act == Act::Shift && self.shifted { Tone::Open } else { key.tone };
                let (ground, ink) = match tone {
                    Tone::Digit => (RAISED, INK),
                    Tone::Sign => (PANEL, AMBER),
                    Tone::Quiet => (PANEL, QUIET),
                    Tone::Main => (AMBER, GROUND),
                    Tone::Open => (LINE, INK),
                };
                let pressed = self.down == Some((row, place));
                fill(&mut self.draw_box, cx, at, if pressed { LINE } else { ground });
                let label = if key.act == Act::Enter { self.enter } else { key.label };
                let upper;
                let label = if self.shifted && label.chars().count() == 1 && label != "θ" {
                    upper = label.to_uppercase();
                    upper.as_str()
                } else {
                    label
                };
                let size = if label.chars().count() == 1 { self.large } else { self.small };
                let ink = if pressed && tone == Tone::Main { INK } else { ink };
                write_middle(&mut self.draw_label, cx, at, size, ink, label);
            }
        }
        cx.end_turtle_with_area(&mut self.area);
        DrawStep::done()
    }

    fn handle_event(&mut self, _cx: &mut Cx, _event: &Event, _scope: &mut Scope) {}
}

// The line that is typed

const ENTRY: f64 = 17.0;

#[derive(Script, ScriptHook, Widget)]
pub struct AbacusEntry {
    #[uid]
    uid: WidgetUid,
    #[source]
    source: ScriptObjectRef,
    #[walk]
    walk: Walk,
    #[live]
    layout: Layout,
    #[redraw]
    #[rust]
    area: Area,
    #[live]
    draw_box: DrawColor,
    #[live]
    draw_text: DrawText,
    #[rust]
    text: String,
    /// In letters, not bytes.
    #[rust]
    cursor: usize,
    #[rust]
    hint: String,
    /// Where each letter begins on screen, and the end of the last one.
    #[rust]
    places: Vec<f64>,
    #[rust]
    scroll: f64,
    #[rust]
    down: bool,
}

impl AbacusEntry {
    pub fn show(&mut self, cx: &mut Cx, text: &str, cursor: usize, hint: &str) {
        if self.text != text || self.cursor != cursor || self.hint != hint {
            (self.text, self.cursor, self.hint) = (text.to_string(), cursor, hint.to_string());
            self.area.redraw(cx);
        }
    }

    /// Returns the letter that the cursor goes to.
    pub fn follow(&mut self, cx: &mut Cx, pointer: Pointer) -> Option<usize> {
        let at = match pointer {
            Pointer::Down(at) => {
                self.down = self.area.rect(cx).contains(at);
                at
            }
            Pointer::Move(at) => at,
            Pointer::Up(_) | Pointer::Cancel => {
                self.down = false;
                return None;
            }
        };
        if !self.down {
            return None;
        }
        (0..self.places.len()).min_by(|a, b| (self.places[*a] - at.x).abs().total_cmp(&(self.places[*b] - at.x).abs()))
    }
}

impl Widget for AbacusEntry {
    fn draw_walk(&mut self, cx: &mut Cx2d, _scope: &mut Scope, walk: Walk) -> DrawStep {
        cx.begin_turtle(walk, self.layout);
        let rect = cx.turtle().rect();
        fill(&mut self.draw_box, cx, rect, PANEL);
        let (left, room) = (rect.pos.x + 12.0, rect.size.x - 24.0);
        let y = rect.pos.y + rect.size.y * 0.5;
        // Each letter has its own place, so that the cursor fits between any two.
        let letters: Vec<String> = self.text.chars().map(String::from).collect();
        let mut ends = vec![0.0];
        for letter in &letters {
            let wide = if letter == " " { ENTRY * 0.35 } else { size_of(&mut self.draw_text, cx, ENTRY, letter).x };
            ends.push(ends.last().copied().unwrap_or(0.0) + wide);
        }
        let cursor = ends[self.cursor.min(letters.len())];
        self.scroll = self.scroll.min((ends[letters.len()] - room).max(0.0)).clamp((cursor - room).max(0.0), cursor.max(0.0));
        if letters.is_empty() {
            write_at(&mut self.draw_text, cx, dvec2(left + 6.0, y), 13.0, FAINT, &self.hint);
        }
        for (place, letter) in letters.iter().enumerate() {
            let (from, to) = (ends[place] - self.scroll, ends[place + 1] - self.scroll);
            if from >= -0.5 && to <= room + 1.0 {
                let sign = "+−×÷^=(),{}[]<>≤≥|→".contains(letter.as_str());
                write_at(&mut self.draw_text, cx, dvec2(left + from, y), ENTRY, if sign { QUIET } else { INK }, letter);
            }
        }
        let at = Rect { pos: dvec2(left + cursor - self.scroll - 1.0, y - 13.0), size: dvec2(2.0, 26.0) };
        fill(&mut self.draw_box, cx, at, AMBER);
        self.places = ends.iter().map(|end| left + end - self.scroll).collect();
        cx.end_turtle_with_area(&mut self.area);
        DrawStep::done()
    }

    fn handle_event(&mut self, _cx: &mut Cx, _event: &Event, _scope: &mut Scope) {}
}

// Formulas under one another

/// A line of the tape, or of the list of graphs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    pub question: Option<Expr>,
    /// What stands in the place of a question that cannot be read.
    pub plain: String,
    pub answer: Option<Expr>,
    /// The decimal value below the answer, or what kind of graph it is.
    pub below: String,
    pub error: String,
    /// The colour of its curve.
    pub color: Option<[u8; 3]>,
    pub marked: bool,
    /// Switched off.
    pub pale: bool,
}

struct Laid {
    question: Vec<Drawn>,
    answer: Vec<Drawn>,
    notes: Vec<String>,
    high: f64,
}

const QUESTION: f64 = 13.0;
const ANSWER: f64 = 18.0;
const NOTE: f64 = 12.0;
const EDGE: f64 = 12.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TapeTap {
    pub item: usize,
    /// On the answer, or for a graph on its right side.
    pub right: bool,
}

#[derive(Script, ScriptHook, Widget)]
pub struct AbacusTape {
    #[uid]
    uid: WidgetUid,
    #[source]
    source: ScriptObjectRef,
    #[walk]
    walk: Walk,
    #[live]
    layout: Layout,
    #[redraw]
    #[rust]
    area: Area,
    #[live]
    draw_box: DrawColor,
    #[live]
    draw_text: DrawText,
    #[rust]
    items: Vec<Item>,
    #[rust]
    laid: Vec<Laid>,
    /// What `laid` was made from. Most of a tape stays as it was.
    #[rust]
    laid_items: Vec<Item>,
    #[rust]
    laid_for: f64,
    /// The newest is at the bottom and always seen first.
    #[rust]
    from_bottom: bool,
    /// How far it is scrolled from where it begins.
    #[rust]
    scroll: f64,
    #[rust]
    held: Option<(Vec2d, f64)>,
    #[rust]
    press: Press<TapeTap>,
    /// Where the items are on screen.
    #[rust]
    places: Vec<(usize, Rect)>,
}

impl AbacusTape {
    pub fn show(&mut self, cx: &mut Cx, items: Vec<Item>, from_bottom: bool) {
        if self.items == items && self.from_bottom == from_bottom {
            return;
        }
        if self.items.len() != items.len() || self.from_bottom != from_bottom {
            // What is new is at the end.
            self.scroll = if from_bottom || items.len() < self.items.len() { 0.0 } else { f64::MAX };
        }
        (self.items, self.from_bottom) = (items, from_bottom);
        self.area.redraw(cx);
    }

    fn high(&self) -> f64 {
        self.laid.iter().map(|laid| laid.high).sum()
    }

    pub fn follow(&mut self, cx: &mut Cx, pointer: Pointer) -> Option<TapeTap> {
        let rect = self.area.rect(cx);
        match pointer {
            Pointer::Down(at) if rect.contains(at) => self.held = Some((at, self.scroll)),
            Pointer::Move(at) => {
                if let Some((start, scroll)) = self.held {
                    let way = at.y - start.y;
                    let most = (self.high() - rect.size.y).max(0.0);
                    let wanted = (if self.from_bottom { scroll + way } else { scroll - way }).clamp(0.0, most);
                    if way.abs() > TAP_DISTANCE && wanted != self.scroll {
                        self.scroll = wanted;
                        self.area.redraw(cx);
                    }
                }
            }
            Pointer::Up(_) | Pointer::Cancel => self.held = None,
            Pointer::Down(_) => {}
        }
        let places = &self.places;
        self.press.follow(pointer, |at| {
            let (item, place) = places.iter().find(|(_, place)| place.contains(at) && rect.contains(at))?;
            Some(TapeTap { item: *item, right: at.x > place.pos.x + place.size.x * 0.55 })
        })
    }

    fn lay_out(&mut self, cx: &mut Cx2d, wide: f64) {
        let room = wide - 2.0 * EDGE;
        let old = std::mem::take(&mut self.laid).into_iter().zip(std::mem::take(&mut self.laid_items));
        let mut old: Vec<Option<(Laid, Item)>> = if self.laid_for == wide { old.map(Some).collect() } else { Vec::new() };
        let draw = RefCell::new((&mut self.draw_text, cx));
        let measure = |text: &str, size: f64| {
            let (draw, cx) = &mut *draw.borrow_mut();
            size_of(draw, cx, size, text).x
        };
        self.laid = self
            .items
            .iter()
            .enumerate()
            .map(|(place, item)| {
                if let Some((laid, _)) = old.get_mut(place).and_then(|old| old.take_if(|(_, old)| old == item)) {
                    return laid;
                }
                let inner = if item.color.is_some() { room - 80.0 } else { room };
                let size = if item.color.is_some() { ANSWER } else { QUESTION };
                let question = match &item.question {
                    Some(question) => lines(question, size, inner, &measure),
                    None => lines(&Expr::Text(item.plain.clone()), size, inner, &measure),
                };
                let answer = item.answer.as_ref().map_or_else(Vec::new, |answer| lines(answer, ANSWER, room * 0.94, &measure));
                let mut notes = Vec::new();
                for text in [&item.below, &item.error] {
                    if !text.is_empty() {
                        notes.extend(wrapped(text, room, &|text| measure(text, NOTE)));
                    }
                }
                let high = question.iter().chain(&answer).map(|line| line.high() + 4.0).sum::<f64>()
                    + notes.len() as f64 * NOTE * 1.55
                    + 20.0;
                Laid { question, answer, notes, high }
            })
            .collect();
        self.laid_items = self.items.clone();
        self.laid_for = wide;
    }
}

/// Breaks a sentence into lines between its words.
fn wrapped(text: &str, room: f64, measure: &dyn Fn(&str) -> f64) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split(' ') {
        match lines.last_mut() {
            Some(line) if measure(&format!("{line} {word}")) <= room => {
                line.push(' ');
                line.push_str(word);
            }
            _ => lines.push(word.to_string()),
        }
    }
    lines
}

/// Draws a formula with its left end and its middle at a point.
fn draw_formula(text: &mut DrawText, bar: &mut DrawColor, cx: &mut Cx2d, drawn: &Drawn, at: Vec2d, ink: Vec4) {
    for piece in &drawn.pieces {
        match piece {
            Piece::Text { x, y, size, text: letters } => write_at(text, cx, at + dvec2(*x, *y), *size, ink, letters),
            Piece::Bar { x, y, wide, high } => {
                fill(bar, cx, Rect { pos: at + dvec2(*x, *y), size: dvec2(*wide, *high) }, ink);
            }
            Piece::Stroke { x, y, to, thick } => {
                // Short slices, one for each half point that it goes up or down.
                let (from, to) = (at + dvec2(*x, *y), at + dvec2(to.0, to.1));
                let count = ((to.y - from.y).abs() * 2.0).ceil().clamp(1.0, 400.0);
                let step = (to - from) / count;
                // As wide across as the stroke is thick.
                let across = thick * step.length() / step.y.abs().max(step.length() * 0.3);
                for slice in 0..count as usize {
                    let start = from + step * slice as f64;
                    let pos = dvec2(start.x + step.x * 0.5 - across * 0.5, start.y.min(start.y + step.y));
                    fill(bar, cx, Rect { pos, size: dvec2(across, step.y.abs()) }, ink);
                }
            }
        }
    }
}

impl Widget for AbacusTape {
    fn draw_walk(&mut self, cx: &mut Cx2d, _scope: &mut Scope, walk: Walk) -> DrawStep {
        cx.begin_turtle(walk, self.layout);
        let rect = cx.turtle().rect();
        if self.laid_for != rect.size.x || self.laid_items != self.items {
            self.lay_out(cx, rect.size.x);
        }
        fill(&mut self.draw_box, cx, rect, GROUND);
        let whole = self.high();
        self.scroll = self.scroll.clamp(0.0, (whole - rect.size.y).max(0.0));
        let mut top = if self.from_bottom { rect.pos.y + rect.size.y - whole + self.scroll } else { rect.pos.y - self.scroll };
        self.places.clear();
        for (place, (item, laid)) in self.items.iter().zip(&self.laid).enumerate() {
            let here = Rect { pos: dvec2(rect.pos.x, top), size: dvec2(rect.size.x, laid.high) };
            top += laid.high;
            if here.pos.y + here.size.y <= rect.pos.y || here.pos.y >= rect.pos.y + rect.size.y {
                continue;
            }
            self.places.push((place, here));
            if item.marked {
                fill(&mut self.draw_box, cx, here, PANEL);
                fill(&mut self.draw_box, cx, Rect { pos: here.pos, size: dvec2(3.0, here.size.y) }, AMBER);
            }
            let line = Rect { pos: here.pos + dvec2(0.0, here.size.y - 1.0), size: dvec2(here.size.x, 1.0) };
            fill(&mut self.draw_box, cx, line, PANEL);
            let mut y = here.pos.y + 9.0;
            let mut left = here.pos.x + EDGE;
            if let Some(color) = item.color {
                let box_ = Rect { pos: dvec2(left, here.pos.y + 14.0), size: dvec2(10.0, here.size.y - 28.0) };
                fill(&mut self.draw_box, cx, box_, if item.pale { LINE } else { tone_of(color) });
                left += 24.0;
                let side = Rect { pos: dvec2(here.pos.x + here.size.x - 60.0, here.pos.y), size: dvec2(52.0, here.size.y) };
                write_middle(&mut self.draw_text, cx, side, 11.0, QUIET, if item.pale { "OFF" } else { "ON" });
            }
            let ink = match (item.pale, item.color.is_some()) {
                (true, _) => FAINT,
                (false, true) => INK,
                (false, false) => QUIET,
            };
            let is_seen = |y: f64, line: &Drawn| y + line.high() > rect.pos.y && y < rect.pos.y + rect.size.y;
            for line in &laid.question {
                if is_seen(y, line) {
                    draw_formula(&mut self.draw_text, &mut self.draw_box, cx, line, dvec2(left, y + line.up), ink);
                }
                y += line.high() + 4.0;
            }
            for line in &laid.answer {
                let x = here.pos.x + here.size.x - EDGE - line.wide;
                if is_seen(y, line) {
                    draw_formula(&mut self.draw_text, &mut self.draw_box, cx, line, dvec2(x, y + line.up), INK);
                }
                y += line.high() + 4.0;
            }
            for (number, note) in laid.notes.iter().enumerate() {
                let wrong = !item.error.is_empty() && (item.below.is_empty() || number > 0);
                let wide = size_of(&mut self.draw_text, cx, NOTE, note).x;
                let x = if item.color.is_some() { left } else { here.pos.x + here.size.x - EDGE - wide };
                let ink = if wrong { AMBER } else { QUIET };
                write_at(&mut self.draw_text, cx, dvec2(x, y + NOTE * 0.75), NOTE, ink, note);
                y += NOTE * 1.55;
            }
        }
        cx.end_turtle_with_area(&mut self.area);
        DrawStep::done()
    }

    fn handle_event(&mut self, _cx: &mut Cx, _event: &Event, _scope: &mut Scope) {}
}

// Graphs

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Finger {
    /// Moves the window.
    #[default]
    Move,
    /// Runs along a curve.
    Trace,
    /// Measures an area below a curve.
    Area,
}

/// What a picture is painted from.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Graphs {
    pub lines: Vec<(usize, String)>,
    pub memory: Memory,
    pub angle: Angle,
    pub solid: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Job {
    graphs: Graphs,
    window: Window,
    look: Look,
    area: Option<(usize, f64, f64)>,
    wide: usize,
    high: usize,
    density: f64,
    marks: bool,
}

struct Picture {
    job: Job,
    pixels: Vec<u32>,
    marks: Vec<Mark>,
    /// The heights between which surfaces are shown.
    range: (f64, f64),
}

fn paint(jobs: Receiver<Job>, pictures: Sender<Picture>) {
    while let Ok(mut job) = jobs.recv() {
        // Only the last one counts.
        while let Ok(next) = jobs.try_recv() {
            job = next;
        }
        let curves: Vec<(usize, Kind)> = job
            .graphs
            .lines
            .iter()
            .filter_map(|(number, text)| Some((*number, plot::read(text, &job.graphs.memory, job.graphs.angle).ok()?)))
            .collect();
        let (canvas, marks, range) = if job.graphs.solid {
            let (canvas, range) = plot::paint_surfaces(&curves, job.look, job.wide, job.high, job.density, false);
            (canvas, Vec::new(), range)
        } else {
            let scene = Scene {
                window: job.window,
                wide: job.wide,
                high: job.high,
                density: job.density,
                curves: &curves,
                area: job.area,
                light: false,
            };
            let functions: Vec<_> = curves
                .iter()
                .filter_map(|(number, kind)| match kind {
                    Kind::Curve(formula) => Some((*number, formula)),
                    _ => None,
                })
                .collect();
            let marks = if job.marks { plot::marks(&functions, job.window) } else { Vec::new() };
            (plot::paint(&scene), marks, (0.0, 0.0))
        };
        if pictures.send(Picture { pixels: canvas.pixels, job, marks, range }).is_err() {
            return;
        }
        SignalToUI::set_ui_signal();
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GraphAction {
    /// The window or the view has changed.
    Moved,
    /// A finger is at this x, and y.
    At(f64, f64),
    /// An area is measured from the first to the second x.
    Between(f64, f64),
    Tapped(Mark),
}

/// More pixels than this across cost time and are not seen.
const MOST_PIXELS: f64 = 1080.0;

#[derive(Script, ScriptHook, Widget)]
pub struct AbacusGraph {
    #[uid]
    uid: WidgetUid,
    #[source]
    source: ScriptObjectRef,
    #[walk]
    walk: Walk,
    #[live]
    layout: Layout,
    #[redraw]
    #[rust]
    area: Area,
    #[live]
    draw_box: DrawColor,
    #[live]
    draw_picture: DrawPicture,
    #[live]
    draw_text: DrawText,
    #[rust]
    graphs: Graphs,
    #[rust]
    pub window: Window,
    #[rust]
    pub look: Look,
    #[rust]
    shaded: Option<(usize, f64, f64)>,
    /// The point that is traced, and its colour.
    #[rust]
    point: Option<(f64, f64, [u8; 3])>,
    #[rust]
    marks_on: bool,
    #[rust]
    finger: Finger,
    #[rust]
    held: Option<(Vec2d, Window, Look, bool)>,
    #[rust]
    jobs: Option<Sender<Job>>,
    #[rust]
    pictures: Option<Receiver<Picture>>,
    #[rust]
    asked: Option<Job>,
    #[rust]
    waiting: bool,
    #[rust]
    shown: Option<(Job, Texture, Vec<Mark>, (f64, f64))>,
    /// Both axes should be equally long.
    #[rust]
    square: bool,
    #[rust]
    last_tap: Option<(Instant, Vec2d)>,
    #[rust]
    fingers: Option<Listener>,
    /// How far two fingers were apart when they came, what lay between them, and how it was seen.
    #[rust]
    pinch: Option<(f64, (f64, f64), Window, Look)>,
    #[rust]
    density: f64,
}

/// The window in which a spot lies between the fingers, at a part of the way from its left and its top.
fn pinched(window: Window, by: f64, spot: (f64, f64), at: Vec2d) -> Window {
    let (wide, high) = (window.wide() * by, window.high() * by);
    let (left, top) = (spot.0 - at.x * wide, spot.1 + at.y * high);
    Window { x: (left, left + wide), y: (top - high, top) }
}

impl AbacusGraph {
    pub fn show(&mut self, cx: &mut Cx, graphs: Graphs, finger: Finger, marks: bool) {
        if self.graphs != graphs || self.finger != finger || self.marks_on != marks {
            (self.graphs, self.finger, self.marks_on) = (graphs, finger, marks);
            self.area.redraw(cx);
        }
    }

    pub fn set_point(&mut self, cx: &mut Cx, point: Option<(f64, f64, [u8; 3])>) {
        if self.point != point {
            self.point = point;
            self.area.redraw(cx);
        }
    }

    pub fn shade(&mut self, cx: &mut Cx, area: Option<(usize, f64, f64)>) {
        if self.shaded != area {
            self.shaded = area;
            self.area.redraw(cx);
        }
    }

    pub fn set_window(&mut self, cx: &mut Cx, window: Window) {
        if window.is_sound() && self.window != window {
            self.window = window;
            self.area.redraw(cx);
        }
    }

    pub fn set_look(&mut self, cx: &mut Cx, look: Look) {
        if self.look != look {
            self.look = look;
            self.area.redraw(cx);
        }
    }

    /// Makes both axes equally long as soon as the size is known.
    pub fn make_square(&mut self, cx: &mut Cx) {
        self.square = true;
        self.area.redraw(cx);
    }

    /// Gives back what the graph needs while nobody looks at it.
    pub fn rest(&mut self, cx: &mut Cx) {
        if let Some((_, texture, ..)) = self.shown.take() {
            free(cx, &texture);
        }
        (self.asked, self.held) = (None, None);
        self.forget_fingers();
    }

    pub fn forget_fingers(&mut self) {
        (self.pinch, self.fingers) = (None, None);
    }

    /// Follows two fingers, which zoom and move the graph. Returns true if they did.
    pub fn follow_fingers(&mut self, cx: &mut Cx) -> bool {
        if self.fingers.is_none() {
            self.fingers = Listener::start();
        }
        let fingers = self.fingers.as_ref().map(Listener::fingers).unwrap_or_default();
        let [a, b] = fingers[..] else {
            if self.pinch.take().is_some() {
                self.area.redraw(cx);
            }
            return false;
        };
        let rect = self.area.rect(cx);
        let point = |at: (f64, f64)| dvec2(at.0, at.1) / self.density.max(0.1);
        let (a, b) = (point(a), point(b));
        let (apart, middle) = ((a - b).length().max(24.0), (a + b) * 0.5);
        let Some((before, spot, window, look)) = self.pinch else {
            if rect.contains(a) && rect.contains(b) {
                self.pinch = Some((apart, self.plane(rect, middle), self.window, self.look));
                // What the first finger was about to do does not count any more.
                (self.held, self.last_tap) = (None, None);
            }
            return false;
        };
        let by = before / apart;
        if self.graphs.solid {
            self.set_look(cx, Look { reach: (look.reach * by).clamp(1e-6, 1e6), ..self.look });
        } else {
            self.set_window(cx, pinched(window, by, spot, (middle - rect.pos) / rect.size));
        }
        true
    }

    fn plane(&self, rect: Rect, at: Vec2d) -> (f64, f64) {
        (
            self.window.x.0 + (at.x - rect.pos.x) / rect.size.x * self.window.wide(),
            self.window.y.1 - (at.y - rect.pos.y) / rect.size.y * self.window.high(),
        )
    }

    fn screen(&self, rect: Rect, x: f64, y: f64) -> Vec2d {
        rect.pos
            + dvec2(
                (x - self.window.x.0) / self.window.wide() * rect.size.x,
                (self.window.y.1 - y) / self.window.high() * rect.size.y,
            )
    }

    pub fn follow(&mut self, cx: &mut Cx, pointer: Pointer) -> Option<GraphAction> {
        let rect = self.area.rect(cx);
        match pointer {
            Pointer::Down(at) => {
                if !rect.contains(at) {
                    return None;
                }
                self.held = Some((at, self.window, self.look, false));
                let (x, y) = self.plane(rect, at);
                (!self.graphs.solid && self.finger == Finger::Trace).then_some(GraphAction::At(x, y))
            }
            Pointer::Move(at) => {
                let (start, window, look, moved) = self.held?;
                let way = at - start;
                if !moved && way.length() < TAP_DISTANCE {
                    return None;
                }
                self.held = Some((start, window, look, true));
                if self.graphs.solid {
                    let tilt = (look.tilt + way.y * 0.008).clamp(-0.2, 1.5);
                    self.set_look(cx, Look { turn: look.turn - way.x * 0.009, tilt, ..look });
                    return Some(GraphAction::Moved);
                }
                match self.finger {
                    Finger::Move => {
                        let moved = window.moved(-way.x / rect.size.x * window.wide(), way.y / rect.size.y * window.high());
                        self.set_window(cx, moved);
                        Some(GraphAction::Moved)
                    }
                    Finger::Trace => {
                        let (x, y) = self.plane(rect, at);
                        Some(GraphAction::At(x, y))
                    }
                    Finger::Area => Some(GraphAction::Between(self.plane(rect, start).0, self.plane(rect, at).0)),
                }
            }
            Pointer::Up(at) => {
                let (_, _, _, moved) = self.held.take()?;
                // The numbers come back, and the points that matter are looked for.
                self.area.redraw(cx);
                if moved || self.graphs.solid {
                    return None;
                }
                let near = self.shown.as_ref().and_then(|(_, _, marks, _)| {
                    let away = |mark: &&Mark| (self.screen(rect, mark.x, mark.y) - at).length();
                    marks.iter().filter(|mark| away(mark) < 28.0).min_by(|a, b| away(a).total_cmp(&away(b))).copied()
                });
                if let Some(mark) = near {
                    return Some(GraphAction::Tapped(mark));
                }
                let twice = self.last_tap.take().is_some_and(|(when, place)| when.elapsed().as_secs_f64() < 0.3 && (place - at).length() < 40.0);
                if twice && self.finger == Finger::Move {
                    let around = self.plane(rect, at);
                    self.set_window(cx, self.window.zoomed(0.5, around));
                    return Some(GraphAction::Moved);
                }
                self.last_tap = Some((Instant::now(), at));
                None
            }
            Pointer::Cancel => {
                self.held = None;
                None
            }
        }
    }

    pub fn take_picture(&mut self, cx: &mut Cx) {
        let Some(picture) = self.pictures.as_ref().and_then(|pictures| pictures.try_iter().last()) else {
            return;
        };
        self.waiting = false;
        let Picture { job, mut pixels, marks, range } = picture;
        let (width, height) = (job.wide, job.high);
        let texture = match self.shown.take() {
            Some((_, texture, ..)) if texture.get_format(cx).vec_width_height() == Some((width, height)) => {
                texture.swap_vec_u32(cx, &mut pixels);
                texture
            }
            old => {
                if let Some((_, texture, ..)) = old {
                    free(cx, &texture);
                }
                let (data, updated) = (Some(pixels), TextureUpdated::Full);
                Texture::new_with_format(cx, TextureFormat::VecBGRAu8_32 { width, height, data, updated })
            }
        };
        self.shown = Some((job, texture, marks, range));
        self.area.redraw(cx);
    }

    fn ask(&mut self, size: Vec2d, density: f64) {
        if size.x < 10.0 || size.y < 10.0 {
            return;
        }
        let density = density.min(MOST_PIXELS / size.x).max(1.0);
        let job = Job {
            graphs: self.graphs.clone(),
            window: self.window,
            look: self.look,
            area: self.shaded,
            wide: (size.x * density).round() as usize,
            high: (size.y * density).round() as usize,
            density,
            // While a finger moves the window, nobody can read them.
            marks: self.marks_on && self.held.is_none() && self.pinch.is_none(),
        };
        if self.waiting || self.asked.as_ref() == Some(&job) {
            return;
        }
        if self.jobs.is_none() {
            let (jobs, receiver) = mpsc::channel();
            let (sender, pictures) = mpsc::channel();
            let painter = std::thread::Builder::new().name("abacus-painter".to_string()).spawn(move || paint(receiver, sender));
            if let Err(error) = painter {
                log!("mobile-os-shell: Abacus cannot paint: {error}");
                return;
            }
            (self.jobs, self.pictures) = (Some(jobs), Some(pictures));
        }
        self.asked = Some(job.clone());
        self.waiting = self.jobs.as_ref().is_some_and(|jobs| jobs.send(job).is_ok());
        if !self.waiting {
            self.jobs = None;
        }
    }

    fn numbers(&mut self, cx: &mut Cx2d, rect: Rect) {
        let window = self.window;
        let zero = self.screen(rect, 0.0, 0.0);
        let (bottom, right) = (rect.pos.y + rect.size.y, rect.pos.x + rect.size.x);
        let step = grid(window.wide(), 8.0);
        // Every second line has a number, where they would touch one another.
        let places = (window.wide().abs().max(window.x.0.abs().max(window.x.1.abs())) / step).log10() + 2.0;
        let every = if rect.size.x / (window.wide() / step) < places * 9.0 { 2.0 } else { 1.0 } * step;
        let y = zero.y.clamp(rect.pos.y + 2.0, bottom - 16.0) + 9.0;
        let mut line = (window.x.0 / every).ceil();
        while line * every <= window.x.1 {
            if line != 0.0 {
                let text = show(line * every, 6);
                let wide = size_of(&mut self.draw_text, cx, 9.0, &text).x;
                let x = self.screen(rect, line * every, 0.0).x - wide * 0.5;
                if x > rect.pos.x && x + wide < right {
                    write_at(&mut self.draw_text, cx, dvec2(x, y), 9.0, QUIET, &text);
                }
            }
            line += 1.0;
        }
        let step = grid(window.high(), 8.0 * rect.size.y / rect.size.x);
        let mut line = (window.y.0 / step).ceil();
        while line * step <= window.y.1 {
            if line != 0.0 {
                let text = show(line * step, 6);
                let wide = size_of(&mut self.draw_text, cx, 9.0, &text).x;
                let x = (zero.x - wide - 5.0).clamp(rect.pos.x + 3.0, right - wide - 3.0);
                let y = self.screen(rect, 0.0, line * step).y;
                if y > rect.pos.y + 7.0 && y < bottom - 7.0 {
                    write_at(&mut self.draw_text, cx, dvec2(x, y), 9.0, QUIET, &text);
                }
            }
            line += 1.0;
        }
    }
}

impl Widget for AbacusGraph {
    fn draw_walk(&mut self, cx: &mut Cx2d, _scope: &mut Scope, walk: Walk) -> DrawStep {
        cx.begin_turtle(walk, self.layout);
        let rect = cx.turtle().rect();
        if std::mem::take(&mut self.square) {
            self.window = self.window.squared(rect.size.x, rect.size.y);
        }
        self.density = cx.current_dpi_factor();
        self.ask(rect.size, self.density);
        let solid = self.graphs.solid;
        let covers = self.shown.as_ref().is_some_and(|(job, ..)| job.window == self.window || solid);
        if !covers {
            fill(&mut self.draw_box, cx, rect, GROUND);
        }
        if let Some((job, texture, ..)) = &self.shown {
            if job.graphs.solid == solid {
                // The last picture slides along until the next one is there.
                let (from, to) = if solid {
                    (rect.pos, rect.pos + rect.size)
                } else {
                    (self.screen(rect, job.window.x.0, job.window.y.1), self.screen(rect, job.window.x.1, job.window.y.0))
                };
                let size = to - from;
                let (left, top) = (from.x.max(rect.pos.x), from.y.max(rect.pos.y));
                let (right, bottom) = (to.x.min(rect.pos.x + rect.size.x), to.y.min(rect.pos.y + rect.size.y));
                if right > left && bottom > top {
                    let start = dvec2((left - from.x) / size.x, (top - from.y) / size.y);
                    let span = dvec2((right - left) / size.x, (bottom - top) / size.y);
                    let seen = Rect { pos: dvec2(left, top), size: dvec2(right - left, bottom - top) };
                    let texture = texture.clone();
                    self.draw_picture.draw_part(cx, seen, Some(&texture), start, span);
                }
            }
        }
        if solid {
            let range = self.shown.as_ref().map_or((0.0, 0.0), |shown| shown.3);
            let reach = show(self.look.reach, 4);
            let corners = plot::corners(self.look, rect.size.x, rect.size.y).map(|(x, y)| rect.pos + dvec2(x, y));
            let texts = [String::new(), format!("x = {reach}"), format!("y = {reach}"), format!("z = {}", show(range.1, 4))];
            for (corner, text) in corners.into_iter().zip(&texts).skip(1) {
                let wide = size_of(&mut self.draw_text, cx, 10.0, text).x;
                let x = (corner.x - wide * 0.5).clamp(rect.pos.x + 4.0, rect.pos.x + rect.size.x - wide - 4.0);
                write_at(&mut self.draw_text, cx, dvec2(x, corner.y + if text.starts_with('z') { -12.0 } else { 12.0 }), 10.0, QUIET, text);
            }
        } else {
            self.numbers(cx, rect);
            let marks: Vec<_> = match &self.shown {
                Some((job, _, marks, _)) if job.window == self.window => marks.iter().map(|mark| (mark.x, mark.y, mark.curve)).collect(),
                _ => Vec::new(),
            };
            for (x, y, curve) in marks {
                let at = self.screen(rect, x, y);
                if rect.contains(at) {
                    fill(&mut self.draw_box, cx, Rect { pos: at - dvec2(5.0, 5.0), size: dvec2(10.0, 10.0) }, tone_of(color_of(curve, false)));
                    fill(&mut self.draw_box, cx, Rect { pos: at - dvec2(3.0, 3.0), size: dvec2(6.0, 6.0) }, GROUND);
                }
            }
            if let Some((x, y, color)) = self.point {
                let at = self.screen(rect, x, y);
                if rect.contains(dvec2(at.x, rect.pos.y + 1.0)) {
                    fill(&mut self.draw_box, cx, Rect { pos: dvec2(at.x - 0.5, rect.pos.y), size: dvec2(1.0, rect.size.y) }, FAINT);
                    if rect.contains(at) {
                        fill(&mut self.draw_box, cx, Rect { pos: at - dvec2(7.0, 7.0), size: dvec2(14.0, 14.0) }, INK);
                        fill(&mut self.draw_box, cx, Rect { pos: at - dvec2(5.0, 5.0), size: dvec2(10.0, 10.0) }, tone_of(color));
                    }
                }
            }
        }
        cx.end_turtle_with_area(&mut self.area);
        DrawStep::done()
    }

    fn handle_event(&mut self, _cx: &mut Cx, _event: &Event, _scope: &mut Scope) {}
}

// Tables

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sheet {
    pub heads: Vec<(String, Option<[u8; 3]>)>,
    pub rows: Vec<Vec<String>>,
    pub marked: Option<usize>,
}

const ROW: f64 = 38.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TableAction {
    Row(usize),
    /// The finger has pulled the table by this many rows.
    Pulled(i64),
}

#[derive(Script, ScriptHook, Widget)]
pub struct AbacusTable {
    #[uid]
    uid: WidgetUid,
    #[source]
    source: ScriptObjectRef,
    #[walk]
    walk: Walk,
    #[live]
    layout: Layout,
    #[redraw]
    #[rust]
    area: Area,
    #[live]
    draw_box: DrawColor,
    #[live]
    draw_text: DrawText,
    #[rust]
    sheet: Sheet,
    #[rust]
    held: Option<(f64, i64)>,
    #[rust]
    press: Press<usize>,
}

impl AbacusTable {
    pub fn show(&mut self, cx: &mut Cx, sheet: Sheet) {
        if self.sheet != sheet {
            self.sheet = sheet;
            self.area.redraw(cx);
        }
    }

    /// How many rows are seen.
    pub fn seen(&self, cx: &Cx) -> usize {
        (((self.area.rect(cx).size.y - ROW) / ROW).ceil().max(1.0) as usize).min(60)
    }

    pub fn follow(&mut self, cx: &mut Cx, pointer: Pointer) -> Option<TableAction> {
        let rect = self.area.rect(cx);
        let count = self.sheet.rows.len();
        let tapped = self.press.follow(pointer, |at| {
            let row = ((at.y - rect.pos.y) / ROW).floor() - 1.0;
            (rect.contains(at) && row >= 0.0 && (row as usize) < count).then_some(row as usize)
        });
        if let Some(row) = tapped {
            self.held = None;
            return Some(TableAction::Row(row));
        }
        match pointer {
            Pointer::Down(at) => self.held = rect.contains(at).then_some((at.y, 0)),
            Pointer::Move(at) => {
                if let Some((start, before)) = self.held {
                    let rows = ((start - at.y) / ROW).round() as i64;
                    if rows != before {
                        self.held = Some((start, rows));
                        return Some(TableAction::Pulled(rows - before));
                    }
                }
            }
            Pointer::Up(_) | Pointer::Cancel => self.held = None,
        }
        None
    }
}

impl Widget for AbacusTable {
    fn draw_walk(&mut self, cx: &mut Cx2d, _scope: &mut Scope, walk: Walk) -> DrawStep {
        cx.begin_turtle(walk, self.layout);
        let rect = cx.turtle().rect();
        fill(&mut self.draw_box, cx, rect, GROUND);
        let columns = self.sheet.heads.len().max(1);
        let wide = rect.size.x / columns as f64;
        let cell = |row: usize, column: usize| Rect {
            pos: rect.pos + dvec2(column as f64 * wide, row as f64 * ROW),
            size: dvec2(wide, ROW),
        };
        if !self.sheet.heads.is_empty() {
            fill(&mut self.draw_box, cx, Rect { pos: rect.pos, size: dvec2(rect.size.x, ROW) }, PANEL);
        }
        for (column, (head, color)) in self.sheet.heads.iter().enumerate() {
            let ink = color.map_or(QUIET, tone_of);
            write_middle(&mut self.draw_text, cx, cell(0, column), 12.0, ink, &crate::list::shorten(head, 42 / columns));
        }
        for (row, values) in self.sheet.rows.iter().enumerate() {
            let here = cell(row + 1, 0);
            if here.pos.y + ROW > rect.pos.y + rect.size.y + 0.5 {
                break;
            }
            let whole = Rect { pos: here.pos, size: dvec2(rect.size.x, ROW) };
            if self.sheet.marked == Some(row) {
                fill(&mut self.draw_box, cx, whole, PANEL);
                fill(&mut self.draw_box, cx, Rect { pos: here.pos, size: dvec2(3.0, ROW) }, AMBER);
            }
            fill(&mut self.draw_box, cx, Rect { pos: here.pos + dvec2(0.0, ROW - 1.0), size: dvec2(rect.size.x, 1.0) }, PANEL);
            for (column, value) in values.iter().enumerate() {
                write_middle(&mut self.draw_text, cx, cell(row + 1, column), 14.0, if column == 0 { QUIET } else { INK }, value);
            }
        }
        cx.end_turtle_with_area(&mut self.area);
        DrawStep::done()
    }

    fn handle_event(&mut self, _cx: &mut Cx, _event: &Event, _scope: &mut Scope) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abacus::keys::{of_page, Page, POCKET};

    #[test]
    fn every_point_of_the_keys_is_a_key() {
        let rect = Rect { pos: dvec2(16.0, 400.0), size: dvec2(398.0, 330.0) };
        for rows in [POCKET, of_page(Page::Numbers), of_page(Page::Letters)] {
            for (row, keys) in rows.iter().enumerate() {
                for place in 0..keys.len() {
                    let key = key_rect(rows, rect, row, place);
                    assert!(key.size.x > 30.0 && key.size.y > 30.0);
                    assert_eq!(key_at(rows, rect, key.pos + key.size * 0.5), Some((row, place)));
                    assert!(key_at(rows, rect, key.pos + key.size + dvec2(1.0, 1.0)).is_some() || place + 1 == keys.len() || row + 1 == rows.len());
                }
            }
        }
        assert_eq!(key_at(POCKET, rect, dvec2(10.0, 410.0)), None);
    }

    #[test]
    fn what_lies_between_two_fingers_stays_there() {
        let window = Window { x: (-10.0, 10.0), y: (-20.0, 20.0) };
        assert_eq!(pinched(window, 1.0, (5.0, 10.0), dvec2(0.75, 0.25)), window);
        // Twice as close, with the fingers moved to the middle.
        let near = pinched(window, 0.5, (5.0, 10.0), dvec2(0.5, 0.5));
        assert_eq!(near, Window { x: (0.0, 10.0), y: (0.0, 20.0) });
    }

    #[test]
    fn sentences_break_between_words() {
        let lines = wrapped("There is no value there.", 100.0, &|text| text.len() as f64 * 10.0);
        assert_eq!(lines, ["There is", "no value", "there."]);
        assert_eq!(wrapped("incomprehensible", 10.0, &|text| text.len() as f64), ["incomprehensible"]);
    }
}
