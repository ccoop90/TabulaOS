//! Draws the keyboard into memory, and only what has changed.

use super::glide::Point;
use super::layout::{Rect, WIDTH};
use ab_glyph_rasterizer::{point, Rasterizer};
use makepad_widgets::image_cache::ImageBuffer;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use ttf_parser::{Face, GlyphId, OutlineBuilder};

/// Red, green and blue, in this order from the top.
pub type Color = u32;

const MOST_EMOJI: usize = 500;
const MOST_GLYPHS: usize = 2000;
/// So many separate parts are painted. More are painted as one.
const MOST_PARTS: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Font {
    Plain,
    Bold,
    /// The signs of keys, such as Shift.
    Signs,
    Icons,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Middle,
    End,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub area: Rect,
    pub shape: Shape,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Fill { color: Color, round: f32 },
    Text { text: String, font: Font, size: f32, color: Color, side: Side, shrink: bool },
    Emoji(String),
    /// The way of a finger.
    Trail { way: Vec<Point>, color: Color },
}

/// A part of the picture, in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    pub x: usize,
    pub y: usize,
    pub right: usize,
    pub bottom: usize,
}

impl Part {
    fn meets(&self, other: &Self) -> bool {
        self.x < other.right && other.x < self.right && self.y < other.bottom && other.y < self.bottom
    }

    fn with(self, other: Self) -> Self {
        Self {
            x: self.x.min(other.x),
            y: self.y.min(other.y),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    fn cut(self, other: Self) -> Self {
        let (x, y) = (self.x.max(other.x), self.y.max(other.y));
        Self { x, y, right: self.right.min(other.right).max(x), bottom: self.bottom.min(other.bottom).max(y) }
    }

    pub fn is_empty(&self) -> bool {
        self.x >= self.right || self.y >= self.bottom
    }
}

/// How much each pixel of a letter is covered.
struct Glyph {
    left: f32,
    top: f32,
    width: usize,
    height: usize,
    cover: Vec<u8>,
}

struct Fonts {
    plain: Face<'static>,
    bold: Face<'static>,
    signs: Face<'static>,
    icons: Face<'static>,
    folder: PathBuf,
    /// It is large, and read when the first emoji is shown.
    emoji: Option<Option<rustybuzz::Face<'static>>>,
}

pub struct Painter {
    fonts: Fonts,
    glyphs: HashMap<(Font, GlyphId, u32), Rc<Glyph>>,
    emoji: HashMap<(String, usize), Option<Rc<Picture>>>,
    shown: Vec<Item>,
    pub width: usize,
    pub height: usize,
    /// A pixel in each number: nothing, red, green, blue.
    pub pixels: Vec<u32>,
    scale: f32,
}

/// Colors that are already multiplied with how much they cover.
struct Picture {
    width: usize,
    height: usize,
    pixels: Vec<u32>,
}

/// Where the shell's fonts are installed or, in development, where they come from.
fn font_folder() -> PathBuf {
    let installed = Path::new("/usr/local/lib/mobile-os-shell/assets/makepad_widgets/resources");
    if installed.is_dir() {
        installed.to_path_buf()
    } else {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("makepad/widgets/resources")
    }
}

/// Fonts stay as long as the keyboard runs.
fn read(folder: &Path, name: &str) -> Result<&'static [u8], String> {
    let path = folder.join(name);
    let data = std::fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(Box::leak(data.into_boxed_slice()))
}

impl Fonts {
    fn load() -> Result<Self, String> {
        let folder = font_folder();
        let face = |name: &str| Face::parse(read(&folder, name)?, 0).map_err(|error| format!("{name}: {error}"));
        Ok(Self {
            plain: face("IBMPlexSans-Text.ttf")?,
            bold: face("IBMPlexSans-SemiBold.ttf")?,
            signs: face("Inter.ttf")?,
            icons: face("fa-solid-900.ttf")?,
            emoji: None,
            folder,
        })
    }

