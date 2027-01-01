//! The page that Cumulo draws itself: the weather now, the next hours, the days and the details.

use super::model::*;
use crate::list::{shorten, Pointer, TAP_DISTANCE};
use makepad_civil_time as civil;
use makepad_widgets::*;

const NOW: f64 = 148.0;
const WARNING: f64 = 48.0;
const TITLE: f64 = 34.0;
const CHART: f64 = 186.0;
const DAY_ROW: f64 = 44.0;
const FACT: f64 = 56.0;
const SOURCE: f64 = 52.0;
/// Where the curve of the temperature may go in the chart, and the bars of the rain.
const CURVE: (f64, f64) = (54.0, 112.0);
const BARS: (f64, f64) = (122.0, 156.0);
const SIDE: f64 = 16.0;

const INK: Vec4 = vec4(236.0 / 255.0, 234.0 / 255.0, 228.0 / 255.0, 1.0);
const QUIET: Vec4 = vec4(163.0 / 255.0, 168.0 / 255.0, 179.0 / 255.0, 1.0);
const AMBER: Vec4 = vec4(212.0 / 255.0, 154.0 / 255.0, 66.0 / 255.0, 1.0);
const GROUND: Vec4 = vec4(16.0 / 255.0, 17.0 / 255.0, 20.0 / 255.0, 1.0);
const PANEL: Vec4 = vec4(23.0 / 255.0, 25.0 / 255.0, 30.0 / 255.0, 1.0);
const LINE: Vec4 = vec4(46.0 / 255.0, 50.0 / 255.0, 59.0 / 255.0, 1.0);
const WATER: Vec4 = vec4(110.0 / 255.0, 158.0 / 255.0, 202.0 / 255.0, 1.0);

/// The sky in gold lines.
#[derive(Script, ScriptHook)]
#[repr(C)]
pub struct DrawSky {
    #[deref]
    draw_super: DrawQuad,
    #[live]
    pub kind: f32,
    #[live]
    pub night: f32,
}

/// A piece of a curve, from its left to its right side. Both are parts of the height.
#[derive(Script, ScriptHook)]
#[repr(C)]
pub struct DrawSlope {
    #[deref]
    draw_super: DrawQuad,
    #[live]
    pub left: f32,
    #[live]
    pub right: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SheetTap {
    Warning(usize),
    Day(usize),
}

/// Everything on the page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sheet {
    pub weather: Weather,
    pub units: Units,
    pub now: i64,
    /// The day whose hours are shown, unless they are the next ones.
    pub day: Option<i64>,
    pub source: String,
}

impl Sheet {
    /// Names and values, two in a row.
    fn facts(&self) -> Vec<(&'static str, String)> {
        let (weather, units) = (&self.weather, self.units);
        let now = weather.at(self.now);
        let hour = weather.hours_of(self.now, None).first().copied().unwrap_or_default();
        let days = weather.days_from(self.now);
        let day = self.day.and_then(|time| days.iter().find(|day| day.time == time));
        let mut facts = Vec::new();
        let sun = |facts: &mut Vec<(&'static str, String)>, day: &Day| {
            if let (Some(rise), Some(set)) = (day.rise, day.set) {
                facts.push(("SUNRISE", clock(rise)));
                facts.push(("SUNSET", clock(set)));
            }
        };
        let fallen = |day: &Day| {
            if day.snow >= 0.5 { ("SNOW", units.snow(day.snow)) } else { ("RAIN", units.depth(day.rain)) }
        };
        if let Some(day) = day {
            facts.push(("WIND", format!("up to {}", units.speed(day.wind))));
            facts.push(("GUSTS", units.speed(day.gusts)));
            facts.push(fallen(day));
            if let Some(uv) = day.uv {
                facts.push(("UV INDEX", format!("{uv:.0}, {}", uv_name(uv))));
            }
            sun(&mut facts, day);
            return facts;
        }
        facts.push(("WIND", format!("{} from the {}", units.speed(now.wind), side_of(now.direction))));
        facts.push(("GUSTS", units.speed(now.gusts)));
        facts.push(("HUMIDITY", format!("{:.0}%", now.humidity)));
        if let Some(dew) = hour.dew {
            facts.push(("DEW POINT", units.temperature(dew)));
        }
        if let Some(uv) = hour.uv {
            facts.push(("UV INDEX", format!("{uv:.0}, {}", uv_name(uv))));
        }
        if let Some(far) = hour.visibility {
            facts.push(("VISIBILITY", units.distance(far)));
        }
        if let Some(day) = days.first() {
            facts.push(fallen(day));
            facts.push(("PRESSURE", units.pressure(now.pressure)));
            sun(&mut facts, day);
        }
        if let Some(air) = weather.air.and_then(|air| air_name(air, units)) {
            facts.push(("AIR QUALITY", air));
        }
        facts
    }

