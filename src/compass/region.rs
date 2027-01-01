//! A map of one region, in one file: vector tiles, the roads for routes, and what can be found.
//!
//! `build.rs` writes such files. They are read in place, so that a large map needs little memory.

use memmap2::Mmap;
use serde_json::Value;
use std::fs::File;
use std::io;
use std::path::Path;

pub const MAGIC: &[u8; 8] = b"TABMAP02";
/// The zoom levels that tiles are made for. Between them, tiles are drawn larger or smaller.
pub const LEVELS: [u8; 3] = [8, 11, 14];
/// A tile has this many steps along each side.
pub const STEPS: f64 = 4096.0;

/// The parts of a file.
#[derive(Clone, Copy, Debug)]
pub enum Part {
    About,
    Texts,
    TileIndex,
    Tiles,
    Nodes,
    Links,
    Roads,
    Shapes,
    GridIndex,
    Grid,
    Bans,
    Entries,
    Houses,
}

pub const PARTS: usize = 13;

/// A point on the map that the web uses too (Mercator). The world is 2^32 steps wide.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Spot {
    pub x: u32,
    pub y: u32,
}

const WORLD: f64 = 4_294_967_296.0;
const EARTH: f64 = 40_075_016.7;

impl Spot {
    pub fn from_degrees(lat: f64, lon: f64) -> Self {
        let lat = lat.clamp(-85.05, 85.05).to_radians();
        let y = (1.0 - (lat.tan() + 1.0 / lat.cos()).ln() / std::f64::consts::PI) / 2.0;
        Self::from_world((lon + 180.0) / 360.0, y)
    }

    pub fn from_world(x: f64, y: f64) -> Self {
        let step = |part: f64| (part * WORLD).clamp(0.0, WORLD - 1.0) as u32;
        Self { x: step(x), y: step(y) }
    }

    /// From 0 to 1, from the west to the east and from the north to the south.
    pub fn world(self) -> (f64, f64) {
        (f64::from(self.x) / WORLD, f64::from(self.y) / WORLD)
    }

    /// Latitude and longitude.
    pub fn degrees(self) -> (f64, f64) {
        let (x, y) = self.world();
        let lat = (std::f64::consts::PI * (1.0 - 2.0 * y)).sinh().atan().to_degrees();
        (lat, x * 360.0 - 180.0)
    }

    /// How many metres one step is here.
    pub fn metres(self) -> f64 {
        EARTH * self.degrees().0.to_radians().cos() / WORLD
    }

    /// The way to another point in metres, to the east and to the south.
    pub fn way_to(self, other: Self) -> (f64, f64) {
        let metres = self.metres();
        ((f64::from(other.x) - f64::from(self.x)) * metres, (f64::from(other.y) - f64::from(self.y)) * metres)
    }

    pub fn distance(self, other: Self) -> f64 {
        let (x, y) = self.way_to(other);
        x.hypot(y)
    }

    /// The direction to another point in degrees, clockwise from the north.
    pub fn bearing(self, other: Self) -> f64 {
        let (x, y) = self.way_to(other);
        x.atan2(-y).to_degrees().rem_euclid(360.0)
    }

    pub fn between(self, other: Self, share: f64) -> Self {
        let part = |from: u32, to: u32| (f64::from(from) + (f64::from(to) - f64::from(from)) * share).round() as u32;
        Self { x: part(self.x, other.x), y: part(self.y, other.y) }
    }

    /// The nearest point on a line, and how far along it that is, from 0 to 1.
    pub fn on_line(self, from: Self, to: Self) -> (Self, f64) {
        let (x, y) = from.way_to(to);
        let (px, py) = from.way_to(self);
        let length = x * x + y * y;
        let share = if length > 0.0 { ((px * x + py * y) / length).clamp(0.0, 1.0) } else { 0.0 };
        (from.between(to, share), share)
    }

    pub fn tile(self, level: u8) -> (u32, u32) {
        (self.x >> (32 - level), self.y >> (32 - level))
    }
}

/// The corner in the north-west, and that in the south-east.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    pub from: Spot,
    pub to: Spot,
}

