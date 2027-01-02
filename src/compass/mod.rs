//! Tabula Compass: maps, places and the way there.
//!
//! The map is live: its tiles, the places in it and the ways come from servers with the data of
//! OpenStreetMap. `scripts/compass-service.py` asks them, and the modem for the position, and speaks.
//! The shell paints the map. Without a connection, Compass goes on with the tiles that it has, and
//! with maps of whole regions that the phone has made itself, if the user got any.
//!
//! The servers learn which part of the map is shown, what is searched for, and where a way begins
//! and ends. The user can turn all of that off. What was searched for, and the exact position, is
//! never written down: only the tiles that were seen, and roughly where the map was last.

pub mod build;
mod draw;
mod facts;
mod guide;
mod kinds;
mod live;
mod online;
mod pbf;
mod region;
mod route;
mod search;
mod shape;
mod tiles;
pub mod view;

use crate::door;
use crate::list::{choose_tab, count, pointer, Press, shorten, show_note, Place as Scroll, Row, SlateList, Style};
use crate::service::Service;
use draw::{Ink, Line};
use facts::Facts;
use guide::{Fix, Guide, News};
use kinds::{GREEN, STREET_NAME};
use makepad_widgets::*;
use live::{Journey, Traffic};
use region::{Bounds, Feature, Region, Spot, STEPS};
use route::{Delays, Lane, Mode, Route, Turn, Wish, World};
use search::{Beside, Place};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use view::{CompassMap, MapAction, Marker};

/// The name of the place where the car stands.
const PARKED: &str = "Parked car";
const HELPER: &str = "compass-service.py";
/// How long the first tap on a button that needs two counts.
const SURE_FOR: Duration = Duration::from_secs(4);
/// After this time without a new one, a position is old.
const STALE: Duration = Duration::from_secs(8);
/// After so long without satellites, Compass offers another way.
const NO_SATELLITES: Duration = Duration::from_secs(8);
/// What lies over the map, so that a finger there does not move it.
const OVER_MAP: [&[LiveId]; 6] = [
    ids!(compass_closer),
    ids!(compass_farther),
    ids!(compass_locate),
    ids!(compass_banner),
    ids!(compass_speed),
    ids!(compass_card),
];

/// The traffic on the way is asked for this often.
const TRAFFIC_AGE: Duration = Duration::from_secs(4 * 60);
/// Another way has to save so many seconds to be worth a word.
const WORTH: f64 = 120.0;
/// Tiles that did not come are asked for again after this.
const TILES_AGAIN: Duration = Duration::from_secs(5);
/// Times are chosen in steps of so many seconds.
const TIME_STEP: i64 = 15 * 60;

/// What can be looked for with one tap.
const KINDS: [(&[LiveId], u8); 8] = [
    (ids!(compass_kind_fuel), kinds::FUEL),
    (ids!(compass_kind_charge), kinds::CHARGING),
    (ids!(compass_kind_food), kinds::FOOD),
    (ids!(compass_kind_parking), kinds::PARKING),
    (ids!(compass_kind_shop), kinds::SHOP),
    (ids!(compass_kind_cash), kinds::MONEY),
    (ids!(compass_kind_pharmacy), kinds::PHARMACY),
    (ids!(compass_kind_toilet), kinds::TOILET),
];

const LANES: [&[LiveId]; 8] = [
    ids!(compass_lane_0),
    ids!(compass_lane_1),
    ids!(compass_lane_2),
    ids!(compass_lane_3),
    ids!(compass_lane_4),
    ids!(compass_lane_5),
    ids!(compass_lane_6),
    ids!(compass_lane_7),
];

#[derive(Clone, Debug, Default, PartialEq)]
enum Screen {
    #[default]
    Map,
    Search,
    /// A place that was tapped or found.
    Place,
    /// The way there, before setting out.
    Way,
    Steps,
    Stops,
    /// What to avoid, and when to go.
    Options,
    Drive,
    /// Public transport: the journeys, one of them, and its parts.
    Transit,
    Journey,
    Legs,
    /// What leaves a station next.
    Board,
    Settings,
    /// Where the key for live traffic is typed.
    Key,
    Maps,
    /// The library: what there is within a region, or everywhere.
    Library(String),
    Region(String),
}

impl Screen {
    fn has_map(&self) -> bool {
        matches!(self, Screen::Map | Screen::Place | Screen::Way | Screen::Drive | Screen::Journey)
    }
}

/// A map on the phone, or one that is on its way.
#[derive(Clone, Debug, Default, PartialEq)]
struct Local {
    id: String,
    name: String,
    file: Option<String>,
    date: String,
    size: u64,
    part: u64,
    waiting: bool,
}

/// A region in the library.
#[derive(Clone, Debug, Default, PartialEq)]
struct Offer {
    id: String,
    name: String,
    within: String,
    /// How many smaller regions it has.
    parts: usize,
}

/// Which page of the library is there.
#[derive(Clone, Debug, Default, PartialEq)]
struct Page {
    within: String,
    words: String,
    /// The region around it.
    above: String,
}

/// What the library says about one region.
#[derive(Clone, Debug, Default, PartialEq)]
struct Details {
    id: String,
    size: u64,
    date: String,
    /// Why the phone cannot have it.
    refusal: String,
}

/// Where the user is, as far as it is known. Only ever held in memory.
#[derive(Clone, Copy)]
struct Here {
    fix: Fix,
    since: Instant,
}

/// A way that can be chosen.
struct Choice {
    route: Route,
    spots: Arc<Vec<Spot>>,
    traffic: Option<Traffic>,
}

impl Choice {
    fn new(route: Route) -> Self {
        Self { spots: Arc::new(route.spots.clone()), route, traffic: None }
    }

    fn seconds(&self) -> f64 {
        self.traffic.as_ref().map_or(self.route.time(), |traffic| traffic.seconds)
    }
}

/// Why ways are looked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Purpose {
    Plan,
    /// The same once more, now that it is known where the traffic stands.
    Detour,
    /// The user went another way, or changed the stops, on the way.
    Again,
    /// Whether there is a faster one now.
    Check,
}

/// The line of a way, its metres, and from where on it counts.
type Along = (Arc<Vec<Spot>>, Vec<f64>, f64);

/// Work that takes too long for the shell's own thread.
enum Job {
    Regions(Arc<Vec<Region>>),
    Search { words: String, near: Spot },
    /// What is at a spot, no farther away than some metres. On the live map, the folder of its tiles.
    Look { spot: Spot, reach: f64, zoom: f64, live: Option<PathBuf> },
    /// Places of a kind, near a spot or beside the rest of a way: its line, its metres, and from where on.
    Kind { kind: u8, near: Spot, along: Option<Along> },
    /// What is known about a place whose facts are missing.
    Facts(Place),
    Ways { wish: Wish, purpose: Purpose },
}

enum Answer {
    Found { words: String, places: Vec<Place> },
    Seen(Place),
    Kind { kind: u8, found: Vec<Beside> },
    Facts(Place),
    /// The address of a spot that was tapped.
    Address(Spot, Place),
    Ways { ways: Result<Vec<Route>, String>, mode: Mode, places: Vec<Spot>, purpose: Purpose },
}

/// What another app asks for.
#[derive(Debug, PartialEq)]
enum Request {
    Show,
    Spot(f64, f64, String),
    Words(String),
}

pub struct Compass {
    service: Service,
    folder: PathBuf,
    door: Option<Receiver<Request>>,
    open: bool,
    loaded: bool,
    /// Another app wants Compass on screen.
    wanted: bool,
    regions: Arc<Vec<Region>>,
    /// The files that `regions` were read from, and their sizes.
    files: Vec<(PathBuf, u64)>,
    regions_known: bool,
    jobs: Option<Sender<Job>>,
    answers: Option<Receiver<Answer>>,
    screen: Screen,
    /// Whether the map has shown anything yet.
    placed: bool,
    /// What the map shows as soon as it is on screen and knows its size.
    show_bounds: Option<Bounds>,
    /// The map follows the user.
    following: bool,
    here: Option<Here>,
    /// Where the phone points, from its sensors, in degrees from north.
    facing: Option<f64>,
    /// What the service says about the position.
    position_note: String,
    /// The position comes from the networks nearby.
    rough: bool,
    asked_position: Option<[bool; 3]>,
    /// The place on the card.
    place: Option<Place>,
    /// Where a route begins if it is not where the user is.
    start: Option<Place>,
    /// Where it leads, and the stops before that.
    goal: Option<Place>,
    stops: Vec<Place>,
    /// The stop that the buttons are for.
    stop: usize,
    /// The next place that is chosen becomes a stop.
    adding: bool,
    mode: Mode,
    no_tolls: bool,
    no_motorways: bool,
    no_ferries: bool,
    /// The ways to choose from, the one that was chosen, and whether the user did that.
    ways: Vec<Choice>,
    chosen: usize,
    picked: bool,
    routing: bool,
    /// When to leave or arrive, in seconds since 1970. None is now.
    time: Option<i64>,
    arrive: bool,
    /// Live traffic, with the user's own key.
    traffic: bool,
    key: String,
    /// The number of the last question to a server. Older answers do not count any more.
    asked: u64,
    waiting_live: bool,
    delays: Arc<Delays>,
    /// When the traffic was last asked for, and how far along the way that was.
    priced: Option<(Instant, f64)>,
    /// Ways that are compared with the one that is followed, and the one that is offered.
    rivals: Vec<Choice>,
    offer: Option<(Choice, f64)>,
    refused: Option<Instant>,
    /// Whether servers are asked. If not, only the maps on the phone count.
    online: bool,
    /// Whether the Wi-Fi networks nearby may tell where the phone is. Nobody has said so at first.
    nearby: Option<bool>,
    /// Since when the position is asked for.
    looking: Option<Instant>,
    /// Whether they could be reached the last time.
    connected: Option<bool>,
    /// Where the map was last, roughly, and its zoom.
    last_view: Option<(f64, f64, f64)>,
    /// Tiles that the map lacks, and when they were asked for.
    wanted_tiles: Vec<tiles::Key>,
    tiles_asked: Option<Instant>,
    tiles_came: bool,
    /// The number of the last question to a server, and what the open ones were about.
    question: u64,
    ways_asked: Option<(u64, Wish, Purpose)>,
    kind_asked: Option<(u64, u8, Spot, Option<Along>)>,
    place_asked: Option<(u64, Place)>,
    limits_asked: u64,
    /// What servers have answered.
    answered: Vec<Answer>,
    /// The way is looked for as soon as the position is known.
    when_here: bool,
    /// Public transport.
    journeys: Vec<Journey>,
    journey: usize,
    board: Vec<Value>,
    /// Places of this kind are listed.
    kind: Option<u8>,
    beside: Vec<Beside>,
    beside_way: bool,
    north_up: bool,
    /// Links for other apps: to call, to write, to read.
    errands: Vec<String>,
    /// The page that stays on screen although a new way is there.
    stay: Option<Screen>,
    /// A finger on the banner, which leads to the steps.
    banner: Press<()>,
    guide: Option<Guide>,
    /// A new route is on its way because the user left the old one.
    rerouting: bool,
    rerouted: Option<Instant>,
    arrived: bool,
    words: String,
    /// The field has the keyboard.
    typing: bool,
    found: Vec<Place>,
    searching: bool,
    saved: Vec<Place>,
    metric: bool,
    voice: bool,
    light: bool,
    maps: Vec<Local>,
    maps_known: bool,
    offers: Vec<Offer>,
    offers_of: Option<Page>,
    details: Option<Details>,
    /// How far the map is that is being made: its id, what is done, and how much of it.
    progress: Option<(String, String, u64, u64)>,
    note: String,
    sure: Option<Instant>,
    /// A request that waits for a yes to using mobile data.
    costly: Option<Value>,
    slate: String,
}

impl Default for Compass {
    fn default() -> Self {
        Self {
            service: Service::default(),
            folder: PathBuf::new(),
            door: None,
            open: false,
            loaded: false,
            wanted: false,
            regions: Arc::default(),
            files: Vec::new(),
            regions_known: false,
            jobs: None,
            answers: None,
            screen: Screen::Map,
            placed: false,
            show_bounds: None,
            following: false,
            here: None,
            facing: None,
            position_note: String::new(),
            rough: false,
            asked_position: None,
            place: None,
            start: None,
            goal: None,
            stops: Vec::new(),
            stop: 0,
            adding: false,
            mode: Mode::Car,
            no_tolls: false,
            no_motorways: false,
            no_ferries: false,
            ways: Vec::new(),
            chosen: 0,
            picked: false,
            routing: false,
            time: None,
            arrive: false,
            traffic: false,
            key: String::new(),
            asked: 0,
            waiting_live: false,
            delays: Arc::default(),
            priced: None,
            rivals: Vec::new(),
            offer: None,
            refused: None,
            online: true,
            nearby: None,
            looking: None,
            connected: None,
            last_view: None,
            wanted_tiles: Vec::new(),
            tiles_asked: None,
            tiles_came: false,
            question: 0,
            ways_asked: None,
            kind_asked: None,
            place_asked: None,
            limits_asked: 0,
            answered: Vec::new(),
            when_here: false,
            journeys: Vec::new(),
            journey: 0,
            board: Vec::new(),
            kind: None,
            beside: Vec::new(),
            beside_way: false,
            north_up: false,
            errands: Vec::new(),
            stay: None,
            banner: Press::default(),
            guide: None,
            rerouting: false,
            rerouted: None,
            arrived: false,
            words: String::new(),
            typing: false,
            found: Vec::new(),
            searching: false,
            saved: Vec::new(),
            metric: true,
            voice: true,
            light: false,
            maps: Vec::new(),
            maps_known: false,
            offers: Vec::new(),
            offers_of: None,
            details: None,
            progress: None,
            note: String::new(),
            sure: None,
            costly: None,
            slate: String::new(),
        }
    }
}

fn format_size(bytes: u64) -> String {
    match bytes {
        0..=999_999_999 => format!("{} MB", bytes.div_ceil(1_000_000)),
        _ => format!("{:.1} GB", bytes as f64 / 1e9),
    }
}

fn with_map<R>(ui: &WidgetRef, cx: &mut Cx, run: impl FnOnce(&mut CompassMap, &mut Cx) -> R) -> Option<R> {
    let map = ui.widget(cx, ids!(compass_map));
    let result = map.borrow_mut::<CompassMap>().map(|mut map| run(&mut map, cx));
    result
}

fn now() -> i64 {
    makepad_civil_time::now_secs()
}

/// A time of the day, for seconds since 1970.
fn clock(seconds: i64) -> String {
    let time = makepad_civil_time::local_or_utc(seconds);
    crate::format_clock_time(time.hour, time.minute)
}

/// Letters that a link cannot hold are written as numbers.
fn encoded(text: &str) -> String {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte);
    text.bytes().map(|byte| if plain(byte) { char::from(byte).to_string() } else { format!("%{byte:02X}") }).collect()
}

/// "Open until 6:00 PM", or the hours as they are if they are too strange.
fn open_now(facts: &Facts) -> String {
    let time = makepad_civil_time::local_now();
    let moment = (time.weekday(), time.hour * 60 + time.minute);
    facts::say(&facts.hours, moment, crate::format_clock_time).unwrap_or_else(|| facts.hours.clone())
}

fn with_dots(parts: impl IntoIterator<Item = String>) -> String {
    parts.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("  ·  ")
}

/// The arrows of a lane, for the banner.
fn lane_arrows(lane: &Lane) -> String {
    let arrows = [
        (route::AROUND, "↶"),
        (route::SHARP_LEFT, "↙"),
        (route::LEFT, "←"),
        (route::SLIGHT_LEFT, "↖"),
        (route::THROUGH, "↑"),
        (route::SLIGHT_RIGHT, "↗"),
        (route::RIGHT, "→"),
        (route::SHARP_RIGHT, "↘"),
    ];
    arrows.iter().filter(|(bit, _)| lane.arrows & bit != 0).map(|(_, arrow)| *arrow).collect()
}

fn as_value(place: &Place) -> Value {
    let (lat, lon) = place.spot.degrees();
    json!({"name": place.name, "detail": place.detail, "kind": place.kind, "lat": lat, "lon": lon})
}

fn from_value(value: &Value) -> Option<Place> {
    Some(Place {
        name: value["name"].as_str()?.to_string(),
        detail: value["detail"].as_str().unwrap_or_default().to_string(),
        kind: value["kind"].as_u64()? as u8,
        spot: Spot::from_degrees(value["lat"].as_f64()?, value["lon"].as_f64()?),
        facts: Facts::default(),
    })
}

