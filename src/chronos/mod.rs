//! Tabula Chronos: the calendar, world clocks, alarms and timers, and Home's calendar zone.
//!
//! `scripts/chronos-service.py` keeps the calendars and passes alarms and timers on to
//! `scripts/clock-service.py`, which rings them whatever the shell does.

mod model;
pub mod view;

use crate::door;
use crate::list::{choose_tab, pointer, show_note, Place, Pointer, Row, SlateList, Style};
use crate::service::Service;
use makepad_civil_time::{self as civil, Day};
use makepad_widgets::*;
use model::*;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};
use view::{ChronosDial, ChronosMonth, ChronosZone, Dial, MonthAction, MonthPage, ZoneAction, ZonePage};

const HELPER: &str = "chronos-service.py";
/// How long the first tap on a button that needs two counts.
const SURE_FOR: Duration = Duration::from_secs(4);
/// Home names an alarm that rings within this many seconds.
const SOON: f64 = 24.0 * 3600.0;
const PRESETS: [u64; 5] = [60, 180, 300, 600, 1800];
const SNOOZES: [i64; 5] = [5, 10, 15, 20, 30];
/// The screen repaints this often while tenths of a second run on it.
const TENTH: f64 = 0.1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Calendar,
    Clocks,
    Alarms,
    Timers,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pick {
    FromDay,
    FromTime,
    ToDay,
    ToTime,
    Until,
}

#[derive(Clone, Debug, Default, PartialEq)]
enum Screen {
    #[default]
    Tabs,
    Event,
    Edit,
    Pick(Pick),
    Calendars,
    /// A name for a new calendar, or the link of a published one.
    AddCalendar { link: bool },
    /// What a file has in it.
    Found,
    AddCity,
    Alarm,
    /// One timer, as large as the screen allows.
    Timer(String),
}

/// What the shell opens Chronos for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Entry {
    Stay,
    Day(Day),
    Next,
    Clocks,
    /// The alarms, or the timers if one runs.
    Status,
}

enum Request {
    Show,
    File(PathBuf),
    Link(String),
}

fn read_request(request: &Value) -> Result<Request, &'static str> {
    if let Some(file) = request["file"].as_str() {
        return Ok(Request::File(PathBuf::from(file)));
    }
    match request["uri"].as_str() {
        Some(link) if link.starts_with("webcal") => Ok(Request::Link(link.to_string())),
        Some(_) => Err("Chronos does not open this kind of link."),
        None => Ok(Request::Show),
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Calendar {
    id: String,
    name: String,
    account: String,
    shown: bool,
    editable: bool,
    linked: bool,
    removable: bool,
}

/// An event while it is being written.
#[derive(Clone, Debug, PartialEq)]
struct Draft {
    /// As it was. A new one has no `uid`.
    before: Appointment,
    calendar: String,
    from: Moment,
    to: Moment,
    all_day: bool,
    /// One of `REPEATS`, or nothing for a rule that only other apps can make.
    repeat: Option<usize>,
    until: Option<Day>,
    remind: Vec<i64>,
}

impl Draft {
    fn new(calendar: &str, day: Day, now: Moment) -> Self {
        // The next full hour today, and the morning of any other day.
        let from = if day == now.day { Moment { day, minute: now.minute / 60 * 60 }.plus(60) } else { Moment { day, minute: 540 } };
        Self {
            before: Appointment { calendar: calendar.to_string(), editable: true, ..Appointment::default() },
            calendar: calendar.to_string(),
            from,
            to: from.plus(60),
            all_day: false,
            repeat: Some(0),
            until: None,
            remind: vec![10],
        }
    }

    fn of(event: &Appointment) -> Self {
        let (repeat, until) = read_rule(&event.repeat);
        Self {
            before: event.clone(),
            calendar: event.calendar.clone(),
            from: event.from,
            to: event.to,
            all_day: event.all_day,
            repeat,
            until,
            remind: event.remind.clone(),
        }
    }

    fn is_new(&self) -> bool {
        self.before.uid.is_empty()
    }

    fn rule_changed(&self) -> bool {
        self.repeat.is_some() && (self.repeat, self.until) != read_rule(&self.before.repeat)
    }

    /// Whether one day of a series can change on its own. A new rule or calendar is for all of it.
    fn can_part(&self) -> bool {
        self.before.series && !self.rule_changed() && self.calendar == self.before.calendar
    }

    /// Moves the beginning, and the end with it.
    fn begin(&mut self, from: Moment) {
        let length = self.to.minutes_since(self.from);
        self.from = from;
        self.to = from.plus(length);
        if self.until.is_some_and(|until| until < from.day) {
            self.until = Some(from.day);
        }
    }

    /// Moves the end. One before the beginning cannot be meant.
    fn end(&mut self, to: Moment) {
        let least = if self.all_day { self.from.plus(1440) } else { self.from };
        self.to = to.max(least);
    }

    fn set_all_day(&mut self, all_day: bool) {
        self.all_day = all_day;
        if all_day {
            let last = self.from.day.max(self.to.plus(-1).day);
            self.from.minute = 0;
            self.to = Moment { day: last + 1, minute: 0 };
            if self.remind == [10] {
                // Ten minutes before midnight is no time for a reminder.
                self.remind.clear();
            }
        } else {
            let last = self.to.plus(-1).day;
            self.from.minute = 540;
            self.to = Moment { day: last, minute: 600 };
        }
    }

    fn wanted(&self, title: &str, place: &str, note: &str, scope: &str) -> Value {
        json!({
            "calendar": self.calendar, "was_in": self.before.calendar,
            "uid": self.before.uid, "rid": self.before.rid, "scope": scope,
            "title": title, "place": place, "note": note, "all_day": self.all_day,
            "from": self.from.write(), "to": self.to.write(),
            "repeat": match self.repeat {
                Some(repeat) if self.is_new() || self.rule_changed() => Some(write_rule(repeat, self.until)),
                _ => None,
            },
            "remind": if self.is_new() || self.remind != self.before.remind { Some(&self.remind) } else { None },
        })
    }
}

/// What a series is asked for: which of its days.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ask {
    Save,
    Delete,
}

/// What a tap on a row means.
#[derive(Clone, Debug, PartialEq)]
enum Goal {
    Nothing,
    Event(Box<Appointment>),
    Clock(usize),
    City(usize),
    Alarm(String),
    Snoozed(String),
    Timer(String),
    Calendar(String),
}

#[derive(Default)]
pub struct Chronos {
    /// A field that waits for the cursor, as its page was opened to write into it.
    wants_keyboard: Option<&'static [LiveId]>,
    service: Service,
    folder: PathBuf,
    door: Option<Receiver<Request>>,
    wanted: bool,
    errands: Vec<String>,
    accounts_wanted: bool,
    open: bool,
    tab: Tab,
    screen: Screen,
    note: String,
    sure: Option<Instant>,
    goals: Vec<Goal>,
    /// The day whose events are shown, and the month around it.
    chosen: Day,
    month: (i32, u32),
    /// 0 is Monday.
    first_weekday: u32,
    /// The days that `events` was asked for.
    window: (Day, Day),
    events: Vec<Appointment>,
    /// This week and the next months, for Home.
    ahead: Vec<Appointment>,
    calendars: Vec<Calendar>,
    /// The calendar that the last new event went to.
    usual: String,
    calendar_trouble: String,
    event: Option<Appointment>,
    draft: Option<Draft>,
    asking: Option<Ask>,
    /// An answer of the service is on its way.
    busy: bool,
    found: Option<(String, usize, Vec<Appointment>)>,
    found_to: String,
    clocks: Vec<WorldClock>,
    clock_chosen: Option<usize>,
    /// The world clocks show a moment this many minutes from now.
    shift: i32,
    cities: Vec<(String, String, String)>,
    words: String,
    alarms: Vec<Alarm>,
    alarm: Option<Alarm>,
    snoozed: Vec<(String, String, f64)>,
    timers: Vec<Countdown>,
    clock_trouble: String,
    /// What the wheels for a new timer show.
    length: u32,
    watching: bool,
    watch: Stopwatch,
    boot: String,
    tenths: Timer,
    ticking: bool,
}

fn with_month<R>(ui: &WidgetRef, cx: &mut Cx, work: impl FnOnce(&mut ChronosMonth, &mut Cx) -> R) -> Option<R> {
    ui.widget(cx, ids!(chronos_month)).borrow_mut::<ChronosMonth>().map(|mut month| work(&mut month, cx))
}

fn with_dial<R>(ui: &WidgetRef, cx: &mut Cx, work: impl FnOnce(&mut ChronosDial, &mut Cx) -> R) -> Option<R> {
    ui.widget(cx, ids!(chronos_dial)).borrow_mut::<ChronosDial>().map(|mut dial| work(&mut dial, cx))
}

/// The first link in a text.
fn link_in(text: &str) -> Option<String> {
    let start = text.find("https://")?;
    let link = text[start..].split(|sign: char| sign.is_whitespace() || "<>\"".contains(sign)).next()?;
    let link = link.trim_end_matches(['.', ',', ';', ')']);
    (link.len() > "https://".len()).then(|| link.to_string())
}

/// A link that asks a map for a place.
fn map_link(place: &str) -> String {
    let words: String = place
        .bytes()
        .map(|byte| match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (byte as char).to_string(),
            _ => format!("%{byte:02X}"),
        })
        .collect();
    format!("geo:0,0?q={words}")
}

/// The days of the week that `day` is in.
fn week_of(day: Day, first_weekday: u32) -> [Day; 7] {
    let begin = day - ((civil::weekday(day) + 7 - first_weekday) % 7) as i32;
    std::array::from_fn(|place| begin + place as i32)
}

