use makepad_widgets::makepad_platform::event::finger::TouchState;
use makepad_widgets::Event;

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
                self.pointer_start = None;
                None
            }
            _ => None,
        }
    }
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
    use super::{detect_swipe, NavigationGesture};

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
