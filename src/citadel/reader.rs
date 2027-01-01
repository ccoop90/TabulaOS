//! One file, opened in Citadel: a text, a table, the pages of a document, or its words to change them.
//!
//! Texts and plain tables are read and written here. Pages are painted by `citadel-pages.py`, and what is inside
//! of an office document is the work of `citadel-service.py`, which Citadel asks for it.

use super::files::{ending, name_of};
use super::paper::{CitadelPaper, Mark, Want};
use super::sheet::CitadelTable;
use super::table::{self, column_name, Cell, Table};
use super::text::{self, Form, Saved, Text};
use crate::folio::notes::Stamp;
use crate::folio::{self, FolioEditor};
use crate::list::{pointer, shorten, Place, Pointer, Row, SlateList, Style};
use crate::service::Service;
use makepad_widgets::*;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

const PAINTER: &str = "citadel-pages.py";
/// How long the painter waits for somebody who looks at another app.
const AWAY: Duration = Duration::from_secs(120);
/// So many empty rows and columns follow a table of an office document.
const SPARE: (usize, usize) = (20, 4);
const MOST_MARKS: usize = 1000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Kind {
    #[default]
    Text,
    /// A text that is a table: CSV or TSV.
    Plain,
    Pdf,
    /// An office document with words, or one with tables.
    Words,
    Cells,
    /// One in an old form, which can only be looked at.
    Old,
}

fn kind_of(path: &Path) -> Kind {
    match ending(path).as_str() {
        "csv" | "tsv" => Kind::Plain,
        "pdf" => Kind::Pdf,
        "docx" | "odt" | "pptx" | "odp" => Kind::Words,
        "xlsx" | "ods" => Kind::Cells,
        "doc" | "rtf" | "xls" | "ppt" => Kind::Old,
        _ => Kind::Text,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Mode {
    /// Nothing to show yet, or for good. `status` says why.
    #[default]
    Waiting,
    Source,
    Grid,
    Pages,
    Secret,
    /// The paragraphs of a document, and one of them.
    Lines,
    Line(usize),
}

/// What the user has to decide first.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Question {
    /// There are changes that are not saved.
    Leave,
    /// It was not saved. `anyway` tells whether it can be.
    Again { message: String, anyway: bool },
}

/// A paragraph: its number in the document if it is there already, and its text.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Line {
    was: Option<usize>,
    text: String,
}

#[derive(Default)]
pub struct Reader {
    path: PathBuf,
    kind: Kind,
    mode: Mode,
    status: String,
    pub note: String,
    /// What Citadel's helper should do next, with what it is called.
    asks: Vec<(&'static str, Value)>,
    question: Option<Question>,
    /// Whether the page closes once everything is saved, and whether it can close now.
    leaving: bool,
    done: bool,
    changed: bool,

    form: Form,
    stamp: Option<Stamp>,
    parts: Vec<String>,
    part: usize,

    tables: Rc<RefCell<Vec<Table>>>,
    divider: char,
    ends: bool,
    sheet: usize,
    chosen: Option<(usize, usize)>,
    /// What was typed for the chosen cell.
    typed: Option<String>,
    edits: BTreeMap<(usize, usize, usize), String>,

    /// What an office document was like when it was read.
    known: String,
    lines: Vec<Line>,
    heads: BTreeMap<usize, String>,
    headings: Vec<usize>,
    /// Which paragraph each row shows.
    rows: Vec<Option<usize>>,
    stale: bool,

    painter: Service,
    /// Whether the painter has told how large the pages are.
    painted: bool,
    asked: Option<Want>,
    away: Option<Instant>,
    finding: bool,
    marks: usize,
    mark: usize,
    found: Option<String>,

    focus: Option<&'static [LiveId]>,
    wants_keyboard: Option<&'static [LiveId]>,
}

fn with_paper<R>(ui: &WidgetRef, cx: &mut Cx, run: impl FnOnce(&mut CitadelPaper, &mut Cx) -> R) -> Option<R> {
    let paper = ui.widget(cx, ids!(citadel_paper));
    let result = paper.borrow_mut::<CitadelPaper>().map(|mut paper| run(&mut paper, cx));
    result
}

fn with_table<R>(ui: &WidgetRef, cx: &mut Cx, run: impl FnOnce(&mut CitadelTable, &mut Cx) -> R) -> Option<R> {
    let table = ui.widget(cx, ids!(citadel_table));
    let result = table.borrow_mut::<CitadelTable>().map(|mut table| run(&mut table, cx));
    result
}

fn read_marks(places: &Value) -> Vec<Mark> {
    places.as_array().into_iter().flatten().take(MOST_MARKS).filter_map(|place| {
        let number = |at: usize| place[at].as_f64();
        Some(Mark {
            page: place[0].as_u64()? as usize,
            rect: Rect { pos: dvec2(number(1)?, number(2)?), size: dvec2(number(3)?, number(4)?) },
        })
    }).collect()
}

fn read_tables(sheets: &Value) -> Vec<Table> {
    sheets.as_array().into_iter().flatten().map(|sheet| {
        let row = |row: &Value| row.as_array().into_iter().flatten().map(|cell| Cell::new(cell.as_str().unwrap_or_default())).collect();
        let mut table = Table {
            name: sheet["name"].as_str().unwrap_or_default().to_string(),
            rows: sheet["rows"].as_array().into_iter().flatten().map(row).collect(),
        };
        for (place, raw) in sheet["raw"].as_object().into_iter().flatten() {
            let Some((row, column)) = place.split_once(',').and_then(|(row, column)| Some((row.parse().ok()?, column.parse().ok()?))) else { continue };
            if let Some(cell) = table.rows.get_mut::<usize>(row).and_then(|row| row.get_mut::<usize>(column)) {
                cell.raw = raw.as_str().map(Box::from);
            }
        }
        table
    }).collect()
}

impl Reader {
    /// Opens a file, and forgets the one before.
    pub fn open(&mut self, cx: &mut Cx, ui: &WidgetRef, path: &Path) {
        self.close(cx, ui);
        self.kind = kind_of(path);
        self.path = path.to_path_buf();
        match self.kind {
            Kind::Text | Kind::Plain => self.read_text(cx, ui),
            _ => self.start_painter(),
        }
    }

