//! The scrolling grid of stills, for pictures and for albums.

use super::library::Item;
use super::stills::{key_of, SharedStills};
use crate::list::{shorten, Place, Pointer, Press};
use makepad_widgets::*;
use std::path::Path;
use std::sync::Arc;

const GAP: f64 = 4.0;
const CAPTION: f64 = 44.0;

/// A quad with a picture on it, or an empty surface while there is none.
#[derive(Script, ScriptHook)]
#[repr(C)]
pub struct DrawPicture {
    #[deref]
    draw_super: DrawQuad,
    /// Whether there is a picture.
    #[live]
    pub shown: f32,
    /// Quarter turns to the right.
    #[live]
    pub turn: f32,
    #[live]
    pub mirror: f32,
    #[live]
    pub pressed: f32,
    /// The part of the texture that is shown.
    #[live]
    pub from: Vec2f,
    #[live]
    pub span: Vec2f,
}

impl DrawPicture {
    pub fn draw_part(&mut self, cx: &mut Cx2d, rect: Rect, texture: Option<&Texture>, from: Vec2d, span: Vec2d) {
        self.shown = if texture.is_some() { 1.0 } else { 0.0 };
        self.from = from.into();
        self.span = span.into();
        match texture {
            Some(texture) => {
                // Makepad's own copy of the pixels has done its work once they are uploaded.
                if let TextureFormat::VecBGRAu8_32 { data, updated: TextureUpdated::Empty, .. }
                | TextureFormat::VecMipBGRAu8_32 { data, updated: TextureUpdated::Empty, .. } = texture.get_format(cx)
                {
                    *data = None;
                }
                self.draw_vars.set_texture(0, texture);
            }
            None => self.draw_vars.empty_texture(0),
        }
        self.draw_abs(cx, rect);
    }
}

/// The middle of a picture that fills a square.
pub fn middle_square(width: f64, height: f64) -> (Vec2d, Vec2d) {
    let side = width.min(height).max(1.0);
    let span = dvec2(side / width.max(1.0), side / height.max(1.0));
    (dvec2((1.0 - span.x) * 0.5, (1.0 - span.y) * 0.5), span)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tile {
    pub item: Arc<Item>,
    /// A video's length, on the picture.
    pub mark: String,
    /// An album's name and what is in it, below the picture.
    pub caption: Option<(String, String)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    Heading(String),
    /// Tiles, and the place of the first of them among all tiles.
    Tiles(usize, Vec<Tile>),
}

/// Puts tiles in lines, with a heading wherever `heading` changes.
pub fn lines(tiles: Vec<Tile>, columns: usize, heading: impl Fn(&Item) -> Option<String>) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut last = None;
    for (place, tile) in tiles.into_iter().enumerate() {
        let next = heading(&tile.item);
        let begins = place == 0 || next != last;
        if begins {
            if let Some(text) = &next {
                lines.push(Line::Heading(text.clone()));
            }
            last = next;
        }
        match lines.last_mut() {
            Some(Line::Tiles(_, tiles)) if !begins && tiles.len() < columns => tiles.push(tile),
            _ => lines.push(Line::Tiles(place, vec![tile])),
        }
    }
    lines
}

/// One line of stills.
#[derive(Script, ScriptHook, Widget)]
pub struct VisionTiles {
    #[uid]
    uid: WidgetUid,
    #[source]
    source: ScriptObjectRef,
    #[walk]
    walk: Walk,
    #[live]
    layout: Layout,
    #[redraw]
    #[live]
    draw_picture: DrawPicture,
    #[live]
    draw_shade: DrawColor,
    #[live]
    draw_mark: DrawText,
    #[live]
    draw_name: DrawText,
    #[live]
    draw_detail: DrawText,
    #[rust]
    area: Area,
    #[rust]
    tiles: Vec<Tile>,
    #[rust]
    columns: usize,
    #[rust]
    pressed: Option<usize>,
    #[rust]
    stills: Option<SharedStills>,
}

impl VisionTiles {
    fn side(&self, width: f64) -> f64 {
        let columns = self.columns.max(1) as f64;
        ((width - GAP * (columns - 1.0)) / columns).max(1.0)
    }

    /// Which tile of this line is at a point.
    fn at(&self, cx: &Cx, point: Vec2d) -> Option<usize> {
        let rect = self.area.rect(cx);
        if !rect.contains(point) {
            return None;
        }
        let place = ((point.x - rect.pos.x) / (self.side(rect.size.x) + GAP)) as usize;
        (place < self.tiles.len()).then_some(place)
    }
}

