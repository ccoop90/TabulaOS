//! Makes the map of a region out of OpenStreetMap's data.
//!
//! This needs much memory and all processors for a while, so the shell runs itself once more
//! for it: `mobile-os-shell --build-map DATA MAP NAME`.

use super::kinds;
use super::pbf::{self, Element, Kind, Tags};
use super::region::{
    tile_key, Ban, Bounds, Feature, Spot, BANS, CAR, ISLAND, LEVELS, LIGHTS, LINK, MAGIC, NO_CARS, PARTS, ROAD, STEPS,
};
use super::facts::Facts;
use super::search::fold;
use super::shape::{cut_line, cut_ring, in_tile, inside, sea, simpler, turning, Point};
use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;

/// About a quarter of a pixel.
const UNSEEN: f64 = 1.5;
/// Areas that are smaller than this on the less detailed levels are left out.
const SMALLEST: f64 = 14.0;
/// Longer texts are cut, in bytes.
const LONGEST: usize = 600;
/// So many tiles the sea goes on beyond the last coast, for each level.
const SEA_BEYOND: [u32; 3] = [1, 3, 16];

/// The argument that makes the shell build a map and nothing else.
pub const OPTION: &str = "--build-map";

/// Builds a map for `compass-service.py`, which reads how far it is from the output.
pub fn answer(arguments: impl Iterator<Item = OsString>) -> i32 {
    let arguments: Vec<_> = arguments.collect();
    let [data, map, name] = arguments.as_slice() else {
        eprintln!("Usage: {OPTION} DATA MAP NAME");
        return 2;
    };
    let told = Cell::new(u32::MAX);
    let say = |share: f64| {
        let share = (share * 100.0) as u32;
        if told.replace(share) != share {
            println!("{share}");
        }
    };
    match build(Path::new(data), Path::new(map), &name.to_string_lossy(), say) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("{error}");
            1
        }
    }
}

/// Names and the like, each only once.
struct Texts {
    bytes: Vec<u8>,
    known: HashMap<String, u32>,
}

impl Texts {
    fn new() -> Self {
        // The first place means that there is no text.
        Self { bytes: vec![0, 0], known: HashMap::new() }
    }

    fn put(&mut self, text: &str) -> u32 {
        if text.is_empty() {
            return 0;
        }
        if let Some(place) = self.known.get(text) {
            return *place;
        }
        let end = text.char_indices().map(|(place, _)| place).take_while(|place| *place <= LONGEST).last();
        let short = if text.len() > LONGEST { &text[..end.unwrap_or(0)] } else { text };
        let place = self.bytes.len() as u32;
        self.bytes.extend((short.len() as u16).to_le_bytes());
        self.bytes.extend(short.as_bytes());
        self.known.insert(text.to_string(), place);
        place
    }

    fn get(&self, place: u32) -> &str {
        let from = place as usize;
        let size = u16::from_le_bytes([self.bytes[from], self.bytes[from + 1]]) as usize;
        std::str::from_utf8(&self.bytes[from + 2..from + 2 + size]).unwrap_or("")
    }
}

/// What the tags of something say, as far as the map wants to know.
#[derive(Default)]
struct Said {
    area: u8,
    line: u8,
    point: u8,
    coast: bool,
    road: Option<kinds::Way>,
    /// Most things have none, and there are millions of them.
    words: Option<Box<Words>>,
}

#[derive(Default, PartialEq)]
struct Words {
    name: String,
    number: String,
    toward: String,
    house: String,
    street: String,
    /// The arrows on the lanes along the road and against it.
    lanes: (String, String),
    facts: String,
}

const NO_WORDS: &Words = &Words {
    name: String::new(),
    number: String::new(),
    toward: String::new(),
    house: String::new(),
    street: String::new(),
    lanes: (String::new(), String::new()),
    facts: String::new(),
};

/// Names in scripts that the map cannot draw are replaced, if there is another one.
fn name_in(tags: &Tags) -> String {
    let name = tags.get("name").unwrap_or("");
    let drawn = |name: &str| name.chars().all(|letter| (letter as u32) < 0x530 || (0x1e00..0x2200).contains(&(letter as u32)));
    if drawn(name) {
        return name.to_string();
    }
    let other = ["name:en", "int_name", "name:latin"].into_iter().find_map(|key| tags.get(key));
    other.unwrap_or(name).to_string()
}