    pub fn close(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        self.painter.cut_off();
        with_paper(ui, cx, |paper, cx| paper.show(cx, Vec::new(), false));
        for field in [ids!(citadel_code), ids!(citadel_body), ids!(citadel_secret), ids!(citadel_find), ids!(citadel_value)] {
            ui.text_input(cx, field).set_text(cx, "");
        }
        *self = Self::default();
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn has_changes(&self) -> bool {
        self.changed || self.typed.is_some()
    }

    pub fn take_ask(&mut self) -> Option<(&'static str, Value)> {
        (!self.asks.is_empty()).then(|| self.asks.remove(0))
    }

    /// Whether the page can be closed, once.
    pub fn take_done(&mut self) -> bool {
        std::mem::take(&mut self.done)
    }

    pub fn take_wants_keyboard(&mut self) -> Option<&'static [LiveId]> {
        self.wants_keyboard.take()
    }

    fn read_text(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        match Text::read(&self.path) {
            Ok(read) => {
                (self.form, self.stamp) = (read.form, Some(read.stamp));
                self.take_text(read.text);
                if self.kind == Kind::Plain {
                    self.show_grid(cx, ui);
                } else {
                    self.show_part(cx, ui, 0);
                }
            }
            Err(error) => self.fail(error),
        }
    }

    fn take_text(&mut self, text: String) {
        self.parts = text::parts(&text);
        self.part = 0;
    }

    fn fail(&mut self, status: String) {
        self.mode = Mode::Waiting;
        self.status = status;
    }

    fn show_part(&mut self, cx: &mut Cx, ui: &WidgetRef, part: usize) {
        self.part = part.min(self.parts.len().saturating_sub(1));
        self.mode = Mode::Source;
        cx.set_key_focus(Area::Empty);
        let field = ui.text_input(cx, ids!(citadel_code));
        field.set_text(cx, self.parts.get(self.part).map_or("", String::as_str));
    }

    fn show_grid(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        if self.kind == Kind::Plain {
            let text = self.parts.concat();
            self.divider = table::divider(&text, ending(&self.path) == "tsv");
            self.ends = text.ends_with('\n');
            *self.tables.borrow_mut() = vec![Table { name: String::new(), rows: table::read(&text, self.divider) }];
        }
        self.mode = Mode::Grid;
        self.show_sheet(cx, ui, self.sheet);
    }

    fn show_sheet(&mut self, cx: &mut Cx, ui: &WidgetRef, sheet: usize) {
        (self.sheet, self.chosen, self.typed) = (sheet, None, None);
        let (tables, spare) = (self.tables.clone(), if self.kind == Kind::Cells { SPARE } else { (0, 0) });
        with_table(ui, cx, |table, cx| table.show(cx, tables, sheet, spare));
    }

    fn start_painter(&mut self) {
        self.painter.cut_off();
        (self.painted, self.asked, self.away) = (false, None, None);
        self.status = "Opening…".to_string();
        let Some(path) = self.path.to_str() else { return self.fail("This name cannot be read.".to_string()) };
        if let Err(error) = self.painter.keep_running(PAINTER, &[path]) {
            log!("mobile-os-shell: Citadel: {error}");
            self.fail("Documents cannot be shown right now.".to_string());
        }
    }

    fn show_pages(&mut self) {
        self.mode = if self.painted { Mode::Pages } else { Mode::Waiting };
        if !self.painter.is_running() {
            self.start_painter();
        }
    }

    /// Reads what can be changed in an office document.
    fn ask_inside(&mut self) {
        self.mode = Mode::Waiting;
        self.status.clear();
        let what = if self.kind == Kind::Cells { "cells" } else { "texts" };
        self.asks.push(("Opening…", json!({"do": what, "file": self.path})));
    }

