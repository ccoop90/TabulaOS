//! Paints the map. The whole view is one picture, painted away from the shell's own thread.

use super::kinds::*;
use super::region::{Feature, Region, Spot, STEPS};
use super::tiles::{self, NAME_ONLY};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tiny_skia::{Color, FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, Stroke, StrokeDash, Transform};
use ttf_parser::{Face, OutlineBuilder};

/// Which part of the world is seen, and how.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    /// The middle, from 0 to 1 in both directions.
    pub x: f64,
    pub y: f64,
    /// The world is 256 · 2^zoom points wide.
    pub zoom: f64,
    /// The direction that is up, in degrees.
    pub turn: f64,
}

pub const LEAST_ZOOM: f64 = 3.0;
pub const MOST_ZOOM: f64 = 19.0;

impl View {
    #[cfg(test)]
    pub fn at(spot: Spot, zoom: f64) -> Self {
        let (x, y) = spot.world();
        Self { x, y, zoom, turn: 0.0 }
    }

    /// Points for the whole world.
    pub fn scale(&self) -> f64 {
        256.0 * self.zoom.exp2()
    }

    /// Where a place is, seen from the middle, in points.
    pub fn offset(&self, (x, y): (f64, f64)) -> (f64, f64) {
        let (x, y) = ((x - self.x) * self.scale(), (y - self.y) * self.scale());
        let (sin, cos) = self.turn.to_radians().sin_cos();
        (x * cos + y * sin, y * cos - x * sin)
    }

    /// The place that is this far from the middle.
    pub fn place(&self, (x, y): (f64, f64)) -> (f64, f64) {
        let (sin, cos) = self.turn.to_radians().sin_cos();
        (self.x + (x * cos - y * sin) / self.scale(), self.y + (y * cos + x * sin) / self.scale())
    }

    pub fn spot(&self, offset: (f64, f64)) -> Spot {
        let (x, y) = self.place(offset);
        Spot::from_world(x, y)
    }

    pub fn metres_in_point(&self) -> f64 {
        Spot::from_world(self.x, self.y).metres() * 4_294_967_296.0 / self.scale()
    }
}

/// What to paint.
#[derive(Clone)]
pub struct Job {
    pub view: View,
    /// In points.
    pub size: (f64, f64),
    /// Pixels for each point.
    pub density: f64,
    pub light: bool,
    /// Whether the live map is painted, or the maps that were made on the phone.
    pub live: bool,
    /// What is drawn over the roads, one on the other.
    pub lines: Arc<Vec<Line>>,
}

/// A way on the map.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub spots: Arc<Vec<Spot>>,
    pub ink: Ink,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink {
    Route,
    /// A way that could be chosen instead.
    Other,
    /// Traffic: 1 is slow, 2 stands, 3 is closed.
    Slow(u8),
    /// A bus or a train in its own colour.
    Own(u32),
    Walk,
}

impl Ink {
    fn colour(self, look: &Look) -> u32 {
        match self {
            Ink::Route => look.route,
            Ink::Other => if look.light { 0x8d8676 } else { 0x7d7768 },
            Ink::Slow(1) => 0xe0703a,
            Ink::Slow(2) => 0xd13a33,
            Ink::Slow(_) => if look.light { 0x3a2226 } else { 0xf0b8b4 },
            Ink::Own(colour) => colour,
            Ink::Walk => look.quiet,
        }
    }
}

pub struct Picture {
    pub view: View,
    pub size: (f64, f64),
    pub width: usize,
    pub height: usize,
    /// One number for each pixel, as Makepad's textures take it.
    pub pixels: Vec<u32>,
    /// Live tiles that are missing or old, the one in the middle first.
    pub wanted: Vec<tiles::Key>,
}

struct Look {
    ground: u32,
    casing: u32,
    text: u32,
    quiet: u32,
    halo: u32,
    water_text: u32,
    route: u32,
    route_casing: u32,
    shield: u32,
    light: bool,
}

const DARK: Look = Look {
    ground: 0x14161a, casing: 0x0e0f12, text: 0xeceae4, quiet: 0xa3a8b3, halo: 0x101114, water_text: 0x7f9ab4,
    route: 0xe9a640, route_casing: 0x3a2a10, shield: 0x2e323b, light: false,
};
const LIGHT: Look = Look {
    ground: 0xf0ede6, casing: 0xcfcabf, text: 0x23262d, quiet: 0x5b606b, halo: 0xfaf8f4, water_text: 0x3f6788,
    route: 0xc77a12, route_casing: 0x6d4308, shield: 0xffffff, light: true,
};

impl Look {
    fn area(&self, kind: u8) -> u32 {
        let (dark, light) = match kind {
            TOWN => (0x191b20, 0xe9e5dd),
            WORKS => (0x1d1e22, 0xe4dfd8),
            FARM => (0x181a19, 0xefebdc),
            CAMPUS => (0x1e1e22, 0xebe4d8),
            GRASS => (0x18201c, 0xdfe6cf),
            WOOD => (0x16231c, 0xc9dab9),
            SAND => (0x28251d, 0xf1e6c4),
            ICE => (0x232a31, 0xe6f0f5),
            PARK => (0x1a2920, 0xd2e3c0),
            PITCH => (0x1f2f26, 0xc4dcb4),
            AIRFIELD => (0x1c1d22, 0xe3e1e4),
            SEA | WATER => (0x1c3044, 0xaacbe1),
            SQUARE => (0x25272d, 0xf7f4ee),
            RUNWAY_AREA => (0x2a2d34, 0xd3d0d3),
            BUILDING => (0x24272e, 0xd9d3c8),
            _ => (self.ground, self.ground),
        };
        if self.light { light } else { dark }
    }

    fn line(&self, kind: u8) -> u32 {
        let (dark, light) = match kind {
            STREAM | RIVER => (0x1c3044, 0xaacbe1),
            BORDER => (0x6d6672, 0x9a8fa0),
            STATE_BORDER => (0x3d3b44, 0xb9b1bd),
            PIER => (0x2c2f36, 0xe9e5dd),
            FERRY => (0x35526b, 0x6f9dbd),
            TAXIWAY | RUNWAY => (0x2e3139, 0xc9c6ca),
            PATH => (0x4a4842, 0xb39c78),
            CYCLEWAY => (0x3c5560, 0x6f95a8),
            TRACK => (0x3b3932, 0xc4ae86),
            SERVICE => (0x2c3038, 0xfbfaf7),
            PEDESTRIAN => (0x3a3c42, 0xf7f2e8),
            STREET => (0x363a44, 0xffffff),
            TERTIARY => (0x424651, 0xffffff),
            SECONDARY => (0x4e515b, 0xfaf0d4),
            PRIMARY => (0x5f5d5d, 0xf7e3b0),
            TRUNK => (0x6c655b, 0xf2cf8d),
            MOTORWAY => (0x7c6f5c, 0xeab766),
            _ => (0x4b4f59, 0x9c9a98),
        };
        if self.light { light } else { dark }
    }
}

