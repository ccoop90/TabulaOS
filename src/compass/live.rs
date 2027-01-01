//! What only a connection knows: traffic on a way, and public transport.

use super::draw::{Ink, Line};
use super::guide;
use super::region::{Bounds, Spot};
use super::route::{Delays, Route};
use crate::list::{count, Row, Style};
use serde_json::Value;
use std::sync::Arc;

/// Where a way is slow, in metres from its beginning.
#[derive(Clone, Debug, PartialEq)]
pub struct Slow {
    pub from: f64,
    pub to: f64,
    pub delay: f64,
    /// 1 is slow, 2 stands, 3 is closed.
    pub level: u8,
    pub why: String,
}

/// How a way is at the moment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Traffic {
    pub seconds: f64,
    pub delay: f64,
    pub slow: Vec<Slow>,
}

impl Traffic {
    pub fn read(event: &Value) -> Option<Self> {
        let slow = |value: &Value| {
            Some(Slow {
                from: value["from"].as_f64()?,
                to: value["to"].as_f64()?,
                delay: value["delay"].as_f64().unwrap_or(0.0),
                level: value["level"].as_u64().unwrap_or(1).clamp(1, 3) as u8,
                why: value["why"].as_str().unwrap_or_default().to_string(),
            })
        };
        Some(Self {
            seconds: event["seconds"].as_f64()?,
            delay: event["delay"].as_f64().unwrap_or(0.0),
            slow: event["sections"].as_array().into_iter().flatten().filter_map(slow).collect(),
        })
    }

    pub fn closed(&self) -> bool {
        self.slow.iter().any(|slow| slow.level == 3)
    }

    /// The slow parts as lines on the map. `done` is where on the route the traffic was asked from.
    pub fn lines(&self, route: &Route, done: f64) -> Vec<Line> {
        let line = |slow: &Slow| Line {
            spots: Arc::new(route.part(done + slow.from, done + slow.to)),
            ink: Ink::Slow(slow.level),
        };
        self.slow.iter().map(line).filter(|line| line.spots.len() > 1).collect()
    }

    /// Notes how slow the roads of a route are, for the next search.
    pub fn note(&self, route: &Route, done: f64, delays: &mut Delays) {
        for slow in &self.slow {
            let (from, to) = (done + slow.from, done + slow.to);
            let usual = route.seconds_at(to) - route.seconds_at(from);
            let factor = if slow.level == 3 { 1000.0 } else { 1.0 + slow.delay / usual.max(5.0) };
            let ends = route.roads.iter().skip(1).map(|(at, _)| *at).chain([route.length()]);
            for ((at, road), end) in route.roads.iter().zip(ends) {
                // A road that is only touched is not slow.
                let same = end.min(to) - at.max(from);
                if same > (end - at) * 0.5 || same > 200.0 || slow.level == 3 && same > 15.0 {
                    let known = delays.entry(*road).or_insert(1.0);
                    *known = known.max(factor as f32);
                }
            }
        }
    }

    pub fn say(&self) -> String {
        let minutes = (self.delay / 60.0).round() as u32;
        match (self.closed(), minutes) {
            (true, _) => "a road is closed".to_string(),
            (_, 0) => "no delays".to_string(),
            (_, minutes) => format!("{minutes} min of traffic"),
        }
    }
}

/// A part of a journey: on foot, or on one vehicle.
#[derive(Clone, Debug, PartialEq)]
pub struct Leg {
    pub mode: String,
    pub line: String,
    pub towards: String,
    pub from: (String, Spot),
    pub to: (String, Spot),
    pub track: String,
    pub start: i64,
    pub end: i64,
    pub late: i64,
    pub live: bool,
    pub cancelled: bool,
    pub metres: f64,
    pub stops: usize,
    pub colour: Option<u32>,
    pub notes: Vec<String>,
    pub spots: Arc<Vec<Spot>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Journey {
    pub start: i64,
    pub end: i64,
    pub changes: usize,
    pub legs: Vec<Leg>,
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_string()
}

impl Leg {
    fn read(value: &Value) -> Option<Self> {
        let place = |value: &Value| {
            let spot = Spot::from_degrees(value["lat"].as_f64()?, value["lon"].as_f64()?);
            Some((text(&value["name"]), spot))
        };
        let spot = |point: &Value| Some(Spot::from_degrees(point[0].as_f64()?, point[1].as_f64()?));
        Some(Self {
            mode: text(&value["mode"]),
            line: text(&value["line"]),
            towards: text(&value["towards"]),
            from: place(&value["from"])?,
            to: place(&value["to"])?,
            track: text(&value["from"]["track"]),
            start: value["start"].as_f64()? as i64,
            end: value["end"].as_f64()? as i64,
            late: value["late"].as_i64().unwrap_or(0),
            live: value["live"] == true,
            cancelled: value["cancelled"] == true,
            metres: value["metres"].as_f64().unwrap_or(0.0),
            stops: value["stops"].as_u64().unwrap_or(0) as usize,
            colour: value["colour"].as_str().and_then(|colour| u32::from_str_radix(colour, 16).ok()),
            notes: value["notes"].as_array().into_iter().flatten().map(text).filter(|note| !note.is_empty()).collect(),
            spots: Arc::new(value["points"].as_array().into_iter().flatten().filter_map(spot).collect()),
        })
    }

