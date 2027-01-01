//! What is known about a place: when it is open, and how to reach it.

use super::pbf::Tags;

/// Between the facts in a map's text.
const PART: char = '\u{1f}';

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    pub address: String,
    /// As OpenStreetMap writes opening hours.
    pub hours: String,
    pub phone: String,
    pub website: String,
    /// What it offers: a kitchen, plugs, whether it costs something.
    pub more: String,
}

/// A weekday from 0 for Monday, and the minutes since midnight.
pub type Moment = (u32, u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Until this moment, or always.
    Open(Option<Moment>),
    /// Until this moment, or for good.
    Closed(Option<Moment>),
}

impl Facts {
    pub fn from(tags: &Tags) -> Self {
        let first = |keys: &[&str]| keys.iter().find_map(|key| tags.get(key)).unwrap_or("").trim().to_string();
        let street = [tags.get("addr:street"), tags.get("addr:housenumber")];
        let street = street.into_iter().flatten().collect::<Vec<_>>().join(" ");
        let town = first(&["addr:city"]);
        let mut more = Vec::new();
        if let Some(kitchen) = tags.get("cuisine") {
            more.push(kitchen.replace(';', ", ").replace('_', " "));
        }
        match tags.get("fee") {
            Some("no") => more.push("free".to_string()),
            Some("yes") => more.push("costs something".to_string()),
            _ => {}
        }
        if let Some(count) = tags.get("capacity").filter(|count| count.parse::<u32>().is_ok()) {
            more.push(format!("{count} places"));
        }
        let plugs: Vec<_> = tags
            .iter()
            .filter(|(key, value)| key.strip_prefix("socket:").is_some_and(|plug| !plug.contains(':')) && *value != "no")
            .map(|(key, _)| match &key[7..] {
                "type2" | "type2_cable" => "Type 2",
                "type2_combo" => "CCS",
                "type1" => "Type 1",
                "type1_combo" => "CCS 1",
                "chademo" => "CHAdeMO",
                "nacs" | "tesla_supercharger" | "tesla_destination" => "Tesla",
                _ => "other plugs",
            })
            .collect();
        for (place, plug) in plugs.iter().enumerate() {
            if !plugs[..place].contains(plug) {
                more.push(plug.to_string());
            }
        }
        if tags.is("wheelchair", "yes") {
            more.push("wheelchair access".to_string());
        }
        let phone = first(&["phone", "contact:phone", "contact:mobile"]);
        Self {
            address: [street, town].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(", "),
            hours: first(&["opening_hours"]),
            phone: phone.split(';').next().unwrap_or("").trim().to_string(),
            website: first(&["website", "contact:website", "url"]),
            more: more.join(", "),
        }
    }

    pub fn text(&self) -> String {
        let parts = [&self.address, &self.hours, &self.phone, &self.website, &self.more];
        if parts.iter().all(|part| part.is_empty()) {
            return String::new();
        }
        parts.map(|part| part.replace(PART, " ")).join(&PART.to_string())
    }

    pub fn read(text: &str) -> Self {
        let mut parts = text.split(PART).map(str::to_string);
        let mut next = || parts.next().unwrap_or_default();
        Self { address: next(), hours: next(), phone: next(), website: next(), more: next() }
    }
}

const DAYS: [&str; 7] = ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"];
const DAY: u32 = 24 * 60;

/// "Mo-Fr,Su": one bit for each day. Holidays are nobody's weekday.
fn days_in(text: &str) -> Option<u8> {
    let day = |name: &str| DAYS.iter().position(|day| *day == name);
    let mut days = 0u8;
    for part in text.split(',') {
        match part.trim().split_once('-') {
            Some((from, to)) => {
                let (from, to) = (day(from.trim())?, day(to.trim())?);
                let mut at = from;
                loop {
                    days |= 1 << at;
                    if at == to {
                        break;
                    }
                    at = (at + 1) % 7;
                }
            }
            None if matches!(part.trim(), "PH" | "SH") => {}
            None => days |= 1 << day(part.trim())?,
        }
    }
    Some(days)
}

/// "08:00-12:00,13:00-18:00" in minutes. What goes on after midnight ends after 24:00.
fn times_in(text: &str) -> Option<Vec<(u32, u32)>> {
    let minutes = |text: &str| {
        let (hour, minute) = text.trim().split_once(':')?;
        let (hour, minute): (u32, u32) = (hour.parse().ok()?, minute.parse().ok()?);
        (hour <= 48 && minute < 60).then_some(hour * 60 + minute)
    };
    text.split(',')
        .map(|span| {
            let (from, to) = span.trim().trim_end_matches('+').split_once('-')?;
            let (from, to) = (minutes(from)?, minutes(to)?);
            Some((from, if to <= from { to + DAY } else { to }))
        })
        .collect()
}

