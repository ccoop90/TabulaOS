//! What Chronos draws itself: the month, the wheels for a time, and Home's calendar zone.

use crate::list::{Pointer, Press, TAP_DISTANCE};
use makepad_civil_time::{self as civil, Day};
use makepad_widgets::*;
use std::collections::HashMap;

const HEADING: f64 = 24.0;
const WEEK: f64 = 40.0;
/// The height of one number on a wheel, and how many are seen.
const NOTCH: f64 = 44.0;
const SEEN: f64 = 5.0;
/// How long a wheel takes to come to rest.
const REST: f64 = 0.22;

const INK: Vec4 = vec4(236.0 / 255.0, 234.0 / 255.0, 228.0 / 255.0, 1.0);
const QUIET: Vec4 = vec4(163.0 / 255.0, 168.0 / 255.0, 179.0 / 255.0, 1.0);
const FAINT: Vec4 = vec4(94.0 / 255.0, 99.0 / 255.0, 112.0 / 255.0, 1.0);
const AMBER: Vec4 = vec4(212.0 / 255.0, 154.0 / 255.0, 66.0 / 255.0, 1.0);
const GROUND: Vec4 = vec4(16.0 / 255.0, 17.0 / 255.0, 20.0 / 255.0, 1.0);
const PANEL: Vec4 = vec4(23.0 / 255.0, 25.0 / 255.0, 30.0 / 255.0, 1.0);
const LINE: Vec4 = vec4(46.0 / 255.0, 50.0 / 255.0, 59.0 / 255.0, 1.0);

fn size_of(draw: &mut DrawText, cx: &mut Cx2d, text: &str) -> Vec2d {
    let size = draw.layout(cx, 0.0, 0.0, None, false, Align::default(), text).size_in_lpxs;
    dvec2(size.width as f64, size.height as f64)
}

fn write_middle(draw: &mut DrawText, cx: &mut Cx2d, rect: Rect, color: Vec4, text: &str) {
    let size = size_of(draw, cx, text);
    draw.color = color;
    draw.draw_abs(cx, rect.pos + (rect.size - size) * 0.5, text);
}

/// Writes as much of a text as fits.
fn write_in(draw: &mut DrawText, cx: &mut Cx2d, pos: Vec2d, width: f64, color: Vec4, text: &str) {
    let whole = size_of(draw, cx, text).x;
    draw.color = color;
    if whole <= width {
        draw.draw_abs(cx, pos, text);
        return;
    }
    let letters = text.chars().count() as f64;
    let mut kept = (letters * width / whole) as usize;
    loop {
        let short = crate::list::shorten(text, kept.max(1));
        if kept <= 1 || size_of(draw, cx, &short).x <= width {
            draw.draw_abs(cx, pos, &short);
            return;
        }
        kept -= 1;
    }
}

