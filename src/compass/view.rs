//! The map on screen: a painted picture that slides under the finger until the next one is ready.

use super::draw::{Job, Line, Painter, Picture, View, LEAST_ZOOM, MOST_ZOOM};
use super::pinch::Listener;
use super::region::{Bounds, Region, Spot};
use super::tiles;
use crate::list::{Pointer, TAP_DISTANCE};
use crate::vision::grid::DrawPicture;
use crate::vision::stills::free;
use makepad_widgets::*;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::Instant;

const DOUBLE_TAP: f64 = 0.28;
const DOUBLE_TAP_DISTANCE: f64 = 48.0;
/// The picture is this much larger than the screen in both directions, to have something to slide.
const LARGER: f64 = 1.3;
/// More pixels than this across the screen cost time and are not seen.
const MOST_PIXELS: f64 = 1080.0;
const MARKER: f64 = 44.0;
const PIN: f64 = 28.0;

enum Order {
    Regions(Arc<Vec<Region>>),
    Paint(Job),
}

/// Where the user is, as it is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Marker {
    pub spot: Spot,
    pub accuracy: f64,
    pub heading: Option<f64>,
    /// The position is old.
    pub stale: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MapAction {
    /// A tap, and how many metres a fingertip covers there.
    Tap { spot: Spot, reach: f64, zoom: f64 },
    /// The user has moved the map.
    Moved,
}

#[derive(Script, ScriptHook)]
#[repr(C)]
pub struct DrawMarker {
    #[deref]
    draw_super: DrawQuad,
    /// Clockwise, in radians.
    #[live]
    pub turn: f32,
    #[live]
    pub arrow: f32,
    #[live]
    pub stale: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Finger {
    #[default]
    Up,
    Resting { start: Vec2d, view: View, second: bool },
    Panning { start: Vec2d, view: View },
    Zooming { start: Vec2d, view: View },
}

impl Default for View {
    fn default() -> Self {
        Self { x: 0.5, y: 0.36, zoom: LEAST_ZOOM, turn: 0.0 }
    }
}

impl View {
    /// Zooms so that the place under the finger stays there. `point` is seen from the middle.
    fn zoomed(self, zoom: f64, point: (f64, f64)) -> Self {
        let place = self.place(point);
        let mut view = Self { zoom: zoom.clamp(LEAST_ZOOM, MOST_ZOOM), ..self };
        let now = view.place(point);
        view.x += place.0 - now.0;
        view.y += place.1 - now.1;
        view.kept()
    }

    fn panned(self, way: Vec2d) -> Self {
        let (x, y) = self.place((-way.x, -way.y));
        Self { x, y, ..self }.kept()
    }

    /// Puts a place this far below the middle.
    fn aimed(self, spot: Spot, below: f64) -> Self {
        let (x, y) = spot.world();
        let (x, y) = Self { x, y, ..self }.place((0.0, -below));
        Self { x, y, ..self }.kept()
    }

    fn kept(self) -> Self {
        Self { x: self.x.clamp(0.0, 1.0), y: self.y.clamp(0.0, 1.0), ..self }
    }

