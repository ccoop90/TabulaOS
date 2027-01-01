//! Shows a page as a scrolling list of blocks.

use super::page::{Block, Kind};
use crate::list::{Pointer, Press, TAP_DISTANCE};
use makepad_widgets::html::Html;
use makepad_widgets::makepad_html::HtmlDoc;
use makepad_widgets::text_flow::TextFlow;
use makepad_widgets::*;

/// Where the links on screen are. A link that followed the finger itself would keep the page
/// from scrolling, so the page finds out what was tapped.
#[derive(Default)]
struct DrawnLinks {
    links: Vec<(String, Vec<Area>)>,
    pressed: Option<String>,
}

/// A link in a page, made by `Html` for every `a`.
#[derive(Script, Widget)]
pub struct AlmanacLink {
    #[uid]
    uid: WidgetUid,
    #[source]
    source: ScriptObjectRef,
    #[walk]
    walk: Walk,
    #[layout]
    layout: Layout,
    #[redraw]
    #[rust]
    area: Area,
    #[live]
    color: Vec4f,
    #[live]
    pressed_color: Vec4f,
    #[live]
    text: ArcStringMut,
    #[rust]
    address: String,
}

impl ScriptHook for AlmanacLink {
    fn on_after_new_scoped(&mut self, _vm: &mut ScriptVm, scope: &mut Scope) {
        let Some(doc) = scope.props.get::<HtmlDoc>() else {
            return;
        };
        let mut walker = doc.new_walker_with_index(scope.index + 1);
        while let Some((name, value)) = walker.while_attr_lc() {
            if name == live_id!(href) {
                self.address = value.to_string();
            }
        }
    }
}

impl Widget for AlmanacLink {
    fn handle_event(&mut self, _cx: &mut Cx, _event: &Event, _scope: &mut Scope) {}

    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, _walk: Walk) -> DrawStep {
        let Some(flow) = scope.data.get_mut::<TextFlow>() else {
            return DrawStep::done();
        };
        let pressed = cx.global::<DrawnLinks>().pressed.as_ref() == Some(&self.address);
        flow.areas_tracker.push_tracker();
        flow.font_colors.push(if pressed { self.pressed_color } else { self.color });
        flow.draw_text(cx, self.text.as_ref());
        flow.font_colors.pop();
        let (start, end) = flow.areas_tracker.pop_tracker();
        let areas = flow.areas_tracker.areas[start..end].to_vec();
        self.area = areas.first().copied().unwrap_or_default();
        cx.global::<DrawnLinks>().links.push((self.address.clone(), areas));
        DrawStep::done()
    }

    fn text(&self) -> String {
        self.text.as_ref().to_string()
    }

    fn set_text(&mut self, cx: &mut Cx, text: &str) {
        if self.text.as_ref() != text {
            self.text.as_mut_empty().push_str(text);
            self.redraw(cx);
        }
    }
}

#[derive(Script, ScriptHook, Widget)]
pub struct AlmanacPage {
    #[deref]
    view: View,
    #[rust]
    blocks: Vec<Block>,
    #[rust(13.0)]
    size: f32,
    #[rust]
    pressed: Option<(String, Vec2d)>,
    /// The blocks on screen, which Folio lets the user tap.
    #[rust]
    drawn: Vec<(usize, WidgetRef)>,
    #[rust]
    block: Press<usize>,
    #[rust]
    tapped: Option<usize>,
}

impl AlmanacPage {
    pub fn show(&mut self, cx: &mut Cx, blocks: Vec<Block>, place: (usize, f64)) {
        self.blocks = blocks;
        self.go_to(cx, place);
    }

    /// Where the page stands, to return to it.
    pub fn place(&self, cx: &mut Cx) -> (usize, f64) {
        let list = self.view.portal_list(cx, ids!(blocks));
        (list.first_id(), list.scroll_position())
    }

    pub fn go_to(&mut self, cx: &mut Cx, (block, scroll): (usize, f64)) {
        self.view.portal_list(cx, ids!(blocks)).set_first_id_and_scroll(block, scroll);
        self.press(cx, None);
        self.view.redraw(cx);
    }

    pub fn set_size(&mut self, cx: &mut Cx, size: f32) {
        self.size = size;
        self.view.redraw(cx);
    }

    fn press(&mut self, cx: &mut Cx, pressed: Option<(String, Vec2d)>) {
        let link = pressed.as_ref().map(|(link, _)| link.clone());
        self.pressed = pressed;
        if cx.global::<DrawnLinks>().pressed != link {
            cx.global::<DrawnLinks>().pressed = link;
            self.view.redraw(cx);
        }
    }

    /// The block that was tapped beside its links.
    pub fn take_block(&mut self) -> Option<usize> {
        self.tapped.take()
    }