impl Bounds {
    pub const NOTHING: Self = Self { from: Spot { x: u32::MAX, y: u32::MAX }, to: Spot { x: 0, y: 0 } };

    pub fn add(&mut self, spot: Spot) {
        self.from = Spot { x: self.from.x.min(spot.x), y: self.from.y.min(spot.y) };
        self.to = Spot { x: self.to.x.max(spot.x), y: self.to.y.max(spot.y) };
    }

    pub fn has(&self, spot: Spot) -> bool {
        (self.from.x..=self.to.x).contains(&spot.x) && (self.from.y..=self.to.y).contains(&spot.y)
    }

    pub fn middle(&self) -> Spot {
        self.from.between(self.to, 0.5)
    }
}

pub fn tile_key(level: u8, x: u32, y: u32) -> u64 {
    u64::from(level) << 58 | u64::from(x) << 29 | u64::from(y)
}

// Who may use a road in one direction.
pub const CAR: u32 = 1;
pub const BIKE: u32 = 2;
pub const FOOT: u32 = 4;

// What is special about a road.
pub const ROUNDABOUT: u32 = 1;
pub const LINK: u32 = 2;
/// Only for those who live or deliver there.
pub const PRIVATE: u32 = 4;
pub const ROUGH: u32 = 8;
pub const STEPS_UP: u32 = 16;
/// Parts of roads that lead nowhere else, for cars.
pub const ISLAND: u32 = 32;
pub const TOLL: u32 = 64;

// What is special about a node.
pub const NO_CARS: u32 = 1;
pub const LIGHTS: u32 = 2;
/// Not every turn is allowed here.
pub const BANS: u32 = 4;

/// The bytes of a road.
pub const ROAD: usize = 48;

#[derive(Clone, Copy, Debug)]
pub struct Node {
    pub spot: Spot,
    pub flags: u32,
    /// The number of a motorway's exit.
    pub exit: u32,
    pub links: (u32, u32),
}

/// A road from one node to the next, in one direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Link {
    pub to: u32,
    pub road: u32,
    /// Against the direction that the road was drawn in.
    pub back: bool,
    pub access: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct Road {
    pub shape: u32,
    pub points: u32,
    /// As in `kinds.rs`.
    pub kind: u8,
    /// In kilometres per hour.
    pub speed: u8,
    pub name: u32,
    pub number: u32,
    /// Where its signs say that it leads.
    pub toward: u32,
    pub metres: f32,
    pub flags: u32,
    /// The nodes at its ends.
    pub ends: (u32, u32),
    /// The number on its speed signs, or 0, and whether it counts miles.
    pub limit: (u8, bool),
    /// The arrows on its lanes at its end and at its beginning, as OpenStreetMap writes them.
    pub lanes: (u32, u32),
}

/// A turn that is not allowed, or the only one that is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ban {
    pub node: u32,
    pub from: u32,
    pub to: u32,
    pub only: bool,
}

/// Something that can be found.
#[derive(Clone, Copy, Debug)]
pub struct Entry<'a> {
    pub spot: Spot,
    pub kind: u8,
    pub name: u32,
    /// The town that it belongs to.
    pub within: u32,
    pub houses: (u32, u32),
    /// Its `Facts`, as a text.
    pub facts: u32,
    /// The words that it is found by, as `search::fold` writes them.
    pub words: &'a str,
}

#[derive(Debug)]
pub struct Region {
    data: Mmap,
    parts: [(usize, usize); PARTS],
    pub bounds: Bounds,
}

fn damaged() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "the map is damaged")
}

fn number(bytes: &[u8], place: usize) -> u32 {
    bytes.get(place..place + 4).map_or(0, |four| u32::from_le_bytes([four[0], four[1], four[2], four[3]]))
}

