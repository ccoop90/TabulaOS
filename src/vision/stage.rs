//! Shows one picture, video or camera as large as it fits, and follows the finger on it.

use super::grid::DrawPicture;
use super::stills::free;
use crate::list::{Pointer, TAP_DISTANCE};
use makepad_widgets::*;
use std::time::Instant;

const MAX_ZOOM: f64 = 8.0;
const TAP_ZOOM: f64 = 2.5;
/// A second tap within this time zooms.
const DOUBLE_TAP: f64 = 0.28;
const DOUBLE_TAP_DISTANCE: f64 = 48.0;
/// A finger must go this far for the next picture.
const SWIPE: f64 = 56.0;
const GAP: f64 = 16.0;
/// Small pictures do not have to become blurry.
const MAX_ENLARGEMENT: f64 = 4.0;
/// No animation is shown faster than this, in seconds.
const MIN_FRAME_TIME: f64 = 0.02;

#[derive(Clone)]
pub struct Picture {
    pub texture: Texture,
    pub width: f64,
    pub height: f64,
    pub mirror: bool,
    /// Whether this is all of a photo and not its still. Nobody but the stage has it.
    pub whole: bool,
}

/// A video whose pictures can be drawn instead of its still.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Playing {
    pub width: f64,
    pub height: f64,
    /// The turn that the video itself needs.
    pub turn: u8,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StageAction {
    Tap,
    /// The next picture (1) or the one before (-1) is on the stage now.
    Step(isize),
}

/// How the picture lies on the stage.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Look {
    zoom: f64,
    /// How far the picture's middle is from the stage's.
    pan: Vec2d,
}

impl Default for Look {
    fn default() -> Self {
        Self { zoom: 1.0, pan: Vec2d::default() }
    }
}

impl Look {
    /// Zooms so that the point under the finger stays there. `point` is seen from the middle.
    fn zoomed(self, zoom: f64, point: Vec2d) -> Self {
        let zoom = zoom.clamp(1.0, MAX_ZOOM);
        let growth = zoom / self.zoom;
        Self { zoom, pan: point + (self.pan - point) * growth }
    }

    /// Keeps the picture from being moved further than to its edge.
    fn kept_on(self, stage: Vec2d, picture: Vec2d) -> Self {
        let limit = |picture: f64, stage: f64| ((picture * self.zoom - stage) * 0.5).max(0.0);
        let (x, y) = (limit(picture.x, stage.x), limit(picture.y, stage.y));
        Self { zoom: self.zoom, pan: dvec2(self.pan.x.clamp(-x, x), self.pan.y.clamp(-y, y)) }
    }
}

