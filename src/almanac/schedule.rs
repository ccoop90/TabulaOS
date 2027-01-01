//! When Almanac looks for new editions of its packs, and when it fetches them.

use makepad_civil_time as civil;
use serde_json::{json, Value};

const HOUR: i64 = 60 * 60;
const DAY: i64 = 24 * HOUR;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Every {
    Day,
    #[default]
    Week,
    Month,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fetch {
    /// As soon as a check has found something.
    #[default]
    AfterCheck,
    /// At an hour of its own.
    AtHour,
    /// Only when the user taps UPDATE.
    ByHand,
}

/// Times are the phone's own, in seconds since 1970 as if it lay in Greenwich.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub on: bool,
    pub every: Every,
    /// 0 is Monday.
    pub weekday: u32,
    pub hour: u32,
    pub fetch: Fetch,
    pub fetch_hour: u32,
    /// When it was last changed. A time that had passed by then is not made up for.
    pub changed: i64,
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            on: true,
            every: Every::default(),
            weekday: 6,
            hour: 3,
            fetch: Fetch::default(),
            fetch_hour: 4,
            changed: 0,
        }
    }
}

pub fn hour_name(hour: u32) -> String {
    let half = if hour < 12 { "AM" } else { "PM" };
    format!("{}:00 {half}", if hour % 12 == 0 { 12 } else { hour % 12 })
}

/// A moment that lies ahead or behind, such as "Sunday, January 3, 3:00 AM".
fn moment_name(moment: i64) -> String {
    let day = moment.div_euclid(DAY) as i32;
    let (_, month, date) = civil::to_ymd(day);
    let (weekday, month) = (civil::weekday_name(civil::weekday(day)), civil::month_name(month));
    let time = moment.rem_euclid(DAY) / 60;
    let (hour, minute) = ((time / 60) as u32, time % 60);
    let clock = hour_name(hour).replace(":00", &format!(":{minute:02}"));
    format!("{weekday}, {month} {date}, {clock}")
}

impl Plan {
    pub fn from_value(value: &Value) -> Self {
        let usual = Self::default();
        let number = |name: &str, most: u64, usual: u32| {
            value[name].as_u64().filter(|number| *number <= most).map_or(usual, |number| number as u32)
        };
        Self {
            on: value["on"].as_bool().unwrap_or(usual.on),
            every: match value["every"].as_str() {
                Some("day") => Every::Day,
                Some("month") => Every::Month,
                _ => Every::Week,
            },
            weekday: number("weekday", 6, usual.weekday),
            hour: number("hour", 23, usual.hour),
            fetch: match value["fetch"].as_str() {
                Some("hour") => Fetch::AtHour,
                Some("hand") => Fetch::ByHand,
                _ => Fetch::AfterCheck,
            },
            fetch_hour: number("fetch_hour", 23, usual.fetch_hour),
            changed: value["changed"].as_i64().unwrap_or(0),
        }
    }

    pub fn as_value(&self) -> Value {
        json!({
            "on": self.on,
            "every": match self.every { Every::Day => "day", Every::Week => "week", Every::Month => "month" },
            "weekday": self.weekday,
            "hour": self.hour,
            "fetch": match self.fetch { Fetch::AfterCheck => "check", Fetch::AtHour => "hour", Fetch::ByHand => "hand" },
            "fetch_hour": self.fetch_hour,
            "changed": self.changed,
        })
    }

    /// Whether a check is planned for this day.
    fn is_on(&self, day: i32) -> bool {
        match self.every {
            Every::Day => true,
            Every::Week => civil::weekday(day) == self.weekday,
            Every::Month => civil::to_ymd(day).2 == 1,
        }
    }

    /// The last planned check until now.
    fn last_check(&self, now: i64) -> i64 {
        let today = now.div_euclid(DAY) as i32;
        (0..32)
            .map(|back| today - back)
            .filter(|day| self.is_on(*day))
            .map(|day| i64::from(day) * DAY + i64::from(self.hour) * HOUR)
            .find(|check| *check <= now)
            .unwrap_or(i64::MIN)
    }

    fn next_check(&self, now: i64) -> i64 {
        let today = now.div_euclid(DAY) as i32;
        (0..33)
            .map(|ahead| today + ahead)
            .filter(|day| self.is_on(*day))
            .map(|day| i64::from(day) * DAY + i64::from(self.hour) * HOUR)
            .find(|check| *check > now)
            .unwrap_or(now)
    }

    /// The clock may have been wrong, so a moment in the future counts as long ago.
    fn since(&self, moment: i64, now: i64) -> i64 {
        let past = |moment: i64| if moment > now { 0 } else { moment };
        past(moment).max(past(self.changed))
    }

    /// Whether it is time to ask the library. A check that was missed is made up for.
    pub fn wants_check(&self, checked: i64, now: i64) -> bool {
        self.on && self.since(checked, now) < self.last_check(now)
    }

    /// Whether new editions that the last check has found are to be fetched now.
    pub fn wants_fetch(&self, checked: i64, now: i64) -> bool {
        self.on
            && match self.fetch {
                Fetch::AfterCheck => true,
                Fetch::AtHour => {
                    let today = now.div_euclid(DAY) * DAY + i64::from(self.fetch_hour) * HOUR;
                    let last = if today <= now { today } else { today - DAY };
                    self.since(checked, now) < last
                }
                Fetch::ByHand => false,
            }
    }