fn marks(events: &[Appointment], days: impl Iterator<Item = Day>) -> HashMap<Day, usize> {
    days.filter_map(|day| {
        let count = events.iter().filter(|event| event.touches(day)).count();
        (count > 0).then_some((day, count))
    })
    .collect()
}

const DAY_BUTTONS: [&[LiveId]; 7] = [
    ids!(chronos_day_0),
    ids!(chronos_day_1),
    ids!(chronos_day_2),
    ids!(chronos_day_3),
    ids!(chronos_day_4),
    ids!(chronos_day_5),
    ids!(chronos_day_6),
];
const PRESET_BUTTONS: [&[LiveId]; 5] = [
    ids!(chronos_preset_0),
    ids!(chronos_preset_1),
    ids!(chronos_preset_2),
    ids!(chronos_preset_3),
    ids!(chronos_preset_4),
];

impl Chronos {
    /// Starts the service, which Home's zone needs from the beginning.
    pub fn load(&mut self, data: &Path) {
        self.folder = data.join("chronos");
        self.boot = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap_or_default().trim().to_string();
        let saved = std::fs::read_to_string(self.folder.join("settings.json")).ok();
        let saved: Value = saved.and_then(|text| serde_json::from_str(&text).ok()).unwrap_or(Value::Null);
        self.first_weekday = saved["first_weekday"].as_u64().filter(|day| *day < 7).unwrap_or(6) as u32;
        self.usual = text(&saved, "calendar");
        self.length = saved["length"].as_u64().unwrap_or(300).min(86399) as u32;
        self.watch = Stopwatch::read(&saved["stopwatch"], &self.boot);
        self.turn_to(Moment::now().day);
        self.keep_running();
    }

    fn keep(&mut self) {
        let saved = json!({
            "first_weekday": self.first_weekday, "calendar": self.usual, "length": self.length,
            "stopwatch": self.watch.write(&self.boot),
        });
        let path = self.folder.join("settings.json");
        let temporary = self.folder.join("settings.tmp");
        let written = std::fs::create_dir_all(&self.folder)
            .and_then(|()| std::fs::write(&temporary, saved.to_string()))
            .and_then(|()| std::fs::rename(&temporary, &path));
        if let Err(error) = written {
            log!("mobile-os-shell: Chronos: {}: {error}", path.display());
            self.note = format!("This could not be saved: {error}");
        }
    }

    pub fn listen(&mut self) -> Result<(), String> {
        self.door = Some(door::listen("chronos", read_request)?);
        Ok(())
    }

    /// Whether another app wants Chronos on screen. Asked once.
    pub fn is_wanted(&mut self) -> bool {
        std::mem::take(&mut self.wanted)
    }

    /// Links that other apps should open now.
    pub fn take_errands(&mut self) -> Vec<String> {
        std::mem::take(&mut self.errands)
    }

    /// Whether the page for online accounts should open. Asked once.
    pub fn wants_accounts(&mut self) -> bool {
        std::mem::take(&mut self.accounts_wanted)
    }

    // The service

    fn keep_running(&mut self) {
        if self.folder.as_os_str().is_empty() {
            return;
        }
        if let Err(error) = self.service.keep_running(HELPER, &[]) {
            log!("mobile-os-shell: {error}");
            self.calendar_trouble = error;
        }
    }

    fn ask(&mut self, request: Value) {
        self.keep_running();
        if let Err(error) = self.service.ask(request) {
            self.note = error;
            self.busy = false;
        }
    }

    fn clock(&mut self, action: &str, argument: Value) {
        self.ask(json!({"do": "clock", "action": action, "argument": argument}));
    }

    fn ask_for_days(&mut self) {
        let (from, to) = self.window;
        self.ask(json!({"do": "days", "from": civil::format_iso(from), "to": civil::format_iso(to)}));
    }

    /// Returns true if something changed.
    fn follow_service(&mut self) -> bool {
        let (events, stopped) = self.service.events();
        let changed = !events.is_empty() || stopped;
        if stopped {
            self.calendar_trouble = "The calendars have stopped. They start again shortly.".to_string();
            self.busy = false;
        }
        for event in &events {
            self.take_event(event);
        }
        changed
    }

    fn take_event(&mut self, event: &Value) {
        let events = |name: &str| -> Vec<Appointment> {
            event[name].as_array().into_iter().flatten().filter_map(Appointment::read).collect()
        };
        let all = |name: &str| event[name].as_array().into_iter().flatten();
        match event["event"].as_str().unwrap_or_default() {
            "days" if text(event, "from") == civil::format_iso(self.window.0) => {
                self.events = events("events");
                if let Some(shown) = &mut self.event {
                    if let Some(now) = self.events.iter().find(|one| one.is_same(shown)) {
                        *shown = now.clone();
                    }
                }
            }
            "ahead" => self.ahead = events("events"),
            "calendars" => {
                self.calendars = all("calendars")
                    .map(|value| Calendar {
                        id: text(value, "id"),
                        name: text(value, "name"),
                        account: text(value, "account"),
                        shown: value["shown"] == true,
                        editable: value["editable"] == true,
                        linked: value["linked"] == true,
                        removable: value["removable"] == true,
                    })
                    .collect();
                // The service has just begun, or begun again.
                if self.calendar_trouble.starts_with("The calendars have stopped") {
                    self.calendar_trouble.clear();
                    self.ask_for_days();
                }
            }
            "calendar_trouble" => self.calendar_trouble = text(event, "message"),
            "calendar_added" => {
                self.busy = false;
                self.screen = Screen::Calendars;
            }
            "saved" => {
                self.busy = false;
                self.asking = None;
                if let Some(draft) = self.draft.take() {
                    self.usual = draft.calendar;
                    self.keep();
                }
                if matches!(self.screen, Screen::Edit | Screen::Pick(_)) {
                    self.screen = Screen::Tabs;
                    self.event = None;
                    if let Some(day) = civil::parse_iso(&text(event, "day")) {
                        self.turn_to(day);
                    }
                }
            }
            "deleted" => {
                self.busy = false;
                self.asking = None;
                if self.screen == Screen::Event {
                    self.screen = Screen::Tabs;
                    self.event = None;
                }
            }
            "found" => {
                self.busy = false;
                let number = event["count"].as_u64().unwrap_or(0) as usize;
                self.found = Some((text(event, "name"), number, events("events")));
                self.found_to = self.usual_calendar();
                self.screen = Screen::Found;
                self.note.clear();
            }
            "added" => {
                self.busy = false;
                self.note = text(event, "note");
                let first = self.found.take().and_then(|(_, _, events)| events.first().map(|event| event.from.day));
                self.screen = Screen::Tabs;
                self.tab = Tab::Calendar;
                if let Some(day) = first {
                    self.turn_to(day);
                }
            }
            "clock" => {
                self.alarms = all("alarms").filter_map(Alarm::read).collect();
                self.timers = all("timers").filter_map(Countdown::read).collect();
                self.snoozed = all("snoozed")
                    .map(|one| (text(one, "id"), text(one, "text"), one["due"].as_f64().unwrap_or(0.0)))
                    .collect();
                self.clock_trouble = text(event, "trouble");
                let gone = matches!(&self.screen, Screen::Timer(id) if self.timers.iter().all(|timer| timer.id != *id));
                if gone {
                    self.screen = Screen::Tabs;
                }
            }
            "clocks" => {
                self.clocks = all("clocks").filter_map(WorldClock::read).collect();
                self.clock_chosen = self.clock_chosen.filter(|chosen| *chosen < self.clocks.len());
            }
            "cities" if text(event, "words") == self.words.trim() => {
                self.cities = all("cities").map(|one| (text(one, "name"), text(one, "where"), text(one, "zone"))).collect();
            }
            "problem" | "not_saved" => {
                self.busy = false;
                self.note = text(event, "message");
            }
            _ => {}
        }
    }

    // What is on screen

    /// Shows a day with its month, and asks for the events around it.
    fn turn_to(&mut self, day: Day) {
        self.chosen = day;
        self.show_month(civil::year_of(day), civil::month_of(day));
    }

    fn show_month(&mut self, year: i32, month: u32) {
        self.month = (year, month);
        let grid = civil::month_grid(year, month, self.first_weekday);
        let window = (grid[0][0].day, grid[5][6].day + 1);
        if self.window != window {
            self.window = window;
            self.events.retain(|event| event.last_day() >= window.0 && event.from.day < window.1);
            self.ask_for_days();
        }
    }

    fn turn_month(&mut self, by: i32) {
        let (year, month) = self.month;
        let day = civil::add_months(civil::from_ymd(year, month, 1), by);
        // The same day is chosen there, as far as the month has it.
        let (year, month, _) = civil::to_ymd(day);
        let number = civil::to_ymd(self.chosen).2.min(civil::days_in_month(year, month));
        self.turn_to(civil::from_ymd(year, month, number));
    }

    fn usual_calendar(&self) -> String {
        let good = |calendar: &&Calendar| calendar.editable;
        let usual = self.calendars.iter().filter(good).find(|calendar| calendar.id == self.usual);
        usual.or_else(|| self.calendars.iter().find(good)).map(|calendar| calendar.id.clone()).unwrap_or_default()
    }

    /// The next calendar that events can go to.
    fn after(&self, id: &str) -> String {
        let good: Vec<_> = self.calendars.iter().filter(|calendar| calendar.editable).collect();
        let place = good.iter().position(|calendar| calendar.id == id).map_or(0, |place| (place + 1) % good.len());
        good.get(place).map_or_else(|| id.to_string(), |calendar| calendar.id.clone())
    }

    fn calendar_name(&self, id: &str) -> String {
        let Some(calendar) = self.calendars.iter().find(|calendar| calendar.id == id) else {
            return "No calendar".to_string();
        };
        if calendar.account.is_empty() || calendar.account == calendar.name {
            calendar.name.clone()
        } else {
            format!("{} ({})", calendar.name, calendar.account)
        }
    }