    fn walks(&self) -> bool {
        self.mode == "WALK"
    }

    fn name(&self) -> String {
        let kind = vehicle(&self.mode);
        if self.line.is_empty() { kind.to_string() } else { format!("{kind} {}", self.line) }
    }
}

/// What a vehicle is called.
pub fn vehicle(mode: &str) -> &'static str {
    match mode {
        "WALK" => "Walk",
        "BUS" | "COACH" => "Bus",
        "TRAM" => "Tram",
        "SUBWAY" | "METRO" => "Metro",
        "FERRY" => "Ferry",
        "AIRPLANE" => "Flight",
        "FUNICULAR" | "AERIAL_LIFT" | "AREAL_LIFT" | "CABLE_CAR" => "Lift",
        "BIKE" => "Cycle",
        "CAR" => "Drive",
        mode if mode.contains("RAIL") || matches!(mode, "SUBURBAN" | "LONG_DISTANCE") => "Train",
        _ => "Ride",
    }
}

/// "on time", "4 min late", or nothing if nobody knows.
pub fn punctual(late: i64, live: bool, cancelled: bool) -> &'static str {
    match (cancelled, live, late) {
        (true, ..) => "cancelled",
        (_, false, _) => "",
        (_, _, 1..) => "late",
        _ => "on time",
    }
}

fn delay(late: i64, live: bool, cancelled: bool) -> String {
    match punctual(late, live, cancelled) {
        "late" => format!("{late} min late"),
        other => other.to_string(),
    }
}

fn with_dots(parts: &[String]) -> String {
    parts.iter().filter(|part| !part.is_empty()).cloned().collect::<Vec<_>>().join("  ·  ")
}

impl Journey {
    pub fn read(value: &Value) -> Option<Self> {
        Some(Self {
            start: value["start"].as_f64()? as i64,
            end: value["end"].as_f64()? as i64,
            changes: value["changes"].as_u64().unwrap_or(0) as usize,
            legs: value["legs"].as_array()?.iter().map(Leg::read).collect::<Option<Vec<_>>>()?,
        })
    }

    pub fn cancelled(&self) -> bool {
        self.legs.iter().any(|leg| leg.cancelled)
    }

    /// "Walk 5 min › Bus 8 › Train RE 5".
    pub fn short(&self) -> String {
        let leg = |leg: &Leg| match leg.walks() {
            true => format!("Walk {} min", ((leg.end - leg.start) as f64 / 60.0).round().max(1.0)),
            false => leg.name(),
        };
        // A change on the same platform is no walk.
        let legs = self.legs.iter().filter(|leg| !leg.walks() || leg.end - leg.start >= 90);
        legs.map(leg).collect::<Vec<_>>().join(" › ")
    }

    pub fn row(&self, clock: impl Fn(i64) -> String) -> Row {
        let time = guide::duration((self.end - self.start) as f64);
        let changes = match self.changes {
            0 => String::new(),
            changes => count(changes, "change"),
        };
        Row {
            title: format!("{} – {}  ·  {time}", clock(self.start), clock(self.end)),
            detail: if self.cancelled() { format!("Cancelled  ·  {}", self.short()) } else { self.short() },
            side: changes,
            style: Style::Plain,
        }
    }

    /// Each leg as a row, and the arrival.
    pub fn rows(&self, goal: &str, metric: bool, clock: impl Fn(i64) -> String) -> Vec<Row> {
        let mut rows = Vec::new();
        for leg in &self.legs {
            let to = if leg.to.0.is_empty() { goal } else { leg.to.0.as_str() };
            if leg.walks() {
                let detail = with_dots(&[guide::duration((leg.end - leg.start) as f64), guide::distance(leg.metres, metric)]);
                rows.push(Row { title: format!("Walk to {to}"), detail, side: clock(leg.start), style: Style::Plain });
                continue;
            }
            let track = if leg.track.is_empty() { String::new() } else { format!("platform {}", leg.track) };
            rows.push(Row {
                title: if leg.towards.is_empty() { leg.name() } else { format!("{} to {}", leg.name(), leg.towards) },
                detail: with_dots(&[delay(leg.late, leg.live, leg.cancelled), track, leg.from.0.clone()]),
                side: clock(leg.start),
                style: Style::Marked,
            });
            rows.push(Row {
                title: format!("Get off at {to}"),
                detail: with_dots(&[count(leg.stops, "stop"), leg.notes.first().cloned().unwrap_or_default()]),
                side: clock(leg.end),
                style: Style::Plain,
            });
        }
        rows
    }

