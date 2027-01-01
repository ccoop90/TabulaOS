//! The place where a note is written, or a text in Citadel: a text field that a finger can scroll.
//!
//! Under X11 a touchscreen looks like a mouse, and a mouse that is dragged over a text selects
//! it. So the finger is followed here first. The field gets a tap when the finger is lifted, and
//! a selection only once it has rested on a word.

use crate::list::TAP_DISTANCE;
use makepad_widgets::makepad_platform::event::{MouseDownEvent, ScrollEvent};
use makepad_widgets::*;
use std::cell::Cell;

const REST: f64 = 0.45;
/// How much of its speed a page keeps from one picture to the next.
const SLOWING: f64 = 0.95;
const STOPPED: f64 = 0.4;

#[derive(Default)]
enum Finger {
    #[default]
    Away,
    /// It has touched the text, and may still do anything.
    Down(MouseDownEvent, Timer),
    Scrolling { at: Vec2d, time: f64 },
    /// It rested on a word at this point. Further away it selects more.
    Selecting { from: Vec2d, moved: bool },
}

#[derive(Script, ScriptHook, Widget)]
pub struct FolioEditor {
    #[deref]
    view: View,
    #[rust]
    finger: Finger,
    /// How far the text moves from one picture to the next after the finger has let go.
    #[rust]
    speed: f64,
    #[rust]
    frame: NextFrame,
    #[rust]
    tapped: bool,
}

impl FolioEditor {
    /// Whether the text was tapped, which asks for the keyboard.
    pub fn take_tap(&mut self) -> bool {
        std::mem::take(&mut self.tapped)
    }

    fn scroll(&mut self, cx: &mut Cx, by: f64) {
        let area = self.view.area().rect(cx);
        let event = Event::Scroll(ScrollEvent {
            window_id: CxWindowPool::id_zero(),
            scroll: dvec2(0.0, by),
            abs: area.pos + area.size * 0.5,
            modifiers: KeyModifiers::default(),
            handled_x: Cell::new(false),
            handled_y: Cell::new(false),
            is_mouse: true,
            time: 0.0,
            phase: Default::default(),
        });
        self.view.handle_event(cx, &event, &mut Scope::empty());
    }
}

impl Widget for FolioEditor {
    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        self.view.draw_walk(cx, scope, walk)
    }

    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        if !self.view.visible() {
            self.finger = Finger::Away;
            self.speed = 0.0;
            self.view.handle_event(cx, event, scope);
            return;
        }
        if self.frame.is_event(event).is_some() && self.speed.abs() > STOPPED {
            self.scroll(cx, self.speed);
            self.speed *= SLOWING;
            self.frame = cx.new_next_frame();
        }
        match event {
            Event::MouseDown(down) if down.button.is_primary() => {
                self.speed = 0.0;
                if self.view.area().rect(cx).contains(down.abs) {
                    self.finger = Finger::Down(down.clone(), cx.start_timeout(REST));
                    // Otherwise the page around it takes the press, and the cursor with it.
                    down.handled.set(self.view.area());
                }
            }
            Event::MouseMove(now) => match &mut self.finger {
                Finger::Away => self.view.handle_event(cx, event, scope),
                Finger::Down(down, rest) => {
                    if (now.abs - down.abs).length() > TAP_DISTANCE {
                        cx.stop_timer(*rest);
                        self.finger = Finger::Scrolling { at: now.abs, time: now.time };
                    }
                }
                Finger::Scrolling { at, time } => {
                    let by = at.y - now.abs.y;
                    let pictures = ((now.time - *time) * 60.0).max(0.25);
                    (*at, *time) = (now.abs, now.time);
                    self.speed = self.speed * 0.4 + by / pictures * 0.6;
                    self.scroll(cx, by);
                }
                Finger::Selecting { from, moved } => {
                    *moved |= (now.abs - *from).length() > TAP_DISTANCE;
                    if *moved {
                        self.view.handle_event(cx, event, scope);
                    }
                }
            },
            Event::MouseUp(up) if up.button.is_primary() => {
                match std::mem::take(&mut self.finger) {
                    // The field would take it for a tap beside it, and let the keyboard go.
                    Finger::Away => {}
                    Finger::Down(down, rest) => {
                        cx.stop_timer(rest);
                        self.view.handle_event(cx, &Event::MouseDown(down), scope);
                        self.view.handle_event(cx, event, scope);
                        self.tapped = true;
                    }
                    Finger::Scrolling { time, .. } => {
                        if up.time - time > 0.08 {
                            self.speed = 0.0;
                        }
                        self.frame = cx.new_next_frame();
                    }
                    Finger::Selecting { .. } => {
                        self.view.handle_event(cx, event, scope);
                        self.tapped = true;
                    }
                }
            }
            _ => {
                let rested = match &self.finger {
                    Finger::Down(down, rest) if rest.is_event(event).is_some() => Some(down.clone()),
                    _ => None,
                };
                if let Some(down) = rested {
                    self.finger = Finger::Selecting { from: down.abs, moved: false };
                    self.view.handle_event(cx, &Event::MouseDown(down), scope);
                    for field in [ids!(folio_text), ids!(citadel_code), ids!(citadel_body)] {
                        if let Some(mut text) = self.view.widget(cx, field).borrow_mut::<TextInput>() {
                            text.select_word(cx);
                        }
                    }
                }
                self.view.handle_event(cx, event, scope);
            }
        }
    }
}
