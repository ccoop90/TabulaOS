//! Tabula Cumulo: the weather, wherever it is asked for.
//!
//! `scripts/cumulo-service.py` asks the servers. It runs only while there is something to ask. The
//! places and their last forecasts are kept, so that there is an answer without a network too.

mod model;
pub mod view;

use crate::list::{pointer, show_note, Place, Row, SlateList, Style};
use crate::service::Service;
use crate::storage::keep;
use makepad_widgets::*;
use model::*;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use view::{CumuloSheet, Sheet, SheetTap};

const HELPER: &str = "cumulo-service.py";
/// Home's place is asked about this often, in seconds,
const FRESH: i64 = 1800;
/// and one that is being looked at, this often.
const WATCHED: i64 = 600;
/// How long to wait after an answer that did not come, the first time and at most.
const AGAIN: (Duration, Duration) = (Duration::from_secs(60), Duration::from_secs(1800));
/// An answer that takes longer is none.
const PATIENCE: Duration = Duration::from_secs(90);
/// The library is asked when nothing was typed for this long.
const PAUSE: Duration = Duration::from_millis(500);
const MOST_PLACES: usize = 20;
/// Warnings that were shown as a notification. The oldest are forgotten.
const MOST_TOLD: usize = 50;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Weather,
    Places,
    Warning(usize),
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Spot {
    name: String,
    about: String,
    /// What the helper needs to know: `lat`, `lon` and `country`.
    place: Value,
    weather: Option<Weather>,
    /// The same as it came, to keep it.
    answer: Value,
}

impl Spot {
    fn read(place: &Value) -> Option<Self> {
        place["lat"].as_f64().zip(place["lon"].as_f64())?;
        Some(Self {
            name: place["name"].as_str()?.to_string(),
            about: place["about"].as_str().unwrap_or_default().to_string(),
            place: json!({"lat": place["lat"], "lon": place["lon"], "country": place["country"]}),
            ..Self::default()
        })
    }

    fn write(&self) -> Value {
        let mut value = self.place.clone();
        value["name"] = json!(self.name);
        value["about"] = json!(self.about);
        value["answer"] = self.answer.clone();
        value
    }

    /// Tells places apart, and answers about them.
    fn id(&self) -> String {
        format!("{} {}", self.place["lat"], self.place["lon"])
    }

    fn age(&self, now: i64) -> i64 {
        self.weather.as_ref().map_or(i64::MAX, |weather| now - weather.measured)
    }

    fn current(&self, now: i64) -> Option<&Weather> {
        self.weather.as_ref().filter(|weather| !weather.is_over(now))
    }
}

#[derive(Default)]
pub struct Cumulo {
    service: Service,
    folder: PathBuf,
    /// The first is Home's.
    spots: Vec<Spot>,
    shown: usize,
    units: Option<Units>,
    told: Vec<String>,
    open: bool,
    page: Page,
    day: Option<i64>,
    note: String,
    /// What is being looked for, when it was typed, and what was found for which words.
    words: String,
    typed: Option<Instant>,
    found: Option<(String, Vec<Spot>)>,
    /// What the helper still has to answer, and since when.
    waiting: Vec<(String, Instant)>,
    /// When to ask again after something failed, and how long to wait the next time.
    again: Option<Instant>,
    pause: Duration,
}

fn now() -> i64 {
    makepad_civil_time::now_secs() as i64
}

/// How long ago, such as "3 hours ago".
fn ago(seconds: i64) -> String {
    match seconds / 60 {
        ..=1 => "just now".to_string(),
        minutes @ 2..=89 => format!("{minutes} minutes ago"),
        minutes @ 90..=2879 => format!("{} hours ago", (minutes + 30) / 60),
        minutes => format!("{} days ago", minutes / 1440),
    }
}

