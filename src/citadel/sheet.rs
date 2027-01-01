//! A table on screen: it slides under the finger in both directions, below its letters and beside its numbers.

use super::table::{column_name, Table};
use crate::list::{Pointer, TAP_DISTANCE};
use makepad_widgets::*;
use std::cell::RefCell;
use std::rc::Rc;

const ROW: f64 = 40.0;
const HEAD: f64 = 30.0;
const NARROW: f64 = 64.0;
const WIDE: f64 = 230.0;
const INSET: f64 = 8.0;
const SIZE: f32 = 12.0;
/// So many rows tell how wide a column is.
const SAMPLE: usize = 300;
/// Longer texts are cut in any case.
const MOST_LETTERS: usize = 60;
/// How much of its speed the table keeps from one picture to the next.
const SLOWING: f64 = 0.95;
const STOPPED: f64 = 0.4;

const INK: Vec4 = vec4(236.0 / 255.0, 234.0 / 255.0, 228.0 / 255.0, 1.0);
const QUIET: Vec4 = vec4(163.0 / 255.0, 168.0 / 255.0, 179.0 / 255.0, 1.0);
const AMBER: Vec4 = vec4(212.0 / 255.0, 154.0 / 255.0, 66.0 / 255.0, 1.0);
const PANEL: Vec4 = vec4(23.0 / 255.0, 25.0 / 255.0, 30.0 / 255.0, 1.0);
const LINE: Vec4 = vec4(46.0 / 255.0, 50.0 / 255.0, 59.0 / 255.0, 1.0);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Finger {
    #[default]
    Up,
    Resting { start: Vec2d },
    /// Along one direction only, so that a row stays in sight.
    Sliding { at: Vec2d, across: bool },
}

#[derive(Script, ScriptHook, Widget)]
pub struct CitadelTable {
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
    draw_fill: DrawColor,
    #[live]
    draw_text: DrawText,
    #[rust]
    tables: Rc<RefCell<Vec<Table>>>,
    #[rust]
    sheet: usize,
    /// How many empty rows and columns there are behind the last ones, for new cells.
    #[rust]
    spare: (usize, usize),
    #[rust]
    widths: Vec<f64>,
    /// The longest text of each column, until it is known how wide that is.
    #[rust]
    longest: Vec<String>,
    #[rust]
    rows: usize,
    #[rust]
    scroll: Vec2d,
    #[rust]
    finger: Finger,
    #[rust]
    speed: Vec2d,
    #[rust]
    frame: NextFrame,
    #[rust]
    chosen: Option<(usize, usize)>,
    /// How much room there was. The keyboard takes some.
    #[rust]
    room: f64,
}

fn letters_wide(text: &str) -> f64 {
    text.chars().take(MOST_LETTERS).map(|letter| if letter.is_ascii() { 1.0 } else { 1.6 }).sum()
}

fn is_number(text: &str) -> bool {
    text.trim_end_matches('%').parse::<f64>().is_ok()
}

impl CitadelTable {
    pub fn show(&mut self, cx: &mut Cx, tables: Rc<RefCell<Vec<Table>>>, sheet: usize, spare: (usize, usize)) {
        (self.tables, self.sheet, self.spare) = (tables, sheet, spare);
        self.scroll = Vec2d::default();
        self.speed = Vec2d::default();
        self.chosen = None;
        self.measure(cx);
    }

    /// The table has changed.
    pub fn measure(&mut self, cx: &mut Cx) {
        let tables = self.tables.borrow();
        let Some(table) = tables.get(self.sheet) else { return };
        self.rows = table.rows.len() + self.spare.0;
        let columns = table.columns() + self.spare.1;
        self.widths.resize(columns, NARROW);
        let mut longest = vec![""; columns];
        for row in table.rows.iter().take(SAMPLE) {
            for (longest, cell) in longest.iter_mut().zip(row) {
                let line = cell.text.split('\n').next().unwrap_or_default();
                if letters_wide(line) > letters_wide(longest) {
                    *longest = line;
                }
            }
        }
        self.longest = longest.into_iter().map(|line| line.chars().take(MOST_LETTERS).collect()).collect();
        drop(tables);
        if self.chosen.is_some_and(|(row, column)| row >= self.rows || column >= self.widths.len()) {
            self.chosen = None;
        }
        self.area.redraw(cx);
    }