impl Said {
    fn from(tags: &Tags) -> Self {
        if tags.is_empty() {
            return Self::default();
        }
        let text = |key: &str| tags.get(key).unwrap_or("").to_string();
        let toward = [text("destination:ref"), text("destination")];
        let toward: Vec<_> = toward.iter().filter(|part| !part.is_empty()).map(|part| part.replace(';', ", ")).collect();
        let (point, road) = (kinds::point(tags).unwrap_or(0), kinds::road(tags));
        let lanes = |side: &str| tags.get(side).filter(|arrows| arrows.contains(|letter: char| letter.is_alphabetic() || letter == '|'));
        let lanes = match road {
            Some(road) => {
                let along = lanes("turn:lanes:forward").or(lanes("turn:lanes").filter(|_| road.backward & CAR == 0));
                (along.unwrap_or("").to_string(), lanes("turn:lanes:backward").unwrap_or("").to_string())
            }
            None => Default::default(),
        };
        let words = Words {
            name: name_in(tags),
            number: text("ref").replace(';', " / "),
            toward: toward.join(" "),
            house: text("addr:housenumber"),
            street: text("addr:street"),
            lanes,
            facts: if point > 0 && !kinds::is_settlement(point) { Facts::from(tags).text() } else { String::new() },
        };
        Self {
            area: kinds::area(tags).unwrap_or(0),
            line: kinds::line(tags).unwrap_or(0),
            point,
            coast: tags.is("natural", "coastline"),
            road,
            words: (words != *NO_WORDS).then(|| Box::new(words)),
        }
    }

    fn words(&self) -> &Words {
        self.words.as_deref().unwrap_or(NO_WORDS)
    }

    fn matters(&self) -> bool {
        self.area > 0 || self.line > 0 || self.point > 0 || self.coast || self.road.is_some() || !self.words().house.is_empty()
    }
}

struct WayData {
    id: i64,
    nodes: Vec<i64>,
    said: Said,
}

struct Area {
    /// The ways that it is made of, and whether they lie around a hole.
    ways: Vec<(i64, bool)>,
    said: Said,
}

struct Banned {
    from: i64,
    node: i64,
    to: i64,
    only: bool,
}

/// The places of the nodes that are needed.
struct Nodes {
    ids: Vec<i64>,
    spots: Vec<Spot>,
}

const NOWHERE: Spot = Spot { x: 0, y: 0 };

impl Nodes {
    fn get(&self, id: i64) -> Option<Spot> {
        let place = self.ids.binary_search(&id).ok()?;
        Some(self.spots[place]).filter(|spot| *spot != NOWHERE)
    }

    fn line(&self, ids: &[i64]) -> Vec<Spot> {
        ids.iter().filter_map(|id| self.get(*id)).collect()
    }
}

/// Collects what each tile shows.
#[derive(Default)]
struct Tiles {
    tiles: HashMap<u64, Vec<u8>>,
    /// The coasts, with their tiles, for each level.
    coasts: [HashMap<(u32, u32), Vec<Vec<Point>>>; 3],
}

fn whole(points: &[Point]) -> Vec<(i32, i32)> {
    let mut whole: Vec<_> = points.iter().map(|point| (point.0.round() as i32, point.1.round() as i32)).collect();
    whole.dedup();
    whole
}

/// The tiles that a line or ring touches, and its points in steps from the first of them.
fn spread(spots: &[Spot], level: u8) -> ((u32, u32, u32, u32), Vec<Point>) {
    let mut bounds = Bounds::NOTHING;
    spots.iter().for_each(|spot| bounds.add(*spot));
    let ((west, north), (east, south)) = (bounds.from.tile(level), bounds.to.tile(level));
    ((west, north, east, south), spots.iter().map(|spot| in_tile(*spot, level, (west, north))).collect())
}

fn has_area(level: u8, kind: u8) -> bool {
    use kinds::*;
    match level {
        8 => matches!(kind, TOWN | WOOD | ICE | WATER),
        11 => matches!(kind, TOWN | WORKS | FARM | GRASS | WOOD | SAND | ICE | PARK | WATER | AIRFIELD),
        _ => true,
    }
}

fn has_line(level: u8, kind: u8, link: bool) -> bool {
    use kinds::*;
    match level {
        8 => !link && matches!(kind, BORDER | STATE_BORDER | PRIMARY | TRUNK | MOTORWAY),
        11 => !link && matches!(kind, RIVER | BORDER | STATE_BORDER | FERRY | RUNWAY | TERTIARY | SECONDARY | PRIMARY | RAIL)
            || matches!(kind, TRUNK | MOTORWAY),
        _ => true,
    }
}

fn has_point(level: u8, kind: u8) -> bool {
    use kinds::*;
    match level {
        8 => matches!(kind, CITY | SMALL_CITY),
        11 => matches!(kind, CITY | SMALL_CITY | VILLAGE | SUBURB | PEAK),
        _ => true,
    }
}

impl Tiles {
    fn put(&mut self, level: u8, tile: (u32, u32), feature: &Feature) {
        feature.write(self.tiles.entry(tile_key(level, tile.0, tile.1)).or_default());
    }