impl Cumulo {
    pub fn load(&mut self, data: &Path, old_zip: Option<&str>) {
        self.folder = data.join("cumulo");
        let saved = std::fs::read_to_string(self.folder.join("places.json")).ok();
        let Some(saved) = saved.and_then(|text| serde_json::from_str::<Value>(&text).ok()) else {
            // The old weather app knew one place by its postal code.
            if let Some(zip) = old_zip.map(str::trim).filter(|zip| zip.len() == 5) {
                self.ask("here", json!({"do": "zip", "zip": zip}));
            }
            return;
        };
        self.spots = saved["places"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|place| {
                let mut spot = Spot::read(place)?;
                spot.weather = Weather::from_value(&place["answer"]);
                spot.answer = place["answer"].clone();
                Some(spot)
            })
            .collect();
        self.units = match saved["units"].as_str() {
            Some("metric") => Some(Units::Metric),
            Some("imperial") => Some(Units::Imperial),
            _ => None,
        };
        self.told = saved["told"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
    }

    fn keep(&mut self) {
        let units = self.units.map(|units| if units == Units::Metric { "metric" } else { "imperial" });
        let saved = json!({"places": self.spots.iter().map(Spot::write).collect::<Vec<_>>(), "units": units, "told": self.told});
        if let Err(error) = keep(&self.folder, "places.json", &saved.to_string()) {
            log!("mobile-os-shell: Cumulo: {error}");
            self.note = format!("This could not be saved: {error}");
        }
    }

    /// Unless one has been chosen, the way that the country of Home's place writes them.
    fn units(&self) -> Units {
        self.units.unwrap_or_else(|| {
            let country = self.spots.first().and_then(|spot| spot.place["country"].as_str()).unwrap_or("US");
            if matches!(country, "US" | "PR" | "GU" | "VI" | "AS" | "MP" | "LR") { Units::Imperial } else { Units::Metric }
        })
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        self.open = true;
        self.day = None;
        self.shown = 0;
        self.note.clear();
        self.page = if self.spots.is_empty() { Page::Places } else { Page::Weather };
        self.again = None;
        self.refresh();
        self.show(cx, ui, Place::Top);
        ui.view(cx, ids!(cumulo_scroll)).set_scroll_pos(cx, Vec2d::default());
    }

    pub fn leave(&mut self) {
        self.open = false;
    }

    /// Goes back one page. Returns false if there was none to leave.
    pub fn back(&mut self, cx: &mut Cx, ui: &WidgetRef) -> bool {
        self.note.clear();
        match self.page {
            Page::Weather if self.day.take().is_none() => return false,
            Page::Places if self.spots.is_empty() => return false,
            _ => self.page = Page::Weather,
        }
        cx.set_key_focus(Area::Empty);
        self.show(cx, ui, Place::Top);
        true
    }

    fn ask(&mut self, name: &str, request: Value) {
        if self.waiting.iter().any(|(other, _)| other == name) {
            return;
        }
        let asked = self.service.keep_running(HELPER, &[]).and_then(|()| self.service.ask(request));
        match asked {
            Ok(()) => self.waiting.push((name.to_string(), Instant::now())),
            Err(error) => {
                log!("mobile-os-shell: Cumulo: {error}");
                self.failed("The weather is not available right now.");
            }
        }
    }

    fn failed(&mut self, why: &str) {
        self.pause = (self.pause * 2).clamp(AGAIN.0, AGAIN.1);
        self.again = Some(Instant::now() + self.pause);
        self.note = why.to_string();
    }

    /// Asks about Home's place and the one on screen, if it is time.
    fn refresh(&mut self) {
        if self.again.is_some_and(|again| Instant::now() < again) {
            return;
        }
        let now = now();
        let looking = self.open.then_some(self.shown).filter(|_| self.page == Page::Weather);
        let due: Vec<_> = self
            .spots
            .iter()
            .enumerate()
            .filter(|(place, spot)| {
                let most = if looking == Some(*place) { WATCHED } else { FRESH };
                // A list of places tells of all of them.
                let wanted = *place == 0 || looking == Some(*place) || (self.open && self.page == Page::Places);
                // A clock that was set back must not keep an old answer for ever.
                wanted && !(0..most).contains(&spot.age(now))
            })
            .map(|(_, spot)| (spot.id(), json!({"do": "weather", "id": spot.id(), "place": spot.place})))
            .collect();
        for (id, request) in due {
            self.ask(&id, request);
        }
    }

    /// Shows a grave warning for Home's place once.
    fn warn(&mut self) {
        let Some(weather) = self.spots.first().and_then(|spot| spot.weather.as_ref()) else {
            return;
        };
        let local = weather.local(now());
        let new: Vec<_> = weather
            .warnings
            .iter()
            .flatten()
            .filter(|one| one.is_grave() && one.until.is_none_or(|until| until > local) && !self.told.contains(&one.id))
            .cloned()
            .collect();
        let name = self.spots[0].name.clone();
        for warning in new {
            let until = warning.until.map(|until| format!(", until {} {}", view::day_name(until, local), clock(until)));
            let request = json!({"do": "warn", "title": warning.title, "text": format!("{name}{}", until.unwrap_or_default())});
            if self.service.ask(request).is_ok() {
                self.told.push(warning.id);
            }
        }
        let extra = self.told.len().saturating_sub(MOST_TOLD);
        self.told.drain(..extra);
    }

    fn take_event(&mut self, event: &Value) {
        let done = match event["event"].as_str() {
            Some("weather") => event["id"].as_str().unwrap_or_default(),
            Some("found") => "find",
            Some("here") => "here",
            _ => match event["do"].as_str() {
                Some("weather") => event["id"].as_str().unwrap_or_default(),
                Some("find") => "find",
                _ => "here",
            },
        };
        self.waiting.retain(|(name, _)| name != done);
        match event["event"].as_str() {
            Some("weather") => {
                let Some(place) = self.spots.iter().position(|spot| spot.id() == done) else {
                    return;
                };
                let Some(weather) = Weather::from_value(&event["answer"]) else {
                    return self.failed("The answer of the weather server cannot be read.");
                };
                self.spots[place].weather = Some(weather);
                self.spots[place].answer = event["answer"].clone();
                self.again = None;
                self.pause = Duration::ZERO;
                self.note.clear();
                if place == 0 {
                    self.warn();
                }
                self.keep();
            }
            Some("found") => {
                let places = event["places"].as_array().into_iter().flatten().filter_map(Spot::read).collect();
                self.found = Some((event["words"].as_str().unwrap_or_default().to_string(), places));
                self.note.clear();
            }
            Some("here") => match Spot::read(&event["place"]) {
                Some(spot) => self.add(spot),
                None => self.note = "Your place was not found. Search for your town instead.".to_string(),
            },
            _ => {
                let why = event["message"].as_str().unwrap_or("Something went wrong.").to_string();
                log!("mobile-os-shell: Cumulo: {why}");
                match event["do"].as_str() {
                    Some("weather") => self.failed(&why),
                    Some("warn") => {}
                    _ => self.note = why,
                }
            }
        }
    }

    /// Adds a place, or shows it if it is there.
    fn add(&mut self, spot: Spot) {
        let id = spot.id();
        self.shown = match self.spots.iter().position(|other| other.id() == id) {
            Some(place) => place,
            None => {
                self.spots.truncate(MOST_PLACES - 1);
                self.spots.push(spot);
                self.spots.len() - 1
            }
        };
        self.words.clear();
        self.found = None;
        self.page = Page::Weather;
        self.day = None;
        self.again = None;
        self.keep();
        self.refresh();
    }

    /// What is new. Returns whether Home's slate may say something else.
    pub fn poll(&mut self, cx: &mut Cx, ui: &WidgetRef) -> bool {
        let (events, stopped) = self.service.events();
        for event in &events {
            self.take_event(event);
        }
        if stopped && !self.waiting.is_empty() {
            self.waiting.clear();
            self.failed("The weather is not available right now.");
        }
        let changed = !events.is_empty() || stopped;
        if changed && self.open {
            self.show(cx, ui, Place::Keep);
        }
        changed
    }

    /// Once a second.
    pub fn tick(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        if self.waiting.iter().any(|(_, since)| since.elapsed() > PATIENCE) {
            self.waiting.clear();
            self.service.stop();
            self.failed("The weather server does not answer.");
        }
        self.refresh();
        if self.open {
            if self.typed.is_some_and(|typed| typed.elapsed() >= PAUSE) {
                self.find();
            }
            self.show(cx, ui, Place::Keep);
        } else if self.waiting.is_empty() {
            // Nothing is asked for half an hour, and it takes memory.
            self.service.stop();
        }
    }

    fn find(&mut self) {
        let words = self.words.trim().to_string();
        if words.chars().count() < 2 {
            self.typed = None;
        } else if !self.waiting.iter().any(|(name, _)| name == "find") {
            // Otherwise what was typed meanwhile is looked for after that.
            self.typed = None;
            self.ask("find", json!({"do": "find", "words": words}));
        }
    }

    pub fn handle_actions(&mut self, cx: &mut Cx, ui: &WidgetRef, actions: &Actions) {
        if actions.is_empty() {
            return;
        }
        let clicked = |cx: &mut Cx, id: &[LiveId]| ui.button(cx, id).clicked(actions);
        let field = ui.text_input(cx, ids!(cumulo_words));
        let mut changed = true;
        let mut place = Place::Keep;
        if let Some(words) = field.changed(actions) {
            self.words = words;
            self.typed = Some(Instant::now());
            self.found = self.found.take().filter(|_| !self.words.trim().is_empty());
            self.note.clear();
            place = Place::Top;
        } else if field.returned(actions).is_some() {
            self.find();
        } else if clicked(cx, ids!(cumulo_back)) {
            self.back(cx, ui);
        } else if clicked(cx, ids!(cumulo_places)) {
            self.page = Page::Places;
            self.words.clear();
            self.found = None;
            self.note.clear();
            field.set_text(cx, "");
            place = Place::Top;
        } else if clicked(cx, ids!(cumulo_here)) {
            self.note = "Looking…".to_string();
            self.ask("here", json!({"do": "here"}));
        } else if clicked(cx, ids!(cumulo_units)) {
            self.units = Some(if self.units() == Units::Metric { Units::Imperial } else { Units::Metric });
            self.keep();
        } else if clicked(cx, ids!(cumulo_first)) {
            let spot = self.spots.remove(self.shown);
            self.spots.insert(0, spot);
            self.shown = 0;
            self.keep();
        } else if clicked(cx, ids!(cumulo_remove)) {
            self.spots.remove(self.shown);
            self.shown = 0;
            self.page = Page::Places;
            self.keep();
        } else {
            changed = false;
        }
        if changed {
            self.show(cx, ui, place);
        }
    }

    pub fn handle_event(&mut self, cx: &mut Cx, ui: &WidgetRef, event: &Event) {
        let Some(pointer) = pointer(event) else {
            return;
        };
        if self.page == Page::Places {
            let list = ui.widget(cx, ids!(cumulo_list));
            let tapped = list.borrow_mut::<SlateList>().and_then(|mut list| list.take_tap());
            let Some(row) = tapped else { return };
            if let Some((_, places)) = &self.found {
                let Some(spot) = places.get(row).cloned() else { return };
                self.add(spot);
            } else if row < self.spots.len() {
                self.shown = row;
                self.page = Page::Weather;
                self.day = None;
                self.refresh();
            }
            cx.set_key_focus(Area::Empty);
            self.show(cx, ui, Place::Keep);
            ui.view(cx, ids!(cumulo_scroll)).set_scroll_pos(cx, Vec2d::default());
        } else if self.page == Page::Weather {
            let seen = ui.view(cx, ids!(cumulo_scroll)).area().rect(cx);
            let sheet = ui.widget(cx, ids!(cumulo_sheet));
            let tap = sheet.borrow_mut::<CumuloSheet>().and_then(|mut sheet| sheet.follow(cx, seen, pointer));
            match tap {
                Some(SheetTap::Warning(place)) => self.page = Page::Warning(place),
                Some(SheetTap::Day(row)) => {
                    let now = now();
                    let days = self.spots.get(self.shown).and_then(|spot| spot.current(now)).map(|weather| weather.days_from(now));
                    let day = days.and_then(|days| days.get(row)).map(|day| day.time);
                    self.day = day.filter(|day| self.day != Some(*day));
                }
                None => return,
            }
            self.show(cx, ui, Place::Top);
        }
    }

    /// What Home's slate says.
    pub fn slate(&self) -> String {
        let Some(spot) = self.spots.first() else {
            return if self.waiting.is_empty() { "CUMULO\nChoose a place" } else { "CUMULO\nOne moment…" }.to_string();
        };
        let now = now();
        match spot.current(now) {
            Some(weather) => {
                let sky = weather.at(now);
                let grave = weather.warnings.iter().flatten().find(|one| one.is_grave());
                let told = grave.map_or(sky_of(sky.code).1, |one| one.title.as_str());
                format!("CUMULO\n{}\n{}", self.units().temperature(sky.temperature), crate::list::shorten(told, 16))
            }
            None => "CUMULO\nOffline".to_string(),
        }
    }

    fn rows(&self) -> Vec<Row> {
        let now = now();
        if let Some((_, places)) = &self.found {
            return places.iter().map(|spot| Row { title: spot.name.clone(), detail: spot.about.clone(), ..Row::default() }).collect();
        }
        let units = self.units();
        let row = |(place, spot): (usize, &Spot)| {
            let sky = spot.current(now).map(|weather| weather.at(now));
            let told = [spot.about.as_str(), sky.map_or("", |sky| sky_of(sky.code).1)];
            Row {
                title: spot.name.clone(),
                detail: told.into_iter().filter(|text| !text.is_empty()).collect::<Vec<_>>().join("  ·  "),
                side: sky.map_or(String::new(), |sky| units.temperature(sky.temperature)),
                style: if place == 0 { Style::Marked } else { Style::Plain },
            }
        };
        self.spots.iter().enumerate().map(row).collect()
    }

    fn source(&self, weather: &Weather, now: i64) -> String {
        let mut source = format!("Weather data by Open-Meteo.com, {}", ago(now - weather.measured));
        if weather.warnings.is_some() {
            source += "\nWarnings by the National Weather Service";
        } else if weather.missing.iter().any(|name| name == "warnings") {
            source += "\nThe National Weather Service did not answer: there may be warnings";
        } else {
            source += "\nCumulo knows no warnings for this country";
        }
        source
    }

    fn show(&mut self, cx: &mut Cx, ui: &WidgetRef, place: Place) {
        if !self.open {
            return;
        }
        let now = now();
        let see = |cx: &mut Cx, id: &[LiveId], visible: bool| ui.widget(cx, id).set_visible(cx, visible);
        let set = |cx: &mut Cx, id: &[LiveId], text: &str| ui.button(cx, id).set_text(cx, text);
        let units = self.units();
        let spot = self.spots.get(self.shown).cloned();
        let weather = spot.as_ref().and_then(|spot| spot.current(now));
        let warning = match self.page {
            Page::Warning(place) => weather.and_then(|weather| weather.warnings.as_ref()?.get(place).cloned()),
            _ => None,
        };
        if matches!(self.page, Page::Warning(_)) && warning.is_none() {
            // It was taken back while it was being read.
            self.page = Page::Weather;
        }
        let (on_weather, on_places) = (self.page == Page::Weather, self.page == Page::Places);

        see(cx, ids!(cumulo_bar), on_weather);
        see(cx, ids!(cumulo_back), !on_weather && !self.spots.is_empty());
        if let Some(spot) = &spot {
            let name = [spot.name.as_str(), spot.about.as_str()].into_iter().filter(|text| !text.is_empty()).collect::<Vec<_>>();
            ui.label(cx, ids!(cumulo_name)).set_text(cx, name.first().copied().unwrap_or_default());
            ui.label(cx, ids!(cumulo_about)).set_text(cx, name.get(1).copied().unwrap_or_default());
        }
        let heading = if on_places { "PLACES" } else { "WARNING" };
        set(cx, ids!(cumulo_back), &format!("←  {heading}"));

        let waits = spot.as_ref().is_some_and(|spot| self.waiting.iter().any(|(name, _)| *name == spot.id()));
        let note = match (self.note.as_str(), weather) {
            ("", None) if on_weather && waits => "Asking for the weather…".to_string(),
            ("", _) => String::new(),
            (note, Some(weather)) if on_weather => format!("{note} This was told {}.", ago(now - weather.measured)),
            (note, _) => note.to_string(),
        };
        show_note(cx, ui, ids!(cumulo_note), &note);

        see(cx, ids!(cumulo_scroll), on_weather);
        if on_weather {
            let first = self.shown == 0;
            see(cx, ids!(cumulo_first), !first);
            see(cx, ids!(cumulo_sheet), weather.is_some());
            if let Some(weather) = weather {
                let day = self.day.filter(|day| weather.days_from(now).iter().any(|one| one.time == *day));
                self.day = day;
                // The page is drawn anew when this changes, so the time counts in minutes.
                let sheet = Sheet { weather: weather.clone(), units, now: now / 60 * 60, day, source: self.source(weather, now) };
                if let Some(mut drawn) = ui.widget(cx, ids!(cumulo_sheet)).borrow_mut::<CumuloSheet>() {
                    drawn.show(cx, sheet);
                }
            }
        }

        see(cx, ids!(cumulo_finder), on_places);
        see(cx, ids!(cumulo_places_actions), on_places && self.found.is_none());
        let rows = if on_places { self.rows() } else { Vec::new() };
        let searching = self.waiting.iter().any(|(name, _)| name == "find") || self.typed.is_some();
        let empty = match &self.found {
            Some(_) if searching => "",
            Some((words, _)) if !words.is_empty() => "No place has this name.",
            _ => "Search for a town, or by its postal code. The first place in the list is the one on Home.",
        };
        see(cx, ids!(cumulo_empty), on_places && rows.is_empty());
        ui.label(cx, ids!(cumulo_empty_text)).set_text(cx, empty);
        see(cx, ids!(cumulo_list), on_places && !rows.is_empty());
        if let Some(mut list) = ui.widget(cx, ids!(cumulo_list)).borrow_mut::<SlateList>() {
            list.set_rows(cx, rows, place);
        }
        set(cx, ids!(cumulo_units), if units == Units::Metric { "UNITS: °C, KM/H" } else { "UNITS: °F, MPH" });

        see(cx, ids!(cumulo_warning), warning.is_some());
        if let (Some(warning), Some(weather)) = (warning, weather) {
            let local = weather.local(now);
            let moment = |time: i64| format!("{} {}", view::day_name(time, local), clock(time));
            let when = match (warning.from, warning.until) {
                (Some(from), Some(until)) => format!("{} to {}", moment(from), moment(until)),
                (None, Some(until)) => format!("Until {}", moment(until)),
                (Some(from), None) => format!("From {}", moment(from)),
                (None, None) => String::new(),
            };
            ui.label(cx, ids!(cumulo_warning_title)).set_text(cx, &warning.title);
            let parts = [when, unfolded(&warning.advice), unfolded(&warning.text), warning.area.clone(),
                "From the National Weather Service.".to_string()];
            let text = parts.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n\n");
            ui.label(cx, ids!(cumulo_warning_text)).set_text(cx, &text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::model::tests::sample;
    use super::*;

    fn place(name: &str, lat: f64, country: &str) -> Value {
        json!({"name": name, "about": "Somewhere", "lat": lat, "lon": 9.5, "country": country})
    }

    fn cumulo(name: &str) -> (Cumulo, PathBuf) {
        let folder = std::env::temp_dir().join(format!("tabula-cumulo-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        (Cumulo { folder: folder.join("cumulo"), again: Some(Instant::now() + PATIENCE), ..Cumulo::default() }, folder)
    }

    /// A forecast that was made a moment ago.
    fn fresh() -> Value {
        let mut answer = sample();
        let late = now() / 86_400 * 86_400 - super::model::tests::FRIDAY;
        answer["measured"] = json!(now());
        answer["offset"] = json!(0);
        for (list, names) in [("hours", &["time"][..]), ("days", &["time", "rise", "set"])] {
            for one in answer[list].as_array_mut().unwrap() {
                for name in names {
                    one[name] = json!(one[name].as_i64().unwrap() + late);
                }
            }
        }
        answer
    }

    #[test]
    fn places_and_forecasts_outlast_a_restart() {
        let (mut cumulo, data) = cumulo("keep");
        cumulo.spots.push(Spot::read(&place("Vaduz", 47.14, "LI")).unwrap());
        let id = cumulo.spots[0].id();
        assert_eq!(cumulo.slate(), "CUMULO\nOffline");
        cumulo.take_event(&json!({"event": "weather", "id": id, "answer": fresh()}));
        assert_eq!(cumulo.slate(), "CUMULO\n1°\nCloudy");
        let mut again = Cumulo::default();
        again.load(&data, Some("10001"));
        assert!(again.waiting.is_empty());
        assert_eq!((again.slate(), &again.spots), (cumulo.slate(), &cumulo.spots));
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn a_place_is_added_once_and_shown() {
        let (mut cumulo, data) = cumulo("add");
        for (name, lat) in [("Vaduz", 47.14), ("Zürich", 47.37), ("Vaduz", 47.14)] {
            cumulo.again = Some(Instant::now() + PATIENCE);
            let mut spot = Spot::read(&place(name, lat, "LI")).unwrap();
            spot.weather = Weather::from_value(&fresh());
            cumulo.page = Page::Places;
            cumulo.add(spot);
            assert_eq!((cumulo.page, cumulo.spots[cumulo.shown].name.as_str()), (Page::Weather, name));
        }
        assert_eq!((cumulo.spots.len(), cumulo.shown), (2, 0));
        assert!(Spot::read(&json!({"name": "Nowhere"})).is_none());
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn units_follow_the_country_until_they_are_chosen() {
        let mut cumulo = Cumulo::default();
        assert_eq!(cumulo.units(), Units::Imperial);
        cumulo.spots.push(Spot::read(&place("Vaduz", 47.14, "LI")).unwrap());
        assert_eq!(cumulo.units(), Units::Metric);
        cumulo.units = Some(Units::Imperial);
        assert_eq!(cumulo.units(), Units::Imperial);
    }

    #[test]
    fn a_failure_is_told_and_asked_again_later_and_later() {
        let (mut cumulo, _) = cumulo("fail");
        cumulo.spots.push(Spot::read(&place("Vaduz", 47.14, "LI")).unwrap());
        let id = cumulo.spots[0].id();
        let mut waits = Vec::new();
        for _ in 0..7 {
            cumulo.waiting.push((id.clone(), Instant::now()));
            cumulo.take_event(&json!({"event": "problem", "do": "weather", "id": id, "message": "There is no connection."}));
            assert!(cumulo.waiting.is_empty() && cumulo.again.is_some());
            waits.push(cumulo.pause.as_secs());
        }
        assert_eq!(waits, [60, 120, 240, 480, 960, 1800, 1800]);
        assert_eq!(cumulo.note, "There is no connection.");
        cumulo.refresh();
        assert!(cumulo.waiting.is_empty());
    }

    #[test]
    fn ages_are_told_in_words() {
        assert_eq!([30, 600, 7200, 300_000].map(ago), ["just now", "10 minutes ago", "2 hours ago", "3 days ago"]);
    }
}
