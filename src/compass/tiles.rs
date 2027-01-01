//! The live map: tiles that come from a server as they are needed, in the scheme of OpenMapTiles.
//!
//! `scripts/compass-service.py` fetches them and keeps them as files. Here they become the same
//! features as those of a map that was made on the phone, so that one painter draws both.

use super::facts::Facts;
use super::kinds::{self, *};
use super::pbf::{signed, Message, Packed, Value};
use super::region::{Feature, Spot, STEPS};
use super::search::Place;
use super::shape::{self, Point, HIGH, LOW};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// A level, a column and a row.
pub type Key = (u8, u32, u32);

pub const LEAST_LEVEL: u8 = 2;
pub const MOST_LEVEL: u8 = 14;
/// A line of this kind is not drawn. It only says what the road below it is called.
pub const NAME_ONLY: u8 = 0x80;
/// No tile is allowed to be larger than this.
const MOST_BYTES: usize = 48 * 1024 * 1024;

/// What a tile holds, and the names in it. The first name is none.
#[derive(Clone, Debug, Default)]
pub struct Tile {
    pub features: Vec<Feature>,
    pub texts: Vec<String>,
}

pub fn path(folder: &Path, (level, x, y): Key) -> PathBuf {
    folder.join(format!("{level}/{x}/{y}.mvt"))
}

/// Which level is good for a zoom.
pub fn level_for(zoom: f64) -> u8 {
    (zoom - 0.4).floor().clamp(f64::from(LEAST_LEVEL), f64::from(MOST_LEVEL)) as u8
}

/// Opens a gzip file. Others are returned as they are.
fn unpacked(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.get(..2) != Some(&[0x1f, 0x8b]) {
        return Some(bytes.to_vec());
    }
    let flags = *bytes.get(3)?;
    let mut rest = bytes.get(10..)?;
    if flags & 4 != 0 {
        let size = usize::from(u16::from_le_bytes([*rest.first()?, *rest.get(1)?]));
        rest = rest.get(2 + size..)?;
    }
    for flag in [8, 16] {
        if flags & flag != 0 {
            rest = rest.get(rest.iter().position(|byte| *byte == 0)? + 1..)?;
        }
    }
    if flags & 2 != 0 {
        rest = rest.get(2..)?;
    }
    miniz_oxide::inflate::decompress_to_vec_with_limit(rest, MOST_BYTES).ok()
}

pub fn read(bytes: &[u8]) -> Option<Tile> {
    let bytes = unpacked(bytes)?;
    let mut tile = Tile { features: Vec::new(), texts: vec![String::new()] };
    let mut known = HashMap::new();
    for (field, layer) in Message(&bytes) {
        if field == 3 {
            read_layer(layer.bytes(), &mut tile, &mut known);
        }
    }
    Some(tile)
}

#[derive(Clone, Copy, Default)]
struct Word<'a> {
    text: &'a str,
    number: i64,
}

fn word(bytes: &[u8]) -> Word<'_> {
    let mut word = Word::default();
    for (field, value) in Message(bytes) {
        match (field, &value) {
            (1, Value::Bytes(bytes)) => word.text = std::str::from_utf8(bytes).unwrap_or(""),
            (4 | 5 | 7, Value::Number(number)) => word.number = *number as i64,
            (6, Value::Number(number)) => word.number = signed(*number),
            _ => {}
        }
    }
    word
}

/// What is written on a feature.
struct Said<'a> {
    keys: &'a [&'a str],
    words: &'a [Word<'a>],
    pairs: Vec<u64>,
}

impl<'a> Said<'a> {
    fn get(&self, name: &str) -> Option<Word<'a>> {
        let mut pairs = self.pairs.chunks_exact(2);
        let pair = pairs.find(|pair| self.keys.get(pair[0] as usize) == Some(&name))?;
        self.words.get(pair[1] as usize).copied()
    }

    fn text(&self, name: &str) -> &'a str {
        self.get(name).map_or("", |word| word.text)
    }

    fn number(&self, name: &str) -> i64 {
        self.get(name).map_or(0, |word| word.number)
    }

    /// The name on the signs, or the English one if its letters cannot be drawn.
    fn name(&self, english: bool) -> &'a str {
        let own = self.text("name");
        let drawable = !own.is_empty() && own.chars().all(|letter| (letter as u32) < 0x530 || matches!(letter as u32, 0x1e00..=0x20ff));
        let names = ["name:en", "name_en", "name_int", "name:latin"];
        if drawable && !english {
            return own;
        }
        names.iter().map(|name| self.text(name)).find(|name| !name.is_empty()).unwrap_or(own)
    }
}