impl Region {
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        // SAFETY: maps are written under another name and then moved here. Nobody writes into them.
        let data = unsafe { Mmap::map(&file)? };
        if data.get(..8) != Some(MAGIC) {
            let old = data.get(..6) == Some(&MAGIC[..6]);
            return Err(if old { io::Error::new(io::ErrorKind::Unsupported, "an older Compass made this map") } else { damaged() });
        }
        let mut parts = [(0, 0); PARTS];
        for (place, part) in parts.iter_mut().enumerate() {
            let wide = |place: usize| u64::from(number(&data, place)) | u64::from(number(&data, place + 4)) << 32;
            let (from, size) = (wide(8 + place * 16) as usize, wide(16 + place * 16) as usize);
            let to = from.checked_add(size).filter(|to| *to <= data.len()).ok_or_else(damaged)?;
            *part = (from, to);
        }
        let about: Value = serde_json::from_slice(&data[parts[Part::About as usize].0..parts[Part::About as usize].1]).map_err(|_| damaged())?;
        let side = |place: usize| about["bounds"][place].as_u64().and_then(|side| u32::try_from(side).ok()).unwrap_or(0);
        Ok(Self {
            bounds: Bounds { from: Spot { x: side(0), y: side(1) }, to: Spot { x: side(2), y: side(3) } },
            data,
            parts,
        })
    }

    fn part(&self, part: Part) -> &[u8] {
        let (from, to) = self.parts[part as usize];
        &self.data[from..to]
    }

    /// One of the entries of a part whose entries all have the same size. Empty beyond the end.
    fn entry(&self, part: Part, size: usize, place: u32) -> &[u8] {
        let from = place as usize * size;
        self.part(part).get(from..from + size).unwrap_or(&[])
    }

    fn count(&self, part: Part, size: usize) -> usize {
        self.part(part).len() / size
    }

    pub fn text(&self, place: u32) -> &str {
        let texts = self.part(Part::Texts);
        let Some(size) = texts.get(place as usize..).filter(|_| place > 0).and_then(|rest| rest.get(..2)) else {
            return "";
        };
        let from = place as usize + 2;
        let to = from + usize::from(u16::from_le_bytes([size[0], size[1]]));
        texts.get(from..to).and_then(|text| std::str::from_utf8(text).ok()).unwrap_or("")
    }

    pub fn tile(&self, level: u8, x: u32, y: u32) -> Option<Vec<u8>> {
        let index = self.part(Part::TileIndex);
        let key = tile_key(level, x, y);
        let wide = |place: usize| u64::from(number(index, place)) | u64::from(number(index, place + 4)) << 32;
        let (mut low, mut high) = (0, index.len() / 20);
        while low < high {
            let middle = (low + high) / 2;
            if wide(middle * 20) < key {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        if low * 20 >= index.len() || wide(low * 20) != key {
            return None;
        }
        let from = wide(low * 20 + 8) as usize;
        let packed = self.part(Part::Tiles).get(from..from.checked_add(number(index, low * 20 + 16) as usize)?)?;
        miniz_oxide::inflate::decompress_to_vec_with_limit(packed, 64 * 1024 * 1024).ok()
    }

    pub fn nodes(&self) -> usize {
        // The last one only says where the links end.
        self.count(Part::Nodes, 20).saturating_sub(1)
    }

    pub fn node(&self, place: u32) -> Node {
        let bytes = self.entry(Part::Nodes, 20, place);
        let next = self.entry(Part::Nodes, 20, place.saturating_add(1));
        let links = self.count(Part::Links, 12) as u32;
        let from = number(bytes, 8).min(links);
        Node {
            spot: Spot { x: number(bytes, 0), y: number(bytes, 4) },
            links: (from, number(next, 8).clamp(from, links)),
            flags: number(bytes, 12),
            exit: number(bytes, 16),
        }
    }

    pub fn links(&self, node: &Node) -> impl Iterator<Item = (u32, Link)> + '_ {
        (node.links.0..node.links.1).map(|place| (place, self.link(place)))
    }

    pub fn link(&self, place: u32) -> Link {
        let bytes = self.entry(Part::Links, 12, place);
        let road = number(bytes, 4);
        // A damaged file must not lead out of the map.
        let to = number(bytes, 0).min((self.nodes() as u32).saturating_sub(1));
        Link { to, road: road & 0x7fff_ffff, back: road >> 31 == 1, access: number(bytes, 8) }
    }

    pub fn link_count(&self) -> usize {
        self.count(Part::Links, 12)
    }

    pub fn road(&self, place: u32) -> Road {
        let bytes = self.entry(Part::Roads, ROAD, place);
        let kinds = number(bytes, 28);
        Road {
            shape: number(bytes, 0),
            points: number(bytes, 4).min(1 << 20),
            name: number(bytes, 8),
            number: number(bytes, 12),
            toward: number(bytes, 16),
            metres: f32::from_bits(number(bytes, 20)),
            flags: number(bytes, 24),
            kind: kinds as u8,
            speed: (kinds >> 8) as u8,
            ends: (number(bytes, 32), number(bytes, 36)),
            limit: ((kinds >> 16) as u8, kinds >> 24 & 1 == 1),
            lanes: (number(bytes, 40), number(bytes, 44)),
        }
    }

    pub fn shape(&self, road: &Road, back: bool) -> Vec<Spot> {
        let spot = |place: u32| {
            let bytes = self.entry(Part::Shapes, 8, road.shape.saturating_add(place));
            (!bytes.is_empty()).then(|| Spot { x: number(bytes, 0), y: number(bytes, 4) })
        };
        let mut shape: Vec<_> = (0..road.points).filter_map(spot).collect();
        if back {
            shape.reverse();
        }
        shape
    }

    /// The roads that touch a tile of the finest level.
    pub fn roads_in(&self, x: u32, y: u32) -> Vec<u32> {
        let index = self.part(Part::GridIndex);
        let key = x << 14 | y;
        let (mut low, mut high) = (0, index.len() / 8);
        while low < high {
            let middle = (low + high) / 2;
            if number(index, middle * 8) < key {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        if low * 8 >= index.len() || number(index, low * 8) != key {
            return Vec::new();
        }
        let grid = self.part(Part::Grid);
        let from = number(index, low * 8 + 4) as usize;
        let to = if (low + 1) * 8 < index.len() { number(index, low * 8 + 12) as usize } else { grid.len() / 4 };
        (from..to.min(grid.len() / 4)).map(|place| number(grid, place * 4)).collect()
    }

    /// The turns that are not free at a node.
    pub fn bans(&self, node: u32) -> Vec<Ban> {
        let count = self.count(Part::Bans, 16) as u32;
        let (mut low, mut high) = (0, count);
        while low < high {
            let middle = (low + high) / 2;
            if number(self.entry(Part::Bans, 16, middle), 0) < node {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        (low..count)
            .map(|place| {
                let bytes = self.entry(Part::Bans, 16, place);
                let [at, from, to, only] = [0, 4, 8, 12].map(|place| number(bytes, place));
                Ban { node: at, from, to, only: only == 1 }
            })
            .take_while(|ban| ban.node == node)
            .collect()
    }

    pub fn entries(&self) -> Entries<'_> {
        Entries(self.part(Part::Entries))
    }

    /// The numbers of a street's houses, and where they are.
    pub fn houses(&self, (from, count): (u32, u32)) -> impl Iterator<Item = (&str, Spot)> + '_ {
        let end = self.count(Part::Houses, 12) as u32;
        (from.min(end)..from.saturating_add(count).min(end)).map(|place| {
            let bytes = self.entry(Part::Houses, 12, place);
            (self.text(number(bytes, 0)), Spot { x: number(bytes, 4), y: number(bytes, 8) })
        })
    }
}

pub struct Entries<'a>(&'a [u8]);

impl<'a> Iterator for Entries<'a> {
    type Item = Entry<'a>;

    fn next(&mut self) -> Option<Entry<'a>> {
        let (head, rest) = self.0.split_at_checked(32)?;
        let size = usize::from(u16::from_le_bytes([head[30], head[31]]));
        let (words, rest) = rest.split_at_checked(size)?;
        self.0 = rest;
        Some(Entry {
            spot: Spot { x: number(head, 0), y: number(head, 4) },
            name: number(head, 8),
            within: number(head, 12),
            houses: (number(head, 16), number(head, 20)),
            facts: number(head, 24),
            kind: head[28],
            words: std::str::from_utf8(words).unwrap_or(""),
        })
    }
}

