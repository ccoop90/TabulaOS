//! What Tabula's own apps share: following a finger, lists, tabs and short texts.

use makepad_widgets::makepad_platform::event::TouchState;
use makepad_widgets::*;

/// A finger that strays further than this is scrolling.
pub const TAP_DISTANCE: f64 = 12.0;

/// How wide the right side of a row is for a fingertip.
const SIDE: f64 = 84.0;

/// Characters in one row of a long text, about a screenful.
const PIECE: usize = 1500;

/// Remus's ink and secondary text.
const TAB_CHOSEN: Vec4 = vec4(236.0 / 255.0, 234.0 / 255.0, 228.0 / 255.0, 1.0);
const TAB_OTHER: Vec4 = vec4(163.0 / 255.0, 168.0 / 255.0, 179.0 / 255.0, 1.0);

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

/// What a finger rests on, until it lets go or strays too far for a tap.
pub struct Press<T>(Option<(T, Vec2d)>);

impl<T> Default for Press<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T: Copy> Press<T> {
    pub fn on(&self) -> Option<T> {
        self.0.map(|(what, _)| what)
    }

    pub fn clear(&mut self) {
        self.0 = None;
    }

    /// Returns what was tapped. `at` tells what is at a point.
    pub fn follow(&mut self, pointer: Pointer, at: impl FnOnce(Vec2d) -> Option<T>) -> Option<T> {
        let near = |start: Vec2d, now: Vec2d| (now - start).length() <= TAP_DISTANCE;
        match pointer {
            Pointer::Down(now) => self.0 = at(now).map(|what| (what, now)),
            Pointer::Move(now) => self.0 = self.0.filter(|(_, start)| near(*start, now)),
            Pointer::Up(now) => {
                return self.0.take().filter(|(_, start)| near(*start, now)).map(|(what, _)| what);
            }
            Pointer::Cancel => self.0 = None,
        }
        None
    }
}

/// What a finger does to a progress line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Scrub {
    Nothing,
    Held,
    LetGo(f64),
}

/// Follows a finger along a progress line. `held` is the second that it points at.
pub fn scrub(held: &mut Option<f64>, line: Rect, length: f64, pointer: Pointer) -> Scrub {
    let second = |at: Vec2d| fraction_at(at.x, line.pos.x, line.size.x) * length;
    match pointer {
        Pointer::Down(at) if line.contains(at) => *held = Some(second(at)),
        Pointer::Move(at) if held.is_some() => *held = Some(second(at)),
        Pointer::Up(at) if held.is_some() => {
            *held = None;
            return Scrub::LetGo(second(at));
        }
        Pointer::Cancel if held.is_some() => *held = None,
        _ => return Scrub::Nothing,
    }
    Scrub::Held
}

/// Shows whether this is the chosen one of several tabs.
pub fn choose_tab(cx: &mut Cx, ui: &WidgetRef, id: &[LiveId], chosen: bool) {
    let mut button = ui.widget(cx, id);
    let ink = if chosen { TAB_CHOSEN } else { TAB_OTHER };
    let chosen = if chosen { 1.0f32 } else { 0.0 };
    script_apply_eval!(cx, button, {
        draw_bg.chosen: #(chosen),
        draw_text.color: #(ink),
        draw_text.color_hover: #(ink)
    });
}

/// Shows a text where there is one, and takes no room without it.
pub fn show_note(cx: &mut Cx, ui: &WidgetRef, id: &[LiveId], text: &str) {
    ui.label(cx, id).set_text(cx, text);
    ui.widget(cx, id).set_visible(cx, !text.is_empty());
}

pub fn count(number: usize, thing: &str) -> String {
    format!("{number} {thing}{}", if number == 1 { "" } else { "s" })
}

pub fn shorten(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let kept: String = text.chars().take(limit.saturating_sub(1)).collect();
    format!("{}…", kept.trim_end())
}

pub fn size_text(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];
    let (mut size, mut unit) = (bytes as f64, 0);
    while size >= 999.5 && unit + 1 < UNITS.len() {
        size /= 1000.0;
        unit += 1;
    }
    match unit {
        0 if bytes == 1 => "1 byte".to_string(),
        0 => format!("{bytes} bytes"),
        _ if size < 9.95 => format!("{size:.1} {}", UNITS[unit]),
        _ => format!("{size:.0} {}", UNITS[unit]),
    }
}