const POINT: u64 = 1;
const AREA: u64 = 3;

fn read_layer<'a>(bytes: &'a [u8], tile: &mut Tile, known: &mut HashMap<String, u32>) {
    let (mut layer, mut extent) = ("", STEPS);
    let (mut keys, mut words, mut features) = (Vec::new(), Vec::new(), Vec::new());
    for (field, value) in Message(bytes) {
        match field {
            1 => layer = std::str::from_utf8(value.bytes()).unwrap_or(""),
            2 => features.push(value.bytes()),
            3 => keys.push(std::str::from_utf8(value.bytes()).unwrap_or("")),
            4 => words.push(word(value.bytes())),
            5 => extent = (value.number() as f64).max(1.0),
            _ => {}
        }
    }
    let scale = STEPS / extent;
    for bytes in features {
        let (mut kind, mut geometry, mut pairs) = (0, &[][..], Vec::new());
        for (field, value) in Message(bytes) {
            match field {
                2 => pairs = Packed(value.bytes()).collect(),
                3 => kind = value.number(),
                4 => geometry = value.bytes(),
                _ => {}
            }
        }
        let said = Said { keys: &keys, words: &words, pairs };
        let Some(Drawn { kind, name, number }) = drawn(layer, kind, &said) else {
            continue;
        };
        let parts = lines(geometry, scale);
        if parts.is_empty() {
            continue;
        }
        let mut place_of = |text: &str| {
            if text.is_empty() {
                return 0;
            }
            if let Some(place) = known.get(text) {
                return *place;
            }
            tile.texts.push(text.to_string());
            known.insert(text.to_string(), tile.texts.len() as u32 - 1);
            tile.texts.len() as u32 - 1
        };
        let name = place_of(name);
        let number = match number {
            Number::Text(text) => place_of(text),
            Number::Rank(rank) => rank,
        };
        tile.features.push(Feature { kind, name, number, parts });
    }
}

fn lines(geometry: &[u8], scale: f64) -> Vec<Vec<(i32, i32)>> {
    let mut numbers = Packed(geometry);
    let mut parts: Vec<Vec<(i32, i32)>> = Vec::new();
    let mut at = (0i64, 0i64);
    while let Some(command) = numbers.next() {
        let (what, count) = (command & 7, command >> 3);
        if what == 7 {
            continue;
        }
        for _ in 0..count {
            let (Some(x), Some(y)) = (numbers.next(), numbers.next()) else {
                return parts;
            };
            at = (at.0.wrapping_add(signed(x)), at.1.wrapping_add(signed(y)));
            // Nothing of a tile lies this far beyond it.
            let step = |place: i64| (place as f64 * scale).round().clamp(-1e6, 1e6) as i32;
            if what == 1 || parts.is_empty() {
                parts.push(Vec::new());
            }
            if let Some(part) = parts.last_mut() {
                part.push((step(at.0), step(at.1)));
            }
        }
    }
    parts
}

enum Number<'a> {
    /// A road's number.
    Text(&'a str),
    /// How important a point is. 0 is unknown, 1 the most.
    Rank(u32),
}

struct Drawn<'a> {
    kind: u8,
    name: &'a str,
    number: Number<'a>,
}

