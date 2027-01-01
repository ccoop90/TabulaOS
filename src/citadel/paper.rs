//! Pages on screen, one below the other. They slide and grow under the fingers, and are painted anew,
//! as sharp as the screen is, when these have let go.

use crate::list::{Pointer, TAP_DISTANCE};
use crate::pinch::Listener;
use crate::vision::grid::DrawPicture;
use crate::vision::stills::free;
use makepad_widgets::*;
use std::collections::BTreeMap;
use std::time::Instant;

const MOST_ZOOM: f64 = 8.0;
const TAP_ZOOM: f64 = 2.5;
const DOUBLE_TAP: f64 = 0.28;
const DOUBLE_TAP_DISTANCE: f64 = 48.0;
const GAP: f64 = 8.0;
/// How much of its speed the paper keeps from one picture to the next.
const SLOWING: f64 = 0.96;
const STOPPED: f64 = 0.4;
/// Pages further away than this are forgotten: each takes ten megabytes.
const KEPT: usize = 2;
const MOST_PIXELS: f64 = 1440.0;
/// What is painted more sharply is a little larger than the screen.
const MARGIN: f64 = 0.15;
/// How wide the edge is where a finger leafs through a long document.
const EDGE: f64 = 30.0;

const WHITE: Vec4 = vec4(1.0, 1.0, 1.0, 1.0);
const MARK: Vec4 = vec4(0.42, 0.31, 0.13, 0.5);
const CHOSEN: Vec4 = vec4(0.83, 0.5, 0.1, 0.6);
const QUIET: Vec4 = vec4(0.5, 0.51, 0.54, 1.0);
const AMBER: Vec4 = vec4(212.0 / 255.0, 154.0 / 255.0, 66.0 / 255.0, 1.0);

/// A part of a page that is so many pixels wide: left, top, width and height in these pixels.
pub type Part = (usize, usize, usize, usize);

/// What the painter should paint next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Want {
    pub page: usize,
    pub width: usize,
    pub part: Option<Part>,
}

/// Where a word was found: the page, and its place as a part of that.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mark {
    pub page: usize,
    pub rect: Rect,
}

/// How the pages lie: their sizes for a screen that is so wide, and where they begin.
#[derive(Clone, Debug, Default, PartialEq)]
struct Pages {
    wide: f64,
    /// Top and height.
    places: Vec<(f64, f64)>,
    high: f64,
}

impl Pages {
    fn new(sizes: &[(f64, f64)], wide: f64) -> Self {
        let mut top = 0.0;
        let places = sizes.iter().map(|(width, height)| {
            let high = wide * height / width;
            top += high + GAP;
            (top - high - GAP, high)
        }).collect();
        Self { wide, places, high: (top - GAP).max(0.0) }
    }

    /// The pages between two heights.
    fn between(&self, from: f64, to: f64) -> std::ops::Range<usize> {
        let first = self.places.partition_point(|(top, high)| top + high + GAP <= from);
        let last = self.places.partition_point(|(top, _)| *top < to);
        first.min(self.places.len())..last.max(first.min(self.places.len()))
    }
}

/// What is seen: the point of the paper in the upper left corner, and how large it is.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Look {
    zoom: f64,
    at: Vec2d,
}

impl Default for Look {
    fn default() -> Self {
        Self { zoom: 1.0, at: Vec2d::default() }
    }
}

impl Look {
    /// Zooms so that what lies under a point of the screen stays there.
    fn zoomed(self, zoom: f64, point: Vec2d) -> Self {
        let zoom = zoom.clamp(1.0, MOST_ZOOM);
        Self { zoom, at: self.at + point / self.zoom - point / zoom }
    }

    fn moved(self, way: Vec2d) -> Self {
        Self { at: self.at - way / self.zoom, ..self }
    }

