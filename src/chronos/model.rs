//! Days, events, alarms and countdowns, and how they are put into words.

use makepad_civil_time::{self as civil, Day};
use serde_json::Value;

/// A minute of the phone's own time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Moment {
    pub day: Day,
    /// Minutes since midnight.
    pub minute: u32,
}

const DAY: i32 = 24 * 60;

impl Moment {
    pub fn now() -> Self {
        let now = civil::local_now();
        Self { day: now.day_number(), minute: now.hour * 60 + now.minute }
    }

    /// Reads "2026-12-31T09:00".
    pub fn parse(text: &str) -> Option<Self> {
        let (day, clock) = text.split_once('T')?;
        Some(Self { day: civil::parse_iso(day)?, minute: parse_clock(clock)? })
    }

    pub fn write(self) -> String {
        format!("{}T{}", civil::format_iso(self.day), write_clock(self.minute))
    }

    pub fn plus(self, minutes: i32) -> Self {
        let whole = self.minute as i32 + minutes;
        Self { day: self.day + whole.div_euclid(DAY), minute: whole.rem_euclid(DAY) as u32 }
    }

    pub fn minutes_since(self, earlier: Self) -> i32 {
        (self.day - earlier.day) * DAY + self.minute as i32 - earlier.minute as i32
    }
}

/// Reads "09:00" as minutes since midnight.
pub fn parse_clock(text: &str) -> Option<u32> {
    let (hour, minute) = text.split_once(':')?;
    let (hour, minute) = (hour.parse::<u32>().ok()?, minute.parse::<u32>().ok()?);
    (hour < 24 && minute < 60).then_some(hour * 60 + minute)
}

pub fn write_clock(minute: u32) -> String {
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

/// A time as the rest of the shell writes it: "9:00 AM".
pub fn clock(minute: u32) -> String {
    crate::format_clock_time(minute / 60, minute % 60)
}

pub fn short_weekday(weekday: u32) -> &'static str {
    &civil::weekday_name(weekday)[..3]
}

/// "Thu, Dec 31", with the year if it is not the current one.
pub fn date(day: Day, today: Day) -> String {
    let (year, month, number) = civil::to_ymd(day);
    let text = format!("{}, {} {number}", short_weekday(civil::weekday(day)), &civil::month_name(month)[..3]);
    if year == civil::year_of(today) {
        text
    } else {
        format!("{text}, {year}")
    }
}