/// What a feature is here. Nothing if it is not shown.
fn drawn<'a>(layer: &str, geometry: u64, said: &Said<'a>) -> Option<Drawn<'a>> {
    let (class, subclass) = (said.text("class"), said.text("subclass"));
    let (area, point) = (geometry == AREA, geometry == POINT);
    let tunnel = said.text("brunnel") == "tunnel";
    let plain = |kind: u8| Some(Drawn { kind, name: "", number: Number::Rank(0) });
    let named = |kind: u8, english: bool| {
        let name = said.name(english);
        let rank = said.number("rank").clamp(0, 1000) as u32;
        (!name.is_empty() || kinds::useful_without_name(kind)).then_some(Drawn { kind, name, number: Number::Rank(rank) })
    };
    match layer {
        "landcover" if area => plain(match (class, subclass) {
            (_, "park" | "garden" | "golf_course" | "village_green" | "recreation_ground") => PARK,
            ("farmland", _) => FARM,
            ("ice", _) => ICE,
            ("wood", _) => WOOD,
            ("sand", _) => SAND,
            ("grass" | "wetland", _) => GRASS,
            _ => return None,
        }),
        "landuse" if area => plain(match class {
            "residential" | "suburb" | "quarter" | "neighbourhood" => TOWN,
            "industrial" | "commercial" | "retail" | "quarry" | "railway" | "military" | "bus_station" | "garages" => WORKS,
            "school" | "university" | "college" | "kindergarten" | "hospital" | "library" => CAMPUS,
            "cemetery" => GRASS,
            "stadium" | "pitch" | "track" | "playground" | "theme_park" | "zoo" => PITCH,
            _ => return None,
        }),
        "park" if point => named(GREEN, false),
        "water" if area && !tunnel => plain(if class == "ocean" { SEA } else { WATER }),
        "waterway" if !tunnel && !point => {
            let kind = if matches!(class, "river" | "canal") { RIVER } else { STREAM };
            Some(Drawn { kind, name: said.name(false), number: Number::Text("") })
        }
        "water_name" => named(LAKE, matches!(class, "ocean" | "sea")).filter(|_| point),
        "boundary" if !point && said.number("maritime") == 0 => plain(match said.number("admin_level") {
            2 => BORDER,
            3 | 4 => STATE_BORDER,
            _ => return None,
        }),
        "aeroway" => plain(match (class, area) {
            ("runway", false) => RUNWAY,
            ("taxiway", false) => TAXIWAY,
            ("runway" | "taxiway" | "apron", true) => RUNWAY_AREA,
            ("aerodrome", true) => AIRFIELD,
            _ => return None,
        }),
        "building" if area => plain(BUILDING),
        "transportation" if area => plain(match (class, subclass) {
            ("path", _) | ("pier", _) => SQUARE,
            _ => return None,
        }),
        "transportation" if !point => plain(road(class, subclass, tunnel)?),
        "transportation_name" if !point => {
            let kind = road(class, subclass, false)? | NAME_ONLY;
            Some(Drawn { kind, name: said.name(false), number: Number::Text(said.text("ref")) })
        }
        "mountain_peak" if point => named(PEAK, false),
        "aerodrome_label" if point => named(AIRPORT, false),
        "place" if point => named(
            match class {
                "country" => COUNTRY,
                "state" | "province" => STATE,
                "city" => CITY,
                "town" => SMALL_CITY,
                "village" => VILLAGE,
                "suburb" | "quarter" | "borough" => SUBURB,
                "hamlet" | "neighbourhood" | "isolated_dwelling" | "island" => HAMLET,
                _ => return None,
            },
            matches!(class, "country" | "state" | "province" | "city"),
        ),
        "poi" if point => named(sight(class, subclass)?, false),
        "housenumber" if point => Some(Drawn { kind: HOUSE, name: said.text("housenumber"), number: Number::Rank(0) }),
        _ => None,
    }
}

fn road(class: &str, subclass: &str, tunnel: bool) -> Option<u8> {
    Some(match class {
        "motorway" => MOTORWAY,
        "trunk" => TRUNK,
        "primary" => PRIMARY,
        "secondary" => SECONDARY,
        "tertiary" => TERTIARY,
        "minor" => STREET,
        "service" | "busway" | "raceway" => SERVICE,
        "track" => TRACK,
        "path" => match subclass {
            "cycleway" => CYCLEWAY,
            "pedestrian" => PEDESTRIAN,
            _ => PATH,
        },
        "rail" | "transit" if !tunnel => if subclass == "tram" { TRAM } else { RAIL },
        "ferry" => FERRY,
        "pier" => PIER,
        _ => return None,
    })
}