/// How wide a line is in points, and from which zoom on it is shown.
fn width(kind: u8, zoom: f64) -> Option<f64> {
    let (from, at_16, least) = match kind {
        STREAM => (13.0, 2.0, 0.6),
        RIVER => (7.0, 6.0, 0.9),
        BORDER => (0.0, 1.8, 1.0),
        STATE_BORDER => (6.0, 1.4, 0.8),
        PIER => (14.0, 4.0, 1.0),
        FERRY => (9.0, 1.4, 0.8),
        TAXIWAY => (13.0, 8.0, 1.0),
        RUNWAY => (10.0, 24.0, 1.2),
        PATH => (14.8, 1.3, 0.7),
        CYCLEWAY => (14.0, 1.7, 0.7),
        TRACK => (13.5, 1.7, 0.7),
        SERVICE => (14.5, 3.4, 0.7),
        PEDESTRIAN => (14.0, 6.0, 0.8),
        STREET => (12.5, 7.0, 0.7),
        TERTIARY => (11.0, 9.5, 1.0),
        SECONDARY => (9.5, 11.0, 1.1),
        PRIMARY => (8.0, 12.5, 1.3),
        TRUNK => (6.0, 13.5, 1.4),
        MOTORWAY => (4.0, 14.5, 1.6),
        RAIL => (10.5, 1.8, 0.8),
        TRAM => (14.5, 1.1, 0.7),
        _ => return None,
    };
    let growth = ((zoom - 16.0) * if zoom > 16.0 { 0.75 } else { 0.62 }).exp2();
    (zoom >= from).then(|| (at_16 * growth).max(least))
}

fn has_casing(kind: u8) -> bool {
    (SERVICE..=MOTORWAY).contains(&kind)
}

fn dashes(kind: u8) -> Option<[f32; 2]> {
    match kind {
        PATH => Some([3.0, 2.5]),
        TRACK => Some([5.0, 3.0]),
        FERRY => Some([6.0, 5.0]),
        BORDER | STATE_BORDER => Some([8.0, 4.0]),
        _ => None,
    }
}

fn paint(colour: u32) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color(rgb(colour));
    paint
}

fn rgb(colour: u32) -> Color {
    Color::from_rgba8((colour >> 16) as u8, (colour >> 8) as u8, colour as u8, 255)
}

/// A shape on the picture, in pixels.
struct Shape {
    path: Path,
    /// The first and the last row that it touches.
    rows: (f32, f32),
}

impl Shape {
    fn new(builder: PathBuilder, margin: f32) -> Option<Self> {
        let path = builder.finish()?;
        let bounds = path.bounds();
        Some(Self { rows: (bounds.top() - margin, bounds.bottom() + margin), path })
    }
}

/// A glyph's outline in units of the type's height, and how far it moves the pen.
#[derive(Clone)]
struct Glyph {
    path: Option<Path>,
    advance: f32,
}

struct Outline(PathBuilder, f32);

impl OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x * self.1, -y * self.1);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x * self.1, -y * self.1);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.0.quad_to(x1 * self.1, -y1 * self.1, x * self.1, -y * self.1);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let scale = self.1;
        self.0.cubic_to(x1 * scale, -y1 * scale, x2 * scale, -y2 * scale, x * scale, -y * scale);
    }
    fn close(&mut self) {
        self.0.close();
    }
}

struct Type {
    faces: Vec<Face<'static>>,
    glyphs: HashMap<char, Option<Glyph>>,
}

impl Type {
    fn new(files: &[&'static [u8]]) -> Self {
        Self { faces: files.iter().filter_map(|file| Face::parse(file, 0).ok()).collect(), glyphs: HashMap::new() }
    }

    fn glyph(&mut self, letter: char) -> Option<Glyph> {
        let faces = &self.faces;
        let make = || {
            let (face, id) = faces.iter().find_map(|face| Some((face, face.glyph_index(letter)?)))?;
            let scale = 1.0 / f32::from(face.units_per_em());
            let mut outline = Outline(PathBuilder::new(), scale);
            face.outline_glyph(id, &mut outline);
            Some(Glyph { path: outline.0.finish(), advance: f32::from(face.glyph_hor_advance(id)?) * scale })
        };
        self.glyphs.entry(letter).or_insert_with(make).clone()
    }

    /// Nothing if a letter is missing: half a name is worse than none.
    fn glyphs(&mut self, words: &str) -> Option<Vec<Glyph>> {
        words.chars().map(|letter| self.glyph(letter)).collect()
    }
}

/// Words, ready to be painted.
struct Label {
    shape: Shape,
    colour: u32,
    halo: f32,
    /// A plate under a road's number.
    plate: Option<(Path, u32)>,
}

/// The space that is taken.
#[derive(Default)]
struct Taken(Vec<[f32; 4]>);

impl Taken {
    fn free(&self, boxes: &[[f32; 4]]) -> bool {
        boxes.iter().all(|a| self.0.iter().all(|b| a[0] > b[2] || b[0] > a[2] || a[1] > b[3] || b[1] > a[3]))
    }
}

/// The map that a tile is from, or `LIVE`, and its place.
type TileKey = (usize, u8, u32, u32);

/// The number that the live map has beside those on the phone.
const LIVE: usize = usize::MAX;
/// Live tiles that are older than this are fetched again. Until then the old ones are good.
const OLD: Duration = Duration::from_secs(21 * 24 * 60 * 60);
/// With more names than this, the live map begins anew.
const MOST_NAMES: usize = 150_000;

/// The names on all maps.
#[derive(Clone, Default)]
struct Names {
    regions: Arc<Vec<Region>>,
    live: Arc<Vec<String>>,
}

impl Names {
    fn text(&self, map: usize, name: u32) -> &str {
        match map {
            LIVE => self.live.get(name as usize).map_or("", String::as_str),
            map => self.regions[map].text(name),
        }
    }
}

pub struct Painter {
    names: Names,
    /// Where the live names are in `names`.
    known: HashMap<String, u32>,
    /// Where the live tiles are kept.
    folder: PathBuf,
    tiles: HashMap<TileKey, (Arc<Vec<Feature>>, u64)>,
    clock: u64,
    words: Type,
}

/// So many tiles are kept unpacked.
const KEPT: usize = 220;

/// What is found in one tile: shapes by their kind, and what has a name.
#[derive(Default)]
struct Found {
    shapes: Vec<(u8, Shape)>,
    /// Kind, place, map, name, and how important it is within its kind.
    points: Vec<(u8, (f32, f32), usize, u32, u32)>,
    lines: Vec<Named>,
}

struct Named {
    kind: u8,
    points: Vec<(f32, f32)>,
    region: usize,
    name: u32,
    number: u32,
}

fn level_for(zoom: f64) -> u8 {
    match zoom {
        zoom if zoom < 9.5 => 8,
        zoom if zoom < 12.5 => 11,
        _ => 14,
    }
}

/// The columns and rows of the tiles that a view touches.
fn touched(job: &Job, level: u8) -> Vec<(u32, u32)> {
    let (wide, high) = (job.size.0 / 2.0, job.size.1 / 2.0);
    let corners = [(-wide, -high), (wide, -high), (-wide, high), (wide, high)].map(|corner| job.view.place(corner));
    let count = f64::from(1u32 << level);
    let range = |values: [f64; 4]| {
        let (least, most) = values.iter().fold((f64::MAX, f64::MIN), |(a, b), value| (a.min(*value), b.max(*value)));
        let tile = |part: f64| (part * count).floor().clamp(0.0, count - 1.0) as u32;
        tile(least)..=tile(most)
    };
    let (columns, rows) = (range(corners.map(|corner| corner.0)), range(corners.map(|corner| corner.1)));
    columns.flat_map(|x| rows.clone().map(move |y| (x, y))).collect()
}

impl Painter {
    pub fn new(regions: Arc<Vec<Region>>, folder: PathBuf) -> Self {
        const SEMIBOLD: &[u8] = include_bytes!("../../makepad/widgets/resources/IBMPlexSans-SemiBold.ttf");
        const REST: &[u8] = include_bytes!("../../makepad/widgets/resources/NotoSans-Regular.ttf");
        Self {
            names: Names { regions, live: Arc::default() },
            known: HashMap::new(),
            folder,
            tiles: HashMap::new(),
            clock: 0,
            words: Type::new(&[SEMIBOLD, REST]),
        }
    }