fn shown_degrees(spot: Spot) -> String {
    let (lat, lon) = spot.degrees();
    format!("{lat:.5}, {lon:.5}")
}

/// "geo:51.5,-0.12?q=51.5,-0.12(Big Ben)" and the like.
fn read_link(link: &str) -> Option<Request> {
    let rest = link.strip_prefix("geo:")?;
    let (place, query) = rest.split_once('?').unwrap_or((rest, ""));
    let decoded = |text: &str| {
        let mut bytes = Vec::new();
        let mut rest = text.bytes();
        while let Some(byte) = rest.next() {
            let code = || {
                let digits = [rest.clone().next()?, rest.clone().nth(1)?];
                u8::from_str_radix(std::str::from_utf8(&digits).ok()?, 16).ok()
            };
            match (byte, if byte == b'%' { code() } else { None }) {
                (_, Some(code)) => {
                    bytes.push(code);
                    rest.nth(1);
                }
                (b'+', _) => bytes.push(b' '),
                _ => bytes.push(byte),
            }
        }
        String::from_utf8_lossy(&bytes).trim().to_string()
    };
    let degrees = |text: &str| {
        let mut parts = text.split(';').next()?.split(',').map(|part| part.trim().parse::<f64>().ok());
        let (lat, lon) = (parts.next()??, parts.next()??);
        (lat.abs() <= 90.0 && lon.abs() <= 180.0).then_some((lat, lon))
    };
    let words = query.split('&').find_map(|part| part.strip_prefix("q=")).map(decoded).filter(|words| !words.is_empty());
    if let Some(words) = words {
        let (spot, name) = words.split_once('(').unwrap_or((&words, ""));
        return Some(match degrees(spot) {
            Some((lat, lon)) => Request::Spot(lat, lon, name.trim_end_matches(')').trim().to_string()),
            None => Request::Words(words),
        });
    }
    let (lat, lon) = degrees(place)?;
    Some(Request::Spot(lat, lon, String::new()))
}

fn read_request(value: &Value) -> Result<Request, &'static str> {
    match value["uri"].as_str() {
        None => Ok(Request::Show),
        Some(link) => read_link(link).ok_or("This is not a link to a place."),
    }
}

/// What the map shows at a spot: a place under the fingertip, or the street beside it.
fn look(regions: &[Region], spot: Spot, reach: f64, zoom: f64) -> Place {
    let (x, y) = spot.tile(14);
    let mut best: Option<(f64, Place)> = None;
    for region in regions.iter().filter(|region| region.bounds.has(spot)) {
        let tile = region.tile(14, x, y).map(|bytes| Feature::read_all(&bytes)).unwrap_or_default();
        for feature in tile.iter().filter(|feature| feature.kind > kinds::LAST_LINE && zoom >= draw::shown_from(feature.kind)) {
            let Some(at) = feature.parts.first().and_then(|part| part.first()) else {
                continue;
            };
            let count = f64::from(1u32 << 14);
            let at = Spot::from_world(
                (f64::from(x) + f64::from(at.0) / STEPS) / count,
                (f64::from(y) + f64::from(at.1) / STEPS) / count,
            );
            // The name of a town or a park is large, but a shop is what the finger means.
            let wide = kinds::is_settlement(feature.kind) || feature.kind == GREEN;
            let far = at.distance(spot) * if wide { 1.6 } else { 1.0 };
            if far < reach && best.as_ref().is_none_or(|(least, _)| far < *least) {
                let kind = kinds::name_of(feature.kind);
                let name = region.text(feature.name);
                let (name, detail) = if name.is_empty() { (kind, "") } else { (name, kind) };
                let (name, detail, facts) = (name.to_string(), detail.to_string(), Facts::default());
                best = Some((far, Place { name, detail, kind: feature.kind, spot: at, facts }));
            }
        }
    }
    if let Some((_, mut place)) = best {
        if let Some((street, _)) = route::nearest_road(regions, place.spot).filter(|_| !kinds::is_settlement(place.kind)) {
            let between = if place.detail.is_empty() { "" } else { "  ·  " };
            place.detail += &format!("{between}{street}");
        }
        place.facts = search::facts_at(regions, place.kind, place.spot);
        return place;
    }
    let street = route::nearest_road(regions, spot).filter(|(_, far)| *far < 150.0);
    let (name, detail) = match street {
        Some((street, far)) if far < reach => (street, shown_degrees(spot)),
        Some((street, _)) => (format!("Near {street}"), shown_degrees(spot)),
        None => ("Chosen place".to_string(), shown_degrees(spot)),
    };
    Place { name, detail, kind: kinds::OTHER, spot, facts: Facts::default() }
}

/// The same on the live map.
fn look_live(folder: &Path, spot: Spot, reach: f64, zoom: f64) -> Place {
    let (x, y) = spot.tile(tiles::MOST_LEVEL);
    let key = (tiles::MOST_LEVEL, x, y);
    let tile = fs::read(tiles::path(folder, key)).ok().and_then(|bytes| tiles::read(&bytes));
    let place = tile.and_then(|tile| tiles::look(&tile, key, spot, reach, zoom));
    place.unwrap_or_else(|| Place {
        name: "Chosen place".to_string(), detail: shown_degrees(spot), kind: kinds::OTHER, spot, facts: Facts::default(),
    })
}

/// What a kind of place is called in a question to the service.
fn word_for(kind: u8) -> &'static str {
    match kind {
        kinds::FUEL => "fuel",
        kinds::CHARGING => "charging",
        kinds::FOOD => "food",
        kinds::PARKING => "parking",
        kinds::SHOP => "shop",
        kinds::MONEY => "cash",
        kinds::PHARMACY => "pharmacy",
        _ => "toilet",
    }
}

/// The countries of the zone that the clock is set to, and its largest town.
fn zone() -> Option<(String, Spot)> {
    let zone = std::env::var("TZ").ok().filter(|zone| zone.contains('/')).or_else(|| {
        let link = fs::read_link("/etc/localtime").ok()?;
        link.to_str()?.split_once("zoneinfo/").map(|(_, zone)| zone.to_string())
    })?;
    let table = fs::read_to_string("/usr/share/zoneinfo/zone1970.tab").ok()?;
    let row = table.lines().find(|row| !row.starts_with('#') && row.split('\t').nth(2) == Some(zone.as_str()))?;
    let mut parts = row.split('\t');
    Some((parts.next()?.to_string(), place_of_zone(parts.next()?)?))
}

/// "US" or "GB,GG,IM,JE": the largest country comes first.
fn counts_in_miles(countries: &str) -> bool {
    matches!(countries.split(',').next(), Some("US" | "GB" | "PR"))
}

/// What to show if Compass has never shown anything: the part of the world that the clock is set to.
fn first_look() -> (Spot, f64) {
    zone().map_or((Spot::from_degrees(25.0, 0.0), draw::LEAST_ZOOM), |(_, spot)| (spot, 6.0))
}

/// "+404251-0740023": degrees, minutes and perhaps seconds to the north and to the east.
fn place_of_zone(text: &str) -> Option<Spot> {
    let second = text.get(1..)?.find(['+', '-'])? + 1;
    let degrees = |part: &str, whole: usize| {
        let digits = part.get(1..)?;
        let number = |from: usize, to: usize| digits.get(from..to).map_or(Some(0.0), |digits| digits.parse::<f64>().ok());
        let value = digits.get(..whole)?.parse::<f64>().ok()? + number(whole, whole + 2)? / 60.0 + number(whole + 2, whole + 4)? / 3600.0;
        Some(if part.starts_with('-') { -value } else { value })
    };
    Some(Spot::from_degrees(degrees(&text[..second], 2)?, degrees(&text[second..], 3)?))
}

fn think(jobs: Receiver<Job>, answers: Sender<Answer>) {
    let mut world = World::default();
    let mut later: Option<Job> = None;
    while let Some(job) = later.take().or_else(|| jobs.recv().ok()) {
        let answer = match job {
            Job::Regions(new) => {
                world = World::new(new);
                continue;
            }
            Job::Search { words, near } => {
                // What was typed before the last letter does not count any more.
                later = jobs.try_recv().ok();
                if matches!(later, Some(Job::Search { .. })) {
                    continue;
                }
                let mut places = search::search(&world.regions, &words, near);
                if let Some(spot) = search::coordinates(&words) {
                    let name = shown_degrees(spot);
                    places.insert(0, Place { name, detail: "Coordinates".to_string(), kind: kinds::OTHER, spot, facts: Facts::default() });
                }
                Answer::Found { words, places }
            }
            Job::Look { spot, reach, zoom, live } => Answer::Seen(match live {
                Some(folder) => look_live(&folder, spot, reach, zoom),
                None => look(&world.regions, spot, reach, zoom),
            }),
            Job::Kind { kind, near, along } => {
                let found = match along {
                    Some((spots, metres, from)) => search::beside(&world.regions, kind, &spots, &metres, from),
                    None => {
                        let places = search::around(&world.regions, kind, near);
                        places.into_iter().map(|place| Beside { at: near.distance(place.spot), off: 0.0, place }).collect()
                    }
                };
                Answer::Kind { kind, found }
            }
            Job::Facts(mut place) => {
                place.facts = search::facts_at(&world.regions, place.kind, place.spot);
                Answer::Facts(place)
            }
            Job::Ways { wish, purpose } => {
                // Nobody chooses while driving.
                let others = purpose != Purpose::Again;
                let ways = world.routes(&wish, others);
                Answer::Ways { ways, mode: wish.mode, places: wish.places, purpose }
            }
        };
        if answers.send(answer).is_err() {
            return;
        }
        SignalToUI::set_ui_signal();
    }
}

/// A direction beside the icon on the Home slate.
fn two_lines(text: &str, width: usize) -> String {
    let Some((most, _)) = text.char_indices().nth(width) else { return text.to_string() };
    let end = text[..=most].rfind(' ').unwrap_or(most);
    format!("{}\n{}", &text[..end], shorten(text[end..].trim_start(), width))
}

impl Compass {
    /// Text for the Home slate.
    pub fn slate(&self) -> String {
        match &self.guide {
            Some(guide) if !guide.next().turn.arrives() => {
                format!("{}\n{}", guide::distance(guide.to_next(), self.metric), two_lines(&guide::line(guide.next()), 27))
            }
            Some(guide) => format!("COMPASS\n{} to go", guide::distance(guide.left(), self.metric)),
            None => "COMPASS\nMaps and directions".to_string(),
        }
    }