    fn area(&mut self, kind: u8, rings: &[(Vec<Spot>, bool)]) {
        for level in LEVELS {
            if !has_area(level, kind) {
                continue;
            }
            let mut parts: HashMap<(u32, u32), Vec<Vec<(i32, i32)>>> = HashMap::new();
            for (ring, hole) in rings {
                let (tiles, points) = spread(ring, level);
                let (wide, high) = points.iter().fold((0.0f64, 0.0f64), |(wide, high), point| {
                    (wide.max((point.0 - points[0].0).abs()), high.max((point.1 - points[0].1).abs()))
                });
                if wide.max(high) < if level == 14 { 2.0 } else { SMALLEST } {
                    continue;
                }
                let mut points = simpler(&points, UNSEEN);
                points.pop();
                if points.len() < 3 {
                    continue;
                }
                // Around a hole it goes the other way, which is how the painter knows it.
                if (turning(&points) < 0.0) != *hole {
                    points.reverse();
                }
                cut_ring(&points, tiles, |tile, part| {
                    let part = whole(&part);
                    if part.len() > 2 {
                        parts.entry(tile).or_default().push(part);
                    }
                });
            }
            for (tile, parts) in parts {
                self.put(level, tile, &Feature { kind, parts, ..Feature::default() });
            }
        }
    }

    fn line(&mut self, kind: u8, link: bool, name: u32, number: u32, spots: &[Spot]) {
        for level in LEVELS {
            if !has_line(level, kind, link) {
                continue;
            }
            self.cut_line(level, spots, |tiles, tile, part| {
                let parts = vec![whole(&part)].into_iter().filter(|part| part.len() > 1).collect::<Vec<_>>();
                if !parts.is_empty() {
                    let name = if level == 14 { name } else { 0 };
                    tiles.put(level, tile, &Feature { kind, name, number, parts });
                }
            });
        }
    }

    fn cut_line(&mut self, level: u8, spots: &[Spot], mut found: impl FnMut(&mut Self, (u32, u32), Vec<Point>)) {
        let ((west, north, east, south), points) = spread(spots, level);
        let points = simpler(&points, UNSEEN);
        // A long line that crosses the map touches few of the tiles around it.
        let mut touched = HashSet::new();
        for pair in points.windows(2) {
            let tile = |place: f64, most: u32| ((place / STEPS).floor().max(0.0) as u32).min(most);
            let span = |a: f64, b: f64, most: u32| tile(a.min(b) - 30.0, most)..=tile(a.max(b) + 30.0, most);
            for x in span(pair[0].0, pair[1].0, east - west) {
                for y in span(pair[0].1, pair[1].1, south - north) {
                    touched.insert((x, y));
                }
            }
        }
        let mut touched: Vec<_> = touched.into_iter().collect();
        touched.sort_unstable();
        for (x, y) in touched {
            let (left, top) = (f64::from(x) * STEPS, f64::from(y) * STEPS);
            let here: Vec<_> = points.iter().map(|point| (point.0 - left, point.1 - top)).collect();
            for part in cut_line(&here) {
                found(self, (west + x, north + y), part);
            }
        }
    }

    fn point(&mut self, kind: u8, name: u32, spot: Spot) {
        for level in LEVELS {
            if has_point(level, kind) {
                let tile = spot.tile(level);
                let parts = vec![whole(&[in_tile(spot, level, tile)])];
                self.put(level, tile, &Feature { kind, name, number: 0, parts });
            }
        }
    }

    fn coast(&mut self, spots: &[Spot]) {
        for (place, level) in LEVELS.into_iter().enumerate() {
            self.cut_line(level, spots, |tiles, tile, part| tiles.coasts[place].entry(tile).or_default().push(part));
        }
    }