    /// Takes other maps, and keeps what is there of the live one.
    pub fn set_regions(&mut self, regions: Arc<Vec<Region>>) {
        self.names.regions = regions;
        self.tiles.retain(|(map, ..), _| *map == LIVE);
    }

    pub fn paint(&mut self, job: &Job) -> Option<Picture> {
        let threads = std::thread::available_parallelism().map_or(2, |count| count.get()).clamp(1, 6);
        let (width, height) = ((job.size.0 * job.density).round() as u32, (job.size.1 * job.density).round() as u32);
        if width == 0 || height == 0 {
            return None;
        }
        let look = if job.light { &LIGHT } else { &DARK };
        let (tiles, wanted) = if job.live { self.load_live(job, threads) } else { (self.load(job, threads), Vec::new()) };
        let found = spread(&tiles, threads, |(key, features)| find(job, *key, features, (width as f32, height as f32)));
        let mut by_kind: Vec<Vec<&Shape>> = (0..64).map(|_| Vec::new()).collect();
        for (kind, shape) in found.iter().flat_map(|found| &found.shapes) {
            by_kind[usize::from(*kind)].push(shape);
        }
        let density = job.density as f32;
        let way_width = (width_of_route(job.view.zoom) * job.density) as f32;
        let ways: Vec<(Shape, Ink)> = job
            .lines
            .iter()
            .filter_map(|line| Some((route_shape(job, &line.spots, (width as f32, height as f32), way_width)?, line.ink)))
            .collect();
        let labels = self.labels(job, look, &found, (width as f32, height as f32));

        let rows = height.div_ceil(threads as u32 * 2);
        let bands: Vec<u32> = (0..height).step_by(rows as usize).collect();
        let painted = spread(&bands, threads, |top| {
            let band = rows.min(height - top);
            let mut pixels = Pixmap::new(width, band)?;
            pixels.fill(rgb(look.ground));
            let (above, below) = (*top as f32, (top + band) as f32);
            let seen = |shape: &Shape| shape.rows.1 >= above && shape.rows.0 <= below;
            let down = Transform::from_translate(0.0, -above);
            for kind in TOWN..=LAST_AREA {
                let paint = paint(look.area(kind));
                for shape in by_kind[usize::from(kind)].iter().filter(|shape| seen(shape)) {
                    pixels.fill_path(&shape.path, &paint, FillRule::Winding, down, None);
                }
            }
            let mut stroke = Stroke { line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() };
            // Roads lie on their edges, so that crossings are open.
            for edges in [true, false] {
                for kind in STREAM..=LAST_LINE {
                    let Some(wide) = width_of(kind, job.view.zoom) else {
                        continue;
                    };
                    let wide = wide as f32 * density;
                    // Water, and what else lies below the roads, comes before their edges.
                    let low = kind < PATH;
                    if edges && !low && (!has_casing(kind) || wide < 2.4 * density) || !edges && low {
                        continue;
                    }
                    let cased = edges && !low;
                    stroke.width = if cased { wide + 1.6 * density } else { wide };
                    stroke.dash = dashes(kind)
                        .and_then(|dash| StrokeDash::new(dash.iter().map(|part| part * density).collect(), 0.0));
                    stroke.line_cap = if stroke.dash.is_some() { LineCap::Butt } else { LineCap::Round };
                    let paint = paint(if cased { look.casing } else { look.line(kind) });
                    for shape in by_kind[usize::from(kind)].iter().filter(|shape| seen(shape)) {
                        pixels.stroke_path(&shape.path, &paint, &stroke, down, None);
                    }
                }
            }
            stroke.dash = None;
            stroke.line_cap = LineCap::Round;
            for (shape, ink) in ways.iter().filter(|(shape, _)| seen(shape)) {
                let wide = match ink {
                    Ink::Other => way_width * 0.8,
                    Ink::Walk => way_width * 0.6,
                    _ => way_width,
                };
                stroke.dash = match ink {
                    Ink::Walk => StrokeDash::new(vec![0.1, wide * 1.8], 0.0),
                    _ => None,
                };
                // Slow parts lie within the route, whose edge is there already.
                if !matches!(ink, Ink::Slow(_) | Ink::Walk) {
                    stroke.width = wide + 3.0 * density;
                    pixels.stroke_path(&shape.path, &paint(look.route_casing), &stroke, down, None);
                }
                stroke.width = wide;
                pixels.stroke_path(&shape.path, &paint(ink.colour(look)), &stroke, down, None);
            }
            stroke.dash = None;
            for label in labels.iter().filter(|label| seen(&label.shape)) {
                match &label.plate {
                    Some((plate, colour)) => {
                        pixels.fill_path(plate, &paint(*colour), FillRule::Winding, down, None);
                    }
                    None => {
                        stroke.width = label.halo;
                        pixels.stroke_path(&label.shape.path, &paint(look.halo), &stroke, down, None);
                    }
                }
                pixels.fill_path(&label.shape.path, &paint(label.colour), FillRule::Winding, down, None);
            }
            let colours = pixels.data().chunks_exact(4);
            Some(colours.map(|pixel| u32::from_be_bytes([255, pixel[0], pixel[1], pixel[2]])).collect::<Vec<u32>>())
        });
        let mut pixels = Vec::with_capacity((width * height) as usize);
        for band in painted {
            pixels.extend(band?);
        }
        Some(Picture { view: job.view, size: job.size, width: width as usize, height: height as usize, pixels, wanted })
    }