/// The size of a picture that fits the stage.
fn fit(stage: Vec2d, width: f64, height: f64, turn: u8) -> Vec2d {
    let (width, height) = if turn % 2 == 1 { (height, width) } else { (width, height) };
    let (width, height) = (width.max(1.0), height.max(1.0));
    let scale = (stage.x / width).min(stage.y / height).clamp(0.0, MAX_ENLARGEMENT);
    dvec2(width * scale, height * scale)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Finger {
    #[default]
    Up,
    /// It has not moved yet.
    Resting { start: Vec2d, look: Look, second: bool },
    Panning { start: Vec2d, look: Look },
    Zooming { start: Vec2d, look: Look },
    Sliding { start: Vec2d },
}

#[derive(Script, ScriptHook, Widget)]
pub struct VisionStage {
    #[uid]
    uid: WidgetUid,
    #[source]
    source: ScriptObjectRef,
    #[walk]
    walk: Walk,
    #[live]
    layout: Layout,
    /// Where the stage lies. Nothing is painted behind the pictures: the page has the stage's colour already,
    /// and a field of the size of the screen under every photo and every picture of the camera is drawn for
    /// nothing, at the cost of a quarter of the frame on a phone that draws without a graphics processor.
    #[redraw]
    #[rust]
    area: Area,
    #[live]
    draw_picture: DrawPicture,
    #[live]
    draw_play: DrawQuad,
    #[find]
    #[live]
    movie: WidgetRef,
    /// The picture before, this one, and the next.
    #[rust]
    pictures: [Option<Picture>; 3],
    /// Whether there is something to the left and to the right, shown already or not.
    #[rust]
    neighbours: (bool, bool),
    #[rust]
    playing: Option<Playing>,
    /// Whether a play button lies on the picture.
    #[rust]
    playable: bool,
    #[rust]
    turn: u8,
    #[rust]
    look: Look,
    #[rust]
    finger: Finger,
    #[rust]
    slide: f64,
    #[rust]
    slide_to: Option<f64>,
    #[rust]
    next_frame: NextFrame,
    /// Runs until an animation shows its next picture.
    #[rust]
    animation_timer: Timer,
    #[rust]
    last_tap: Option<(Instant, Vec2d)>,
    /// Runs while the last tap may still become a double one.
    #[rust]
    tap_timer: Timer,
    /// When the picture came on stage, for animations.
    #[rust]
    since: Option<Instant>,
}

impl VisionStage {
    /// Puts another picture on the stage and forgets how the last one lay there.
    pub fn show(&mut self, cx: &mut Cx) {
        for slot in 0..self.pictures.len() {
            self.put(cx, slot, None);
        }
        self.reset(cx);
    }

    fn put(&mut self, cx: &mut Cx, slot: usize, picture: Option<Picture>) {
        if let Some(old) = std::mem::replace(&mut self.pictures[slot], picture).filter(|old| old.whole) {
            free(cx, &old.texture);
        }
    }

    fn reset(&mut self, cx: &mut Cx) {
        self.neighbours = (false, false);
        self.playing = None;
        self.playable = false;
        self.turn = 0;
        self.look = Look::default();
        self.finger = Finger::Up;
        self.slide = 0.0;
        self.slide_to = None;
        self.tap_timer = Timer::empty();
        self.since = Some(Instant::now());
        self.area.redraw(cx);
    }

    pub fn set_neighbours(&mut self, neighbours: (bool, bool)) {
        self.neighbours = neighbours;
    }

    /// `place` is -1, 0 or 1, as seen from the picture on the stage.
    pub fn set_picture(&mut self, cx: &mut Cx, place: isize, picture: Picture) {
        self.put(cx, (place + 1) as usize, Some(picture));
        // Those beside the stage are only seen while they slide.
        if place == 0 || self.slide != 0.0 {
            self.area.redraw(cx);
        }
    }

    pub fn has(&self, place: isize) -> bool {
        self.pictures[(place + 1) as usize].is_some()
    }

    /// The size of a photo that is there already, and not only its still.
    pub fn whole_size(&self, place: isize) -> Option<(usize, usize)> {
        let picture = self.pictures[(place + 1) as usize].as_ref().filter(|picture| picture.whole)?;
        Some((picture.width as usize, picture.height as usize))
    }

    pub fn set_playing(&mut self, cx: &mut Cx, playing: Option<Playing>) {
        if self.playing != playing {
            self.playing = playing;
            self.area.redraw(cx);
        }
    }

    pub fn set_playable(&mut self, cx: &mut Cx, playable: bool) {
        if self.playable != playable {
            self.playable = playable;
            self.area.redraw(cx);
        }
    }

    pub fn turn_right(&mut self, cx: &mut Cx) {
        self.turn = (self.turn + 1) % 4;
        self.look = Look::default();
        self.area.redraw(cx);
    }

    pub fn movie(&self) -> VideoRef {
        self.movie.as_video()
    }

    fn rect(&self, cx: &Cx) -> Rect {
        self.area.rect(cx)
    }

    /// The size on the stage of what is shown, before zooming.
    fn size(&self, stage: Vec2d) -> Vec2d {
        match (&self.playing, &self.pictures[1]) {
            (Some(film), _) => fit(stage, film.width, film.height, film.turn + self.turn),
            (None, Some(picture)) => fit(stage, picture.width, picture.height, self.turn),
            (None, None) => stage,
        }
    }

    pub fn follow(&mut self, cx: &mut Cx, pointer: Pointer) -> Option<StageAction> {
        let rect = self.rect(cx);
        let middle = rect.pos + rect.size * 0.5;
        let mut action = None;
        match pointer {
            Pointer::Down(at) => {
                // A finger lets a moving picture arrive at once. If it is on a button, that is meant for
                // the picture that comes and not for the one that goes.
                if let Some(target) = self.slide_to.take() {
                    self.slide = 0.0;
                    self.area.redraw(cx);
                    action = self.arrive(cx, target);
                }
                if !rect.contains(at) {
                    return action;
                }
                let second = self.last_tap.take().is_some_and(|(when, place)| {
                    when.elapsed().as_secs_f64() < DOUBLE_TAP && (at - place).length() < DOUBLE_TAP_DISTANCE
                });
                if second {
                    self.tap_timer = Timer::empty();
                }
                self.finger = Finger::Resting { start: at, look: self.look, second };
            }
            Pointer::Move(at) => {
                if let Finger::Resting { start, look, second } = self.finger {
                    let way = at - start;
                    if way.length() > TAP_DISTANCE {
                        self.finger = if second {
                            Finger::Zooming { start, look }
                        } else if look.zoom > 1.0 {
                            Finger::Panning { start, look }
                        } else if way.x.abs() > way.y.abs() {
                            Finger::Sliding { start }
                        } else {
                            Finger::Up
                        };
                    }
                }
                match self.finger {
                    Finger::Panning { start, look } => {
                        self.look = Look { pan: look.pan + (at - start), ..look }
                            .kept_on(rect.size, self.size(rect.size));
                    }
                    Finger::Zooming { start, look } => {
                        self.look = look
                            .zoomed(look.zoom * ((at.y - start.y) / 140.0).exp(), start - middle)
                            .kept_on(rect.size, self.size(rect.size));
                    }
                    Finger::Sliding { start } => {
                        let way = at.x - start.x;
                        let open = if way > 0.0 { self.neighbours.0 } else { self.neighbours.1 };
                        // There is nothing beyond the last picture, which can be felt.
                        self.slide = if open { way } else { way * 0.25 };
                    }
                    Finger::Up | Finger::Resting { .. } => return action,
                }
                self.area.redraw(cx);
            }
            Pointer::Up(at) => {
                match std::mem::take(&mut self.finger) {
                    Finger::Resting { look, second: true, .. } => {
                        let zoom = if look.zoom > 1.0 { 1.0 } else { TAP_ZOOM };
                        self.look = look
                            .zoomed(zoom, at - middle)
                            .kept_on(rect.size, self.size(rect.size));
                        self.area.redraw(cx);
                    }
                    Finger::Resting { .. } => {
                        self.last_tap = Some((Instant::now(), at));
                        self.tap_timer = cx.start_timeout(DOUBLE_TAP);
                    }
                    Finger::Sliding { .. } => {
                        let width = rect.size.x + GAP;
                        let target = if self.slide > SWIPE && self.neighbours.0 {
                            width
                        } else if self.slide < -SWIPE && self.neighbours.1 {
                            -width
                        } else {
                            0.0
                        };
                        self.slide_to = Some(target);
                        self.next_frame = cx.new_next_frame();
                    }
                    _ => {}
                }
            }
            Pointer::Cancel => {
                if let Finger::Sliding { .. } = std::mem::take(&mut self.finger) {
                    self.slide_to = Some(0.0);
                    self.next_frame = cx.new_next_frame();
                }
            }
        }
        action
    }

    /// Whether a finger moves the picture, so that this is not a swipe back.
    pub fn holding(&self) -> bool {
        matches!(self.finger, Finger::Panning { .. } | Finger::Zooming { .. })
    }

    fn arrive(&mut self, cx: &mut Cx, target: f64) -> Option<StageAction> {
        let step = if target == 0.0 {
            return None;
        } else if target > 0.0 {
            self.pictures.rotate_right(1);
            self.put(cx, 0, None);
            -1
        } else {
            self.pictures.rotate_left(1);
            self.put(cx, 2, None);
            1
        };
        self.reset(cx);
        Some(StageAction::Step(step))
    }

    /// Lets time pass: taps that stay single, pictures that move, and those that slide into place.
    pub fn pass_time(&mut self, cx: &mut Cx, event: &Event) -> Option<StageAction> {
        if self.tap_timer.is_event(event).is_some() {
            self.tap_timer = Timer::empty();
            return Some(StageAction::Tap);
        }
        if self.animation_timer.is_event(event).is_some() {
            self.area.redraw(cx);
        }
        if self.next_frame.is_event(event).is_some() {
            self.area.redraw(cx);
            if let Some(target) = self.slide_to {
                self.slide += (target - self.slide) * 0.35;
                if (target - self.slide).abs() < 1.0 {
                    self.slide = 0.0;
                    self.slide_to = None;
                    return self.arrive(cx, target);
                }
                self.next_frame = cx.new_next_frame();
            }
        }
        None
    }

    /// The part of the texture to draw now, and for how long. An animation has all its pictures in
    /// one texture.
    fn part(&self, cx: &mut Cx2d, texture: &Texture) -> (Vec2d, Vec2d, Option<f64>) {
        let whole = (Vec2d::default(), dvec2(1.0, 1.0), None);
        let Some((width, height)) = texture.get_format(cx).vec_width_height() else {
            return whole;
        };
        let Some(animation) = texture.animation(cx) else {
            return whole;
        };
        let elapsed = self.since.map_or(0.0, |since| since.elapsed().as_secs_f64());
        let (frame, left) = frame_at(&animation.frame_delays, animation.num_frames, elapsed);
        let columns = (width / animation.width.max(1)).max(1);
        let span = dvec2(animation.width as f64 / width as f64, animation.height as f64 / height as f64);
        let from = dvec2((frame % columns) as f64 * span.x, (frame / columns) as f64 * span.y);
        (from, span, (animation.num_frames > 1).then_some(left))
    }
}

/// The picture of an animation that is shown after some seconds, and how long it stays from then on.
fn frame_at(delays: &[f64], count: usize, elapsed: f64) -> (usize, f64) {
    let delay = |frame: usize| delays.get(frame).copied().filter(|delay| *delay > 0.0).unwrap_or(0.1);
    let length: f64 = (0..count).map(delay).sum();
    let mut left = elapsed % length;
    for frame in 0..count {
        left -= delay(frame);
        if left < 0.0 {
            return (frame, -left);
        }
    }
    (0, 0.0)
}

impl Widget for VisionStage {
    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        cx.begin_turtle(walk, self.layout);
        let stage = cx.turtle().rect();
        let mut next: Option<f64> = None;
        for place in [0, 2, 1] {
            let offset = (place as f64 - 1.0) * (stage.size.x + GAP) + self.slide;
            if offset.abs() > stage.size.x {
                continue;
            }
            let own = place == 1;
            if let (true, Some(film)) = (own, self.playing) {
                let turn = (film.turn + self.turn) % 4;
                let size = fit(stage.size, film.width, film.height, turn) * self.look.zoom;
                let pos = stage.pos + (stage.size - size) * 0.5 + self.look.pan + dvec2(offset, 0.0);
                let mut movie = self.movie.clone();
                script_apply_eval!(cx, movie, {draw_bg.turn: #(f32::from(turn))});
                let walk = Walk {
                    abs_pos: Some(pos),
                    width: Size::Fixed(size.x),
                    height: Size::Fixed(size.y),
                    ..Walk::default()
                };
                let _ = self.movie.draw_walk(cx, scope, walk);
                continue;
            }
            let Some(picture) = self.pictures[place].clone() else {
                continue;
            };
            let (turn, look) = if own { (self.turn, self.look) } else { (0, Look::default()) };
            let size = fit(stage.size, picture.width, picture.height, turn) * look.zoom;
            let pos = stage.pos + (stage.size - size) * 0.5 + look.pan + dvec2(offset, 0.0);
            let (from, span, left) = self.part(cx, &picture.texture);
            next = next.into_iter().chain(left).reduce(f64::min);
            self.draw_picture.turn = f32::from(turn);
            self.draw_picture.mirror = if picture.mirror { 1.0 } else { 0.0 };
            self.draw_picture
                .draw_part(cx, Rect { pos, size }, Some(&picture.texture), from, span);
        }
        if self.playable && self.slide == 0.0 {
            let size = dvec2(72.0, 72.0);
            let pos = stage.pos + (stage.size - size) * 0.5;
            self.draw_play.draw_abs(cx, Rect { pos, size });
        }
        cx.end_turtle_with_area(&mut self.area);
        if let Some(left) = next {
            cx.stop_timer(self.animation_timer);
            self.animation_timer = cx.start_timeout(left.max(MIN_FRAME_TIME));
        }
        DrawStep::done()
    }

    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        // The video must hear about its pictures, but the stage alone follows the finger.
        let input = matches!(
            event,
            Event::MouseDown(_) | Event::MouseUp(_) | Event::MouseMove(_) | Event::MouseLeave(_)
                | Event::TouchUpdate(_) | Event::LongPress(_) | Event::Scroll(_)
                | Event::KeyDown(_) | Event::KeyUp(_) | Event::Pause | Event::Resume
        );
        if !input {
            self.movie.handle_event(cx, event, scope);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAGE: Vec2d = Vec2d { x: 400.0, y: 800.0 };

    #[test]
    fn pictures_fit_the_stage_turned_or_not() {
        assert_eq!(fit(STAGE, 4000.0, 3000.0, 0), dvec2(400.0, 300.0));
        assert_eq!(fit(STAGE, 4000.0, 3000.0, 1), dvec2(400.0 * 1.0, 400.0 * 4.0 / 3.0));
        assert_eq!(fit(STAGE, 16.0, 16.0, 2), dvec2(64.0, 64.0));
    }

    #[test]
    fn zooming_keeps_the_point_under_the_finger() {
        let look = Look { zoom: 1.5, pan: dvec2(10.0, -20.0) };
        let point = dvec2(50.0, 80.0);
        // Where the point lies on the picture, in the picture's own size.
        let on_picture = |look: Look| (point - look.pan) * (1.0 / look.zoom);
        let after = look.zoomed(3.0, point);
        assert!((on_picture(look) - on_picture(after)).length() < 1e-9);
        assert_eq!(look.zoomed(99.0, point).zoom, MAX_ZOOM);
    }

    #[test]
    fn a_picture_cannot_leave_the_stage() {
        let picture = dvec2(400.0, 300.0);
        let look = Look { zoom: 2.0, pan: dvec2(900.0, 900.0) }.kept_on(STAGE, picture);
        // Twice as wide as the stage, but still not as high.
        assert_eq!(look.pan, dvec2(200.0, 0.0));
        assert_eq!(Look { zoom: 1.0, pan: dvec2(9.0, 9.0) }.kept_on(STAGE, picture).pan, Vec2d::default());
    }

    #[test]
    fn animations_repeat() {
        let delays = [0.1, 0.3, 0.0];
        let shown = [0.0, 0.15, 0.45, 0.55, 5.05].map(|elapsed| frame_at(&delays, 3, elapsed));
        for ((frame, left), expected) in shown.into_iter().zip([(0, 0.1), (1, 0.25), (2, 0.05), (0, 0.05), (0, 0.05)]) {
            assert_eq!(frame, expected.0);
            assert!((left - expected.1).abs() < 1e-9, "{left} for {expected:?}");
        }
        assert_eq!(frame_at(&[0.02, 0.02], 2, 0.07).0, 1);
        assert_eq!(frame_at(&[], 0, 1.0), (0, 0.0));
    }
}