    /// Takes an answer of Citadel's helper to what was asked here.
    pub fn take_event(&mut self, cx: &mut Cx, ui: &WidgetRef, event: &Value) {
        let message = || event["message"].as_str().unwrap_or("This did not work.").to_string();
        match event["event"].as_str() {
            Some("texts") => {
                self.known = event["stamp"].as_str().unwrap_or_default().to_string();
                let texts = event["texts"].as_array().into_iter().flatten().enumerate();
                self.lines = texts.map(|(number, text)| Line { was: Some(number), text: text.as_str().unwrap_or_default().to_string() }).collect();
                self.heads = event["heads"].as_object().into_iter().flatten().filter_map(|(at, head)| Some((at.parse().ok()?, head.as_str()?.to_string()))).collect();
                self.headings = event["headings"].as_array().into_iter().flatten().filter_map(|at| Some(at.as_u64()? as usize)).collect();
                self.show_lines();
                if self.lines.is_empty() {
                    self.fail("There is no text in this document.".to_string());
                }
            }
            Some("cells") => {
                self.known = event["stamp"].as_str().unwrap_or_default().to_string();
                *self.tables.borrow_mut() = read_tables(&event["sheets"]);
                self.edits.clear();
                let sheet = self.sheet.min(self.tables.borrow().len().saturating_sub(1));
                let chosen = self.chosen;
                self.mode = Mode::Grid;
                if sheet == self.sheet && chosen.is_some() {
                    // It was saved, and stays where it was.
                    with_table(ui, cx, |table, cx| table.measure(cx));
                    self.choose(cx, ui, chosen);
                } else {
                    self.show_sheet(cx, ui, sheet);
                }
            }
            Some("written") => {
                self.saved(PathBuf::from(event["file"].as_str().unwrap_or_default()));
                // The pages are those of before.
                self.painter.cut_off();
                self.painted = false;
                if !self.done {
                    self.ask_inside();
                }
            }
            Some("conflict") => self.question = Some(Question::Again { message: message(), anyway: true }),
            Some("renewed") => {
                let path = PathBuf::from(event["file"].as_str().unwrap_or_default());
                self.open(cx, ui, &path);
                self.note = format!("This is a copy that can be changed: “{}”.", shorten(&name_of(&path), 40));
            }
            _ if self.changed => self.question = Some(Question::Again { message: message(), anyway: false }),
            _ if self.mode == Mode::Waiting => {
                self.note = message();
                // The pages can still be read.
                self.show_pages();
            }
            _ => self.note = message(),
        }
    }

    fn saved(&mut self, path: PathBuf) {
        self.note = match path == self.path {
            true => "Saved.".to_string(),
            false => format!("Saved as “{}”, which is open now.", shorten(&name_of(&path), 40)),
        };
        self.path = path;
        self.changed = false;
        self.question = None;
        self.done = std::mem::take(&mut self.leaving);
    }

    /// Saves it, or a copy of it in a folder.
    fn save(&mut self, copy: Option<PathBuf>, sure: bool) {
        self.question = None;
        self.note.clear();
        match self.kind {
            Kind::Text | Kind::Plain => {
                if self.mode == Mode::Grid {
                    self.write_grid();
                }
                let Some(stamp) = self.stamp else { return };
                match text::save(&self.path, &self.parts.concat(), self.form, stamp, copy.as_deref(), sure) {
                    Ok(Saved::Done(path, stamp)) => {
                        self.stamp = Some(stamp);
                        self.saved(path);
                    }
                    Ok(Saved::Ask(message)) => self.question = Some(Question::Again { message, anyway: true }),
                    Err(message) => self.question = Some(Question::Again { message, anyway: false }),
                }
            }
            Kind::Words | Kind::Cells => {
                let mut request = json!({"file": self.path, "stamp": self.known, "copy": copy, "sure": sure});
                if self.kind == Kind::Words {
                    request["do"] = json!("write_texts");
                    request["texts"] = self.lines.iter().map(|line| json!([line.was, line.text])).collect();
                } else {
                    request["do"] = json!("write_cells");
                    request["cells"] = self.edits.iter().map(|((sheet, row, column), text)| json!([sheet, row, column, text])).collect();
                }
                self.asks.push(("Saving…", request));
            }
            Kind::Pdf | Kind::Old => {}
        }
    }

    /// Writes the table into the text that it came from.
    fn write_grid(&mut self) {
        if self.changed {
            let text = self.tables.borrow().first().map(|table| table::write(&table.rows, self.divider, self.ends)).unwrap_or_default();
            self.take_text(text);
        }
    }

    /// Goes one step back within the file. Returns false if the page can be closed.
    pub fn back(&mut self, cx: &mut Cx, ui: &WidgetRef) -> bool {
        self.note.clear();
        cx.set_key_focus(Area::Empty);
        if self.question.take().is_some() {
            self.leaving = false;
        } else if self.finding {
            self.stop_finding(cx, ui);
        } else if let Mode::Line(_) = self.mode {
            self.show_lines();
        } else if self.chosen.is_some() {
            self.commit(cx, ui);
            self.choose(cx, ui, None);
        } else if self.has_changes() {
            self.question = Some(Question::Leave);
        } else if matches!(self.kind, Kind::Words | Kind::Cells) && matches!(self.mode, Mode::Lines | Mode::Grid) {
            self.show_pages();
        } else {
            return false;
        }
        true
    }