    /// The tiles that the view touches.
    fn load(&mut self, job: &Job, threads: usize) -> Vec<(TileKey, Arc<Vec<Feature>>)> {
        self.clock += 1;
        let level = level_for(job.view.zoom);
        let places = touched(job, level);
        let keys: Vec<TileKey> =
            (0..self.names.regions.len()).flat_map(|map| places.iter().map(move |(x, y)| (map, level, *x, *y))).collect();
        let missing: Vec<TileKey> = keys.iter().copied().filter(|key| !self.tiles.contains_key(key)).collect();
        let regions = &self.names.regions;
        let read = spread(&missing, threads, |(place, level, x, y)| {
            let bytes = regions[*place].tile(*level, *x, *y);
            Arc::new(bytes.map_or_else(Vec::new, |bytes| Feature::read_all(&bytes)))
        });
        for (key, tile) in missing.into_iter().zip(read) {
            self.tiles.insert(key, (tile, 0));
        }
        self.use_tiles(&keys)
    }

    /// The live tiles that the view touches. Until one is there, the next larger one that is there
    /// stands in for it.
    fn load_live(&mut self, job: &Job, threads: usize) -> (Vec<(TileKey, Arc<Vec<Feature>>)>, Vec<tiles::Key>) {
        self.clock += 1;
        if self.known.len() > MOST_NAMES {
            self.known.clear();
            self.names.live = Arc::default();
            self.tiles.retain(|(map, ..), _| *map != LIVE);
        }
        let level = tiles::level_for(job.view.zoom);
        let keys: Vec<TileKey> = touched(job, level).into_iter().map(|(x, y)| (LIVE, level, x, y)).collect();
        let mut wanted = self.read_live(&keys, threads);
        let missing: Vec<TileKey> = keys.iter().copied().filter(|key| !self.tiles.contains_key(key)).collect();
        let mut stand_ins = Vec::new();
        for key in missing {
            let (_, level, x, y) = key;
            for up in 1..=level {
                let larger = (LIVE, level - up, x >> up, y >> up);
                if !self.tiles.contains_key(&larger) {
                    self.read_live(&[larger], 1);
                }
                if let Some((tile, last)) = self.tiles.get_mut(&larger) {
                    *last = self.clock;
                    stand_ins.push((key, Arc::new(tiles::part_of(tile, (larger.1, larger.2, larger.3), (level, x, y)))));
                    break;
                }
            }
        }
        let mut used = self.use_tiles(&keys);
        used.extend(stand_ins);
        let count = f64::from(1u32 << level);
        let far = |key: &tiles::Key| {
            ((f64::from(key.1) + 0.5) / count - job.view.x).hypot((f64::from(key.2) + 0.5) / count - job.view.y)
        };
        wanted.sort_by(|a, b| far(a).total_cmp(&far(b)));
        (used, wanted)
    }

    /// Reads those live tiles that are kept as files. Returns those that have to be fetched.
    fn read_live(&mut self, keys: &[TileKey], threads: usize) -> Vec<tiles::Key> {
        let missing: Vec<TileKey> = keys.iter().copied().filter(|key| !self.tiles.contains_key(key)).collect();
        let folder = &self.folder;
        let read = spread(&missing, threads, |(_, level, x, y)| {
            let path = tiles::path(folder, (*level, *x, *y));
            let old = std::fs::metadata(&path).and_then(|file| file.modified()).is_ok_and(|time| time.elapsed().is_ok_and(|age| age > OLD));
            let tile = std::fs::read(&path).ok().and_then(|bytes| {
                let tile = tiles::read(&bytes);
                if tile.is_none() {
                    // A damaged one would never be fetched again.
                    let _ = std::fs::remove_file(&path);
                }
                tile
            });
            (tile, old)
        });
        let mut wanted = Vec::new();
        for (key, (tile, old)) in missing.into_iter().zip(read) {
            if tile.is_none() || old {
                wanted.push((key.1, key.2, key.3));
            }
            let Some(mut tile) = tile else {
                continue;
            };
            let live = Arc::make_mut(&mut self.names.live);
            let places: Vec<u32> = tile
                .texts
                .into_iter()
                .map(|text| {
                    if let Some(place) = self.known.get(&text) {
                        return *place;
                    }
                    live.push(text.clone());
                    self.known.insert(text, live.len() as u32 - 1);
                    live.len() as u32 - 1
                })
                .collect();
            for feature in &mut tile.features {
                let place = |place: u32| places.get(place as usize).copied().unwrap_or(0);
                feature.name = place(feature.name);
                // For a point, this is how important it is.
                if feature.kind & !NAME_ONLY <= LAST_LINE {
                    feature.number = place(feature.number);
                }
            }
            self.tiles.insert(key, (Arc::new(tile.features), 0));
        }
        wanted
    }

    fn use_tiles(&mut self, keys: &[TileKey]) -> Vec<(TileKey, Arc<Vec<Feature>>)> {
        let clock = self.clock;
        let used: Vec<_> = keys
            .iter()
            .filter_map(|key| {
                let (tile, last) = self.tiles.get_mut(key)?;
                *last = clock;
                (!tile.is_empty()).then(|| (*key, tile.clone()))
            })
            .collect();
        if self.tiles.len() > KEPT.max(used.len() * 2) {
            let mut ages: Vec<u64> = self.tiles.values().map(|(_, last)| *last).collect();
            ages.sort_unstable();
            let limit = ages[ages.len() / 2].min(clock - 1);
            self.tiles.retain(|_, (_, last)| *last > limit);
        }
        used
    }

