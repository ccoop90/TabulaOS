//! Tabula Folio: notes, checklists and drafts, as Markdown or plain text.
//!
//! Every note is a file in `Documents/Folio`, and there is nothing else: no account, no database
//! and no format of its own. All notes are in memory, so the list and the search need not wait.

mod editor;
mod gnote;
mod markup;
pub mod notes;
mod typing;

use crate::almanac::page::{percent, Kind};
use crate::almanac::view::AlmanacPage;
use crate::folders::user_folder;
use crate::list::{choose_tab, count, pointer, shorten, show_note, Place, Row, SlateList, Style};
use crate::storage::DataStore;
use crate::trash;
use makepad_widgets::makepad_draw::text::selection::{Cursor, Selection};
use makepad_widgets::text_input::UndoGroup;
use makepad_widgets::*;
use markup::Piece;
use notes::{Found, Note, Stamp, DRAFTS};
use serde_json::{json, Value};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use typing::{after_enter, apply, Change, Tool};

pub use editor::FolioEditor;

const STATE: &str = "folio";
/// A note is saved when nothing was typed for this long,
const QUIET: Duration = Duration::from_millis(1200);
/// or has been typed for this long.
const AT_LEAST: Duration = Duration::from_secs(8);
/// How long a deleted note can be brought back with one tap. It stays in the trash after that.
const REGRET: Duration = Duration::from_secs(12);
const TASK: &str = "- [ ] ";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    All,
    Lists,
    Drafts,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Screen {
    #[default]
    List,
    Reading,
    Writing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum New {
    Note,
    List,
    Draft,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Wish {
    /// Another app has given Folio a file.
    Show(PathBuf),
    Link(String),
    Email(PathBuf),
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Saved {
    /// Where the pinned notes are in the folder.
    pinned: Vec<String>,
    /// Whether the notes of Gnote were taken over.
    gnote: bool,
}

impl Saved {
    fn from_state(state: &str) -> Result<Self, String> {
        let value: Value = serde_json::from_str(state).map_err(|error| format!("Invalid Folio state: {error}"))?;
        let pinned = value["pinned"].as_array().ok_or("Invalid Folio pins.")?;
        Ok(Self {
            pinned: pinned.iter().filter_map(Value::as_str).map(str::to_string).collect(),
            gnote: value["gnote"].as_bool().unwrap_or(false),
        })
    }

    fn to_state(&self) -> String {
        json!({"pinned": self.pinned, "gnote": self.gnote}).to_string()
    }
}

/// The note on screen.
#[derive(Debug, Default)]
struct Open {
    /// As it is stored. A new one is not until it has words.
    note: Option<Note>,
    text: String,
    markdown: bool,
    draft: bool,
    /// Its file was made while this page was open, so its name follows the title once more.
    fresh: bool,
    /// Another app has opened it, and Back leads there.
    handed: bool,
    /// Since when it waits to be saved, and when it was last changed.
    changed: Option<(Instant, Instant)>,
    /// A note that could not be saved is tried again, but not all the time.
    failed: bool,
    pieces: Vec<Piece>,
}

impl Open {
    fn blank(&self) -> bool {
        notes::title_of(&self.text, self.markdown).is_none()
    }

    fn due(&self) -> bool {
        let Some((first, last)) = self.changed else { return false };
        if self.failed { last.elapsed() >= AT_LEAST } else { last.elapsed() >= QUIET || first.elapsed() >= AT_LEAST }
    }
}

struct Scan {
    found: Receiver<Result<(Found, usize, usize), String>>,
    /// What had been changed here when it began.
    changes: u64,
}

#[derive(Default)]
pub struct Folio {
    folder: PathBuf,
    saved: Saved,
    /// The one that was changed last comes first.
    notes: Vec<Note>,
    unreadable: usize,
    scanned: bool,
    scan: Option<Scan>,
    changes: u64,
    error: Option<String>,
    door: Option<Receiver<PathBuf>>,
    screen: Screen,
    tab: Tab,
    words: String,
    shown: Vec<PathBuf>,
    open: Option<Open>,
    /// Where a note lies that was deleted just now.
    deleted: Option<(PathBuf, Instant)>,
    message: String,
    on_screen: bool,
    wishes: Vec<Wish>,
    /// The text field is to get the keyboard, with the cursor here.
    focus: Option<usize>,
    frame: NextFrame,
    wants_keyboard: bool,
    keep: bool,
}

/// The file that another app wants to have opened.
fn file_in(request: &Value) -> Result<PathBuf, &'static str> {
    let path = request["file"].as_str().map(PathBuf::from).ok_or("The request names no file.")?;
    if !path.is_absolute() || !path.is_file() {
        return Err("The file is not there.");
    }
    if !notes::is_note(&path) {
        return Err("Folio opens Markdown and plain text only.");
    }
    Ok(path)
}

fn words_in(text: &str) -> usize {
    text.split_whitespace().filter(|word| word.contains(char::is_alphanumeric)).count()
}

/// The time of day for today, or else the date.
fn when(changed: SystemTime) -> String {
    let seconds = changed.duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs() as i64);
    let now = makepad_civil_time::local_now();
    let then = makepad_civil_time::local_or_utc(seconds);
    let month = makepad_civil_time::month_name(then.month);
    if (then.year, then.month, then.day) == (now.year, now.month, now.day) {
        crate::format_clock_time(then.hour, then.minute)
    } else if then.year == now.year {
        format!("{} {}", shorten_month(month), then.day)
    } else {
        format!("{} {}, {}", shorten_month(month), then.day, then.year)
    }
}

fn shorten_month(month: &str) -> &str {
    month.get(..3).unwrap_or(month)
}

/// The first line but the title that has one of the words, for the list of what was found.
fn line_with(text: &str, title: &str, words: &[String]) -> Option<String> {
    let line = text.lines().filter(|line| !line.contains(title)).find(|line| {
        let line = line.to_lowercase();
        words.iter().any(|word| line.contains(word.as_str()))
    })?;
    Some(line.trim().to_string())
}

impl Folio {
    /// Reads the notes while the shell starts, so that they are there when Folio is opened.
    pub fn load(&mut self, store: &DataStore) {
        match store.read_state(STATE).map_err(|error| error.to_string()).and_then(|state| {
            state.as_deref().map(Saved::from_state).transpose()
        }) {
            Ok(saved) => self.saved = saved.unwrap_or_default(),
            Err(error) => log!("mobile-os-shell: {error}"),
        }
        self.look();
    }

    /// Lets other apps open texts in Folio.
    pub fn listen(&mut self) -> Result<(), String> {
        #[cfg(unix)]
        {
            self.door = Some(crate::door::listen("folio", file_in)?);
        }
        Ok(())
    }

    fn look(&mut self) {
        if self.scan.is_some() {
            return;
        }
        match user_folder("DOCUMENTS", "Documents") {
            Ok(folder) => self.folder = folder.join("Folio"),
            Err(error) => {
                self.error = Some(error);
                return;
            }
        }
        let (folder, known, gnote) = (self.folder.clone(), self.notes.clone(), !self.saved.gnote);
        let (sender, found) = mpsc::channel();
        let started = std::thread::Builder::new().name("folio-notes".to_string()).spawn(move || {
            let (taken, failed) = match gnote::folder().filter(|_| gnote) {
                Some(from) => gnote::take_over(&from, &folder),
                None => (0, 0),
            };
            let found = notes::scan(&folder, &known)
                .map(|found| (found, taken, failed))
                .map_err(|error| format!("Cannot read {}: {error}", folder.display()));
            let _ = sender.send(found);
            SignalToUI::set_ui_signal();
        });
        match started {
            Ok(_) => self.scan = Some(Scan { found, changes: self.changes }),
            Err(error) => self.error = Some(format!("Cannot look for notes: {error}")),
        }
    }

    /// Text for the Home slate: the note that the user has pinned first, or nothing of any note.
    pub fn slate(&self) -> String {
        match self.first_pinned() {
            Some(note) => {
                let tasks = note.tasks.map(|(done, all)| format!("\n{done} of {all} done")).unwrap_or_default();
                format!("FOLIO\n{}{tasks}", shorten(&note.title, 22))
            }
            None => "FOLIO\nNotes, lists\nand drafts".to_string(),
        }
    }

    fn first_pinned(&self) -> Option<&Note> {
        self.saved.pinned.iter().find_map(|pin| self.notes.iter().find(|note| self.pin_of(&note.path).as_ref() == Some(pin)))
    }

    fn pin_of(&self, path: &Path) -> Option<String> {
        path.strip_prefix(&self.folder).ok()?.to_str().map(str::to_string)
    }

    fn is_pinned(&self, path: &Path) -> bool {
        self.pin_of(path).is_some_and(|pin| self.saved.pinned.contains(&pin))
    }

    pub fn is_open(&self) -> bool {
        self.on_screen
    }

    pub fn take_wishes(&mut self) -> Vec<Wish> {
        std::mem::take(&mut self.wishes)
    }

    /// Whether the text field was given the cursor, and the keyboard should come.
    pub fn take_wants_keyboard(&mut self) -> bool {
        std::mem::take(&mut self.wants_keyboard)
    }

    /// Shows Folio as it was left.
    pub fn open(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        self.on_screen = true;
        self.look();
        self.read_again();
        if self.screen == Screen::Writing {
            self.start_writing(cx, ui, None);
        }
        self.show(cx, ui, Place::Keep);
    }

    /// Whether the Home slate shows a note.
    pub fn shows_note(&self) -> bool {
        self.first_pinned().is_some()
    }

    /// Shows the note that is on the Home slate, if there is one.
    pub fn open_pinned(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let Some(path) = self.first_pinned().map(|note| note.path.clone()) else { return };
        if self.open.as_ref().and_then(|open| open.note.as_ref()).is_some_and(|note| note.path == path) {
            return;
        }
        if let Err(error) = self.open_note(cx, ui, &path, false) {
            self.message = error;
        }
        self.show(cx, ui, Place::Keep);
    }

    /// Begins a note. The keyboard is there at once.
    pub fn open_new(&mut self, cx: &mut Cx, ui: &WidgetRef, new: New) {
        self.on_screen = true;
        if self.close_note(cx, ui) {
            let text = if new == New::List { TASK.to_string() } else { String::new() };
            self.message.clear();
            self.open = Some(Open { text, markdown: true, draft: new == New::Draft, fresh: true, ..Open::default() });
            self.start_writing(cx, ui, None);
        }
        self.show(cx, ui, Place::Keep);
    }

    /// Shows a note to read.
    /// Whether this file is one of the notes, and not a text that lies somewhere else.
    pub fn holds(&self, path: &Path) -> bool {
        let folder = || user_folder("DOCUMENTS", "Documents").map(|folder| folder.join("Folio"));
        notes::is_note(path) && folder().is_ok_and(|folder| path.starts_with(folder))
    }

    pub fn open_file(&mut self, cx: &mut Cx, ui: &WidgetRef, path: &Path) -> Result<(), String> {
        self.open_note(cx, ui, path, true)?;
        self.on_screen = true;
        self.show(cx, ui, Place::Keep);
        Ok(())
    }

    fn open_note(&mut self, cx: &mut Cx, ui: &WidgetRef, path: &Path, handed: bool) -> Result<(), String> {
        let note = Note::read(path)?;
        if !self.close_note(cx, ui) {
            return Err(self.message.clone());
        }
        self.message.clear();
        self.open = Some(Open {
            text: note.text.clone(),
            markdown: notes::is_markdown(path),
            draft: note.is_draft(&self.folder),
            note: Some(note),
            handed,
            ..Open::default()
        });
        self.screen = Screen::Reading;
        self.lay_out(cx, ui, true);
        Ok(())
    }

    /// Another app has come on screen, or Home.
    pub fn leave(&mut self, cx: &mut Cx) {
        self.on_screen = false;
        self.focus = None;
        self.store(cx);
    }

    /// Goes back one page. Returns false if there is nothing to go back to in Folio.
    pub fn back(&mut self, cx: &mut Cx, ui: &WidgetRef) -> bool {
        match self.screen {
            Screen::List => {
                if self.words.is_empty() {
                    return false;
                }
                self.search_for(cx, ui, String::new());
            }
            Screen::Writing if self.open.as_ref().is_some_and(|open| !open.fresh) => self.stop_writing(cx, ui),
            _ => {
                let handed = self.open.as_ref().is_some_and(|open| open.handed);
                if self.close_note(cx, ui) && handed {
                    return false;
                }
            }
        }
        self.show(cx, ui, Place::Keep);
        true
    }

    // Saving

    /// Stores the note on screen if it was changed. Returns false if that failed.
    fn store(&mut self, _cx: &mut Cx) -> bool {
        let Some(open) = &mut self.open else { return true };
        if open.changed.is_none() {
            return true;
        }
        let same = open.note.as_ref().is_some_and(|note| note.text == open.text);
        if same || open.note.is_none() && open.blank() {
            open.changed = None;
            return true;
        }
        let result = match &open.note {
            Some(note) => notes::save(note, &open.text),
            None => {
                let folder = if open.draft { self.folder.join(DRAFTS) } else { self.folder.clone() };
                notes::create(&folder, &open.text, open.markdown).map(|note| (note, false))
            }
        };
        match result {
            Ok((note, apart)) => {
                let old = if apart { None } else { open.note.as_ref().map(|note| note.path.clone()) };
                open.note = Some(note.clone());
                open.changed = None;
                if std::mem::take(&mut open.failed) {
                    self.message.clear();
                }
                if apart {
                    self.message =
                        format!("Another program has changed this note. Yours is now {}.", notes::stem(&note.path));
                }
                self.put(old, Some(note));
                true
            }
            Err(error) => {
                open.failed = true;
                let now = Instant::now();
                open.changed = Some((now, now));
                self.message = error;
                false
            }
        }
    }

    /// Puts a note into the list, in the place of the one that had this path.
    fn put(&mut self, old: Option<PathBuf>, note: Option<Note>) {
        self.changes += 1;
        if let Some(old) = &old {
            self.notes.retain(|other| other.path != *old);
            let (before, after) = (self.pin_of(old), note.as_ref().and_then(|note| self.pin_of(&note.path)));
            if before != after {
                if let Some(place) = self.saved.pinned.iter().position(|pin| Some(pin) == before.as_ref()) {
                    match after {
                        Some(after) => self.saved.pinned[place] = after,
                        None => drop(self.saved.pinned.remove(place)),
                    }
                    self.keep = true;
                }
            }
        }
        if let Some(note) = note.filter(|note| note.path.starts_with(&self.folder)) {
            self.notes.retain(|other| other.path != note.path);
            self.notes.push(note);
            notes::sort(&mut self.notes);
        }
    }

    /// Stores and closes the note on screen. One that cannot be stored stays open.
    fn close_note(&mut self, cx: &mut Cx, ui: &WidgetRef) -> bool {
        if !self.store(cx) {
            return false;
        }
        if let Some(open) = self.open.take() {
            if let Some(note) = open.note.as_ref().filter(|_| open.fresh) {
                self.finish(note, open.blank());
            }
            // The next note must not find the old text in the field.
            ui.text_input(cx, ids!(folio_text)).set_text(cx, "");
            cx.set_key_focus(Area::Empty);
        }
        self.screen = Screen::List;
        self.focus = None;
        true
    }

    /// Names a new note after its title, which was only begun when it was stored first. One whose
    /// words were all taken away again is none.
    fn finish(&mut self, note: &Note, blank: bool) -> Option<Note> {
        let path = note.path.clone();
        if blank {
            match std::fs::remove_file(&path) {
                Ok(()) => self.put(Some(path), None),
                Err(error) => log!("mobile-os-shell: Folio: an empty note stays: {error}"),
            }
            return None;
        }
        match notes::name_by_title(note) {
            Ok(Some(named)) => {
                self.put(Some(path), Some(named.clone()));
                return Some(named);
            }
            Ok(None) => {}
            Err(error) => log!("mobile-os-shell: Folio: {error}"),
        }
        Some(note.clone())
    }

    /// Takes the text from the file again if another program has changed it.
    fn read_again(&mut self) {
        let Some(open) = self.open.as_mut().filter(|open| open.changed.is_none()) else { return };
        let Some(note) = &open.note else { return };
        if Stamp::of(&note.path).is_ok_and(|stamp| stamp != note.stamp) {
            if let Ok(note) = Note::read(&note.path) {
                open.text = note.text.clone();
                open.note = Some(note);
                if self.screen == Screen::Reading {
                    open.pieces.clear();
                }
            }
        }
    }

    // The page

    fn lay_out(&mut self, cx: &mut Cx, ui: &WidgetRef, from_top: bool) {
        let Some(open) = &mut self.open else { return };
        open.pieces = if open.markdown { markup::markdown(&open.text) } else { markup::plain(&open.text) };
        let blocks = open.pieces.iter().map(|piece| piece.block.clone()).collect();
        let widget = ui.widget(cx, ids!(folio_page));
        if let Some(mut page) = widget.borrow_mut::<AlmanacPage>() {
            let place = if from_top { (0, 0.0) } else { page.place(cx) };
            page.show(cx, blocks, place);
        };
    }

    fn start_writing(&mut self, cx: &mut Cx, ui: &WidgetRef, cursor: Option<usize>) {
        let Some(open) = &self.open else { return };
        if open.text.len() > notes::MOST_TO_WRITE && self.screen != Screen::Writing {
            self.message = format!("Notes of more than {} KB can only be read here.", notes::MOST_TO_WRITE / 1024);
            return;
        }
        let field = ui.text_input(cx, ids!(folio_text));
        if field.text() != open.text {
            let end = cursor.unwrap_or(open.text.len());
            field.set_text(cx, &open.text);
            if field.text() != open.text {
                self.message = "This text has signs that would be lost here, so it can only be read.".to_string();
                field.set_text(cx, "");
                self.screen = Screen::Reading;
                return;
            }
            self.focus = Some(end);
        } else {
            self.focus = Some(cursor.unwrap_or_else(|| field.cursor().index));
        }
        self.screen = Screen::Writing;
        self.frame = cx.new_next_frame();
    }

    fn stop_writing(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        self.store(cx);
        self.focus = None;
        cx.set_key_focus(Area::Empty);
        let fresh = self.open.as_mut().filter(|open| open.fresh && !open.failed);
        if let Some((note, blank)) = fresh.and_then(|open| {
            open.fresh = false;
            Some((open.note.clone()?, open.blank()))
        }) {
            if !blank {
                let named = self.finish(&note, false);
                if let Some(open) = &mut self.open {
                    open.note = named;
                }
            }
        }
        if self.open.as_ref().is_none_or(Open::blank) {
            self.close_note(cx, ui);
            return;
        }
        self.screen = Screen::Reading;
        self.lay_out(cx, ui, false);
    }

    /// Makes a change in the text field, which can be undone there.
    fn change(&mut self, cx: &mut Cx, ui: &WidgetRef, change: Change) {
        let field = ui.text_input(cx, ids!(folio_text));
        if field.replace_range(cx, change.place, &change.text, UndoGroup::New).is_ok() {
            select(cx, &field, change.selected);
        }
    }

    fn typed(&mut self, cx: &mut Cx, ui: &WidgetRef, text: String) {
        let Some(open) = &mut self.open else { return };
        if open.text == text {
            return;
        }
        let now = Instant::now();
        open.changed = Some((open.changed.map_or(now, |(first, _)| first), now));
        let before = std::mem::replace(&mut open.text, text);
        if !open.markdown {
            return;
        }
        let cursor = ui.text_input(cx, ids!(folio_text)).cursor().index;
        if let Some(change) = after_enter(&before, &open.text, cursor) {
            self.change(cx, ui, change);
        }
    }

    fn use_tool(&mut self, cx: &mut Cx, ui: &WidgetRef, tool: Tool) {
        let field = ui.text_input(cx, ids!(folio_text));
        let selected = field.selection();
        let change = apply(tool, &field.text(), selected.start().index..selected.end().index);
        self.change(cx, ui, change);
    }

    /// The text field only undoes what a key asks it to.
    fn undo(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let key = KeyEvent {
            key_code: KeyCode::KeyZ,
            modifiers: KeyModifiers { control: true, ..KeyModifiers::default() },
            ..KeyEvent::default()
        };
        ui.widget(cx, ids!(folio_text)).handle_event(cx, &Event::KeyDown(key), &mut Scope::empty());
    }

    fn tap_block(&mut self, cx: &mut Cx, ui: &WidgetRef, index: usize) {
        let Some(open) = &mut self.open else { return };
        let Some(piece) = open.pieces.get(index) else { return };
        if matches!(piece.block.kind, Kind::Task(..)) {
            let Some(text) = markup::toggle(&open.text, piece.at) else { return };
            open.text = text;
            let now = Instant::now();
            open.changed = Some((now, now));
            self.store(cx);
            self.lay_out(cx, ui, false);
        } else {
            let end = open.text[piece.at..].find('\n').map_or(open.text.len(), |end| end + piece.at);
            self.start_writing(cx, ui, Some(end));
        }
        self.show(cx, ui, Place::Keep);
    }

    fn follow_link(&mut self, cx: &mut Cx, ui: &WidgetRef, link: &str) {
        if markup::is_address(link) {
            self.wishes.push(Wish::Link(link.to_string()));
            return;
        }
        let here = self.open.as_ref().and_then(|open| open.note.as_ref()).and_then(|note| note.path.parent());
        let name = percent(link.split('#').next().unwrap_or_default());
        let Some(path) = here.map(|folder| folder.join(name)) else { return };
        if !path.is_file() {
            self.message = "There is no such note.".to_string();
        } else if let Err(error) = self.open_note(cx, ui, &path, false) {
            self.message = error;
        }
        self.show(cx, ui, Place::Keep);
    }

    // What the buttons do

    /// Changes the file of the note on screen: where it is, or what its name ends in.
    fn move_note(&mut self, cx: &mut Cx, ui: &WidgetRef, work: impl FnOnce(&Note, &Path) -> Result<Note, String>) {
        if !self.store(cx) {
            return;
        }
        let Some(note) = self.open.as_ref().and_then(|open| open.note.clone()) else { return };
        match work(&note, &self.folder) {
            Ok(moved) => {
                self.message.clear();
                if let Some(open) = &mut self.open {
                    open.markdown = notes::is_markdown(&moved.path);
                    open.draft = moved.is_draft(&self.folder);
                    open.note = Some(moved.clone());
                }
                self.put(Some(note.path), Some(moved));
                self.lay_out(cx, ui, false);
            }
            Err(error) => self.message = error,
        }
    }

    fn pin(&mut self) {
        let Some(path) = self.open.as_ref().and_then(|open| open.note.as_ref()).map(|note| note.path.clone()) else { return };
        let Some(pin) = self.pin_of(&path) else { return };
        match self.saved.pinned.iter().position(|other| *other == pin) {
            Some(place) => drop(self.saved.pinned.remove(place)),
            None => self.saved.pinned.insert(0, pin),
        }
        self.keep = true;
    }

    fn delete(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        if !self.store(cx) {
            return;
        }
        let Some(note) = self.open.as_ref().and_then(|open| open.note.clone()) else { return };
        let Some(folder) = trash::folder() else {
            self.message = "There is no trash, so the note was not deleted.".to_string();
            return;
        };
        match trash::throw_away(&note.path, &folder) {
            Ok(place) => {
                self.open = self.open.take().map(|open| Open { note: None, text: String::new(), fresh: false, ..open });
                self.put(Some(note.path.clone()), None);
                self.close_note(cx, ui);
                self.message = format!("{} is in the trash.", shorten(&note.title, 40));
                self.deleted = Some((place, Instant::now()));
            }
            Err(error) => self.message = format!("The note was not deleted: {error}"),
        }
    }

    fn bring_back(&mut self) {
        let Some((place, _)) = self.deleted.take() else { return };
        match trash::bring_back(&place).and_then(|path| Note::read(&path)) {
            Ok(note) => {
                self.message.clear();
                self.put(None, Some(note));
            }
            Err(error) => self.message = error,
        }
    }

    fn search_for(&mut self, cx: &mut Cx, ui: &WidgetRef, words: String) {
        let field = ui.text_input(cx, ids!(folio_words));
        if field.text() != words {
            field.set_text(cx, &words);
        }
        self.words = words;
    }

    pub fn handle_actions(&mut self, cx: &mut Cx, ui: &WidgetRef, actions: &Actions) {
        if let Some(text) = ui.text_input(cx, ids!(folio_text)).changed(actions) {
            if self.screen == Screen::Writing {
                self.typed(cx, ui, text);
                self.show_state(cx, ui);
            }
        }
        if let Some(words) = ui.text_input(cx, ids!(folio_words)).changed(actions) {
            self.words = words;
            self.show(cx, ui, Place::Top);
        }
        let clicked = |cx: &mut Cx, id: &[LiveId]| ui.button(cx, id).clicked(actions);
        for (id, tab) in TABS {
            if clicked(cx, id) {
                self.tab = tab;
                return self.show(cx, ui, Place::Top);
            }
        }
        for (id, new) in [
            (ids!(folio_new_note), New::Note),
            (ids!(folio_new_list), New::List),
            (ids!(folio_new_draft), New::Draft),
        ] {
            if clicked(cx, id) {
                return self.open_new(cx, ui, new);
            }
        }
        for (id, tool) in [
            (ids!(folio_task), Tool::Task),
            (ids!(folio_item), Tool::List),
            (ids!(folio_heading), Tool::Heading),
            (ids!(folio_bold), Tool::Bold),
            (ids!(folio_italic), Tool::Italic),
        ] {
            if clicked(cx, id) {
                return self.use_tool(cx, ui, tool);
            }
        }
        if clicked(cx, ids!(folio_undo)) {
            return self.undo(cx, ui);
        }
        if clicked(cx, ids!(folio_back)) {
            // Where another app has opened it, this leads to Folio's own list.
            if let Some(open) = &mut self.open {
                open.handed = false;
            }
            self.back(cx, ui);
        } else if clicked(cx, ids!(folio_clear)) {
            self.search_for(cx, ui, String::new());
        } else if clicked(cx, ids!(folio_done)) {
            self.stop_writing(cx, ui);
        } else if clicked(cx, ids!(folio_edit)) {
            self.start_writing(cx, ui, None);
        } else if clicked(cx, ids!(folio_pin)) {
            self.pin();
        } else if clicked(cx, ids!(folio_draft)) {
            self.move_note(cx, ui, |note, folder| notes::set_draft(note, folder, !note.is_draft(folder)));
        } else if clicked(cx, ids!(folio_kind)) {
            self.move_note(cx, ui, |note, _| notes::set_markdown(note, !notes::is_markdown(&note.path)));
        } else if clicked(cx, ids!(folio_send)) {
            if self.store(cx) {
                let path = self.open.as_ref().and_then(|open| Some(open.note.as_ref()?.path.clone()));
                self.wishes.extend(path.map(Wish::Email));
            }
        } else if clicked(cx, ids!(folio_delete)) {
            self.delete(cx, ui);
        } else if clicked(cx, ids!(folio_regret)) {
            self.bring_back();
        } else {
            return;
        }
        self.show(cx, ui, Place::Keep);
    }

    /// Follows the finger on the page and the list, after the widgets have seen it.
    pub fn handle_event(&mut self, cx: &mut Cx, ui: &WidgetRef, event: &Event) {
        if self.focus.is_some() && self.frame.is_event(event).is_some() {
            self.take_focus(cx, ui);
        }
        let Some(pointer) = pointer(event) else { return };
        match self.screen {
            Screen::List => {
                let list = ui.widget(cx, ids!(folio_list));
                let tapped = list.borrow_mut::<SlateList>().and_then(|mut list| list.take_tap());
                if let Some(path) = tapped.and_then(|index| self.shown.get(index)).cloned() {
                    if let Err(error) = self.open_note(cx, ui, &path, false) {
                        self.message = error;
                        self.look();
                    }
                    self.show(cx, ui, Place::Keep);
                }
            }
            Screen::Reading => {
                let widget = ui.widget(cx, ids!(folio_page));
                let (link, block) = match widget.borrow_mut::<AlmanacPage>() {
                    Some(mut page) => (page.follow(cx, pointer), page.take_block()),
                    None => return,
                };
                if let Some(link) = link {
                    self.follow_link(cx, ui, &link);
                } else if let Some(index) = block {
                    self.tap_block(cx, ui, index);
                }
            }
            Screen::Writing => {
                if let Some(mut editor) = ui.widget(cx, ids!(folio_editor)).borrow_mut::<FolioEditor>() {
                    self.wants_keyboard |= editor.take_tap();
                }
            }
        }
    }

    /// The field can only get the cursor once it is on screen.
    fn take_focus(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let field = ui.text_input(cx, ids!(folio_text));
        if field.area().is_empty() {
            self.frame = cx.new_next_frame();
            return;
        }
        if let Some(cursor) = self.focus.take() {
            select(cx, &field, cursor..cursor);
            field.take_key_focus(cx);
            self.wants_keyboard = true;
        }
    }

    /// Follows the search for notes and the door. Returns true if the Home slate may be different.
    pub fn poll(&mut self, cx: &mut Cx, ui: &WidgetRef, store: Option<&DataStore>) -> bool {
        if let Some(door) = &self.door {
            self.wishes.extend(door.try_iter().map(Wish::Show));
        }
        let result = self.scan.as_ref().and_then(|scan| match scan.found.try_recv() {
            Ok(found) => Some((found, scan.changes)),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some((Err("The search for notes stopped.".to_string()), scan.changes)),
        });
        let mut changed = false;
        if let Some((found, changes)) = result {
            self.scan = None;
            self.scanned = true;
            match found {
                Ok((found, taken, failed)) => {
                    self.error = None;
                    if !self.saved.gnote {
                        self.saved.gnote = true;
                        self.keep = true;
                        self.message = match (taken, failed) {
                            (0, 0) => String::new(),
                            (_, 0) => format!("{} came over from Gnote.", count(taken, "note")),
                            _ => format!("{} came over from Gnote, and {failed} could not be read.", count(taken, "note")),
                        };
                    }
                    if changes == self.changes {
                        self.notes = found.notes;
                        self.unreadable = found.unreadable;
                    } else {
                        // Something was saved while it looked.
                        self.look();
                    }
                }
                Err(error) => {
                    log!("mobile-os-shell: Folio: {error}");
                    self.error = Some(error);
                }
            }
            if self.on_screen {
                self.show(cx, ui, Place::Keep);
            }
            changed = true;
        }
        if std::mem::take(&mut self.keep) {
            if let Some(store) = store {
                if let Err(error) = store.save_state(STATE, &self.saved.to_state()) {
                    log!("mobile-os-shell: cannot save Folio state: {error}");
                }
            }
            changed = true;
        }
        changed
    }

    /// Runs once a second.
    pub fn tick(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let due = self.open.as_ref().is_some_and(Open::due);
        if due {
            self.store(cx);
        }
        let forgotten = self.deleted.take_if(|(_, since)| since.elapsed() > REGRET).is_some();
        if forgotten {
            self.message.clear();
        }
        if self.on_screen && (due || forgotten) {
            self.show(cx, ui, Place::Keep);
        }
    }

    // What is on screen

    fn rows(&mut self) -> Vec<Row> {
        let words: Vec<String> = self.words.to_lowercase().split_whitespace().map(str::to_string).collect();
        let mut shown: Vec<(usize, &Note)> = self
            .notes
            .iter()
            .filter(|note| match self.tab {
                Tab::All => true,
                Tab::Lists => note.tasks.is_some(),
                Tab::Drafts => note.is_draft(&self.folder),
            })
            .filter(|note| note.has(&words))
            .map(|note| {
                let pin = self.pin_of(&note.path);
                (self.saved.pinned.iter().position(|other| Some(other) == pin.as_ref()).unwrap_or(usize::MAX), note)
            })
            .collect();
        shown.sort_by_key(|(pin, _)| *pin);
        let rows = shown.iter().map(|(pin, note)| {
            let draft = note.is_draft(&self.folder);
            let mut about = vec![when(note.stamp.changed)];
            if draft {
                about.push(format!("Draft, {}", count(words_in(&note.text), "word")));
            } else if let Some(folder) = note.path.parent().and_then(|folder| self.pin_of(folder)).filter(|folder| !folder.is_empty()) {
                about.push(folder);
            }
            let line = if words.is_empty() { None } else { line_with(&note.text, &note.title, &words) };
            about.push(line.unwrap_or_else(|| note.preview.clone()));
            about.retain(|part| !part.is_empty());
            Row {
                title: note.title.clone(),
                detail: shorten(&about.join("  ·  "), 120),
                side: note.tasks.map(|(done, all)| format!("{done} / {all}")).unwrap_or_default(),
                style: if *pin == usize::MAX { Style::Plain } else { Style::Marked },
            }
        });
        let rows = rows.collect();
        self.shown = shown.into_iter().map(|(_, note)| note.path.clone()).collect();
        rows
    }

    fn empty_text(&self) -> String {
        if let Some(error) = &self.error {
            return error.clone();
        }
        if !self.scanned {
            return "Looking for notes…".to_string();
        }
        if !self.words.trim().is_empty() {
            return "No note has all of these words.".to_string();
        }
        match self.tab {
            Tab::All => format!(
                "No notes yet.\n\nEvery note is a Markdown or text file in\n{}\nand stays on this phone.",
                self.folder.display()
            ),
            Tab::Lists => "No checklists yet.\n\nA note is one as soon as it has a line that begins with - [ ].".to_string(),
            Tab::Drafts => "No drafts yet.\n\nDrafts are for longer texts, and show how many words they have.".to_string(),
        }
    }

    fn summary(&self) -> String {
        let mut parts = Vec::new();
        if !self.notes.is_empty() {
            parts.push(count(self.notes.len(), "note"));
        }
        if self.unreadable > 0 {
            parts.push(format!("{} not readable", count(self.unreadable, "file")));
        }
        parts.join(" · ")
    }

    /// The short text beside the name of the note.
    fn show_state(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let text = match &self.open {
            Some(open) if open.failed => "NOT SAVED".to_string(),
            Some(open) if open.draft => count(words_in(&open.text), "word"),
            Some(open) if open.changed.is_none() && open.note.is_some() && self.screen == Screen::Writing => "Saved".to_string(),
            _ => String::new(),
        };
        let label = ui.label(cx, ids!(folio_state));
        if label.text() != text {
            label.set_text(cx, &text);
        }
    }

    fn show(&mut self, cx: &mut Cx, ui: &WidgetRef, place: Place) {
        if self.screen == Screen::Reading && self.open.as_ref().is_some_and(|open| open.pieces.is_empty()) {
            self.lay_out(cx, ui, false);
        }
        let list = self.screen == Screen::List;
        let writing = self.screen == Screen::Writing;
        let reading = self.screen == Screen::Reading;
        let rows = if list { self.rows() } else { Vec::new() };
        let empty = list && rows.is_empty();
        let note = self.open.as_ref().and_then(|open| open.note.as_ref());
        let ours = note.is_some_and(|note| note.path.starts_with(&self.folder));
        let pinned = note.is_some_and(|note| self.is_pinned(&note.path));
        let (markdown, draft) = self.open.as_ref().map_or((true, false), |open| (open.markdown, open.draft));
        let name = match note {
            Some(note) => notes::stem(&note.path),
            None if draft => "New draft".to_string(),
            None => "New note".to_string(),
        };
        for (id, on) in [
            (ids!(folio_header), list),
            (ids!(folio_tabs), list),
            (ids!(folio_search_box), list && !(self.notes.is_empty() && self.words.is_empty())),
            (ids!(folio_clear), !self.words.is_empty()),
            (ids!(folio_list), list && !empty),
            (ids!(folio_empty), empty),
            (ids!(folio_new), list),
            (ids!(folio_regret), list && self.deleted.is_some()),
            (ids!(folio_top), !list),
            (ids!(folio_page), reading),
            (ids!(folio_about), reading && ours),
            (ids!(folio_reading), reading),
            (ids!(folio_delete), ours),
            (ids!(folio_editor), writing),
            (ids!(folio_writing), writing),
            (ids!(folio_signs), writing && markdown),
            (ids!(folio_gap), writing && !markdown),
        ] {
            ui.widget(cx, id).set_visible(cx, on);
        }
        for (id, tab) in TABS {
            choose_tab(cx, ui, id, self.tab == tab);
        }
        if list {
            if let Some(mut list) = ui.widget(cx, ids!(folio_list)).borrow_mut::<SlateList>() {
                list.set_rows(cx, rows, place);
            }
            ui.label(cx, ids!(folio_empty_text)).set_text(cx, &if empty { self.empty_text() } else { String::new() });
            ui.label(cx, ids!(folio_summary)).set_text(cx, &self.summary());
        } else {
            ui.button(cx, ids!(folio_back)).set_text(cx, &format!("←  {}", shorten(&name, 30)));
            ui.button(cx, ids!(folio_pin)).set_text(cx, if pinned { "UNPIN" } else { "PIN" });
            ui.button(cx, ids!(folio_draft)).set_text(cx, if draft { "FINISHED" } else { "MAKE A DRAFT" });
            ui.button(cx, ids!(folio_kind)).set_text(cx, if markdown { "PLAIN TEXT" } else { "MARKDOWN" });
        }
        show_note(cx, ui, ids!(folio_note), &self.message);
        self.show_state(cx, ui);
        ui.widget(cx, ids!(folio_panel)).redraw(cx);
    }
}

const TABS: [(&[LiveId], Tab); 3] = [
    (ids!(folio_tab_all), Tab::All),
    (ids!(folio_tab_lists), Tab::Lists),
    (ids!(folio_tab_drafts), Tab::Drafts),
];

pub fn select(cx: &mut Cx, field: &TextInputRef, selected: Range<usize>) {
    let cursor = |index| Cursor { index, prefer_next_row: false };
    field.set_selection(cx, Selection { anchor: cursor(selected.start), cursor: cursor(selected.end) });
}

#[cfg(test)]
mod tests {
    use super::notes::tests::Folder;
    use super::*;

    #[test]
    fn other_apps_can_only_hand_over_texts() {
        let folder = Folder::new("door");
        let path = folder.write("a.md", "a");
        assert_eq!(file_in(&json!({"kind": "folio", "file": path})), Ok(path));
        let other = folder.write("a.sh", "a");
        for bad in [json!({}), json!({"file": "a.md"}), json!({"file": other}), json!({"file": folder.0.join("b.md")}), json!({"file": folder.0})] {
            assert!(file_in(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn saved_state_survives_a_restart_and_bad_state_is_reported() {
        let saved = Saved { pinned: vec!["a \"b\".md".into(), "Drafts/é.txt".into()], gnote: true };
        assert_eq!(Saved::from_state(&saved.to_state()), Ok(saved));
        assert!(Saved::from_state("{}").is_err() && Saved::from_state("nonsense").is_err());
    }

    #[test]
    fn a_pin_follows_its_note_and_home_shows_no_other() {
        let folder = Folder::new("pins");
        let mut folio = Folio { folder: folder.0.clone(), ..Folio::default() };
        for (name, text) in [("Diary.md", "Secret"), ("List.md", "List\n- [x] a\n- [ ] b")] {
            folio.put(None, Some(Note::read(&folder.write(name, text)).unwrap()));
        }
        assert_eq!(folio.slate(), "FOLIO\nNotes, lists\nand drafts");
        folio.saved.pinned = vec!["Gone.md".into(), "List.md".into()];
        assert_eq!(folio.slate(), "FOLIO\nList\n1 of 2 done");
        let list = folio.first_pinned().unwrap().clone();
        let draft = notes::set_draft(&list, &folder.0, true).unwrap();
        folio.put(Some(list.path), Some(draft.clone()));
        assert!(folio.is_pinned(&draft.path) && folio.notes.len() == 2);
        assert_eq!(folio.saved.pinned, ["Gone.md", "Drafts/List.md"]);
        folio.put(Some(draft.path), None);
        assert_eq!(folio.saved.pinned, ["Gone.md"]);
        // What lies elsewhere is not one of the notes.
        let outside = Folder::new("pins-outside");
        folio.put(None, Some(Note::read(&outside.write("a.md", "a")).unwrap()));
        assert_eq!(folio.notes.len(), 1);
    }

    #[test]
    fn the_list_shows_what_was_asked_for() {
        let folder = Folder::new("rows");
        folder.write("Drafts/Speech.md", "Dear all\n\nthank you");
        folder.write("Shop.md", "Shop\n- [ ] Milk\n- [x] Tea");
        folder.write("Work/Plan.txt", "Plan");
        let notes = notes::scan(&folder.0, &[]).unwrap().notes;
        let mut folio = Folio { folder: folder.0.clone(), notes, ..Folio::default() };
        let mut titles = |tab, words: &str| {
            (folio.tab, folio.words) = (tab, words.to_string());
            let mut rows = folio.rows();
            assert_eq!(rows.len(), folio.shown.len());
            rows.sort_by(|one, other| one.title.cmp(&other.title));
            rows.into_iter().map(|row| (row.title, row.side)).collect::<Vec<_>>()
        };
        let row = |title: &str, side: &str| (title.to_string(), side.to_string());
        assert_eq!(titles(Tab::All, ""), [row("Dear all", ""), row("Plan", ""), row("Shop", "1 / 2")]);
        assert_eq!(titles(Tab::Lists, ""), [row("Shop", "1 / 2")]);
        assert_eq!(titles(Tab::Drafts, ""), [row("Dear all", "")]);
        assert_eq!(titles(Tab::All, " MILK shop"), [row("Shop", "1 / 2")]);
        // The name of a file counts too.
        assert_eq!(titles(Tab::All, "speech"), [row("Dear all", "")]);
        (folio.tab, folio.words) = (Tab::All, "milk".to_string());
        assert!(folio.rows()[0].detail.ends_with("- [ ] Milk"));
    }

    #[test]
    fn words_are_counted_without_signs() {
        assert_eq!(words_in("# Dear *all*,\n\n- [ ] thank you - 2 times"), 6);
    }
}