    fn show_lines(&mut self) {
        self.mode = Mode::Lines;
        self.stale = true;
    }

    fn show_line(&mut self, cx: &mut Cx, ui: &WidgetRef, line: usize) {
        self.mode = Mode::Line(line);
        ui.text_input(cx, ids!(citadel_body)).set_text(cx, self.lines.get(line).map_or("", |line| line.text.as_str()));
        self.focus = Some(ids!(citadel_body));
    }

    fn stop_finding(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        (self.finding, self.found, self.marks) = (false, None, 0);
        with_paper(ui, cx, |paper, cx| paper.set_marks(cx, Vec::new()));
    }

    /// Chooses a cell, and shows what is in it.
    fn choose(&mut self, cx: &mut Cx, ui: &WidgetRef, cell: Option<(usize, usize)>) {
        (self.chosen, self.typed) = (cell, None);
        with_table(ui, cx, |table, cx| table.choose(cx, cell));
        let text = cell.map(|(row, column)| {
            let tables = self.tables.borrow();
            let cell = tables.get(self.sheet).and_then(|table| table.get(row, column));
            // The raw form of a plain table has quotes that nobody wants to type.
            cell.map(|cell| cell.raw.as_deref().filter(|_| self.kind == Kind::Cells).unwrap_or(&cell.text).to_string()).unwrap_or_default()
        });
        ui.text_input(cx, ids!(citadel_value)).set_text(cx, &text.unwrap_or_default());
    }

    /// Puts what was typed into the chosen cell.
    fn commit(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let Some((text, (row, column))) = self.typed.take().zip(self.chosen) else { return };
        if let Some(table) = self.tables.borrow_mut().get_mut(self.sheet) {
            table.put(row, column, Cell::new(&text));
        }
        if self.kind == Kind::Cells {
            self.edits.insert((self.sheet, row, column), text);
        }
        self.changed = true;
        with_table(ui, cx, |table, cx| table.measure(cx));
    }

    /// Changes the shape of a plain table.
    fn reshape(&mut self, cx: &mut Cx, ui: &WidgetRef, change: impl FnOnce(&mut Table, usize, usize) -> (usize, usize)) {
        self.commit(cx, ui);
        let Some((row, column)) = self.chosen else { return };
        let (cell, rows, columns) = {
            let mut tables = self.tables.borrow_mut();
            let Some(table) = tables.first_mut() else { return };
            let cell = change(table, row, column);
            (cell, table.rows.len(), table.columns())
        };
        self.changed = true;
        with_table(ui, cx, |table, cx| table.measure(cx));
        let near = (rows > 0 && columns > 0).then(|| (cell.0.min(rows - 1), cell.1.min(columns - 1)));
        self.choose(cx, ui, near);
    }