    /// Reads the saved places and settings.
    pub fn load(&mut self, data: &Path) {
        self.folder = data.join("compass");
        self.loaded = true;
        self.metric = !zone().is_some_and(|(countries, _)| counts_in_miles(&countries));
        let text = match fs::read_to_string(self.folder.join("compass.json")) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
            Err(error) => {
                log!("mobile-os-shell: Compass: {error}");
                return;
            }
        };
        match serde_json::from_str::<Value>(&text) {
            Ok(value) => {
                self.saved = value["saved"].as_array().into_iter().flatten().filter_map(from_value).collect();
                self.metric = value["metric"].as_bool().unwrap_or(self.metric);
                self.voice = value["voice"] != false;
                self.light = value["light"] == true;
                self.north_up = value["north_up"] == true;
                self.no_tolls = value["no_tolls"] == true;
                self.no_motorways = value["no_motorways"] == true;
                self.no_ferries = value["no_ferries"] == true;
                self.online = value["online"] != false;
                self.nearby = value["nearby"].as_bool();
                let view = &value["view"];
                self.last_view = view[0].as_f64().zip(view[1].as_f64()).zip(view[2].as_f64()).map(|((lat, lon), zoom)| (lat, lon, zoom));
                self.key = value["key"].as_str().unwrap_or_default().to_string();
                self.traffic = value["traffic"] == true && !self.key.is_empty();
            }
            Err(error) => log!("mobile-os-shell: Compass: {error}"),
        }
    }

    /// Only what the user has saved, the settings, and roughly where the map was.
    fn keep(&mut self) {
        let saved: Vec<Value> = self.saved.iter().map(as_value).collect();
        let value = json!({
            "saved": saved, "metric": self.metric, "voice": self.voice, "light": self.light, "north_up": self.north_up,
            "no_tolls": self.no_tolls, "no_motorways": self.no_motorways, "no_ferries": self.no_ferries,
            "online": self.online, "nearby": self.nearby, "view": self.last_view, "traffic": self.traffic, "key": self.key,
        });
        let part = self.folder.join("compass.part");
        let kept = fs::create_dir_all(&self.folder)
            .and_then(|()| fs::write(&part, value.to_string()))
            // The key is nobody else's business.
            .and_then(|()| fs::set_permissions(&part, std::os::unix::fs::PermissionsExt::from_mode(0o600)))
            .and_then(|()| fs::rename(&part, self.folder.join("compass.json")));
        if let Err(error) = kept {
            self.note = format!("This could not be kept: {error}");
        }
    }

    /// Lets other apps show a place.
    pub fn listen(&mut self) -> Result<(), String> {
        self.door = Some(door::listen("compass", read_request)?);
        Ok(())
    }

    /// Whether another app wants Compass on screen. Asked once.
    pub fn is_wanted(&mut self) -> bool {
        std::mem::take(&mut self.wanted)
    }

    /// Links that other apps should open now.
    pub fn take_errands(&mut self) -> Vec<String> {
        std::mem::take(&mut self.errands)
    }

    // The service

    fn keep_running(&mut self) -> Result<(), String> {
        let folder = self.folder.to_str().ok_or("The data folder has an unreadable name.")?;
        let shell = std::env::current_exe().map_err(|error| format!("The shell does not know its own file: {error}"))?;
        let shell = shell.to_str().ok_or("The shell's file has an unreadable name.")?;
        self.service.keep_running(HELPER, &[folder, shell])
    }

    fn ask(&mut self, request: Value) {
        if let Err(error) = self.keep_running().and_then(|()| self.service.ask(request)) {
            self.note = error;
        }
    }

    /// Sends a request that moves much data. The second time, it goes over mobile data too.
    fn ask_for_data(&mut self, mut request: Value) {
        self.note.clear();
        if self.costly.take().is_some_and(|costly| costly == request) {
            request["anyway"] = json!(true);
        }
        self.ask(request);
    }

    /// The satellites cost power, so they are asked only while somebody looks or is guided.
    fn mind_position(&mut self) {
        // The pages of a way need it as much as the map does.
        let needed = self.screen.has_map() || self.screen == Screen::Search || self.goal.is_some();
        let wanted = self.guide.is_some() || self.open && needed;
        let how = [wanted, self.online, self.nearby == Some(true)];
        if self.asked_position != Some(how) && (wanted || self.asked_position.is_some()) {
            self.asked_position = Some(how);
            self.looking = wanted.then(Instant::now);
            self.ask(json!({"do": "position", "on": wanted, "live": how[1], "rough": how[2]}));
            if !wanted {
                self.here = None;
                self.position_note.clear();
            }
        }
    }

    /// Whether it is time to ask if the Wi-Fi networks may help.
    fn offers_nearby(&self) -> bool {
        self.online && self.nearby.is_none() && self.here.is_none() && self.screen == Screen::Map
            && self.looking.is_some_and(|since| since.elapsed() >= NO_SATELLITES)
    }

    fn allow_nearby(&mut self, allowed: bool) {
        self.nearby = Some(allowed);
        self.note = if allowed {
            "Looking at the Wi-Fi networks nearby.".to_string()
        } else {
            "The satellites alone are used. You can change this under MORE.".to_string()
        };
        self.keep();
        self.mind_position();
    }

    // What servers know

    /// Whether the map is drawn from live tiles. Without a connection, a map of the region is better.
    fn has_live_map(&self, middle: Spot) -> bool {
        self.online && (self.connected != Some(false) || !self.regions.iter().any(|region| region.bounds.has(middle)))
    }

    /// Whether a server is asked, or the maps on the phone.
    fn asks_servers(&self) -> bool {
        self.online && (self.connected != Some(false) || self.regions.is_empty())
    }

    /// Asks a server. Returns the number that its answer will have.
    fn inquire(&mut self, mut request: Value) -> u64 {
        self.question += 1;
        request["id"] = json!(self.question);
        self.ask(request);
        self.question
    }

    fn tile_folder(&self) -> PathBuf {
        self.folder.join("tiles")
    }

    fn ask_for_tiles(&mut self) {
        self.tiles_asked = Some(Instant::now());
        let request = json!({"do": "tiles", "tiles": self.wanted_tiles});
        self.ask(request);
    }

    fn search(&mut self, words: String, near: Spot) {
        if search::coordinates(&words).is_some() || !self.asks_servers() {
            self.think(Job::Search { words, near });
            return;
        }
        // What is near comes first, for which the neighbourhood is enough.
        let (lat, lon) = near.degrees();
        self.inquire(json!({"do": "find", "words": words, "at": [(lat * 100.0).round() / 100.0, (lon * 100.0).round() / 100.0]}));
    }

    fn search_kind(&mut self, kind: u8, near: Spot, along: Option<Along>) {
        if !self.asks_servers() {
            self.think(Job::Kind { kind, near, along });
            return;
        }
        let mut request = json!({"do": "kind", "kind": word_for(kind)});
        match &along {
            Some((spots, metres, from)) => request["along"] = json!(online::rest_of(spots, metres, *from)),
            None => request["at"] = json!(near.degrees()),
        }
        let number = self.inquire(request);
        self.kind_asked = Some((number, kind, near, along));
    }

    /// Asks when a place is open and how to reach it, or which address a spot has.
    fn ask_about(&mut self, place: &Place) {
        if !self.asks_servers() || kinds::is_settlement(place.kind) || place.kind == STREET_NAME {
            return;
        }
        let what = if place.kind == kinds::OTHER { "here" } else { "facts" };
        let number = self.inquire(json!({"do": what, "name": place.name, "at": place.spot.degrees()}));
        self.place_asked = Some((number, place.clone()));
    }

    /// The speed signs on the way that is followed come after it.
    fn ask_limits(&mut self) {
        let Some(guide) = self.guide.as_ref().filter(|guide| guide.route.mode == Mode::Car && guide.route.limits.is_empty()) else {
            return;
        };
        if self.asks_servers() {
            let parts = online::parts_for_limits(&guide.route);
            self.limits_asked = self.inquire(json!({"do": "limits", "parts": parts}));
        }
    }

    /// Takes an answer of a server, or that there is none.
    fn take_word(&mut self, event: &Value) {
        let id = event["id"].as_u64().unwrap_or(0);
        let message = event["message"].as_str().map(str::to_string);
        match event["do"].as_str().unwrap_or_default() {
            "find" => {
                let words = event["words"].as_str().unwrap_or_default().to_string();
                if words != self.words.trim() {
                    return;
                }
                if let Some(message) = message {
                    self.searching = false;
                    if self.regions.is_empty() {
                        self.note = message;
                    } else {
                        let near = self.here.map_or(self.regions[0].bounds.middle(), |here| here.fix.spot);
                        self.think(Job::Search { words, near });
                    }
                    return;
                }
                self.answered.push(Answer::Found { words, places: online::places(&event["places"]) });
            }
            "kind" => {
                let Some((_, kind, near, along)) = self.kind_asked.take_if(|(number, ..)| *number == id) else {
                    return;
                };
                if let Some(message) = message {
                    if self.regions.is_empty() {
                        self.searching = false;
                        self.note = message;
                    } else {
                        self.think(Job::Kind { kind, near, along });
                    }
                    return;
                }
                let places = event["places"].as_array().into_iter().flatten().filter_map(|value| online::tagged_place(value, kind));
                let found = match along {
                    Some((spots, metres, from)) => online::beside(places.collect(), &spots, &metres, from),
                    None => {
                        let mut found: Vec<_> = places.map(|place| Beside { at: near.distance(place.spot), off: 0.0, place }).collect();
                        found.sort_by(|a, b| a.at.total_cmp(&b.at));
                        found
                    }
                };
                self.answered.push(Answer::Kind { kind, found });
            }
            "facts" | "here" => {
                let Some((_, place)) = self.place_asked.take_if(|(number, _)| *number == id) else {
                    return;
                };
                if event["do"] == "facts" {
                    self.answered.push(Answer::Facts(Place { facts: online::facts(&event["tags"]), ..place }));
                } else if let Some(address) = online::address(&event["place"]) {
                    self.answered.push(Answer::Address(place.spot, address));
                }
            }
            "ways" => {
                let Some((_, wish, purpose)) = self.ways_asked.take_if(|(number, ..)| *number == id) else {
                    return;
                };
                let ways = match (message, event["code"].as_u64()) {
                    (Some(_), _) if !self.regions.is_empty() => {
                        self.think(Job::Ways { wish, purpose });
                        return;
                    }
                    (Some(message), _) => Err(message),
                    (None, Some(code)) => Err(online::refusal(code, wish.mode)),
                    (None, None) => online::ways(&event["answer"], wish.mode),
                };
                self.answered.push(Answer::Ways { ways, mode: wish.mode, places: wish.places, purpose });
            }
            "limits" if id == self.limits_asked => {
                let (first, metric) = (event["first"].as_u64().unwrap_or(0) as usize, self.metric);
                if let Some(guide) = &mut self.guide {
                    online::add_limits(&mut guide.route, first, &event["limits"], metric);
                }
            }
            _ => {}
        }
    }

    fn say(&mut self, words: String) {
        if self.voice {
            self.ask(json!({"do": "say", "words": words}));
        }
    }

    fn follow_service(&mut self) -> bool {
        let (events, stopped) = self.service.events();
        let changed = !events.is_empty() || stopped;
        for event in events {
            let text = |name: &str| event[name].as_str().unwrap_or_default().to_string();
            let number = |name: &str| event[name].as_u64().unwrap_or(0);
            match event["event"].as_str().unwrap_or_default() {
                "fix" => {
                    let (Some(lat), Some(lon)) = (event["lat"].as_f64(), event["lon"].as_f64()) else {
                        continue;
                    };
                    let fix = Fix {
                        spot: Spot::from_degrees(lat, lon),
                        accuracy: event["accuracy"].as_f64().unwrap_or(30.0),
                        speed: event["speed"].as_f64().unwrap_or(0.0),
                        heading: event["heading"].as_f64(),
                    };
                    if self.here.replace(Here { fix, since: Instant::now() }).is_none() {
                        // The note said that the position is not known.
                        self.note.clear();
                    }
                    self.position_note.clear();
                    self.rough = event["rough"] == true;
                    let waited = self.screen == Screen::Place && self.goal == self.place;
                    if std::mem::take(&mut self.when_here) && waited {
                        self.look_for_ways(Purpose::Plan);
                    }
                    // A street further off would only look like a wrong turn.
                    if !self.rough {
                        self.guide_on(&fix);
                    }
                }
                "position" => self.position_note = text("message"),
                "facing" => self.facing = event["heading"].as_f64(),
                "maps" => {
                    let local = |value: &Value| {
                        let text = |name: &str| value[name].as_str().unwrap_or_default().to_string();
                        Some(Local {
                            id: value["id"].as_str()?.to_string(),
                            name: text("name"),
                            file: value["file"].as_str().map(str::to_string),
                            date: text("date"),
                            size: value["size"].as_u64().unwrap_or(0),
                            part: value["part"].as_u64().unwrap_or(0),
                            waiting: value["waiting"] == true,
                        })
                    };
                    self.maps = event["maps"].as_array().into_iter().flatten().filter_map(local).collect();
                    self.maps_known = true;
                    if !self.is_busy() {
                        self.progress = None;
                    }
                    self.open_regions();
                }
                "library" => {
                    let offer = |value: &Value| {
                        Some(Offer {
                            id: value["id"].as_str()?.to_string(),
                            name: value["name"].as_str()?.to_string(),
                            within: value["within"].as_str().unwrap_or_default().to_string(),
                            parts: value["parts"].as_u64().unwrap_or(0) as usize,
                        })
                    };
                    self.offers = event["regions"].as_array().into_iter().flatten().filter_map(offer).collect();
                    self.offers_of = Some(Page { within: text("within"), words: text("words"), above: text("above") });
                }
                "region" => {
                    self.details =
                        Some(Details { id: text("id"), size: number("size"), date: text("date"), refusal: text("refusal") });
                }
                "progress" => self.progress = Some((text("id"), text("stage"), number("done"), number("size"))),
                "price" if event["id"] == self.asked => self.take_price(event["way"].as_u64().unwrap_or(0) as usize, &event),
                "journeys" if event["id"] == self.asked => {
                    self.waiting_live = false;
                    self.journeys = event["journeys"].as_array().into_iter().flatten().filter_map(Journey::read).collect();
                }
                "board" if event["id"] == self.asked => {
                    self.waiting_live = false;
                    self.board = event["departures"].as_array().cloned().unwrap_or_default();
                }
                "silent" if event["id"] == self.asked => {
                    self.waiting_live = false;
                    // On the way, the next answer may come, and the old one is still better than a word about it.
                    if self.guide.is_none() {
                        self.note = text("message");
                    }
                }
                "price" | "journeys" | "board" | "silent" => {}
                "tiles" => self.tiles_came = true,
                "online" => self.connected = event["is"].as_bool(),
                "word" => self.take_word(&event),
                "metered" => {
                    self.costly = Some(event["request"].clone());
                    self.note = "This would use mobile data. Tap again to go on.".to_string();
                }
                "got" => self.note = format!("{} is ready.", text("name")),
                "problem" => self.note = text("message"),
                other => log!("mobile-os-shell: Compass: unknown event {other}"),
            }
        }
        if stopped {
            self.progress = None;
            self.asked_position = None;
            self.tiles_asked = None;
            (self.searching, self.rerouting) = (false, false);
            self.routing &= self.ways_asked.take().is_none();
            self.maps.iter_mut().for_each(|map| map.waiting = false);
        }
        changed
    }

    fn is_busy(&self) -> bool {
        self.maps.iter().any(|map| map.waiting)
    }

    /// Opens the map files that are there now.
    fn open_regions(&mut self) {
        let size = |path: &Path| fs::metadata(path).map_or(0, |file| file.len());
        let files: Vec<_> = self
            .maps
            .iter()
            .filter_map(|map| {
                let path = self.folder.join(map.file.as_ref()?);
                let size = size(&path);
                Some((path, size))
            })
            .collect();
        if self.regions_known && files == self.files {
            return;
        }
        let mut regions = Vec::new();
        for (path, _) in &files {
            match Region::open(path) {
                Ok(region) => regions.push(region),
                Err(error) => {
                    log!("mobile-os-shell: Compass: {}: {error}", path.display());
                    let old = error.kind() == std::io::ErrorKind::Unsupported;
                    self.note = if old {
                        "An older Compass made a map that is here. Delete it and get it again."
                    } else {
                        "A map cannot be read. Delete it and get it again."
                    }
                    .to_string();
                }
            }
        }
        self.files = files;
        self.regions = Arc::new(regions);
        self.regions_known = false;
        self.think(Job::Regions(self.regions.clone()));
    }

    // Places and ways

    fn think(&mut self, job: Job) {
        if self.jobs.is_none() {
            let (sender, jobs) = mpsc::channel();
            let (answers, receiver) = mpsc::channel();
            let started = std::thread::Builder::new().name("compass-ways".to_string()).spawn(move || think(jobs, answers));
            if let Err(error) = started {
                self.note = format!("Compass cannot think: {error}");
                return;
            }
            self.jobs = Some(sender);
            self.answers = Some(receiver);
            if !matches!(job, Job::Regions(_)) {
                self.think(Job::Regions(self.regions.clone()));
            }
        }
        if self.jobs.as_ref().is_some_and(|jobs| jobs.send(job).is_err()) {
            self.jobs = None;
            (self.routing, self.rerouting, self.searching) = (false, false, false);
            self.note = "Something went wrong. Try again.".to_string();
        }
    }

    /// Where the next route begins, and where the user is going already.
    fn origin(&self) -> Option<(Spot, Option<f64>)> {
        match &self.start {
            Some(start) => Some((start.spot, None)),
            None => self.here.map(|here| (here.fix.spot, here.fix.heading.filter(|_| here.fix.speed > 2.0))),
        }
    }

    fn way(&self) -> Option<&Choice> {
        self.ways.get(self.chosen)
    }

    /// What is asked of a way from some spot over the stops to the goal.
    fn wish(&self, from: Spot, heading: Option<f64>) -> Option<Wish> {
        let goal = self.goal.as_ref()?.spot;
        let places = [from].into_iter().chain(self.stops.iter().map(|stop| stop.spot)).chain([goal]).collect();
        Some(Wish {
            mode: self.mode,
            places,
            heading,
            no_tolls: self.no_tolls,
            no_motorways: self.no_motorways,
            no_ferries: self.no_ferries,
            delays: if self.traffic { self.delays.clone() } else { Arc::default() },
        })
    }

    fn find_way(&mut self, mode: Mode) {
        self.mode = mode;
        self.look_for_ways(Purpose::Plan);
    }

    fn look_for_ways(&mut self, purpose: Purpose) {
        if purpose == Purpose::Plan {
            self.note.clear();
            self.picked = false;
        }
        let origin = if self.guide.is_some() {
            self.here.map(|here| (here.fix.spot, here.fix.heading.filter(|_| here.fix.speed > 2.0)))
        } else {
            self.origin()
        };
        let Some((from, heading)) = origin else {
            self.note = "Looking for your position. The way comes as soon as it is known, which is soonest outdoors. To begin \
                         somewhere else, tap that place on the map and choose START HERE."
                .to_string();
            self.when_here = purpose == Purpose::Plan;
            return;
        };
        if let Some(wish) = self.wish(from, heading) {
            self.routing |= purpose == Purpose::Plan;
            if !self.asks_servers() {
                self.think(Job::Ways { wish, purpose });
                return;
            }
            // Nobody chooses while driving.
            let number = self.inquire(json!({"do": "ways", "question": online::question(&wish, purpose != Purpose::Again)}));
            self.ways_asked = Some((number, wish, purpose));
        }
    }

    /// Something about the way was changed.
    fn change_way(&mut self) {
        if self.guide.is_some() {
            self.rerouting = true;
            self.look_for_ways(Purpose::Again);
        } else if self.goal.is_some() && !self.ways.is_empty() {
            self.look_for_ways(Purpose::Plan);
        }
    }

    // Traffic and public transport

    /// Asks how long ways take at the moment.
    fn ask_prices(&mut self, ways: Vec<Vec<Spot>>) {
        self.asked += 1;
        self.waiting_live = true;
        let degrees = |spot: &Spot| {
            let (lat, lon) = spot.degrees();
            json!([(lat * 1e6).round() / 1e6, (lon * 1e6).round() / 1e6])
        };
        let ways: Vec<Vec<Value>> = ways.iter().map(|way| way.iter().map(degrees).collect()).collect();
        let time = self.time.filter(|time| !self.arrive && *time > now() && self.guide.is_none());
        self.ask(json!({"do": "price", "id": self.asked, "ways": ways, "key": self.key, "time": time}));
    }

    fn has_traffic(&self) -> bool {
        self.traffic && self.mode == Mode::Car
    }

    fn take_price(&mut self, number: usize, event: &Value) {
        let Some(traffic) = Traffic::read(event) else {
            return;
        };
        let mut delays = (*self.delays).clone();
        if let Some(guide) = &self.guide {
            let done = self.priced.map_or(0.0, |(_, done)| done);
            if number == 0 {
                traffic.note(&guide.route, done, &mut delays);
                if let Some(way) = self.ways.get_mut(self.chosen) {
                    way.traffic = Some(traffic);
                }
            } else if let Some(rival) = self.rivals.get_mut(number - 1) {
                traffic.note(&rival.route, 0.0, &mut delays);
                rival.traffic = Some(traffic);
            }
            self.delays = Arc::new(delays);
            if number >= self.rivals.len() {
                self.waiting_live = false;
                self.compare_rivals();
            }
            return;
        }
        let Some(way) = self.ways.get_mut(number) else {
            return;
        };
        traffic.note(&way.route, 0.0, &mut delays);
        way.traffic = Some(traffic);
        self.delays = Arc::new(delays);
        if self.ways.iter().any(|way| way.traffic.is_none()) {
            return;
        }
        self.waiting_live = false;
        let fastest = (0..self.ways.len()).min_by(|a, b| self.ways[*a].seconds().total_cmp(&self.ways[*b].seconds()));
        if let Some(fastest) = fastest.filter(|_| !self.picked) {
            self.chosen = fastest;
        }
        // Now that it is known where the traffic stands, there may be a way around it. Asked once.
        let slow = self.way().and_then(|way| way.traffic.as_ref()).is_some_and(|traffic| traffic.delay > WORTH || traffic.closed());
        if slow && self.priced.is_none() && !self.picked && !self.asks_servers() {
            self.priced = Some((Instant::now(), 0.0));
            self.look_for_ways(Purpose::Detour);
        }
    }

    /// Whether one of the other ways is faster than the one that is followed.
    fn compare_rivals(&mut self) {
        let Some(now) = self.way().and_then(|way| way.traffic.as_ref()).map(|traffic| traffic.seconds) else {
            return;
        };
        let rivals = std::mem::take(&mut self.rivals);
        let best = rivals.into_iter().filter(|way| way.traffic.is_some()).min_by(|a, b| a.seconds().total_cmp(&b.seconds()));
        let Some(best) = best.filter(|best| now - best.seconds() > WORTH) else {
            self.offer = None;
            return;
        };
        let saved = now - best.seconds();
        // What was refused is not offered again and again.
        if self.refused.is_some_and(|when| when.elapsed() < TRAFFIC_AGE * 3) {
            return;
        }
        if self.offer.is_none() {
            self.say(format!("There is a faster way now. It saves {}.", guide::duration(saved).replace("min", "minutes")));
        }
        self.offer = Some((best, saved));
    }

    fn take_offer(&mut self) {
        let Some((choice, _)) = self.offer.take() else {
            return;
        };
        if let Some(guide) = &mut self.guide {
            guide.change_to(choice.route.clone());
            self.priced = Some((Instant::now(), 0.0));
            self.ways = vec![choice];
            self.chosen = 0;
            self.ask_limits();
        }
    }

    /// The seconds to the goal, with the traffic that was there when it was last asked for.
    fn seconds_left(&self, guide: &Guide) -> f64 {
        let usual = guide.seconds_left();
        let traffic = self.way().and_then(|way| way.traffic.as_ref()).zip(self.priced);
        traffic.map_or(usual, |(traffic, (_, done))| {
            let then = (guide.route.time() - guide.route.seconds_at(done)).max(1.0);
            usual * (traffic.seconds / then).clamp(0.3, 20.0)
        })
    }

    /// Once a second on the way: is it time to look at the traffic again?
    fn mind_traffic(&mut self) {
        let old = self.priced.is_none_or(|(when, _)| when.elapsed() >= TRAFFIC_AGE);
        let worth = self.guide.as_ref().is_some_and(|guide| guide.on_route && guide.left() > 1_000.0);
        if old && worth && self.has_traffic() && !self.arrived && !self.rerouting && self.offer.is_none() {
            self.priced = Some((Instant::now(), self.guide.as_ref().map_or(0.0, |guide| guide.done)));
            self.look_for_ways(Purpose::Check);
        }
    }

    fn ask_transit(&mut self) {
        self.note.clear();
        self.journeys.clear();
        self.journey = 0;
        self.screen = Screen::Transit;
        if !self.online {
            return;
        }
        let Some((from, _)) = self.origin() else {
            self.note = "Your position is not known yet. Tap a place on the map and choose START HERE.".to_string();
            return;
        };
        let Some(goal) = self.goal.as_ref().map(|goal| goal.spot) else {
            return;
        };
        self.asked += 1;
        self.waiting_live = true;
        let degrees = |spot: Spot| json!([spot.degrees().0, spot.degrees().1]);
        let request = json!({
            "do": "transit", "id": self.asked, "from": degrees(from), "to": degrees(goal), "time": self.time, "arrive": self.arrive,
        });
        self.ask(request);
    }

    fn ask_board(&mut self) {
        self.note.clear();
        self.board.clear();
        self.screen = Screen::Board;
        let Some(place) = self.place.as_ref().filter(|_| self.online).map(|place| place.spot.degrees()) else {
            return;
        };
        self.asked += 1;
        self.waiting_live = true;
        self.ask(json!({"do": "board", "id": self.asked, "at": [place.0, place.1]}));
    }

    fn take_answers(&mut self, cx: &mut Cx, ui: &WidgetRef) -> bool {
        let mut answers = std::mem::take(&mut self.answered);
        answers.extend(self.answers.iter().flat_map(|answers| answers.try_iter()));
        let changed = !answers.is_empty();
        for answer in answers {
            match answer {
                Answer::Found { words, places } => {
                    if words == self.words.trim() {
                        self.searching = false;
                        // What the user has saved comes first.
                        let typed = search::fold(&words);
                        let mut found: Vec<_> = self.saved.iter().filter(|place| search::fold(&place.name).starts_with(&typed)).cloned().collect();
                        found.extend(places);
                        self.found = found;
                    }
                }
                Answer::Seen(place) => {
                    if matches!(self.screen, Screen::Map | Screen::Place) {
                        if place.facts == Facts::default() {
                            self.ask_about(&place);
                        }
                        self.place = Some(place);
                        self.screen = Screen::Place;
                    }
                }
                Answer::Address(spot, address) => {
                    if let Some(known) = self.place.as_mut().filter(|known| known.spot == spot && known.kind == kinds::OTHER) {
                        // Only what nobody has named yet.
                        if known.name == "Chosen place" || address.spot.distance(spot) < 60.0 && known.name.starts_with("Near ") || known.detail.is_empty() {
                            (known.name, known.detail) = (address.name, address.detail);
                        }
                    }
                }
                Answer::Kind { kind, found } => {
                    if self.kind == Some(kind) {
                        self.searching = false;
                        self.beside = found;
                    }
                }
                Answer::Facts(place) => {
                    if let Some(known) = self.place.as_mut().filter(|known| known.spot == place.spot && known.name == place.name) {
                        known.facts = place.facts;
                    }
                }
                Answer::Ways { ways, mode, places, purpose } => self.take_ways(cx, ui, ways, mode, &places, purpose),
            }
        }
        changed
    }

    fn take_ways(&mut self, cx: &mut Cx, ui: &WidgetRef, ways: Result<Vec<Route>, String>, mode: Mode, places: &[Spot], purpose: Purpose) {
        // Something else was wished for since.
        let wished = self.wish(places.first().copied().unwrap_or_default(), None);
        if mode != self.mode || wished.is_none_or(|wish| wish.places != places) {
            return;
        }
        match purpose {
            Purpose::Again => {
                self.rerouting = false;
                let metric = self.metric;
                match ways {
                    // The user may have stopped in the meantime.
                    Ok(mut ways) if self.guide.is_some() && !ways.is_empty() => {
                        let choice = Choice::new(ways.swap_remove(0));
                        self.guide = Some(Guide::new(choice.route.clone(), metric));
                        self.ways = vec![choice];
                        (self.chosen, self.offer, self.priced) = (0, None, None);
                        if self.screen == Screen::Way {
                            self.screen = Screen::Drive;
                        }
                        self.ask_limits();
                    }
                    Err(error) if self.stops.is_empty() => log!("mobile-os-shell: Compass: no other way: {error}"),
                    Err(error) => self.note = error,
                    _ => {}
                }
            }
            Purpose::Check => {
                let Some(guide) = self.guide.as_ref().filter(|_| self.has_traffic()) else {
                    return;
                };
                let done = guide.done;
                let rest = guide.route.part(done, guide.route.length());
                let roads: std::collections::HashSet<_> = guide.route.roads.iter().map(|(_, road)| *road).collect();
                // One that is the same but for a corner is not another way.
                let differs = |route: &Route| {
                    let other: Vec<_> = route.roads.iter().filter(|(_, road)| !roads.contains(road)).collect();
                    other.len() > 2 && route::shared_part(&guide.route, route) < 0.97
                };
                self.rivals = ways.unwrap_or_default().into_iter().filter(differs).take(2).map(Choice::new).collect();
                self.priced = Some((Instant::now(), done));
                let asked = [rest].into_iter().chain(self.rivals.iter().map(|way| way.route.spots.clone())).collect();
                self.ask_prices(asked);
            }
            Purpose::Plan | Purpose::Detour => {
                if purpose == Purpose::Plan && !std::mem::take(&mut self.routing) || self.guide.is_some() {
                    return;
                }
                let routes = match ways {
                    Ok(routes) => routes,
                    Err(error) => {
                        if purpose == Purpose::Plan {
                            self.ways.clear();
                            self.note = error;
                            if self.screen == Screen::Way {
                                self.screen = Screen::Place;
                                self.place = self.goal.clone();
                            }
                        }
                        return;
                    }
                };
                if purpose == Purpose::Plan {
                    self.priced = None;
                    self.screen = self.stay.take().unwrap_or(Screen::Way);
                }
                self.ways = routes.into_iter().map(Choice::new).collect();
                self.chosen = 0;
                self.following = false;
                self.show_all_ways(cx, ui);
                if self.has_traffic() {
                    let ways = self.ways.iter().map(|way| way.route.spots.clone()).collect();
                    self.ask_prices(ways);
                }
            }
        }
    }

    fn show_all_ways(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let mut bounds = Bounds::NOTHING;
        for way in &self.ways {
            bounds.add(way.route.bounds.from);
            bounds.add(way.route.bounds.to);
        }
        if bounds != Bounds::NOTHING {
            with_map(ui, cx, |map, cx| map.fit(cx, bounds));
        }
    }

    fn set_out(&mut self) {
        let Some(route) = self.way().map(|way| way.route.clone()) else {
            return;
        };
        if self.start.is_some() {
            self.note = "This way begins somewhere else. Clear the start to be guided from where you are.".to_string();
            return;
        }
        let guide = Guide::new(route, self.metric);
        let greeting = guide.greeting();
        self.guide = Some(guide);
        (self.screen, self.following, self.arrived) = (Screen::Drive, true, false);
        // The traffic of the plan still holds for the beginning.
        self.priced = self.way().and_then(|way| way.traffic.as_ref()).map(|_| (Instant::now(), 0.0));
        (self.offer, self.refused, self.time) = (None, None, None);
        self.note.clear();
        self.say(greeting);
        self.ask_limits();
    }

    fn end_drive(&mut self) {
        self.guide = None;
        self.forget_way();
        self.rerouting = false;
        self.arrived = false;
        self.place = None;
        self.screen = Screen::Map;
        self.following = true;
    }

    fn forget_way(&mut self) {
        self.ways.clear();
        self.rivals.clear();
        self.journeys.clear();
        self.stops.clear();
        (self.goal, self.start, self.offer, self.priced, self.time) = (None, None, None, None, None);
        (self.chosen, self.adding, self.routing, self.arrive) = (0, false, false, false);
        self.delays = Arc::default();
    }

    /// Puts a place before the goal.
    fn add_stop(&mut self, place: Place) {
        if self.stops.len() >= 9 {
            self.note = "Nine stops are the most.".to_string();
            return;
        }
        self.stops.push(place);
        // Where it makes the way longest the least.
        let from = self.origin().map(|(from, _)| from).unwrap_or_default();
        if let Some(goal) = &self.goal {
            let places: Vec<Spot> = [from].into_iter().chain(self.stops.iter().map(|stop| stop.spot)).chain([goal.spot]).collect();
            let new = self.stops.len() - 1;
            let detour = |at: usize| {
                let (before, after) = (places[at], if at == new { goal.spot } else { places[at + 1] });
                before.distance(places[new + 1]) + places[new + 1].distance(after) - before.distance(after)
            };
            let best = (0..=new).min_by(|a, b| detour(*a).total_cmp(&detour(*b))).unwrap_or(new);
            let stop = self.stops.remove(new);
            self.stops.insert(best, stop);
            self.stop = best;
        }
        self.adding = false;
        self.place = None;
        self.screen = if self.guide.is_some() { Screen::Drive } else { Screen::Way };
        self.following = self.guide.is_some();
        self.change_way();
    }

    /// Takes the next position on the way.
    fn guide_on(&mut self, fix: &Fix) {
        let Some(guide) = self.guide.as_mut().filter(|_| !self.arrived) else {
            return;
        };
        for news in guide.follow(fix) {
            match news {
                News::Say(words) => self.say(words),
                News::Arrived => {
                    self.arrived = true;
                    self.say("You have arrived.".to_string());
                    if !self.open {
                        self.end_drive();
                    }
                    return;
                }
                News::Stop(_) => {
                    if !self.stops.is_empty() {
                        let stop = self.stops.remove(0);
                        self.say(format!("You have reached {}.", stop.name));
                    }
                }
                News::Lost => {
                    let pause = self.rerouted.is_some_and(|when| when.elapsed() < Duration::from_secs(6));
                    if !self.rerouting && !pause {
                        self.rerouting = true;
                        self.rerouted = Some(Instant::now());
                        self.look_for_ways(Purpose::Again);
                    }
                }
            }
        }
    }

    // Opening and leaving

    pub fn open(&mut self, cx: &mut Cx, ui: &WidgetRef, data: &Path) {
        if !self.loaded {
            self.load(data);
        }
        self.open = true;
        self.note.clear();
        self.sure = None;
        if let Err(error) = self.keep_running() {
            self.note = error;
        }
        if self.guide.is_some() {
            self.screen = Screen::Drive;
        }
        self.show(cx, ui, Scroll::Keep);
    }

    /// The shell shows something else. Guidance and downloads go on.
    pub fn leave(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        self.open = false;
        self.costly = None;
        if self.arrived {
            self.end_drive();
        }
        // What was looked for is nobody's business later.
        if self.guide.is_none() {
            self.clear_words(cx, ui);
            if self.screen == Screen::Search {
                self.screen = Screen::Map;
            }
        }
        let view = with_map(ui, cx, |map, _| (map.middle().degrees(), map.view().zoom)).filter(|_| self.placed);
        if let Some(((lat, lon), zoom)) = view {
            // Enough to begin there again, and not enough to tell a house.
            let rough = |value: f64| (value * 100.0).round() / 100.0;
            let view = Some((rough(lat), rough(lon), zoom.clamp(draw::LEAST_ZOOM, 13.0).round()));
            if self.last_view != view {
                self.last_view = view;
                self.keep();
            }
        }
        with_map(ui, cx, |map, cx| map.rest(cx));
        self.mind_position();
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Goes back one page. Returns false if there was none to leave.
    pub fn back(&mut self, cx: &mut Cx, ui: &WidgetRef) -> bool {
        self.note.clear();
        self.sure = None;
        self.costly = None;
        cx.set_key_focus(Area::Empty);
        match self.screen.clone() {
            Screen::Map => return false,
            // Guidance goes on. END ends it.
            Screen::Drive => return false,
            Screen::Search => {
                self.clear_words(cx, ui);
                self.screen = self.before_adding();
            }
            Screen::Place => {
                self.place = None;
                let listed = !self.words.is_empty() || self.kind.is_some();
                self.screen = if listed { Screen::Search } else { self.before_adding() };
            }
            Screen::Way | Screen::Transit => {
                self.ways.clear();
                self.journeys.clear();
                self.place = self.goal.take();
                self.stops.clear();
                self.screen = Screen::Place;
            }
            Screen::Steps | Screen::Stops | Screen::Options => {
                self.screen = if self.guide.is_some() { Screen::Drive } else { Screen::Way };
            }
            Screen::Journey => self.screen = Screen::Transit,
            Screen::Legs => self.screen = Screen::Journey,
            Screen::Board => self.screen = Screen::Place,
            Screen::Key => self.screen = Screen::Settings,
            Screen::Settings => self.screen = Screen::Map,
            Screen::Maps => {
                let first = self.regions.is_empty();
                self.screen = if first { Screen::Map } else { Screen::Settings };
            }
            Screen::Library(within) if within.is_empty() => {
                self.clear_words(cx, ui);
                self.screen = Screen::Maps;
            }
            Screen::Library(within) => {
                self.clear_words(cx, ui);
                let above = self.offers_of.as_ref().filter(|of| of.within == within).map(|of| of.above.clone());
                self.browse(above.unwrap_or_default());
            }
            Screen::Region(_) => {
                self.screen = match &self.offers_of {
                    Some(page) => Screen::Library(page.within.clone()),
                    None => Screen::Maps,
                };
            }
        }
        self.show(cx, ui, Scroll::Keep);
        true
    }

    fn clear_words(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        self.words.clear();
        self.found.clear();
        self.beside.clear();
        self.kind = None;
        ui.text_input(cx, ids!(compass_words)).set_text(cx, "");
    }

    /// Where the search for a stop came from, or the map.
    fn before_adding(&mut self) -> Screen {
        match std::mem::take(&mut self.adding) {
            true if self.guide.is_some() => Screen::Drive,
            true if !self.ways.is_empty() => Screen::Way,
            _ => Screen::Map,
        }
    }

    /// Shows what the library has within a region, or everywhere.
    fn browse(&mut self, within: String) {
        self.ask(json!({"do": "library", "within": within, "words": self.words.trim()}));
        if self.offers_of.as_ref().is_none_or(|page| page.within != within) {
            self.offers.clear();
        }
        self.screen = Screen::Library(within);
    }

    fn look_up(&mut self, id: String) {
        self.details = None;
        self.ask(json!({"do": "look", "id": id}));
        self.screen = Screen::Region(id);
    }

    // Input

    fn is_sure(&self) -> bool {
        self.sure.is_some_and(|since| since.elapsed() < SURE_FOR)
    }

    fn middle(&self, cx: &mut Cx, ui: &WidgetRef) -> Spot {
        let here = self.here.map(|here| here.fix.spot);
        // Who looks at another town means that one.
        let shown = with_map(ui, cx, |map, _| map.middle()).filter(|_| self.placed);
        if self.following || self.guide.is_some() { here.or(shown) } else { shown.or(here) }.unwrap_or_default()
    }

    pub fn handle_actions(&mut self, cx: &mut Cx, ui: &WidgetRef, actions: &Actions) {
        let clicked = |cx: &mut Cx, id: &[LiveId]| ui.button(cx, id).clicked(actions);
        let mut scroll = Scroll::Keep;
        if let Some(words) = ui.text_input(cx, ids!(compass_words)).changed(actions) {
            self.words = words;
            self.kind = None;
            scroll = Scroll::Top;
            match self.screen.clone() {
                Screen::Library(within) => self.browse(within),
                _ => {
                    self.screen = Screen::Search;
                    self.note.clear();
                    let words = self.words.trim().to_string();
                    self.searching = !words.is_empty();
                    if words.is_empty() {
                        self.found.clear();
                    } else {
                        let near = self.middle(cx, ui);
                        self.search(words, near);
                    }
                }
            }
        }
        if let Some(key) = ui.text_input(cx, ids!(compass_key)).changed(actions) {
            self.key = key.trim().to_string();
        }
        if clicked(cx, ids!(compass_more)) {
            if matches!(self.screen, Screen::Search | Screen::Place | Screen::Library(_)) {
                self.clear_words(cx, ui);
                cx.set_key_focus(Area::Empty);
                if let Screen::Library(within) = self.screen.clone() {
                    self.browse(within);
                } else {
                    self.place = None;
                    self.screen = self.before_adding();
                }
            } else {
                self.screen = Screen::Settings;
            }
        }
        if clicked(cx, ids!(compass_back)) {
            self.back(cx, ui);
        }
        for (id, steps) in [(ids!(compass_closer), 1.0), (ids!(compass_farther), -1.0)] {
            if clicked(cx, id) {
                with_map(ui, cx, |map, cx| map.zoom_by(cx, steps));
            }
        }
        if clicked(cx, ids!(compass_locate)) {
            self.following = true;
            if self.here.is_none() {
                self.note = if self.position_note.is_empty() {
                    "Waiting for the satellites. They are seen best outdoors.".to_string()
                } else {
                    self.position_note.clone()
                };
                self.looking = Instant::now().checked_sub(NO_SATELLITES);
            }
        }
        for (id, kind) in KINDS {
            if clicked(cx, id) {
                self.look_for_kind(cx, ui, kind);
                scroll = Scroll::Top;
            }
        }
        self.handle_place(cx, ui, actions);
        self.handle_way(cx, ui, actions);
        self.handle_settings(cx, ui, actions);
        if clicked(cx, ids!(compass_steps)) {
            self.screen = Screen::Steps;
            scroll = Scroll::Top;
        }
        if clicked(cx, ids!(compass_legs)) {
            self.screen = Screen::Legs;
            scroll = Scroll::Top;
        }
        if clicked(cx, ids!(compass_main)) {
            self.press_main(cx, ui);
            scroll = Scroll::Top;
        }
        if clicked(cx, ids!(compass_delete)) {
            if let Screen::Region(id) = self.screen.clone() {
                if self.is_sure() {
                    self.sure = None;
                    self.ask(json!({"do": "delete", "id": id}));
                    self.screen = Screen::Maps;
                } else {
                    self.sure = Some(Instant::now());
                }
            }
        }
        if !actions.is_empty() {
            self.show(cx, ui, scroll);
        }
    }

    /// Lists the places of a kind: beside the way if there is one, and around the user if not.
    fn look_for_kind(&mut self, cx: &mut Cx, ui: &WidgetRef, kind: u8) {
        cx.set_key_focus(Area::Empty);
        self.note.clear();
        self.beside.clear();
        if self.kind.replace(kind) == Some(kind) {
            self.kind = None;
            return;
        }
        let along = match (&self.guide, self.way()) {
            (Some(guide), _) => Some((Arc::new(guide.route.spots.clone()), guide.route.metres.clone(), guide.done)),
            (None, Some(way)) if self.adding => Some((way.spots.clone(), way.route.metres.clone(), 0.0)),
            _ => None,
        };
        (self.beside_way, self.searching, self.screen) = (along.is_some(), true, Screen::Search);
        let near = self.middle(cx, ui);
        self.search_kind(kind, near, along);
    }

    /// The buttons on the card of a place.
    fn handle_place(&mut self, cx: &mut Cx, ui: &WidgetRef, actions: &Actions) {
        let clicked = |cx: &mut Cx, id: &[LiveId]| ui.button(cx, id).clicked(actions);
        let modes = [(ids!(compass_car), Some(Mode::Car)), (ids!(compass_bike), Some(Mode::Bike)), (ids!(compass_foot), Some(Mode::Foot)), (ids!(compass_ride), None)];
        for (id, mode) in modes {
            if !clicked(cx, id) {
                continue;
            }
            if self.screen == Screen::Place {
                self.goal = self.place.clone();
                self.stops.clear();
                self.ways.clear();
                self.time = None;
            }
            match mode {
                Some(mode) => self.find_way(mode),
                None => self.ask_transit(),
            }
        }
        let Some(place) = self.place.clone().filter(|_| self.screen == Screen::Place) else {
            return;
        };
        if clicked(cx, ids!(compass_save)) {
            if self.is_saved(&place) {
                self.saved.retain(|known| known.spot != place.spot);
            } else {
                self.saved.insert(0, place.clone());
            }
            self.keep();
        }
        if clicked(cx, ids!(compass_from)) {
            self.note.clear();
            let here = self.start.as_ref().is_some_and(|start| start.spot == place.spot);
            self.start = (!here).then(|| place.clone());
        }
        if clicked(cx, ids!(compass_add)) {
            self.clear_words(cx, ui);
            self.add_stop(place.clone());
        }
        if clicked(cx, ids!(compass_board)) {
            self.ask_board();
        }
        if clicked(cx, ids!(compass_call)) {
            let number: String = place.facts.phone.chars().filter(|sign| sign.is_ascii_digit() || *sign == '+').collect();
            self.errands.push(format!("tel:{number}"));
        }
        if clicked(cx, ids!(compass_web)) {
            let address = &place.facts.website;
            let whole = address.starts_with("https://") || address.starts_with("http://");
            self.errands.push(if whole { address.clone() } else { format!("https://{address}") });
        }
        if clicked(cx, ids!(compass_share)) {
            self.share(&place, "");
        }
    }

    /// Writes a text about a place in Courier, where the user chooses who gets it.
    fn share(&mut self, place: &Place, before: &str) {
        let (lat, lon) = place.spot.degrees();
        let link = format!("https://www.openstreetmap.org/?mlat={lat:.5}&mlon={lon:.5}#map=17/{lat:.5}/{lon:.5}");
        self.errands.push(format!("sms:?body={}", encoded(&format!("{before}{}\n{link}", place.name))));
    }

    /// The buttons for a way, before setting out and on it.
    fn handle_way(&mut self, cx: &mut Cx, ui: &WidgetRef, actions: &Actions) {
        let clicked = |cx: &mut Cx, id: &[LiveId]| ui.button(cx, id).clicked(actions);
        for (number, id) in [ids!(compass_way_0), ids!(compass_way_1), ids!(compass_way_2)].into_iter().enumerate() {
            if clicked(cx, id) && number < self.ways.len() {
                (self.chosen, self.picked) = (number, true);
            }
        }
        if clicked(cx, ids!(compass_go)) {
            if self.start.is_some() {
                self.start = None;
                self.find_way(self.mode);
            } else {
                self.set_out();
            }
        }
        if clicked(cx, ids!(compass_stops)) {
            (self.screen, self.stop) = (Screen::Stops, 0);
        }
        if clicked(cx, ids!(compass_options_button)) {
            self.screen = Screen::Options;
        }
        if clicked(cx, ids!(compass_end)) {
            self.end_drive();
        }
        if clicked(cx, ids!(compass_mute)) {
            self.voice = !self.voice;
            self.keep();
        }
        if clicked(cx, ids!(compass_overview)) {
            self.following = !self.following;
            if let Some(guide) = self.guide.as_ref().filter(|_| !self.following) {
                let mut bounds = Bounds::NOTHING;
                guide.route.part(guide.done, guide.route.length()).iter().for_each(|spot| bounds.add(*spot));
                with_map(ui, cx, |map, cx| map.fit(cx, bounds));
            }
        }
        if clicked(cx, ids!(compass_stop_add)) {
            self.clear_words(cx, ui);
            (self.adding, self.screen) = (true, Screen::Search);
        }
        if clicked(cx, ids!(compass_eta)) {
            if let (Some(guide), Some(goal)) = (&self.guide, self.goal.clone()) {
                let at = clock(now() + self.seconds_left(guide) as i64);
                self.share(&goal, &format!("I arrive about {at}: "));
            }
        }
        for (id, allowed) in [(ids!(compass_nearby_yes), true), (ids!(compass_nearby_no), false)] {
            if clicked(cx, id) {
                self.allow_nearby(allowed);
            }
        }
        if clicked(cx, ids!(compass_take)) {
            self.take_offer();
        }
        if clicked(cx, ids!(compass_refuse)) {
            (self.offer, self.refused) = (None, Some(Instant::now()));
        }
        // The list of stops.
        let count = self.stops.len();
        let at = self.stop.min(count.saturating_sub(1));
        for (id, other) in [(ids!(compass_up), at.checked_sub(1)), (ids!(compass_down), Some(at + 1))] {
            if clicked(cx, id) {
                if let Some(other) = other.filter(|other| *other < count) {
                    self.stops.swap(at, other);
                    self.stop = other;
                    self.change_way_quietly();
                }
            }
        }
        if clicked(cx, ids!(compass_remove)) && count > 0 {
            self.stops.remove(at);
            self.change_way_quietly();
        }
        if clicked(cx, ids!(compass_order)) {
            if let (Some((from, _)), Some(goal)) = (self.origin(), &self.goal) {
                let places: Vec<Spot> = [from].into_iter().chain(self.stops.iter().map(|stop| stop.spot)).chain([goal.spot]).collect();
                let order = route::best_order(&places);
                self.stops = order[1..order.len() - 1].iter().map(|place| self.stops[place - 1].clone()).collect();
                self.change_way_quietly();
            }
        }
        // When to go.
        for (id, step) in [(ids!(compass_earlier), -TIME_STEP), (ids!(compass_later), TIME_STEP)] {
            if clicked(cx, id) {
                let time = self.time.unwrap_or_else(|| now() / TIME_STEP * TIME_STEP) + step;
                // Earlier than now is now.
                self.time = (time > now()).then_some(time);
                self.time_changed();
            }
        }
        if clicked(cx, ids!(compass_when)) {
            self.arrive = !self.arrive;
            self.time = self.time.or(self.arrive.then(|| now() / TIME_STEP * TIME_STEP + 4 * TIME_STEP));
            self.time_changed();
        }
    }

    fn time_changed(&mut self) {
        self.arrive &= self.time.is_some();
        match self.screen {
            Screen::Transit => self.ask_transit(),
            _ => self.change_way_quietly(),
        }
    }

    /// Looks for the way again, but stays on the page.
    fn change_way_quietly(&mut self) {
        let screen = self.screen.clone();
        self.change_way();
        self.stay = Some(screen);
    }

    fn handle_settings(&mut self, cx: &mut Cx, ui: &WidgetRef, actions: &Actions) {
        let clicked = |cx: &mut Cx, id: &[LiveId]| ui.button(cx, id).clicked(actions);
        let mut changed = false;
        for (id, setting) in [
            (ids!(compass_units), &mut self.metric),
            (ids!(compass_voice), &mut self.voice),
            (ids!(compass_light), &mut self.light),
            (ids!(compass_north), &mut self.north_up),
            (ids!(compass_online), &mut self.online),
        ] {
            if clicked(cx, id) {
                *setting = !*setting;
                changed = true;
            }
        }
        if clicked(cx, ids!(compass_nearby)) {
            self.allow_nearby(self.nearby != Some(true));
        }
        let mut avoid = false;
        for (id, setting) in [
            (ids!(compass_tolls), &mut self.no_tolls),
            (ids!(compass_motorways), &mut self.no_motorways),
            (ids!(compass_ferries), &mut self.no_ferries),
        ] {
            if clicked(cx, id) {
                *setting = !*setting;
                avoid = true;
            }
        }
        if avoid {
            self.change_way_quietly();
        }
        if clicked(cx, ids!(compass_traffic)) {
            if self.key.is_empty() {
                self.screen = Screen::Key;
            } else {
                self.traffic = !self.traffic;
                self.delays = Arc::default();
                changed = true;
            }
        }
        if clicked(cx, ids!(compass_parked)) {
            match self.here.filter(|_| !self.rough) {
                Some(here) => {
                    let time = makepad_civil_time::local_now();
                    let detail = format!("{}, {}", makepad_civil_time::weekday_name(time.weekday()), clock(now()));
                    self.saved.retain(|place| place.name != PARKED);
                    let (name, spot) = (PARKED.to_string(), here.fix.spot);
                    self.saved.insert(0, Place { name, detail, kind: kinds::PARKING, spot, facts: Facts::default() });
                    self.note = "Saved. You find it where you search.".to_string();
                    changed = true;
                }
                None => self.note = "Your exact position is not known yet.".to_string(),
            }
        }
        if changed || avoid {
            self.keep();
        }
        if clicked(cx, ids!(compass_forget)) {
            self.ask(json!({"do": "forget"}));
            self.last_view = None;
            self.keep();
            self.note = "Forgotten. Downloaded regions and saved places are still there.".to_string();
        }
        if clicked(cx, ids!(compass_maps)) {
            self.screen = Screen::Maps;
        }
    }

    fn press_main(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        match self.screen.clone() {
            Screen::Map | Screen::Maps => self.browse(String::new()),
            Screen::Transit | Screen::Board => {
                self.online = true;
                self.keep();
                if self.screen == Screen::Transit {
                    self.ask_transit();
                } else {
                    self.ask_board();
                }
            }
            Screen::Key => {
                cx.set_key_focus(Area::Empty);
                self.traffic = !self.key.is_empty();
                self.keep();
                self.screen = Screen::Settings;
            }
            Screen::Stops => {
                self.clear_words(cx, ui);
                (self.adding, self.screen) = (true, Screen::Search);
            }
            Screen::Region(id) => {
                let map = self.maps.iter().find(|map| map.id == id).cloned().unwrap_or_default();
                let newest = self.details.as_ref().is_some_and(|details| details.id == id && map.date >= details.date);
                let path = map.file.as_ref().map(|file| self.folder.join(file));
                let region = path.and_then(|path| self.files.iter().position(|(file, _)| *file == path));
                if map.waiting {
                    self.ask(json!({"do": "pause", "id": id}));
                } else if let Some(region) = region.and_then(|place| self.regions.get(place)).filter(|_| newest) {
                    let bounds = region.bounds;
                    self.note.clear();
                    (self.screen, self.placed, self.following) = (Screen::Map, true, false);
                    self.show_bounds = Some(bounds);
                } else {
                    self.ask_for_data(json!({"do": "get", "id": id}));
                }
            }
            _ => {}
        }
    }

    fn tap_row(&mut self, cx: &mut Cx, ui: &WidgetRef, row: usize) {
        self.note.clear();
        cx.set_key_focus(Area::Empty);
        match self.screen.clone() {
            Screen::Search => {
                let place = match self.kind {
                    Some(_) => self.beside.get(row).map(|one| one.place.clone()),
                    None if self.words.trim().is_empty() => self.saved.get(row).cloned(),
                    None => self.found.get(row).cloned(),
                };
                if let Some(place) = place {
                    self.show_place(cx, ui, place);
                }
            }
            Screen::Steps => {
                let step = self.current_route().and_then(|route| {
                    let step = route.steps.get(row)?;
                    let place = route.metres.partition_point(|metres| *metres < step.at);
                    route.spots.get(place.min(route.spots.len() - 1)).copied()
                });
                if let Some(spot) = step {
                    self.following = false;
                    self.screen = if self.guide.is_some() { Screen::Drive } else { Screen::Way };
                    with_map(ui, cx, |map, cx| map.go_to(cx, spot, 17.0, 0.0, -60.0));
                }
            }
            Screen::Stops if (1..=self.stops.len()).contains(&row) => self.stop = row - 1,
            Screen::Transit if row < self.journeys.len() => {
                (self.journey, self.screen, self.following) = (row, Screen::Journey, false);
                let bounds = self.journeys[row].bounds();
                with_map(ui, cx, |map, cx| map.fit(cx, bounds));
            }
            Screen::Maps => {
                if let Some(map) = self.maps.get(row) {
                    let id = map.id.clone();
                    self.offers_of = None;
                    self.look_up(id);
                }
            }
            Screen::Library(within) => {
                let Some(offer) = self.offers.get(row).cloned() else {
                    return;
                };
                // The first row of a region with smaller ones stands for all of it.
                if offer.parts > 0 && offer.id != within {
                    self.clear_words(cx, ui);
                    self.browse(offer.id);
                    self.show(cx, ui, Scroll::Top);
                    return;
                }
                self.look_up(offer.id);
            }
            _ => {}
        }
        self.show(cx, ui, Scroll::Keep);
    }

    fn show_place(&mut self, cx: &mut Cx, ui: &WidgetRef, place: Place) {
        let zoom = match place.kind {
            kinds::COUNTRY => 5.0,
            kinds::STATE => 7.5,
            kinds::CITY => 12.0,
            kinds::SMALL_CITY => 13.0,
            kinds::VILLAGE | kinds::SUBURB | kinds::HAMLET => 14.0,
            _ => 16.5,
        };
        with_map(ui, cx, |map, cx| map.go_to(cx, place.spot, zoom, 0.0, -60.0));
        (self.screen, self.following, self.placed) = (Screen::Place, false, true);
        if place.facts == Facts::default() && place.kind < STREET_NAME && !kinds::is_settlement(place.kind) {
            if !self.asks_servers() {
                self.think(Job::Facts(place.clone()));
            } else if place.kind != kinds::OTHER {
                self.ask_about(&place);
            }
        }
        self.place = Some(place);
    }

    /// Follows the finger. Called for every event while Compass is on screen.
    pub fn handle_event(&mut self, cx: &mut Cx, ui: &WidgetRef, event: &Event) {
        let field = ui.widget(cx, ids!(compass_words));
        // Before it is drawn, it has the same empty area as the focus that nothing has.
        let typing = !field.area().is_empty() && field.key_focus(cx);
        if typing && !std::mem::replace(&mut self.typing, typing) && matches!(self.screen, Screen::Map | Screen::Place) {
            // The saved places are there as soon as the field is tapped.
            self.screen = Screen::Search;
            self.show(cx, ui, Scroll::Top);
        }
        self.typing = typing;
        if let Some(pointer) = pointer(event).filter(|_| self.screen == Screen::Drive) {
            let banner = ui.widget(cx, ids!(compass_banner)).area().rect(cx);
            if self.banner.follow(pointer, |at| banner.contains(at).then_some(())).is_some() {
                self.screen = Screen::Steps;
                self.show(cx, ui, Scroll::Top);
                return;
            }
        }
        if self.screen.has_map() {
            let over = |cx: &mut Cx, at: Vec2d| {
                OVER_MAP.iter().any(|id| {
                    let widget = ui.widget(cx, id);
                    widget.visible() && widget.area().rect(cx).contains(at)
                })
            };
            let action = with_map(ui, cx, |map, cx| {
                let waited = map.pass_time(cx, event);
                let followed = pointer(event).and_then(|pointer| map.follow(cx, pointer, |cx, at| !over(cx, at)));
                waited.or(followed)
            });
            match action.flatten() {
                Some(MapAction::Moved) => {
                    self.placed = true;
                    if self.following {
                        self.following = false;
                        self.show(cx, ui, Scroll::Keep);
                    }
                }
                Some(MapAction::Tap { spot, reach, .. }) if self.screen == Screen::Way => {
                    // A tap on one of the other ways chooses it.
                    let far = |way: &Choice| {
                        let parts = way.spots.windows(2).map(|pair| spot.distance(spot.on_line(pair[0], pair[1]).0));
                        parts.fold(f64::MAX, f64::min)
                    };
                    let near = self.ways.iter().enumerate().map(|(number, way)| (number, far(way) + f64::from(u8::from(number == self.chosen))));
                    let near = near.min_by(|a, b| a.1.total_cmp(&b.1));
                    if let Some((number, _)) = near.filter(|(_, far)| *far < reach * 1.3) {
                        (self.chosen, self.picked) = (number, true);
                        self.show(cx, ui, Scroll::Keep);
                    }
                }
                Some(MapAction::Tap { spot, reach, zoom }) if matches!(self.screen, Screen::Map | Screen::Place) => {
                    self.note.clear();
                    let live = self.has_live_map(spot);
                    if live || self.regions.iter().any(|region| region.bounds.has(spot)) {
                        let live = live.then(|| self.tile_folder());
                        self.think(Job::Look { spot, reach, zoom, live });
                    } else if self.screen == Screen::Place {
                        self.place = None;
                        self.screen = Screen::Map;
                        self.show(cx, ui, Scroll::Keep);
                    }
                }
                _ => {}
            }
            return;
        }
        let tapped =
            ui.widget(cx, ids!(compass_list)).borrow_mut::<SlateList>().and_then(|mut list| list.take_tap());
        if let Some(row) = tapped {
            self.tap_row(cx, ui, row);
        }
    }

    /// Follows the service and the work in the background. Returns true if Home's slate has to change.
    pub fn poll(&mut self, cx: &mut Cx, ui: &WidgetRef) -> bool {
        let requests: Vec<_> = self.door.iter().flat_map(|door| door.try_iter()).collect();
        for request in requests {
            self.wanted = true;
            match request {
                Request::Show => {}
                Request::Spot(lat, lon, name) => {
                    let spot = Spot::from_degrees(lat, lon);
                    let (name, detail) = match name.is_empty() {
                        true => ("Shared place".to_string(), shown_degrees(spot)),
                        false => (name, "Shared place".to_string()),
                    };
                    self.show_place(cx, ui, Place { name, detail, kind: kinds::OTHER, spot, facts: Facts::default() });
                }
                Request::Words(words) => {
                    ui.text_input(cx, ids!(compass_words)).set_text(cx, &words);
                    let near = self.middle(cx, ui);
                    (self.words, self.searching, self.screen) = (words.clone(), true, Screen::Search);
                    self.search(words, near);
                }
            }
        }
        let mut changed = self.follow_service();
        changed |= self.take_answers(cx, ui);
        if self.open {
            let came = std::mem::take(&mut self.tiles_came);
            let fingers = self.screen.has_map();
            let (wanted, pinched) = with_map(ui, cx, |map, cx| {
                map.take_picture(cx);
                if came {
                    map.look_again(cx);
                }
                let pinched = if fingers { map.follow_fingers(cx) } else { map.forget_fingers() };
                (map.take_wanted(), pinched)
            })
            .unwrap_or_default();
            if let Some(wanted) = wanted.filter(|wanted| *wanted != self.wanted_tiles) {
                self.wanted_tiles = wanted;
                self.ask_for_tiles();
            }
            if pinched {
                (self.placed, self.following, changed) = (true, false, true);
            }
            if changed {
                self.show(cx, ui, Scroll::Keep);
            }
        }
        let slate = self.slate();
        let new = slate != self.slate;
        self.slate = slate;
        new
    }

    /// Runs once a second.
    pub fn tick(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        if self.sure.is_some_and(|since| since.elapsed() >= SURE_FOR) {
            self.sure = None;
            if self.open {
                self.show(cx, ui, Scroll::Keep);
            }
        }
        if self.open || self.guide.is_some() {
            // Restarts a service that has stopped.
            if let Err(error) = self.keep_running() {
                log!("mobile-os-shell: Compass: {error}");
            }
            self.mind_position();
            self.mind_traffic();
            if self.open && !self.wanted_tiles.is_empty() && self.tiles_asked.is_none_or(|when| when.elapsed() >= TILES_AGAIN) {
                self.ask_for_tiles();
            }
            if self.open && (self.here.is_some_and(|here| here.since.elapsed() >= STALE) || self.offers_nearby()) {
                self.show(cx, ui, Scroll::Keep);
            }
        } else if self.maps_known && !self.is_busy() {
            self.service.stop();
            self.maps_known = false;
            self.asked_position = None;
        }
    }

    // Output

    fn is_saved(&self, place: &Place) -> bool {
        self.saved.iter().any(|known| known.spot == place.spot)
    }

    fn state_of(&self, map: &Local) -> String {
        if let Some((_, stage, done, size)) = self.progress.as_ref().filter(|(id, ..)| *id == map.id && map.waiting) {
            let part = if *size > 0 { done * 100 / size } else { 0 };
            return match stage.as_str() {
                "load" => format!("{part}% of {}", format_size(*size)),
                "build" => format!("Making the map: {part}%"),
                _ => "Checking…".to_string(),
            };
        }
        if map.waiting {
            "Waiting…".to_string()
        } else if map.file.is_some() {
            format!("{}  ·  {}", format_size(map.size), map.date)
        } else {
            format!("Paused at {}", format_size(map.part))
        }
    }

    fn place_row(&self, place: &Place, here: Option<Spot>) -> Row {
        let side = here.map_or(String::new(), |here| guide::distance(here.distance(place.spot), self.metric));
        Row { title: place.name.clone(), detail: place.detail.clone(), side, style: Style::Plain }
    }

    fn beside_row(&self, one: &Beside) -> Row {
        let (at, metric) = (one.at - self.guide.as_ref().filter(|_| self.beside_way).map_or(0.0, |guide| guide.done), self.metric);
        let off = if self.beside_way && one.off > 40.0 { format!("{} off the way", guide::distance(one.off, metric)) } else { String::new() };
        Row {
            title: one.place.name.clone(),
            detail: with_dots([off, open_now(&one.place.facts), one.place.detail.clone()]),
            side: guide::distance(at.max(0.0), metric),
            style: Style::Plain,
        }
    }

    /// The route whose steps are shown.
    fn current_route(&self) -> Option<&Route> {
        self.guide.as_ref().map(|guide| &guide.route).or_else(|| Some(&self.way()?.route))
    }

    fn rows(&self) -> Vec<Row> {
        match &self.screen {
            Screen::Search => {
                if self.kind.is_some() {
                    return self.beside.iter().map(|one| self.beside_row(one)).collect();
                }
                let here = self.here.map(|here| here.fix.spot);
                let places = if self.words.trim().is_empty() { &self.saved } else { &self.found };
                places.iter().map(|place| self.place_row(place, here)).collect()
            }
            Screen::Steps => {
                let Some(route) = self.current_route() else {
                    return Vec::new();
                };
                let now = self.guide.as_ref().map_or(0, |guide| guide.step);
                let step = |(place, step): (usize, &route::Step)| Row {
                    title: guide::line(step),
                    detail: match route.steps.get(place + 1) {
                        Some(next) => format!("then {}", guide::distance(next.at - step.at, self.metric)),
                        None => String::new(),
                    },
                    side: if place > 0 { guide::distance(step.at, self.metric) } else { String::new() },
                    style: if place == now && self.guide.is_some() { Style::Marked } else { Style::Plain },
                };
                route.steps.iter().enumerate().map(step).collect()
            }
            Screen::Stops => {
                let start = if self.guide.is_some() { None } else { self.start.as_ref() };
                let name = |place: Option<&Place>, other: &str| place.map_or_else(|| other.to_string(), |place| place.name.clone());
                let row = |title: String, detail: &str, style: Style| Row { title, detail: detail.to_string(), side: String::new(), style };
                let mut rows = vec![row(name(start, "Your position"), "Start", Style::Plain)];
                for (place, stop) in self.stops.iter().enumerate() {
                    let style = if place == self.stop { Style::Marked } else { Style::Plain };
                    rows.push(row(stop.name.clone(), &format!("Stop {}", place + 1), style));
                }
                rows.push(row(name(self.goal.as_ref(), ""), "Goal", Style::Plain));
                rows
            }
            Screen::Transit => self.journeys.iter().map(|journey| journey.row(clock)).collect(),
            Screen::Legs => {
                let goal = self.goal.as_ref().map_or("", |goal| goal.name.as_str());
                self.journeys.get(self.journey).map(|journey| journey.rows(goal, self.metric, clock)).unwrap_or_default()
            }
            Screen::Board => self.board.iter().filter_map(|one| live::board_row(one, clock)).collect(),
            Screen::Maps => {
                let row = |map: &Local| Row {
                    title: map.name.clone(),
                    detail: self.state_of(map),
                    side: if map.file.is_none() && !map.waiting { "RESUME".to_string() } else { String::new() },
                    style: if map.file.is_some() { Style::Marked } else { Style::Plain },
                };
                self.maps.iter().map(row).collect()
            }
            Screen::Library(within) => {
                let row = |offer: &Offer| {
                    let whole = offer.id == *within && !within.is_empty();
                    Row {
                        title: if whole { format!("All of {}", offer.name) } else { offer.name.clone() },
                        detail: match (offer.parts, whole) {
                            // It is clear where a region lies, unless it was searched for.
                            (0, _) | (_, true) if self.words.trim().is_empty() => String::new(),
                            (0, _) | (_, true) => offer.within.clone(),
                            (parts, _) => count(parts, "smaller region"),
                        },
                        side: if offer.parts > 0 && !whole { "→" } else { "" }.to_string(),
                        style: if self.maps.iter().any(|map| map.id == offer.id) { Style::Marked } else { Style::Plain },
                    }
                };
                self.offers.iter().map(row).collect()
            }
            _ => Vec::new(),
        }
    }


    /// The road that most of a way is on.
    fn main_road(route: &Route) -> Option<String> {
        let mut longest: Option<(f64, String)> = None;
        for pair in route.steps.windows(2) {
            let (length, name) = (pair[1].at - pair[0].at, guide::road(&pair[0]));
            if !name.is_empty() && longest.as_ref().is_none_or(|(most, _)| length > *most) {
                longest = Some((length, name));
            }
        }
        longest.map(|(_, name)| name)
    }

    fn summary(&self, way: &Choice) -> (String, String) {
        let (route, seconds) = (&way.route, way.seconds());
        let what = format!("{}  ·  {}", guide::duration(seconds), guide::distance(route.length(), self.metric));
        let via = Self::main_road(route).map_or(String::new(), |name| format!("via {}", shorten(&name, 28)));
        let start = self.start.as_ref().map_or(String::new(), |start| format!("from {}", shorten(&start.name, 24)));
        let time = match self.time {
            Some(time) if self.arrive => format!("leave by {}", clock(time - seconds as i64)),
            time => format!("arrive {}", clock(time.unwrap_or_else(now) + seconds as i64)),
        };
        let stops = if self.stops.is_empty() { String::new() } else { count(self.stops.len(), "stop") };
        let traffic = match &way.traffic {
            Some(traffic) => traffic.say(),
            None if self.waiting_live && self.has_traffic() => "asking for traffic…".to_string(),
            None => String::new(),
        };
        let extras = [(route.tolls, "tolls"), (route.ferries, "ferry")];
        let extras = extras.into_iter().filter(|(is, _)| *is).map(|(_, name)| name.to_string());
        (what, with_dots([traffic, via, time, stops, start].into_iter().chain(extras)))
    }

    /// Everything that is drawn over the roads.
    fn lines(&self) -> Vec<Line> {
        let mut lines = Vec::new();
        match self.screen {
            Screen::Way => {
                let others = self.ways.iter().enumerate().filter(|(number, _)| *number != self.chosen);
                lines.extend(others.map(|(_, way)| Line { spots: way.spots.clone(), ink: Ink::Other }));
                if let Some(way) = self.way() {
                    lines.push(Line { spots: way.spots.clone(), ink: Ink::Route });
                    lines.extend(way.traffic.iter().flat_map(|traffic| traffic.lines(&way.route, 0.0)));
                }
            }
            Screen::Drive => {
                if let Some((offer, _)) = &self.offer {
                    lines.push(Line { spots: offer.spots.clone(), ink: Ink::Other });
                }
                if let Some(way) = self.way() {
                    lines.push(Line { spots: way.spots.clone(), ink: Ink::Route });
                    let done = self.priced.map_or(0.0, |(_, done)| done);
                    lines.extend(way.traffic.iter().flat_map(|traffic| traffic.lines(&way.route, done)));
                }
            }
            Screen::Journey => lines.extend(self.journeys.get(self.journey).into_iter().flat_map(Journey::lines)),
            _ => {}
        }
        lines
    }

    fn show_map(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        if !self.regions_known {
            self.regions_known = true;
            let (regions, folder) = (self.regions.clone(), self.tile_folder());
            if let Some(Err(error)) = with_map(ui, cx, |map, cx| map.set_regions(cx, regions, folder)) {
                self.note = error;
            }
        }
        if !self.placed {
            // The first look, until the position is known: where the map was last, or all of the first one.
            let (spot, zoom) = match self.last_view {
                Some((lat, lon, zoom)) => (Spot::from_degrees(lat, lon), zoom),
                None => first_look(),
            };
            with_map(ui, cx, |map, cx| map.begin_at(cx, spot, zoom));
            if self.last_view.is_none() && !self.regions.is_empty() {
                self.show_bounds = Some(self.regions[0].bounds);
            }
            (self.placed, self.following) = (true, true);
        }
        if let Some(bounds) = self.show_bounds.take() {
            with_map(ui, cx, |map, cx| map.fit(cx, bounds));
        }
        let driving = self.screen == Screen::Drive;
        let guide = self.guide.as_ref().filter(|_| driving);
        let marker = self.here.map(|here| {
            let fix = here.fix;
            let on_road = guide.filter(|guide| guide.on_route);
            Marker {
                spot: on_road.map_or(fix.spot, |guide| guide.spot),
                accuracy: fix.accuracy,
                // Who walks or drives looks along the way. Who stands looks where the phone points.
                heading: on_road
                    .map(|guide| guide.heading)
                    .or(fix.heading.filter(|_| fix.speed > 1.0))
                    .or(self.facing)
                    .or(fix.heading),
                stale: here.since.elapsed() >= STALE,
            }
        });
        let lines = self.lines();
        let mut pins = Vec::new();
        match self.screen {
            Screen::Map => {}
            Screen::Place => pins.extend(self.place.as_ref().map(|place| place.spot)),
            _ => {
                pins.extend(self.stops.iter().filter(|_| self.screen != Screen::Journey).map(|stop| stop.spot));
                pins.extend(self.goal.as_ref().map(|goal| goal.spot));
            }
        }
        if !driving && self.screen != Screen::Map {
            pins.extend(self.start.as_ref().map(|start| start.spot));
        }
        let north_up = self.north_up;
        let (following, light) = (self.following, self.light);
        let speed = self.here.map_or(0.0, |here| here.fix.speed);
        let to_next = guide.map_or(f64::MAX, Guide::to_next);
        let live = with_map(ui, cx, |map, _| map.middle()).is_some_and(|middle| self.has_live_map(middle));
        with_map(ui, cx, |map, cx| {
            map.set_live(cx, live);
            map.set_light(cx, light);
            map.set_lines(cx, lines);
            map.set_marker(cx, marker);
            map.set_pins(cx, pins);
            let Some(marker) = marker.filter(|_| following) else {
                return;
            };
            if driving {
                // Farther away at speed, closer before a turn. Steps of one half do not make it nervous.
                let zoom: f64 = match speed {
                    speed if speed > 24.0 => 14.5,
                    speed if speed > 13.0 => 15.5,
                    _ => 16.5,
                };
                let zoom = if to_next < 250.0 { zoom.max(16.5) } else { zoom };
                // What is ahead is up, but not every bend turns the map.
                let wanted = marker.heading.unwrap_or(map.view().turn);
                let turned = ((wanted - map.view().turn + 180.0).rem_euclid(360.0) - 180.0).abs();
                let turn = match turned {
                    _ if north_up => 0.0,
                    turned if turned > 12.0 => wanted,
                    _ => map.turn(),
                };
                map.go_to(cx, marker.spot, zoom, turn, if north_up { 0.0 } else { 110.0 });
            } else {
                let zoom = map.view().zoom;
                map.go_to(cx, marker.spot, if zoom < 13.0 { 16.0 } else { zoom }, 0.0, 0.0);
            }
        });
    }

    fn show(&mut self, cx: &mut Cx, ui: &WidgetRef, scroll: Scroll) {
        if self.screen == Screen::Map && !self.words.is_empty() {
            // The search that led somewhere is over.
            self.clear_words(cx, ui);
        }
        let has_map = self.screen.has_map();
        let none = self.regions.is_empty() && self.maps_known && !self.online;
        if has_map && !none {
            self.show_map(cx, ui);
        }
        let screen = self.screen.clone();
        let rows = self.rows();
        let listing = matches!(
            screen,
            Screen::Search | Screen::Steps | Screen::Stops | Screen::Transit | Screen::Legs | Screen::Board | Screen::Maps | Screen::Library(_)
        );
        let field = matches!(screen, Screen::Map | Screen::Search | Screen::Place | Screen::Library(_)) && !(has_map && none);
        let local = |id: &str| self.maps.iter().find(|map| map.id == id).cloned();
        let empty = match &screen {
            _ if has_map && none && !self.is_busy() => {
                "Compass is set to work without a connection, so it needs a map on the phone.\n\nChoose your region. Its data comes \
                 from OpenStreetMap once, and the phone makes the map from it. Or turn on LIVE MAP AND SEARCH under MORE."
                    .to_string()
            }
            _ if has_map && none => {
                let busy = self.maps.iter().find(|map| map.waiting);
                busy.map_or(String::new(), |map| format!("{}\n{}", map.name, self.state_of(map)))
            }
            Screen::Transit | Screen::Board if !self.online => {
                "Timetables change every day, so public transport needs a connection, and Compass is set to work without one."
                    .to_string()
            }
            Screen::Transit if rows.is_empty() && self.waiting_live => "Asking for journeys…".to_string(),
            Screen::Transit if rows.is_empty() && self.note.is_empty() => {
                "No journey was found. Not every company's timetable is there.".to_string()
            }
            Screen::Board if rows.is_empty() && self.waiting_live => "Asking for departures…".to_string(),
            Screen::Board if rows.is_empty() && self.note.is_empty() => "Nothing leaves here soon, as far as is known.".to_string(),
            Screen::Key => {
                "Live traffic comes from TomTom, which wants to know who asks. Get a key at developer.tomtom.com and enter it here.\n\n\
                 With it, TomTom learns the ways by car that you look at, and every four minutes the rest of the one that you \
                 drive. Without it, Compass still finds every way, with the usual times."
                    .to_string()
            }
            Screen::Search if self.searching && rows.is_empty() => String::new(),
            Screen::Search if rows.is_empty() && self.kind.is_some() => {
                if self.beside_way { "There is none beside the rest of the way." } else { "There is none near here." }.to_string()
            }
            Screen::Search if rows.is_empty() && self.words.trim().is_empty() => {
                "Type a place, a street with a number, “pharmacy”, or coordinates.\n\nPlaces that you save are listed here. What \
                 you search for is not kept."
                    .to_string()
            }
            // The note above says why.
            Screen::Search if rows.is_empty() && !self.note.is_empty() => String::new(),
            Screen::Search if rows.is_empty() && !self.searching => "Nothing was found.".to_string(),
            Screen::Maps if rows.is_empty() => "There is no map on the phone yet.".to_string(),
            Screen::Library(within) if rows.is_empty() => match &self.offers_of {
                Some(page) if page.within == *within && page.words == self.words.trim() => "No region has this name.".to_string(),
                _ => "Asking the library…".to_string(),
            },
            Screen::Region(id) => {
                let (map, details) = (local(id), self.details.as_ref().filter(|details| details.id == *id));
                let mut text = Vec::new();
                text.extend(map.as_ref().map(|map| self.state_of(map)));
                match details {
                    Some(details) if !details.refusal.is_empty() => text.push(details.refusal.clone()),
                    Some(details) if map.as_ref().is_some_and(|map| map.file.is_some() && map.date >= details.date) => {
                        text.push("This is the newest edition.".to_string());
                    }
                    Some(details) => text.push(format!(
                        "{} to download, as of {}. The phone makes its map from it and then deletes the download. The map takes \
                         about the same room.",
                        format_size(details.size),
                        details.date
                    )),
                    None if self.note.is_empty() => text.push("Asking the library…".to_string()),
                    None => {}
                }
                text.push("Ways go on from one map into the next, so regions beside each other can be separate maps.".to_string());
                text.join("\n\n")
            }
            _ => String::new(),
        };
        let main = match &screen {
            Screen::Map | Screen::Place | Screen::Way | Screen::Drive if none && !self.is_busy() => "CHOOSE A MAP".to_string(),
            Screen::Maps => "ADD A MAP".to_string(),
            Screen::Transit | Screen::Board if !self.online => "GO ONLINE".to_string(),
            Screen::Key if self.key.is_empty() => "GO ON WITHOUT".to_string(),
            Screen::Key => "USE THIS KEY".to_string(),
            Screen::Stops => "ADD A STOP".to_string(),
            Screen::Region(id) => {
                let (map, details) = (local(id), self.details.as_ref().filter(|details| details.id == *id));
                let refused = details.is_some_and(|details| !details.refusal.is_empty());
                match (map, details) {
                    (Some(map), _) if map.waiting => "PAUSE".to_string(),
                    _ if refused => String::new(),
                    (Some(map), Some(details)) if map.file.is_some() && map.date >= details.date => "SHOW".to_string(),
                    (Some(map), Some(details)) if map.file.is_some() => format!("UPDATE  ·  {}", format_size(details.size)),
                    (Some(map), _) if map.file.is_none() => "RESUME".to_string(),
                    (_, Some(details)) => format!("GET  ·  {}", format_size(details.size)),
                    _ => String::new(),
                }
            }
            _ => String::new(),
        };
        let back = match &screen {
            Screen::Steps => "The way".to_string(),
            Screen::Stops => "Stops".to_string(),
            Screen::Options => "Options".to_string(),
            Screen::Transit => format!("To {}", self.goal.as_ref().map_or("", |goal| &goal.name)),
            Screen::Legs => "The journey".to_string(),
            Screen::Board => self.place.as_ref().map_or(String::new(), |place| place.name.clone()),
            Screen::Key => "Live traffic".to_string(),
            Screen::Settings => "Compass".to_string(),
            Screen::Maps => "Maps".to_string(),
            Screen::Library(within) if within.is_empty() => "The library".to_string(),
            Screen::Library(within) => {
                let whole = self.offers.iter().find(|offer| offer.id == *within);
                whole.map_or("The library".to_string(), |offer| offer.name.clone())
            }
            Screen::Region(id) => {
                let offer = self.offers.iter().find(|offer| offer.id == *id).map(|offer| offer.name.clone());
                local(id).map(|map| map.name).or(offer).unwrap_or_default()
            }
            _ => String::new(),
        };
        let guide = self.guide.as_ref().filter(|_| screen == Screen::Drive);
        let on_map = has_map && !none;
        let card = on_map && matches!(screen, Screen::Place | Screen::Way | Screen::Drive | Screen::Journey);
        let planning = card && (screen == Screen::Way || screen == Screen::Place && !self.adding && guide.is_none() && self.guide.is_none());
        let can_stop = card && screen == Screen::Place && (self.adding || self.guide.is_some());
        let facts = self.place.as_ref().filter(|_| card && screen == Screen::Place).map(|place| place.facts.clone()).unwrap_or_default();
        let station = screen == Screen::Place && self.place.as_ref().is_some_and(|place| matches!(place.kind, kinds::STATION | kinds::STOP));
        let typing_kinds = screen == Screen::Search && self.words.trim().is_empty();
        let kinds = typing_kinds || on_map && screen == Screen::Map;
        let note = match (&self.note, guide) {
            (note, _) if !note.is_empty() => note.clone(),
            (_, Some(_)) if self.here.is_none() => "Waiting for the satellites…".to_string(),
            _ if on_map && self.online && self.connected == Some(false) && !self.wanted_tiles.is_empty() => {
                "There is no connection, so parts of the map are missing.".to_string()
            }
            _ => String::new(),
        };
        let region = match &screen {
            Screen::Region(id) => local(id),
            _ => None,
        };
        let mut visible = |id: &[LiveId], on: bool| ui.widget(cx, id).set_visible(cx, on);
        visible(ids!(compass_back), !back.is_empty());
        visible(ids!(compass_field), field);
        visible(ids!(compass_more), !matches!(screen, Screen::Library(_)) || !self.words.is_empty());
        visible(ids!(compass_stage), on_map);
        visible(ids!(compass_banner), guide.is_some());
        visible(ids!(compass_nearby_offer), self.offers_nearby());
        visible(ids!(compass_card), card);
        visible(ids!(compass_modes), planning);
        visible(ids!(compass_kinds), kinds);
        visible(ids!(compass_kinds_more), typing_kinds);
        visible(ids!(compass_ways), card && screen == Screen::Way && self.ways.len() > 1);
        visible(ids!(compass_offer), card && guide.is_some() && self.offer.is_some());
        visible(ids!(compass_journey_actions), card && screen == Screen::Journey);
        visible(ids!(compass_time), screen == Screen::Options || screen == Screen::Transit && self.online);
        visible(ids!(compass_options), screen == Screen::Options);
        visible(ids!(compass_stop_actions), screen == Screen::Stops && !self.stops.is_empty());
        visible(ids!(compass_order), screen == Screen::Stops && self.stops.len() > 1);
        visible(ids!(compass_key_box), screen == Screen::Key);
        visible(ids!(compass_add), can_stop);
        visible(ids!(compass_reach), !facts.phone.is_empty() || !facts.website.is_empty() || station && planning);
        visible(ids!(compass_call), !facts.phone.is_empty());
        visible(ids!(compass_web), !facts.website.is_empty());
        visible(ids!(compass_board), station && planning);
        visible(ids!(compass_speed), guide.is_some() && self.here.is_some());
        visible(ids!(compass_from), planning);
        visible(ids!(compass_place_actions), card && screen == Screen::Place);
        visible(ids!(compass_way_actions), card && screen == Screen::Way);
        visible(ids!(compass_drive_actions), card && guide.is_some());
        visible(ids!(compass_list), listing && !rows.is_empty());
        visible(ids!(compass_empty), !empty.is_empty());
        visible(ids!(compass_settings), screen == Screen::Settings);
        visible(ids!(compass_delete), region.is_some());
        visible(ids!(compass_main), !main.is_empty());
        if listing {
            if let Some(mut list) = ui.widget(cx, ids!(compass_list)).borrow_mut::<SlateList>() {
                list.set_rows(cx, rows, scroll);
            }
        }
        let (title, detail) = match (&screen, guide, self.way(), if guide.is_some() { &self.goal } else { &self.place }) {
            (_, Some(_), _, Some(place)) if self.arrived => ("You have arrived".to_string(), place.name.clone()),
            (_, Some(guide), ..) => {
                let seconds = self.seconds_left(guide);
                let left = guide::distance(guide.left(), self.metric);
                (
                    format!("{}  ·  {left}", guide::duration(seconds)),
                    with_dots([
                        format!("arrive {}", clock(now() + seconds as i64)),
                        self.way().and_then(|way| way.traffic.as_ref()).filter(|traffic| traffic.delay >= 60.0 || traffic.closed()).map_or(String::new(), Traffic::say),
                        self.stops.first().or(self.goal.as_ref()).map_or(String::new(), |place| place.name.clone()),
                    ]),
                )
            }
            (Screen::Way, _, Some(way), _) => self.summary(way),
            (Screen::Journey, ..) => self.journeys.get(self.journey).map_or((String::new(), String::new()), |journey| {
                let row = journey.row(clock);
                (row.title, with_dots([row.side, row.detail]))
            }),
            (_, _, _, Some(place)) => {
                let far = self.here.map(|here| guide::distance(here.fix.spot.distance(place.spot), self.metric));
                let facts = &place.facts;
                let away = far.map_or(String::new(), |far| format!("{far} away"));
                // What is in the first part already is not said twice.
                let new = |text: &String| if place.detail.contains(text.as_str()) { String::new() } else { text.clone() };
                let detail = with_dots([place.detail.clone(), away, open_now(facts), new(&facts.address), new(&facts.more)]);
                (place.name.clone(), detail)
            }
            _ => (String::new(), String::new()),
        };
        let saved = self.place.as_ref().is_some_and(|place| self.is_saved(place));
        let from_here = self.start.as_ref().zip(self.place.as_ref()).is_some_and(|(start, place)| start.spot == place.spot);
        let (far, what, after) = match guide {
            Some(guide) if self.arrived => (String::new(), guide::line(guide.next()), String::new()),
            Some(_) if self.rerouting => (String::new(), "Finding another way…".to_string(), String::new()),
            Some(guide) if !guide.on_route => (String::new(), "Go to the route".to_string(), String::new()),
            Some(guide) => {
                let after = guide.route.steps.get(guide.step + 1).filter(|after| after.at - guide.next().at < 400.0);
                let after = after.map(|after| format!("then {}", guide::short(after))).unwrap_or_default();
                (guide::distance(guide.to_next(), self.metric), guide::line(guide.next()), after)
            }
            None => Default::default(),
        };
        let lanes: Vec<Lane> = guide.filter(|guide| !self.arrived && !self.rerouting && guide.on_route && guide.to_next() < 800.0).map(|guide| guide.next().lanes.clone()).unwrap_or_default();
        let turn = guide.map_or(Turn::Depart, |guide| guide.next().turn);
        let bend = if self.arrived || self.rerouting || guide.is_some_and(|guide| !guide.on_route) { 9.0 } else { bend_of(turn) };
        ui.button(cx, ids!(compass_back)).set_text(cx, &format!("←  {}", shorten(&back, 34)));
        ui.button(cx, ids!(compass_more)).set_text(cx, match screen {
            Screen::Map => "MORE",
            Screen::Library(_) => "CLEAR",
            _ => "CLOSE",
        });
        ui.label(cx, ids!(compass_title)).set_text(cx, &title);
        ui.label(cx, ids!(compass_detail)).set_text(cx, &detail);
        ui.label(cx, ids!(compass_far)).set_text(cx, &far);
        ui.label(cx, ids!(compass_what)).set_text(cx, &what);
        ui.label(cx, ids!(compass_after)).set_text(cx, &after);
        ui.widget(cx, ids!(compass_far)).set_visible(cx, !far.is_empty());
        ui.widget(cx, ids!(compass_after)).set_visible(cx, !after.is_empty());
        let mut arrow = ui.widget(cx, ids!(compass_arrow));
        script_apply_eval!(cx, arrow, {draw_bg +: {bend: #(bend)}});
        let hint = if matches!(screen, Screen::Library(_)) { "Find a region" } else { "Where to?" };
        let mut words = ui.widget(cx, ids!(compass_words));
        script_apply_eval!(cx, words, {empty_text: #(hint)});
        show_note(cx, ui, ids!(compass_note), &note);
        ui.widget(cx, ids!(compass_lanes)).set_visible(cx, !lanes.is_empty());
        for (place, id) in LANES.into_iter().enumerate() {
            let lane = lanes.get(place);
            ui.widget(cx, id).set_visible(cx, lane.is_some());
            if let Some(lane) = lane {
                ui.label(cx, id).set_text(cx, &lane_arrows(lane));
                paint_label(cx, ui, id, if lane.good { INK } else { FAINT });
            }
        }
        if let Some(guide) = guide {
            let limit = guide.limit();
            let (speed, unit) = guide::speed(self.here.map_or(0.0, |here| here.fix.speed), limit.map_or(!self.metric, |(_, miles)| miles));
            let fast = limit.is_some_and(|(limit, _)| speed > u32::from(limit) + u32::from(limit) / 20 + 1);
            ui.label(cx, ids!(compass_speed_now)).set_text(cx, &speed.to_string());
            paint_label(cx, ui, ids!(compass_speed_now), if fast { ALARM } else { INK });
            let limit = limit.map_or_else(|| unit.to_string(), |(limit, _)| format!("LIMIT {limit}"));
            ui.label(cx, ids!(compass_speed_limit)).set_text(cx, &limit);
        }
        for (number, id) in [ids!(compass_way_0), ids!(compass_way_1), ids!(compass_way_2)].into_iter().enumerate() {
            let way = self.ways.get(number);
            ui.widget(cx, id).set_visible(cx, way.is_some());
            if let Some(way) = way {
                ui.button(cx, id).set_text(cx, &guide::duration(way.seconds()));
                choose_tab(cx, ui, id, number == self.chosen);
            }
        }
        for (id, kind) in KINDS {
            choose_tab(cx, ui, id, self.kind == Some(kind));
        }
        if let Some((choice, saved)) = &self.offer {
            let via = Self::main_road(&choice.route).map_or(String::new(), |name| format!(" via {}", shorten(&name, 22)));
            ui.label(cx, ids!(compass_offer_text)).set_text(cx, &format!("{} faster{via}", guide::duration(*saved)));
        }
        ui.label(cx, ids!(compass_empty_text)).set_text(cx, &empty);
        for (id, mode) in [(ids!(compass_car), Mode::Car), (ids!(compass_bike), Mode::Bike), (ids!(compass_foot), Mode::Foot)] {
            choose_tab(cx, ui, id, self.mode == mode && (screen == Screen::Way || self.routing));
        }
        choose_tab(cx, ui, ids!(compass_ride), false);
        let hour = |time: i64| {
            let day = makepad_civil_time::local_or_utc(time).weekday();
            let today = makepad_civil_time::local_now().weekday();
            if day == today { clock(time) } else { format!("{} {}", &makepad_civil_time::weekday_name(day)[..3], clock(time)) }
        };
        let when = match self.time {
            None => "LEAVE NOW".to_string(),
            Some(time) if self.arrive => format!("ARRIVE BY {}", hour(time)).to_uppercase(),
            Some(time) => format!("LEAVE AT {}", hour(time)).to_uppercase(),
        };
        let text = |cx: &mut Cx, id: &[LiveId], text: &str| ui.button(cx, id).set_text(cx, text);
        text(cx, ids!(compass_save), if saved { "SAVED" } else { "SAVE" });
        text(cx, ids!(compass_from), if from_here { "DO NOT START HERE" } else { "START HERE" });
        text(cx, ids!(compass_go), if self.start.is_some() { "FROM MY POSITION" } else { "START" });
        text(cx, ids!(compass_end), if self.arrived { "DONE" } else { "END" });
        text(cx, ids!(compass_when), &when);
        text(cx, ids!(compass_mute), if self.voice { "MUTE" } else { "SPEAK" });
        text(cx, ids!(compass_overview), if self.following { "OVERVIEW" } else { "FOLLOW" });
        let stops = if self.stops.is_empty() { "STOPS".to_string() } else { format!("STOPS: {}", self.stops.len()) };
        text(cx, ids!(compass_stops), &stops);
        let onoff = |name: &str, on: bool| format!("{name}: {}", if on { "ON" } else { "OFF" });
        text(cx, ids!(compass_tolls), &onoff("AVOID TOLLS", self.no_tolls));
        text(cx, ids!(compass_motorways), &onoff("AVOID MOTORWAYS", self.no_motorways));
        text(cx, ids!(compass_ferries), &onoff("AVOID FERRIES", self.no_ferries));
        text(cx, ids!(compass_online), &onoff("LIVE MAP AND SEARCH", self.online));
        text(cx, ids!(compass_nearby), &onoff("FIND ME BY WI-FI TOO", self.nearby == Some(true)));
        text(cx, ids!(compass_traffic), &onoff("LIVE TRAFFIC", self.traffic));
        text(cx, ids!(compass_north), if self.north_up { "ON THE WAY: NORTH IS UP" } else { "ON THE WAY: AHEAD IS UP" });
        text(cx, ids!(compass_units), if self.metric { "DISTANCES: KILOMETRES" } else { "DISTANCES: MILES" });
        text(cx, ids!(compass_voice), if self.voice { "SPOKEN DIRECTIONS: ON" } else { "SPOKEN DIRECTIONS: OFF" });
        text(cx, ids!(compass_light), if self.light { "MAP: LIGHT" } else { "MAP: DARK" });
        text(cx, ids!(compass_delete), if self.is_sure() { "TAP AGAIN TO DELETE" } else { "DELETE" });
        text(cx, ids!(compass_main), &main);
    }
}

const INK: u32 = 0xeceae4;
const FAINT: u32 = 0x5b606b;
const ALARM: u32 = 0xe0603a;

fn paint_label(cx: &mut Cx, ui: &WidgetRef, id: &[LiveId], colour: u32) {
    let part = |shift: u32| (colour >> shift & 255) as f32 / 255.0;
    let ink = vec4(part(16), part(8), part(0), 1.0);
    let mut label = ui.widget(cx, id);
    script_apply_eval!(cx, label, {draw_text +: {color: #(ink)}});
}

/// How the arrow on the banner looks: eighths of a turn to the right, or 9 for none, 8 for a roundabout.
fn bend_of(turn: Turn) -> f32 {
    match turn {
        Turn::Depart | Turn::Merge | Turn::Ferry => 0.0,
        Turn::SlightRight | Turn::KeepRight | Turn::ExitRight => 1.0,
        Turn::Right => 2.0,
        Turn::SharpRight => 3.0,
        Turn::Around => -4.0,
        Turn::SharpLeft => -3.0,
        Turn::Left => -2.0,
        Turn::SlightLeft | Turn::KeepLeft | Turn::ExitLeft => -1.0,
        Turn::Roundabout(_) => 8.0,
        Turn::Arrive | Turn::ArriveLeft | Turn::ArriveRight | Turn::Stop(_) => 9.0,
    }
}

#[cfg(test)]
mod tests {
    use super::route::tests::{made, spot, town};
    use super::*;

    #[test]
    fn a_direction_fits_beside_the_icon() {
        assert_eq!(two_lines("Turn right onto Main Street", 27), "Turn right onto Main Street");
        assert_eq!(two_lines("At the roundabout, take the 2nd exit onto Herrengasse", 27), "At the roundabout, take the\n2nd exit onto Herrengasse");
        assert_eq!(two_lines("Fürst-Franz-Josef-Straße-Ünter", 27), "Fürst-Franz-Josef-Straße-Ün\nter");
        assert_eq!(two_lines("Keep left onto Some Road With A Very Long Name Indeed", 20), "Keep left onto Some\nRoad With A Very Lo…");
    }

    #[test]
    fn the_first_look_is_at_the_clocks_part_of_the_world() {
        let near = |text: &str, lat: f64, lon: f64| place_of_zone(text).unwrap().distance(Spot::from_degrees(lat, lon)) < 2_000.0;
        assert!(near("+404251-0740023", 40.714, -74.006) && near("+5130-00007", 51.5, -0.117) && near("-3352+15113", -33.867, 151.217));
        for wrong in ["", "+", "+40", "+4a42-07400", "x"] {
            assert!(place_of_zone(wrong).is_none(), "{wrong}");
        }
        assert!(counts_in_miles("US") && counts_in_miles("GB,GG,IM,JE") && !counts_in_miles("CH,DE,LI") && !counts_in_miles("CA,BS"));
    }

    #[test]
    fn answers_of_servers_count_only_while_they_are_wanted() {
        let mut compass = Compass { words: "castle".to_string(), searching: true, ..Compass::default() };
        let place = json!({"properties": {"name": "Castle", "osm_key": "historic", "osm_value": "castle"}, "geometry": {"coordinates": [9.5, 47.0]}});
        compass.take_word(&json!({"do": "find", "id": 1, "words": "cas", "places": [place]}));
        assert!(compass.answered.is_empty() && compass.searching);
        compass.take_word(&json!({"do": "find", "id": 2, "words": "castle", "places": [place]}));
        assert!(matches!(&compass.answered[..], [Answer::Found { places, .. }] if places[0].name == "Castle"));
        compass.take_word(&json!({"do": "find", "id": 3, "words": "castle", "message": "There is no connection."}));
        assert_eq!((compass.searching, compass.note.as_str()), (false, "There is no connection."));
        let wish = Wish { places: vec![spot(1.0, 1.0), spot(2.0, 2.0)], ..Wish::default() };
        compass.ways_asked = Some((7, wish, Purpose::Plan));
        compass.take_word(&json!({"do": "ways", "id": 6, "code": 442}));
        assert_eq!(compass.answered.len(), 1);
        compass.take_word(&json!({"do": "ways", "id": 7, "code": 442}));
        assert!(matches!(&compass.answered[1], Answer::Ways { ways: Err(error), .. } if error == "No road leads there by car."));
        assert!(compass.ways_asked.is_none());
    }

    #[test]
    fn links_to_places_are_read() {
        let at = |lat, lon, name: &str| Some(Request::Spot(lat, lon, name.to_string()));
        assert_eq!(read_link("geo:51.5,-0.12"), at(51.5, -0.12, ""));
        assert_eq!(read_link("geo:51.5,-0.12;u=35?z=12"), at(51.5, -0.12, ""));
        assert_eq!(read_link("geo:0,0?q=51.5,-0.12(Big%20Ben)"), at(51.5, -0.12, "Big Ben"));
        assert_eq!(read_link("geo:0,0?z=3&q=10+Main+Street%2C%20York"), Some(Request::Words("10 Main Street, York".to_string())));
        assert_eq!(read_link("geo:0,0?q=100%"), Some(Request::Words("100%".to_string())));
        for wrong in ["geo:", "geo:95,0", "geo:a,b", "https://x.org", "geo:NaN,0"] {
            assert_eq!(read_link(wrong), None, "{wrong}");
        }
        assert_eq!(read_request(&json!({"app": "compass"})), Ok(Request::Show));
    }

    #[test]
    fn a_tap_finds_the_place_or_the_street() {
        let mut writer = town();
        writer.node(900, super::route::tests::at(1.5, 1.5), &[("amenity", "pharmacy"), ("name", "Green Cross")]);
        let map = made("look", &mut writer);
        let place = look(&map.0, spot(1.5, 1.45), 30.0, 17.0);
        assert_eq!((place.name.as_str(), place.kind), ("Green Cross", kinds::PHARMACY));
        assert!(place.detail.starts_with("Pharmacy"));
        // Nobody means what the map does not show from so far away.
        assert_ne!(look(&map.0, spot(1.5, 1.45), 30.0, 15.0).name, "Green Cross");
        let street = look(&map.0, spot(1.05, 2.5), 30.0, 17.0);
        assert_eq!(street.name, "Second Street");
        assert!(look(&map.0, spot(1.5, 2.5), 10.0, 17.0).name.starts_with("Near "));
    }

    #[test]
    fn only_saved_places_and_settings_are_kept() {
        let data = std::env::temp_dir().join(format!("compass-keep-{}", std::process::id()));
        let mut compass = Compass::default();
        compass.load(&data);
        let place = Place { name: "Home".to_string(), detail: "Main Street".to_string(), kind: kinds::OTHER, spot: spot(1.0, 1.0), facts: Facts::default() };
        compass.saved.push(place.clone());
        compass.words = "a secret search".to_string();
        compass.place = Some(Place { name: "Clinic".to_string(), ..place.clone() });
        compass.here = Some(Here { fix: Fix { spot: spot(3.0, 3.0), ..Fix::default() }, since: Instant::now() });
        compass.goal = compass.place.clone();
        compass.stops.push(Place { name: "Shelter".to_string(), ..place.clone() });
        (compass.metric, compass.light) = (false, true);
        compass.last_view = Some((52.09, 5.12, 13.0));
        compass.online = false;
        compass.keep();
        let files: Vec<_> = fs::read_dir(data.join("compass")).unwrap().map(|file| file.unwrap().file_name()).collect();
        assert_eq!(files, ["compass.json"]);
        let text = fs::read_to_string(data.join("compass/compass.json")).unwrap();
        assert!(!text.contains("secret") && !text.contains("Clinic") && !text.contains("Shelter"));
        let mut again = Compass::default();
        again.load(&data);
        fs::remove_dir_all(&data).unwrap();
        assert!(!again.metric && again.voice && again.light && !again.online);
        assert_eq!(again.last_view, Some((52.09, 5.12, 13.0)));
        assert_eq!(again.saved[0].name, "Home");
        assert!(again.saved[0].spot.distance(place.spot) < 0.1);
    }
}