    fn kept_on(self, pages: &Pages, screen: Vec2d) -> Self {
        let seen = screen / self.zoom;
        // A short document stands in the middle.
        let spare = (pages.high - seen.y).min(0.0) * 0.5;
        let y = if spare < 0.0 { spare } else { self.at.y.clamp(0.0, pages.high - seen.y) };
        Self { at: dvec2(self.at.x.clamp(0.0, (pages.wide - seen.x).max(0.0)), y), ..self }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Finger {
    #[default]
    Up,
    Resting { start: Vec2d, second: bool },
    Moving { at: Vec2d, locked: bool },
    Zooming { start: Vec2d, look: Look },
    Leafing,
}

/// A page as it was painted.
struct Sheet {
    texture: Texture,
    width: usize,
}

/// A part of a page, painted for the zoom at that time.
struct Sharp {
    want: Want,
    high: f64,
    texture: Texture,
}

#[derive(Script, ScriptHook, Widget)]
pub struct CitadelPaper {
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
    draw_blank: DrawColor,
    #[live]
    draw_page: DrawPicture,
    #[live]
    draw_mark: DrawColor,
    #[rust]
    sizes: Vec<(f64, f64)>,
    #[rust]
    pages: Pages,
    #[rust]
    sheets: BTreeMap<usize, Sheet>,
    #[rust]
    sharp: Vec<Sharp>,
    /// Pages that could not be painted.
    #[rust]
    blank: Vec<usize>,
    #[rust]
    look: Look,
    #[rust]
    finger: Finger,
    #[rust]
    speed: Vec2d,
    #[rust]
    frame: NextFrame,
    #[rust]
    last_tap: Option<(Instant, Vec2d)>,
    /// Two fingers: how far apart they were, where their middle was, and what was shown then.
    #[rust]
    pinch: Option<(f64, Vec2d, Look)>,
    #[rust]
    fingers: Option<Listener>,
    /// Pixels for each point.
    #[rust(1.0)]
    density: f64,
    #[rust]
    marks: Vec<Mark>,
    #[rust]
    chosen: usize,
}

impl CitadelPaper {
    /// Takes another document, or none. `keep` stays at the place, for one that was written anew.
    pub fn show(&mut self, cx: &mut Cx, sizes: Vec<(f64, f64)>, keep: bool) {
        self.forget(cx);
        self.sizes = sizes;
        self.pages = Pages::default();
        self.marks.clear();
        self.blank.clear();
        if !keep {
            self.look = Look::default();
        }
        self.speed = Vec2d::default();
        self.area.redraw(cx);
    }

    /// Lets go of the pictures, which are large.
    pub fn forget(&mut self, cx: &mut Cx) {
        for texture in std::mem::take(&mut self.sheets).into_values().map(|sheet| sheet.texture).chain(self.sharp.drain(..).map(|sharp| sharp.texture)) {
            free(cx, &texture);
        }
        self.finger = Finger::Up;
        (self.pinch, self.fingers) = (None, None);
    }

    /// The page in the middle of the screen, counted from 1, and how many there are.
    pub fn place(&self, cx: &Cx) -> (usize, usize) {
        let middle = self.look.at.y + self.area.rect(cx).size.y * 0.5 / self.look.zoom;
        let page = self.pages.places.partition_point(|(top, _)| *top <= middle).max(1);
        (page, self.sizes.len())
    }

    pub fn set_marks(&mut self, cx: &mut Cx, marks: Vec<Mark>) {
        self.marks = marks;
        self.area.redraw(cx);
    }

    /// Goes to one of the places that were found.
    pub fn go_to_mark(&mut self, cx: &mut Cx, chosen: usize) {
        let Some(mark) = self.marks.get(chosen) else { return };
        let Some((top, high)) = self.pages.places.get(mark.page) else { return };
        self.chosen = chosen;
        let seen = self.area.rect(cx).size / self.look.zoom;
        let at = dvec2((mark.rect.pos.x + mark.rect.size.x * 0.5) * self.pages.wide, top + mark.rect.pos.y * high);
        self.look.at = at - dvec2(seen.x * 0.5, seen.y * 0.3);
        self.speed = Vec2d::default();
        self.settle(cx);
    }

    /// The first mark that is not above the screen.
    pub fn next_mark(&self) -> usize {
        let below = |mark: &Mark| self.pages.places.get(mark.page).is_some_and(|(top, high)| top + mark.rect.pos.y * high >= self.look.at.y);
        self.marks.iter().position(below).unwrap_or(0)
    }

    fn settle(&mut self, cx: &mut Cx) {
        self.look = self.look.kept_on(&self.pages, self.area.rect(cx).size);
        self.area.redraw(cx);
    }

    fn resting(&self) -> bool {
        self.pinch.is_none() && matches!(self.finger, Finger::Up | Finger::Resting { .. }) && self.speed.length() <= STOPPED
    }

    /// What is missing most on screen now.
    pub fn want(&mut self, cx: &mut Cx) -> Option<Want> {
        let screen = self.area.rect(cx).size;
        if self.pages.places.is_empty() || screen.y < 1.0 {
            return None;
        }
        let wide = |zoom: f64| (self.pages.wide * zoom * self.density).round() as usize;
        let width = wide(1.0).min(MOST_PIXELS as usize);
        let seen = self.pages.between(self.look.at.y, self.look.at.y + screen.y / self.look.zoom);
        let near = seen.start.saturating_sub(KEPT)..(seen.end + KEPT).min(self.sizes.len());
        for page in self.sheets.keys().copied().filter(|page| !near.contains(page)).collect::<Vec<_>>() {
            if let Some(sheet) = self.sheets.remove(&page) {
                free(cx, &sheet.texture);
            }
        }
        let missing = |page: &usize| self.sheets.get(page).is_none_or(|sheet| sheet.width != width) && !self.blank.contains(page);
        if let Some(page) = seen.clone().find(missing) {
            return Some(Want { page, width, part: None });
        }
        if !self.resting() {
            return None;
        }
        if wide(self.look.zoom) as f64 > width as f64 * 1.1 {
            let width = wide(self.look.zoom);
            let (sizes, pages, look) = (&self.sizes, &self.pages, self.look);
            let wanted = seen.clone().filter(|page| !self.blank.contains(page)).filter_map(|page| {
                let scale = look.zoom * self.density;
                let (top, high) = pages.places[page];
                let whole = (width, ((width as f64 * sizes[page].1 / sizes[page].0).round() as usize).max(1));
                let from = dvec2(look.at.x * scale, (look.at.y - top).max(0.0) * scale);
                let to = dvec2((look.at.x + screen.x / look.zoom) * scale, (look.at.y + screen.y / look.zoom - top).min(high) * scale);
                Some((page, whole, from, to))
            });
            for (page, whole, from, to) in wanted.collect::<Vec<_>>() {
                let there = self.sharp.iter().any(|sharp| sharp.want.page == page && sharp.want.width == width && sharp.want.part.is_some_and(|(left, top, wide, high)| {
                    left as f64 <= from.x + 1.0 && top as f64 <= from.y + 1.0
                        && (left + wide) as f64 >= to.x.min(whole.0 as f64) - 1.0 && (top + high) as f64 >= to.y.min(whole.1 as f64) - 1.0
                }));
                if there {
                    continue;
                }
                let spare = (to - from) * MARGIN;
                let (left, top) = ((from.x - spare.x).max(0.0) as usize, (from.y - spare.y).max(0.0) as usize);
                let (right, bottom) = (((to.x + spare.x).ceil() as usize).min(whole.0), ((to.y + spare.y).ceil() as usize).min(whole.1));
                if right > left && bottom > top {
                    return Some(Want { page, width, part: Some((left, top, right - left, bottom - top)) });
                }
            }
        }
        near.clone().find(missing).map(|page| Want { page, width, part: None })
    }

    /// Takes what the painter has painted. The pixels are blue, green, red and alpha.
    pub fn take(&mut self, cx: &mut Cx, want: Want, width: usize, height: usize, bytes: &[u8]) {
        if bytes.len() != width * height * 4 || bytes.is_empty() || want.page >= self.sizes.len() {
            return self.fail(cx, want.page);
        }
        let data: Vec<u32> = bytes.chunks_exact(4).map(|pixel| u32::from_le_bytes([pixel[0], pixel[1], pixel[2], pixel[3]])).collect();
        let texture = Texture::new_with_format(cx, TextureFormat::VecBGRAu8_32 { width, height, data: Some(data), updated: TextureUpdated::Full });
        let old: Vec<_> = if want.part.is_some() {
            let old = self.sharp.extract_if(.., |sharp| sharp.want.page == want.page || sharp.want.width != want.width).map(|sharp| sharp.texture).collect();
            let high = want.width as f64 * self.sizes[want.page].1 / self.sizes[want.page].0;
            self.sharp.push(Sharp { want, high, texture });
            old
        } else {
            self.sheets.insert(want.page, Sheet { texture, width: want.width }).map(|sheet| sheet.texture).into_iter().collect()
        };
        for texture in old {
            free(cx, &texture);
        }
        self.area.redraw(cx);
    }

    pub fn fail(&mut self, cx: &mut Cx, page: usize) {
        self.blank.push(page);
        self.area.redraw(cx);
    }

    /// Follows two fingers, which zoom and move the paper.
    pub fn follow_fingers(&mut self, cx: &mut Cx) {
        if self.fingers.is_none() {
            self.fingers = Listener::start();
        }
        let fingers = self.fingers.as_ref().map(Listener::fingers).unwrap_or_default();
        let [a, b] = fingers[..] else {
            if self.pinch.take().is_some() {
                self.area.redraw(cx);
            }
            return;
        };
        let rect = self.area.rect(cx);
        let point = |at: (f64, f64)| dvec2(at.0 / self.density, at.1 / self.density);
        let (a, b) = (point(a), point(b));
        let (apart, middle) = ((a - b).length().max(24.0), (a + b) * 0.5 - rect.pos);
        let Some((before, start, look)) = self.pinch else {
            if rect.contains(a) && rect.contains(b) {
                self.pinch = Some((apart, middle, self.look));
                // What the first finger was about to do does not count any more.
                (self.finger, self.last_tap, self.speed) = (Finger::Up, None, Vec2d::default());
            }
            return;
        };
        self.look = look.zoomed(look.zoom * apart / before, start).moved(middle - start);
        self.settle(cx);
    }

    fn leaf_to(&mut self, cx: &mut Cx, at: Vec2d) {
        let rect = self.area.rect(cx);
        let part = ((at.y - rect.pos.y) / rect.size.y).clamp(0.0, 1.0);
        self.look.at.y = part * (self.pages.high - rect.size.y / self.look.zoom);
        self.settle(cx);
    }

    fn is_long(&self, screen: Vec2d) -> bool {
        self.pages.high * self.look.zoom > screen.y * 3.0
    }

    pub fn follow(&mut self, cx: &mut Cx, pointer: Pointer) {
        let rect = self.area.rect(cx);
        match pointer {
            Pointer::Down(at) if rect.contains(at) => {
                let second = self.last_tap.take().is_some_and(|(when, place)| {
                    when.elapsed().as_secs_f64() < DOUBLE_TAP && (at - place).length() < DOUBLE_TAP_DISTANCE
                });
                self.speed = Vec2d::default();
                self.finger = if at.x > rect.pos.x + rect.size.x - EDGE && self.is_long(rect.size) {
                    Finger::Leafing
                } else {
                    Finger::Resting { start: at, second }
                };
            }
            Pointer::Down(_) => {}
            Pointer::Move(at) => match self.finger {
                Finger::Resting { start, second } if (at - start).length() > TAP_DISTANCE => {
                    let way = at - start;
                    self.finger = if second {
                        Finger::Zooming { start, look: self.look }
                    } else {
                        // Reading down the page does not push it aside.
                        Finger::Moving { at, locked: way.y.abs() > way.x.abs() * 2.0 }
                    };
                }
                Finger::Moving { at: before, locked } => {
                    let way = if locked { dvec2(0.0, at.y - before.y) } else { at - before };
                    self.finger = Finger::Moving { at, locked };
                    self.speed = self.speed * 0.5 + way * 0.5;
                    self.look = self.look.moved(way);
                    self.settle(cx);
                }
                Finger::Zooming { start, look } => {
                    self.look = look.zoomed(look.zoom * ((at.y - start.y) / 140.0).exp(), start - rect.pos);
                    self.settle(cx);
                }
                Finger::Leafing => self.leaf_to(cx, at),
                _ => {}
            },
            Pointer::Up(at) => match std::mem::take(&mut self.finger) {
                Finger::Resting { second: true, .. } => {
                    let zoom = if self.look.zoom > 1.05 { 1.0 } else { TAP_ZOOM };
                    self.look = self.look.zoomed(zoom, at - rect.pos);
                    self.settle(cx);
                }
                Finger::Resting { .. } => self.last_tap = Some((Instant::now(), at)),
                Finger::Moving { .. } => self.frame = cx.new_next_frame(),
                _ => self.area.redraw(cx),
            },
            Pointer::Cancel => self.finger = Finger::Up,
        }
    }

    /// Whether a finger moves the paper aside, so that this is not a swipe back.
    pub fn holding(&self) -> bool {
        self.pinch.is_some() || self.finger == Finger::Leafing || matches!(self.finger, Finger::Zooming { .. })
            || self.look.zoom > 1.0 && matches!(self.finger, Finger::Moving { .. })
    }

    pub fn pass_time(&mut self, cx: &mut Cx, event: &Event) {
        if self.frame.is_event(event).is_some() && self.finger == Finger::Up {
            if self.speed.length() > STOPPED {
                self.look = self.look.moved(self.speed);
                self.speed = self.speed * SLOWING;
                self.frame = cx.new_next_frame();
            } else {
                self.speed = Vec2d::default();
            }
            self.settle(cx);
        }
        if let Event::Scroll(wheel) = event {
            let rect = self.area.rect(cx);
            if rect.contains(wheel.abs) {
                self.look = if wheel.modifiers.control {
                    self.look.zoomed(self.look.zoom * (-wheel.scroll.y / 300.0).exp(), wheel.abs - rect.pos)
                } else {
                    self.look.moved(-wheel.scroll)
                };
                self.settle(cx);
            }
        }
    }

    /// Draws a part of a page, and of that only what is on screen.
    fn draw_part(&mut self, cx: &mut Cx2d, screen: Rect, whole: Rect, texture: &Texture) {
        let from = dvec2(whole.pos.x.max(screen.pos.x), whole.pos.y.max(screen.pos.y));
        let (end, edge) = (whole.pos + whole.size, screen.pos + screen.size);
        let size = dvec2(end.x.min(edge.x), end.y.min(edge.y)) - from;
        if size.x > 0.0 && size.y > 0.0 {
            let part = |at: Vec2d| dvec2(at.x / whole.size.x, at.y / whole.size.y);
            self.draw_page.draw_part(cx, Rect { pos: from, size }, Some(texture), part(from - whole.pos), part(size));
        }
    }
}

impl Widget for CitadelPaper {
    fn draw_walk(&mut self, cx: &mut Cx2d, _scope: &mut Scope, walk: Walk) -> DrawStep {
        cx.begin_turtle(walk, self.layout);
        let screen = cx.turtle().rect();
        self.density = cx.current_dpi_factor();
        if (self.pages.wide - screen.size.x).abs() > 0.5 && screen.size.x > 1.0 {
            self.pages = Pages::new(&self.sizes, screen.size.x);
        }
        self.look = self.look.kept_on(&self.pages, screen.size);
        let (look, density) = (self.look, self.density);
        // On whole pixels, so that letters stay sharp.
        let exact = |at: f64| (at * density).round() / density;
        let places: Vec<_> = self.pages.between(look.at.y, look.at.y + screen.size.y / look.zoom).map(|page| {
            let (top, high) = self.pages.places[page];
            let pos = screen.pos + (dvec2(0.0, top) - look.at) * look.zoom;
            (page, Rect { pos: dvec2(exact(pos.x), exact(pos.y)), size: dvec2(self.pages.wide, high) * look.zoom })
        }).collect();
        for (page, rect) in &places {
            match self.sheets.get(page).map(|sheet| sheet.texture.clone()) {
                Some(texture) => self.draw_part(cx, screen, *rect, &texture),
                None => {
                    self.draw_blank.color = if self.blank.contains(page) { QUIET } else { WHITE };
                    self.draw_blank.draw_abs(cx, *rect);
                }
            }
        }
        for (page, rect) in &places {
            let sharp = self.sharp.iter().find(|sharp| sharp.want.page == *page).and_then(|sharp| {
                let (left, top, wide, high) = sharp.want.part?;
                let scale = dvec2(rect.size.x / sharp.want.width as f64, rect.size.y / sharp.high);
                let pos = rect.pos + dvec2(left as f64 * scale.x, top as f64 * scale.y);
                Some((Rect { pos, size: dvec2(wide as f64 * scale.x, high as f64 * scale.y) }, sharp.texture.clone()))
            });
            if let Some((part, texture)) = sharp.filter(|_| look.zoom > 1.05) {
                self.draw_part(cx, screen, part, &texture);
            }
        }
        for (page, rect) in &places {
            for (number, mark) in self.marks.iter().enumerate().filter(|(_, mark)| mark.page == *page) {
                self.draw_mark.color = if number == self.chosen { CHOSEN } else { MARK };
                let pos = rect.pos + dvec2(mark.rect.pos.x * rect.size.x, mark.rect.pos.y * rect.size.y);
                self.draw_mark.draw_abs(cx, Rect { pos, size: dvec2(mark.rect.size.x * rect.size.x, mark.rect.size.y * rect.size.y) });
            }
        }
        if self.is_long(screen.size) {
            let held = self.finger == Finger::Leafing;
            let part = look.at.y / (self.pages.high - screen.size.y / look.zoom).max(1.0);
            let wide = if held { 8.0 } else { 4.0 };
            self.draw_mark.color = if held { AMBER } else { QUIET };
            let pos = screen.pos + dvec2(screen.size.x - wide - 2.0, (screen.size.y - 56.0) * part.clamp(0.0, 1.0));
            self.draw_mark.draw_abs(cx, Rect { pos, size: dvec2(wide, 56.0) });
        }
        cx.end_turtle_with_area(&mut self.area);
        DrawStep::done()
    }

    fn handle_event(&mut self, _cx: &mut Cx, _event: &Event, _scope: &mut Scope) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Vec2d = Vec2d { x: 400.0, y: 800.0 };

    #[test]
    fn pages_lie_one_below_the_other() {
        let pages = Pages::new(&[(100.0, 200.0), (200.0, 100.0), (100.0, 100.0)], 400.0);
        assert_eq!(pages.places, [(0.0, 800.0), (808.0, 200.0), (1016.0, 400.0)]);
        assert_eq!(pages.high, 1416.0);
        assert_eq!(pages.between(0.0, 800.0), 0..1);
        assert_eq!(pages.between(700.0, 1020.0), 0..3);
        assert_eq!(pages.between(809.0, 900.0), 1..2);
        assert_eq!(pages.between(5000.0, 6000.0), 3..3);
        assert_eq!(Pages::new(&[], 400.0).between(0.0, 800.0), 0..0);
    }

    #[test]
    fn zooming_keeps_the_point_under_the_finger() {
        let look = Look { zoom: 1.5, at: dvec2(10.0, 300.0) };
        let point = dvec2(120.0, 500.0);
        let below = |look: Look| look.at + point / look.zoom;
        assert!((below(look) - below(look.zoomed(3.0, point))).length() < 1e-9);
        assert_eq!((look.zoomed(99.0, point).zoom, look.zoomed(0.1, point).zoom), (MOST_ZOOM, 1.0));
    }

    #[test]
    fn the_paper_does_not_leave_the_screen() {
        let pages = Pages::new(&[(100.0, 200.0), (100.0, 200.0)], 400.0);
        let kept = |zoom, x, y| Look { zoom, at: dvec2(x, y) }.kept_on(&pages, SCREEN).at;
        assert_eq!(kept(1.0, 50.0, 9000.0), dvec2(0.0, 808.0));
        assert_eq!(kept(2.0, 900.0, -5.0), dvec2(200.0, 0.0));
        // One short page stands in the middle.
        let short = Pages::new(&[(200.0, 100.0)], 400.0);
        assert_eq!(Look::default().kept_on(&short, SCREEN).at, dvec2(0.0, -300.0));
    }
}