    /// Fills the sea once all coasts are known.
    fn sea(&mut self) {
        for (place, level) in LEVELS.into_iter().enumerate() {
            let coasts = std::mem::take(&mut self.coasts[place]);
            let side = 1u32 << level;
            // The land and the sea both spread from the coasts, side by side: an empty tile is what the
            // nearest coast says. Without the land, the sea would flow round the end of a map's coast.
            let (mut waiting, mut seas) = (VecDeque::new(), VecDeque::new());
            let water = |rings: Vec<Vec<Point>>| Feature {
                kind: kinds::SEA,
                parts: rings.iter().map(|ring| whole(ring)).filter(|ring| ring.len() > 2).collect(),
                ..Feature::default()
            };
            let mut tiles: Vec<_> = coasts.iter().collect();
            tiles.sort_unstable_by_key(|(tile, _)| **tile);
            for (tile, coasts) in tiles {
                let (rings, complete) = sea(coasts);
                // Where both corners of a side are in the sea, it goes on behind that side.
                let corner = |x: f64, y: f64| inside(&rings, (x * STEPS, y * STEPS));
                let [nw, ne, se, sw] = [corner(0.0, 0.0), corner(1.0, 0.0), corner(1.0, 1.0), corner(0.0, 1.0)];
                for (open, step) in [(nw && ne, (0, -1)), (ne && se, (1, 0)), (se && sw, (0, 1)), (sw && nw, (-1, 0))] {
                    let wet = open && complete;
                    if wet { &mut seas } else { &mut waiting }.push_back((*tile, step, SEA_BEYOND[place], wet));
                }
                self.put(level, *tile, &water(rings));
            }
            waiting.extend(seas);
            let full = water(vec![vec![(-24.0, -24.0), (4120.0, -24.0), (4120.0, 4120.0), (-24.0, 4120.0)]]);
            let mut known = HashSet::new();
            while let Some(((x, y), (right, down), left, wet)) = waiting.pop_front() {
                let next = (x.wrapping_add_signed(right), y.wrapping_add_signed(down));
                if left == 0 || next.0 >= side || next.1 >= side || coasts.contains_key(&next) || !known.insert(next) {
                    continue;
                }
                if wet {
                    self.put(level, next, &full);
                }
                for step in [(0, -1), (1, 0), (0, 1), (-1, 0)] {
                    waiting.push_back((next, step, left - 1, wet));
                }
            }
        }
    }
}

/// Joins ways that touch each other to rings.
fn rings(ways: Vec<Vec<i64>>) -> Vec<Vec<i64>> {
    let mut open: Vec<Vec<i64>> = ways.into_iter().filter(|way| way.len() > 1).collect();
    let mut closed = Vec::new();
    while let Some(mut ring) = open.pop() {
        while ring.first() != ring.last() {
            let end = ring[ring.len() - 1];
            let Some(place) = open.iter().position(|way| way[0] == end || way[way.len() - 1] == end) else {
                break;
            };
            let mut next = open.swap_remove(place);
            if next[0] != end {
                next.reverse();
            }
            ring.extend(&next[1..]);
        }
        if ring.first() == ring.last() && ring.len() > 3 {
            closed.push(ring);
        }
    }
    closed
}

fn middle(spots: &[Spot]) -> Spot {
    let mut bounds = Bounds::NOTHING;
    spots.iter().for_each(|spot| bounds.add(*spot));
    bounds.middle()
}

/// The towns, to tell where a street is.
struct Towns(HashMap<(u32, u32), Vec<(Spot, u32, f64)>>);

impl Towns {
    const LEVEL: u8 = 9;

    fn put(&mut self, kind: u8, name: u32, spot: Spot) {
        let reach = match kind {
            kinds::CITY => 3.0,
            kinds::SMALL_CITY => 1.7,
            kinds::VILLAGE => 1.0,
            _ => return,
        };
        self.0.entry(spot.tile(Self::LEVEL)).or_default().push((spot, name, reach));
    }

    fn of(&self, spot: Spot) -> u32 {
        let (x, y) = spot.tile(Self::LEVEL);
        let mut best = (40_000.0, 0);
        for near in (x.saturating_sub(1)..=x + 1).flat_map(|x| (y.saturating_sub(1)..=y + 1).map(move |y| (x, y))) {
            for (town, name, reach) in self.0.get(&near).into_iter().flatten() {
                let distance = spot.distance(*town) / reach;
                if distance < best.0 {
                    best = (distance, *name);
                }
            }
        }
        best.1
    }
}

struct Found {
    spot: Spot,
    kind: u8,
    name: u32,
    within: u32,
    facts: u32,
    words: String,
    houses: Vec<(u32, Spot)>,
}

/// Everything that can be found. Streets are put together from their roads and houses.
#[derive(Default)]
struct Finds {
    found: Vec<Found>,
    /// By their name and their town.
    streets: HashMap<(u32, u32), Found>,
}

impl Finds {
    fn street(&mut self, texts: &mut Texts, towns: &Towns, name: &str, spot: Spot, house: &str) {
        let within = towns.of(spot);
        let place = texts.put(name);
        let street = self.streets.entry((place, within)).or_insert_with(|| Found {
            spot,
            kind: kinds::STREET_NAME,
            name: place,
            within,
            facts: 0,
            words: fold(&format!("{name} {}", texts.get(within))),
            houses: Vec::new(),
        });
        if !house.is_empty() {
            street.houses.push((texts.put(house), spot));
        }
    }

    fn place(&mut self, texts: &mut Texts, towns: &Towns, tiles: &mut Tiles, said: &Said, spot: Spot) {
        if !said.words().house.is_empty() && !said.words().street.is_empty() {
            self.street(texts, towns, &said.words().street, spot, &said.words().house);
        }
        if said.point == 0 || said.words().name.is_empty() && !kinds::useful_without_name(said.point) {
            return;
        }
        let name = texts.put(&said.words().name);
        tiles.point(said.point, name, spot);
        let within = if (kinds::CITY..=kinds::VILLAGE).contains(&said.point) { 0 } else { towns.of(spot) };
        let words = fold(&format!("{} {} {}", said.words().name, kinds::words_of(said.point), texts.get(within)));
        let facts = texts.put(&said.words().facts);
        self.found.push(Found { spot, kind: said.point, name, within, facts, words, houses: Vec::new() });
    }
}