    /// For the button that leads to the plan.
    pub fn name(&self) -> String {
        match (self.on, self.every) {
            (false, _) => "UPDATES: BY HAND".to_string(),
            (_, Every::Day) => format!("UPDATES: EVERY DAY, {}", hour_name(self.hour)),
            (_, Every::Week) => {
                format!("UPDATES: {}S, {}", civil::weekday_name(self.weekday).to_uppercase(), hour_name(self.hour))
            }
            (_, Every::Month) => format!("UPDATES: 1ST OF THE MONTH, {}", hour_name(self.hour)),
        }
    }

    /// What will happen, below the buttons.
    pub fn about(&self, checked: i64, now: i64) -> String {
        let last = if checked <= 0 { "never".to_string() } else { moment_name(checked) };
        if !self.on {
            return format!(
                "Almanac looks for new editions only when you tap CHECK FOR UPDATES on the page with the packs.\n\n\
                 Last check: {last}");
        }
        let next = if self.wants_check(checked, now) { now } else { self.next_check(now) };
        let fetch = match self.fetch {
            Fetch::AfterCheck => "New editions of your packs are fetched right after that.".to_string(),
            Fetch::AtHour => format!("New editions of your packs are fetched at the next {}.", hour_name(self.fetch_hour)),
            Fetch::ByHand => "New editions are only shown. UPDATE on the page with the packs fetches them.".to_string(),
        };
        format!(
            "Last check: {last}\nNext check: {}\n\n{fetch}\n\nOnly over Wi-Fi, never over mobile data. \
             What the phone has missed is done as soon as possible.",
            if next == now { "now".to_string() } else { moment_name(next) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(year: i32, month: u32, day: u32, hour: i64) -> i64 {
        i64::from(civil::from_ymd(year, month, day)) * DAY + hour * HOUR
    }

    #[test]
    fn a_week_is_checked_once_and_a_missed_time_is_made_up_for() {
        // Sundays at three. January 3, 2027 is one.
        let plan = Plan::default();
        let (sunday, checked) = (at(2027, 1, 3, 3), at(2026, 12, 27, 3) + 60);
        assert!(!plan.wants_check(checked, sunday - 1));
        assert!(plan.wants_check(checked, sunday));
        assert!(plan.wants_check(checked, sunday + 2 * DAY));
        assert!(!plan.wants_check(sunday + 60, sunday + 2 * DAY));
        // A check by hand in between does not replace the planned one.
        assert!(plan.wants_check(sunday - DAY, sunday));
        assert!(!Plan { on: false, ..plan }.wants_check(checked, sunday));
    }

    #[test]
    fn other_plans_have_their_own_days() {
        let daily = Plan { every: Every::Day, hour: 22, ..Plan::default() };
        assert!(!daily.wants_check(at(2027, 1, 4, 22), at(2027, 1, 5, 21)));
        assert!(daily.wants_check(at(2027, 1, 4, 22), at(2027, 1, 5, 22)));
        let monthly = Plan { every: Every::Month, hour: 0, ..Plan::default() };
        assert!(!monthly.wants_check(at(2027, 1, 1, 0), at(2027, 1, 31, 23)));
        assert!(monthly.wants_check(at(2027, 1, 1, 0), at(2027, 2, 1, 0)));
        assert_eq!(monthly.next_check(at(2027, 1, 1, 1)), at(2027, 2, 1, 0));
    }

    #[test]
    fn a_new_plan_waits_for_its_first_time() {
        let monday = at(2027, 1, 4, 12);
        let plan = Plan { changed: monday, ..Plan::default() };
        assert!(!plan.wants_check(0, monday + HOUR));
        assert!(plan.wants_check(0, at(2027, 1, 10, 3)));
        // Changed while the clock was wrong.
        let plan = Plan { changed: monday + 1000 * DAY, ..Plan::default() };
        assert!(plan.wants_check(monday + 999 * DAY, monday));
    }

    #[test]
    fn what_was_found_is_fetched_when_the_user_wants_it() {
        let found = at(2027, 1, 3, 3);
        let plan = |fetch| Plan { fetch, fetch_hour: 1, ..Plan::default() };
        assert!(plan(Fetch::AfterCheck).wants_fetch(found, found));
        assert!(!plan(Fetch::ByHand).wants_fetch(found, found + 9 * DAY));
        assert!(!plan(Fetch::AtHour).wants_fetch(found, found + HOUR));
        assert!(plan(Fetch::AtHour).wants_fetch(found, at(2027, 1, 4, 1)));
    }

    #[test]
    fn a_plan_survives_and_damage_is_ignored() {
        let plan = Plan {
            on: false, every: Every::Month, weekday: 2, hour: 0, fetch: Fetch::AtHour, fetch_hour: 23, changed: 7,
        };
        assert_eq!(Plan::from_value(&plan.as_value()), plan);
        assert_eq!(Plan::from_value(&json!({"hour": 24, "weekday": "x", "every": 3})), Plan::default());
        assert_eq!(Plan::from_value(&Value::Null), Plan::default());
    }

    #[test]
    fn plans_are_told_in_words() {
        assert_eq!(Plan::default().name(), "UPDATES: SUNDAYS, 3:00 AM");
        assert_eq!(hour_name(0), "12:00 AM");
        assert_eq!(hour_name(12), "12:00 PM");
        let text = Plan::default().about(at(2026, 12, 27, 3) + 300, at(2026, 12, 31, 20));
        assert!(text.starts_with("Last check: Sunday, December 27, 3:05 AM\nNext check: Sunday, January 3, 3:00 AM"), "{text}");
    }
}