/// What a tile holds: areas and lines made of parts, or single points.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Feature {
    pub kind: u8,
    pub name: u32,
    pub number: u32,
    /// In steps of the tile. Areas and lines may go a little beyond its sides.
    pub parts: Vec<Vec<(i32, i32)>>,
}

fn put(out: &mut Vec<u8>, mut number: u32) {
    while number >= 0x80 {
        out.push(number as u8 | 0x80);
        number >>= 7;
    }
    out.push(number as u8);
}

fn take(bytes: &mut &[u8]) -> Option<u32> {
    let mut number = 0;
    for shift in (0..35).step_by(7) {
        let (first, rest) = bytes.split_first()?;
        *bytes = rest;
        number |= u32::from(first & 0x7f).checked_shl(shift).unwrap_or(0);
        if first & 0x80 == 0 {
            return Some(number);
        }
    }
    None
}

impl Feature {
    pub fn write(&self, out: &mut Vec<u8>) {
        out.push(self.kind);
        put(out, self.name);
        put(out, self.number);
        put(out, self.parts.len() as u32);
        for part in &self.parts {
            put(out, part.len() as u32);
            let mut last = (0, 0);
            for point in part {
                for step in [point.0 - last.0, point.1 - last.1] {
                    put(out, (step << 1 ^ step >> 31) as u32);
                }
                last = *point;
            }
        }
    }