    fn warnings(&self) -> &[Warning] {
        self.weather.warnings.as_deref().unwrap_or_default()
    }

    /// Where the parts begin: the warnings, the hours, the days, the details and the source.
    fn places(&self) -> [f64; 5] {
        let warnings = NOW;
        let hours = warnings + self.warnings().len() as f64 * (WARNING + 6.0);
        let days = hours + TITLE + CHART;
        let facts = days + TITLE + self.weather.days_from(self.now).len() as f64 * DAY_ROW;
        let source = facts + 14.0 + self.facts().len().div_ceil(2) as f64 * FACT;
        [warnings, hours, days, facts, source]
    }

    fn height(&self) -> f64 {
        self.places()[4] + SOURCE
    }

    fn tap(&self, y: f64) -> Option<SheetTap> {
        let [warnings, hours, days, facts, _] = self.places();
        if (warnings..hours).contains(&y) {
            return Some(SheetTap::Warning(((y - warnings) / (WARNING + 6.0)) as usize));
        }
        (days + TITLE..facts).contains(&y).then(|| SheetTap::Day(((y - days - TITLE) / DAY_ROW) as usize))
    }
}

pub fn day_name(time: i64, now: i64) -> String {
    let day = civil_day(time);
    match i64::from(day) - i64::from(civil_day(now)) {
        0 => "Today".to_string(),
        1 => "Tomorrow".to_string(),
        _ => {
            let (_, month, date) = civil::to_ymd(day);
            let weekday = civil::weekday_name(civil::weekday(day));
            format!("{} {} {date}", &weekday[..3], &civil::month_name(month)[..3])
        }
    }
}

#[derive(Script, ScriptHook, Widget)]
pub struct CumuloSheet {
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
    draw_sky: DrawSky,
    #[live]
    draw_slope: DrawSlope,
    #[live]
    draw_big: DrawText,
    #[live]
    draw_text: DrawText,
    #[live]
    draw_bold: DrawText,
    #[live]
    draw_small: DrawText,
    #[rust]
    sheet: Sheet,
    #[rust]
    start: Option<Vec2d>,
    /// The hour that a finger points at.
    #[rust]
    held: Option<usize>,
}

fn size_of(draw: &mut DrawText, cx: &mut Cx2d, text: &str) -> Vec2d {
    let size = draw.layout(cx, 0.0, 0.0, None, false, Align::default(), text).size_in_lpxs;
    dvec2(size.width as f64, size.height as f64)
}

/// Writes at a point, which is the left end of the text, its middle or its right end.
fn write(draw: &mut DrawText, cx: &mut Cx2d, at: Vec2d, end: f64, color: Vec4, text: &str) {
    let size = size_of(draw, cx, text);
    draw.color = color;
    draw.draw_abs(cx, at - dvec2(size.x * end, size.y * 0.5), text);
}

fn sky(draw: &mut DrawSky, cx: &mut Cx2d, middle: Vec2d, size: f64, code: u64, day: bool) {
    draw.kind = sky_of(code).0 as u32 as f32;
    draw.night = if day { 0.0 } else { 1.0 };
    draw.draw_abs(cx, Rect { pos: middle - dvec2(size, size) * 0.5, size: dvec2(size, size) });
}

impl CumuloSheet {
    pub fn show(&mut self, cx: &mut Cx, sheet: Sheet) {
        if self.sheet != sheet {
            self.sheet = sheet;
            self.held = None;
            self.area.redraw(cx);
        }
    }

    fn hour_at(&self, rect: Rect, x: f64) -> Option<usize> {
        let count = self.sheet.weather.hours_of(self.sheet.now, self.sheet.day).len().checked_sub(1)?;
        let step = (rect.size.x - 2.0 * SIDE) / 24.0;
        Some((((x - rect.pos.x - SIDE) / step).round().max(0.0) as usize).min(count))
    }

