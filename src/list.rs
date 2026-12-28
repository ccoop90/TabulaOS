use makepad_widgets::makepad_platform::event::TouchState;
use makepad_widgets::*;

/// A finger that strays further than this is scrolling.
const TAP_DISTANCE: f64 = 12.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pointer {
    Down(Vec2d),
    Move(Vec2d),
    Up(Vec2d),
    Cancel,
}

/// One finger, or the mouse that a touchscreen looks like under X11.
///
/// A widget that captures such a mouse keeps the lists around it from scrolling, so
/// Tabula's rows and progress line follow the pointer themselves.
pub fn pointer(event: &Event) -> Option<Pointer> {
    match event {
        Event::MouseDown(mouse) if mouse.button.is_primary() => Some(Pointer::Down(mouse.abs)),
        Event::MouseMove(mouse) => Some(Pointer::Move(mouse.abs)),
        Event::MouseUp(mouse) if mouse.button.is_primary() => Some(Pointer::Up(mouse.abs)),
        Event::TouchUpdate(update) => match update.touches.as_slice() {
            [touch] => match touch.state {
                TouchState::Start => Some(Pointer::Down(touch.abs)),
                TouchState::Move => Some(Pointer::Move(touch.abs)),
                TouchState::Stop => Some(Pointer::Up(touch.abs)),
                TouchState::Stable => None,
            },
            _ => Some(Pointer::Cancel),
        },
        Event::FingerCancel(_) => Some(Pointer::Cancel),
        _ => None,
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub title: String,
    pub detail: String,
    pub side: String,
    pub style: Style,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Style {
    #[default]
    Plain,
    /// Marked in amber: the track that plays, or something unread.
    Marked,
    /// The two sides of a conversation.
    Received,
    Sent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Keep,
    Top,
    End,
}

/// A scrolling list whose rows can be tapped, shared by Tabula's own apps.
#[derive(Script, ScriptHook, Widget)]
pub struct SlateList {
    #[deref]
    view: View,
    #[rust]
    rows: Vec<Row>,
    /// What is on screen, and where.
    #[rust]
    drawn: Vec<(usize, WidgetRef)>,
    #[rust]
    pressed: Option<(usize, Vec2d)>,
    #[rust]
    tapped: Option<usize>,
}

impl SlateList {
    pub fn set_rows(&mut self, cx: &mut Cx, rows: Vec<Row>, place: Place) {
        let list = self.view.portal_list(cx, ids!(rows));
        match place {
            Place::Top => list.set_first_id_and_scroll(0, 0.0),
            Place::End => list.set_first_id_and_scroll(rows.len().saturating_sub(1), 0.0),
            Place::Keep if self.rows == rows => return,
            Place::Keep => {}
        }
        self.rows = rows;
        self.view.redraw(cx);
    }

    pub fn take_tap(&mut self) -> Option<usize> {
        self.tapped.take()
    }

    fn press(&mut self, cx: &mut Cx, pressed: Option<(usize, Vec2d)>) {
        if self.pressed.map(|(index, _)| index) != pressed.map(|(index, _)| index) {
            self.view.redraw(cx);
        }
        self.pressed = pressed;
    }

    fn follow(&mut self, cx: &mut Cx, pointer: Pointer) {
        match pointer {
            Pointer::Down(at) => {
                self.tapped = None;
                let list = self.view.portal_list(cx, ids!(rows));
                // A touch that stops a moving list is not meant for a row.
                let ready = !list.was_scrolling() && list.area().rect(cx).contains(at);
                let row = self
                    .drawn
                    .iter()
                    .find(|(_, row)| ready && row.area().rect(cx).contains(at))
                    .map(|(index, _)| (*index, at));
                self.press(cx, row);
            }
            Pointer::Move(at) => {
                if self.pressed.is_some_and(|(_, start)| (at - start).length() > TAP_DISTANCE) {
                    self.press(cx, None);
                }
            }
            Pointer::Up(at) => {
                if let Some((index, start)) = self.pressed {
                    if (at - start).length() <= TAP_DISTANCE && index < self.rows.len() {
                        self.tapped = Some(index);
                    }
                }
                self.press(cx, None);
            }
            Pointer::Cancel => self.press(cx, None),
        }
    }
}

impl Widget for SlateList {
    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        while let Some(item) = self.view.draw_walk(cx, scope, walk).step() {
            let Some(mut list) = item.borrow_mut::<PortalList>() else {
                continue;
            };
            self.drawn.clear();
            list.set_item_range(cx, 0, self.rows.len());
            while let Some(index) = list.next_visible_item(cx) {
                let Some(row) = self.rows.get(index) else {
                    continue;
                };
                let pressed = self.pressed.is_some_and(|(pressed, _)| pressed == index);
                let template = match row.style {
                    Style::Received => id!(ReceivedRow),
                    Style::Sent => id!(SentRow),
                    _ if pressed => id!(PressedRow),
                    Style::Marked => id!(MarkedRow),
                    Style::Plain => id!(PlainRow),
                };
                let item = list.item(cx, index, template);
                item.label(cx, ids!(row_title)).set_text(cx, &row.title);
                item.label(cx, ids!(row_detail)).set_text(cx, &row.detail);
                item.label(cx, ids!(row_side)).set_text(cx, &row.side);
                item.draw_all(cx, &mut Scope::empty());
                self.drawn.push((index, item));
            }
        }
        DrawStep::done()
    }

    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        self.view.handle_event(cx, event, scope);
        if !self.view.visible() {
            self.pressed = None;
        } else if let Some(pointer) = pointer(event) {
            self.follow(cx, pointer);
        }
    }
}