    pub fn lines(&self) -> Vec<Line> {
        let line = |leg: &Leg| {
            let spots = if leg.spots.len() > 1 { leg.spots.clone() } else { Arc::new(vec![leg.from.1, leg.to.1]) };
            // A black line on a dark map helps nobody.
            let seen = leg.colour.filter(|colour| (colour >> 16 & 255) + (colour >> 8 & 255) + (colour & 255) > 200);
            Line { spots, ink: if leg.walks() { Ink::Walk } else { seen.map_or(Ink::Route, Ink::Own) } }
        };
        self.legs.iter().map(line).collect()
    }

    pub fn bounds(&self) -> Bounds {
        let mut bounds = Bounds::NOTHING;
        for leg in &self.legs {
            leg.spots.iter().chain([&leg.from.1, &leg.to.1]).for_each(|spot| bounds.add(*spot));
        }
        bounds
    }
}

/// What leaves a station next.
pub fn board_row(value: &Value, clock: impl Fn(i64) -> String) -> Option<Row> {
    let at = value["at"].as_f64()? as i64;
    let (line, towards) = (text(&value["line"]), text(&value["towards"]));
    let track = match text(&value["track"]) {
        track if track.is_empty() => track,
        track => format!("platform {track}"),
    };
    let cancelled = value["cancelled"] == true;
    let late = delay(value["late"].as_i64().unwrap_or(0), value["live"] == true, cancelled);
    Some(Row {
        title: format!("{} {line}  {towards}", vehicle(value["mode"].as_str().unwrap_or_default())),
        detail: with_dots(&[track, late, text(&value["stop"])]),
        side: clock(at),
        style: if cancelled { Style::Plain } else { Style::Marked },
    })
}

#[cfg(test)]
mod tests {
    use super::super::route::tests::{made, route, spot, town};
    use super::super::route::Mode;
    use super::*;
    use serde_json::json;

    #[test]
    fn traffic_lies_on_the_route_and_is_remembered() {
        let map = made("traffic", &mut town());
        let way = route(&map.0, spot(0.0, 0.1), spot(0.0, 2.9), Mode::Car, None).unwrap();
        let traffic = Traffic::read(&json!({"seconds": 400, "delay": 130, "sections": [
            {"from": 100, "to": 180, "delay": 130, "level": 2, "why": "JAM"}, {"from": 240, "to": 275, "level": 3}]}))
        .unwrap();
        assert_eq!(traffic.say(), "a road is closed");
        let lines = traffic.lines(&way, 0.0);
        assert_eq!(lines.iter().map(|line| line.ink).collect::<Vec<_>>(), [Ink::Slow(2), Ink::Slow(3)]);
        assert!((lines[0].spots[0].distance(spot(0.0, 1.1))) < 2.0);
        let mut delays = Delays::new();
        traffic.note(&way, 0.0, &mut delays);
        // The middle block is slow, the last one closed, and the first is as always.
        assert_eq!(delays.len(), 2);
        assert!(delays.values().any(|factor| *factor == 1000.0) && delays.values().any(|factor| *factor > 5.0 && *factor < 50.0));
    }

    #[test]
    fn a_journey_is_told_in_rows() {
        let place = |name: &str, lat: f64, track: &str| json!({"name": name, "lat": lat, "lon": 5.0, "track": track});
        let leg = |mode: &str, line: &str, from: Value, to: Value, start: i64, end: i64| {
            json!({"mode": mode, "line": line, "towards": "Harbour", "from": from, "to": to, "start": start, "end": end,
                   "late": 3, "live": true, "metres": 300, "stops": 4, "colour": "0055aa", "notes": ["Lift broken"], "points": []})
        };
        let journey = Journey::read(&json!({"start": 0, "end": 1800, "changes": 0, "legs": [
            leg("WALK", "", place("", 52.0, ""), place("Square", 52.001, "2"), 0, 300),
            leg("TRAM", "4", place("Square", 52.001, "2"), place("Museum", 52.01, ""), 360, 1500),
            leg("WALK", "", place("Museum", 52.01, ""), place("", 52.011, ""), 1500, 1800)]}))
        .unwrap();
        let clock = |at: i64| format!("{}", at / 60);
        assert_eq!(journey.short(), "Walk 5 min › Tram 4 › Walk 5 min");
        assert_eq!(journey.row(clock).title, "0 – 30  ·  30 min");
        let rows = journey.rows("Home", true, clock);
        assert_eq!(
            rows.iter().map(|row| row.title.as_str()).collect::<Vec<_>>(),
            ["Walk to Square", "Tram 4 to Harbour", "Get off at Museum", "Walk to Home"]
        );
        assert_eq!(rows[1].detail, "3 min late  ·  platform 2  ·  Square");
        assert_eq!(rows[2].detail, "4 stops  ·  Lift broken");
        assert_eq!(journey.lines()[1].ink, Ink::Own(0x0055aa));
        assert!(Journey::read(&json!({"start": 1})).is_none());
    }
}