    fn is_sure(&self) -> bool {
        self.sure.is_some_and(|since| since.elapsed() < SURE_FOR)
    }

    /// The field of a page that was opened to write into. It gets the cursor and the keyboard by itself.
    pub fn take_wants_keyboard(&mut self) -> Option<&'static [LiveId]> {
        self.wants_keyboard.take()
    }

    pub fn open(&mut self, cx: &mut Cx, ui: &WidgetRef, entry: Entry) {
        self.open = true;
        self.sure = None;
        let now = Moment::now();
        match entry {
            Entry::Stay => {}
            Entry::Day(day) => {
                self.start_page(Tab::Calendar);
                self.turn_to(day);
            }
            Entry::Next => {
                self.start_page(Tab::Calendar);
                let next = next_event(&self.ahead, now).cloned();
                self.turn_to(next.as_ref().map_or(now.day, |event| event.from.day.max(now.day)));
                if next.is_some() {
                    self.event = next;
                    self.screen = Screen::Event;
                }
            }
            Entry::Clocks => self.start_page(Tab::Clocks),
            Entry::Status => {
                let timer = self.timers.iter().any(|timer| !timer.is_paused());
                self.start_page(if timer || self.watch.runs() { Tab::Timers } else { Tab::Alarms });
                self.watching = !timer && self.watch.runs();
            }
        }
        self.show(cx, ui, Place::Keep);
    }

    fn start_page(&mut self, tab: Tab) {
        self.tab = tab;
        self.screen = Screen::Tabs;
        self.note.clear();
        self.asking = None;
        self.clock_chosen = None;
        self.shift = 0;
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The shell shows something else. What was being written stays.
    pub fn leave(&mut self, cx: &mut Cx) {
        self.open = false;
        self.sure = None;
        self.mind_tenths(cx);
    }

    /// Goes back one page. Returns false if there was none to leave.
    pub fn back(&mut self, cx: &mut Cx, ui: &WidgetRef) -> bool {
        self.sure = None;
        if self.asking.take().is_none() {
            self.screen = match &self.screen {
                Screen::Tabs if self.clock_chosen.take().is_some() => Screen::Tabs,
                Screen::Tabs => return false,
                Screen::Pick(_) => Screen::Edit,
                Screen::Edit => {
                    let old = self.draft.take().is_some_and(|draft| !draft.is_new());
                    if old && self.event.is_some() { Screen::Event } else { Screen::Tabs }
                }
                Screen::AddCalendar { .. } => Screen::Calendars,
                _ => Screen::Tabs,
            };
        }
        self.note.clear();
        self.busy = false;
        cx.set_key_focus(Area::Empty);
        self.show(cx, ui, Place::Top);
        true
    }

    fn edit(&mut self, cx: &mut Cx, ui: &WidgetRef, draft: Draft) {
        for (id, text) in [
            (ids!(chronos_title), &draft.before.title),
            (ids!(chronos_place), &draft.before.place),
            (ids!(chronos_about), &draft.before.note),
        ] {
            ui.text_input(cx, id).set_text(cx, text);
        }
        self.wants_keyboard = draft.before.title.is_empty().then_some(ids!(chronos_title));
        self.draft = Some(draft);
        self.asking = None;
        self.note.clear();
        self.screen = Screen::Edit;
        ui.view(cx, ids!(chronos_edit)).set_scroll_pos(cx, Vec2d::default());
    }

    fn save_event(&mut self, cx: &mut Cx, ui: &WidgetRef, scope: &str) {
        let field = |cx: &mut Cx, id: &[LiveId]| ui.text_input(cx, id).text();
        let (title, place, about) =
            (field(cx, ids!(chronos_title)), field(cx, ids!(chronos_place)), field(cx, ids!(chronos_about)));
        let Some(draft) = &self.draft else {
            return;
        };
        let wanted = draft.wanted(&title, &place, &about, scope);
        self.busy = true;
        self.note.clear();
        cx.set_key_focus(Area::Empty);
        self.ask(json!({"do": "save_event", "wanted": wanted}));
    }

    fn delete_event(&mut self, scope: &str) {
        if let Some(event) = self.event.clone() {
            self.busy = true;
            self.ask(json!({"do": "delete_event", "calendar": event.calendar, "uid": event.uid,
                            "rid": event.rid, "scope": scope}));
        }
    }

    fn edit_alarm(&mut self, cx: &mut Cx, ui: &WidgetRef, alarm: Option<Alarm>) {
        let new = || Alarm { time: 7 * 60, on: true, snooze: 10, ..Alarm::default() };
        let alarm = alarm.unwrap_or_else(new);
        ui.text_input(cx, ids!(chronos_alarm_name)).set_text(cx, &alarm.label);
        with_dial(ui, cx, |dial, cx| dial.set(cx, Dial::Clock, alarm.time));
        self.alarm = Some(alarm);
        self.note.clear();
        self.sure = None;
        self.screen = Screen::Alarm;
    }

    pub fn handle_actions(&mut self, cx: &mut Cx, ui: &WidgetRef, actions: &Actions) {
        if actions.is_empty() {
            return;
        }
        let clicked = |cx: &mut Cx, id: &[LiveId]| ui.button(cx, id).clicked(actions);
        let mut place = Place::Keep;
        for (id, tab) in [
            (ids!(chronos_tab_calendar), Tab::Calendar),
            (ids!(chronos_tab_clocks), Tab::Clocks),
            (ids!(chronos_tab_alarms), Tab::Alarms),
            (ids!(chronos_tab_timers), Tab::Timers),
        ] {
            if clicked(cx, id) {
                self.start_page(tab);
                place = Place::Top;
            }
        }
        if clicked(cx, ids!(chronos_back)) {
            self.back(cx, ui);
            return;
        }
        match self.screen.clone() {
            Screen::Tabs => match self.tab {
                Tab::Calendar => self.act_on_calendar(cx, ui, clicked, &mut place),
                Tab::Clocks => self.act_on_clocks(cx, ui, clicked),
                Tab::Alarms => {
                    if clicked(cx, ids!(chronos_main)) {
                        self.edit_alarm(cx, ui, None);
                    }
                }
                Tab::Timers => self.act_on_timers(cx, ui, clicked),
            },
            Screen::Event => self.act_on_event(cx, ui, clicked),
            Screen::Edit => self.act_on_draft(cx, ui, clicked),
            Screen::Pick(pick) => self.act_on_pick(cx, pick, clicked),
            Screen::Calendars => {
                if clicked(cx, ids!(chronos_new_calendar)) {
                    ui.text_input(cx, ids!(chronos_name)).set_text(cx, "");
                    self.screen = Screen::AddCalendar { link: false };
                    self.wants_keyboard = Some(ids!(chronos_name));
                } else if clicked(cx, ids!(chronos_subscribe)) {
                    ui.text_input(cx, ids!(chronos_link)).set_text(cx, "");
                    self.screen = Screen::AddCalendar { link: true };
                    self.wants_keyboard = Some(ids!(chronos_link));
                } else if clicked(cx, ids!(chronos_accounts)) {
                    self.accounts_wanted = true;
                } else if clicked(cx, ids!(chronos_synchronize)) {
                    self.note = "Calendars of accounts and links are fetched now.".to_string();
                    self.ask(json!({"do": "synchronize"}));
                } else if clicked(cx, ids!(chronos_week)) {
                    self.first_weekday = if self.first_weekday == 6 { 0 } else { 6 };
                    self.show_month(self.month.0, self.month.1);
                    self.keep();
                }
            }
            Screen::AddCalendar { link } => {
                let field = if link { ids!(chronos_link) } else { ids!(chronos_name) };
                let entered = ui.text_input(cx, field).returned(actions).is_some();
                if (clicked(cx, ids!(chronos_main)) || entered) && !self.busy {
                    let text = ui.text_input(cx, field).text();
                    self.busy = true;
                    self.note.clear();
                    self.ask(if link {
                        json!({"do": "subscribe", "link": text})
                    } else {
                        json!({"do": "add_calendar", "name": text})
                    });
                }
            }
            Screen::Found => {
                if clicked(cx, ids!(chronos_found_to)) {
                    self.found_to = self.after(&self.found_to);
                } else if clicked(cx, ids!(chronos_main)) && !self.busy {
                    self.busy = true;
                    self.ask(json!({"do": "add_found", "calendar": self.found_to}));
                }
            }
            Screen::AddCity => {
                if let Some(words) = ui.text_input(cx, ids!(chronos_city)).changed(actions) {
                    self.words = words;
                    self.cities.clear();
                    if !self.words.trim().is_empty() {
                        self.ask(json!({"do": "find_city", "words": self.words.trim()}));
                    }
                    place = Place::Top;
                }
            }
            Screen::Alarm => self.act_on_alarm(cx, ui, clicked),
            Screen::Timer(id) => {
                let paused = self.timers.iter().any(|timer| timer.id == id && timer.is_paused());
                for (button, action) in [
                    (ids!(chronos_left), if paused { "go-on-timer" } else { "pause-timer" }),
                    (ids!(chronos_middle), "add-to-timer"),
                    (ids!(chronos_right), "stop-timer"),
                ] {
                    if clicked(cx, button) {
                        self.clock(action, json!({"id": id, "seconds": 60}));
                    }
                }
            }
        }
        self.show(cx, ui, place);
    }

    fn act_on_calendar(
        &mut self,
        cx: &mut Cx,
        ui: &WidgetRef,
        clicked: impl Fn(&mut Cx, &[LiveId]) -> bool,
        place: &mut Place,
    ) {
        if clicked(cx, ids!(chronos_earlier)) {
            self.turn_month(-1);
            *place = Place::Top;
        }
        if clicked(cx, ids!(chronos_later)) {
            self.turn_month(1);
            *place = Place::Top;
        }
        if clicked(cx, ids!(chronos_month_name)) {
            self.turn_to(Moment::now().day);
            *place = Place::Top;
        }
        if clicked(cx, ids!(chronos_calendars)) {
            self.screen = Screen::Calendars;
            self.note.clear();
            *place = Place::Top;
        }
        if clicked(cx, ids!(chronos_new_event)) {
            let calendar = self.usual_calendar();
            if calendar.is_empty() {
                self.note = "There is no calendar that events can be added to.".to_string();
            } else {
                self.edit(cx, ui, Draft::new(&calendar, self.chosen, Moment::now()));
            }
        }
    }

    fn act_on_event(&mut self, cx: &mut Cx, ui: &WidgetRef, clicked: impl Fn(&mut Cx, &[LiveId]) -> bool) {
        let Some(event) = self.event.clone() else {
            return;
        };
        if clicked(cx, ids!(chronos_event_link)) {
            if let Some(link) = link_in(&format!("{} {}", event.place, event.note)) {
                self.errands.push(link);
            }
        } else if clicked(cx, ids!(chronos_event_map)) {
            self.errands.push(map_link(&event.place));
        } else if clicked(cx, ids!(chronos_event_edit)) {
            self.edit(cx, ui, Draft::of(&event));
        } else if clicked(cx, ids!(chronos_event_delete)) && !self.busy {
            if event.series {
                self.asking = Some(Ask::Delete);
            } else if self.is_sure() {
                self.sure = None;
                self.delete_event("all");
            } else {
                self.sure = Some(Instant::now());
            }
        } else if let Some(scope) = self.scope(cx, clicked) {
            self.delete_event(scope);
        }
    }

    fn scope(&self, cx: &mut Cx, clicked: impl Fn(&mut Cx, &[LiveId]) -> bool) -> Option<&'static str> {
        [(ids!(chronos_left), "one"), (ids!(chronos_middle), "later"), (ids!(chronos_right), "all")]
            .into_iter()
            .find(|(id, _)| clicked(cx, &id[..]))
            .filter(|_| self.asking.is_some() && !self.busy)
            .map(|(_, scope)| scope)
    }

    fn act_on_draft(&mut self, cx: &mut Cx, ui: &WidgetRef, clicked: impl Fn(&mut Cx, &[LiveId]) -> bool) {
        if let Some(scope) = self.scope(cx, &clicked) {
            self.save_event(cx, ui, scope);
            return;
        }
        if clicked(cx, ids!(chronos_main)) && !self.busy {
            if self.draft.as_ref().is_some_and(Draft::can_part) {
                self.asking = Some(Ask::Save);
            } else {
                self.save_event(cx, ui, "all");
            }
            return;
        }
        let next_calendar = self.draft.as_ref().map(|draft| self.after(&draft.calendar));
        let Some(draft) = &mut self.draft else {
            return;
        };
        for (id, pick) in [
            (ids!(chronos_from_day), Pick::FromDay),
            (ids!(chronos_from_time), Pick::FromTime),
            (ids!(chronos_to_day), Pick::ToDay),
            (ids!(chronos_to_time), Pick::ToTime),
            (ids!(chronos_until), Pick::Until),
        ] {
            if clicked(cx, id) {
                let (day, minute) = match pick {
                    Pick::FromDay | Pick::FromTime => (draft.from.day, draft.from.minute),
                    Pick::ToDay if draft.all_day => (draft.to.day - 1, 0),
                    Pick::ToDay | Pick::ToTime => (draft.to.day, draft.to.minute),
                    Pick::Until => (draft.until.unwrap_or(draft.from.day), 0),
                };
                with_dial(ui, cx, |dial, cx| dial.set(cx, Dial::Clock, minute));
                self.turn_to(day);
                self.screen = Screen::Pick(pick);
                cx.set_key_focus(Area::Empty);
                return;
            }
        }
        if clicked(cx, ids!(chronos_all_day)) {
            draft.set_all_day(!draft.all_day);
        }
        if clicked(cx, ids!(chronos_repeat)) {
            draft.repeat = Some(draft.repeat.map_or(0, |repeat| (repeat + 1) % REPEATS.len()));
            if draft.repeat == Some(0) {
                draft.until = None;
            }
        }
        if clicked(cx, ids!(chronos_remind)) {
            let now = match draft.remind.as_slice() {
                [] => -1,
                [minutes, ..] => *minutes,
            };
            let place = REMINDERS.iter().position(|(minutes, _)| *minutes == now).map_or(0, |place| place + 1);
            draft.remind = match REMINDERS[place % REMINDERS.len()].0 {
                -1 => Vec::new(),
                minutes => vec![minutes],
            };
        }
        if clicked(cx, ids!(chronos_event_calendar)) {
            draft.calendar = next_calendar.unwrap_or_default();
        }
    }

    fn act_on_pick(&mut self, cx: &mut Cx, pick: Pick, clicked: impl Fn(&mut Cx, &[LiveId]) -> bool) {
        if clicked(cx, ids!(chronos_earlier)) {
            self.turn_month(-1);
        }
        if clicked(cx, ids!(chronos_later)) {
            self.turn_month(1);
        }
        if pick == Pick::Until && clicked(cx, ids!(chronos_forever)) {
            if let Some(draft) = &mut self.draft {
                draft.until = None;
            }
            self.screen = Screen::Edit;
        }
        if clicked(cx, ids!(chronos_main)) {
            self.screen = Screen::Edit;
        }
    }

    fn act_on_clocks(&mut self, cx: &mut Cx, ui: &WidgetRef, clicked: impl Fn(&mut Cx, &[LiveId]) -> bool) {
        if clicked(cx, ids!(chronos_shift_back)) {
            self.shift -= 60;
        }
        if clicked(cx, ids!(chronos_shift_on)) {
            self.shift += 60;
        }
        if clicked(cx, ids!(chronos_shift_now)) {
            self.shift = 0;
        }
        if clicked(cx, ids!(chronos_main)) {
            self.words.clear();
            self.cities.clear();
            self.clock_chosen = None;
            self.note.clear();
            self.screen = Screen::AddCity;
            self.wants_keyboard = Some(ids!(chronos_city));
            ui.text_input(cx, ids!(chronos_city)).set_text(cx, "");
        }
        let chosen = self.clock_chosen.and_then(|place| self.clocks.get(place)).cloned();
        if let Some(clock) = chosen {
            for (id, what) in [(ids!(chronos_clock_up), "raise_clock"), (ids!(chronos_clock_remove), "remove_clock")] {
                if clicked(cx, id) {
                    self.ask(json!({"do": what, "name": clock.name, "zone": clock.zone}));
                    self.clock_chosen =
                        if what == "raise_clock" { self.clock_chosen.map(|place| place.saturating_sub(1)) } else { None };
                }
            }
        }
    }

    fn act_on_alarm(&mut self, cx: &mut Cx, ui: &WidgetRef, clicked: impl Fn(&mut Cx, &[LiveId]) -> bool) {
        let first = self.first_weekday;
        let sure = self.is_sure();
        let Some(alarm) = &mut self.alarm else {
            return;
        };
        for (place, id) in DAY_BUTTONS.into_iter().enumerate() {
            if clicked(cx, id) {
                let day = (first + place as u32) % 7;
                if alarm.days.contains(&day) {
                    alarm.days.retain(|known| *known != day);
                } else {
                    alarm.days.push(day);
                    alarm.days.sort_unstable();
                }
            }
        }
        if clicked(cx, ids!(chronos_snooze)) {
            let place = SNOOZES.iter().position(|minutes| *minutes == alarm.snooze).map_or(0, |place| place + 1);
            alarm.snooze = SNOOZES[place % SNOOZES.len()];
        }
        if clicked(cx, ids!(chronos_skip)) {
            alarm.skips = !alarm.skips;
            let asked = json!({"id": alarm.id, "skip": alarm.skips});
            self.clock("skip-alarm", asked);
            self.screen = Screen::Tabs;
            return;
        }
        if clicked(cx, ids!(chronos_alarm_delete)) {
            if sure {
                let asked = json!({"id": alarm.id});
                self.sure = None;
                self.clock("delete-alarm", asked);
                self.screen = Screen::Tabs;
            } else {
                self.sure = Some(Instant::now());
            }
            return;
        }
        if clicked(cx, ids!(chronos_main)) {
            let label = ui.text_input(cx, ids!(chronos_alarm_name)).text();
            let mut asked = json!({"time": write_clock(alarm.time), "days": alarm.days, "label": label,
                                   "snooze": alarm.snooze, "on": true});
            if !alarm.id.is_empty() {
                asked["id"] = json!(alarm.id);
            }
            self.clock("set-alarm", asked);
            self.screen = Screen::Tabs;
            cx.set_key_focus(Area::Empty);
        }
    }

    fn act_on_timers(&mut self, cx: &mut Cx, ui: &WidgetRef, clicked: impl Fn(&mut Cx, &[LiveId]) -> bool) {
        if clicked(cx, ids!(chronos_timer_mode)) {
            self.watching = false;
        }
        if clicked(cx, ids!(chronos_watch_mode)) {
            self.watching = true;
        }
        if self.watching {
            if clicked(cx, ids!(chronos_left)) {
                if self.watch.runs() {
                    self.watch.lap(uptime());
                } else {
                    self.watch = Stopwatch::default();
                }
                self.keep();
            }
            if clicked(cx, ids!(chronos_right)) {
                self.watch.toggle(uptime());
                self.keep();
            }
            return;
        }
        let mut length = None;
        for (id, seconds) in PRESET_BUTTONS.into_iter().zip(PRESETS) {
            if clicked(cx, id) {
                length = Some(seconds);
            }
        }
        if clicked(cx, ids!(chronos_main)) {
            if self.length == 0 {
                self.note = "Turn the wheels to how long the timer should run.".to_string();
                return;
            }
            length = Some(self.length as u64);
            self.keep();
        }
        if let Some(seconds) = length {
            let label = ui.text_input(cx, ids!(chronos_timer_name)).text();
            ui.text_input(cx, ids!(chronos_timer_name)).set_text(cx, "");
            cx.set_key_focus(Area::Empty);
            self.note.clear();
            self.clock("start-timer", json!({"seconds": seconds, "label": label}));
        }
    }

    pub fn handle_event(&mut self, cx: &mut Cx, ui: &WidgetRef, event: &Event) {
        if self.tenths.is_event(event).is_some() {
            self.show_digits(cx, ui);
        }
        let Some(pointer) = pointer(event) else {
            return;
        };
        let (mut changed, mut place) = (false, Place::Keep);
        if self.shows_month() {
            if let Some(action) = with_month(ui, cx, |month, cx| month.follow(cx, pointer)).flatten() {
                self.act_on_month(action);
                changed = true;
                place = Place::Top;
            }
        }
        if let Some(dial) = self.dial() {
            if with_dial(ui, cx, |wheels, cx| wheels.follow(cx, pointer)) == Some(true) {
                let value = with_dial(ui, cx, |wheels, _| wheels.value()).unwrap_or(0);
                self.take_dial(dial, value);
                changed = true;
            }
        }
        let tapped = ui.widget(cx, ids!(chronos_list)).borrow_mut::<SlateList>().and_then(|mut list| list.take_tap_at());
        if let Some((row, at)) = tapped {
            self.tap_row(cx, ui, row, at);
            changed = true;
        }
        if changed {
            self.show(cx, ui, place);
        }
    }

    fn act_on_month(&mut self, action: MonthAction) {
        let day = match action {
            MonthAction::Turn(by) => return self.turn_month(by),
            MonthAction::Day(day) => day,
        };
        self.turn_to(day);
        let (Screen::Pick(pick), Some(draft)) = (&self.screen, &mut self.draft) else {
            return;
        };
        match pick {
            Pick::FromDay => draft.begin(Moment { day, ..draft.from }),
            Pick::ToDay if draft.all_day => draft.end(Moment { day: day + 1, minute: 0 }),
            Pick::ToDay => draft.end(Moment { day, ..draft.to }),
            Pick::Until => draft.until = Some(day.max(draft.from.day)),
            Pick::FromTime | Pick::ToTime => {}
        }
        self.screen = Screen::Edit;
    }

    fn take_dial(&mut self, dial: Dial, value: u32) {
        match (&self.screen, &mut self.draft, &mut self.alarm) {
            (Screen::Pick(Pick::FromTime), Some(draft), _) => draft.begin(Moment { minute: value, ..draft.from }),
            (Screen::Pick(Pick::ToTime), Some(draft), _) => {
                // One that ends before it begins ends the next day, as a party does.
                let to = Moment { day: draft.to.day.max(draft.from.day), minute: value };
                let same = Moment { day: draft.from.day, minute: value };
                draft.to = if same >= draft.from && draft.to.minutes_since(draft.from) < 1440 {
                    same
                } else if to < draft.from {
                    to.plus(1440)
                } else {
                    to
                };
            }
            (Screen::Alarm, _, Some(alarm)) => alarm.time = value,
            (Screen::Tabs, _, _) if dial == Dial::Length => self.length = value,
            _ => {}
        }
    }

    fn tap_row(&mut self, cx: &mut Cx, ui: &WidgetRef, row: usize, at_side: bool) {
        match self.goals.get(row).cloned().unwrap_or(Goal::Nothing) {
            Goal::Nothing => {}
            Goal::Event(event) => {
                if self.screen == Screen::Tabs {
                    self.event = Some(*event);
                    self.screen = Screen::Event;
                    self.note.clear();
                }
            }
            Goal::Clock(place) => {
                self.clock_chosen = if self.clock_chosen == Some(place) { None } else { Some(place) };
            }
            Goal::City(place) => {
                if let Some((name, place, zone)) = self.cities.get(place).cloned() {
                    self.ask(json!({"do": "add_clock", "name": name, "where": place, "zone": zone}));
                    self.screen = Screen::Tabs;
                    cx.set_key_focus(Area::Empty);
                }
            }
            Goal::Alarm(id) => {
                let Some(alarm) = self.alarms.iter_mut().find(|alarm| alarm.id == id) else {
                    return;
                };
                if at_side {
                    alarm.on = !alarm.on;
                    let asked = json!({"id": id, "on": alarm.on});
                    self.clock("switch-alarm", asked);
                } else {
                    let alarm = alarm.clone();
                    self.edit_alarm(cx, ui, Some(alarm));
                }
            }
            Goal::Snoozed(id) => self.clock("unsnooze", json!({"id": id})),
            Goal::Timer(id) => {
                self.screen = Screen::Timer(id);
                self.note.clear();
            }
            Goal::Calendar(id) => {
                let sure = self.is_sure() && self.clock_chosen == Some(row);
                let Some(calendar) = self.calendars.iter_mut().find(|calendar| calendar.id == id) else {
                    return;
                };
                if calendar.removable && !at_side {
                    if sure {
                        self.sure = None;
                        self.note.clear();
                        self.ask(json!({"do": "remove_calendar", "id": id}));
                    } else {
                        self.note = format!("Tap {} again to remove it with its events.", calendar.name);
                        self.sure = Some(Instant::now());
                        self.clock_chosen = Some(row);
                    }
                } else {
                    calendar.shown = !calendar.shown;
                    let shown = calendar.shown;
                    self.ask(json!({"do": "show_calendar", "id": id, "shown": shown}));
                }
            }
        }
    }

    /// Follows the service and other apps. Returns true if Home's zone may have to change.
    pub fn poll(&mut self, cx: &mut Cx, ui: &WidgetRef) -> bool {
        let requests: Vec<_> = self.door.iter().flat_map(|door| door.try_iter()).collect();
        for request in requests {
            self.wanted = true;
            self.start_page(Tab::Calendar);
            match request {
                Request::Show => {}
                Request::File(file) => self.open_file(&file),
                Request::Link(link) => {
                    ui.text_input(cx, ids!(chronos_link)).set_text(cx, &link);
                    self.screen = Screen::AddCalendar { link: true };
                }
            }
        }
        let changed = self.follow_service();
        if changed && self.open {
            self.show(cx, ui, Place::Keep);
        }
        changed
    }

    /// Shows what is in a calendar file, before any of it is added.
    pub fn open_file(&mut self, file: &Path) {
        self.start_page(Tab::Calendar);
        self.note = "Reading the file…".to_string();
        self.busy = true;
        self.ask(json!({"do": "read_file", "file": file}));
    }

    /// Once a second.
    pub fn tick(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        self.keep_running();
        if self.open {
            self.show(cx, ui, Place::Keep);
        }
    }

    /// What Home's zone says now.
    pub fn zone(&self) -> ZonePage {
        let now = Moment::now();
        let (year, month, _) = civil::to_ymd(now.day);
        let week = week_of(now.day, self.first_weekday);
        let marks = marks(&self.ahead, week.into_iter());
        let next = match self.ahead.is_empty() && !self.calendar_trouble.is_empty() {
            true => self.calendar_trouble.lines().next().unwrap_or_default().to_string(),
            false => next_line(&self.ahead, now),
        };
        ZonePage {
            month: format!("{} {year}", civil::month_name(month)).to_uppercase(),
            status: self.status(civil::now_secs() as f64, uptime()),
            next,
            today: now.day,
            week: week.into_iter().map(|day| (day, marks.get(&day).copied().unwrap_or(0))).collect(),
        }
    }

    fn status(&self, now: f64, uptime: f64) -> String {
        let running = self.timers.iter().filter(|timer| !timer.is_paused());
        if let Some(left) = running.map(|timer| timer.left(uptime)).min_by(f64::total_cmp) {
            return format!("TIMER {}", countdown(left));
        }
        if let Some(due) = self.snoozed.iter().map(|(_, _, due)| *due).min_by(f64::total_cmp) {
            return format!("SNOOZED {}", time_until(due - now).to_uppercase());
        }
        if let Some(alarm) = next_alarm(&self.alarms).filter(|alarm| alarm.due - now < SOON) {
            return format!("ALARM {}", clock(alarm.time));
        }
        if self.watch.runs() {
            return "STOPWATCH".to_string();
        }
        String::new()
    }

    /// Follows a finger on Home's zone.
    pub fn follow_zone(&mut self, cx: &mut Cx, ui: &WidgetRef, pointer: Pointer) -> Option<Entry> {
        let action = ui.widget(cx, ids!(chronos_zone)).borrow_mut::<ChronosZone>()?.follow(cx, pointer)?;
        Some(match action {
            ZoneAction::Month => Entry::Day(Moment::now().day),
            ZoneAction::Day(day) => Entry::Day(day),
            ZoneAction::Next => Entry::Next,
            ZoneAction::Status => Entry::Status,
        })
    }

    pub fn show_zone(&self, cx: &mut Cx, ui: &WidgetRef) {
        if let Some(mut zone) = ui.widget(cx, ids!(chronos_zone)).borrow_mut::<ChronosZone>() {
            zone.show(cx, self.zone());
        }
    }

    // Drawing

    fn shows_month(&self) -> bool {
        match &self.screen {
            Screen::Tabs => self.tab == Tab::Calendar,
            Screen::Pick(pick) => !matches!(pick, Pick::FromTime | Pick::ToTime),
            _ => false,
        }
    }

    fn dial(&self) -> Option<Dial> {
        match &self.screen {
            Screen::Tabs if self.tab == Tab::Timers && !self.watching => Some(Dial::Length),
            Screen::Pick(Pick::FromTime | Pick::ToTime) | Screen::Alarm => Some(Dial::Clock),
            _ => None,
        }
    }

    /// The seconds that the large digits show.
    fn digits(&self) -> Option<f64> {
        match &self.screen {
            Screen::Tabs if self.tab == Tab::Timers && self.watching => Some(self.watch.passed(uptime())),
            Screen::Timer(id) => self.timers.iter().find(|timer| timer.id == *id).map(|timer| timer.left(uptime())),
            _ => None,
        }
    }

    fn show_digits(&self, cx: &mut Cx, ui: &WidgetRef) {
        if let Some(seconds) = self.digits() {
            ui.label(cx, ids!(chronos_digits)).set_text(cx, &exactly(seconds));
        }
    }

    /// Tenths of a second run only while they are seen.
    fn mind_tenths(&mut self, cx: &mut Cx) {
        let runs = match &self.screen {
            Screen::Timer(id) => self.timers.iter().any(|timer| timer.id == *id && !timer.is_paused()),
            _ => self.watch.runs(),
        };
        let needed = self.open && runs && self.digits().is_some();
        if needed != self.ticking {
            self.ticking = needed;
            if needed {
                self.tenths = cx.start_interval(TENTH);
            } else {
                cx.stop_timer(std::mem::replace(&mut self.tenths, Timer::empty()));
            }
        }
    }

    fn rows(&self, now: Moment, seconds: i64) -> Vec<(Row, Goal)> {
        let row = |title: &str, detail: String, side: String, marked: bool| Row {
            title: title.to_string(),
            detail,
            side,
            style: if marked { Style::Marked } else { Style::Plain },
        };
        match &self.screen {
            Screen::Tabs => match self.tab {
                Tab::Calendar => self
                    .events
                    .iter()
                    .filter(|event| event.touches(self.chosen))
                    .map(|event| {
                        let goes_on = !event.all_day && event.from <= now && now < event.to;
                        let detail = [event.hours(self.chosen).as_str(), event.place.as_str()]
                            .into_iter()
                            .filter(|part| !part.is_empty())
                            .collect::<Vec<_>>()
                            .join(" · ");
                        (row(event.name(), detail, String::new(), goes_on), Goal::Event(Box::new(event.clone())))
                    })
                    .collect(),
                Tab::Clocks => {
                    let here = i64::from(civil::local_or_utc(seconds).offset);
                    let moment = seconds + i64::from(self.shift) * 60;
                    let today = moment_at(moment, i64::from(civil::local_or_utc(moment).offset)).day;
                    let clocks = self.clocks.iter().enumerate().map(|(place, one)| {
                        let there = one.at(moment);
                        let day = spoken_day(there.day, today);
                        let detail = format!("{day} · {}", difference(one.offset_at(seconds) - here));
                        (row(&one.name, detail, clock(there.minute), self.clock_chosen == Some(place)), Goal::Clock(place))
                    });
                    clocks.collect()
                }
                Tab::Alarms => {
                    let snoozed = self.snoozed.iter().map(|(id, text, due)| {
                        let detail = format!("Rings again {}. Tap to cancel.", time_until(due - seconds as f64));
                        (row(text, detail, String::new(), true), Goal::Snoozed(id.clone()))
                    });
                    let alarms = self.alarms.iter().map(|alarm| {
                        let when = match (alarm.on, alarm.skips) {
                            (true, true) => format!("Skips once, then {}", time_until(alarm.due - seconds as f64)),
                            (true, false) => format!("Rings {}", time_until(alarm.due - seconds as f64)),
                            (false, _) => String::new(),
                        };
                        let detail = [alarm.label.clone(), alarm.days_words(), when];
                        let detail = detail.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" · ");
                        let side = if alarm.on { "ON" } else { "OFF" };
                        (row(&clock(alarm.time), detail, side.to_string(), alarm.on), Goal::Alarm(alarm.id.clone()))
                    });
                    snoozed.chain(alarms).collect()
                }
                Tab::Timers if self.watching => {
                    let laps = self.watch.lap_times().into_iter();
                    laps.map(|(number, lap, total)| {
                        (row(&format!("Lap {number}"), exactly(total), exactly(lap), false), Goal::Nothing)
                    })
                    .collect()
                }
                Tab::Timers => {
                    let up = uptime();
                    let mut timers: Vec<_> = self.timers.iter().collect();
                    timers.sort_by(|one, other| one.left(up).total_cmp(&other.left(up)));
                    timers
                        .into_iter()
                        .map(|timer| {
                            let detail = if timer.is_paused() {
                                "Paused".to_string()
                            } else {
                                let end = seconds + timer.left(up).ceil() as i64;
                                let end = moment_at(end, i64::from(civil::local_or_utc(end).offset));
                                format!("Ends at {}", clock(end.minute))
                            };
                            let side = countdown(timer.left(up));
                            (row(&timer.name(), detail, side, !timer.is_paused()), Goal::Timer(timer.id.clone()))
                        })
                        .collect()
                }
            },
            Screen::Calendars => self
                .calendars
                .iter()
                .map(|calendar| {
                    let kind = match (calendar.account.is_empty(), calendar.linked, calendar.editable) {
                        (false, _, _) => calendar.account.clone(),
                        (true, true, _) => "From a link".to_string(),
                        (true, false, true) => "On this phone".to_string(),
                        (true, false, false) => "From your contacts".to_string(),
                    };
                    let side = if calendar.shown { "SHOWN" } else { "HIDDEN" };
                    (row(&calendar.name, kind, side.to_string(), calendar.shown), Goal::Calendar(calendar.id.clone()))
                })
                .collect(),
            Screen::Found => {
                let events = self.found.iter().flat_map(|(_, _, events)| events);
                events
                    .map(|event| {
                        let detail = event.span(now.day).replace('\n', ", ");
                        (row(event.name(), detail, String::new(), false), Goal::Nothing)
                    })
                    .collect()
            }
            Screen::AddCity => self
                .cities
                .iter()
                .enumerate()
                .map(|(place, (name, around, _))| (row(name, around.clone(), String::new(), false), Goal::City(place)))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// What the page says when its list is empty.
    fn empty_text(&self) -> &'static str {
        match (&self.screen, self.tab) {
            (Screen::Tabs, Tab::Calendar) => "No events on this day.",
            (Screen::Tabs, Tab::Clocks) => "ADD CITY shows what time it is elsewhere.",
            (Screen::Tabs, Tab::Alarms) => "No alarms. They ring while the phone is on, also when its screen is dark.",
            (Screen::AddCity, _) if self.words.trim().is_empty() => "Type the name of a city.",
            (Screen::AddCity, _) => "No city was found.",
            _ => "",
        }
    }

    fn event_text(&self, event: &Appointment, today: Day) -> String {
        let mut lines = vec![event.span(today)];
        if !event.zone.is_empty() {
            lines.push(format!("Kept in the time of {}", event.zone.replace('_', " ")));
        }
        if !event.repeat.is_empty() {
            lines.push(rule_words(&event.repeat, today));
        } else if event.series {
            lines.push("One day of a series".to_string());
        }
        lines.push(String::new());
        if !event.place.is_empty() {
            lines.push(event.place.clone());
        }
        lines.extend(event.remind.iter().map(|minutes| format!("Reminder: {}", minutes_words(*minutes))));
        lines.push(format!("Calendar: {}", self.calendar_name(&event.calendar)));
        if !event.note.is_empty() {
            lines.extend([String::new(), event.note.clone()]);
        }
        lines.join("\n")
    }

    fn heading(&self, today: Day) -> String {
        match &self.screen {
            Screen::Tabs => String::new(),
            Screen::Event => "EVENT".to_string(),
            Screen::Edit if self.draft.as_ref().is_some_and(Draft::is_new) => "NEW EVENT".to_string(),
            Screen::Edit => "CHANGE EVENT".to_string(),
            Screen::Pick(pick) => {
                let Some(draft) = &self.draft else {
                    return String::new();
                };
                match pick {
                    Pick::FromDay => "BEGINS ON".to_string(),
                    Pick::ToDay => "ENDS ON".to_string(),
                    Pick::Until => "REPEATS UNTIL".to_string(),
                    Pick::FromTime => format!("BEGINS AT {}", clock(draft.from.minute)),
                    Pick::ToTime => {
                        format!("ENDS {} AT {}", spoken_day(draft.to.day, today).to_uppercase(), clock(draft.to.minute))
                    }
                }
            }
            Screen::Calendars => "CALENDARS".to_string(),
            Screen::AddCalendar { link: false } => "NEW CALENDAR".to_string(),
            Screen::AddCalendar { link: true } => "FOLLOW A CALENDAR".to_string(),
            Screen::Found => match &self.found {
                Some((name, number, _)) => format!("{number} EVENT{} IN {name}", if *number == 1 { "" } else { "S" }),
                None => "FILE".to_string(),
            },
            Screen::AddCity => "ADD CITY".to_string(),
            Screen::Alarm if self.alarm.as_ref().is_some_and(|alarm| alarm.id.is_empty()) => "NEW ALARM".to_string(),
            Screen::Alarm => "ALARM".to_string(),
            Screen::Timer(id) => {
                let name = self.timers.iter().find(|timer| timer.id == *id).map(Countdown::name);
                name.unwrap_or_else(|| "TIMER".to_string())
            }
        }
    }

    fn show(&mut self, cx: &mut Cx, ui: &WidgetRef, place: Place) {
        if !self.open {
            return;
        }
        let now = Moment::now();
        let seconds = civil::now_secs();
        let on_tabs = self.screen == Screen::Tabs;
        let chosen = self.tab;
        let tab = |tab: Tab| on_tabs && chosen == tab;
        let set = |cx: &mut Cx, id: &[LiveId], text: &str| ui.button(cx, id).set_text(cx, text);
        let see = |cx: &mut Cx, id: &[LiveId], visible: bool| ui.widget(cx, id).set_visible(cx, visible);

        see(cx, ids!(chronos_tabs), on_tabs);
        see(cx, ids!(chronos_back), !on_tabs);
        if on_tabs {
            for (id, chosen) in [
                (ids!(chronos_tab_calendar), Tab::Calendar),
                (ids!(chronos_tab_clocks), Tab::Clocks),
                (ids!(chronos_tab_alarms), Tab::Alarms),
                (ids!(chronos_tab_timers), Tab::Timers),
            ] {
                choose_tab(cx, ui, id, self.tab == chosen);
            }
        } else {
            set(cx, ids!(chronos_back), &format!("←  {}", self.heading(now.day)));
        }
        let trouble = match (&self.screen, self.tab) {
            (Screen::Tabs, Tab::Calendar) | (Screen::Calendars, _) => self.calendar_trouble.as_str(),
            (Screen::Tabs, Tab::Alarms | Tab::Timers) => self.clock_trouble.as_str(),
            _ => "",
        };
        let question = match self.asking {
            Some(Ask::Save) => "Which days of the series should change?",
            Some(Ask::Delete) => "Which days of the series should be deleted?",
            None => "",
        };
        let note = [self.note.as_str(), question, trouble].into_iter().filter(|text| !text.is_empty()).collect::<Vec<_>>();
        show_note(cx, ui, ids!(chronos_note), &note.join("\n"));

        // The month, for its events or to choose a day.
        let shows_month = self.shows_month();
        see(cx, ids!(chronos_month_bar), shows_month);
        see(cx, ids!(chronos_month_box), shows_month);
        if shows_month {
            let (year, month) = self.month;
            let name = format!("{} {year}", civil::month_name(month)).to_uppercase();
            set(cx, ids!(chronos_month_name), &name);
            let page = MonthPage {
                year,
                month,
                first_weekday: self.first_weekday,
                today: now.day,
                chosen: self.chosen,
                marks: marks(&self.events, self.window.0..self.window.1),
            };
            with_month(ui, cx, |view, cx| view.show(cx, page));
        }
        let dial = self.dial();
        see(cx, ids!(chronos_dial_box), dial.is_some());
        if dial == Some(Dial::Length) {
            let (length, held) = (self.length, with_dial(ui, cx, |dial, _| dial.is_held()) == Some(true));
            if !held {
                with_dial(ui, cx, |dial, cx| dial.set(cx, Dial::Length, length));
            }
        }

        // The clock here, above those elsewhere.
        see(cx, ids!(chronos_here), tab(Tab::Clocks));
        if tab(Tab::Clocks) {
            let shown = now.plus(self.shift);
            ui.label(cx, ids!(chronos_here_time)).set_text(cx, &clock(shown.minute));
            let day = date(shown.day, now.day);
            let text = match self.shift {
                0 => day,
                shift => {
                    let hours = format!("{} h {}", shift.abs() / 60, if shift > 0 { "from now" } else { "ago" });
                    format!("{day} · {hours}")
                }
            };
            ui.label(cx, ids!(chronos_here_day)).set_text(cx, &text);
        }

        let stopwatch = tab(Tab::Timers) && self.watching;
        see(cx, ids!(chronos_modes), tab(Tab::Timers));
        if tab(Tab::Timers) {
            choose_tab(cx, ui, ids!(chronos_timer_mode), !self.watching);
            choose_tab(cx, ui, ids!(chronos_watch_mode), self.watching);
        }
        see(cx, ids!(chronos_digits_box), self.digits().is_some());
        self.show_digits(cx, ui);
        self.mind_tenths(cx);

        let timer = tab(Tab::Timers) && !self.watching;
        see(cx, ids!(chronos_timer_box), timer);
        see(cx, ids!(chronos_presets), timer);
        see(cx, ids!(chronos_city_box), self.screen == Screen::AddCity);
        see(cx, ids!(chronos_name_box), self.screen == Screen::AddCalendar { link: false });
        see(cx, ids!(chronos_link_box), self.screen == Screen::AddCalendar { link: true });

        self.show_event(cx, ui, now.day);
        self.show_draft(cx, ui, now.day);
        self.show_alarm(cx, ui);

        // Above the list on the page of a timer, whose button is there too.
        let lists = match &self.screen {
            Screen::Tabs | Screen::Calendars | Screen::Found | Screen::AddCity => true,
            _ => false,
        };
        let (rows, goals): (Vec<_>, Vec<_>) =
            if lists { self.rows(now, seconds).into_iter().unzip() } else { (Vec::new(), Vec::new()) };
        let empty = rows.is_empty();
        self.goals = goals;
        see(cx, ids!(chronos_list), lists && !empty);
        see(cx, ids!(chronos_empty), !matches!(self.screen, Screen::Event | Screen::Edit | Screen::Alarm) && empty);
        ui.label(cx, ids!(chronos_empty_text)).set_text(cx, self.empty_text());
        if let Some(mut list) = ui.widget(cx, ids!(chronos_list)).borrow_mut::<SlateList>() {
            list.set_rows(cx, rows, place);
        }

        // The buttons at the bottom.
        see(cx, ids!(chronos_day_actions), tab(Tab::Calendar));
        see(cx, ids!(chronos_shift), tab(Tab::Clocks) && self.clock_chosen.is_none());
        see(cx, ids!(chronos_clock_actions), tab(Tab::Clocks) && self.clock_chosen.is_some());
        see(cx, ids!(chronos_calendar_actions), self.screen == Screen::Calendars);
        set(
            cx,
            ids!(chronos_week),
            if self.first_weekday == 6 { "WEEKS BEGIN ON SUNDAY" } else { "WEEKS BEGIN ON MONDAY" },
        );
        see(cx, ids!(chronos_found_to), self.screen == Screen::Found);
        set(cx, ids!(chronos_found_to), &format!("CALENDAR: {}", self.calendar_name(&self.found_to)));
        see(cx, ids!(chronos_forever), self.screen == Screen::Pick(Pick::Until));
        let three: Option<[&str; 3]> = match (&self.screen, self.asking) {
            (Screen::Timer(id), _) => {
                let paused = self.timers.iter().any(|timer| timer.id == *id && timer.is_paused());
                Some([if paused { "GO ON" } else { "PAUSE" }, "+1 MIN", "STOP"])
            }
            (Screen::Tabs, _) if stopwatch => match self.watch.runs() {
                true => Some(["LAP", "", "STOP"]),
                false => Some(["RESET", "", "START"]),
            },
            (Screen::Event | Screen::Edit, Some(_)) => Some(["THIS DAY", "FROM HERE ON", "ALL DAYS"]),
            _ => None,
        };
        see(cx, ids!(chronos_three), three.is_some());
        if let Some(texts) = three {
            for (id, text) in [ids!(chronos_left), ids!(chronos_middle), ids!(chronos_right)].into_iter().zip(texts) {
                see(cx, id, !text.is_empty());
                set(cx, id, text);
            }
        }
        let main = match (&self.screen, self.tab) {
            (Screen::Tabs, Tab::Clocks) if self.clock_chosen.is_none() => "ADD CITY",
            (Screen::Tabs, Tab::Alarms) => "NEW ALARM",
            (Screen::Tabs, Tab::Timers) if !self.watching => "START",
            (Screen::Edit | Screen::AddCalendar { .. } | Screen::Found, _) if self.busy => "ONE MOMENT…",
            (Screen::Edit, _) if self.asking.is_none() => "SAVE",
            (Screen::Pick(Pick::FromTime | Pick::ToTime), _) => "DONE",
            (Screen::AddCalendar { link: false }, _) => "ADD CALENDAR",
            (Screen::AddCalendar { link: true }, _) => "FOLLOW",
            (Screen::Found, _) => "ADD TO CALENDAR",
            (Screen::Alarm, _) => "SAVE",
            _ => "",
        };
        see(cx, ids!(chronos_main), !main.is_empty());
        set(cx, ids!(chronos_main), main);
    }

    fn show_event(&self, cx: &mut Cx, ui: &WidgetRef, today: Day) {
        let shown = self.event.as_ref().filter(|_| self.screen == Screen::Event);
        ui.widget(cx, ids!(chronos_event)).set_visible(cx, shown.is_some());
        let Some(event) = shown else {
            ui.widget(cx, ids!(chronos_event_actions)).set_visible(cx, false);
            return;
        };
        ui.label(cx, ids!(chronos_event_title)).set_text(cx, event.name());
        ui.label(cx, ids!(chronos_event_text)).set_text(cx, &self.event_text(event, today));
        let link = link_in(&format!("{} {}", event.place, event.note)).is_some();
        ui.widget(cx, ids!(chronos_event_link)).set_visible(cx, link);
        let place = !event.place.is_empty() && !event.place.contains("://");
        ui.widget(cx, ids!(chronos_event_map)).set_visible(cx, place);
        ui.widget(cx, ids!(chronos_event_actions)).set_visible(cx, event.editable && self.asking.is_none());
        let delete = match (self.busy, self.is_sure()) {
            (true, _) => "ONE MOMENT…",
            (false, true) => "TAP AGAIN TO DELETE",
            (false, false) => "DELETE",
        };
        ui.button(cx, ids!(chronos_event_delete)).set_text(cx, delete);
    }

    fn show_draft(&self, cx: &mut Cx, ui: &WidgetRef, today: Day) {
        let shown = self.draft.as_ref().filter(|_| self.screen == Screen::Edit);
        ui.widget(cx, ids!(chronos_edit)).set_visible(cx, shown.is_some());
        let Some(draft) = shown else {
            return;
        };
        let set = |cx: &mut Cx, id: &[LiveId], text: &str| ui.button(cx, id).set_text(cx, text);
        let last = if draft.all_day { draft.to.day - 1 } else { draft.to.day };
        set(cx, ids!(chronos_all_day), if draft.all_day { "ALL DAY: YES" } else { "ALL DAY: NO" });
        set(cx, ids!(chronos_from_day), &format!("BEGINS {}", date(draft.from.day, today).to_uppercase()));
        set(cx, ids!(chronos_to_day), &format!("ENDS {}", date(last, today).to_uppercase()));
        for (id, minute) in [(ids!(chronos_from_time), draft.from.minute), (ids!(chronos_to_time), draft.to.minute)] {
            ui.widget(cx, id).set_visible(cx, !draft.all_day);
            set(cx, id, &clock(minute));
        }
        // One day that already differs from its series has no rule of its own.
        let single = draft.before.series && draft.before.repeat.is_empty();
        ui.widget(cx, ids!(chronos_repeat)).set_visible(cx, !single);
        let repeat = match draft.repeat {
            Some(repeat) => REPEATS[repeat].0.to_string(),
            None => rule_words(&draft.before.repeat, today).to_uppercase(),
        };
        set(cx, ids!(chronos_repeat), &repeat);
        ui.widget(cx, ids!(chronos_until)).set_visible(cx, draft.repeat.is_some_and(|repeat| repeat > 0) && !single);
        let until = match draft.until {
            Some(day) => format!("UNTIL {}", date(day, today).to_uppercase()),
            None => "WITHOUT END".to_string(),
        };
        set(cx, ids!(chronos_until), &until);
        let remind = match draft.remind.as_slice() {
            [] => REMINDERS[0].1.to_string(),
            [minutes] => REMINDERS
                .iter()
                .find(|(known, _)| known == minutes)
                .map_or_else(|| format!("REMINDER {}", minutes_words(*minutes).to_uppercase()), |(_, text)| text.to_string()),
            several => format!("{} REMINDERS", several.len()),
        };
        set(cx, ids!(chronos_remind), &remind);
        set(cx, ids!(chronos_event_calendar), &format!("CALENDAR: {}", self.calendar_name(&draft.calendar)));
    }

    fn show_alarm(&self, cx: &mut Cx, ui: &WidgetRef) {
        let shown = self.alarm.as_ref().filter(|_| self.screen == Screen::Alarm);
        ui.widget(cx, ids!(chronos_alarm)).set_visible(cx, shown.is_some());
        let Some(alarm) = shown else {
            return;
        };
        for (place, id) in DAY_BUTTONS.into_iter().enumerate() {
            let day = (self.first_weekday + place as u32) % 7;
            ui.button(cx, id).set_text(cx, &short_weekday(day).to_uppercase());
            choose_tab(cx, ui, id, alarm.days.contains(&day));
        }
        ui.label(cx, ids!(chronos_alarm_days)).set_text(cx, &match alarm.days.is_empty() {
            true if alarm.time > Moment::now().minute => "Rings once, today.".to_string(),
            true => "Rings once, tomorrow.".to_string(),
            false => alarm.days_words(),
        });
        ui.button(cx, ids!(chronos_snooze)).set_text(cx, &format!("SNOOZE FOR {} MINUTES", alarm.snooze));
        let known = self.alarms.iter().find(|known| !alarm.id.is_empty() && known.id == alarm.id);
        ui.widget(cx, ids!(chronos_skip)).set_visible(cx, known.is_some_and(|known| known.on && !known.days.is_empty()));
        ui.button(cx, ids!(chronos_skip)).set_text(
            cx,
            if alarm.skips { "DO NOT SKIP THE NEXT TIME" } else { "SKIP THE NEXT TIME" },
        );
        ui.widget(cx, ids!(chronos_alarm_delete)).set_visible(cx, known.is_some());
        let delete = if self.is_sure() { "TAP AGAIN TO DELETE" } else { "DELETE ALARM" };
        ui.button(cx, ids!(chronos_alarm_delete)).set_text(cx, delete);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> Moment {
        Moment::parse(text).unwrap()
    }

    #[test]
    fn a_new_event_begins_at_the_next_hour_and_keeps_its_length() {
        let now = at("2026-12-31T09:41");
        let mut draft = Draft::new("work", now.day, now);
        assert_eq!((draft.from.write(), draft.to.write()), ("2026-12-31T10:00".into(), "2026-12-31T11:00".into()));
        assert_eq!(Draft::new("work", now.day + 1, now).from.write(), "2027-01-01T09:00");
        draft.end(at("2026-12-31T12:30"));
        draft.begin(at("2026-12-31T23:00"));
        assert_eq!(draft.to.write(), "2027-01-01T01:30");
        draft.end(at("2026-12-30T12:00"));
        assert_eq!(draft.to, draft.from);
        draft.begin(at("2026-12-31T10:00"));
        draft.set_all_day(true);
        assert_eq!((draft.from.write(), draft.to.write()), ("2026-12-31T00:00".into(), "2027-01-01T00:00".into()));
        assert!(draft.remind.is_empty());
        draft.set_all_day(false);
        assert_eq!((draft.from.write(), draft.to.write()), ("2026-12-31T09:00".into(), "2026-12-31T10:00".into()));
        let wanted = draft.wanted("Lunch", "", "", "all");
        assert_eq!((&wanted["repeat"], &wanted["uid"], &wanted["scope"]), (&json!(""), &json!(""), &json!("all")));
    }

    #[test]
    fn a_change_names_only_what_has_changed() {
        let event = Appointment {
            calendar: "home".into(),
            uid: "u".into(),
            rid: "20261231T090000".into(),
            from: at("2026-12-31T09:00"),
            to: at("2026-12-31T09:30"),
            repeat: "FREQ=WEEKLY".into(),
            series: true,
            remind: vec![15],
            ..Appointment::default()
        };
        let mut draft = Draft::of(&event);
        assert!(draft.can_part());
        let wanted = draft.wanted("", "", "", "one");
        assert!(wanted["repeat"].is_null() && wanted["remind"].is_null());
        draft.until = Some(event.from.day + 30);
        assert!(!draft.can_part());
        assert_eq!(draft.wanted("", "", "", "all")["repeat"], "FREQ=WEEKLY;UNTIL=20270130");
        // A rule that the page does not know stays, unless another is chosen.
        let odd = Draft::of(&Appointment { repeat: "FREQ=MONTHLY;BYDAY=2TU".into(), ..event.clone() });
        assert!(odd.can_part() && odd.wanted("", "", "", "all")["repeat"].is_null());
        draft = Draft::of(&event);
        draft.calendar = "work".into();
        assert!(!draft.can_part());
    }

    #[test]
    fn links_and_places_are_handed_on() {
        assert_eq!(link_in("Join (https://meet.example/a-b?c=1)."), Some("https://meet.example/a-b?c=1".into()));
        assert_eq!(link_in("https://"), None);
        assert_eq!(link_in("Room 5"), None);
        assert_eq!(map_link("Café 5, Köln"), "geo:0,0?q=Caf%C3%A9%205%2C%20K%C3%B6ln");
    }

    #[test]
    fn the_week_begins_on_the_chosen_day() {
        let thursday = civil::from_ymd(2026, 12, 31);
        assert_eq!(week_of(thursday, 6)[0], civil::from_ymd(2026, 12, 27));
        assert_eq!(week_of(thursday, 0)[0], civil::from_ymd(2026, 12, 28));
        let sunday = civil::from_ymd(2027, 1, 3);
        assert_eq!((week_of(sunday, 6)[0], week_of(sunday, 0)[6]), (sunday, sunday));
    }

    #[test]
    fn home_names_the_timer_before_the_alarm() {
        let mut chronos = Chronos::default();
        assert_eq!(chronos.status(1000.0, 50.0), "");
        chronos.take_event(&json!({"event": "clock", "trouble": "", "snoozed": [], "timers": [],
            "alarms": [{"id": "a", "time": "07:30", "days": [], "on": true, "due": 2000.0, "snooze": 10, "label": ""}]}));
        assert_eq!(chronos.status(1000.0, 50.0), "ALARM 7:30 AM");
        assert_eq!(chronos.status(1000.0 - SOON, 50.0), "");
        chronos.take_event(&json!({"event": "clock", "trouble": "", "alarms": [],
            "snoozed": [{"id": "s", "text": "Work", "due": 1290.0}],
            "timers": [{"id": "p", "label": "", "length": 60, "left": 5.0}]}));
        assert_eq!(chronos.status(1000.0, 50.0), "SNOOZED IN 5 MIN");
        chronos.take_event(&json!({"event": "clock", "trouble": "", "alarms": [], "snoozed": [],
            "timers": [{"id": "t", "label": "", "length": 300, "end": 302.0}, {"id": "u", "label": "", "length": 90, "end": 139.5}]}));
        assert_eq!(chronos.status(1000.0, 50.0), "TIMER 1:30");
    }

    #[test]
    fn other_apps_can_hand_over_files_and_links() {
        assert!(matches!(read_request(&json!({"file": "/tmp/a.ics"})), Ok(Request::File(_))));
        assert!(matches!(read_request(&json!({"uri": "webcal://example.com/a.ics"})), Ok(Request::Link(_))));
        assert!(read_request(&json!({"uri": "https://example.com"})).is_err());
        assert!(matches!(read_request(&json!({})), Ok(Request::Show)));
    }
}