impl Widget for VisionTiles {
    fn handle_event(&mut self, _cx: &mut Cx, _event: &Event, _scope: &mut Scope) {}

    fn draw_walk(&mut self, cx: &mut Cx2d, _scope: &mut Scope, mut walk: Walk) -> DrawStep {
        let side = self.side(cx.peek_walk_turtle(walk).size.x);
        let caption = if self.tiles.iter().any(|tile| tile.caption.is_some()) { CAPTION } else { 0.0 };
        walk.height = Size::Fixed(side + caption);
        cx.begin_turtle(walk, self.layout);
        let start = cx.turtle().rect().pos;
        for (place, tile) in self.tiles.iter().enumerate() {
            let key = key_of(&tile.item);
            let texture = self.stills.as_ref().and_then(|stills| {
                let mut stills = stills.borrow_mut();
                let texture = stills.textures.get(&key).cloned();
                if texture.is_none() {
                    stills.wanted.push((key.clone(), tile.item.clone()));
                }
                stills.visible.insert(key);
                texture
            });
            let size = texture
                .as_ref()
                .and_then(|texture| texture.get_format(cx).vec_width_height())
                .unwrap_or((1, 1));
            let (from, span) = middle_square(size.0 as f64, size.1 as f64);
            let rect = Rect { pos: start + dvec2(place as f64 * (side + GAP), 0.0), size: dvec2(side, side) };
            self.draw_picture.pressed = if self.pressed == Some(place) { 1.0 } else { 0.0 };
            self.draw_picture.draw_part(cx, rect, texture.as_ref(), from, span);
            if !tile.mark.is_empty() {
                let text = format!("▶ {}", tile.mark);
                let width = self
                    .draw_mark
                    .layout(cx, 0.0, 0.0, None, false, Align::default(), &text)
                    .size_in_lpxs
                    .width as f64;
                let pos = rect.pos + dvec2(side - width - 12.0, side - 22.0);
                self.draw_shade.draw_abs(cx, Rect { pos, size: dvec2(width + 12.0, 22.0) });
                self.draw_mark.draw_abs(cx, pos + dvec2(6.0, 4.0), &text);
            }
            if let Some((name, detail)) = &tile.caption {
                // About as many letters as fit; the rest would run into the next album.
                let name = shorten(name, (side / 8.0) as usize);
                self.draw_name.draw_abs(cx, rect.pos + dvec2(0.0, side + 4.0), &name);
                self.draw_detail.draw_abs(cx, rect.pos + dvec2(0.0, side + 22.0), detail);
            }
        }
        cx.end_turtle_with_area(&mut self.area);
        DrawStep::done()
    }
}

#[derive(Script, ScriptHook, Widget)]
pub struct VisionGrid {
    #[deref]
    view: View,
    #[rust]
    lines: Vec<Line>,
    #[rust]
    columns: usize,
    #[rust]
    stills: Option<SharedStills>,
    #[rust]
    drawn: Vec<(usize, WidgetRef)>,
    /// The tile under the finger: its line and its place there.
    #[rust]
    pressed: Press<(usize, usize)>,
}

impl VisionGrid {
    pub fn set_stills(&mut self, stills: SharedStills) {
        self.stills = Some(stills);
    }

    pub fn set_lines(&mut self, cx: &mut Cx, lines: Vec<Line>, columns: usize, place: Place) {
        let list = self.view.portal_list(cx, ids!(rows));
        if place == Place::Top {
            list.set_first_id_and_scroll(0, 0.0);
        }
        if self.pressed.on().is_some_and(|place| tile_at(&self.lines, place) != tile_at(&lines, place)) {
            // Another tile has come under the finger.
            self.pressed.clear();
        }
        self.lines = lines;
        self.columns = columns;
        self.view.redraw(cx);
    }

    /// Where the list stands, to return to it.
    pub fn place(&mut self, cx: &mut Cx) -> (usize, f64) {
        let list = self.view.portal_list(cx, ids!(rows));
        (list.first_id(), list.scroll_position())
    }

    pub fn return_to(&mut self, cx: &mut Cx, place: (usize, f64)) {
        self.view.portal_list(cx, ids!(rows)).set_first_id_and_scroll(place.0, place.1);
    }