    fn labels(&mut self, job: &Job, look: &Look, found: &[Found], size: (f32, f32)) -> Vec<Label> {
        let density = job.density as f32;
        let zoom = job.view.zoom;
        let names = self.names.clone();
        let mut labels = Vec::new();
        let mut taken = Taken::default();
        let mut points: Vec<_> = found.iter().flat_map(|found| &found.points).collect();
        points.retain(|(kind, ..)| zoom >= shown_from(*kind));
        points.sort_by_key(|(kind, at, region, name, rank)| (order(*kind), *rank, *region, *name, at.0 as i32, at.1 as i32));
        let mut seen: HashMap<(u32, u32), Vec<(f32, f32)>> = HashMap::new();
        // The same name again, from another map or in the next tile.
        let mut again = |region: usize, name: u32, at: (f32, f32), far: f32| {
            let places = seen.entry((region as u32, name)).or_default();
            let near = places.iter().any(|place| (place.0 - at.0).hypot(place.1 - at.1) < far);
            if !near {
                places.push(at);
            }
            near
        };
        for (kind, at, region, name, _) in points.iter().filter(|point| is_settlement(point.0)) {
            let words = names.text(*region, *name);
            let (height, colour) = match *kind {
                COUNTRY => (16.0, look.text),
                STATE => (12.0, look.quiet),
                CITY => (if zoom < 7.0 { 13.5 } else { 16.5 }, look.text),
                SMALL_CITY => (14.0, look.text),
                VILLAGE => (12.5, look.text),
                _ => (11.5, look.quiet),
            };
            if !again(*region, *name, *at, 60.0 * density) {
                labels.extend(self.level(words, *at, height * density, colour, &mut taken, size, density));
            }
        }
        // Numbers of roads, then names along them.
        let mut lines: Vec<&Named> = found.iter().flat_map(|found| &found.lines).collect();
        lines.sort_by(|a, b| b.kind.cmp(&a.kind).then(extent(&b.points).total_cmp(&extent(&a.points))));
        for line in lines.iter().filter(|line| line.number > 0 && line.kind >= SECONDARY && zoom >= if line.kind >= TRUNK { 8.5 } else { 11.0 }) {
            let words = names.text(line.region, line.number).split([';', '/']).next().unwrap_or("").trim();
            let Some((at, _)) = along(&line.points, extent(&line.points) / 2.0) else {
                continue;
            };
            if words.chars().count() > 7 || again(line.region, line.number, at, 210.0 * density) {
                continue;
            }
            labels.extend(self.plate(words, at, look, &mut taken, size, density));
        }
        for line in lines {
            let from = match line.kind {
                RIVER | STREAM => 13.0,
                PRIMARY..=MOTORWAY => 13.2,
                TERTIARY | SECONDARY => 14.0,
                STREET | PEDESTRIAN => 15.0,
                _ => 16.0,
            };
            if line.name == 0 || zoom < from {
                continue;
            }
            let wet = line.kind <= RIVER;
            let height = if line.kind >= TERTIARY { 11.0 } else { 10.0 } * if zoom > 17.0 { 1.12 } else { 1.0 };
            let middle = along(&line.points, extent(&line.points) / 2.0).map_or((0.0, 0.0), |(at, _)| at);
            let words = names.text(line.region, line.name);
            let colour = if wet { look.water_text } else if line.kind >= STREET { look.text } else { look.quiet };
            if let Some(label) = self.curved(words, &line.points, height * density, colour, &mut taken, size, density, || {
                again(line.region, line.name, middle, 230.0 * density)
            }) {
                labels.push(label);
            }
        }
        for (kind, at, region, name, _) in points.iter().filter(|point| !is_settlement(point.0)) {
            let words = names.text(*region, *name);
            let words = if words.is_empty() { name_of(*kind) } else { words };
            let radius = 2.6 * density;
            let dot = [at.0 - radius * 1.5, at.1 - radius * 1.5, at.0 + radius * 1.5, at.1 + radius * 1.5];
            if !taken.free(&[dot]) || again(*region, name.wrapping_add(u32::from(*kind) << 26), *at, 40.0 * density) {
                continue;
            }
            let colour = match *kind {
                GREEN => if look.light { 0x4d7a3c } else { 0x7f9f83 },
                LAKE => look.water_text,
                _ => look.quiet,
            };
            if matches!(*kind, GREEN | LAKE | HOUSE) {
                labels.extend(self.level(words, *at, 10.5 * density, colour, &mut taken, size, density));
                continue;
            }
            let Some(label) =
                self.level(words, (at.0, at.1 + 11.0 * density), 10.0 * density, colour, &mut taken, size, density)
            else {
                continue;
            };
            let mut circle = PathBuilder::new();
            circle.push_circle(at.0, at.1, radius);
            if let Some(shape) = Shape::new(circle, density * 2.0) {
                taken.0.push(dot);
                let colour = if matches!(*kind, HOSPITAL | PHARMACY) { 0xd0645a } else { look.route };
                labels.push(Label { shape, colour, halo: 2.5 * density, plate: None });
            }
            labels.push(label);
        }
        labels
    }

    /// Words on a level line around a point, in up to two rows.
    #[allow(clippy::too_many_arguments)]
    fn level(
        &mut self, words: &str, at: (f32, f32), height: f32, colour: u32, taken: &mut Taken, size: (f32, f32), density: f32,
    ) -> Option<Label> {
        let rows = in_rows(words);
        let mut builder = PathBuilder::new();
        let mut boxes = Vec::new();
        let mut line = at.1 - (rows.len() as f32 - 1.0) * height * 0.58;
        for row in &rows {
            let glyphs = self.words.glyphs(row)?;
            let wide: f32 = glyphs.iter().map(|glyph| glyph.advance * height).sum();
            let mut pen = at.0 - wide / 2.0;
            boxes.push([pen - 3.0 * density, line - height * 0.62, pen + wide + 3.0 * density, line + height * 0.62]);
            for glyph in glyphs {
                let place = Transform::from_row(height, 0.0, 0.0, height, pen, line + height * 0.35);
                if let Some(path) = glyph.path.and_then(|path| path.transform(place)) {
                    builder.push_path(&path);
                }
                pen += glyph.advance * height;
            }
            line += height * 1.16;
        }
        let inside = boxes.iter().all(|a| a[0] > 0.0 && a[1] > 0.0 && a[2] < size.0 && a[3] < size.1);
        if !inside || !taken.free(&boxes) {
            return None;
        }
        taken.0.extend(boxes);
        let halo = 3.0 * density;
        Some(Label { shape: Shape::new(builder, halo)?, colour, halo, plate: None })
    }

    fn plate(
        &mut self, words: &str, at: (f32, f32), look: &Look, taken: &mut Taken, size: (f32, f32), density: f32,
    ) -> Option<Label> {
        let height = 9.5 * density;
        let wide: f32 = self.words.glyphs(words)?.iter().map(|glyph| glyph.advance * height).sum();
        let (x, y) = (wide / 2.0 + 4.0 * density, 7.0 * density);
        let space = [at.0 - x, at.1 - y, at.0 + x, at.1 + y];
        if !taken.free(&[space]) {
            return None;
        }
        let colour = if look.light { 0x4a3a1c } else { 0xe8c48c };
        // Its own box is taken by its words already.
        let mut label = self.level(words, at, height, colour, &mut Taken::default(), size, density)?;
        taken.0.push(space);
        let mut plate = PathBuilder::new();
        let r = 3.0 * density;
        plate.move_to(space[0] + r, space[1]);
        plate.line_to(space[2] - r, space[1]);
        plate.quad_to(space[2], space[1], space[2], space[1] + r);
        plate.line_to(space[2], space[3] - r);
        plate.quad_to(space[2], space[3], space[2] - r, space[3]);
        plate.line_to(space[0] + r, space[3]);
        plate.quad_to(space[0], space[3], space[0], space[3] - r);
        plate.line_to(space[0], space[1] + r);
        plate.quad_to(space[0], space[1], space[0] + r, space[1]);
        plate.close();
        label.shape.rows = (space[1] - 1.0, space[3] + 1.0);
        label.plate = Some((plate.finish()?, look.shield));
        Some(label)
    }