    fn face(&self, font: Font) -> &Face<'static> {
        match font {
            Font::Plain => &self.plain,
            Font::Bold => &self.bold,
            Font::Signs => &self.signs,
            Font::Icons => &self.icons,
        }
    }

    /// The font that has a letter.
    fn find(&self, font: Font, letter: char) -> Option<(Font, GlyphId)> {
        [font, Font::Signs, Font::Icons].into_iter().find_map(|font| Some((font, self.face(font).glyph_index(letter)?)))
    }

    fn emoji(&mut self) -> Option<&rustybuzz::Face<'static>> {
        let folder = &self.folder;
        self.emoji
            .get_or_insert_with(|| match read(folder, "NotoColorEmoji.ttf") {
                Ok(data) => rustybuzz::Face::from_slice(data, 0),
                Err(error) => {
                    eprintln!("Tabula Keyboard: {error}");
                    None
                }
            })
            .as_ref()
    }
}

/// Turns the outline of a letter into lines for the rasterizer.
struct Outline<'a> {
    raster: &'a mut Rasterizer,
    scale: f32,
    left: f32,
    top: f32,
    start: (f32, f32),
    at: (f32, f32),
}

impl Outline<'_> {
    fn place(&self, x: f32, y: f32) -> (f32, f32) {
        (x * self.scale - self.left, self.top - y * self.scale)
    }
}

impl OutlineBuilder for Outline<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.at = self.place(x, y);
        self.start = self.at;
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let to = self.place(x, y);
        self.raster.draw_line(point(self.at.0, self.at.1), point(to.0, to.1));
        self.at = to;
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (by, to) = (self.place(x1, y1), self.place(x, y));
        self.raster.draw_quad(point(self.at.0, self.at.1), point(by.0, by.1), point(to.0, to.1));
        self.at = to;
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (one, two, to) = (self.place(x1, y1), self.place(x2, y2), self.place(x, y));
        self.raster.draw_cubic(point(self.at.0, self.at.1), point(one.0, one.1), point(two.0, two.1), point(to.0, to.1));
        self.at = to;
    }

    fn close(&mut self) {
        self.raster.draw_line(point(self.at.0, self.at.1), point(self.start.0, self.start.1));
        self.at = self.start;
    }
}

fn mix(below: u32, above: u32, cover: u32) -> u32 {
    let channel = |shift: u32| ((below >> shift & 0xff) * (255 - cover) + (above >> shift & 0xff) * cover + 127) / 255 << shift;
    channel(16) | channel(8) | channel(0)
}

impl Painter {
    pub fn new() -> Result<Self, String> {
        Ok(Self {
            fonts: Fonts::load()?,
            glyphs: HashMap::new(),
            emoji: HashMap::new(),
            shown: Vec::new(),
            width: 0,
            height: 0,
            pixels: Vec::new(),
            scale: 1.0,
        })
    }

    /// Gets a picture of another size, which is painted anew.
    pub fn resize(&mut self, width: usize, height: usize) {
        if (width, height) == (self.width, self.height) {
            return;
        }
        if width != self.width {
            self.glyphs.clear();
            self.emoji.clear();
        }
        (self.width, self.height) = (width, height);
        self.scale = width as f32 / WIDTH;
        self.pixels = vec![0; width * height];
        self.shown.clear();
    }

    /// Everything has to be painted again, such as when the window was covered.
    pub fn forget(&mut self) {
        self.shown.clear();
    }

    /// Paints a scene, and returns the parts that are different now.
    pub fn paint(&mut self, scene: Vec<Item>) -> Vec<Part> {
        let mut parts: Vec<Part> = Vec::new();
        let changed = |old: &[Item], new: &[Item], painter: &Self, parts: &mut Vec<Part>| {
            for item in old.iter().filter(|item| !new.contains(item)) {
                let mut part = painter.bounds(item);
                if part.is_empty() {
                    continue;
                }
                while let Some(place) = parts.iter().position(|other| other.meets(&part)) {
                    part = part.with(parts.swap_remove(place));
                }
                parts.push(part);
            }
        };
        if self.shown.is_empty() {
            parts.push(self.whole());
        } else if self.shown != scene {
            changed(&self.shown, &scene, self, &mut parts);
            changed(&scene, &self.shown, self, &mut parts);
            if parts.len() > MOST_PARTS {
                parts = parts.into_iter().reduce(Part::with).into_iter().collect();
            }
        }
        for part in &parts {
            for item in &scene {
                self.draw(item, *part);
            }
        }
        self.shown = scene;
        parts
    }