    /// Returns the tile that was tapped, counted over all lines.
    pub fn follow(&mut self, cx: &mut Cx, pointer: Pointer) -> Option<usize> {
        let before = self.pressed.on();
        let list = self.view.portal_list(cx, ids!(rows));
        let drawn = &self.drawn;
        let tapped = self.pressed.follow(pointer, |at| {
            let ready = !list.was_scrolling() && list.area().rect(cx).contains(at);
            drawn
                .iter()
                .filter(|_| ready)
                .find_map(|(line, row)| Some((*line, row.borrow::<VisionTiles>()?.at(cx, at)?)))
        });
        if self.pressed.on() != before {
            self.view.redraw(cx);
        }
        tile_at(&self.lines, tapped?).map(|(place, _)| place)
    }
}

/// The tile at a line and a place there, with its place among all tiles.
fn tile_at(lines: &[Line], (line, place): (usize, usize)) -> Option<(usize, &Path)> {
    match lines.get(line)? {
        Line::Tiles(first, tiles) => Some((first + place, &tiles.get(place)?.item.path)),
        Line::Heading(_) => None,
    }
}

impl Widget for VisionGrid {
    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        if let Some(stills) = &self.stills {
            let mut stills = stills.borrow_mut();
            stills.wanted.clear();
            stills.visible.clear();
        }
        while let Some(item) = self.view.draw_walk(cx, scope, walk).step() {
            let Some(mut list) = item.borrow_mut::<PortalList>() else {
                continue;
            };
            self.drawn.clear();
            list.set_item_range(cx, 0, self.lines.len());
            while let Some(index) = list.next_visible_item(cx) {
                match self.lines.get(index) {
                    Some(Line::Heading(text)) => {
                        let row = list.item(cx, index, id!(HeadingRow));
                        row.label(cx, ids!(heading)).set_text(cx, text);
                        row.draw_all(cx, &mut Scope::empty());
                    }
                    Some(Line::Tiles(_, tiles)) => {
                        let row = list.item(cx, index, id!(TilesRow));
                        if let Some(mut row) = row.borrow_mut::<VisionTiles>() {
                            if row.tiles != *tiles {
                                row.tiles = tiles.clone();
                            }
                            row.columns = self.columns;
                            row.stills = self.stills.clone();
                            row.pressed =
                                self.pressed.on().filter(|(line, _)| *line == index).map(|(_, place)| place);
                        }
                        row.draw_all(cx, &mut Scope::empty());
                        self.drawn.push((index, row));
                    }
                    None => continue,
                }
            }
        }
        if self.stills.as_ref().is_some_and(|stills| !stills.borrow().wanted.is_empty()) {
            // Vision hands these to its workers when it hears the signal.
            SignalToUI::set_ui_signal();
        }
        DrawStep::done()
    }

    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        self.view.handle_event(cx, event, scope);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn tile(month: u32) -> Tile {
        Tile {
            item: Arc::new(Item {
                path: PathBuf::from("a.jpg"),
                video: false,
                taken: (2026, month, 1, 0, 0, 0),
                size: 1,
                changed: 1,
            }),
            mark: String::new(),
            caption: None,
        }
    }

    #[test]
    fn every_month_starts_a_new_line_and_places_go_on() {
        let tiles = [12, 12, 12, 12, 11].map(tile).to_vec();
        let lines = lines(tiles, 3, |item| Some(item.taken.1.to_string()));
        let shape: Vec<_> = lines
            .iter()
            .map(|line| match line {
                Line::Heading(text) => (text.as_str(), 0, 0),
                Line::Tiles(first, tiles) => ("", *first, tiles.len()),
            })
            .collect();
        assert_eq!(shape, [("12", 0, 0), ("", 0, 3), ("", 3, 1), ("11", 0, 0), ("", 4, 1)]);
    }

    #[test]
    fn a_tile_is_found_by_its_line() {
        let lines = lines([12, 11, 10].map(tile).to_vec(), 2, |item| Some(item.taken.1.to_string()));
        assert_eq!(tile_at(&lines, (3, 0)), Some((1, Path::new("a.jpg"))));
        assert_eq!([(0, 0), (3, 1), (9, 0)].map(|place| tile_at(&lines, place)), [None; 3]);
    }

    #[test]
    fn lines_without_headings_are_full() {
        let lines = lines([12, 11, 10].map(tile).to_vec(), 2, |_| None);
        assert!(matches!(&lines[..], [Line::Tiles(0, two), Line::Tiles(2, one)] if two.len() == 2 && one.len() == 1));
    }

    #[test]
    fn a_square_is_cut_from_the_middle() {
        assert_eq!(middle_square(400.0, 200.0), (dvec2(0.25, 0.0), dvec2(0.5, 1.0)));
        assert_eq!(middle_square(100.0, 400.0), (dvec2(0.0, 0.375), dvec2(1.0, 0.25)));
    }
}