    /// Whether a picture of this view, in that size, still fills the screen after it has become `now`.
    fn covers(&self, size: (f64, f64), now: &View, screen: Vec2d) -> bool {
        let scale = (now.zoom - self.zoom).exp2();
        let (x, y) = now.offset((self.x, self.y));
        x.abs() + screen.x / 2.0 <= size.0 * scale / 2.0 + 0.5 && y.abs() + screen.y / 2.0 <= size.1 * scale / 2.0 + 0.5
    }
}

struct Shown {
    view: View,
    size: (f64, f64),
    texture: Texture,
}

#[derive(Script, ScriptHook, Widget)]
pub struct CompassMap {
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
    draw_ground: DrawColor,
    #[live]
    draw_picture: DrawPicture,
    #[live]
    draw_reach: DrawQuad,
    #[live]
    draw_marker: DrawMarker,
    #[live]
    draw_pin: DrawQuad,
    #[rust]
    view: View,
    /// What is up in the next picture. The one on screen cannot be turned.
    #[rust]
    turn: f64,
    /// The place that is shown, and how far below the middle, until the user moves the map.
    #[rust]
    aim: Option<(Spot, f64)>,
    #[rust]
    fitting: Option<Bounds>,
    #[rust]
    shown: Option<Shown>,
    #[rust]
    orders: Option<Sender<Order>>,
    #[rust]
    pictures: Option<Receiver<Picture>>,
    /// A picture is on its way.
    #[rust]
    waiting: bool,
    /// What is on the map has changed since the last picture was asked for.
    #[rust]
    changed: bool,
    /// Whether the live map is shown, and the tiles of it that were missing in the last picture.
    #[rust]
    live: bool,
    #[rust]
    wanted: Option<Vec<tiles::Key>>,
    /// Two fingers: how far apart they were, where their middle was, and what was shown then.
    #[rust]
    pinch: Option<(f64, (f64, f64), View)>,
    #[rust]
    fingers: Option<Listener>,
    /// Pixels for each point.
    #[rust(1.0)]
    density: f64,
    #[rust]
    light: bool,
    #[rust]
    lines: Arc<Vec<Line>>,
    #[rust]
    marker: Option<Marker>,
    #[rust]
    pins: Vec<Spot>,
    #[rust]
    finger: Finger,
    #[rust]
    last_tap: Option<(Instant, Vec2d)>,
    #[rust]
    tap_timer: Timer,
}

fn paint(folder: PathBuf, orders: Receiver<Order>, pictures: Sender<Picture>) {
    let mut painter = Painter::new(Arc::default(), folder);
    while let Ok(mut order) = orders.recv() {
        let mut job = None;
        loop {
            match order {
                Order::Regions(regions) => painter.set_regions(regions),
                // Only the last view counts.
                Order::Paint(next) => job = Some(next),
            }
            match orders.try_recv() {
                Ok(next) => order = next,
                Err(_) => break,
            }
        }
        if let Some(picture) = job.and_then(|job| painter.paint(&job)) {
            if pictures.send(picture).is_err() {
                return;
            }
            SignalToUI::set_ui_signal();
        }
    }
}

impl CompassMap {
    /// Takes the maps that are on the phone. The tiles of the live one are kept in `folder`.
    pub fn set_regions(&mut self, cx: &mut Cx, regions: Arc<Vec<Region>>, folder: PathBuf) -> Result<(), String> {
        if self.orders.is_none() {
            let (orders, receiver) = mpsc::channel();
            let (sender, pictures) = mpsc::channel();
            std::thread::Builder::new()
                .name("compass-painter".to_string())
                .spawn(move || paint(folder, receiver, sender))
                .map_err(|error| format!("The map cannot be painted: {error}"))?;
            self.orders = Some(orders);
            self.pictures = Some(pictures);
        }
        self.send(Order::Regions(regions));
        self.change(cx);
        Ok(())
    }

    fn send(&mut self, order: Order) {
        if self.orders.as_ref().is_some_and(|orders| orders.send(order).is_err()) {
            self.orders = None;
            self.waiting = false;
        }
    }

    fn change(&mut self, cx: &mut Cx) {
        self.changed = true;
        self.area.redraw(cx);
    }

    pub fn set_live(&mut self, cx: &mut Cx, live: bool) {
        if self.live != live {
            self.live = live;
            self.change(cx);
        }
    }

    /// Tiles have come.
    pub fn look_again(&mut self, cx: &mut Cx) {
        if self.live {
            self.change(cx);
        }
    }

    /// The tiles that the last picture lacked. Told once for each picture.
    pub fn take_wanted(&mut self) -> Option<Vec<tiles::Key>> {
        self.wanted.take()
    }

    /// Shows a part of the world at once, before anything else is known.
    pub fn begin_at(&mut self, cx: &mut Cx, spot: Spot, zoom: f64) {
        self.aim = None;
        self.view = View { zoom: zoom.clamp(LEAST_ZOOM, MOST_ZOOM), turn: 0.0, ..self.view }.aimed(spot, 0.0);
        self.change(cx);
    }