    fn whole(&self) -> Part {
        Part { x: 0, y: 0, right: self.width, bottom: self.height }
    }

    /// The pixels that an item touches.
    fn bounds(&self, item: &Item) -> Part {
        let area = match &item.shape {
            Shape::Trail { way, .. } => {
                let edge = |pick: fn(f32, f32) -> f32, of: fn(&Point) -> f32, from: f32| way.iter().map(of).fold(from, pick);
                let (left, top) = (edge(f32::min, |at| at.0, f32::MAX), edge(f32::min, |at| at.1, f32::MAX));
                let (right, bottom) = (edge(f32::max, |at| at.0, 0.0), edge(f32::max, |at| at.1, 0.0));
                Rect::new(left - 6.0, top - 6.0, right - left + 12.0, bottom - top + 12.0)
            }
            _ => item.area,
        };
        self.pixels_of(area)
    }

    fn pixels_of(&self, area: Rect) -> Part {
        let place = |value: f32, most: usize, up: bool| {
            let value = value * self.scale;
            (if up { value.ceil() } else { value.floor() }).clamp(0.0, most as f32) as usize
        };
        Part {
            x: place(area.x, self.width, false),
            y: place(area.y, self.height, false),
            right: place(area.x + area.w, self.width, true),
            bottom: place(area.y + area.h, self.height, true),
        }
    }

    fn draw(&mut self, item: &Item, clip: Part) {
        let part = self.bounds(item).cut(clip);
        if part.is_empty() {
            return;
        }
        match &item.shape {
            Shape::Fill { color, round } => self.fill(item.area, *round, *color, part),
            Shape::Text { text, font, size, color, side, shrink } => {
                let lines: Vec<&str> = text.split('\n').collect();
                let mut size = size * self.scale;
                if *shrink {
                    let wide = self.measure(text, *font, size);
                    size *= (item.area.w * self.scale / wide.max(1.0)).clamp(0.55, 1.0);
                }
                let (_, middle) = item.area.middle();
                for (place, line) in lines.iter().enumerate() {
                    let down = (place as f32 - (lines.len() - 1) as f32 / 2.0) * size * 1.08;
                    self.write(line, *font, size, *color, *side, item.area, middle * self.scale + down, part);
                }
            }
            Shape::Emoji(text) => self.stick(text, item.area, part),
            Shape::Trail { way, color } => self.trail(way, *color, part),
        }
    }

    fn fill(&mut self, area: Rect, round: f32, color: Color, part: Part) {
        let scale = self.scale;
        let (left, top) = (area.x * scale, area.y * scale);
        let (right, bottom) = (left + area.w * scale, top + area.h * scale);
        // Straight edges lie on whole pixels, so that they are sharp.
        let (left, top, right, bottom) = (left.round(), top.round(), right.round(), bottom.round());
        let round = (round * scale).min((right - left) / 2.0).min((bottom - top) / 2.0).max(0.0);
        for y in part.y..part.bottom {
            let middle = y as f32 + 0.5;
            if middle < top || middle > bottom {
                continue;
            }
            let down = (top + round - middle).max(middle - (bottom - round)).max(0.0);
            let row = &mut self.pixels[y * self.width..(y + 1) * self.width];
            // Within this distance from the edges the corners matter.
            let edge = if down > 0.0 { round.ceil() } else { 0.0 };
            let (from, to) = ((left + edge) as usize, (right - edge).max(0.0) as usize);
            for x in part.x..part.right {
                if x >= from && x < to {
                    let end = to.min(part.right);
                    if x == from.max(part.x) {
                        row[x..end].fill(color);
                    }
                    continue;
                }
                let across = x as f32 + 0.5;
                if across < left || across > right {
                    continue;
                }
                let aside = (left + round - across).max(across - (right - round)).max(0.0);
                let cover = (round + 0.5 - aside.hypot(down)).clamp(0.0, 1.0);
                row[x] = mix(row[x], color, (cover * 255.0) as u32);
            }
        }
    }