    pub fn handle_actions(&mut self, cx: &mut Cx, ui: &WidgetRef, actions: &Actions, folder: impl FnOnce(&Path) -> PathBuf) {
        let clicked = |cx: &mut Cx, id: &[LiveId]| ui.button(cx, id).clicked(actions);
        if let Some(text) = ui.text_input(cx, ids!(citadel_code)).changed(actions) {
            if let Some(part) = self.parts.get_mut(self.part).filter(|part| **part != text) {
                *part = text;
                self.changed = true;
                self.note.clear();
            }
        } else if let Some(text) = ui.text_input(cx, ids!(citadel_body)).changed(actions) {
            if let Mode::Line(line) = self.mode {
                if let Some(line) = self.lines.get_mut(line).filter(|line| line.text != text) {
                    line.text = text;
                    self.changed = true;
                    self.note.clear();
                }
            }
        } else if ui.text_input(cx, ids!(citadel_value)).returned(actions).is_some() {
            self.commit(cx, ui);
            // The next one is below, as in every table.
            if let Some((row, column)) = self.chosen {
                let more = self.tables.borrow().get(self.sheet).is_some_and(|table| row + 1 < table.rows.len()) || self.kind == Kind::Cells;
                self.choose(cx, ui, Some((row + usize::from(more), column)));
            }
        } else if let Some(text) = ui.text_input(cx, ids!(citadel_value)).changed(actions) {
            self.typed = Some(text);
            self.note.clear();
        } else if clicked(cx, ids!(citadel_secret_enter)) || ui.text_input(cx, ids!(citadel_secret)).returned(actions).is_some() {
            let field = ui.text_input(cx, ids!(citadel_secret));
            let password = field.text();
            field.set_text(cx, "");
            cx.set_key_focus(Area::Empty);
            self.note.clear();
            self.fail("Opening…".to_string());
            let _ = self.painter.ask(json!({"do": "open", "password": password}));
        } else if ui.text_input(cx, ids!(citadel_find)).returned(actions).is_some() {
            let words = ui.text_input(cx, ids!(citadel_find)).text().trim().to_string();
            cx.set_key_focus(Area::Empty);
            if !words.is_empty() && self.painter.ask(json!({"do": "find", "words": words})).is_ok() {
                self.found = Some("Looking…".to_string());
            }
        } else if clicked(cx, ids!(citadel_find_last)) && self.marks > 0 {
            self.go_to_mark(cx, ui, (self.mark + self.marks - 1) % self.marks);
        } else if clicked(cx, ids!(citadel_find_next)) && self.marks > 0 {
            self.go_to_mark(cx, ui, (self.mark + 1) % self.marks);
        } else if clicked(cx, ids!(citadel_find_open)) {
            if self.finding {
                self.stop_finding(cx, ui);
            } else {
                self.finding = true;
                self.focus = Some(ids!(citadel_find));
            }
        } else if clicked(cx, ids!(citadel_part_last)) && self.part > 0 {
            self.show_part(cx, ui, self.part - 1);
        } else if clicked(cx, ids!(citadel_part_next)) && self.part + 1 < self.parts.len() {
            self.show_part(cx, ui, self.part + 1);
        } else if clicked(cx, ids!(citadel_sheet)) {
            self.commit(cx, ui);
            let sheets = self.tables.borrow().len().max(1);
            self.show_sheet(cx, ui, (self.sheet + 1) % sheets);
        } else if clicked(cx, ids!(citadel_row_add)) {
            self.reshape(cx, ui, |table, row, column| {
                table.add_row(row + 1);
                (row + 1, column)
            });
        } else if clicked(cx, ids!(citadel_row_remove)) {
            self.reshape(cx, ui, |table, row, column| {
                table.remove_row(row);
                (row, column)
            });
        } else if clicked(cx, ids!(citadel_column_add)) {
            self.reshape(cx, ui, |table, row, column| {
                table.add_column(column + 1);
                (row, column + 1)
            });
        } else if clicked(cx, ids!(citadel_column_remove)) {
            self.reshape(cx, ui, |table, row, column| {
                table.remove_column(column);
                (row, column)
            });
        } else if clicked(cx, ids!(citadel_line_done)) {
            cx.set_key_focus(Area::Empty);
            self.show_lines();
        } else if clicked(cx, ids!(citadel_line_add)) {
            if let Mode::Line(line) = self.mode {
                self.lines.insert(line + 1, Line { was: None, text: String::new() });
                self.changed = true;
                self.show_line(cx, ui, line + 1);
            }
        } else if clicked(cx, ids!(citadel_line_remove)) {
            if let Mode::Line(line) = self.mode {
                if self.lines.len() > 1 {
                    self.lines.remove(line);
                } else {
                    self.lines[line].text.clear();
                }
                self.changed = true;
                cx.set_key_focus(Area::Empty);
                self.show_lines();
            }
        } else if clicked(cx, ids!(citadel_way)) {
            self.change_way(cx, ui);
        } else if clicked(cx, ids!(citadel_save)) {
            cx.set_key_focus(Area::Empty);
            self.commit(cx, ui);
            self.save(None, false);
        } else if clicked(cx, ids!(citadel_first)) {
            match self.question.clone() {
                Some(Question::Leave) => {
                    self.leaving = true;
                    self.commit(cx, ui);
                    self.save(None, false);
                }
                Some(Question::Again { anyway: true, .. }) => self.save(None, true),
                _ => {}
            }
        } else if clicked(cx, ids!(citadel_second)) {
            match self.question.take() {
                Some(Question::Leave) => (self.changed, self.typed, self.done) = (false, None, true),
                Some(Question::Again { .. }) => self.save(Some(folder(&self.path)), false),
                None => {}
            }
        } else if clicked(cx, ids!(citadel_stay)) {
            (self.question, self.leaving) = (None, false);
        }
    }

    /// Shows the same file in the other way that there is for it.
    fn change_way(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        self.note.clear();
        cx.set_key_focus(Area::Empty);
        self.stop_finding(cx, ui);
        self.commit(cx, ui);
        self.choose(cx, ui, None);
        match (self.kind, self.mode) {
            (Kind::Plain, Mode::Grid) => {
                self.write_grid();
                self.show_part(cx, ui, 0);
            }
            (Kind::Plain, _) => self.show_grid(cx, ui),
            (Kind::Old, _) => self.asks.push(("Making a new copy…", json!({"do": "renew", "file": self.path}))),
            (Kind::Words | Kind::Cells, Mode::Lines | Mode::Line(_) | Mode::Grid) => {
                if self.changed {
                    self.note = "The pages show what was saved last.".to_string();
                }
                self.show_pages();
            }
            // What was changed and not saved is still there.
            (Kind::Words, _) if self.changed => self.show_lines(),
            (Kind::Cells, _) if self.changed => self.mode = Mode::Grid,
            (Kind::Words | Kind::Cells, _) => self.ask_inside(),
            _ => {}
        }
    }

    fn go_to_mark(&mut self, cx: &mut Cx, ui: &WidgetRef, mark: usize) {
        self.mark = mark;
        with_paper(ui, cx, |paper, cx| paper.go_to_mark(cx, mark));
    }