    fn gutter(&self) -> f64 {
        20.0 + self.rows.max(10).to_string().len() as f64 * 7.5
    }

    fn most(&self, screen: Vec2d) -> Vec2d {
        let (wide, high) = (self.widths.iter().sum::<f64>(), self.rows as f64 * ROW);
        dvec2((wide - screen.x + self.gutter()).max(0.0), (high - screen.y + HEAD).max(0.0))
    }

    fn move_by(&mut self, cx: &mut Cx, by: Vec2d) {
        let most = self.most(self.area.rect(cx).size);
        let to = self.scroll + by;
        self.scroll = dvec2(to.x.clamp(0.0, most.x), to.y.clamp(0.0, most.y));
        self.area.redraw(cx);
    }

    /// Chooses a cell, and brings it into sight.
    pub fn choose(&mut self, cx: &mut Cx, cell: Option<(usize, usize)>) {
        self.chosen = cell.filter(|(row, column)| *row < self.rows && *column < self.widths.len());
        self.speed = Vec2d::default();
        self.scroll = self.in_sight(self.area.rect(cx).size);
        self.area.redraw(cx);
    }

    /// Where the table lies so that the chosen cell is on screen.
    fn in_sight(&self, screen: Vec2d) -> Vec2d {
        let inner = screen - dvec2(self.gutter(), HEAD);
        let Some((row, column)) = self.chosen.filter(|_| inner.x > 0.0 && inner.y > 0.0) else { return self.scroll };
        let (left, top) = (self.widths[..column].iter().sum::<f64>(), row as f64 * ROW);
        let near = |at: f64, size: f64, from: f64, room: f64| from.min(at).max(at + size.min(room) - room);
        dvec2(near(left, self.widths[column], self.scroll.x, inner.x), near(top, ROW, self.scroll.y, inner.y))
    }

    /// Which cell is at a point.
    fn cell_at(&self, cx: &Cx, at: Vec2d) -> Option<(usize, usize)> {
        let rect = self.area.rect(cx);
        let inner = at - rect.pos - dvec2(self.gutter(), HEAD);
        if !rect.contains(at) || inner.x < 0.0 || inner.y < 0.0 {
            return None;
        }
        let row = ((inner.y + self.scroll.y) / ROW) as usize;
        let mut left = -self.scroll.x;
        let column = self.widths.iter().position(|wide| {
            left += wide;
            inner.x < left
        })?;
        (row < self.rows).then_some((row, column))
    }

    /// Returns the cell that was tapped.
    pub fn follow(&mut self, cx: &mut Cx, pointer: Pointer) -> Option<(usize, usize)> {
        match pointer {
            Pointer::Down(at) if self.area.rect(cx).contains(at) => {
                // A touch that stops the table is not meant for a cell.
                let moving = self.speed.length() > 2.0;
                self.speed = Vec2d::default();
                self.finger = if moving { Finger::Up } else { Finger::Resting { start: at } };
                if moving {
                    self.finger = Finger::Sliding { at, across: false };
                }
            }
            Pointer::Down(_) => {}
            Pointer::Move(at) => match self.finger {
                Finger::Resting { start } if (at - start).length() > TAP_DISTANCE => {
                    let way = at - start;
                    self.finger = Finger::Sliding { at, across: way.x.abs() > way.y.abs() };
                }
                Finger::Sliding { at: before, across } => {
                    let way = before - at;
                    let way = if across { dvec2(way.x, 0.0) } else { dvec2(0.0, way.y) };
                    self.speed = self.speed * 0.5 + way * 0.5;
                    self.finger = Finger::Sliding { at, across };
                    self.move_by(cx, way);
                }
                _ => {}
            },
            Pointer::Up(at) => match std::mem::take(&mut self.finger) {
                Finger::Resting { .. } => return self.cell_at(cx, at),
                Finger::Sliding { .. } => self.frame = cx.new_next_frame(),
                Finger::Up => {}
            },
            Pointer::Cancel => self.finger = Finger::Up,
        }
        None
    }