fn wide(out: &mut Vec<u8>, numbers: &[u32]) {
    numbers.iter().for_each(|number| out.extend(number.to_le_bytes()));
}

/// Reads `data` and writes the map. `say` gets the share that is done, from 0 to 1.
pub fn build(data: &Path, map: &Path, name: &str, say: impl Fn(f64)) -> io::Result<()> {
    let size = data.metadata()?.len().max(1) as f64;

    // First the relations, which say which ways are needed.
    let (mut areas, mut banned) = (Vec::new(), Vec::new());
    pbf::blocks(
        data,
        |block| {
            let (mut areas, mut banned) = (Vec::new(), Vec::new());
            block.elements(Kind::Relation, |element| {
                let Element::Relation { members, tags } = element else {
                    return;
                };
                let with = |role: &str, kind: Kind| -> Vec<i64> {
                    members.iter().filter(|member| member.role == role && member.kind == kind).map(|member| member.id).collect()
                };
                if tags.is("type", "multipolygon") {
                    let said = Said::from(&tags);
                    if said.area > 0 || said.point > 0 {
                        let ways = members.iter().filter(|member| member.kind == Kind::Way);
                        areas.push(Area { ways: ways.map(|member| (member.id, member.role == "inner")).collect(), said });
                    }
                } else if tags.is("type", "restriction") {
                    let rule = tags.get("restriction").or(tags.get("restriction:motorcar")).unwrap_or("");
                    let spared = tags.get("except").unwrap_or("").split(';').any(|who| who.trim() == "motorcar");
                    if !(rule.starts_with("no_") || rule.starts_with("only_")) || spared {
                        return;
                    }
                    for from in with("from", Kind::Way) {
                        for to in with("to", Kind::Way) {
                            for node in with("via", Kind::Node) {
                                banned.push(Banned { from, node, to, only: rule.starts_with("only_") });
                            }
                        }
                    }
                }
            });
            (areas, banned)
        },
        |(more_areas, more_banned), read| {
            areas.extend(more_areas);
            banned.extend(more_banned);
            say(0.15 * read as f64 / size);
        },
    )?;
    let members: HashSet<i64> = areas.iter().flat_map(|area: &Area| area.ways.iter().map(|(way, _)| *way)).collect();

    let mut ways: Vec<WayData> = Vec::new();
    pbf::blocks(
        data,
        |block| {
            let mut ways = Vec::new();
            block.elements(Kind::Way, |element| {
                if let Element::Way { id, nodes, tags } = element {
                    let said = Said::from(&tags);
                    if said.matters() || members.contains(&id) {
                        ways.push(WayData { id, nodes, said });
                    }
                }
            });
            ways
        },
        |more, read| {
            ways.extend(more);
            say(0.15 + 0.2 * read as f64 / size);
        },
    )?;

    let mut ids: Vec<i64> = ways.iter().flat_map(|way| way.nodes.iter().copied()).collect();
    ids.sort_unstable();
    ids.dedup();
    let mut nodes = Nodes { spots: vec![NOWHERE; ids.len()], ids };
    let mut points: Vec<(Spot, Said)> = Vec::new();
    let mut special: HashMap<i64, (u32, String)> = HashMap::new();
    let needed = &nodes.ids;
    let spots = &mut nodes.spots;
    pbf::blocks(
        data,
        |block| {
            let (mut places, mut points, mut special) = (Vec::new(), Vec::new(), Vec::new());
            block.elements(Kind::Node, |element| {
                let Element::Node { id, place, tags } = element else {
                    return;
                };
                let spot = Spot::from_degrees(f64::from(place.0) / 1e7, f64::from(place.1) / 1e7);
                let wanted = needed.binary_search(&id).ok();
                places.extend(wanted.map(|place| (place, spot)));
                if tags.is_empty() {
                    return;
                }
                if wanted.is_some() {
                    let stops = if kinds::stops_cars(&tags) { NO_CARS } else { 0 };
                    let lights = if tags.is("highway", "traffic_signals") { LIGHTS } else { 0 };
                    let exit = if tags.is("highway", "motorway_junction") { tags.get("ref").unwrap_or("") } else { "" };
                    if stops | lights != 0 || !exit.is_empty() {
                        special.push((id, (stops | lights, exit.to_string())));
                    }
                }
                let said = Said::from(&tags);
                if said.point > 0 || !said.words().house.is_empty() {
                    points.push((spot, said));
                }
            });
            (places, points, special)
        },
        |(places, more_points, more_special), read| {
            places.into_iter().for_each(|(place, spot)| spots[place] = spot);
            points.extend(more_points);
            special.extend(more_special);
            say(0.35 + 0.25 * read as f64 / size);
        },
    )?;

    let mut texts = Texts::new();
    let mut tiles = Tiles::default();
    let mut bounds = Bounds::NOTHING;
    let mut towns = Towns(HashMap::new());
    for (spot, said) in &points {
        let name = texts.put(&said.words().name);
        if name > 0 {
            towns.put(said.point, name, *spot);
        }
    }

    let mut finds = Finds::default();
    for (spot, said) in &points {
        finds.place(&mut texts, &towns, &mut tiles, said, *spot);
    }

    // Areas that are made of several ways.
    let way_places: HashMap<i64, usize> =
        ways.iter().enumerate().filter(|(_, way)| members.contains(&way.id)).map(|(place, way)| (way.id, place)).collect();
    for area in &areas {
        let side = |hole: bool| -> Vec<(Vec<Spot>, bool)> {
            let parts = area.ways.iter().filter(|(_, inner)| *inner == hole);
            let parts = parts.filter_map(|(id, _)| way_places.get(id)).map(|place| ways[*place].nodes.clone()).collect();
            rings(parts).into_iter().map(|ring| (nodes.line(&ring), hole)).filter(|(ring, _)| ring.len() > 3).collect()
        };
        let outer = side(false);
        let Some(largest) = outer.iter().max_by_key(|(ring, _)| ring.len()) else {
            continue;
        };
        let spot = middle(&largest.0);
        finds.place(&mut texts, &towns, &mut tiles, &area.said, spot);
        if area.said.area > 0 {
            tiles.area(area.said.area, &outer.into_iter().chain(side(true)).collect::<Vec<_>>());
        }
    }

    // Everything else that is made of one way.
    let total = ways.len().max(1) as f64;
    for (place, way) in ways.iter().enumerate() {
        if place % 4096 == 0 {
            say(0.6 + 0.25 * place as f64 / total);
        }
        let (said, spots) = (&way.said, nodes.line(&way.nodes));
        if spots.len() < 2 {
            continue;
        }
        let closed = way.nodes.first() == way.nodes.last() && spots.len() > 3;
        if said.coast {
            tiles.coast(&spots);
        }
        if closed && (said.point > 0 || !said.words().house.is_empty()) {
            finds.place(&mut texts, &towns, &mut tiles, said, middle(&spots));
        }
        if closed && said.area > 0 && said.road.is_none() {
            tiles.area(said.area, &[(spots.clone(), false)]);
        }
        if said.line > 0 && said.road.is_none() {
            tiles.line(said.line, false, texts.put(&said.words().name), 0, &spots);
        }
        if let Some(road) = said.road {
            spots.iter().for_each(|spot| bounds.add(*spot));
            let (name, number) = (texts.put(&said.words().name), texts.put(&said.words().number));
            tiles.line(road.kind, road.flags & LINK != 0, name, number, &spots);
            if !said.words().name.is_empty() {
                finds.street(&mut texts, &towns, &said.words().name, spots[spots.len() / 2], "");
            }
        }
    }
    tiles.sea();
    say(0.86);
    if bounds == Bounds::NOTHING {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "there is no road in this data"));
    }

    // The roads, from one junction to the next.
    let mut uses: HashMap<i64, u32> = HashMap::new();
    let with_road = |way: &&WayData| way.said.road.is_some();
    for way in ways.iter().filter(with_road) {
        let last = way.nodes.len() - 1;
        for (place, node) in way.nodes.iter().enumerate() {
            *uses.entry(*node).or_default() += if place == 0 || place == last { 2 } else { 1 };
        }
    }
    let is_node = |id: &i64| uses.get(id).is_some_and(|uses| *uses > 1) || special.get(id).is_some_and(|special| special.0 & NO_CARS != 0);
    struct Piece {
        from: u32,
        to: u32,
        forward: u32,
        backward: u32,
    }
    let mut numbers: HashMap<i64, u32> = HashMap::new();
    let mut graph_nodes: Vec<(Spot, i64)> = Vec::new();
    let mut pieces: Vec<Piece> = Vec::new();
    let (mut roads, mut shapes) = (Vec::new(), Vec::new());
    let mut road_flags: Vec<u32> = Vec::new();
    let mut grid: Vec<(u32, u32)> = Vec::new();
    let ban_ways: HashSet<i64> = banned.iter().flat_map(|ban: &Banned| [ban.from, ban.to]).collect();
    let mut at_bans: HashMap<(i64, i64), Vec<u32>> = HashMap::new();
    for way in ways.iter().filter(with_road) {
        let Some(road) = way.said.road else {
            continue;
        };
        let known: Vec<(i64, Spot)> = way.nodes.iter().filter_map(|id| Some((*id, nodes.get(*id)?))).collect();
        let mut from = 0;
        for to in 1..known.len() {
            if to + 1 < known.len() && !is_node(&known[to].0) {
                continue;
            }
            let part = &known[from..=to];
            from = to;
            let metres: f64 = part.windows(2).map(|pair| pair[0].1.distance(pair[1].1)).sum();
            let ends = [part[0], part[part.len() - 1]].map(|(id, spot)| {
                *numbers.entry(id).or_insert_with(|| {
                    graph_nodes.push((spot, id));
                    graph_nodes.len() as u32 - 1
                })
            });
            let number = pieces.len() as u32;
            let (shape, count) = (shapes.len() as u32 / 8, part.len() as u32);
            let mut cells: Vec<u32> = Vec::new();
            for pair in part.windows(2) {
                wide(&mut shapes, &[pair[0].1.x, pair[0].1.y]);
                let (a, b) = (pair[0].1.tile(14), pair[1].1.tile(14));
                for x in a.0.min(b.0)..=a.0.max(b.0) {
                    for y in a.1.min(b.1)..=a.1.max(b.1) {
                        cells.push(x << 14 | y);
                    }
                }
            }
            wide(&mut shapes, &[part[part.len() - 1].1.x, part[part.len() - 1].1.y]);
            cells.sort_unstable();
            cells.dedup();
            grid.extend(cells.into_iter().map(|cell| (cell, number)));
            let said = &way.said;
            let (name, sign, toward) = (texts.put(&said.words().name), texts.put(&said.words().number), texts.put(&said.words().toward));
            // The arrows are painted where the way ends, which is at most a few roads before the junction.
            let lanes = (texts.put(&said.words().lanes.0), texts.put(&said.words().lanes.1));
            wide(&mut roads, &[
                shape, count, name, sign, toward, (metres as f32).to_bits(), 0, u32::from(road.kind) | u32::from(road.speed) << 8 | u32::from(road.limit.0) << 16 | u32::from(road.limit.1) << 24,
                ends[0], ends[1], lanes.0, lanes.1,
            ]);
            road_flags.push(road.flags);
            if ban_ways.contains(&way.id) {
                for end in [part[0].0, part[part.len() - 1].0] {
                    at_bans.entry((way.id, end)).or_default().push(number);
                }
            }
            pieces.push(Piece { from: ends[0], to: ends[1], forward: road.forward, backward: road.backward });
        }
    }
    drop(ways);

    // Car parks and the like that no road leads to would catch routes that begin near them.
    let mut groups: Vec<u32> = (0..graph_nodes.len() as u32).collect();
    fn group(groups: &mut [u32], mut node: u32) -> u32 {
        while groups[node as usize] != node {
            groups[node as usize] = groups[groups[node as usize] as usize];
            node = groups[node as usize];
        }
        node
    }
    let blocked = |node: u32| special.get(&graph_nodes[node as usize].1).is_some_and(|special| special.0 & NO_CARS != 0);
    let for_cars = |piece: &Piece| (piece.forward | piece.backward) & CAR != 0;
    for piece in pieces.iter().filter(|piece| for_cars(piece) && !blocked(piece.from) && !blocked(piece.to)) {
        let (a, b) = (group(&mut groups, piece.from), group(&mut groups, piece.to));
        groups[a as usize] = b;
    }
    let mut sizes: HashMap<u32, usize> = HashMap::new();
    for piece in pieces.iter().filter(|piece| for_cars(piece)) {
        *sizes.entry(group(&mut groups, piece.from)).or_default() += 1;
    }
    let largest = sizes.values().copied().max().unwrap_or(0);
    for (place, piece) in pieces.iter().enumerate() {
        let size = sizes.get(&group(&mut groups, piece.from)).copied().unwrap_or(0);
        if for_cars(piece) && size < 60.min(largest) {
            road_flags[place] |= ISLAND;
        }
        roads[place * ROAD + 24..place * ROAD + 28].copy_from_slice(&road_flags[place].to_le_bytes());
    }

    let mut links: Vec<(u32, u32, u32, u32)> = Vec::new();
    for (place, piece) in pieces.iter().enumerate() {
        let place = place as u32;
        if piece.forward != 0 {
            links.push((piece.from, piece.to, place, piece.forward));
        }
        if piece.backward != 0 {
            links.push((piece.to, piece.from, place | 1 << 31, piece.backward));
        }
    }
    links.sort_unstable();
    let mut bans: Vec<Ban> = Vec::new();
    for ban in &banned {
        let Some(node) = numbers.get(&ban.node).copied() else {
            continue;
        };
        let at = |way: i64| at_bans.get(&(way, ban.node)).map_or(&[][..], Vec::as_slice);
        for from in at(ban.from) {
            for to in at(ban.to) {
                bans.push(Ban { node, from: *from, to: *to, only: ban.only });
            }
        }
    }
    bans.sort_unstable_by_key(|ban| (ban.node, ban.from, ban.to));
    let mut ban_bytes = Vec::new();
    bans.iter().for_each(|ban| wide(&mut ban_bytes, &[ban.node, ban.from, ban.to, u32::from(ban.only)]));

    let (mut node_bytes, mut link_bytes) = (Vec::new(), Vec::new());
    let mut next = 0;
    for (place, (spot, id)) in graph_nodes.iter().enumerate() {
        let (mut flags, exit) = special.get(id).map_or((0, ""), |(flags, exit)| (*flags, exit.as_str()));
        if bans.binary_search_by_key(&(place as u32), |ban| ban.node).is_ok() {
            flags |= BANS;
        }
        wide(&mut node_bytes, &[spot.x, spot.y, next as u32, flags, texts.put(exit)]);
        while next < links.len() && links[next].0 as usize == place {
            next += 1;
        }
    }
    wide(&mut node_bytes, &[0, 0, links.len() as u32, 0, 0]);
    links.iter().for_each(|(_, to, road, access)| wide(&mut link_bytes, &[*to, *road, *access]));

    grid.sort_unstable();
    let (mut grid_index, mut grid_bytes, mut last) = (Vec::new(), Vec::new(), None);
    for (place, (cell, road)) in grid.iter().enumerate() {
        if last != Some(*cell) {
            last = Some(*cell);
            wide(&mut grid_index, &[*cell, place as u32]);
        }
        wide(&mut grid_bytes, &[*road]);
    }
    say(0.92);

    let Finds { mut found, streets } = finds;
    found.extend(streets.into_values());
    found.sort_by(|a, b| (a.kind, a.spot).cmp(&(b.kind, b.spot)));
    let (mut entries, mut houses) = (Vec::new(), Vec::new());
    for each in &mut found {
        each.houses.sort_unstable();
        each.houses.dedup();
        let place = (houses.len() / 12) as u32;
        each.houses.iter().for_each(|(number, spot)| wide(&mut houses, &[*number, spot.x, spot.y]));
        wide(&mut entries, &[each.spot.x, each.spot.y, each.name, each.within, place, each.houses.len() as u32, each.facts]);
        entries.extend([each.kind, 0]);
        entries.extend((each.words.len() as u16).to_le_bytes());
        entries.extend(each.words.as_bytes());
    }

    let mut keys: Vec<_> = tiles.tiles.into_iter().collect();
    keys.sort_unstable_by_key(|(key, _)| *key);
    let (mut tile_index, mut tile_bytes) = (Vec::new(), Vec::new());
    let threads = std::thread::available_parallelism().map_or(4, usize::from).clamp(1, 8);
    for group in keys.chunks(4096) {
        let packed: Vec<Vec<u8>> = std::thread::scope(|scope| {
            let work = |part: &[(u64, Vec<u8>)]| {
                part.iter().map(|(_, tile)| miniz_oxide::deflate::compress_to_vec(tile, 6)).collect::<Vec<_>>()
            };
            let parts: Vec<_> = group.chunks(group.len().div_ceil(threads)).map(|part| scope.spawn(move || work(part))).collect();
            parts.into_iter().flat_map(|part| part.join().unwrap_or_default()).collect()
        });
        if packed.len() != group.len() {
            return Err(io::Error::other("the tiles could not be packed"));
        }
        for ((key, _), packed) in group.iter().zip(packed) {
            tile_index.extend(key.to_le_bytes());
            tile_index.extend((tile_bytes.len() as u64).to_le_bytes());
            tile_index.extend((packed.len() as u32).to_le_bytes());
            tile_bytes.extend(packed);
        }
    }
    say(0.97);

    let about = serde_json::json!({
        "name": name, "bounds": [bounds.from.x, bounds.from.y, bounds.to.x, bounds.to.y],
    });
    let parts: [Vec<u8>; PARTS] = [
        about.to_string().into_bytes(), texts.bytes, tile_index, tile_bytes, node_bytes, link_bytes, roads, shapes,
        grid_index, grid_bytes, ban_bytes, entries, houses,
    ];
    let mut out = BufWriter::new(File::create(map)?);
    out.write_all(MAGIC)?;
    let mut from = 8 + PARTS as u64 * 16;
    for part in &parts {
        out.write_all(&from.to_le_bytes())?;
        out.write_all(&(part.len() as u64).to_le_bytes())?;
        from += part.len() as u64;
    }
    for part in &parts {
        out.write_all(part)?;
    }
    out.into_inner().map_err(|error| error.into_error())?.sync_all()?;
    say(1.0);
    Ok(())
}