    /// Words that follow a line.
    #[allow(clippy::too_many_arguments)]
    fn curved(
        &mut self, words: &str, line: &[(f32, f32)], height: f32, colour: u32, taken: &mut Taken, size: (f32, f32),
        density: f32, again: impl FnOnce() -> bool,
    ) -> Option<Label> {
        let length = extent(line);
        // Most lines are far too short, and that is quickly seen.
        if length < words.chars().count() as f32 * height * 0.42 {
            return None;
        }
        let glyphs = self.words.glyphs(words)?;
        let wide: f32 = glyphs.iter().map(|glyph| glyph.advance * height).sum();
        if length < wide + height {
            return None;
        }
        let start = (length - wide) / 2.0;
        let (first, last) = (along(line, start)?.0, along(line, start + wide)?.0);
        // Nobody reads upside down.
        let turned: Vec<(f32, f32)>;
        let line = if last.0 < first.0 {
            turned = line.iter().rev().copied().collect();
            &turned[..]
        } else {
            line
        };
        let mut pen = start;
        let mut builder = PathBuilder::new();
        let mut boxes = Vec::new();
        let mut before: Option<f32> = None;
        for glyph in glyphs {
            let advance = glyph.advance * height;
            let (at, angle) = along(line, pen + advance / 2.0)?;
            if let Some(before) = before {
                let bend = (angle - before + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
                if bend.abs() > 0.5 {
                    return None;
                }
            }
            before = Some(angle);
            let (sin, cos) = angle.sin_cos();
            // The middle of the small letters lies on the line.
            let (x, y) = (-advance / 2.0, height * 0.33);
            let place = Transform::from_row(
                height * cos, height * sin, -height * sin, height * cos, at.0 + x * cos - y * sin, at.1 + x * sin + y * cos,
            );
            if let Some(path) = glyph.path.and_then(|path| path.transform(place)) {
                builder.push_path(&path);
            }
            let half = height * 0.6;
            boxes.push([at.0 - half, at.1 - half, at.0 + half, at.1 + half]);
            pen += advance;
        }
        let inside = boxes.iter().all(|a| a[0] > 0.0 && a[1] > 0.0 && a[2] < size.0 && a[3] < size.1);
        if !inside || !taken.free(&boxes) || again() {
            return None;
        }
        taken.0.extend(boxes);
        let halo = 3.0 * density;
        Some(Label { shape: Shape::new(builder, halo)?, colour, halo, plate: None })
    }
}

// `width` is also what the picture's own is called where this is needed.
use width as width_of;

fn width_of_route(zoom: f64) -> f64 {
    (7.0 * ((zoom - 15.0) * 0.5).exp2()).clamp(4.5, 16.0)
}

/// From which zoom on a point is shown.
pub fn shown_from(kind: u8) -> f64 {
    match kind {
        COUNTRY | LAKE => 3.0,
        STATE => 5.0,
        CITY => 3.5,
        SMALL_CITY => 7.5,
        AIRPORT => 10.0,
        STOP => 16.8,
        HOUSE => 17.6,
        VILLAGE => 10.0,
        SUBURB => 11.5,
        HAMLET => 12.5,
        PEAK => 11.5,
        STATION => 13.5,
        HOSPITAL => 15.0,
        GREEN => 14.5,
        SIGHT => 15.5,
        FUEL | CHARGING | PHARMACY | POLICE | SCHOOL | CAMP | HOTEL => 16.2,
        _ => 17.0,
    }
}

/// Long names take two rows.
fn in_rows(words: &str) -> Vec<&str> {
    let count = words.chars().count();
    if count < 18 {
        return vec![words];
    }
    let spaces = words.char_indices().filter(|(_, letter)| *letter == ' ').map(|(place, _)| place);
    let middle = spaces.min_by_key(|place| place.abs_diff(words.len() / 2));
    middle.map_or(vec![words], |place| vec![&words[..place], &words[place + 1..]])
}

fn extent(line: &[(f32, f32)]) -> f32 {
    line.windows(2).map(|pair| (pair[1].0 - pair[0].0).hypot(pair[1].1 - pair[0].1)).sum()
}

/// The point this far along a line, and the line's direction there.
fn along(line: &[(f32, f32)], mut wanted: f32) -> Option<((f32, f32), f32)> {
    for pair in line.windows(2) {
        let (x, y) = (pair[1].0 - pair[0].0, pair[1].1 - pair[0].1);
        let length = x.hypot(y);
        if wanted <= length && length > 0.0 {
            let share = wanted / length;
            return Some(((pair[0].0 + x * share, pair[0].1 + y * share), y.atan2(x)));
        }
        wanted -= length;
    }
    None
}

/// Does work on several threads and keeps its order.
fn spread<T: Sync, R: Send>(items: &[T], threads: usize, work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    if items.len() < 2 || threads < 2 {
        return items.iter().map(work).collect();
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut done: Vec<(usize, R)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads.min(items.len()))
            .map(|_| {
                scope.spawn(|| {
                    let mut done = Vec::new();
                    loop {
                        let place = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(item) = items.get(place) else {
                            return done;
                        };
                        done.push((place, work(item)));
                    }
                })
            })
            .collect();
        workers.into_iter().flat_map(|worker| worker.join().unwrap_or_default()).collect()
    });
    done.sort_by_key(|(place, _)| *place);
    done.into_iter().map(|(_, result)| result).collect()
}