    fn measure(&self, text: &str, font: Font, size: f32) -> f32 {
        text.chars()
            .filter_map(|letter| self.fonts.find(font, letter))
            .map(|(font, glyph)| {
                let face = self.fonts.face(font);
                f32::from(face.glyph_hor_advance(glyph).unwrap_or(0)) * size / f32::from(face.units_per_em())
            })
            .sum()
    }

    fn glyph(&mut self, font: Font, glyph: GlyphId, size: f32) -> Rc<Glyph> {
        let key = (font, glyph, (size * 4.0) as u32);
        if let Some(known) = self.glyphs.get(&key) {
            return known.clone();
        }
        let face = self.fonts.face(font);
        let scale = size / f32::from(face.units_per_em());
        let made = match face.glyph_bounding_box(glyph) {
            Some(edge) => {
                let (left, top) = ((f32::from(edge.x_min) * scale).floor() - 1.0, (f32::from(edge.y_max) * scale).ceil() + 1.0);
                let width = (f32::from(edge.x_max) * scale - left).ceil() as usize + 1;
                let height = (top - f32::from(edge.y_min) * scale).ceil() as usize + 1;
                let mut raster = Rasterizer::new(width, height);
                let nowhere = (0.0, 0.0);
                face.outline_glyph(glyph, &mut Outline { raster: &mut raster, scale, left, top, start: nowhere, at: nowhere });
                let mut cover = vec![0; width * height];
                raster.for_each_pixel(|place, share| cover[place] = (share * 255.0).min(255.0) as u8);
                Glyph { left, top, width, height, cover }
            }
            None => Glyph { left: 0.0, top: 0.0, width: 0, height: 0, cover: Vec::new() },
        };
        if self.glyphs.len() > MOST_GLYPHS {
            self.glyphs.clear();
        }
        let made = Rc::new(made);
        self.glyphs.insert(key, made.clone());
        made
    }

    /// Writes one line around a height.
    #[allow(clippy::too_many_arguments)]
    fn write(&mut self, text: &str, font: Font, size: f32, color: Color, side: Side, area: Rect, middle: f32, part: Part) {
        let wide = self.measure(text, font, size);
        let (left, right) = (area.x * self.scale, (area.x + area.w) * self.scale);
        let mut x = match side {
            Side::Middle => (left + right - wide) / 2.0,
            Side::End => right - wide,
        };
        for letter in text.chars() {
            let Some((font, glyph)) = self.fonts.find(font, letter) else { continue };
            let face = self.fonts.face(font);
            let unit = size / f32::from(face.units_per_em());
            let advance = f32::from(face.glyph_hor_advance(glyph).unwrap_or(0)) * unit;
            let high = match font {
                // Signs and icons lie in the middle, whatever their shape.
                Font::Signs | Font::Icons => face
                    .glyph_bounding_box(glyph)
                    .map_or(0.0, |edge| (f32::from(edge.y_max) + f32::from(edge.y_min)) * unit),
                _ => f32::from(face.capital_height().unwrap_or(700)) * unit,
            };
            let drawn = self.glyph(font, glyph, size);
            let (from_x, from_y) = ((x + drawn.left).round() as i32, (middle + high / 2.0 - drawn.top).round() as i32);
            for y in 0..drawn.height {
                let to_y = from_y + y as i32;
                if to_y < part.y as i32 || to_y >= part.bottom as i32 {
                    continue;
                }
                let row = to_y as usize * self.width;
                for at in 0..drawn.width {
                    let to_x = from_x + at as i32;
                    let cover = drawn.cover[y * drawn.width + at];
                    if cover > 0 && to_x >= part.x as i32 && to_x < part.right as i32 {
                        let pixel = &mut self.pixels[row + to_x as usize];
                        *pixel = mix(*pixel, color, u32::from(cover));
                    }
                }
            }
            x += advance;
        }
    }