fn dots(draw: &mut DrawColor, cx: &mut Cx2d, middle: Vec2d, color: Vec4, count: usize) {
    let count = count.min(3) as f64;
    draw.color = color;
    for place in 0..count as usize {
        let x = middle.x + (place as f64 - (count - 1.0) * 0.5) * 7.0;
        draw.draw_abs(cx, Rect { pos: dvec2(x - 2.0, middle.y - 2.0), size: dvec2(4.0, 4.0) });
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MonthAction {
    Day(Day),
    /// To the month before or after.
    Turn(i32),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MonthPage {
    pub year: i32,
    pub month: u32,
    /// 0 is Monday.
    pub first_weekday: u32,
    pub today: Day,
    pub chosen: Day,
    /// How many events the days have.
    pub marks: HashMap<Day, usize>,
}

/// A month with six weeks, so that its height never changes.
#[derive(Script, ScriptHook, Widget)]
pub struct ChronosMonth {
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
    draw_number: DrawText,
    #[live]
    draw_name: DrawText,
    #[rust]
    page: MonthPage,
    #[rust]
    start: Option<Vec2d>,
}

impl ChronosMonth {
    pub fn show(&mut self, cx: &mut Cx, page: MonthPage) {
        if self.page != page {
            self.page = page;
            self.area.redraw(cx);
        }
    }

    pub fn follow(&mut self, cx: &mut Cx, pointer: Pointer) -> Option<MonthAction> {
        let rect = self.area.rect(cx);
        match pointer {
            Pointer::Down(at) => self.start = rect.contains(at).then_some(at),
            Pointer::Up(at) => {
                let way = at - self.start.take()?;
                if way.length() <= TAP_DISTANCE {
                    return day_at(&self.page, rect, at).map(MonthAction::Day);
                }
                if way.x.abs() > 50.0 && way.x.abs() > 1.5 * way.y.abs() {
                    return Some(MonthAction::Turn(if way.x < 0.0 { 1 } else { -1 }));
                }
            }
            Pointer::Cancel => self.start = None,
            Pointer::Move(_) => {}
        }
        None
    }
}

fn day_at(page: &MonthPage, rect: Rect, at: Vec2d) -> Option<Day> {
    let column = ((at.x - rect.pos.x) / (rect.size.x / 7.0)).floor();
    let week = ((at.y - rect.pos.y - HEADING) / WEEK).floor();
    if !(0.0..7.0).contains(&column) || !(0.0..6.0).contains(&week) {
        return None;
    }
    let grid = civil::month_grid(page.year, page.month, page.first_weekday);
    Some(grid[week as usize][column as usize].day)
}

impl Widget for ChronosMonth {
    fn draw_walk(&mut self, cx: &mut Cx2d, _scope: &mut Scope, mut walk: Walk) -> DrawStep {
        walk.height = Size::Fixed(HEADING + 6.0 * WEEK);
        cx.begin_turtle(walk, self.layout);
        let rect = cx.turtle().rect();
        let width = rect.size.x / 7.0;
        // Everything lies on this, so that a touch anywhere is one on the month.
        self.draw_box.color = GROUND;
        self.draw_box.draw_abs(cx, rect);
        for column in 0..7 {
            let name = &civil::weekday_name((self.page.first_weekday + column) % 7)[..1];
            let place = Rect { pos: rect.pos + dvec2(column as f64 * width, 0.0), size: dvec2(width, HEADING) };
            write_middle(&mut self.draw_name, cx, place, QUIET, name);
        }
        if self.page.month > 0 {
            let grid = civil::month_grid(self.page.year, self.page.month, self.page.first_weekday);
            for (week, days) in grid.iter().enumerate() {
                for (column, day) in days.iter().enumerate() {
                    let pos = rect.pos + dvec2(column as f64 * width, HEADING + week as f64 * WEEK);
                    let side = WEEK - 4.0;
                    let box_ = Rect { pos: pos + dvec2((width - side) * 0.5, 2.0), size: dvec2(side, side) };
                    let (chosen, today) = (day.day == self.page.chosen, day.day == self.page.today);
                    let inside = civil::month_of(day.day) == self.page.month;
                    if chosen {
                        self.draw_box.color = AMBER;
                        self.draw_box.draw_abs(cx, box_);
                    } else if today {
                        self.draw_box.color = LINE;
                        self.draw_box.draw_abs(cx, box_);
                    }
                    let ink = match (chosen, inside) {
                        (true, _) => GROUND,
                        (false, true) => INK,
                        (false, false) => FAINT,
                    };
                    let number = Rect { pos: box_.pos, size: dvec2(side, side - 8.0) };
                    write_middle(&mut self.draw_number, cx, number, ink, &civil::to_ymd(day.day).2.to_string());
                    let marks = self.page.marks.get(&day.day).copied().unwrap_or(0);
                    let middle = box_.pos + dvec2(side * 0.5, side - 7.0);
                    let color = if chosen { GROUND } else if inside { AMBER } else { FAINT };
                    dots(&mut self.draw_box, cx, middle, color, marks);
                }
            }
        }
        cx.end_turtle_with_area(&mut self.area);
        DrawStep::done()
    }

    fn handle_event(&mut self, _cx: &mut Cx, _event: &Event, _scope: &mut Scope) {}
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Dial {
    /// An hour and a minute of the day.
    #[default]
    Clock,
    /// Hours, minutes and seconds.
    Length,
}

/// One wheel: how many notches it has, and whether it turns on from the last to the first.
#[derive(Clone, Copy, Debug)]
struct Wheel {
    notches: f64,
    round: bool,
}

impl Dial {
    fn wheels(self) -> [Wheel; 3] {
        let wheel = |notches: u32, round| Wheel { notches: notches as f64, round };
        match self {
            Self::Clock => [wheel(12, true), wheel(60, true), wheel(2, false)],
            Self::Length => [wheel(24, true), wheel(60, true), wheel(60, true)],
        }
    }

    fn face(self, wheel: usize, notch: u32) -> String {
        match (self, wheel) {
            (Self::Clock, 0) => if notch == 0 { "12".to_string() } else { notch.to_string() },
            (Self::Clock, 2) => if notch == 0 { "AM".to_string() } else { "PM".to_string() },
            (Self::Length, 0) => notch.to_string(),
            _ => format!("{notch:02}"),
        }
    }

    /// Where the wheels stand for a minute of the day, or for a number of seconds.
    fn notches(self, value: u32) -> [f64; 3] {
        match self {
            Self::Clock => [value / 60 % 12, value % 60, value / 720],
            Self::Length => [value / 3600, value / 60 % 60, value % 60],
        }
        .map(f64::from)
    }

    fn value(self, places: [f64; 3]) -> u32 {
        let wheels = self.wheels();
        let at = |wheel: usize| places[wheel].round().rem_euclid(wheels[wheel].notches) as u32;
        match self {
            Self::Clock => (at(0) + at(2) * 12) * 60 + at(1),
            Self::Length => at(0) * 3600 + at(1) * 60 + at(2),
        }
    }
}

impl Wheel {
    fn kept(self, place: f64) -> f64 {
        if self.round {
            place
        } else {
            place.clamp(0.0, self.notches - 1.0)
        }
    }
}

struct Hold {
    wheel: usize,
    start: Vec2d,
    place: f64,
    /// Where the finger was last, when, and how fast it moves, in notches a second.
    last: (f64, f64),
    speed: f64,
    moved: bool,
}

struct Turning {
    wheel: usize,
    from: f64,
    to: f64,
    since: f64,
}

/// Three wheels for a time of the day or a length of time.
#[derive(Script, ScriptHook, Widget)]
pub struct ChronosDial {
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
    draw_number: DrawText,
    #[live]
    draw_name: DrawText,
    #[rust]
    dial: Dial,
    #[rust]
    places: [f64; 3],
    #[rust]
    hold: Option<Hold>,
    #[rust]
    turning: Option<Turning>,
    #[rust]
    next_frame: NextFrame,
}

impl ChronosDial {
    pub fn set(&mut self, cx: &mut Cx, dial: Dial, value: u32) {
        if (self.dial, self.value()) != (dial, value) {
            self.dial = dial;
            self.places = dial.notches(value);
            self.hold = None;
            self.turning = None;
            self.area.redraw(cx);
        }
    }

    pub fn value(&self) -> u32 {
        // What a wheel turns to counts already.
        let mut places = self.places;
        if let Some(turning) = &self.turning {
            places[turning.wheel] = turning.to;
        }
        self.dial.value(places)
    }

    /// Returns true when the wheels show another value.
    pub fn follow(&mut self, cx: &mut Cx, pointer: Pointer) -> bool {
        let before = self.value();
        let rect = self.area.rect(cx);
        let now = cx.seconds_since_app_start();
        match pointer {
            Pointer::Down(at) if rect.contains(at) => {
                self.finish_turning();
                let wheel = (((at.x - rect.pos.x) / rect.size.x * 3.0) as usize).min(2);
                let place = self.places[wheel];
                self.hold = Some(Hold { wheel, start: at, place, last: (at.y, now), speed: 0.0, moved: false });
            }
            Pointer::Move(at) => {
                if let Some(hold) = &mut self.hold {
                    hold.moved |= (at.y - hold.start.y).abs() > TAP_DISTANCE * 0.5;
                    if hold.moved {
                        self.places[hold.wheel] =
                            self.dial.wheels()[hold.wheel].kept(hold.place - (at.y - hold.start.y) / NOTCH);
                        let passed = (now - hold.last.1).max(0.001);
                        hold.speed = 0.6 * hold.speed - 0.4 * (at.y - hold.last.0) / NOTCH / passed;
                        self.area.redraw(cx);
                    }
                    hold.last = (at.y, now);
                }
            }
            Pointer::Up(at) => {
                if let Some(hold) = self.hold.take() {
                    let to = if hold.moved {
                        // A finger that stood still before it let go throws nothing.
                        let speed = if now - hold.last.1 > 0.08 { 0.0 } else { hold.speed };
                        self.places[hold.wheel] + (speed * 0.18).clamp(-12.0, 12.0)
                    } else {
                        // A tap on a number above or below the middle brings it there.
                        hold.place + ((at.y - rect.pos.y) / NOTCH - SEEN * 0.5).round()
                    };
                    self.turn(cx, hold.wheel, to, now);
                }
            }
            Pointer::Cancel => {
                if let Some(hold) = self.hold.take() {
                    self.turn(cx, hold.wheel, self.places[hold.wheel], now);
                }
            }
            Pointer::Down(_) => {}
        }
        self.value() != before
    }

    fn turn(&mut self, cx: &mut Cx, wheel: usize, to: f64, now: f64) {
        let to = self.dial.wheels()[wheel].kept(to.round());
        self.turning = Some(Turning { wheel, from: self.places[wheel], to, since: now });
        self.next_frame = cx.new_next_frame();
    }

    fn finish_turning(&mut self) {
        if let Some(turning) = self.turning.take() {
            self.places[turning.wheel] = turning.to;
        }
    }

    pub fn is_held(&self) -> bool {
        self.hold.is_some()
    }
}

impl Widget for ChronosDial {
    fn draw_walk(&mut self, cx: &mut Cx2d, _scope: &mut Scope, mut walk: Walk) -> DrawStep {
        walk.height = Size::Fixed(NOTCH * SEEN);
        cx.begin_turtle(walk, self.layout);
        let rect = cx.turtle().rect();
        self.draw_box.color = PANEL;
        self.draw_box.draw_abs(cx, rect);
        let middle = rect.pos.y + rect.size.y * 0.5;
        self.draw_box.color = LINE;
        self.draw_box.draw_abs(cx, Rect { pos: dvec2(rect.pos.x, middle - NOTCH * 0.5), size: dvec2(rect.size.x, NOTCH) });
        let width = rect.size.x / 3.0;
        for (wheel, spec) in self.dial.wheels().into_iter().enumerate() {
            let place = self.places[wheel];
            let nearest = place.round();
            for step in -3..=3 {
                let notch = nearest + step as f64;
                let y = middle + (notch - place) * NOTCH;
                // Nothing is cut off at the edges, so what does not fit is left out.
                if (y - middle).abs() > NOTCH * (SEEN * 0.5 - 0.5) + 1.0 || !spec.round && spec.kept(notch) != notch {
                    continue;
                }
                let far = ((y - middle).abs() / NOTCH).min(2.0) as f32;
                let ink = if far < 0.5 { AMBER } else if far < 1.5 { QUIET } else { FAINT };
                let text = self.dial.face(wheel, notch.rem_euclid(spec.notches) as u32);
                let pos = dvec2(rect.pos.x + wheel as f64 * width, y - NOTCH * 0.5);
                write_middle(&mut self.draw_number, cx, Rect { pos, size: dvec2(width, NOTCH) }, ink, &text);
            }
            if self.dial == Dial::Length {
                let pos = dvec2(rect.pos.x + (wheel as f64 + 0.5) * width + 22.0, middle - 6.0);
                self.draw_name.color = QUIET;
                self.draw_name.draw_abs(cx, pos, ["h", "min", "s"][wheel]);
            }
        }
        if self.dial == Dial::Clock {
            let pos = dvec2(rect.pos.x + width - 20.0, middle - NOTCH * 0.5);
            write_middle(&mut self.draw_number, cx, Rect { pos, size: dvec2(40.0, NOTCH) }, AMBER, ":");
        }
        cx.end_turtle_with_area(&mut self.area);
        DrawStep::done()
    }

    fn handle_event(&mut self, cx: &mut Cx, event: &Event, _scope: &mut Scope) {
        if self.next_frame.is_event(event).is_none() {
            return;
        }
        if let Some(turning) = &self.turning {
            let part = ((cx.seconds_since_app_start() - turning.since) / REST).min(1.0);
            let eased = 1.0 - (1.0 - part).powi(3);
            self.places[turning.wheel] = turning.from + (turning.to - turning.from) * eased;
            if part >= 1.0 {
                self.finish_turning();
            } else {
                self.next_frame = cx.new_next_frame();
            }
            self.area.redraw(cx);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ZoneAction {
    Month,
    Day(Day),
    /// The line about the next event.
    Next,
    /// The next alarm, or the timer that runs.
    Status,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ZonePage {
    pub month: String,
    pub status: String,
    pub next: String,
    pub today: Day,
    /// The days of this week, with how many events they have.
    pub week: Vec<(Day, usize)>,
}

/// The calendar that always stands on Home: this week, what comes next, and the next alarm.
#[derive(Script, ScriptHook, Widget)]
pub struct ChronosZone {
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
    draw_title: DrawText,
    #[live]
    draw_number: DrawText,
    #[live]
    draw_name: DrawText,
    #[rust]
    page: ZonePage,
    #[rust]
    press: Press<ZoneAction>,
}

const EDGE: f64 = 12.0;
const TOP: f64 = 32.0;
const DAYS: f64 = 48.0;

/// What a tap in the zone means. Every point of it means something.
fn zone_at(page: &ZonePage, size: Vec2d, at: Vec2d) -> Option<ZoneAction> {
    if at.x < 0.0 || at.y < 0.0 || at.x > size.x || at.y > size.y {
        return None;
    }
    if at.y < TOP {
        let status = !page.status.is_empty() && at.x > size.x * 0.5;
        return Some(if status { ZoneAction::Status } else { ZoneAction::Month });
    }
    if at.y < TOP + DAYS {
        let column = ((at.x - EDGE) / ((size.x - 2.0 * EDGE) / 7.0)).clamp(0.0, 6.0) as usize;
        return page.week.get(column).map(|(day, _)| ZoneAction::Day(*day));
    }
    Some(ZoneAction::Next)
}

impl ChronosZone {
    pub fn show(&mut self, cx: &mut Cx, page: ZonePage) {
        if self.page != page {
            self.page = page;
            self.area.redraw(cx);
        }
    }

    pub fn follow(&mut self, cx: &mut Cx, pointer: Pointer) -> Option<ZoneAction> {
        let rect = self.area.rect(cx);
        let page = &self.page;
        self.press.follow(pointer, |at| zone_at(page, rect.size, at - rect.pos))
    }
}

impl Widget for ChronosZone {
    fn draw_walk(&mut self, cx: &mut Cx2d, _scope: &mut Scope, walk: Walk) -> DrawStep {
        cx.begin_turtle(walk, self.layout);
        let rect = cx.turtle().rect();
        self.draw_box.color = vec4(36.0 / 255.0, 59.0 / 255.0, 85.0 / 255.0, 1.0);
        self.draw_box.draw_abs(cx, rect);
        let (left, inner) = (rect.pos.x + EDGE, rect.size.x - 2.0 * EDGE);
        let mut room = inner;
        if !self.page.status.is_empty() {
            let width = size_of(&mut self.draw_name, cx, &self.page.status).x.min(inner * 0.6);
            write_in(&mut self.draw_name, cx, dvec2(left + inner - width, rect.pos.y + 11.0), width + 1.0, AMBER, &self.page.status);
            room -= width + EDGE;
        }
        write_in(&mut self.draw_title, cx, dvec2(left, rect.pos.y + 9.0), room, INK, &self.page.month);
        let width = inner / 7.0;
        for (column, (day, marks)) in self.page.week.iter().enumerate() {
            let pos = dvec2(left + column as f64 * width, rect.pos.y + TOP);
            let today = *day == self.page.today;
            if today {
                let box_ = Rect { pos: pos + dvec2((width - 38.0) * 0.5, 0.0), size: dvec2(38.0, DAYS - 2.0) };
                self.draw_box.color = AMBER;
                self.draw_box.draw_abs(cx, box_);
            }
            let (ink, quiet) = if today { (GROUND, GROUND) } else if *day < self.page.today { (QUIET, QUIET) } else { (INK, QUIET) };
            let name = &civil::weekday_name(civil::weekday(*day))[..1];
            write_middle(&mut self.draw_name, cx, Rect { pos: pos + dvec2(0.0, 2.0), size: dvec2(width, 14.0) }, quiet, name);
            let number = civil::to_ymd(*day).2.to_string();
            write_middle(&mut self.draw_number, cx, Rect { pos: pos + dvec2(0.0, 15.0), size: dvec2(width, 22.0) }, ink, &number);
            dots(&mut self.draw_box, cx, pos + dvec2(width * 0.5, 41.0), if today { GROUND } else { AMBER }, *marks);
        }
        write_in(&mut self.draw_title, cx, dvec2(left, rect.pos.y + TOP + DAYS + 8.0), inner, INK, &self.page.next);
        cx.end_turtle_with_area(&mut self.area);
        DrawStep::done()
    }

    fn handle_event(&mut self, _cx: &mut Cx, _event: &Event, _scope: &mut Scope) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tap_finds_its_day_in_the_month() {
        let page = MonthPage { year: 2026, month: 12, first_weekday: 6, ..MonthPage::default() };
        let rect = Rect { pos: dvec2(16.0, 100.0), size: dvec2(350.0, HEADING + 6.0 * WEEK) };
        let day = |x: f64, y: f64| day_at(&page, rect, dvec2(x, y)).map(civil::to_ymd);
        // December 2026 begins on a Tuesday.
        assert_eq!(day(17.0 + 100.0, 100.0 + HEADING + 1.0), Some((2026, 12, 1)));
        assert_eq!(day(17.0, 100.0 + HEADING + WEEK + 1.0), Some((2026, 12, 6)));
        assert_eq!(day(17.0, 101.0), None);
        assert_eq!(day(500.0, 200.0), None);
    }

    #[test]
    fn wheels_stand_for_times_and_lengths() {
        for minute in [0, 1, 719, 720, 785, 1439] {
            assert_eq!(Dial::Clock.value(Dial::Clock.notches(minute)), minute);
        }
        assert_eq!(Dial::Length.value(Dial::Length.notches(5405)), 5405);
        // Round wheels go on in both directions.
        assert_eq!(Dial::Clock.value([-1.0, 61.2, 1.0]), 23 * 60 + 1);
        assert_eq!(Dial::Clock.face(0, 0), "12");
        let half = Dial::Clock.wheels()[2];
        assert_eq!((half.kept(-3.0), half.kept(5.0)), (0.0, 1.0));
    }

    #[test]
    fn every_part_of_the_zone_opens_something() {
        let size = dvec2(398.0, 112.0);
        let mut page = ZonePage { week: (0..7).map(|day| (100 + day, 0)).collect(), ..ZonePage::default() };
        let at = |page: &ZonePage, x: f64, y: f64| zone_at(page, size, dvec2(x, y));
        assert_eq!(at(&page, 390.0, 10.0), Some(ZoneAction::Month));
        page.status = "7:30 AM".into();
        assert_eq!(at(&page, 390.0, 10.0), Some(ZoneAction::Status));
        assert_eq!(at(&page, 10.0, 10.0), Some(ZoneAction::Month));
        assert_eq!([2.0, 199.0, 397.0].map(|x| at(&page, x, 50.0)), [100, 103, 106].map(|day| Some(ZoneAction::Day(day))));
        assert_eq!(at(&page, 50.0, 100.0), Some(ZoneAction::Next));
        assert_eq!(at(&page, 50.0, 120.0), None);
    }
}