    /// Takes what the painter has done. Returns whether something has to be shown anew.
    pub fn poll(&mut self, cx: &mut Cx, ui: &WidgetRef) -> bool {
        let (events, stopped) = self.painter.events();
        if let Some((event, bytes)) = self.painter.take_data() {
            let number = |name: &str| event[name].as_u64().unwrap_or(0) as usize;
            if let Some(want) = self.asked.take() {
                with_paper(ui, cx, |paper, cx| paper.take(cx, want, number("width"), number("height"), &bytes));
            }
        }
        let changed = !events.is_empty() || stopped;
        for event in events {
            match event["event"].as_str() {
                Some("going") => self.status = event["message"].as_str().unwrap_or_default().to_string(),
                Some("pages") => {
                    let size = |size: &Value| Some((size[0].as_f64().filter(|size| *size > 0.0)?, size[1].as_f64().filter(|size| *size > 0.0)?));
                    let sizes: Vec<_> = event["sizes"].as_array().into_iter().flatten().map(|sides| size(sides).unwrap_or((210.0, 297.0))).collect();
                    with_paper(ui, cx, |paper, cx| paper.show(cx, sizes, true));
                    self.painted = true;
                    if matches!(self.mode, Mode::Waiting | Mode::Secret) && self.asks.is_empty() {
                        self.mode = Mode::Pages;
                    }
                }
                Some("locked") => {
                    self.mode = Mode::Secret;
                    self.focus = Some(ids!(citadel_secret));
                    if event["wrong"] == true {
                        self.note = "This is not its password.".to_string();
                    }
                }
                Some("blank") => {
                    if let Some(want) = self.asked.take() {
                        with_paper(ui, cx, |paper, cx| paper.fail(cx, want.page));
                    }
                }
                Some("found") => {
                    let marks = read_marks(&event["places"]);
                    self.marks = marks.len();
                    self.found = Some("Nothing".to_string()).filter(|_| marks.is_empty());
                    let first = with_paper(ui, cx, |paper, cx| {
                        paper.set_marks(cx, marks);
                        paper.next_mark()
                    });
                    self.go_to_mark(cx, ui, first.unwrap_or(0));
                }
                Some("problem") => self.stop_pages(event["message"].as_str().unwrap_or("This document cannot be shown.").to_string()),
                _ => {}
            }
        }
        if stopped && self.painted {
            self.stop_pages("This document cannot be shown any further.".to_string());
        } else if stopped && self.mode == Mode::Waiting && self.status.ends_with('…') {
            self.stop_pages("This document cannot be shown.".to_string());
        }
        self.paint(cx, ui);
        changed
    }

    fn stop_pages(&mut self, message: String) {
        self.painted = false;
        if matches!(self.mode, Mode::Pages | Mode::Waiting | Mode::Secret) {
            self.fail(message);
        }
    }

    /// Asks for what is missing on screen, one after the other.
    fn paint(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        if self.mode != Mode::Pages || self.asked.is_some() || self.away.is_some() {
            return;
        }
        let Some(want) = with_paper(ui, cx, |paper, cx| paper.want(cx)).flatten() else { return };
        let part = want.part.map(|(left, top, width, height)| [left, top, width, height]);
        if self.painter.ask(json!({"do": "page", "page": want.page, "width": want.width, "part": part})).is_ok() {
            self.asked = Some(want);
        }
    }

    /// Another app is on screen.
    pub fn leave(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        self.away = Some(Instant::now());
        self.focus = None;
        self.commit(cx, ui);
        with_paper(ui, cx, |paper, cx| paper.forget(cx));
    }

    pub fn come_back(&mut self) {
        self.away = None;
        if self.mode == Mode::Pages && !self.painter.is_running() {
            self.start_painter();
        }
    }

    /// Once a second.
    pub fn tick(&mut self) {
        if self.away.is_some_and(|away| away.elapsed() > AWAY) && self.painter.is_running() {
            self.painter.stop();
            self.painted = false;
        }
    }

    /// Whether a finger moves the page or the table sideways, so that this is not a swipe back.
    pub fn holding(&self, cx: &mut Cx, ui: &WidgetRef) -> bool {
        match self.mode {
            Mode::Pages => with_paper(ui, cx, |paper, _| paper.holding()).unwrap_or(false),
            Mode::Grid => with_table(ui, cx, |table, _| table.holding()).unwrap_or(false),
            _ => false,
        }
    }