    /// Puts an emoji into a square.
    fn stick(&mut self, text: &str, area: Rect, part: Part) {
        let size = (area.w * self.scale).round() as usize;
        let key = (text.to_string(), size);
        if !self.emoji.contains_key(&key) {
            if self.emoji.len() >= MOST_EMOJI {
                self.emoji.clear();
            }
            let picture = self.picture(text, size).map(Rc::new);
            self.emoji.insert(key.clone(), picture);
        }
        let Some(Some(picture)) = self.emoji.get(&key).cloned() else { return };
        let (x, y) = area.middle();
        let left = (x * self.scale - picture.width as f32 / 2.0).round() as i32;
        let top = (y * self.scale - picture.height as f32 / 2.0).round() as i32;
        for row in 0..picture.height {
            let to_y = top + row as i32;
            if to_y < part.y as i32 || to_y >= part.bottom as i32 {
                continue;
            }
            for at in 0..picture.width {
                let to_x = left + at as i32;
                if to_x < part.x as i32 || to_x >= part.right as i32 {
                    continue;
                }
                let above = picture.pixels[row * picture.width + at];
                let rest = 255 - (above >> 24);
                if rest < 255 {
                    let pixel = &mut self.pixels[to_y as usize * self.width + to_x as usize];
                    let channel = |shift: u32| ((*pixel >> shift & 0xff) * rest / 255 + (above >> shift & 0xff)).min(255) << shift;
                    *pixel = channel(16) | channel(8) | channel(0);
                }
            }
        }
    }

    /// The picture of an emoji from the font, `size` pixels wide at most.
    fn picture(&mut self, text: &str, size: usize) -> Option<Picture> {
        let face = self.fonts.emoji()?;
        let glyph = emoji_glyph(face, text)?;
        let image = face.glyph_raster_image(glyph, u16::MAX)?;
        let image = ImageBuffer::from_png(image.data).ok()?;
        let share = size as f32 / image.width.max(image.height) as f32;
        let (width, height) = ((image.width as f32 * share) as usize, (image.height as f32 * share) as usize);
        let mut pixels = vec![0; width * height];
        for (place, pixel) in pixels.iter_mut().enumerate() {
            // Each pixel is the middle of those that it stands for.
            let (x, y) = (place % width, place / width);
            let span = |at: usize, all: usize, of: usize| (at * of / all, ((at + 1) * of).div_ceil(all).min(of));
            let ((left, right), (top, bottom)) = (span(x, width, image.width), span(y, height, image.height));
            let (mut sum, mut count) = ([0u32; 4], 0);
            for row in top..bottom {
                for color in &image.data[row * image.width + left..row * image.width + right] {
                    let cover = color >> 24;
                    for (channel, sum) in sum.iter_mut().take(3).enumerate() {
                        *sum += (color >> (8 * channel) & 0xff) * cover / 255;
                    }
                    sum[3] += cover;
                    count += 1;
                }
            }
            let part = |channel: usize| sum[channel] / count.max(1) << (8 * channel);
            *pixel = part(0) | part(1) | part(2) | part(3);
        }
        Some(Picture { width, height, pixels })
    }