    /// Whether a finger moves the table sideways, so that this is not a swipe back.
    pub fn holding(&self) -> bool {
        matches!(self.finger, Finger::Sliding { across: true, .. })
    }

    pub fn pass_time(&mut self, cx: &mut Cx, event: &Event) {
        if self.frame.is_event(event).is_some() && self.finger == Finger::Up && self.speed.length() > STOPPED {
            self.move_by(cx, self.speed);
            self.speed = self.speed * SLOWING;
            self.frame = cx.new_next_frame();
        }
        if let Event::Scroll(wheel) = event {
            if self.area.rect(cx).contains(wheel.abs) {
                self.move_by(cx, wheel.scroll);
            }
        }
    }

    fn fill(&mut self, cx: &mut Cx2d, pos: Vec2d, size: Vec2d, color: Vec4) {
        self.draw_fill.color = color;
        self.draw_fill.draw_abs(cx, Rect { pos, size });
    }

    /// A text with its middle at a height, cut where its place ends.
    fn write(&mut self, cx: &mut Cx2d, pos: Vec2d, wide: f64, text: &str, color: Vec4, right: bool) {
        let line = text.split('\n').next().unwrap_or_default();
        // Nothing narrower than this is ever read.
        let mut line: String = line.chars().take((wide / 3.0) as usize + 1).collect();
        let mut size = self.measure_text(cx, &line);
        for _ in 0..4 {
            if size.x <= wide || line.is_empty() {
                break;
            }
            let count = line.chars().count();
            let fits = ((count as f64 * wide / size.x) as usize).clamp(1, count.max(2) - 1);
            line = line.chars().take(fits.saturating_sub(1).max(1)).collect::<String>().trim_end().to_string() + "…";
            size = self.measure_text(cx, &line);
        }
        self.draw_text.color = color;
        let left = if right { pos.x + wide - size.x } else { pos.x };
        self.draw_text.draw_abs(cx, dvec2(left, pos.y - size.y * 0.5), &line);
    }

    fn measure_text(&mut self, cx: &mut Cx2d, text: &str) -> Vec2d {
        self.draw_text.text_style.font_size = SIZE;
        let size = self.draw_text.layout(cx, 0.0, 0.0, None, false, Align::default(), text).size_in_lpxs;
        dvec2(f64::from(size.width), f64::from(size.height))
    }
}