fn sight(class: &str, subclass: &str) -> Option<u8> {
    Some(match (class, subclass) {
        (_, "station" | "halt" | "bus_station" | "ferry_terminal") => STATION,
        (_, "bus_stop" | "tram_stop") => STOP,
        (_, "subway_entrance" | "parking_space" | "bicycle_parking" | "motorcycle_parking" | "waste_basket" | "bench") => return None,
        (_, "charging_station") => CHARGING,
        ("hospital", _) | (_, "clinic" | "doctors") => HOSPITAL,
        ("fuel", _) => FUEL,
        ("pharmacy", _) | (_, "pharmacy" | "chemist") => PHARMACY,
        ("police" | "fire_station", _) => POLICE,
        ("parking", _) => PARKING,
        ("lodging", _) => HOTEL,
        ("campsite", _) => CAMP,
        ("restaurant" | "fast_food" | "cafe" | "bar" | "beer" | "ice_cream", _) => FOOD,
        ("bank" | "atm", _) => MONEY,
        ("school" | "college" | "library", _) => SCHOOL,
        ("toilets", _) => TOILET,
        ("attraction" | "museum" | "castle" | "monument" | "art_gallery" | "zoo" | "theatre" | "cinema" | "stadium"
        | "place_of_worship" | "town_hall" | "aquarium" | "theme_park", _) => SIGHT,
        ("park" | "garden" | "golf", _) => GREEN,
        ("shop" | "grocery" | "clothing_store" | "alcohol_shop" | "bakery" | "butcher" | "hairdresser" | "laundry" | "car"
        | "bicycle" | "furniture" | "florist" | "gift" | "music", _) => SHOP,
        ("post" | "dentist" | "veterinary" | "office" | "community_centre" | "swimming" | "sports_centre", _) => OTHER,
        _ => return None,
    })
}

/// What a tile that is not there yet has in common with a larger one that is.
pub fn part_of(features: &[Feature], from: Key, to: Key) -> Vec<Feature> {
    let deeper = u32::from(to.0 - from.0);
    let scale = f64::from(1u32 << deeper);
    let corner = (f64::from(to.1 - (from.1 << deeper)) * STEPS, f64::from(to.2 - (from.2 << deeper)) * STEPS);
    let inside = |at: Point| at.0 >= 0.0 && at.1 >= 0.0 && at.0 < STEPS && at.1 < STEPS;
    let point = |at: Point| (at.0.round() as i32, at.1.round() as i32);
    let mut found = Vec::new();
    for feature in features {
        let mut parts = Vec::new();
        for part in &feature.parts {
            let line: Vec<Point> =
                part.iter().map(|at| (f64::from(at.0) * scale - corner.0, f64::from(at.1) * scale - corner.1)).collect();
            let all = |side: &dyn Fn(Point) -> bool| line.iter().all(|at| side(*at));
            if all(&|at| at.0 < LOW) || all(&|at| at.0 > HIGH) || all(&|at| at.1 < LOW) || all(&|at| at.1 > HIGH) {
                continue;
            }
            match feature.kind & !NAME_ONLY {
                kind if kind > LAST_LINE => parts.extend(inside(line[0]).then(|| vec![point(line[0])])),
                kind if kind > LAST_AREA => {
                    parts.extend(shape::cut_line(&line).into_iter().map(|line| line.into_iter().map(point).collect()));
                }
                _ => {
                    let ring = shape::ring_in_tile(&line);
                    if ring.len() > 2 {
                        parts.push(ring.into_iter().map(point).collect());
                    }
                }
            }
        }
        if !parts.is_empty() {
            found.push(Feature { parts, ..*feature });
        }
    }
    found
}