    pub fn read_all(mut bytes: &[u8]) -> Vec<Self> {
        let mut features = Vec::new();
        while let Some(feature) = Self::read(&mut bytes) {
            features.push(feature);
        }
        features
    }

    fn read(bytes: &mut &[u8]) -> Option<Self> {
        let (kind, rest) = bytes.split_first()?;
        *bytes = rest;
        let (name, number, count) = (take(bytes)?, take(bytes)?, take(bytes)?);
        let mut parts = Vec::new();
        for _ in 0..count {
            let size = take(bytes)?;
            let mut part = Vec::new();
            let mut last = (0i32, 0i32);
            for _ in 0..size {
                let mut step = || take(bytes).map(|number| (number >> 1) as i32 ^ -((number & 1) as i32));
                last = (last.0.wrapping_add(step()?), last.1.wrapping_add(step()?));
                part.push(last);
            }
            parts.push(part);
        }
        Some(Self { kind: *kind, name, number, parts })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_are_kept_to_a_few_centimetres() {
        for (lat, lon) in [(52.09, 5.12), (-33.86, 151.21), (0.0, 0.0), (71.0, -179.9)] {
            let (back_lat, back_lon) = Spot::from_degrees(lat, lon).degrees();
            assert!((back_lat - lat).abs() < 3e-7 && (back_lon - lon).abs() < 3e-7, "{lat} {lon}");
        }
    }

    #[test]
    fn distances_and_directions_are_right() {
        let (utrecht, amsterdam) = (Spot::from_degrees(52.0907, 5.1214), Spot::from_degrees(52.3702, 4.8952));
        let distance = utrecht.distance(amsterdam);
        assert!((34_500.0..35_200.0).contains(&distance), "{distance}");
        assert!((330.0..338.0).contains(&utrecht.bearing(amsterdam)));
        let (on, share) = Spot::from_degrees(0.001, 0.5).on_line(Spot::from_degrees(0.0, 0.0), Spot::from_degrees(0.0, 1.0));
        assert!((share - 0.5).abs() < 1e-6 && on.degrees().0.abs() < 1e-6);
    }

    #[test]
    fn features_are_read_as_they_were_written() {
        let features = [
            Feature { kind: 3, name: 300, number: 0, parts: vec![vec![(0, 0), (-5, 4100), (7, 7)], vec![(1, 1)]] },
            Feature { kind: 9, name: 0, number: 70_000, parts: vec![] },
        ];
        let mut bytes = Vec::new();
        features.iter().for_each(|feature| feature.write(&mut bytes));
        assert_eq!(Feature::read_all(&bytes), features);
        for size in 0..bytes.len() {
            assert!(Feature::read_all(&bytes[..size]).len() < 3);
        }
    }
}