/// Cuts a long text into rows: between two lines, or else two sentences or two words. A list then
/// need not draw all of it, which can be more than the shell has room for.
pub fn pieces(text: &str) -> Vec<&str> {
    let mut pieces = Vec::new();
    let mut rest = text;
    while let Some((most, _)) = rest.char_indices().nth(PIECE) {
        let start = &rest[..most];
        let sentence = || start.rfind(". ").map(|end| end + 1);
        match start.rfind('\n').or_else(sentence).or_else(|| start.rfind(' ')) {
            Some(end) => {
                pieces.push(&rest[..end]);
                rest = &rest[end + 1..];
            }
            None => {
                pieces.push(start);
                rest = &rest[most..];
            }
        }
    }
    pieces.push(rest);
    pieces
}

/// A picture between the rows, and how large it is where there is room.
#[derive(Clone)]
pub struct Picture {
    pub texture: Texture,
    pub size: Vec2d,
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
    /// The parts of an email.
    Subject,
    Sender,
    Lines,
    /// One paragraph of several that can be tapped.
    Passage,
    /// One of the list's pictures instead of words.
    Picture(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Keep,
    Top,
    End,
    /// With this row first.
    At(usize),
}

/// A scrolling list whose rows can be tapped, shared by Tabula's own apps.
#[derive(Script, ScriptHook, Widget)]
pub struct SlateList {
    #[deref]
    view: View,
    #[rust]
    rows: Vec<Row>,
    #[rust]
    pictures: Vec<Option<Picture>>,
    /// What is on screen, and where.
    #[rust]
    drawn: Vec<(usize, WidgetRef)>,
    #[rust]
    pressed: Press<usize>,
    /// The row that was tapped, and whether on the short text at its right.
    #[rust]
    tapped: Option<(usize, bool)>,
}

impl SlateList {
    pub fn set_rows(&mut self, cx: &mut Cx, rows: Vec<Row>, place: Place) {
        let list = self.view.portal_list(cx, ids!(rows));
        match place {
            Place::Top => list.set_first_id_and_scroll(0, 0.0),
            Place::End => list.set_first_id_and_scroll(rows.len().saturating_sub(1), 0.0),
            Place::At(row) => list.set_first_id_and_scroll(row.min(rows.len().saturating_sub(1)), 0.0),
            Place::Keep if self.rows == rows => return,
            Place::Keep => {}
        }
        if self.pressed.on().is_some_and(|index| self.rows.get(index) != rows.get(index)) {
            // Another row has come under the finger.
            self.pressed.clear();
        }
        self.rows = rows;
        self.view.redraw(cx);
    }

    /// The pictures that rows speak of by their number.
    pub fn set_pictures(&mut self, cx: &mut Cx, pictures: Vec<Option<Picture>>) {
        self.pictures = pictures;
        self.view.redraw(cx);
    }

    /// The row that is shown first.
    pub fn first(&self, cx: &mut Cx) -> usize {
        self.view.portal_list(cx, ids!(rows)).first_id()
    }

    pub fn take_tap(&mut self) -> Option<usize> {
        self.take_tap_at().map(|(row, _)| row)
    }

    /// The same for lists whose rows do something else when their right side is tapped.
    pub fn take_tap_at(&mut self) -> Option<(usize, bool)> {
        self.tapped.take()
    }

