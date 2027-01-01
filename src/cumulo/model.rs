//! A forecast as `scripts/cumulo-service.py` sends it, and how it is told.

use serde_json::Value;

const HOUR: i64 = 3600;
const DAY: i64 = 86_400;

/// The sky as it is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sky {
    #[default]
    Clear,
    Partly,
    Cloudy,
    Fog,
    Drizzle,
    Rain,
    Ice,
    Snow,
    Thunder,
}

/// The sky and its name, from the code of the World Meteorological Organization.
pub fn sky_of(code: u64) -> (Sky, &'static str) {
    match code {
        0 => (Sky::Clear, "Clear"),
        1 => (Sky::Partly, "Mostly clear"),
        2 => (Sky::Partly, "Partly cloudy"),
        3 => (Sky::Cloudy, "Cloudy"),
        45 | 48 => (Sky::Fog, "Fog"),
        51 | 53 | 55 => (Sky::Drizzle, "Drizzle"),
        56 | 57 => (Sky::Ice, "Freezing drizzle"),
        61 => (Sky::Drizzle, "Light rain"),
        63 => (Sky::Rain, "Rain"),
        65 => (Sky::Rain, "Heavy rain"),
        66 | 67 => (Sky::Ice, "Freezing rain"),
        71 => (Sky::Snow, "Light snow"),
        73 => (Sky::Snow, "Snow"),
        75 => (Sky::Snow, "Heavy snow"),
        77 => (Sky::Snow, "Snow grains"),
        80 | 81 => (Sky::Rain, "Showers"),
        82 => (Sky::Rain, "Heavy showers"),
        85 | 86 => (Sky::Snow, "Snow showers"),
        95 => (Sky::Thunder, "Thunderstorm"),
        96 | 99 => (Sky::Thunder, "Thunderstorm, hail"),
        _ => (Sky::Cloudy, "Unknown"),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Hour {
    /// Seconds as the clocks of the place show them.
    pub time: i64,
    pub temperature: f64,
    pub feels: f64,
    pub chance: f64,
    pub rain: f64,
    pub code: u64,
    pub day: bool,
    pub wind: f64,
    pub humidity: f64,
    pub dew: Option<f64>,
    pub uv: Option<f64>,
    pub visibility: Option<f64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Day {
    pub time: i64,
    pub code: u64,
    pub high: f64,
    pub low: f64,
    pub rise: Option<i64>,
    pub set: Option<i64>,
    pub uv: Option<f64>,
    pub rain: f64,
    pub snow: f64,
    pub chance: f64,
    pub wind: f64,
    pub gusts: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Now {
    pub temperature: f64,
    pub feels: f64,
    pub humidity: f64,
    pub code: u64,
    pub day: bool,
    pub pressure: f64,
    pub wind: f64,
    pub gusts: f64,
    pub direction: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Warning {
    pub id: String,
    pub title: String,
    pub severity: String,
    pub from: Option<i64>,
    pub until: Option<i64>,
    pub area: String,
    pub text: String,
    pub advice: String,
}

impl Warning {
    /// Whether it is worth a notification.
    pub fn is_grave(&self) -> bool {
        matches!(self.severity.as_str(), "Extreme" | "Severe")
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Air {
    pub us: Option<f64>,
    pub europe: Option<f64>,
    pub fine: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Weather {
    /// When it was measured, in seconds since 1970.
    pub measured: i64,
    /// How far the clocks of the place are from UTC.
    pub offset: i64,
    pub now: Now,
    pub hours: Vec<Hour>,
    pub days: Vec<Day>,
    pub air: Option<Air>,
    /// `None` where nobody warns, or the service did not answer.
    pub warnings: Option<Vec<Warning>>,
    pub missing: Vec<String>,
}

impl Weather {
    pub fn from_value(value: &Value) -> Option<Self> {
        let number = |value: &Value, name: &str| value[name].as_f64().unwrap_or(0.0);
        let code = |value: &Value| value["code"].as_u64().unwrap_or(u64::MAX);
        let text = |value: &Value, name: &str| value[name].as_str().unwrap_or_default().to_string();
        let now = &value["now"];
        let hours = value["hours"].as_array()?.iter().filter_map(|hour| {
            Some(Hour {
                time: hour["time"].as_i64()?,
                temperature: hour["temperature"].as_f64()?,
                feels: hour["feels"].as_f64().unwrap_or(number(hour, "temperature")),
                chance: number(hour, "chance"),
                rain: number(hour, "rain"),
                code: code(hour),
                day: hour["day"] != 0,
                wind: number(hour, "wind"),
                humidity: number(hour, "humidity"),
                dew: hour["dew"].as_f64(),
                uv: hour["uv"].as_f64(),
                visibility: hour["visibility"].as_f64(),
            })
        });
        let days = value["days"].as_array()?.iter().filter_map(|day| {
            Some(Day {
                time: day["time"].as_i64()?,
                code: code(day),
                high: day["high"].as_f64()?,
                low: day["low"].as_f64()?,
                rise: day["rise"].as_i64(),
                set: day["set"].as_i64(),
                uv: day["uv"].as_f64(),
                rain: number(day, "rain"),
                snow: number(day, "snow"),
                chance: number(day, "chance"),
                wind: number(day, "wind"),
                gusts: number(day, "gusts"),
            })
        });
        let warning = |one: &Value| Warning {
            id: text(one, "id"),
            title: text(one, "title"),
            severity: text(one, "severity"),
            from: one["from"].as_i64(),
            until: one["until"].as_i64(),
            area: text(one, "area"),
            text: text(one, "text"),
            advice: text(one, "advice"),
        };
        let air = &value["air"];
        let weather = Self {
            measured: value["measured"].as_i64()?,
            offset: value["offset"].as_i64()?,
            now: Now {
                temperature: now["temperature"].as_f64()?,
                feels: now["feels"].as_f64().unwrap_or(number(now, "temperature")),
                humidity: number(now, "humidity"),
                code: code(now),
                day: now["day"] != 0,
                pressure: number(now, "pressure"),
                wind: number(now, "wind"),
                gusts: number(now, "gusts"),
                direction: number(now, "direction"),
            },
            hours: hours.collect(),
            days: days.collect(),
            air: air.is_object().then(|| Air {
                us: air["us"].as_f64(),
                europe: air["europe"].as_f64(),
                fine: air["fine"].as_f64(),
            }),
            warnings: value["warnings"].as_array().map(|all| all.iter().map(warning).collect()),
            missing: value["missing"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect(),
        };
        (!weather.hours.is_empty() && !weather.days.is_empty()).then_some(weather)
    }

    /// What the clocks of the place show, for a time since 1970.
    pub fn local(&self, now: i64) -> i64 {
        now + self.offset
    }

    /// The days from today on. What was fetched yesterday begins with a day that is over.
    pub fn days_from(&self, now: i64) -> &[Day] {
        let today = self.local(now).div_euclid(DAY);
        let gone = self.days.iter().take_while(|day| day.time.div_euclid(DAY) < today).count();
        &self.days[gone..]
    }

    /// Twenty-five hours: from now on, or a whole day until its midnight.
    pub fn hours_of(&self, now: i64, day: Option<i64>) -> &[Hour] {
        let start = day.unwrap_or_else(|| self.local(now).div_euclid(HOUR) * HOUR);
        let from = self.hours.iter().take_while(|hour| hour.time < start).count();
        let length = self.hours[from..].iter().take_while(|hour| hour.time <= start + DAY).count();
        &self.hours[from..from + length]
    }

    /// The weather now: as it was measured, or as it was foreseen if that was a while ago.
    pub fn at(&self, now: i64) -> Now {
        if now - self.measured < 2 * HOUR {
            return self.now;
        }
        let Some(hour) = self.hours_of(now, None).first() else { return self.now };
        Now {
            temperature: hour.temperature,
            feels: hour.feels,
            humidity: hour.humidity,
            code: hour.code,
            day: hour.day,
            wind: hour.wind,
            ..self.now
        }
    }

    /// Whether even its last hour is over.
    pub fn is_over(&self, now: i64) -> bool {
        self.hours_of(now, None).is_empty() || self.days_from(now).is_empty()
    }

    /// The next change that one would like to know of, such as rain that begins.
    pub fn outlook(&self, now: i64) -> Option<String> {
        let hours = self.hours_of(now, None);
        let falls = |code: u64| (51..=99).contains(&code);
        let thing = |code: u64| match sky_of(code).0 {
            Sky::Snow => "Snow",
            Sky::Thunder => "Thunderstorms",
            Sky::Ice => "Freezing rain",
            _ => "Rain",
        };
        let code = self.at(now).code;
        if falls(code) {
            return Some(match hours.iter().skip(1).find(|hour| !falls(hour.code)) {
                Some(end) => format!("{} until {}", thing(code), hour_name(end.time)),
                None => format!("{} for the next day", thing(code)),
            });
        }
        let start = hours.iter().take(18).skip(1).find(|hour| falls(hour.code) && hour.rain >= 0.1 && hour.chance >= 30.0)?;
        Some(format!("{} from {}", thing(start.code), hour_name(start.time)))
    }
}

/// How numbers are written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Units {
    #[default]
    Metric,
    Imperial,
}

impl Units {
    pub fn degrees(self, celsius: f64) -> f64 {
        if self == Self::Imperial { celsius * 1.8 + 32.0 } else { celsius }
    }

    /// "-0°" is no temperature.
    pub fn temperature(self, celsius: f64) -> String {
        format!("{}°", self.degrees(celsius).round() as i64)
    }

    pub fn speed(self, kilometres: f64) -> String {
        match self {
            Self::Metric => format!("{kilometres:.0} km/h"),
            Self::Imperial => format!("{:.0} mph", kilometres / 1.609_344),
        }
    }

    pub fn depth(self, millimetres: f64) -> String {
        match self {
            Self::Metric if millimetres < 10.0 => format!("{millimetres:.1} mm"),
            Self::Metric => format!("{millimetres:.0} mm"),
            Self::Imperial => format!("{:.2} in", millimetres / 25.4),
        }
    }

    pub fn snow(self, centimetres: f64) -> String {
        match self {
            Self::Metric => format!("{centimetres:.0} cm"),
            Self::Imperial => format!("{:.1} in", centimetres / 2.54),
        }
    }

    pub fn distance(self, metres: f64) -> String {
        match self {
            Self::Metric if metres < 10_000.0 => format!("{:.1} km", metres / 1000.0),
            Self::Metric => format!("{:.0} km", metres / 1000.0),
            Self::Imperial if metres < 16_000.0 => format!("{:.1} mi", metres / 1609.344),
            Self::Imperial => format!("{:.0} mi", metres / 1609.344),
        }
    }

    pub fn pressure(self, hectopascals: f64) -> String {
        match self {
            Self::Metric => format!("{hectopascals:.0} hPa"),
            Self::Imperial => format!("{:.2} inHg", hectopascals * 0.029_53),
        }
    }
}

pub fn hour_name(time: i64) -> String {
    match time.div_euclid(HOUR).rem_euclid(24) {
        0 => "12 AM".to_string(),
        12 => "12 PM".to_string(),
        hour if hour < 12 => format!("{hour} AM"),
        hour => format!("{} PM", hour - 12),
    }
}

pub fn clock(time: i64) -> String {
    let minutes = time.div_euclid(60).rem_euclid(1440);
    crate::format_clock_time((minutes / 60) as u32, (minutes % 60) as u32)
}

/// Days since the one on which makepad_civil_time begins.
pub fn civil_day(time: i64) -> makepad_civil_time::Day {
    let start = i64::from(makepad_civil_time::from_ymd(1970, 1, 1));
    (start + time.div_euclid(DAY)) as makepad_civil_time::Day
}

pub fn side_of(degrees: f64) -> &'static str {
    const SIDES: [&str; 8] = ["north", "northeast", "east", "southeast", "south", "southwest", "west", "northwest"];
    SIDES[((degrees.rem_euclid(360.0) / 45.0).round() as usize) % 8]
}

pub fn uv_name(index: f64) -> &'static str {
    match index.round() as i64 {
        ..=2 => "low",
        3..=5 => "moderate",
        6..=7 => "high",
        8..=10 => "very high",
        _ => "extreme",
    }
}

/// The quality of the air, in the scale of the country.
pub fn air_name(air: Air, units: Units) -> Option<String> {
    if let Some(index) = air.us.filter(|_| units == Units::Imperial || air.europe.is_none()) {
        let name = match index.round() as i64 {
            ..=50 => "good",
            51..=100 => "moderate",
            101..=150 => "unhealthy for sensitive people",
            151..=200 => "unhealthy",
            201..=300 => "very unhealthy",
            _ => "hazardous",
        };
        return Some(format!("{index:.0}, {name}"));
    }
    let index = air.europe?;
    let name = match index.round() as i64 {
        ..=20 => "good",
        21..=40 => "fair",
        41..=60 => "moderate",
        61..=80 => "poor",
        81..=100 => "very poor",
        _ => "extremely poor",
    };
    Some(format!("{index:.0}, {name}"))
}

/// Warnings are sent with a fixed width. Only the ends of their paragraphs are meant.
pub fn unfolded(text: &str) -> String {
    let mut told = String::new();
    for line in text.lines().map(str::trim) {
        if line.is_empty() {
            if !told.is_empty() && !told.ends_with("\n\n") {
                told.push_str("\n\n");
            }
            continue;
        }
        if !told.is_empty() && !told.ends_with('\n') {
            told.push(if line.starts_with('*') { '\n' } else { ' ' });
        }
        told.push_str(line);
    }
    told.trim_end().to_string()
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use serde_json::json;

    /// A Friday that begins at midnight, two hours east of Greenwich.
    pub const FRIDAY: i64 = 1_798_761_600;

    /// Three days; it rains from 15:00 to 18:00 on the first, and snows on the second.
    pub fn sample() -> Value {
        let hours: Vec<_> = (0..72).map(|hour| {
            let wet = (15..18).contains(&hour);
            json!({"time": FRIDAY + hour * HOUR, "temperature": hour as f64 / 2.0 - 5.0, "feels": -7.0, "chance": if wet { 80 } else { 5 },
                "rain": if wet { 1.5 } else { 0.0 }, "code": if wet { 63 } else { 2 }, "day": i64::from((8..18).contains(&(hour % 24))),
                "wind": 10.0, "humidity": 60, "dew": null, "uv": 1.0, "visibility": 9000.0})
        }).collect();
        let days: Vec<_> = (0..3).map(|day| json!({"time": FRIDAY + day * DAY, "code": if day == 1 { 73 } else { 63 }, "high": 8.0, "low": -2.5,
            "rise": FRIDAY + day * DAY + 29_000, "set": FRIDAY + day * DAY + 61_000, "uv": 2.0, "rain": 4.5, "snow": 0.0, "chance": 80, "wind": 20.0, "gusts": 41.0})).collect();
        json!({"measured": FRIDAY - 2 * HOUR + 10 * HOUR, "offset": 2 * HOUR,
            "now": {"temperature": 1.2, "feels": -0.4, "humidity": 70, "code": 3, "day": 1, "pressure": 1013.0, "wind": 12.0, "gusts": 30.0, "direction": 350.0},
            "hours": hours, "days": days, "air": {"us": 42.0, "europe": 28.0, "fine": 1.0}, "warnings": null, "missing": []})
    }

    #[test]
    fn the_hours_and_days_are_those_still_to_come() {
        let weather = Weather::from_value(&sample()).unwrap();
        let now = weather.measured + 600;
        let hours = weather.hours_of(now, None);
        assert_eq!((hours[0].time, hours.len()), (FRIDAY + 10 * HOUR, 25));
        let saturday = weather.hours_of(now, Some(FRIDAY + DAY));
        assert_eq!((hour_name(saturday[0].time), saturday.len()), ("12 AM".to_string(), 25));
        assert_eq!(weather.days_from(now).len(), 3);
        assert_eq!(weather.days_from(now + DAY)[0].code, 73);
        assert!(!weather.is_over(now) && weather.is_over(now + 3 * DAY));
        assert!(weather.hours_of(now + 30 * DAY, None).is_empty());
    }

    #[test]
    fn an_old_measurement_gives_way_to_the_forecast() {
        let weather = Weather::from_value(&sample()).unwrap();
        assert_eq!(weather.at(weather.measured + 600).temperature, 1.2);
        // At 14:00 the forecast said 2 degrees.
        assert_eq!(weather.at(weather.measured + 4 * HOUR).temperature, 2.0);
    }

    #[test]
    fn rain_is_announced_and_its_end() {
        let weather = Weather::from_value(&sample()).unwrap();
        assert_eq!(weather.outlook(weather.measured).as_deref(), Some("Rain from 3 PM"));
        assert_eq!(weather.outlook(weather.measured + 6 * HOUR).as_deref(), Some("Rain until 6 PM"));
        assert_eq!(weather.outlook(weather.measured + 9 * HOUR), None);
    }

    #[test]
    fn a_forecast_without_its_parts_is_none() {
        for name in ["measured", "offset", "now", "hours", "days"] {
            let mut value = sample();
            value.as_object_mut().unwrap().remove(name);
            assert_eq!(Weather::from_value(&value), None, "{name}");
        }
        let mut value = sample();
        value["air"] = Value::Null;
        value["warnings"] = json!([{"title": "Flood Warning", "severity": "Severe"}]);
        let weather = Weather::from_value(&value).unwrap();
        assert!(weather.air.is_none() && weather.warnings.unwrap()[0].is_grave());
    }

    #[test]
    fn numbers_are_written_in_both_ways() {
        let (metric, imperial) = (Units::Metric, Units::Imperial);
        assert_eq!((metric.temperature(-0.4), imperial.temperature(-0.4)), ("0°".into(), "31°".into()));
        assert_eq!((metric.speed(16.1), imperial.speed(16.1)), ("16 km/h".into(), "10 mph".into()));
        assert_eq!((metric.depth(2.54), imperial.depth(2.54)), ("2.5 mm".into(), "0.10 in".into()));
        assert_eq!((metric.distance(1660.0), imperial.distance(24_140.0)), ("1.7 km".into(), "15 mi".into()));
        assert_eq!((metric.pressure(1013.2), imperial.pressure(1013.2)), ("1013 hPa".into(), "29.92 inHg".into()));
        let air = Air { us: Some(42.0), europe: Some(28.0), fine: None };
        assert_eq!(air_name(air, metric).as_deref(), Some("28, fair"));
        assert_eq!(air_name(air, imperial).as_deref(), Some("42, good"));
        assert_eq!((side_of(350.0), side_of(165.0), side_of(-90.0)), ("north", "south", "west"));
    }

    #[test]
    fn times_are_told_as_the_clocks_there_show_them() {
        assert_eq!((clock(FRIDAY + 29_000), hour_name(FRIDAY + 12 * HOUR)), ("8:03 AM".to_string(), "12 PM".to_string()));
        assert_eq!(makepad_civil_time::to_ymd(civil_day(FRIDAY + 5)), (2027, 1, 1));
    }

    #[test]
    fn warnings_lose_their_fixed_width() {
        assert_eq!(unfolded("\n* WHAT...Snow\nexpected.\n* WHERE...Here.\n\n\nStay\nin.\n"), "* WHAT...Snow expected.\n* WHERE...Here.\n\nStay in.");
    }
}