    /// Follows a finger. `seen` is the part of the screen that shows the page.
    pub fn follow(&mut self, cx: &mut Cx, seen: Rect, pointer: Pointer) -> Option<SheetTap> {
        let rect = self.area.rect(cx);
        match pointer {
            Pointer::Down(at) => self.start = (seen.contains(at) && rect.contains(at)).then_some(at),
            Pointer::Move(at) => {
                let start = self.start?;
                let chart = self.sheet.places()[1]..self.sheet.places()[2];
                let way = at - start;
                let across = way.x.abs() > 8.0 && way.x.abs() > way.y.abs();
                if chart.contains(&(start.y - rect.pos.y)) && (self.held.is_some() || across) {
                    let hour = self.hour_at(rect, at.x);
                    if hour != self.held {
                        self.held = hour;
                        self.area.redraw(cx);
                    }
                }
            }
            Pointer::Up(at) => {
                let start = self.start.take()?;
                if self.held.take().is_some() {
                    self.area.redraw(cx);
                } else if (at - start).length() <= TAP_DISTANCE {
                    return self.sheet.tap(at.y - rect.pos.y);
                }
            }
            Pointer::Cancel => {
                self.start = None;
                if self.held.take().is_some() {
                    self.area.redraw(cx);
                }
            }
        }
        None
    }

    fn fill(&mut self, cx: &mut Cx2d, pos: Vec2d, size: Vec2d, color: Vec4) {
        self.draw_box.color = color;
        self.draw_box.draw_abs(cx, Rect { pos, size });
    }

    fn draw_now(&mut self, cx: &mut Cx2d, rect: Rect) {
        let (units, now) = (self.sheet.units, self.sheet.weather.at(self.sheet.now));
        let at = rect.pos;
        sky(&mut self.draw_sky, cx, at + dvec2(rect.size.x - 72.0, 62.0), 104.0, now.code, now.day);
        write(&mut self.draw_big, cx, at + dvec2(10.0, 42.0), 0.0, INK, &units.temperature(now.temperature));
        write(&mut self.draw_bold, cx, at + dvec2(12.0, 90.0), 0.0, INK, sky_of(now.code).1);
        let today = self.sheet.weather.days_from(self.sheet.now).first();
        let range = today.map(|day| format!("    High {}   Low {}", units.temperature(day.high), units.temperature(day.low)));
        let feels = format!("Feels like {}{}", units.temperature(now.feels), range.unwrap_or_default());
        write(&mut self.draw_text, cx, at + dvec2(12.0, 111.0), 0.0, QUIET, &feels);
        if let Some(outlook) = self.sheet.weather.outlook(self.sheet.now) {
            write(&mut self.draw_text, cx, at + dvec2(12.0, 131.0), 0.0, AMBER, &outlook);
        }
    }

    fn draw_warnings(&mut self, cx: &mut Cx2d, rect: Rect, top: f64) {
        let letters = ((rect.size.x - 90.0) / 9.0) as usize;
        for (place, warning) in self.sheet.warnings().to_vec().iter().enumerate() {
            let pos = rect.pos + dvec2(0.0, top + place as f64 * (WARNING + 6.0));
            let (face, ink) = if warning.is_grave() { (AMBER, GROUND) } else { (PANEL, INK) };
            self.fill(cx, pos, dvec2(rect.size.x, WARNING), face);
            write(&mut self.draw_bold, cx, pos + dvec2(12.0, WARNING * 0.5), 0.0, ink, &shorten(&warning.title, letters));
            write(&mut self.draw_bold, cx, pos + dvec2(rect.size.x - 14.0, WARNING * 0.5), 1.0, ink, "READ");
        }
    }

    fn title(&mut self, cx: &mut Cx2d, rect: Rect, top: f64, text: &str) {
        self.fill(cx, rect.pos + dvec2(0.0, top + 6.0), dvec2(rect.size.x, 1.0), LINE);
        write(&mut self.draw_small, cx, rect.pos + dvec2(12.0, top + 23.0), 0.0, QUIET, text);
    }