    /// A line that begins thin and ends under the finger.
    fn trail(&mut self, way: &[Point], color: Color, part: Part) {
        let (wide, high) = (part.right - part.x, part.bottom - part.y);
        let mut cover = vec![0u8; wide * high];
        let count = way.len().max(2) as f32;
        for (place, pair) in way.windows(2).enumerate() {
            let share = (place + 1) as f32 / count;
            let thick = (1.2 + 3.2 * share) * self.scale / 2.0 * 1.4;
            let strong = 90.0 + 140.0 * share;
            let scaled = |at: Point| (at.0 * self.scale - part.x as f32, at.1 * self.scale - part.y as f32);
            let (a, b) = (scaled(pair[0]), scaled(pair[1]));
            let long = (b.0 - a.0).powi(2) + (b.1 - a.1).powi(2);
            let range = |a: f32, b: f32, most: usize| {
                let (from, to) = (a.min(b) - thick - 1.0, a.max(b) + thick + 1.0);
                (from.clamp(0.0, most as f32) as usize, to.clamp(0.0, most as f32) as usize)
            };
            let ((left, right), (top, bottom)) = (range(a.0, b.0, wide), range(a.1, b.1, high));
            for y in top..bottom {
                for x in left..right {
                    let at = (x as f32 + 0.5 - a.0, y as f32 + 0.5 - a.1);
                    let along = if long > 0.0 { ((at.0 * (b.0 - a.0) + at.1 * (b.1 - a.1)) / long).clamp(0.0, 1.0) } else { 0.0 };
                    let off = (at.0 - along * (b.0 - a.0)).hypot(at.1 - along * (b.1 - a.1));
                    let now = ((thick + 0.5 - off).clamp(0.0, 1.0) * strong) as u8;
                    let pixel = &mut cover[y * wide + x];
                    *pixel = (*pixel).max(now);
                }
            }
        }
        for y in 0..high {
            for x in 0..wide {
                let pixel = &mut self.pixels[(part.y + y) * self.width + part.x + x];
                *pixel = mix(*pixel, color, u32::from(cover[y * wide + x]));
            }
        }
    }
}