/// What a finger means on the live map: a place with a name, or the street beside it.
pub fn look(tile: &Tile, key: Key, spot: Spot, reach: f64, zoom: f64) -> Option<Place> {
    let (level, x, y) = key;
    let at = shape::in_tile(spot, level, (x, y));
    let metres = spot.metres() * f64::from(1u32 << (32 - level)) / STEPS;
    let text = |place: u32| tile.texts.get(place as usize).map_or("", String::as_str);
    let mut best: Option<(f64, &Feature, Point)> = None;
    let mut street: Option<(f64, &str)> = None;
    for feature in &tile.features {
        let Some(first) = feature.parts.first().and_then(|part| part.first()) else {
            continue;
        };
        if feature.kind & NAME_ONLY != 0 {
            let name = if feature.name > 0 { text(feature.name) } else { text(feature.number) };
            let far = feature.parts.iter().map(|part| shape::distance(at, part)).fold(f64::MAX, f64::min) * metres;
            if !name.is_empty() && street.is_none_or(|(least, _)| far < least) {
                street = Some((far, name));
            }
            continue;
        }
        if feature.kind <= LAST_LINE || feature.kind == HOUSE || zoom < super::draw::shown_from(feature.kind) {
            continue;
        }
        let there = (f64::from(first.0), f64::from(first.1));
        // The name of a town or a park is large, but a shop is what the finger means.
        let wide = kinds::is_settlement(feature.kind) || matches!(feature.kind, GREEN | LAKE);
        let far = (there.0 - at.0).hypot(there.1 - at.1) * metres * if wide { 1.6 } else { 1.0 };
        if far < reach && best.is_none_or(|(least, ..)| far < least) {
            best = Some((far, feature, there));
        }
    }
    let street = street.filter(|(far, _)| *far < 60.0);
    if let Some((_, feature, there)) = best {
        let count = f64::from(1u32 << level);
        let spot = Spot::from_world((f64::from(x) + there.0 / STEPS) / count, (f64::from(y) + there.1 / STEPS) / count);
        let (kind, name) = (kinds::name_of(feature.kind), text(feature.name));
        let (name, detail) = if name.is_empty() { (kind, "") } else { (name, kind) };
        let beside = street.filter(|_| !kinds::is_settlement(feature.kind)).map_or("", |(_, name)| name);
        let detail = [detail, beside].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("  ·  ");
        return Some(Place { name: name.to_string(), detail, kind: feature.kind, spot, facts: Facts::default() });
    }
    let (far, name) = street?;
    let name = if far < reach { name.to_string() } else { format!("Near {name}") };
    Some(Place { name, detail: String::new(), kind: OTHER, spot, facts: Facts::default() })
}

#[cfg(test)]
pub mod tests {
    use super::*;

    fn put(out: &mut Vec<u8>, mut number: u64) {
        while number >= 0x80 {
            out.push(number as u8 | 0x80);
            number >>= 7;
        }
        out.push(number as u8);
    }

    fn field(out: &mut Vec<u8>, name: u64, bytes: &[u8]) {
        put(out, name << 3 | 2);
        put(out, bytes.len() as u64);
        out.extend(bytes);
    }

    /// One layer whose features have a geometry type, texts, and lines.
    pub fn layer(name: &str, features: &[(u64, &[(&str, &str)], &[&[(i64, i64)]])]) -> Vec<u8> {
        let mut layer = Vec::new();
        field(&mut layer, 1, name.as_bytes());
        let (mut keys, mut words) = (Vec::new(), Vec::new());
        for (kind, said, parts) in features {
            let (mut feature, mut tags, mut geometry) = (Vec::new(), Vec::new(), Vec::new());
            for (key, text) in *said {
                put(&mut tags, keys.len() as u64);
                put(&mut tags, words.len() as u64);
                keys.push(key.to_string());
                words.push(text.to_string());
            }
            let mut last = (0, 0);
            let mut step = |geometry: &mut Vec<u8>, at: (i64, i64)| {
                for step in [at.0 - last.0, at.1 - last.1] {
                    put(geometry, (step << 1 ^ step >> 63) as u64);
                }
                last = at;
            };
            for part in *parts {
                put(&mut geometry, 1 << 3 | 1);
                step(&mut geometry, part[0]);
                if part.len() > 1 {
                    put(&mut geometry, (part.len() as u64 - 1) << 3 | 2);
                    part[1..].iter().for_each(|at| step(&mut geometry, *at));
                }
                if *kind == AREA {
                    put(&mut geometry, 1 << 3 | 7);
                }
            }
            field(&mut feature, 2, &tags);
            put(&mut feature, 3 << 3);
            put(&mut feature, *kind);
            field(&mut feature, 4, &geometry);
            field(&mut layer, 2, &feature);
        }
        for key in &keys {
            field(&mut layer, 3, key.as_bytes());
        }
        for word in &words {
            let mut value = Vec::new();
            field(&mut value, 1, word.as_bytes());
            field(&mut layer, 4, &value);
        }
        let mut tile = Vec::new();
        field(&mut tile, 3, &layer);
        tile
    }

    const SQUARE: &[(i64, i64)] = &[(0, 0), (4096, 0), (4096, 4096), (0, 4096)];