    /// Returns whether something has to be shown anew.
    pub fn handle_event(&mut self, cx: &mut Cx, ui: &WidgetRef, event: &Event) -> bool {
        if let Some(field) = self.focus.filter(|field| !ui.widget(cx, field).area().is_empty()) {
            // It can only get the cursor once it is on screen.
            self.focus = None;
            let input = ui.text_input(cx, field);
            let end = input.text().len();
            folio::select(cx, &input, end..end);
            input.take_key_focus(cx);
            self.wants_keyboard = Some(field);
        }
        let pointer = pointer(event);
        match self.mode {
            Mode::Pages => {
                let before = with_paper(ui, cx, |paper, cx| {
                    let before = paper.place(cx);
                    paper.pass_time(cx, event);
                    if matches!(event, Event::Signal | Event::MouseDown(_) | Event::MouseMove(_) | Event::MouseUp(_)) {
                        paper.follow_fingers(cx);
                    }
                    if let Some(pointer) = pointer {
                        paper.follow(cx, pointer);
                    }
                    (before, paper.place(cx))
                });
                self.paint(cx, ui);
                before.is_some_and(|(before, now)| before != now)
            }
            Mode::Grid => {
                let tapped = with_table(ui, cx, |table, cx| {
                    table.pass_time(cx, event);
                    pointer.and_then(|pointer| table.follow(cx, pointer))
                });
                let Some(cell) = tapped.flatten() else { return false };
                self.commit(cx, ui);
                if self.chosen == Some(cell) {
                    self.focus = Some(ids!(citadel_value));
                }
                self.choose(cx, ui, Some(cell));
                true
            }
            Mode::Lines => {
                let list = ui.widget(cx, ids!(citadel_lines));
                let tapped = list.borrow_mut::<SlateList>().and_then(|mut list| list.take_tap());
                let Some(line) = tapped.and_then(|row| self.rows.get(row).copied().flatten()) else { return false };
                self.note.clear();
                self.show_line(cx, ui, line);
                true
            }
            Mode::Source | Mode::Line(_) => {
                let (editor, field) = match self.mode {
                    Mode::Source => (ids!(citadel_source), ids!(citadel_code)),
                    _ => (ids!(citadel_prose), ids!(citadel_body)),
                };
                if matches!(pointer, Some(Pointer::Up(_)))
                    && ui.widget(cx, editor).borrow_mut::<FolioEditor>().is_some_and(|mut editor| editor.take_tap())
                {
                    self.wants_keyboard = Some(field);
                }
                false
            }
            Mode::Waiting | Mode::Secret => false,
        }
    }

    /// The paragraphs as rows, and which one each row is.
    fn line_rows(&self) -> (Vec<Row>, Vec<Option<usize>>) {
        let mut rows = Vec::new();
        let mut numbers = Vec::new();
        for (number, line) in self.lines.iter().enumerate() {
            if let Some(head) = line.was.and_then(|was| self.heads.get(&was)) {
                rows.push(Row { title: format!("\n{head}"), style: Style::Sender, ..Row::default() });
                numbers.push(None);
            }
            let heading = line.was.is_some_and(|was| self.headings.contains(&was));
            let title = if line.text.trim().is_empty() { "¶".to_string() } else { line.text.clone() };
            rows.push(Row { title, style: if heading { Style::Subject } else { Style::Passage }, ..Row::default() });
            numbers.push(Some(number));
        }
        (rows, numbers)
    }

    /// What stands at the top, beside the name of the app.
    pub fn place(&self, cx: &mut Cx, ui: &WidgetRef) -> String {
        match self.mode {
            Mode::Pages => {
                let (page, pages) = with_paper(ui, cx, |paper, cx| paper.place(cx)).unwrap_or((1, 1));
                format!("Page {page} of {pages}")
            }
            _ if self.has_changes() => "Not saved".to_string(),
            Mode::Lines => "Tap a paragraph to change it".to_string(),
            _ => String::new(),
        }
    }