    fn follow(&mut self, cx: &mut Cx, pointer: Pointer) {
        let before = self.pressed.on();
        let list = self.view.portal_list(cx, ids!(rows));
        let drawn = &self.drawn;
        let tapped = self.pressed.follow(pointer, |at| {
            // A touch that stops a moving list is not meant for a row.
            let ready = !list.was_scrolling() && list.area().rect(cx).contains(at);
            let row = drawn.iter().find(|(_, row)| ready && row.area().rect(cx).contains(at))?;
            Some(row.0)
        });
        let rect = list.area().rect(cx);
        let side = matches!(pointer, Pointer::Up(at) if at.x > rect.pos.x + rect.size.x - SIDE);
        self.tapped = tapped.map(|row| (row, side));
        if self.pressed.on() != before {
            self.view.redraw(cx);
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
                if let Style::Picture(number) = row.style {
                    let item = list.item(cx, index, id!(PictureRow));
                    let Some(Some(picture)) = self.pictures.get(number) else { continue };
                    let room = (cx.turtle().rect().size.x - 24.0).max(1.0);
                    let width = picture.size.x.min(room);
                    let height = picture.size.y * width / picture.size.x.max(1.0);
                    let image = item.image(cx, ids!(row_picture));
                    image.set_texture(cx, Some(picture.texture.clone()));
                    image.set_walk_and_fit(cx, Walk::fixed(width, height), ImageFit::Stretch);
                    item.draw_all(cx, &mut Scope::empty());
                    continue;
                }
                let pressed = self.pressed.on() == Some(index);
                let template = match row.style {
                    Style::Received => id!(ReceivedRow),
                    Style::Sent => id!(SentRow),
                    Style::Subject => id!(SubjectRow),
                    Style::Sender => id!(SenderRow),
                    Style::Lines => id!(LinesRow),
                    Style::Passage => id!(PassageRow),
                    _ if pressed => id!(PressedRow),
                    Style::Marked => id!(MarkedRow),
                    Style::Plain | Style::Picture(_) => id!(PlainRow),
                };
                let item = list.item(cx, index, template);
                item.label(cx, ids!(row_title)).set_text(cx, &row.title);
                item.label(cx, ids!(row_detail)).set_text(cx, &row.detail);
                item.widget(cx, ids!(row_detail)).set_visible(cx, !row.detail.is_empty());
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
            self.pressed.clear();
        } else if let Some(pointer) = pointer(event) {
            self.follow(cx, pointer);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tap_stays_near_and_a_drag_is_none() {
        let mut press = Press::<usize>::default();
        let there = |at: Vec2d| (at.x < 100.0).then_some(7);
        for (way, tapped) in [(10.0, Some(7)), (13.0, None)] {
            assert_eq!(press.follow(Pointer::Down(dvec2(50.0, 50.0)), there), None);
            assert_eq!(press.on(), Some(7));
            assert_eq!(press.follow(Pointer::Move(dvec2(50.0, 50.0 + way)), there), None);
            assert_eq!(press.on(), tapped);
            assert_eq!(press.follow(Pointer::Up(dvec2(50.0, 50.0)), there), tapped);
            assert_eq!(press.on(), None);
        }
        press.follow(Pointer::Down(dvec2(150.0, 50.0)), there);
        assert_eq!(press.follow(Pointer::Up(dvec2(50.0, 50.0)), there), None);
        press.follow(Pointer::Down(dvec2(50.0, 50.0)), there);
        press.follow(Pointer::Cancel, there);
        assert_eq!(press.follow(Pointer::Up(dvec2(50.0, 50.0)), there), None);
    }

    #[test]
    fn a_progress_line_is_followed_beyond_its_ends() {
        let line = Rect { pos: dvec2(10.0, 0.0), size: dvec2(100.0, 20.0) };
        let mut held = None;
        let mut follow = |pointer| (scrub(&mut held, line, 60.0, pointer), held);
        assert_eq!(follow(Pointer::Move(dvec2(60.0, 10.0))), (Scrub::Nothing, None));
        assert_eq!(follow(Pointer::Down(dvec2(60.0, 30.0))), (Scrub::Nothing, None));
        assert_eq!(follow(Pointer::Down(dvec2(60.0, 10.0))), (Scrub::Held, Some(30.0)));
        assert_eq!(follow(Pointer::Move(dvec2(300.0, 90.0))), (Scrub::Held, Some(60.0)));
        assert_eq!(follow(Pointer::Up(dvec2(0.0, 90.0))), (Scrub::LetGo(0.0), None));
        follow(Pointer::Down(dvec2(60.0, 10.0)));
        assert_eq!(follow(Pointer::Cancel), (Scrub::Held, None));
        assert_eq!(follow(Pointer::Up(dvec2(60.0, 10.0))), (Scrub::Nothing, None));
    }

    #[test]
    fn a_long_text_is_cut_where_it_does_not_show() {
        assert_eq!(pieces(""), [""]);
        assert_eq!(pieces("Hello\nthere"), ["Hello\nthere"]);
        let line = "word ".repeat(100);
        let lines = [line.as_str(); 20].join("\n");
        let parts = pieces(&lines);
        assert!(parts.len() > 5 && parts.iter().all(|part| part.len() <= PIECE));
        assert_eq!(parts.join("\n"), lines);
        for (sentence, end) in [("One word follows the other. ", '.'), ("word ", 'd')] {
            let paragraph = sentence.repeat(1000);
            let parts = pieces(&paragraph);
            assert!(parts.iter().all(|part| part.len() <= PIECE));
            assert!(parts[..parts.len() - 1].iter().all(|part| part.ends_with(end)));
            assert_eq!(parts.join(" "), paragraph);
        }
        let signs = "語".repeat(PIECE * 2 + 1);
        assert_eq!(pieces(&signs).iter().map(|part| part.chars().count()).collect::<Vec<_>>(), [PIECE, PIECE, 1]);
        assert_eq!(pieces(&signs).concat(), signs);
        let empty = "\n".repeat(PIECE * 2);
        assert_eq!(pieces(&empty).join("\n"), empty);
    }

    #[test]
    fn short_texts_fit_their_places() {
        assert_eq!([0, 1, 2].map(|number| count(number, "photo")), ["0 photos", "1 photo", "2 photos"]);
        assert_eq!(shorten("Zephyr", 6), "Zephyr");
        assert_eq!(shorten("Zéphyr song", 8), "Zéphyr…");
    }
}