    /// Returns the address of a link that was tapped.
    pub fn follow(&mut self, cx: &mut Cx, pointer: Pointer) -> Option<String> {
        let link = self.follow_link(cx, pointer);
        let list = self.view.portal_list(cx, ids!(blocks));
        let free = self.pressed.is_none() && !list.was_scrolling();
        let drawn = &self.drawn;
        self.tapped = self.block.follow(pointer, |at| {
            let ready = free && list.area().rect(cx).contains(at);
            drawn.iter().find(|(_, row)| ready && row.area().rect(cx).contains(at)).map(|(index, _)| *index)
        });
        link
    }

    fn follow_link(&mut self, cx: &mut Cx, pointer: Pointer) -> Option<String> {
        match pointer {
            Pointer::Down(at) => {
                let list = self.view.portal_list(cx, ids!(blocks));
                let ready = !list.was_scrolling() && list.area().rect(cx).contains(at);
                let links = std::mem::take(&mut cx.global::<DrawnLinks>().links);
                // Fingers are wider than letters, so the nearest link within reach counts.
                let distance = |areas: &[Area]| {
                    areas.iter().map(|area| beside(area.clipped_rect(cx), at)).fold(f64::MAX, f64::min)
                };
                let near = links
                    .iter()
                    .filter(|_| ready)
                    .map(|(link, areas)| (distance(areas), link))
                    .filter(|(distance, _)| *distance <= 10.0)
                    .min_by(|(one, _), (other, _)| one.total_cmp(other))
                    .map(|(_, link)| (link.clone(), at));
                cx.global::<DrawnLinks>().links = links;
                self.press(cx, near);
            }
            Pointer::Move(at) => {
                if self.pressed.as_ref().is_some_and(|(_, start)| (at - *start).length() > TAP_DISTANCE) {
                    self.press(cx, None);
                }
            }
            Pointer::Up(at) => {
                let pressed = self.pressed.take();
                self.press(cx, None);
                return pressed
                    .filter(|(_, start)| (at - *start).length() <= TAP_DISTANCE)
                    .map(|(link, _)| link);
            }
            Pointer::Cancel => self.press(cx, None),
        }
        None
    }
}

/// How far a point is from a rectangle, which may be empty because it is off screen.
fn beside(rect: Rect, at: Vec2d) -> f64 {
    if rect.size.x <= 0.0 || rect.size.y <= 0.0 {
        return f64::MAX;
    }
    let outside = |at: f64, start: f64, size: f64| (start - at).max(at - start - size).max(0.0);
    dvec2(outside(at.x, rect.pos.x, rect.size.x), outside(at.y, rect.pos.y, rect.size.y)).length()
}

impl Widget for AlmanacPage {
    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        cx.global::<DrawnLinks>().links.clear();
        while let Some(item) = self.view.draw_walk(cx, scope, walk).step() {
            let Some(mut list) = item.borrow_mut::<PortalList>() else {
                continue;
            };
            self.drawn.clear();
            list.set_item_range(cx, 0, self.blocks.len());
            while let Some(index) = list.next_visible_item(cx) {
                let Some(block) = self.blocks.get(index) else {
                    continue;
                };
                let (template, scale) = match block.kind {
                    Kind::Heading(1) => (id!(LargeHeading), 1.5),
                    Kind::Heading(2) => (id!(Heading), 1.2),
                    Kind::Heading(_) => (id!(Heading), 1.05),
                    Kind::Text => (id!(TextBlock), 1.0),
                    Kind::Item(0) => (id!(Item), 1.0),
                    Kind::Item(1) => (id!(InnerItem), 1.0),
                    Kind::Item(_) => (id!(InmostItem), 1.0),
                    Kind::Task(0, _) => (id!(Task), 1.0),
                    Kind::Task(1, _) => (id!(InnerTask), 1.0),
                    Kind::Task(..) => (id!(InmostTask), 1.0),
                    Kind::Quote => (id!(Quote), 1.0),
                    Kind::Code => (id!(CodeBlock), 0.9),
                    Kind::Pair => (id!(Pair), 0.9),
                    Kind::Record => (id!(Record), 0.95),
                    Kind::Rule => (id!(Rule), 1.0),
                };
                let row = list.item(cx, index, template);
                for (id, text) in [(ids!(marker), &block.marker), (ids!(body), &block.html)] {
                    let part = row.widget(cx, id);
                    if let Some(mut html) = part.borrow_mut::<Html>() {
                        html.text_flow.font_size = self.size * scale;
                    }
                    part.set_text(cx, text);
                }
                if let Kind::Task(_, done) = block.kind {
                    row.view(cx, ids!(tick)).set_uniform(cx, live_id!(done), &[if done { 1.0 } else { 0.0 }]);
                }
                row.draw_all(cx, &mut Scope::empty());
                self.drawn.push((index, row));
            }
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

    #[test]
    fn the_distance_to_a_link_is_measured_to_its_edge() {
        let rect = Rect { pos: dvec2(10.0, 10.0), size: dvec2(20.0, 10.0) };
        assert_eq!(beside(rect, dvec2(15.0, 12.0)), 0.0);
        assert_eq!(beside(rect, dvec2(33.0, 24.0)), 5.0);
        assert_eq!(beside(Rect::default(), dvec2(0.0, 0.0)), f64::MAX);
    }
}