    pub fn show(&mut self, cx: &mut Cx, ui: &WidgetRef, busy: bool) {
        let see = |cx: &mut Cx, id: &[LiveId], visible: bool| ui.widget(cx, id).set_visible(cx, visible);
        let set = |cx: &mut Cx, id: &[LiveId], text: &str| ui.button(cx, id).set_text(cx, text);
        let mode = self.mode;
        see(cx, ids!(citadel_status), mode == Mode::Waiting);
        ui.label(cx, ids!(citadel_status_text)).set_text(cx, if busy { "" } else { &self.status });
        see(cx, ids!(citadel_source), mode == Mode::Source);
        see(cx, ids!(citadel_sheets), mode == Mode::Grid);
        see(cx, ids!(citadel_papers), mode == Mode::Pages);
        see(cx, ids!(citadel_secrets), mode == Mode::Secret);
        see(cx, ids!(citadel_lines), mode == Mode::Lines);
        see(cx, ids!(citadel_prose), matches!(mode, Mode::Line(_)));
        if mode == Mode::Lines && std::mem::take(&mut self.stale) {
            let (rows, numbers) = self.line_rows();
            self.rows = numbers;
            if let Some(mut list) = ui.widget(cx, ids!(citadel_lines)).borrow_mut::<SlateList>() {
                list.set_rows(cx, rows, Place::Keep);
            }
        }

        let question = self.question.clone();
        let free = question.is_none() && !busy;
        see(cx, ids!(citadel_finding), mode == Mode::Pages && self.finding);
        let found = match (&self.found, self.marks) {
            (Some(found), _) => found.clone(),
            (None, 0) => String::new(),
            (None, marks) => format!("{} of {marks}", self.mark + 1),
        };
        ui.label(cx, ids!(citadel_found)).set_text(cx, &found);

        let chosen = self.chosen.filter(|_| mode == Mode::Grid);
        // The line stays there without a cell too: else the table would move under the finger.
        see(cx, ids!(citadel_cell), mode == Mode::Grid);
        see(cx, ids!(citadel_value_row), chosen.is_some());
        see(cx, ids!(citadel_cell_name), chosen.is_some());
        see(cx, ids!(citadel_cell_hint), chosen.is_none());
        if let Some((row, column)) = chosen {
            ui.label(cx, ids!(citadel_cell_name)).set_text(cx, &format!("{}{}", column_name(column), row + 1));
        }
        see(cx, ids!(citadel_shape), chosen.is_some() && self.kind == Kind::Plain && free);
        see(cx, ids!(citadel_line_actions), matches!(mode, Mode::Line(_)) && free);
        see(cx, ids!(citadel_parts), mode == Mode::Source && self.parts.len() > 1 && free);
        ui.label(cx, ids!(citadel_part)).set_text(cx, &format!("Part {} of {}", self.part + 1, self.parts.len()));

        let sheets = self.tables.borrow().len();
        let several = mode == Mode::Grid && sheets > 1;
        if several {
            let name = self.tables.borrow().get(self.sheet).map_or(String::new(), |table| shorten(&table.name, 14).to_uppercase());
            set(cx, ids!(citadel_sheet), &format!("{name}  {}/{sheets}", self.sheet + 1));
        }
        let way = match (self.kind, mode) {
            (_, Mode::Line(_) | Mode::Secret) | (Kind::Text | Kind::Pdf, _) => "",
            (Kind::Plain, Mode::Grid) => "AS TEXT",
            (Kind::Plain, Mode::Source) => "AS TABLE",
            (Kind::Plain, _) => "",
            (Kind::Old, _) => "MAKE A COPY TO EDIT",
            (_, Mode::Lines | Mode::Grid) => "PAGES",
            _ => "EDIT",
        };
        let save = self.has_changes() && !matches!(mode, Mode::Line(_));
        see(cx, ids!(citadel_ways), free && (several || !way.is_empty() || save || mode == Mode::Pages));
        see(cx, ids!(citadel_sheet), several);
        see(cx, ids!(citadel_find_open), mode == Mode::Pages);
        set(cx, ids!(citadel_find_open), if self.finding { "END SEARCH" } else { "FIND" });
        see(cx, ids!(citadel_way), !way.is_empty());
        set(cx, ids!(citadel_way), way);
        see(cx, ids!(citadel_save), save);

        see(cx, ids!(citadel_question), question.is_some() && !busy);
        if let Some(question) = question {
            let (message, first, second) = match question {
                Question::Leave => ("There are changes that are not saved.".to_string(), "SAVE", "DON’T SAVE"),
                Question::Again { message, .. } => (message, "SAVE ANYWAY", "SAVE A COPY"),
            };
            ui.label(cx, ids!(citadel_question_text)).set_text(cx, &message);
            see(cx, ids!(citadel_first), !matches!(self.question, Some(Question::Again { anyway: false, .. })));
            set(cx, ids!(citadel_first), first);
            set(cx, ids!(citadel_second), second);
        }
    }

    /// The user has stopped what was asked of the helper.
    pub fn stopped(&mut self) {
        self.leaving = false;
        if self.mode == Mode::Waiting {
            self.show_pages();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_opened_by_its_ending() {
        for (name, kind) in [("a.CSV", Kind::Plain), ("a.pdf", Kind::Pdf), ("a.odt", Kind::Words), ("a.xlsx", Kind::Cells), ("a.doc", Kind::Old), ("a.py", Kind::Text), ("a", Kind::Text)] {
            assert_eq!(kind_of(Path::new(name)), kind, "{name}");
        }
    }

    #[test]
    fn answers_are_read_and_what_is_wrong_is_left_out() {
        let marks = read_marks(&json!([[0, 0.1, 0.2, 0.3, 0.01], ["x"], [2, 0.0, 0.0, 1.0, 1.0]]));
        assert_eq!(marks.iter().map(|mark| mark.page).collect::<Vec<_>>(), [0, 2]);
        assert_eq!(marks[0].rect.size, dvec2(0.3, 0.01));
        let tables = read_tables(&json!([{"name": "One", "rows": [["a", "3"], []], "raw": {"0,1": "=1+2", "7,7": "x", "y": "z"}}]));
        assert_eq!((tables.len(), tables[0].name.as_str(), tables[0].rows.len()), (1, "One", 2));
        assert_eq!(tables[0].get(0, 1), Some(&Cell { text: "3".into(), raw: Some("=1+2".into()) }));
        assert!(read_tables(&Value::Null).is_empty());
    }

    #[test]
    fn slides_have_heads_and_empty_lines_can_be_tapped() {
        let line = |was, text: &str| Line { was, text: text.to_string() };
        let reader = Reader {
            lines: vec![line(Some(0), "Title"), line(None, "new"), line(Some(1), " "), line(Some(2), "b")],
            heads: BTreeMap::from([(0, "Slide 1".to_string()), (2, "Slide 2".to_string())]),
            headings: vec![0],
            ..Reader::default()
        };
        let (rows, numbers) = reader.line_rows();
        assert_eq!(numbers, [None, Some(0), Some(1), Some(2), None, Some(3)]);
        assert_eq!((rows[1].style, rows[2].style, rows[3].title.as_str()), (Style::Subject, Style::Passage, "¶"));
    }
}