/// A day as people say it: "Today", "Tomorrow", or its date.
pub fn spoken_day(day: Day, today: Day) -> String {
    match day - today {
        -1 => "Yesterday".to_string(),
        0 => "Today".to_string(),
        1 => "Tomorrow".to_string(),
        // Nobody has to be told the year of next week.
        away if away.abs() < 90 => date(day, day),
        _ => date(day, today),
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Appointment {
    pub calendar: String,
    pub uid: String,
    /// Which one of a series.
    pub rid: String,
    pub title: String,
    pub place: String,
    pub note: String,
    pub from: Moment,
    /// Without this minute. An event of a whole day ends at the midnight after it.
    pub to: Moment,
    pub all_day: bool,
    pub repeat: String,
    pub series: bool,
    pub remind: Vec<i64>,
    pub zone: String,
    pub editable: bool,
}

pub fn text(value: &Value, name: &str) -> String {
    value[name].as_str().unwrap_or_default().to_string()
}

impl Appointment {
    pub fn read(value: &Value) -> Option<Self> {
        let text = |name: &str| text(value, name);
        Some(Self {
            calendar: text("calendar"),
            uid: text("uid"),
            rid: text("rid"),
            title: text("title"),
            place: text("place"),
            note: text("note"),
            from: Moment::parse(value["from"].as_str()?)?,
            to: Moment::parse(value["to"].as_str()?)?,
            all_day: value["all_day"] == true,
            repeat: text("repeat"),
            series: value["series"] == true,
            remind: value["remind"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect(),
            zone: text("zone"),
            editable: value["editable"] == true,
        })
    }

    pub fn is_same(&self, other: &Self) -> bool {
        (&self.calendar, &self.uid, &self.rid) == (&other.calendar, &other.uid, &other.rid)
    }

    pub fn name(&self) -> &str {
        if self.title.is_empty() {
            "No title"
        } else {
            &self.title
        }
    }

    pub fn last_day(&self) -> Day {
        self.from.day.max(self.to.plus(-1).day)
    }

    pub fn touches(&self, day: Day) -> bool {
        (self.from.day..=self.last_day()).contains(&day)
    }

    /// When it is, seen from one of its days.
    pub fn hours(&self, day: Day) -> String {
        if self.all_day {
            return "All day".to_string();
        }
        match (self.from.day == day, self.to.day == day || self.to <= self.from) {
            (true, true) if self.to <= self.from => clock(self.from.minute),
            (true, true) => format!("{} – {}", clock(self.from.minute), clock(self.to.minute)),
            (true, false) => format!("From {}", clock(self.from.minute)),
            (false, true) => format!("Until {}", clock(self.to.minute)),
            (false, false) => "All day".to_string(),
        }
    }

    /// The whole time, for its own page.
    pub fn span(&self, today: Day) -> String {
        let (first, last) = (date(self.from.day, today), date(self.last_day(), today));
        match (self.all_day, self.from.day == self.last_day()) {
            (true, true) => format!("{first}\nAll day"),
            (true, false) => format!("{first} – {last}\nAll day"),
            (false, true) => format!("{first}\n{}", self.hours(self.from.day)),
            (false, false) => format!(
                "{first}, {} –\n{}, {}",
                clock(self.from.minute),
                date(self.to.day, today),
                clock(self.to.minute)
            ),
        }
    }
}

/// The next event that has not begun, or the one that goes on now. What lasts the whole day waits
/// until there is nothing else today.
pub fn next_event(events: &[Appointment], now: Moment) -> Option<&Appointment> {
    let hours = |event: &&Appointment| !event.all_day && (event.from >= now || event.to > now);
    let days = |event: &&Appointment| event.all_day && event.last_day() >= now.day;
    // An event that goes on since yesterday says less than one that is about to begin.
    let first = events.iter().filter(hours).min_by_key(|event| (event.from < now, event.from));
    let day = events.iter().filter(days).min_by_key(|event| event.from.day.max(now.day));
    match (first, day) {
        (Some(first), Some(day)) if day.from.day.max(now.day) < first.from.day => Some(day),
        (Some(first), _) => Some(first),
        (None, day) => day,
    }
}

/// Home's line about the next event.
pub fn next_line(events: &[Appointment], now: Moment) -> String {
    let Some(event) = next_event(events, now) else {
        return "No upcoming events".to_string();
    };
    let day = event.from.day.max(now.day);
    let when = match (event.all_day, event.from < now) {
        (true, _) => spoken_day(day, now.day),
        (false, true) if event.to.day == now.day => format!("Until {}", clock(event.to.minute)),
        (false, true) => "Now".to_string(),
        (false, false) if day == now.day => clock(event.from.minute),
        (false, false) => format!("{}, {}", spoken_day(day, now.day), clock(event.from.minute)),
    };
    format!("{when} · {}", event.name())
}

/// How an event repeats, as far as the page with its details can set it.
pub const REPEATS: [(&str, &str); 7] = [
    ("DOES NOT REPEAT", ""),
    ("EVERY DAY", "FREQ=DAILY"),
    ("MONDAY TO FRIDAY", "FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR"),
    ("EVERY WEEK", "FREQ=WEEKLY"),
    ("EVERY 2 WEEKS", "FREQ=WEEKLY;INTERVAL=2"),
    ("EVERY MONTH", "FREQ=MONTHLY"),
    ("EVERY YEAR", "FREQ=YEARLY"),
];

/// Takes a rule apart: which of `REPEATS` it is, if any, and its last day.
pub fn read_rule(rule: &str) -> (Option<usize>, Option<Day>) {
    let (mut kept, mut until) = (Vec::new(), None);
    for part in rule.split(';').filter(|part| !part.is_empty()) {
        match part.split_once('=') {
            Some(("UNTIL", day)) => until = compact_day(day),
            Some(("INTERVAL", "1") | ("WKST", _)) => {}
            _ => kept.push(part),
        }
    }
    let mut kept = kept;
    // Others may write the parts in another order.
    kept.sort_by_key(|part| !part.starts_with("FREQ"));
    let kept = kept.join(";");
    (REPEATS.iter().position(|(_, known)| *known == kept), until)
}

/// Reads "20261231", also in front of a time.
fn compact_day(text: &str) -> Option<Day> {
    let number = |from: usize, to: usize| text.get(from..to)?.parse::<u32>().ok();
    let (year, month, day) = (number(0, 4)? as i32, number(4, 6)?, number(6, 8)?);
    ((1..=12).contains(&month) && (1..=civil::days_in_month(year, month)).contains(&day))
        .then(|| civil::from_ymd(year, month, day))
}

pub fn write_rule(choice: usize, until: Option<Day>) -> String {
    let rule = REPEATS[choice].1;
    match until {
        Some(day) if !rule.is_empty() => {
            let (year, month, day) = civil::to_ymd(day);
            format!("{rule};UNTIL={year:04}{month:02}{day:02}")
        }
        _ => rule.to_string(),
    }
}

/// A rule in words, also one that only other apps can make.
pub fn rule_words(rule: &str, today: Day) -> String {
    let (choice, until) = read_rule(rule);
    let part = |name: &str| rule.split(';').find_map(|part| part.strip_prefix(name)?.strip_prefix('='));
    let mut words = match choice {
        Some(choice) => {
            let name = REPEATS[choice].0.to_lowercase();
            let name = name.replace("monday", "Monday").replace("friday", "Friday");
            format!("{}{}", name[..1].to_uppercase(), &name[1..])
        }
        None => {
            let unit = match part("FREQ").unwrap_or_default() {
                "DAILY" => "day",
                "WEEKLY" => "week",
                "MONTHLY" => "month",
                "YEARLY" => "year",
                _ => return "Repeats".to_string(),
            };
            let every = match part("INTERVAL").and_then(|number| number.parse().ok()).unwrap_or(1) {
                1 => format!("Every {unit}"),
                number => format!("Every {number} {unit}s"),
            };
            let names = [("MO", 0), ("TU", 1), ("WE", 2), ("TH", 3), ("FR", 4), ("SA", 5), ("SU", 6)];
            let days: Vec<_> = part("BYDAY")
                .into_iter()
                .flat_map(|days| days.split(','))
                .filter_map(|day| names.iter().find(|(name, _)| *name == day))
                .map(|(_, day)| short_weekday(*day))
                .collect();
            if unit == "week" && !days.is_empty() {
                format!("{every} on {}", days.join(", "))
            } else {
                every
            }
        }
    };
    if let Some(day) = until {
        words += &format!(", until {}", date(day, today));
    } else if let Some(times) = part("COUNT") {
        words += &format!(", {times} times");
    }
    words
}

/// Minutes before an event, with what the button for them says.
pub const REMINDERS: [(i64, &str); 9] = [
    (-1, "NO REMINDER"),
    (0, "REMIND ME WHEN IT BEGINS"),
    (5, "REMIND ME 5 MINUTES BEFORE"),
    (10, "REMIND ME 10 MINUTES BEFORE"),
    (30, "REMIND ME 30 MINUTES BEFORE"),
    (60, "REMIND ME 1 HOUR BEFORE"),
    (120, "REMIND ME 2 HOURS BEFORE"),
    (1440, "REMIND ME 1 DAY BEFORE"),
    (10080, "REMIND ME 1 WEEK BEFORE"),
];

pub fn minutes_words(minutes: i64) -> String {
    let (number, unit) = match minutes {
        ..=0 => return "When it begins".to_string(),
        _ if minutes % 10080 == 0 => (minutes / 10080, "week"),
        _ if minutes % 1440 == 0 => (minutes / 1440, "day"),
        _ if minutes % 60 == 0 => (minutes / 60, "hour"),
        _ => (minutes, "minute"),
    };
    format!("{number} {unit}{} before", if number == 1 { "" } else { "s" })
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Alarm {
    pub id: String,
    /// Minutes since midnight.
    pub time: u32,
    /// 0 is Monday. Without any, it rings once.
    pub days: Vec<u32>,
    pub label: String,
    pub on: bool,
    pub snooze: i64,
    /// Seconds since 1970.
    pub due: f64,
    /// Whether the next time was left out.
    pub skips: bool,
}

impl Alarm {
    pub fn read(value: &Value) -> Option<Self> {
        Some(Self {
            id: text(value, "id"),
            time: parse_clock(value["time"].as_str()?)?,
            days: value["days"]
                .as_array()?
                .iter()
                .filter_map(|day| u32::try_from(day.as_u64()?).ok().filter(|day| *day < 7))
                .collect(),
            label: text(value, "label"),
            on: value["on"] == true,
            snooze: value["snooze"].as_i64().unwrap_or(10),
            due: value["due"].as_f64().unwrap_or(0.0),
            skips: value["skip"].is_string(),
        })
    }

    pub fn days_words(&self) -> String {
        match self.days.as_slice() {
            [] => "Once".to_string(),
            [0, 1, 2, 3, 4, 5, 6] => "Every day".to_string(),
            [0, 1, 2, 3, 4] => "Monday to Friday".to_string(),
            [5, 6] => "Weekends".to_string(),
            days => days.iter().map(|day| short_weekday(*day)).collect::<Vec<_>>().join(", "),
        }
    }
}

/// The alarm that rings next.
pub fn next_alarm(alarms: &[Alarm]) -> Option<&Alarm> {
    alarms.iter().filter(|alarm| alarm.on).min_by(|one, other| one.due.total_cmp(&other.due))
}

/// "in 7 h 20 min", rounded up to whole minutes like the clock on screen.
pub fn time_until(seconds: f64) -> String {
    let minutes = (seconds / 60.0).ceil().max(0.0) as i64;
    let (days, hours, minutes) = (minutes / 1440, minutes / 60 % 24, minutes % 60);
    match (days, hours, minutes) {
        (0, 0, 0) => "now".to_string(),
        (0, 0, minutes) => format!("in {minutes} min"),
        (0, hours, 0) => format!("in {hours} h"),
        (0, hours, minutes) => format!("in {hours} h {minutes} min"),
        (days, 0, _) => format!("in {}", crate::list::count(days as usize, "day")),
        (days, hours, _) => format!("in {} {hours} h", crate::list::count(days as usize, "day")),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Rest {
    /// Paused with this many seconds to go.
    Left(f64),
    /// Runs until the phone has been on for this many seconds.
    End(f64),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Countdown {
    pub id: String,
    pub label: String,
    pub length: f64,
    pub rest: Rest,
}

impl Countdown {
    pub fn read(value: &Value) -> Option<Self> {
        let rest = match value["left"].as_f64() {
            Some(left) => Rest::Left(left),
            None => Rest::End(value["end"].as_f64()?),
        };
        Some(Self { id: text(value, "id"), label: text(value, "label"), length: value["length"].as_f64()?, rest })
    }

    pub fn left(&self, uptime: f64) -> f64 {
        match self.rest {
            Rest::Left(left) => left,
            Rest::End(end) => (end - uptime).max(0.0),
        }
    }

    pub fn is_paused(&self) -> bool {
        matches!(self.rest, Rest::Left(_))
    }

    /// Its own name, or else how long it was set to.
    pub fn name(&self) -> String {
        if self.label.is_empty() {
            length_words(self.length as u64)
        } else {
            self.label.clone()
        }
    }
}

/// How long the phone has been on. Timers go by this, so that setting the clock does not move them.
pub fn uptime() -> f64 {
    std::fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|text| text.split_whitespace().next()?.parse().ok())
        .unwrap_or(0.0)
}

pub fn length_words(seconds: u64) -> String {
    let parts = [(seconds / 3600, "h"), (seconds / 60 % 60, "min"), (seconds % 60, "s")];
    let parts: Vec<_> = parts.iter().filter(|(number, _)| *number > 0).map(|(number, unit)| format!("{number} {unit}")).collect();
    parts.join(" ")
}

/// Whole seconds of a countdown, rounded up: it says 0:00 only when it is over.
pub fn countdown(seconds: f64) -> String {
    digits(seconds.ceil().max(0.0) as u64)
}

fn digits(seconds: u64) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// With tenths of a second, for the one that fills the screen.
pub fn exactly(seconds: f64) -> String {
    let tenths = (seconds.max(0.0) * 10.0) as u64;
    format!("{}.{}", digits(tenths / 10), tenths % 10)
}

/// A stopwatch that goes on while nobody looks, also when the shell is started again.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stopwatch {
    /// Seconds that it ran before it was last started.
    before: f64,
    /// When it was last started, by how long the phone has been on.
    since: Option<f64>,
    pub laps: Vec<f64>,
}

impl Stopwatch {
    pub fn passed(&self, uptime: f64) -> f64 {
        self.before + self.since.map_or(0.0, |since| (uptime - since).max(0.0))
    }

    pub fn runs(&self) -> bool {
        self.since.is_some()
    }

    pub fn toggle(&mut self, uptime: f64) {
        self.before = self.passed(uptime);
        self.since = if self.since.is_some() { None } else { Some(uptime) };
    }

    pub fn lap(&mut self, uptime: f64) {
        self.laps.push(self.passed(uptime));
    }

    /// The laps with their own times, the last one first.
    pub fn lap_times(&self) -> Vec<(usize, f64, f64)> {
        let before = std::iter::once(0.0).chain(self.laps.iter().copied());
        let laps = before.zip(&self.laps).enumerate().map(|(index, (from, to))| (index + 1, to - from, *to));
        let mut laps: Vec<_> = laps.collect();
        laps.reverse();
        laps
    }

    pub fn write(&self, boot: &str) -> Value {
        serde_json::json!({"before": self.before, "since": self.since, "laps": self.laps, "boot": boot})
    }

    /// After a restart of the phone nobody knows how long it ran, so it stands where it was started.
    pub fn read(value: &Value, boot: &str) -> Self {
        let laps = value["laps"].as_array().into_iter().flatten().filter_map(Value::as_f64).collect();
        let since = value["since"].as_f64().filter(|_| value["boot"] == boot);
        Self { before: value["before"].as_f64().unwrap_or(0.0), since, laps }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct WorldClock {
    pub name: String,
    pub place: String,
    pub zone: String,
    offset: i64,
    until: Option<i64>,
    then: i64,
}

impl WorldClock {
    pub fn read(value: &Value) -> Option<Self> {
        Some(Self {
            name: text(value, "name"),
            place: text(value, "where"),
            zone: text(value, "zone"),
            offset: value["offset"].as_i64()?,
            until: value["until"].as_i64(),
            then: value["then"].as_i64()?,
        })
    }

    pub fn offset_at(&self, seconds: i64) -> i64 {
        if self.until.is_some_and(|until| seconds >= until) {
            self.then
        } else {
            self.offset
        }
    }

    /// Its own time at a moment.
    pub fn at(&self, seconds: i64) -> Moment {
        moment_at(seconds, self.offset_at(seconds))
    }
}

pub fn moment_at(seconds: i64, offset: i64) -> Moment {
    let minutes = (seconds + offset).div_euclid(60);
    Moment { day: minutes.div_euclid(1440) as Day, minute: minutes.rem_euclid(1440) as u32 }
}

/// How much later or earlier it is elsewhere.
pub fn difference(seconds: i64) -> String {
    let minutes = seconds.abs() / 60;
    let time = match (minutes / 60, minutes % 60) {
        (0, 0) => return "Same time as here".to_string(),
        (hours, 0) => format!("{hours} h"),
        (0, minutes) => format!("{minutes} min"),
        (hours, minutes) => format!("{hours} h {minutes} min"),
    };
    format!("{time} {}", if seconds > 0 { "ahead" } else { "behind" })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn event(title: &str, from: &str, to: &str, all_day: bool) -> Appointment {
        let (from, to) = (Moment::parse(from).unwrap(), Moment::parse(to).unwrap());
        Appointment { title: title.into(), from, to, all_day, ..Appointment::default() }
    }

    fn at(text: &str) -> Moment {
        Moment::parse(text).unwrap()
    }

    #[test]
    fn moments_are_read_written_and_moved() {
        let late = at("2026-12-31T23:30");
        assert_eq!(late.plus(45).write(), "2027-01-01T00:15");
        assert_eq!(late.plus(-1440).write(), "2026-12-30T23:30");
        assert_eq!(late.plus(45).minutes_since(late), 45);
        for wrong in ["", "2026-12-31", "2026-02-30T09:00", "2026-12-31T24:00", "2026-12-31T09:60"] {
            assert_eq!(Moment::parse(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn an_event_says_its_hours_on_each_of_its_days() {
        let day = at("2026-12-31T00:00").day;
        assert_eq!(event("", "2026-12-31T09:00", "2026-12-31T09:30", false).hours(day), "9:00 AM – 9:30 AM");
        assert_eq!(event("", "2026-12-31T09:00", "2026-12-31T09:00", false).hours(day), "9:00 AM");
        let night = event("", "2026-12-31T22:00", "2027-01-02T01:00", false);
        assert_eq!([0, 1, 2].map(|off| night.hours(day + off)), ["From 10:00 PM", "All day", "Until 1:00 AM"]);
        assert!(night.touches(day + 2) && !night.touches(day + 3));
        // Until midnight is not the next day.
        let party = event("", "2026-12-31T20:00", "2027-01-01T00:00", false);
        assert_eq!(party.last_day(), day);
        let trip = event("", "2026-12-31T00:00", "2027-01-02T00:00", true);
        assert_eq!((trip.last_day(), trip.hours(day)), (day + 1, "All day".to_string()));
        assert_eq!(trip.span(day), "Thu, Dec 31 – Fri, Jan 1, 2027\nAll day");
        assert_eq!(night.span(day), "Thu, Dec 31, 10:00 PM –\nSat, Jan 2, 2027, 1:00 AM");
    }

    #[test]
    fn home_names_what_comes_next() {
        let now = at("2026-12-31T09:10");
        let holiday = event("Holiday", "2026-12-31T00:00", "2027-01-01T00:00", true);
        let standup = event("Standup", "2026-12-31T09:00", "2026-12-31T09:30", false);
        let lunch = event("Lunch", "2026-12-31T12:00", "2026-12-31T13:00", false);
        let early = event("", "2027-01-01T08:00", "2027-01-01T09:00", false);
        let line = |events: &[&Appointment]| next_line(&events.iter().map(|one| (*one).clone()).collect::<Vec<_>>(), now);
        assert_eq!(line(&[]), "No upcoming events");
        assert_eq!(line(&[&holiday, &standup, &lunch]), "12:00 PM · Lunch");
        assert_eq!(line(&[&holiday, &standup]), "Until 9:30 AM · Standup");
        assert_eq!(line(&[&holiday, &early]), "Today · Holiday");
        assert_eq!(line(&[&early]), "Tomorrow, 8:00 AM · No title");
        assert_eq!(line(&[&event("Old", "2026-12-31T08:00", "2026-12-31T09:10", false)]), "No upcoming events");
    }

    #[test]
    fn rules_are_read_however_others_write_them() {
        let today = at("2026-12-31T00:00").day;
        for (choice, (_, rule)) in REPEATS.iter().enumerate() {
            assert_eq!(read_rule(rule), (Some(choice), None), "{rule}");
        }
        let until = write_rule(3, Some(today));
        assert_eq!(until, "FREQ=WEEKLY;UNTIL=20261231");
        assert_eq!(read_rule("FREQ=WEEKLY;UNTIL=20261231T225959Z;INTERVAL=1;WKST=MO"), (Some(3), Some(today)));
        assert_eq!(write_rule(0, Some(today)), "");
        assert_eq!(read_rule("FREQ=DAILY;COUNT=10"), (None, None));
        for (rule, words) in [
            ("FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR", "Monday to Friday"),
            ("INTERVAL=3;FREQ=MONTHLY", "Every 3 months"),
            ("FREQ=WEEKLY;BYDAY=TH,SU", "Every week on Thu, Sun"),
            ("FREQ=DAILY;COUNT=10", "Every day, 10 times"),
            ("FREQ=YEARLY;UNTIL=20301231", "Every year, until Tue, Dec 31, 2030"),
            ("FREQ=SECONDLY", "Repeats"),
        ] {
            assert_eq!(rule_words(rule, today), words);
        }
    }

    #[test]
    fn alarms_say_when_they_ring() {
        let alarm = |days: &[u32], on, due| Alarm { days: days.to_vec(), on, due, ..Alarm::default() };
        let words = |days: &[u32]| alarm(days, true, 0.0).days_words();
        assert_eq!(words(&[]), "Once");
        assert_eq!(words(&[0, 1, 2, 3, 4]), "Monday to Friday");
        assert_eq!(words(&[1, 6]), "Tue, Sun");
        let alarms = [alarm(&[], false, 10.0), alarm(&[], true, 30.0), alarm(&[], true, 20.0)];
        assert_eq!(next_alarm(&alarms).unwrap().due, 20.0);
        for (seconds, text) in [
            (20.0, "in 1 min"),
            (-5.0, "now"),
            (7.0 * 3600.0 + 1190.0, "in 7 h 20 min"),
            (3600.0, "in 1 h"),
            (86400.0 * 2.0, "in 2 days"),
            (90000.0, "in 1 day 1 h"),
        ] {
            assert_eq!(time_until(seconds), text);
        }
        let read = Alarm::read(&json!({"id": "a", "time": "19:05", "days": [0, 9], "on": true, "due": 5, "skip": "x"}));
        let read = read.unwrap();
        assert_eq!((read.time, read.days, read.snooze, read.skips), (1145, vec![0], 10, true));
        assert_eq!(Alarm::read(&json!({"time": "25:00", "days": []})), None);
    }

    #[test]
    fn countdowns_end_when_they_say_so() {
        let timer = Countdown::read(&json!({"id": "t", "label": "", "length": 300, "end": 1000.0})).unwrap();
        assert_eq!((timer.left(900.5), timer.left(1001.0), timer.name()), (99.5, 0.0, "5 min".to_string()));
        assert_eq!((countdown(99.5), exactly(99.57)), ("1:40".to_string(), "1:39.5".to_string()));
        assert_eq!((countdown(0.01), countdown(0.0), countdown(3661.0)), ("0:01".into(), "0:00".into(), "1:01:01".into()));
        let paused = Countdown::read(&json!({"id": "t", "label": "Tea", "length": 5400, "left": 10.0})).unwrap();
        assert!(paused.is_paused() && paused.left(5e9) == 10.0 && paused.name() == "Tea");
        assert_eq!(length_words(5405), "1 h 30 min 5 s");
    }

    #[test]
    fn the_stopwatch_goes_on_by_itself() {
        let mut watch = Stopwatch::default();
        watch.toggle(100.0);
        watch.lap(103.0);
        watch.toggle(110.0);
        assert_eq!((watch.passed(500.0), watch.runs()), (10.0, false));
        watch.toggle(200.0);
        watch.lap(205.0);
        assert_eq!(watch.lap_times(), [(2, 12.0, 15.0), (1, 3.0, 3.0)]);
        let saved = watch.write("boot-a");
        assert_eq!(Stopwatch::read(&saved, "boot-a"), watch);
        let after = Stopwatch::read(&saved, "boot-b");
        assert_eq!((after.passed(5.0), after.runs()), (10.0, false));
        assert_eq!(Stopwatch::read(&Value::Null, ""), Stopwatch::default());
    }

    #[test]
    fn clocks_elsewhere_change_with_their_zones() {
        let clock = WorldClock::read(&json!({"name": "New York", "where": "", "zone": "America/New_York",
            "offset": -18000, "until": 1805007600, "then": -14400}))
        .unwrap();
        assert_eq!(clock.at(1805007540).write(), "2027-03-14T01:59");
        assert_eq!(clock.at(1805007600).write(), "2027-03-14T03:00");
        for (seconds, words) in [(0, "Same time as here"), (19800, "5 h 30 min ahead"), (-3600, "1 h behind"), (900, "15 min ahead")] {
            assert_eq!(difference(seconds), words);
        }
    }

    #[test]
    fn days_and_reminders_are_put_into_words() {
        let today = at("2026-12-31T00:00").day;
        assert_eq!([0, 1, -1, 2].map(|off| spoken_day(today + off, today)), ["Today", "Tomorrow", "Yesterday", "Sat, Jan 2"]);
        assert_eq!(spoken_day(today + 200, today), "Mon, Jul 19, 2027");
        for (minutes, words) in [(0, "When it begins"), (1, "1 minute before"), (90, "90 minutes before"), (2880, "2 days before")] {
            assert_eq!(minutes_words(minutes), words);
        }
    }
}