/// When it is open in a week. Nothing if the text says more than weekdays and times: a wrong answer
/// costs somebody a way for nothing.
fn week(text: &str) -> Option<[Vec<(u32, u32)>; 7]> {
    let mut week: [Vec<(u32, u32)>; 7] = Default::default();
    if text.trim() == "24/7" {
        return Some(week.map(|_| vec![(0, DAY)]));
    }
    for rule in text.split(';').map(str::trim).filter(|rule| !rule.is_empty()) {
        let digits = rule.find(|letter: char| letter.is_ascii_digit());
        let (days, times) = match digits {
            Some(place) => (rule[..place].trim().trim_end_matches(':'), times_in(&rule[place..])?),
            None => {
                let days = rule.strip_suffix("off").or_else(|| rule.strip_suffix("closed"))?;
                (days.trim(), Vec::new())
            }
        };
        let days = if days.is_empty() { 0x7f } else { days_in(days)? };
        for (day, known) in week.iter_mut().enumerate().filter(|(day, _)| days & 1 << day != 0) {
            let _ = day;
            known.clone_from(&times);
        }
    }
    Some(week)
}

/// Whether it is open at a moment, if the hours can be understood.
pub fn state(hours: &str, (day, minute): Moment) -> Option<State> {
    if hours.trim().is_empty() {
        return None;
    }
    let week = week(hours)?;
    // All spans of two weeks, seen from Monday's midnight; the last one of Sunday reaches into Monday.
    let mut spans: Vec<(u32, u32)> = (0..3u32)
        .flat_map(|turn| (0..7u32).map(move |day| (turn, day)))
        .flat_map(|(turn, day)| {
            let begins = (turn * 7 + day) * DAY;
            week[day as usize].iter().map(move |(from, to)| (begins + from, begins + to)).collect::<Vec<_>>()
        })
        .collect();
    spans.sort_unstable();
    let mut joined: Vec<(u32, u32)> = Vec::new();
    for (from, to) in spans {
        match joined.last_mut().filter(|last| last.1 >= from) {
            Some(last) => last.1 = last.1.max(to),
            None => joined.push((from, to)),
        }
    }
    let now = (7 + day % 7) * DAY + minute;
    let moment = |at: u32| (at / DAY % 7, at % DAY);
    if let Some((_, to)) = joined.iter().find(|(from, to)| (*from..*to).contains(&now)) {
        return Some(State::Open((to - now < 6 * DAY).then(|| moment(*to))));
    }
    Some(State::Closed(joined.iter().find(|(from, _)| *from > now).map(|(from, _)| moment(*from))))
}

/// "Open until 6:00 PM". `clock` writes a time.
pub fn say(hours: &str, now: Moment, clock: impl Fn(u32, u32) -> String) -> Option<String> {
    let days = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
    let when = |(day, minute): Moment| {
        let time = clock(minute / 60, minute % 60);
        if day == now.0 { time } else { format!("{} {time}", days[day as usize]) }
    };
    Some(match state(hours, now)? {
        State::Open(None) => "Always open".to_string(),
        State::Open(Some((day, minute))) => {
            // Until two in the morning is still this evening.
            let time = clock(minute / 60, minute % 60);
            let soon = (day * DAY + minute + 7 * DAY - now.0 * DAY - now.1) % (7 * DAY) < DAY;
            format!("Open until {}", if soon { time } else { when((day, minute)) })
        }
        State::Closed(None) => "Closed".to_string(),
        State::Closed(Some(next)) => format!("Closed, opens {}", when(next)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: fn(u32, u32) -> String = |hour, minute| format!("{hour:02}:{minute:02}");

    #[test]
    fn opening_hours_are_understood_or_left_alone() {
        let shop = "Mo-Fr 08:00-12:00,13:00-18:00; Sa 09:00-14:00; Su,PH off";
        let said = |hours: &str, day: u32, hour: u32, minute: u32| say(hours, (day, hour * 60 + minute), AT);
        for (day, hour, minute, wanted) in [
            (0, 9, 0, "Open until 12:00"),
            (0, 12, 30, "Closed, opens 13:00"),
            (4, 19, 0, "Closed, opens Saturday 09:00"),
            (5, 15, 0, "Closed, opens Monday 08:00"),
            (6, 9, 0, "Closed, opens Monday 08:00"),
        ] {
            assert_eq!(said(shop, day, hour, minute).unwrap(), wanted);
        }
        // A later rule replaces an earlier one for its days, and nights go on after midnight.
        let bar = "18:00-01:00; Fr-Sa 18:00-03:00";
        assert_eq!(said(bar, 4, 23, 0).unwrap(), "Open until 03:00");
        assert_eq!(said(bar, 6, 2, 0).unwrap(), "Open until 03:00");
        assert_eq!(said(bar, 0, 0, 30).unwrap(), "Open until 01:00");
        assert_eq!(said(bar, 0, 2, 0).unwrap(), "Closed, opens 18:00");
        assert_eq!(said("24/7", 3, 3, 3).unwrap(), "Always open");
        for strange in ["Mo[1] 09:00-10:00", "sunrise-sunset", "Apr-Oct 09:00-17:00", "by appointment", ""] {
            assert_eq!(said(strange, 0, 9, 0), None, "{strange}");
        }
    }

    #[test]
    fn facts_come_back_from_their_text() {
        let facts = Facts { hours: "24/7".to_string(), website: "https://x.org".to_string(), ..Facts::default() };
        assert_eq!(Facts::read(&facts.text()), facts);
        assert_eq!(Facts::default().text(), "");
        assert_eq!(Facts::read(""), Facts::default());
    }
}