    fn town() -> Vec<u8> {
        let mut bytes = layer("water", &[(AREA, &[("class", "lake")], &[SQUARE])]);
        bytes.extend(layer("transportation", &[(2, &[("class", "minor")], &[&[(0, 2048), (4096, 2048)]])]));
        bytes.extend(layer("transportation_name", &[(2, &[("class", "minor"), ("name", "Main Street")], &[&[(0, 2048), (4096, 2048)]])]));
        bytes.extend(layer("poi", &[
            (POINT, &[("class", "fuel"), ("name", "Pump")], &[&[(1000, 2100)]]),
            (POINT, &[("class", "waste_basket"), ("name", "Bin")], &[&[(1000, 2100)]]),
        ]));
        bytes.extend(layer("place", &[(POINT, &[("class", "city"), ("name", "München"), ("name:en", "Munich")], &[&[(3000, 900)]])]));
        bytes
    }

    #[test]
    fn a_tile_is_read_packed_or_not() {
        let tile = read(&town()).unwrap();
        let kinds: Vec<u8> = tile.features.iter().map(|feature| feature.kind).collect();
        assert_eq!(kinds, [WATER, STREET, STREET | NAME_ONLY, FUEL, CITY]);
        let name = |place: usize| tile.texts[tile.features[place].name as usize].as_str();
        assert_eq!((name(1), name(2), name(3), name(4)), ("", "Main Street", "Pump", "Munich"));
        assert_eq!(tile.features[0].parts[0], [(0, 0), (4096, 0), (4096, 4096), (0, 4096)]);
        let mut packed = vec![0x1f, 0x8b, 8, 8, 0, 0, 0, 0, 0, 3];
        packed.extend(b"name\0");
        packed.extend(miniz_oxide::deflate::compress_to_vec(&town(), 6));
        packed.extend([0; 8]);
        assert_eq!(read(&packed).unwrap().features, tile.features);
        // Damage never leads to more than less map.
        for size in (0..packed.len()).step_by(7) {
            let _ = read(&packed[..size]);
            let _ = read(&town()[..size.min(town().len())]);
        }
        assert!(read(&[]).unwrap().features.is_empty());
    }

    #[test]
    fn a_larger_tile_stands_in_for_a_smaller_one() {
        let tile = read(&town()).unwrap();
        // The quarter in the south-east: no fuel, no city, and the street along its northern side.
        let part = part_of(&tile.features, (10, 5, 7), (11, 11, 15));
        let kinds: Vec<u8> = part.iter().map(|feature| feature.kind).collect();
        assert_eq!(kinds, [WATER, STREET, STREET | NAME_ONLY]);
        assert!(part[1].parts[0].iter().all(|at| at.1 == 0 && (-90..=4186).contains(&at.0)));
        let near = part_of(&tile.features, (10, 5, 7), (12, 20, 30));
        assert_eq!(near.iter().find(|feature| feature.kind == FUEL).unwrap().parts, [[(4000, 208)]]);
    }

    #[test]
    fn a_finger_finds_the_place_or_the_street() {
        let (tile, key) = (read(&town()).unwrap(), (14, 8580, 5737));
        let at = |x: f64, y: f64| Spot::from_world((8580.0 + x / 4096.0) / 16384.0, (5737.0 + y / 4096.0) / 16384.0);
        let place = look(&tile, key, at(1010.0, 2110.0), 30.0, 17.0).unwrap();
        assert_eq!((place.name.as_str(), place.detail.as_str(), place.kind), ("Pump", "Fuel  ·  Main Street", FUEL));
        assert!(place.spot.distance(at(1000.0, 2100.0)) < 0.1);
        assert_eq!(look(&tile, key, at(2000.0, 2050.0), 30.0, 17.0).unwrap().name, "Main Street");
        assert_eq!(look(&tile, key, at(2000.0, 2110.0), 10.0, 17.0).unwrap().name, "Near Main Street");
        assert!(look(&tile, key, at(2000.0, 100.0), 10.0, 17.0).is_none());
    }

    #[test]
    fn every_zoom_has_its_level() {
        assert_eq!([3.0, 12.3, 12.5, 14.4, 19.0].map(level_for), [2, 11, 12, 14, 14]);
    }
}