    pub fn set_light(&mut self, cx: &mut Cx, light: bool) {
        if self.light != light {
            self.light = light;
            self.change(cx);
        }
    }

    pub fn set_lines(&mut self, cx: &mut Cx, lines: Vec<Line>) {
        let same = self.lines.len() == lines.len()
            && self.lines.iter().zip(&lines).all(|(a, b)| a.ink == b.ink && (Arc::ptr_eq(&a.spots, &b.spots) || a.spots == b.spots));
        if !same {
            self.lines = Arc::new(lines);
            self.change(cx);
        }
    }

    pub fn set_marker(&mut self, cx: &mut Cx, marker: Option<Marker>) {
        if self.marker != marker {
            self.marker = marker;
            self.area.redraw(cx);
        }
    }

    pub fn set_pins(&mut self, cx: &mut Cx, pins: Vec<Spot>) {
        if self.pins != pins {
            self.pins = pins;
            self.area.redraw(cx);
        }
    }

    pub fn view(&self) -> View {
        self.view
    }

    /// What is up, or will be in the next picture.
    pub fn turn(&self) -> f64 {
        self.turn
    }

    pub fn middle(&self) -> Spot {
        Spot::from_world(self.view.x, self.view.y)
    }

    fn rect(&self, cx: &Cx) -> Rect {
        self.area.rect(cx)
    }

    /// Shows a place, this many points below the middle of the map.
    pub fn go_to(&mut self, cx: &mut Cx, spot: Spot, zoom: f64, turn: f64, below: f64) {
        (self.turn, self.aim, self.fitting) = (turn, Some((spot, below)), None);
        // The picture that is there can be moved, but not turned. The place has its place all the same.
        let turn = self.shown.as_ref().map_or(turn, |shown| shown.view.turn);
        let view = View { zoom: zoom.clamp(LEAST_ZOOM, MOST_ZOOM), turn, ..self.view }.aimed(spot, below);
        if self.view != view {
            self.view = view;
            self.area.redraw(cx);
        }
    }

    /// Shows a whole area as soon as the map has its size.
    pub fn fit(&mut self, cx: &mut Cx, bounds: Bounds) {
        self.fitting = Some(bounds);
        self.area.redraw(cx);
    }