/// Brings what a tile holds onto the picture.
fn find(job: &Job, (region, level, tile_x, tile_y): TileKey, features: &[Feature], size: (f32, f32)) -> Found {
    let count = f64::from(1u32 << level);
    let scale = job.density;
    let on = |x: f64, y: f64| {
        let (x, y) = job.view.offset(((f64::from(tile_x) + x / STEPS) / count, (f64::from(tile_y) + y / STEPS) / count));
        ((x * scale) as f32 + size.0 / 2.0, (y * scale) as f32 + size.1 / 2.0)
    };
    // The same for all points: one corner, and a step in each direction.
    let (corner, right, down) = (on(0.0, 0.0), on(STEPS, 0.0), on(0.0, STEPS));
    let steps = STEPS as f32;
    let (ax, ay) = ((right.0 - corner.0) / steps, (right.1 - corner.1) / steps);
    let (bx, by) = ((down.0 - corner.0) / steps, (down.1 - corner.1) / steps);
    let to = |(x, y): (i32, i32)| {
        let (x, y) = (x as f32, y as f32);
        (corner.0 + x * ax + y * bx, corner.1 + x * ay + y * by)
    };
    let zoom = job.view.zoom;
    let mut builders: Vec<Option<PathBuilder>> = (0..64).map(|_| None).collect();
    let mut found = Found::default();
    for feature in features {
        let (kind, drawn) = (feature.kind & !NAME_ONLY, feature.kind & NAME_ONLY == 0);
        if kind > LAST_LINE {
            if let Some(at) = feature.parts.first().and_then(|part| part.first()) {
                found.points.push((kind, to(*at), region, feature.name, feature.number));
            }
            continue;
        }
        let is_area = kind <= LAST_AREA;
        if is_area && kind == BUILDING && zoom < 14.6 || !is_area && width_of(kind, zoom).is_none() {
            continue;
        }
        let mut builder = drawn.then(|| builders[usize::from(kind)].get_or_insert_with(PathBuilder::new));
        for part in &feature.parts {
            let mut points: Vec<(f32, f32)> = Vec::with_capacity(part.len());
            let (mut least, mut most) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN));
            let last = part.len().saturating_sub(1);
            for (number, point) in part.iter().enumerate() {
                let point = to(*point);
                least = (least.0.min(point.0), least.1.min(point.1));
                most = (most.0.max(point.0), most.1.max(point.1));
                // Less than half a pixel is not seen.
                let far = points.last().is_none_or(|last| (last.0 - point.0).abs() + (last.1 - point.1).abs() > 0.6);
                if far || number == last {
                    points.push(point);
                }
            }
            let margin = 40.0 * job.density as f32;
            if most.0 < -margin || most.1 < -margin || least.0 > size.0 + margin || least.1 > size.1 + margin {
                continue;
            }
            if is_area && (most.0 - least.0).max(most.1 - least.1) < 1.0 {
                continue;
            }
            let Some((first, rest)) = points.split_first() else {
                continue;
            };
            if let Some(builder) = &mut builder {
                builder.move_to(first.0, first.1);
                rest.iter().for_each(|point| builder.line_to(point.0, point.1));
                if is_area {
                    builder.close();
                }
            }
            if !is_area && (feature.name > 0 || feature.number > 0) {
                found.lines.push(Named { kind, points, region, name: feature.name, number: feature.number });
            }
        }
    }
    for (kind, builder) in builders.into_iter().enumerate() {
        let wide = width_of(kind as u8, zoom).unwrap_or(0.0) * job.density;
        if let Some(shape) = builder.and_then(|builder| Shape::new(builder, wide as f32 + 4.0)) {
            found.shapes.push((kind as u8, shape));
        }
    }
    found
}

fn route_shape(job: &Job, spots: &[Spot], size: (f32, f32), wide: f32) -> Option<Shape> {
    let mut builder = PathBuilder::new();
    let mut last: Option<(f32, f32)> = None;
    let mut drawn = false;
    let margin = 3.0 * wide;
    for (number, spot) in spots.iter().enumerate() {
        let (x, y) = job.view.offset(spot.world());
        let at = ((x * job.density) as f32 + size.0 / 2.0, (y * job.density) as f32 + size.1 / 2.0);
        let Some(from) = last else {
            last = Some(at);
            continue;
        };
        if (from.0 - at.0).abs() + (from.1 - at.1).abs() < 1.5 && number + 1 < spots.len() {
            continue;
        }
        let out = from.0.max(at.0) < -margin || from.0.min(at.0) > size.0 + margin
            || from.1.max(at.1) < -margin || from.1.min(at.1) > size.1 + margin;
        if out {
            drawn = false;
        } else {
            if !drawn {
                builder.move_to(from.0, from.1);
            }
            builder.line_to(at.0, at.1);
            drawn = true;
        }
        last = Some(at);
    }
    Shape::new(builder, wide)
}

#[cfg(test)]
mod tests {
    use super::super::route::tests::{made, spot, town};
    use super::*;

    fn job(view: View) -> Job {
        Job { view, size: (300.0, 400.0), density: 1.0, light: false, live: false, lines: Arc::default() }
    }

    #[test]
    fn a_view_finds_places_again() {
        for turn in [0.0, 90.0, 217.0] {
            let view = View { turn, ..View::at(Spot::from_degrees(52.0, 5.0), 15.3) };
            let place = view.place((120.0, -80.0));
            let (x, y) = view.offset(place);
            assert!((x - 120.0).abs() < 1e-3 && (y + 80.0).abs() < 1e-3);
        }
        // East is up.
        let view = View { turn: 90.0, ..View::at(Spot::from_degrees(0.0, 0.0), 10.0) };
        let (x, y) = view.offset(Spot::from_degrees(0.0, 0.1).world());
        assert!(x.abs() < 1e-3 && y < -50.0);
        let metres = View::at(Spot::from_degrees(0.0, 0.0), 0.0).metres_in_point();
        assert!((metres - 156_543.0).abs() < 1.0);
    }

    #[test]
    fn streets_water_and_the_route_are_painted() {
        let mut writer = town();
        for (id, row, column) in [(901, 1.2, 1.2), (902, 1.2, 1.8), (903, 1.8, 1.8), (904, 1.8, 1.2)] {
            writer.node(id, super::super::route::tests::at(row, column), &[]);
        }
        writer.way(900, &[901, 902, 903, 904, 901], &[("natural", "water")]);
        let map = made("paint", &mut writer);
        let mut painter = Painter::new(map.0.clone(), PathBuf::new());
        let mut job = job(View::at(spot(1.5, 1.5), 17.0));
        let picture = painter.paint(&job).unwrap();
        assert_eq!((picture.width, picture.height, picture.pixels.len()), (300, 400, 120_000));
        let pixel = |picture: &Picture, row: f64, column: f64| {
            let (x, y) = job.view.offset(spot(row, column).world());
            picture.pixels[(y + 200.0) as usize * 300 + (x + 150.0) as usize] & 0xffffff
        };
        assert_eq!(pixel(&picture, 1.5, 1.5), DARK.area(WATER));
        assert_eq!(pixel(&picture, 1.1, 1.5), DARK.ground);
        assert_eq!(pixel(&picture, 1.0, 2.6), DARK.line(STREET));
        job.lines = Arc::new(vec![Line { spots: Arc::new(vec![spot(1.0, 1.0), spot(1.0, 3.0)]), ink: Ink::Route }]);
        job.light = true;
        let picture = painter.paint(&job).unwrap();
        assert_eq!(pixel(&picture, 1.0, 2.6), LIGHT.route);
        assert_eq!(pixel(&picture, 1.5, 1.5), LIGHT.area(WATER));
    }