    fn draw_hours(&mut self, cx: &mut Cx2d, rect: Rect, top: f64) {
        let (units, now) = (self.sheet.units, self.sheet.now);
        let local = self.sheet.weather.local(now);
        let hours = self.sheet.weather.hours_of(now, self.sheet.day).to_vec();
        let held = self.held.and_then(|place| hours.get(place).copied().map(|hour| (place, hour)));
        let title = match (held, self.sheet.day) {
            (Some((_, hour)), _) => format!(
                "{}   {}   feels {}   {:.0}% rain   {}",
                hour_name(hour.time), units.temperature(hour.temperature), units.temperature(hour.feels), hour.chance,
                units.speed(hour.wind)
            ),
            (None, Some(day)) => day_name(day, local).to_uppercase(),
            (None, None) => "NEXT 24 HOURS".to_string(),
        };
        self.title(cx, rect, top, &title);
        let pos = rect.pos + dvec2(0.0, top + TITLE);
        let step = (rect.size.x - 2.0 * SIDE) / 24.0;
        let all = hours.iter().map(|hour| hour.temperature);
        let (low, high) = all.fold((f64::MAX, f64::MIN), |(low, high), now| (low.min(now), high.max(now)));
        // A day with one temperature is a line in the middle, and no mountains.
        let span = (high - low).max(4.0);
        let middle = (high + low) * 0.5;
        let y_of = |degrees: f64| {
            let part = 0.5 - (degrees - middle) / span;
            CURVE.0 + part * (CURVE.1 - CURVE.0)
        };
        let x_of = |place: usize| SIDE + place as f64 * step;
        self.fill(cx, pos + dvec2(SIDE, BARS.1), dvec2(rect.size.x - 2.0 * SIDE, 1.0), LINE);
        for (place, hour) in hours.iter().enumerate() {
            let x = x_of(place);
            let tall = hour.chance / 100.0 * (BARS.1 - BARS.0);
            if place < 24 && tall >= 1.0 {
                let strength = if hour.rain >= 0.1 { 1.0 } else { 0.45 };
                let color = vec4(WATER.x, WATER.y, WATER.z, 1.0) * strength + GROUND * (1.0 - strength);
                self.fill(cx, pos + dvec2(x + 1.0, BARS.1 - tall), dvec2(step - 2.0, tall), color);
            }
            if let Some(next) = hours.get(place + 1) {
                let (from, to) = (y_of(hour.temperature), y_of(next.temperature));
                let (above, below) = (from.min(to) - 3.0, from.max(to) + 3.0);
                let size = dvec2(step, below - above);
                self.draw_slope.left = ((from - above) / size.y) as f32;
                self.draw_slope.right = ((to - above) / size.y) as f32;
                self.draw_slope.draw_abs(cx, Rect { pos: pos + dvec2(x, above), size });
            }
            if place % 3 == 0 && place < 24 {
                let x = x + if place == 0 { 4.0 } else { 0.0 };
                sky(&mut self.draw_sky, cx, pos + dvec2(x, 14.0), 26.0, hour.code, hour.day);
                write(&mut self.draw_small, cx, pos + dvec2(x.max(13.0), y_of(hour.temperature) - 12.0), 0.5, INK, &units.temperature(hour.temperature));
                let name = if place == 0 && self.sheet.day.is_none() { "Now".to_string() } else { hour_name(hour.time) };
                write(&mut self.draw_small, cx, pos + dvec2(x.max(13.0), BARS.1 + 13.0), 0.5, QUIET, &name);
            }
        }
        if let Some((place, hour)) = held {
            let x = x_of(place);
            self.fill(cx, pos + dvec2(x - 0.5, 30.0), dvec2(1.0, BARS.1 - 30.0), AMBER);
            self.fill(cx, pos + dvec2(x - 4.0, y_of(hour.temperature) - 4.0), dvec2(8.0, 8.0), AMBER);
        }
    }

    fn draw_days(&mut self, cx: &mut Cx2d, rect: Rect, top: f64) {
        let units = self.sheet.units;
        let local = self.sheet.weather.local(self.sheet.now);
        let days = self.sheet.weather.days_from(self.sheet.now).to_vec();
        self.title(cx, rect, top, &format!("NEXT {} DAYS", days.len()));
        let low = days.iter().map(|day| day.low).fold(f64::MAX, f64::min);
        let high = days.iter().map(|day| day.high).fold(f64::MIN, f64::max);
        let span = (high - low).max(1.0);
        let width = rect.size.x;
        let (from, to) = (width * 0.60, width - 54.0);
        for (place, day) in days.iter().enumerate() {
            let pos = rect.pos + dvec2(0.0, top + TITLE + place as f64 * DAY_ROW);
            let middle = DAY_ROW * 0.5;
            if self.sheet.day == Some(day.time) {
                self.fill(cx, pos + dvec2(0.0, 1.0), dvec2(width, DAY_ROW - 2.0), PANEL);
                self.fill(cx, pos + dvec2(0.0, 1.0), dvec2(2.0, DAY_ROW - 2.0), AMBER);
            }
            write(&mut self.draw_text, cx, pos + dvec2(12.0, middle), 0.0, INK, &day_name(day.time, local));
            sky(&mut self.draw_sky, cx, pos + dvec2(width * 0.34, middle), 28.0, day.code, true);
            if day.chance >= 10.0 {
                write(&mut self.draw_small, cx, pos + dvec2(width * 0.47, middle), 1.0, WATER, &format!("{:.0}%", day.chance));
            }
            write(&mut self.draw_text, cx, pos + dvec2(from - 10.0, middle), 1.0, QUIET, &units.temperature(day.low));
            write(&mut self.draw_text, cx, pos + dvec2(width - 10.0, middle), 1.0, INK, &units.temperature(day.high));
            let x_of = |degrees: f64| from + (degrees - low) / span * (to - from);
            self.fill(cx, pos + dvec2(from, middle - 2.0), dvec2(to - from, 4.0), LINE);
            self.fill(cx, pos + dvec2(x_of(day.low), middle - 2.0), dvec2((x_of(day.high) - x_of(day.low)).max(4.0), 4.0), AMBER);
        }
    }