    fn fit_now(&mut self, bounds: Bounds, screen: Vec2d) {
        let (width, height) = ((screen.x - 64.0).max(100.0), (screen.y - 64.0).max(100.0));
        let (from, to) = (bounds.from.world(), bounds.to.world());
        let zoom = |points: f64, part: f64| (points / 256.0 / part.max(1e-9)).log2();
        let zoom = zoom(width, to.0 - from.0).min(zoom(height, to.1 - from.1)).clamp(LEAST_ZOOM, 17.0);
        let middle = ((from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0);
        (self.turn, self.aim) = (0.0, None);
        self.view = View { x: middle.0, y: middle.1, zoom, turn: self.view.turn };
    }

    pub fn zoom_by(&mut self, cx: &mut Cx, steps: f64) {
        let view = self.view.zoomed(self.view.zoom + steps, (0.0, 0.0));
        self.view = self.aim.map_or(view, |(spot, below)| view.aimed(spot, below));
        self.area.redraw(cx);
    }

    /// Gives back what the map needs while nobody looks at it.
    pub fn rest(&mut self, cx: &mut Cx) {
        if let Some(shown) = self.shown.take() {
            free(cx, &shown.texture);
        }
        self.finger = Finger::Up;
        (self.pinch, self.fingers) = (None, None);
        self.tap_timer = Timer::empty();
        self.changed = true;
    }

    /// Follows two fingers, which zoom and move the map. Returns true if they have begun to.
    pub fn follow_fingers(&mut self, cx: &mut Cx) -> bool {
        if self.fingers.is_none() {
            self.fingers = Listener::start();
        }
        let fingers = self.fingers.as_ref().map(Listener::fingers).unwrap_or_default();
        let [a, b] = fingers[..] else {
            if self.pinch.take().is_some() {
                self.area.redraw(cx);
            }
            return false;
        };
        let rect = self.rect(cx);
        let point = |at: (f64, f64)| dvec2(at.0 / self.density, at.1 / self.density);
        let (a, b) = (point(a), point(b));
        let middle = (a + b) * 0.5 - rect.pos - rect.size * 0.5;
        let (apart, middle) = ((a - b).length().max(24.0), (middle.x, middle.y));
        let Some((before, start, view)) = self.pinch else {
            if !rect.contains(a) || !rect.contains(b) {
                return false;
            }
            self.pinch = Some((apart, middle, self.view));
            // What the first finger was about to do does not count any more.
            (self.finger, self.aim, self.last_tap) = (Finger::Up, None, None);
            self.tap_timer = Timer::empty();
            return true;
        };
        let view = View { turn: self.view.turn, ..view };
        self.view = view.zoomed(view.zoom + (apart / before).log2(), start).panned(dvec2(middle.0 - start.0, middle.1 - start.1));
        self.area.redraw(cx);
        false
    }

    pub fn follow(&mut self, cx: &mut Cx, pointer: Pointer, free: impl FnOnce(&mut Cx, Vec2d) -> bool) -> Option<MapAction> {
        let rect = self.rect(cx);
        let middle = rect.pos + rect.size * 0.5;
        let from_middle = |at: Vec2d| (at.x - middle.x, at.y - middle.y);
        let mut action = None;
        match pointer {
            Pointer::Down(at) => {
                if !rect.contains(at) || !free(cx, at) {
                    return None;
                }
                let second = self.last_tap.take().is_some_and(|(when, place)| {
                    when.elapsed().as_secs_f64() < DOUBLE_TAP && (at - place).length() < DOUBLE_TAP_DISTANCE
                });
                if second {
                    self.tap_timer = Timer::empty();
                }
                self.finger = Finger::Resting { start: at, view: self.view, second };
            }
            Pointer::Move(at) => {
                if let Finger::Resting { start, view, second } = self.finger {
                    if (at - start).length() > TAP_DISTANCE {
                        // From here on, so that the map does not jump.
                        self.finger = if second { Finger::Zooming { start: at, view } } else { Finger::Panning { start: at, view } };
                        self.aim = None;
                        action = Some(MapAction::Moved);
                    }
                }
                self.view = match self.finger {
                    // A new picture can have another direction up.
                    Finger::Panning { start, view } => View { turn: self.view.turn, ..view }.panned(at - start),
                    Finger::Zooming { start, view } => {
                        View { turn: self.view.turn, ..view }.zoomed(view.zoom + (at.y - start.y) / 110.0, from_middle(start))
                    }
                    _ => return action,
                };
                self.area.redraw(cx);
            }
            Pointer::Up(at) => match std::mem::take(&mut self.finger) {
                Finger::Resting { view, second: true, .. } => {
                    self.view = view.zoomed(view.zoom + 1.0, from_middle(at));
                    self.aim = None;
                    action = Some(MapAction::Moved);
                    self.area.redraw(cx);
                }
                Finger::Resting { .. } => {
                    self.last_tap = Some((Instant::now(), at));
                    self.tap_timer = cx.start_timeout(DOUBLE_TAP);
                }
                Finger::Up => {}
                _ => self.area.redraw(cx),
            },
            Pointer::Cancel => self.finger = Finger::Up,
        }
        action
    }

    /// Lets time pass: taps that stay single, the wheel, and pictures that are ready.
    pub fn pass_time(&mut self, cx: &mut Cx, event: &Event) -> Option<MapAction> {
        if self.tap_timer.is_event(event).is_some() {
            self.tap_timer = Timer::empty();
            if let Some((_, at)) = self.last_tap.take() {
                let rect = self.rect(cx);
                let middle = rect.pos + rect.size * 0.5;
                let spot = self.view.spot((at.x - middle.x, at.y - middle.y));
                return Some(MapAction::Tap { spot, reach: self.view.metres_in_point() * 24.0, zoom: self.view.zoom });
            }
        }
        if let Event::Scroll(wheel) = event {
            let rect = self.rect(cx);
            if rect.contains(wheel.abs) && wheel.scroll.y != 0.0 {
                let middle = rect.pos + rect.size * 0.5;
                let point = (wheel.abs.x - middle.x, wheel.abs.y - middle.y);
                let steps = (-wheel.scroll.y / 240.0).clamp(-0.5, 0.5);
                self.view = self.view.zoomed(self.view.zoom + steps, point);
                self.aim = None;
                self.area.redraw(cx);
                return Some(MapAction::Moved);
            }
        }
        None
    }

    /// Stops listening to the touchscreen while no map is shown.
    pub fn forget_fingers(&mut self) -> bool {
        (self.pinch, self.fingers) = (None, None);
        false
    }

    /// Takes a picture that the painter has finished.
    pub fn take_picture(&mut self, cx: &mut Cx) {
        let Some(picture) = self.pictures.as_ref().and_then(|pictures| pictures.try_iter().last()) else {
            return;
        };
        self.waiting = false;
        let Picture { view, size, width, height, mut pixels, wanted } = picture;
        self.wanted = Some(wanted);
        if self.view.turn != view.turn {
            let now = View { turn: view.turn, ..self.view };
            self.view = self.aim.map_or(now, |(spot, below)| now.aimed(spot, below));
        }
        let texture = match self.shown.take() {
            Some(shown) if shown.texture.get_format(cx).vec_width_height() == Some((width, height)) => {
                shown.texture.swap_vec_u32(cx, &mut pixels);
                shown.texture
            }
            old => {
                if let Some(old) = old {
                    free(cx, &old.texture);
                }
                let (data, updated) = (Some(pixels), TextureUpdated::Full);
                Texture::new_with_format(cx, TextureFormat::VecBGRAu8_32 { width, height, data, updated })
            }
        };
        self.shown = Some(Shown { view, size, texture });
        self.area.redraw(cx);
    }

    /// Asks for another picture if the one that is there is not good enough for what is on screen now.
    fn refresh(&mut self, screen: Vec2d, density: f64) {
        if self.waiting || self.orders.is_none() || screen.x < 1.0 || screen.y < 1.0 {
            return;
        }
        let moving = self.pinch.is_some() || !matches!(self.finger, Finger::Up);
        let good = self.shown.as_ref().is_some_and(|shown| {
            let (x, y) = self.view.offset((shown.view.x, shown.view.y));
            let sharp = (shown.view.zoom - self.view.zoom).abs() < if moving { 0.45 } else { 0.01 };
            // A new one is asked for before the edge of this one is seen.
            let spare = (LARGER - 1.0) * 0.5 * if moving { 0.45 } else { 0.7 };
            let near = x.abs() < screen.x * spare && y.abs() < screen.y * spare;
            let turned = ((self.turn - shown.view.turn + 180.0).rem_euclid(360.0) - 180.0).abs();
            sharp && near && turned < 0.5 && shown.view.covers(shown.size, &self.view, screen)
        });
        if good && !self.changed {
            return;
        }
        let density = density.min(MOST_PIXELS / screen.x).max(1.0);
        let size = ((screen.x * LARGER).round(), (screen.y * LARGER).round());
        let view = View { turn: self.turn, ..self.view };
        let view = self.aim.map_or(view, |(spot, below)| view.aimed(spot, below));
        self.changed = false;
        self.waiting = true;
        self.send(Order::Paint(Job { view, size, density, light: self.light, live: self.live, lines: self.lines.clone() }));
    }
}

impl Widget for CompassMap {
    fn draw_walk(&mut self, cx: &mut Cx2d, _scope: &mut Scope, walk: Walk) -> DrawStep {
        cx.begin_turtle(walk, self.layout);
        let screen = cx.turtle().rect();
        let density = cx.current_dpi_factor();
        self.density = density;
        if let Some(bounds) = self.fitting.take() {
            self.fit_now(bounds, screen.size);
        }
        self.refresh(screen.size, density);
        let middle = screen.pos + screen.size * 0.5;
        let covered = self.shown.as_ref().is_some_and(|shown| shown.view.covers(shown.size, &self.view, screen.size));
        if !covered {
            // Where it is not seen, it would cost a quarter of the frame.
            self.draw_ground.color = if self.light { vec4(0.941, 0.929, 0.902, 1.0) } else { vec4(0.078, 0.086, 0.102, 1.0) };
            self.draw_ground.draw_abs(cx, screen);
        }
        if let Some(shown) = &self.shown {
            let scale = (self.view.zoom - shown.view.zoom).exp2();
            let (x, y) = self.view.offset((shown.view.x, shown.view.y));
            let size = dvec2(shown.size.0 * scale, shown.size.1 * scale);
            let pos = middle + dvec2(x, y) - size * 0.5;
            // On whole pixels, so that letters stay sharp.
            let pos = dvec2((pos.x * density).round() / density, (pos.y * density).round() / density);
            let picture = Rect { pos, size };
            // Only the part that is on screen.
            let from = dvec2(picture.pos.x.max(screen.pos.x), picture.pos.y.max(screen.pos.y));
            let to = dvec2(
                (picture.pos.x + size.x).min(screen.pos.x + screen.size.x),
                (picture.pos.y + size.y).min(screen.pos.y + screen.size.y),
            );
            if to.x > from.x && to.y > from.y {
                let part = |at: Vec2d| dvec2((at.x - picture.pos.x) / size.x, (at.y - picture.pos.y) / size.y);
                let (start, end) = (part(from), part(to));
                let texture = shown.texture.clone();
                self.draw_picture.draw_part(cx, Rect { pos: from, size: to - from }, Some(&texture), start, end - start);
            }
        }
        let on_screen = |view: &View, spot: Spot| {
            let (x, y) = view.offset(spot.world());
            middle + dvec2(x, y)
        };
        for pin in &self.pins {
            // Its tip is on the place.
            let at = on_screen(&self.view, *pin) - dvec2(PIN * 0.5, PIN);
            self.draw_pin.draw_abs(cx, Rect { pos: at, size: dvec2(PIN, PIN) });
        }
        if let Some(marker) = self.marker {
            let at = on_screen(&self.view, marker.spot);
            let radius = marker.accuracy / self.view.metres_in_point();
            if radius > MARKER * 0.5 && radius < screen.size.y {
                self.draw_reach.draw_abs(cx, Rect { pos: at - dvec2(radius, radius), size: dvec2(radius, radius) * 2.0 });
            }
            self.draw_marker.arrow = if marker.heading.is_some() { 1.0 } else { 0.0 };
            self.draw_marker.turn = (marker.heading.unwrap_or(0.0) - self.view.turn).to_radians() as f32;
            self.draw_marker.stale = if marker.stale { 1.0 } else { 0.0 };
            let half = dvec2(MARKER, MARKER) * 0.5;
            self.draw_marker.draw_abs(cx, Rect { pos: at - half, size: half * 2.0 });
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

    fn view() -> View {
        View { turn: 30.0, ..View::at(Spot::from_degrees(52.0, 5.0), 15.0) }
    }

    #[test]
    fn the_place_under_the_finger_stays_there() {
        let (view, point) = (view(), (120.0, -200.0));
        let near = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9;
        assert!(near(view.zoomed(17.5, point).place(point), view.place(point)));
        assert_eq!(view.zoomed(99.0, point).zoom, MOST_ZOOM);
        let panned = view.panned(dvec2(30.0, 40.0));
        assert!(near(panned.place((150.0, -160.0)), view.place(point)));
    }

    #[test]
    fn it_is_known_when_the_picture_has_run_out() {
        let (view, size) = (view(), (520.0, 1040.0));
        assert!(view.covers(size, &view, SCREEN));
        assert!(view.covers(size, &view.panned(dvec2(50.0, 0.0)), SCREEN));
        assert!(!view.covers(size, &view.panned(dvec2(70.0, 0.0)), SCREEN));
        assert!(view.covers(size, &view.zoomed(16.0, (0.0, 0.0)), SCREEN));
        assert!(!view.covers(size, &view.zoomed(14.0, (0.0, 0.0)), SCREEN));
    }
}