    #[test]
    fn the_live_map_is_painted_and_its_gaps_are_told() {
        use super::super::tiles::tests::layer;
        let folder = std::env::temp_dir().join(format!("compass-live-{}", std::process::id()));
        let mut painter = Painter::new(Arc::default(), folder.clone());
        // In the middle of a tile of the finest level.
        let middle = Spot::from_world((8580.0 + 0.5) / 16384.0, (5737.0 + 0.5) / 16384.0);
        let job = Job { live: true, ..job(View::at(middle, 17.0)) };
        let nothing = painter.paint(&job).unwrap();
        assert!(nothing.wanted.contains(&(14, 8580, 5737)) && nothing.pixels.iter().all(|pixel| pixel & 0xffffff == DARK.ground));
        let put = |key: tiles::Key, bytes: &[u8]| {
            let path = tiles::path(&folder, key);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        };
        let all: &[(i64, i64)] = &[(0, 0), (4096, 0), (4096, 4096), (0, 4096)];
        // A larger tile stands in, and the right one is still wanted.
        put((12, 2145, 1434), &layer("water", &[(3, &[("class", "lake")], &[all])]));
        let coarse = painter.paint(&job).unwrap();
        assert_eq!((coarse.pixels[200 * 300 + 150] & 0xffffff, coarse.wanted.len()), (DARK.area(WATER), nothing.wanted.len()));
        put((14, 8580, 5737), &layer("landcover", &[(3, &[("class", "wood")], &[all])]));
        let fine = painter.paint(&job).unwrap();
        assert_eq!(fine.pixels[200 * 300 + 150] & 0xffffff, DARK.area(WOOD));
        assert_eq!(fine.wanted.len(), nothing.wanted.len() - 1);
        // What cannot be read is thrown away, so that it comes again.
        let damaged = (14, 8580, 5736);
        put(damaged, &[0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff]);
        let mut north = job.clone();
        north.view.y -= 1.0 / 16384.0;
        assert!(painter.paint(&north).unwrap().wanted.contains(&damaged) && !tiles::path(&folder, damaged).exists());
        std::fs::remove_dir_all(folder).unwrap();
    }

    /// `COMPASS_TILES=folder COMPASS_VIEWS=… cargo test --release -- --ignored the_real_live_map_is_painted`
    #[test]
    #[ignore = "needs tiles of the live map"]
    fn the_real_live_map_is_painted() {
        let folder = std::env::var_os("COMPASS_TILES").expect("COMPASS_TILES names no folder");
        let mut painter = Painter::new(Arc::default(), folder.into());
        for (number, view) in std::env::var("COMPASS_VIEWS").unwrap().split_whitespace().enumerate() {
            let parts: Vec<f64> = view.split(',').map(|part| part.parse().unwrap()).collect();
            let view = View { turn: parts[3], ..View::at(Spot::from_degrees(parts[0], parts[1]), parts[2]) };
            let job = Job { view, size: (624.0, 1040.0), density: 2.25, light: parts.len() > 4, live: true, lines: Arc::default() };
            for _ in 0..2 {
                let begun = std::time::Instant::now();
                let picture = painter.paint(&job).unwrap();
                println!("{number}: {:.0} ms, wanted {:?}", begun.elapsed().as_secs_f64() * 1000.0, picture.wanted);
                let bytes: Vec<u8> = picture.pixels.iter().flat_map(|pixel| pixel.to_be_bytes()[1..].to_vec()).collect();
                let mut file = format!("P6 {} {} 255\n", picture.width, picture.height).into_bytes();
                file.extend(bytes);
                std::fs::write(std::env::temp_dir().join(format!("compass-live-{number}.ppm")), file).unwrap();
            }
        }
    }

    #[test]
    fn names_are_whole_and_never_lie_on_each_other() {
        let mut painter = Painter::new(Arc::new(Vec::new()), PathBuf::new());
        let mut taken = Taken::default();
        let size = (400.0, 400.0);
        assert!(painter.level("Zürich", (200.0, 200.0), 14.0, 0, &mut taken, size, 1.0).is_some());
        assert!(painter.level("Winterthur", (210.0, 205.0), 14.0, 0, &mut taken, size, 1.0).is_none());
        assert!(painter.level("At the edge", (5.0, 100.0), 14.0, 0, &mut taken, size, 1.0).is_none());
        assert_eq!(in_rows("Gemeente Stichtse Vecht"), ["Gemeente", "Stichtse Vecht"]);
        let line = [(50.0, 50.0), (350.0, 50.0)];
        let mut curved = |line: &[(f32, f32)], again| painter.curved("Main Street", line, 12.0, 0, &mut taken, size, 1.0, || again);
        assert!(curved(&line, true).is_none() && curved(&line, false).is_some());
        assert!(curved(&[(50.0, 300.0), (80.0, 300.0)], false).is_none());
        // Round a sharp corner.
        assert!(curved(&[(50.0, 300.0), (100.0, 300.0), (100.0, 350.0)], false).is_none());
    }

    /// `COMPASS_MAP=x.map COMPASS_VIEWS="lat,lon,zoom,turn …" cargo test --release -- --ignored a_real_map_is_painted`
    #[test]
    #[ignore = "needs a real map"]
    fn a_real_map_is_painted() {
        let path = std::env::var_os("COMPASS_MAP").expect("COMPASS_MAP names no map");
        let mut painter = Painter::new(Arc::new(vec![Region::open(path.as_ref()).unwrap()]), PathBuf::new());
        let views = std::env::var("COMPASS_VIEWS").unwrap();
        for (number, view) in views.split_whitespace().enumerate() {
            let parts: Vec<f64> = view.split(',').map(|part| part.parse().unwrap()).collect();
            let view = View { turn: parts[3], ..View::at(Spot::from_degrees(parts[0], parts[1]), parts[2]) };
            let light = parts.len() > 4;
            let job = Job { view, size: (540.0, 900.0), density: 2.0, light, live: false, lines: Arc::default() };
            for _ in 0..2 {
                let begun = std::time::Instant::now();
                let picture = painter.paint(&job).unwrap();
                println!("{number}: {:.0} ms", begun.elapsed().as_secs_f64() * 1000.0);
                let bytes: Vec<u8> = picture.pixels.iter().flat_map(|pixel| pixel.to_be_bytes()[1..].to_vec()).collect();
                let mut file = format!("P6 {} {} 255\n", picture.width, picture.height).into_bytes();
                file.extend(bytes);
                std::fs::write(std::env::temp_dir().join(format!("compass-view-{number}.ppm")), file).unwrap();
            }
        }
    }
}