    fn draw_facts(&mut self, cx: &mut Cx2d, rect: Rect, top: f64) {
        let half = rect.size.x * 0.5;
        for (place, (name, value)) in self.sheet.facts().iter().enumerate() {
            let pos = rect.pos + dvec2((place % 2) as f64 * half, top + 14.0 + (place / 2) as f64 * FACT);
            self.fill(cx, pos + dvec2(2.0, 2.0), dvec2(half - 4.0, FACT - 4.0), PANEL);
            write(&mut self.draw_small, cx, pos + dvec2(12.0, 17.0), 0.0, QUIET, name);
            write(&mut self.draw_text, cx, pos + dvec2(12.0, 36.0), 0.0, INK, &shorten(value, (half / 8.0) as usize));
        }
    }
}

impl Widget for CumuloSheet {
    fn draw_walk(&mut self, cx: &mut Cx2d, _scope: &mut Scope, mut walk: Walk) -> DrawStep {
        walk.height = Size::Fixed(self.sheet.height());
        cx.begin_turtle(walk, self.layout);
        let rect = cx.turtle().rect();
        // Everything lies on this, so that a touch anywhere is one on the page.
        self.fill(cx, rect.pos, rect.size, GROUND);
        if !self.sheet.weather.is_over(self.sheet.now) {
            let [warnings, hours, days, facts, source] = self.sheet.places();
            self.draw_now(cx, rect);
            self.draw_warnings(cx, rect, warnings);
            self.draw_hours(cx, rect, hours);
            self.draw_days(cx, rect, days);
            self.draw_facts(cx, rect, facts);
            for (line, text) in self.sheet.source.clone().lines().enumerate() {
                write(&mut self.draw_small, cx, rect.pos + dvec2(12.0, source + 16.0 + 16.0 * line as f64), 0.0, QUIET, text);
            }
        }
        cx.end_turtle_with_area(&mut self.area);
        DrawStep::done()
    }

    fn handle_event(&mut self, _cx: &mut Cx, _event: &Event, _scope: &mut Scope) {}
}

#[cfg(test)]
mod tests {
    use super::super::model::tests::{sample, FRIDAY};
    use super::*;

    fn sheet() -> Sheet {
        let mut value = sample();
        value["warnings"] = serde_json::json!([{"title": "Flood Warning", "severity": "Severe"}]);
        let weather = Weather::from_value(&value).unwrap();
        Sheet { now: weather.measured, weather, ..Sheet::default() }
    }

    #[test]
    fn a_tap_finds_what_is_drawn_there() {
        let sheet = sheet();
        let [warnings, hours, days, facts, source] = sheet.places();
        assert_eq!(sheet.tap(warnings + 5.0), Some(SheetTap::Warning(0)));
        assert_eq!(sheet.tap(days + TITLE + DAY_ROW * 1.5), Some(SheetTap::Day(1)));
        for nothing in [5.0, hours + 20.0, days + 5.0, facts + 20.0, source + 5.0] {
            assert_eq!(sheet.tap(nothing), None);
        }
        assert!(sheet.height() > source);
    }

    #[test]
    fn the_details_are_those_of_the_chosen_day() {
        let mut sheet = sheet();
        let value = |sheet: &Sheet, name: &str| sheet.facts().iter().find(|(other, _)| *other == name).map(|(_, value)| value.clone());
        assert_eq!(value(&sheet, "WIND").as_deref(), Some("12 km/h from the north"));
        assert_eq!(value(&sheet, "AIR QUALITY").as_deref(), Some("28, fair"));
        sheet.day = Some(FRIDAY + 86_400);
        assert_eq!(value(&sheet, "WIND").as_deref(), Some("up to 20 km/h"));
        assert_eq!(value(&sheet, "AIR QUALITY"), None);
        assert_eq!(value(&sheet, "SUNRISE").as_deref(), Some("8:03 AM"));
    }

    #[test]
    fn days_have_their_usual_names() {
        let names: Vec<_> = (0..3).map(|day| day_name(FRIDAY + day * 86_400, FRIDAY + 50_000)).collect();
        assert_eq!(names, ["Today", "Tomorrow", "Sun Jan 3"]);
    }
}
