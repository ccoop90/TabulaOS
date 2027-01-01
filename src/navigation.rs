//! Swipes, and the way back from what is on screen.

use makepad_widgets::makepad_platform::event::finger::TouchState;
use makepad_widgets::{dvec2, Event};

/// Where something was opened from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Beacon,
    Chronos,
    Citadel,
    Compass,
    Courier,
    Folio,
    Settings,
    /// A contained app, by its kind.
    App(&'static str),
}

/// The places that Back leads to, the next one last. After them comes Home.
#[derive(Debug, Default)]
pub struct Origins(Vec<Origin>);

impl Origins {
    /// Something was opened from this place, or from Home, where every way back ends.
    pub fn opened_from(&mut self, place: Option<Origin>) {
        match place {
            Some(origin) if self.0.last() == Some(&origin) => {}
            Some(origin) => self.0.push(origin),
            None => self.clear(),
        }
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// The next place on the way back.
    pub fn take(&mut self) -> Option<Origin> {
        self.0.pop()
    }

    /// Nothing leads back to an app that has ended.
    pub fn app_ended(&mut self, kind: &str) {
        self.0.retain(|origin| !matches!(origin, Origin::App(app) if *app == kind));
    }
}

/// Which part of the screen a pointer event belongs to: the toolbar with the keyboard, or the
/// page above. A press stays with the part that it began on until the finger is lifted.
#[derive(Default)]
pub struct Press(Option<bool>);

impl Press {
    pub fn is_on_keys(&mut self, start: bool, stop: bool, over_keys: bool) -> bool {
        if start {
            self.0 = Some(over_keys);
        }
        let on_keys = self.0.unwrap_or(over_keys);
        if stop {
            self.0 = None;
        }
        on_keys
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavigationGesture {
    Back,
    Home,
}

const BACK_EDGE_WIDTH: f64 = 32.0;
const HOME_EDGE_HEIGHT: f64 = 48.0;
const SWIPE_THRESHOLD: f64 = 80.0;
const DIRECTION_BIAS: f64 = 1.2;

#[derive(Clone, Default)]
pub struct NavigationGestureTracker {
    touch_start: Option<(u64, f64, f64)>,
    pointer_start: Option<(f64, f64)>,
}

impl NavigationGestureTracker {
    pub fn handle_event(
        &mut self,
        event: &Event,
        width: f64,
        height: f64,
    ) -> Option<NavigationGesture> {
        match event {
            Event::TouchUpdate(update) => {
                for touch in &update.touches {
                    match touch.state {
                        TouchState::Start if self.touch_start.is_none() => {
                            self.touch_start = Some((touch.uid, touch.abs.x, touch.abs.y));
                        }
                        TouchState::Stop => {
                            if let Some((uid, start_x, start_y)) = self.touch_start {
                                if uid == touch.uid {
                                    self.touch_start = None;
                                    return detect_swipe(
                                        start_x,
                                        start_y,
                                        touch.abs.x,
                                        touch.abs.y,
                                        width,
                                        height,
                                    );
                                }
                            }
                        }
                        _ => {}
                    }
                }
                None
            }
            Event::MouseDown(mouse) if mouse.button.is_primary() => {
                self.pointer_start = Some((mouse.abs.x, mouse.abs.y));
                None
            }
            Event::MouseUp(mouse) if mouse.button.is_primary() => {
                self.pointer_start.take().and_then(|(start_x, start_y)| {
                    detect_swipe(start_x, start_y, mouse.abs.x, mouse.abs.y, width, height)
                })
            }
            Event::FingerCancel(_) => {
                self.touch_start = None;
                None
            }
            Event::MouseLeave(_) => {
                // The keyboard has its own window, and a swipe Home from the toolbar crosses it.
                self.pointer_start =
                    self.pointer_start.filter(|(_, y)| *y >= height - HOME_EDGE_HEIGHT);
                None
            }
            _ => None,
        }
    }
}

/// The end of a swipe, away from every widget. Otherwise the button that the finger began on
/// would take it for a tap.
pub fn lifted_outside(event: &Event) -> Option<Event> {
    let Event::MouseUp(up) = event else {
        return None;
    };
    let mut up = up.clone();
    up.abs = dvec2(-10_000.0, -10_000.0);
    Some(Event::MouseUp(up))
}

pub fn detect_swipe(
    start_x: f64,
    start_y: f64,
    end_x: f64,
    end_y: f64,
    width: f64,
    height: f64,
) -> Option<NavigationGesture> {
    if ![start_x, start_y, end_x, end_y, width, height]
        .into_iter()
        .all(f64::is_finite)
        || width <= 0.0
        || height <= 0.0
    {
        return None;
    }

    let delta_x = end_x - start_x;
    let delta_y = end_y - start_y;

    if delta_x.abs() >= SWIPE_THRESHOLD
        && delta_x.abs() > delta_y.abs() * DIRECTION_BIAS
        && ((start_x <= BACK_EDGE_WIDTH && delta_x > 0.0)
            || (start_x >= width - BACK_EDGE_WIDTH && delta_x < 0.0))
    {
        return Some(NavigationGesture::Back);
    }

    if start_y >= height - HOME_EDGE_HEIGHT
        && delta_y <= -SWIPE_THRESHOLD
        && -delta_y > delta_x.abs() * DIRECTION_BIAS
    {
        return Some(NavigationGesture::Home);
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use makepad_widgets::makepad_platform::{event::finger::MouseLeaveEvent, WindowId};
    use makepad_widgets::{Area, KeyModifiers, MouseButton, MouseDownEvent, MouseUpEvent};
    use std::cell::Cell;

    fn down(x: f64, y: f64) -> Event {
        Event::MouseDown(MouseDownEvent {
            abs: dvec2(x, y),
            button: MouseButton::PRIMARY,
            window_id: WindowId(0, 0),
            modifiers: KeyModifiers::default(),
            handled: Cell::new(Area::Empty),
            time: 0.0,
        })
    }

    fn up(x: f64, y: f64) -> Event {
        Event::MouseUp(MouseUpEvent {
            abs: dvec2(x, y),
            button: MouseButton::PRIMARY,
            window_id: WindowId(0, 0),
            modifiers: KeyModifiers::default(),
            time: 0.0,
        })
    }

    #[test]
    fn back_leads_through_every_place_and_then_home() {
        let mut origins = Origins::default();
        origins.opened_from(Some(Origin::Courier));
        origins.opened_from(Some(Origin::App("text")));
        // Another file for the same app is not another place.
        origins.opened_from(Some(Origin::App("text")));
        assert_eq!(origins.take(), Some(Origin::App("text")));
        assert_eq!(origins.take(), Some(Origin::Courier));
        assert_eq!(origins.take(), None);
    }

    #[test]
    fn what_home_opens_leads_back_home() {
        let mut origins = Origins::default();
        origins.opened_from(Some(Origin::Settings));
        origins.opened_from(None);
        assert_eq!(origins.take(), None);
        origins.opened_from(Some(Origin::Settings));
        origins.clear();
        assert_eq!(origins.take(), None);
    }

    #[test]
    fn nothing_leads_back_to_an_app_that_has_ended() {
        let mut origins = Origins::default();
        for origin in [Origin::Settings, Origin::App("files"), Origin::App("browser")] {
            origins.opened_from(Some(origin));
        }
        origins.app_ended("files");
        assert_eq!(origins.take(), Some(Origin::App("browser")));
        assert_eq!(origins.take(), Some(Origin::Settings));
    }

    #[test]
    fn a_press_stays_with_the_part_of_the_screen_that_it_began_on() {
        let mut press = Press::default();
        // Dragged from the page over the toolbar, and let go there.
        assert!(!press.is_on_keys(true, false, false));
        assert!(!press.is_on_keys(false, false, true));
        assert!(!press.is_on_keys(false, true, true));
        // And from a key up to the page.
        assert!(press.is_on_keys(true, false, true));
        assert!(press.is_on_keys(false, true, false));
        // Without a press, the place of the pointer counts.
        assert!(press.is_on_keys(false, false, true));
        assert!(!press.is_on_keys(false, false, false));
    }

    #[test]
    fn a_swipe_from_the_toolbar_leads_home_and_a_tap_there_does_not() {
        let mut gestures = NavigationGestureTracker::default();
        gestures.handle_event(&down(210.0, 890.0), 430.0, 900.0);
        assert_eq!(
            gestures.handle_event(&up(215.0, 760.0), 430.0, 900.0),
            Some(NavigationGesture::Home)
        );
        gestures.handle_event(&down(210.0, 890.0), 430.0, 900.0);
        assert_eq!(gestures.handle_event(&up(212.0, 870.0), 430.0, 900.0), None);
    }

    #[test]
    fn a_swipe_home_may_cross_the_window_of_the_keyboard() {
        let leave = Event::MouseLeave(MouseLeaveEvent {
            abs: dvec2(210.0, 850.0),
            window_id: WindowId(0, 0),
            modifiers: KeyModifiers::default(),
            time: 0.0,
            handled: Cell::new(Area::Empty),
        });
        for (start, end, gesture) in [
            ((210.0, 890.0), (215.0, 500.0), Some(NavigationGesture::Home)),
            ((8.0, 400.0), (200.0, 405.0), None),
        ] {
            let mut gestures = NavigationGestureTracker::default();
            gestures.handle_event(&down(start.0, start.1), 430.0, 900.0);
            gestures.handle_event(&leave, 430.0, 900.0);
            assert_eq!(gestures.handle_event(&up(end.0, end.1), 430.0, 900.0), gesture);
        }
    }

    #[test]
    fn the_button_under_a_swipe_does_not_get_its_end() {
        let Some(Event::MouseUp(lifted)) = lifted_outside(&up(110.0, 400.0)) else {
            panic!("no end of the press");
        };
        assert!(lifted.abs.x < 0.0 && lifted.abs.y < 0.0);
        assert!(lifted.button.is_primary());
        assert!(lifted_outside(&down(110.0, 400.0)).is_none());
    }

    #[test]
    fn inward_swipes_from_either_edge_navigate_back() {
        assert_eq!(
            detect_swipe(8.0, 400.0, 110.0, 410.0, 430.0, 900.0),
            Some(NavigationGesture::Back)
        );
        assert_eq!(
            detect_swipe(422.0, 400.0, 320.0, 410.0, 430.0, 900.0),
            Some(NavigationGesture::Back)
        );
    }

    #[test]
    fn upward_swipe_from_bottom_navigates_home() {
        assert_eq!(
            detect_swipe(210.0, 880.0, 215.0, 760.0, 430.0, 900.0),
            Some(NavigationGesture::Home)
        );
    }

    #[test]
    fn ordinary_drags_and_invalid_bounds_are_ignored() {
        assert_eq!(detect_swipe(100.0, 400.0, 220.0, 405.0, 430.0, 900.0), None);
        assert_eq!(detect_swipe(210.0, 700.0, 215.0, 580.0, 430.0, 900.0), None);
        assert_eq!(detect_swipe(8.0, 400.0, 110.0, 410.0, 0.0, 900.0), None);
    }
}