impl Widget for CitadelTable {
    fn draw_walk(&mut self, cx: &mut Cx2d, _scope: &mut Scope, walk: Walk) -> DrawStep {
        cx.begin_turtle(walk, self.layout);
        let screen = cx.turtle().rect();
        let tables = self.tables.clone();
        let tables = tables.borrow();
        for (column, text) in std::mem::take(&mut self.longest).into_iter().enumerate() {
            self.widths[column] = (self.measure_text(cx, &text).x.ceil() + INSET * 2.0 + 2.0).clamp(NARROW, WIDE);
        }
        if std::mem::replace(&mut self.room, screen.size.y) > screen.size.y {
            self.scroll = self.in_sight(screen.size);
        }
        let most = self.most(screen.size);
        self.scroll = dvec2(self.scroll.x.clamp(0.0, most.x), self.scroll.y.clamp(0.0, most.y));
        let gutter = self.gutter();
        let corner = screen.pos + dvec2(gutter, HEAD);
        let inner = screen.size - dvec2(gutter, HEAD);
        if let Some(table) = tables.get(self.sheet).filter(|_| inner.x > 0.0 && inner.y > 0.0) {
            let first = (self.scroll.y / ROW) as usize;
            let rows = first..(((self.scroll.y + inner.y) / ROW).ceil() as usize).min(self.rows);
            let mut left = -self.scroll.x;
            let columns: Vec<_> = self.widths.iter().enumerate().map(|(column, wide)| {
                left += wide;
                (column, left - wide, *wide)
            }).filter(|(_, left, wide)| left + wide > 0.0 && *left < inner.x).collect();
            let top = |row: usize| corner.y + row as f64 * ROW - self.scroll.y;
            let tops: Vec<_> = rows.map(|row| (row, top(row))).collect();

            self.fill(cx, screen.pos, dvec2(screen.size.x, HEAD), PANEL);
            let side = |pos: Vec2d, wide: f64, high: f64| (Walk { abs_pos: Some(pos), ..Walk::fixed(wide, high) }, Layout::default());
            let (place, layout) = side(screen.pos + dvec2(gutter, 0.0), inner.x, HEAD);
            cx.begin_turtle(place, layout);
            for (column, left, wide) in &columns {
                let color = if self.chosen.is_some_and(|(_, chosen)| chosen == *column) { AMBER } else { QUIET };
                let pos = dvec2(corner.x + left + INSET, screen.pos.y + HEAD * 0.5);
                self.write(cx, pos, wide - INSET * 2.0, &column_name(*column), color, false);
            }
            cx.end_turtle();
            let (place, layout) = side(screen.pos + dvec2(0.0, HEAD), gutter, inner.y);
            cx.begin_turtle(place, layout);
            self.fill(cx, screen.pos + dvec2(0.0, HEAD), dvec2(gutter, inner.y), PANEL);
            for (row, top) in &tops {
                let color = if self.chosen.is_some_and(|(chosen, _)| chosen == *row) { AMBER } else { QUIET };
                self.write(cx, dvec2(screen.pos.x + 6.0, top + ROW * 0.5), gutter - 12.0, &(row + 1).to_string(), color, true);
            }
            cx.end_turtle();
            let (place, layout) = side(corner, inner.x, inner.y);
            cx.begin_turtle(place, layout);
            for (_, top) in &tops {
                self.fill(cx, dvec2(corner.x, top + ROW - 1.0), dvec2(inner.x, 1.0), LINE);
            }
            for (_, left, wide) in &columns {
                let end = tops.last().map_or(corner.y, |(_, top)| top + ROW).min(corner.y + inner.y);
                self.fill(cx, dvec2(corner.x + left + wide - 1.0, corner.y), dvec2(1.0, end - corner.y), LINE);
            }
            if let Some((row, column)) = self.chosen {
                let found = tops.iter().find(|(number, _)| *number == row).zip(columns.iter().find(|(number, ..)| *number == column));
                if let Some(((_, top), (_, left, wide))) = found {
                    let (pos, size) = (dvec2(corner.x + left, *top), dvec2(*wide, ROW));
                    self.fill(cx, pos, size, AMBER);
                    self.fill(cx, pos + dvec2(2.0, 2.0), size - dvec2(5.0, 5.0), PANEL);
                }
            }
            for (row, top) in &tops {
                for (column, left, wide) in &columns {
                    let Some(cell) = table.get(*row, *column) else { continue };
                    let pos = dvec2(corner.x + left + INSET, top + ROW * 0.5);
                    self.write(cx, pos, wide - INSET * 2.0, &cell.text, INK, is_number(&cell.text));
                }
            }
            if most.y > 0.0 {
                let high = (inner.y * inner.y / (inner.y + most.y)).max(24.0);
                let at = corner + dvec2(inner.x - 3.0, (inner.y - high) * self.scroll.y / most.y);
                self.fill(cx, at, dvec2(3.0, high), QUIET);
            }
            cx.end_turtle();
        }
        cx.end_turtle_with_area(&mut self.area);
        DrawStep::done()
    }

    fn handle_event(&mut self, _cx: &mut Cx, _event: &Event, _scope: &mut Scope) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_stand_at_the_right() {
        assert!(["1", "-2.5", "12%", "1e3"].into_iter().all(is_number));
        assert!(!["", "a", "1 a", "2027-01-01"].into_iter().any(is_number));
        assert!(letters_wide("語語") > letters_wide("ab"));
    }
}