/// The one glyph that stands for a whole emoji, if the font has it.
fn emoji_glyph(face: &rustybuzz::Face, text: &str) -> Option<GlyphId> {
    let mut buffer = rustybuzz::UnicodeBuffer::new();
    buffer.push_str(text);
    let shaped = rustybuzz::shape(face, &[], buffer);
    let glyphs: Vec<u32> = shaped
        .glyph_infos()
        .iter()
        .zip(shaped.glyph_positions())
        .filter(|(_, place)| place.x_advance > 0)
        .map(|(glyph, _)| glyph.glyph_id)
        .collect();
    match glyphs[..] {
        [glyph] if glyph != 0 => Some(GlyphId(glyph as u16)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::board::{Board, Settings};
    use super::super::layout::height;
    use super::super::typist::Typist;
    use super::super::{emoji, words};
    use super::*;
    use std::time::Instant;

    fn fill(x: f32, color: Color) -> Item {
        Item { area: Rect::new(x, 10.0, 20.0, 20.0), shape: Shape::Fill { color, round: 6.0 } }
    }

    #[test]
    fn colors_are_mixed() {
        assert_eq!(mix(0x102030, 0xffffff, 0), 0x102030);
        assert_eq!(mix(0x102030, 0xfefdfc, 255), 0xfefdfc);
        let half = mix(0x000000, 0xffffff, 128);
        for shift in [0, 8, 16] {
            assert!((126..=129).contains(&(half >> shift & 0xff)), "{half:x}");
        }
    }

    #[test]
    fn only_what_has_changed_is_painted_and_it_looks_as_if_all_was() {
        let back = Item { area: Rect::new(0.0, 0.0, 480.0, 100.0), shape: Shape::Fill { color: 0x101010, round: 0.0 } };
        let mut painter = Painter::new().unwrap();
        painter.resize(960, 200);
        assert_eq!(painter.paint(vec![back.clone(), fill(10.0, 0xff0000), fill(100.0, 0xff)]), [painter.whole()]);
        let next = vec![back.clone(), fill(10.0, 0xff0000), fill(100.0, 0xff00)];
        assert_eq!(painter.paint(next.clone()), [Part { x: 200, y: 20, right: 240, bottom: 60 }]);
        assert!(painter.paint(next.clone()).is_empty());
        let mut other = Painter::new().unwrap();
        other.resize(960, 200);
        other.paint(next);
        assert!(painter.pixels == other.pixels);
        assert_eq!(painter.pixels[40 * 960 + 220], 0xff00);
        // Its corners are round.
        assert_eq!(painter.pixels[20 * 960 + 200], 0x101010);
    }

    #[test]
    fn the_font_has_nearly_every_emoji() {
        let [_, _, list] = words::parts().unwrap();
        let mut fonts = Fonts::load().unwrap();
        let face = fonts.emoji().unwrap();
        let all: Vec<_> = emoji::groups(&list)
            .into_iter()
            .flat_map(|group| group.emoji)
            .flat_map(|emoji| std::iter::once(emoji.text).chain(emoji.tones))
            .collect();
        let missing: Vec<_> = all.iter().filter(|text| emoji_glyph(face, text).is_none()).collect();
        assert!(missing.is_empty(), "{} of {}: {missing:?}", missing.len(), all.len());
    }

    /// Writes pictures of every page: `KEYBOARD_PICTURES=folder cargo test -- --ignored every_page`.
    #[test]
    #[ignore = "makes pictures"]
    fn every_page_as_a_picture() {
        use super::super::{board::Phase, layout::{Page, STRIP}, typist::{Field, Kind}};
        let folder = PathBuf::from(std::env::var_os("KEYBOARD_PICTURES").expect("KEYBOARD_PICTURES names no folder"));
        let [list, next, signs] = words::parts().unwrap();
        let typist = Typist::new(words::Words::new(&list, &next), emoji::by_word(&signs));
        let mut board = Board::new(typist, emoji::groups(&signs), Settings::from_value(&serde_json::Value::Null), true);
        let mut painter = Painter::new().unwrap();
        let mut show = |board: &Board, name: &str| {
            let high = (board.height() * 3.0) as usize;
            painter.resize(1440, high);
            let began = Instant::now();
            let parts = painter.paint(board.scene());
            println!("{name}: {} parts in {:?}", parts.len(), began.elapsed());
            let mut file = format!("P6 1440 {high} 255\n").into_bytes();
            file.extend(painter.pixels.iter().flat_map(|pixel| [(pixel >> 16) as u8, (pixel >> 8) as u8, *pixel as u8]));
            std::fs::write(folder.join(format!("{name}.ppm")), file).unwrap();
        };
        let text = Field { kind: Kind::Text, empty: true, learn: true };
        board.enter_field(text);
        show(&board, "1empty");
        let now = Instant::now();
        let tap = |board: &mut Board, x: f32, y: f32| {
            board.touch(1, Phase::Begin, (x, y), now);
            board.touch(1, Phase::End, (x, y), now);
        };
        for (x, y) in [(216.0, 80.0), (168.0, 145.0), (120.0, 80.0)] {
            tap(&mut board, x, y);
        }
        show(&board, "2typed");
        board.touch(1, Phase::Begin, (120.0, 80.0), now);
        show(&board, "3pressed");
        board.tick(now + std::time::Duration::from_millis(500));
        show(&board, "4held");
        for (name, kind) in [("5number", Kind::Number), ("6password", Kind::Password)] {
            board.enter_field(Field { kind, ..text });
            show(&board, name);
        }
        board.enter_field(text);
        for (name, x, y) in [("7signs", 30.0, 275.0), ("8more", 30.0, 205.0)] {
            tap(&mut board, x, y);
            show(&board, name);
        }
        board.enter_field(text);
        tap(&mut board, 138.0, 275.0);
        show(&board, "9emoji");
        for (name, x) in [("a-editing", 10.0), ("b-habits", 470.0)] {
            board.enter_field(text);
            tap(&mut board, x, 10.0);
            show(&board, name);
        }
        board.enter_field(text);
        board.touch(1, Phase::Begin, (300.0, 145.0), now);
        for step in 0..40 {
            let at = step as f32;
            board.touch(1, Phase::Move, (300.0 - at * 5.0, 145.0 - (at * 0.15).sin() * 50.0), now);
        }
        show(&board, "c-draw");
        let _ = (height(65.0, false), STRIP, Page::Letters);
    }
}
