//! Tabula Citadel: the files of the phone.
//!
//! Everything that takes time happens next to the shell: lists and searches in `files.rs`, copies and the trash
//! in `work.rs`, and archives in `scripts/citadel-service.py`. `reader.rs` shows and changes what is in one file.

mod files;
pub mod paper;
mod reader;
pub mod sheet;
mod table;
mod text;
mod work;

use crate::door;
use crate::folders::user_folder;
use crate::list::{count, pointer, shorten, show_note, size_text, Place, Row, SlateList, Style};
use crate::service::Service;
use crate::storage::DataStore;
use crate::trash;
use files::{about, kind_of, name_of, space, when, Entry, Order};
use makepad_widgets::*;
use reader::Reader;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use work::{spawn, Job, News, Outcome, Running};

const HELPER: &str = "citadel-service.py";
const STATE: &str = "citadel";
/// How long the first tap on a button that needs two counts.
const SURE_FOR: Duration = Duration::from_secs(4);
/// How long what was deleted can be brought back with one tap. It stays in the trash after that.
const REGRET: Duration = Duration::from_secs(12);
/// The words are looked for when nothing was typed for this long.
const PAUSE: Duration = Duration::from_millis(400);
/// Where Tabula opens USB drives: os/oneplus12/drives.
const DRIVES: &str = "/media";
/// A text of this many lines is as long as the page for it can show.
const MOST_INSIDE: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Page {
    Places,
    Folder(PathBuf),
    Trash,
    Details(Vec<PathBuf>),
    Archive(PathBuf),
    /// A text, a table or a document, which `reader` has. It is always the last one.
    Document(PathBuf),
}

/// A page, and the row that was first when another one came over it.
struct Step {
    page: Page,
    first: usize,
    /// Another app has opened it, and Back leads there.
    handed: bool,
}

/// What is being typed.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Typing {
    Search,
    NewFolder,
    Rename(PathBuf),
    Pack(Vec<PathBuf>),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Wish {
    Open { path: PathBuf, kind: &'static str },
    Email(Vec<PathBuf>),
    /// To play a file, or what was made of it so that it can be played.
    Sound { path: PathBuf, named: PathBuf },
    /// Back to the app that Citadel was opened from.
    Back,
}

#[derive(Debug, PartialEq, Eq)]
enum Request {
    Folder(PathBuf),
    File { path: PathBuf, kind: &'static str },
}

fn read_request(request: &Value) -> Result<Request, &'static str> {
    let path = PathBuf::from(request["file"].as_str().ok_or("There is no file to show.")?);
    match request["kind"].as_str() {
        Some("files") | None if path.is_file() => Err("This folder is not there."),
        Some(kind) if path.is_file() => {
            let kind = ["archive", "pdf", "text", "office", "media"].into_iter().find(|known| *known == kind);
            Ok(Request::File { path, kind: kind.ok_or("Citadel does not open this kind of file.")? })
        }
        _ if path.is_dir() => Ok(Request::Folder(path)),
        _ => Err("This is not there."),
    }
}

enum Found {
    List { serial: u64, entries: Result<Vec<Entry>, String>, changed: Option<SystemTime> },
    Sum { serial: u64, files: u64, bytes: u64 },
}

/// One of the places that Citadel begins with.
struct Spot {
    title: String,
    detail: String,
    page: Page,
    /// Citadel can let go of this drive, so that it can be pulled out.
    drive: bool,
}

pub struct Citadel {
    service: Service,
    reader: Reader,
    /// The document that the helper does something for.
    reading: Option<PathBuf>,
    /// What the helper is doing, for people.
    packing: Option<&'static str>,
    open: bool,
    wanted: bool,
    door: Option<Receiver<Request>>,
    wishes: Vec<Wish>,
    /// The first is always `Places`.
    steps: Vec<Step>,
    spots: Vec<Spot>,
    entries: Vec<Entry>,
    /// Counts what was asked for, so that a late answer is not taken for another one.
    serial: u64,
    loading: bool,
    stop: Arc<AtomicBool>,
    found: (Sender<Found>, Receiver<Found>),
    /// When the folder on screen had changed last, as it was listed.
    changed: Option<SystemTime>,
    sum: Option<(u64, u64)>,
    inside: Option<Value>,
    chosen: Vec<PathBuf>,
    /// What is to be put elsewhere, and whether it leaves its place.
    carried: Option<(Vec<PathBuf>, bool)>,
    typing: Option<Typing>,
    words: String,
    typed: Option<Instant>,
    /// The field that the keyboard should come up for.
    focus: Option<&'static [LiveId]>,
    wants_keyboard: Option<&'static [LiveId]>,
    job: Option<Running>,
    going: Option<(u64, u64)>,
    undo: Option<(Vec<PathBuf>, Instant)>,
    sure: Option<Instant>,
    note: String,
    order: Order,
    hidden: bool,
    /// Whether the rows on screen are not those of `entries` and `chosen` any more.
    stale: bool,
}

impl Default for Citadel {
    fn default() -> Self {
        Self {
            service: Service::default(),
            reader: Reader::default(),
            reading: None,
            packing: None,
            open: false,
            wanted: false,
            door: None,
            wishes: Vec::new(),
            steps: vec![Step { page: Page::Places, first: 0, handed: false }],
            spots: Vec::new(),
            entries: Vec::new(),
            serial: 0,
            loading: false,
            stop: Arc::default(),
            found: mpsc::channel(),
            changed: None,
            sum: None,
            inside: None,
            chosen: Vec::new(),
            carried: None,
            typing: None,
            words: String::new(),
            typed: None,
            focus: None,
            wants_keyboard: None,
            job: None,
            going: None,
            undo: None,
            sure: None,
            note: String::new(),
            order: Order::default(),
            hidden: false,
            stale: true,
        }
    }
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from)
}

/// Where something made of a file goes: beside it, or to Downloads if that lies in the trash or cannot be written.
fn beside(path: &Path) -> PathBuf {
    let folder = path.parent().filter(|folder| !trash::is_trash(folder) && folder.starts_with(home())).map(Path::to_path_buf);
    folder.or_else(|| user_folder("DOWNLOAD", "Downloads").ok()).unwrap_or_else(home)
}

/// The drives that are open.
fn mounted() -> Vec<PathBuf> {
    files::drives(&std::fs::read_to_string("/proc/self/mounts").unwrap_or_default())
}

fn things(number: usize) -> String {
    count(number, "thing")
}

fn now() -> (i64, i64) {
    let now = makepad_civil_time::now_secs() as i64;
    let local = makepad_civil_time::local_now();
    let day = i64::from(makepad_civil_time::from_ymd(local.year, local.month, local.day)) - i64::from(makepad_civil_time::from_ymd(1970, 1, 1));
    let clock = day * 86_400 + i64::from(local.hour * 3600 + local.minute * 60);
    (now, (clock - now + 450).div_euclid(900) * 900)
}

impl Citadel {
    pub fn load(&mut self, store: &DataStore) {
        let saved = store.read_state(STATE).ok().flatten().and_then(|text| serde_json::from_str::<Value>(&text).ok());
        if let Some(saved) = saved {
            self.order = Order::from_name(saved["order"].as_str().unwrap_or_default());
            self.hidden = saved["hidden"] == true;
        }
    }

    fn keep(&mut self, store: Option<&DataStore>) {
        let state = json!({"order": self.order.name(), "hidden": self.hidden}).to_string();
        if let Some(Err(error)) = store.map(|store| store.save_state(STATE, &state)) {
            self.note = format!("This could not be saved: {error}");
        }
    }

    pub fn listen(&mut self) -> Result<(), String> {
        self.door = Some(door::listen("citadel", read_request)?);
        Ok(())
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Whether another app has asked for Citadel, once.
    pub fn is_wanted(&mut self) -> bool {
        std::mem::take(&mut self.wanted)
    }

    pub fn take_wishes(&mut self) -> Vec<Wish> {
        std::mem::take(&mut self.wishes)
    }

    pub fn take_wants_keyboard(&mut self) -> Option<&'static [LiveId]> {
        self.wants_keyboard.take().or_else(|| self.reader.take_wants_keyboard())
    }

    /// Whether a finger moves something sideways, so that this is not a swipe back.
    pub fn holding(&self, cx: &mut Cx, ui: &WidgetRef) -> bool {
        self.is_document() && self.reader.holding(cx, ui)
    }

    pub fn say(&mut self, note: String) {
        self.note = note;
    }

    /// What Home's slate says.
    pub fn slate(&self) -> String {
        match space(&home()) {
            Some((free, _)) => format!("CITADEL\nFiles\n{} free", size_text(free)),
            None => "CITADEL\nFiles".to_string(),
        }
    }

    pub fn open(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        self.open = true;
        self.reader.come_back();
        self.refresh();
        self.show(cx, ui, Place::Keep);
    }

    /// From Home it begins at the beginning, but for a document that is not saved yet.
    pub fn start(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        if self.steps.len() > 1 && !self.has_changes() {
            self.close_reader(cx, ui);
            self.leave_page();
            self.steps.truncate(1);
        }
    }

    pub fn leave(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        self.open = false;
        if self.is_document() {
            self.reader.leave(cx, ui);
        }
        self.sure = None;
        self.stop.store(true, Ordering::Relaxed);
        self.loading = false;
    }

    fn page(&self) -> &Page {
        &self.steps.last().expect("The first page is never closed.").page
    }

    /// The folder on screen.
    fn folder(&self) -> Option<&Path> {
        match self.page() {
            Page::Folder(folder) => Some(folder),
            _ => None,
        }
    }

    fn is_document(&self) -> bool {
        matches!(self.page(), Page::Document(_))
    }

    fn has_changes(&self) -> bool {
        self.is_document() && self.reader.has_changes()
    }

    fn close_reader(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        if self.is_document() {
            self.reader.close(cx, ui);
        }
    }

    /// Shows a text, a table or a document.
    fn read(&mut self, cx: &mut Cx, ui: &WidgetRef, path: PathBuf, handed: bool) {
        if self.has_changes() {
            if self.reader.path() != path {
                self.reader.note = format!("Save or leave “{}” first.", shorten(&name_of(self.reader.path()), 40));
                self.show(cx, ui, Place::Keep);
            }
            return;
        }
        if self.is_document() {
            self.steps.pop();
        }
        self.go(cx, ui, Page::Document(path.clone()));
        if let Some(step) = self.steps.last_mut() {
            step.handed = handed;
        }
        self.reader.open(cx, ui, &path);
        self.ask_for_reader();
        self.show(cx, ui, Place::Keep);
    }

    /// Goes back from a document to where it was opened.
    fn close_document(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        cx.set_key_focus(Area::Empty);
        self.reader.close(cx, ui);
        self.leave_page();
        if self.steps.pop().is_some_and(|step| step.handed) {
            self.wishes.push(Wish::Back);
        }
        self.refresh();
        self.show(cx, ui, Place::Keep);
    }

    /// Hands on what the reader wants from the helper, once that has nothing else to do.
    fn ask_for_reader(&mut self) {
        if self.packing.is_some() || !self.is_document() {
            return;
        }
        if let Some((what, request)) = self.reader.take_ask() {
            self.reading = Some(self.reader.path().to_path_buf());
            self.ask(what, request);
            if self.packing.is_none() {
                self.reading = None;
                self.reader.stopped();
            }
        }
    }

    /// Asks for a form of a sound that Zephyr can play.
    pub fn prepare_sound(&mut self, path: &Path) {
        if !self.is_busy() {
            let folder = std::env::var_os("XDG_CACHE_HOME").map_or_else(|| home().join(".cache"), PathBuf::from).join("tabula-citadel");
            self.ask("Preparing the sound…", json!({"do": "sound", "file": path, "to": folder}));
        }
    }

    fn is_search(&self) -> bool {
        self.typing == Some(Typing::Search)
    }

    fn leave_page(&mut self) {
        self.chosen.clear();
        self.entries.clear();
        self.typing = None;
        self.words.clear();
        self.typed = None;
        self.sure = None;
        self.sum = None;
        self.inside = None;
        self.changed = None;
        self.stale = true;
        self.note.clear();
    }

    fn go(&mut self, cx: &mut Cx, ui: &WidgetRef, page: Page) {
        let list = ui.widget(cx, ids!(citadel_list));
        let first = list.borrow::<SlateList>().map_or(0, |list| list.first(cx));
        if let Some(step) = self.steps.last_mut() {
            step.first = first;
        }
        self.leave_page();
        self.steps.push(Step { page, first: 0, handed: false });
        self.refresh();
        self.show(cx, ui, Place::Top);
    }

    /// Goes back one page. Returns false if there was none to leave.
    pub fn back(&mut self, cx: &mut Cx, ui: &WidgetRef) -> bool {
        cx.set_key_focus(Area::Empty);
        self.sure = None;
        if self.is_document() {
            if self.reader.back(cx, ui) {
                self.show(cx, ui, Place::Keep);
            } else {
                self.close_document(cx, ui);
            }
            return true;
        }
        if !self.chosen.is_empty() && self.typing.as_ref().is_none_or(|typing| *typing == Typing::Search) {
            self.chosen.clear();
            self.stale = true;
            self.show(cx, ui, Place::Keep);
            return true;
        }
        if self.typing.take().is_some() {
            self.words.clear();
            self.typed = None;
            self.note.clear();
            self.refresh();
            self.show(cx, ui, Place::Top);
            return true;
        }
        if self.steps.len() < 2 {
            return false;
        }
        self.leave_page();
        self.steps.pop();
        self.refresh();
        // The rows come a moment later.
        self.show(cx, ui, Place::Keep);
        true
    }

    /// Reads the page again.
    fn refresh(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.stop = Arc::default();
        self.serial += 1;
        self.loading = true;
        let (serial, stop, order, hidden) = (self.serial, self.stop.clone(), self.order, self.hidden);
        let idle = self.job.is_none() && self.packing.is_none();
        let words = if self.is_search() { self.words.trim().to_string() } else { String::new() };
        let page = self.page().clone();
        let started = match page {
            Page::Places if words.is_empty() => {
                self.loading = false;
                self.spots = self.places();
                self.stale = true;
                return;
            }
            Page::Places | Page::Folder(_) if !words.is_empty() => {
                let folder = self.folder().map_or_else(home, Path::to_path_buf);
                spawn("citadel-find", &self.found.0, move |tell| {
                    let entries = files::find(&folder, &words, hidden, &stop);
                    tell(Found::List { serial, entries: Ok(entries), changed: None });
                })
            }
            Page::Places => return,
            Page::Folder(folder) => spawn("citadel-list", &self.found.0, move |tell| {
                if idle {
                    work::sweep(&folder);
                }
                let changed = folder.metadata().and_then(|about| about.modified()).ok();
                let entries = files::list(&folder, hidden).map_err(|error| format!("This folder cannot be read: {}.", work::reason(&error)));
                let entries = entries.map(|mut entries| {
                    files::sort(&mut entries, order);
                    entries
                });
                tell(Found::List { serial, entries, changed });
            }),
            Page::Trash => spawn("citadel-list", &self.found.0, move |tell| {
                let folder = trash::folder().unwrap_or_default();
                let changed = folder.metadata().and_then(|about| about.modified()).ok();
                // Without a trash, nothing was thrown away.
                let mut entries = files::list(&folder, true).unwrap_or_default();
                files::sort(&mut entries, Order::Name);
                tell(Found::List { serial, entries: Ok(entries), changed });
            }),
            Page::Details(what) => spawn("citadel-sum", &self.found.0, move |tell| {
                let (files, bytes) = files::sum(&what, &stop);
                tell(Found::Sum { serial, files, bytes });
            }),
            Page::Document(_) => {
                self.loading = false;
                return;
            }
            Page::Archive(path) => {
                if self.inside.is_none() && self.packing.is_none() {
                    self.ask("Looking into the archive…", json!({"do": "look", "file": path}));
                }
                self.loading = false;
                return;
            }
        };
        if let Err(error) = started {
            self.loading = false;
            self.note = error;
        }
    }

    fn places(&self) -> Vec<Spot> {
        let inside = |folder: &Path| std::fs::read_dir(folder).map_or(0, |entries| entries.flatten().filter(|entry| !files::is_hidden(&entry.path())).count());
        let mut spots = vec![Spot { title: "Home folder".to_string(), detail: things(inside(&home())), page: Page::Folder(home()), drive: false }];
        for (key, name) in [("DOCUMENTS", "Documents"), ("DOWNLOAD", "Downloads"), ("PICTURES", "Pictures"), ("MUSIC", "Music"), ("VIDEOS", "Videos")] {
            let Some(folder) = user_folder(key, name).ok().filter(|folder| folder.is_dir()) else { continue };
            spots.push(Spot { title: name.to_string(), detail: things(inside(&folder)), page: Page::Folder(folder), drive: false });
        }
        for drive in mounted() {
            let detail = space(&drive).map_or(String::new(), |(free, all)| format!("{} of {} free", size_text(free), size_text(all)));
            spots.push(Spot { title: name_of(&drive), detail, drive: drive.starts_with(DRIVES), page: Page::Folder(drive) });
        }
        let thrown = trash::folder().and_then(|folder| std::fs::read_dir(folder).ok()).map_or(0, |entries| entries.flatten().count());
        let detail = if thrown == 0 { "Empty".to_string() } else { things(thrown) };
        spots.push(Spot { title: "Trash".to_string(), detail, page: Page::Trash, drive: false });
        spots
    }

    fn ask(&mut self, what: &'static str, request: Value) {
        match self.service.keep_running(HELPER, &[]).and_then(|()| self.service.ask(request)) {
            Ok(()) => self.packing = Some(what),
            Err(error) => {
                log!("mobile-os-shell: Citadel: {error}");
                self.note = "This cannot be done right now.".to_string();
            }
        }
    }

    fn is_busy(&mut self) -> bool {
        let busy = self.job.is_some() || self.packing.is_some();
        if busy {
            self.note = "Wait until this is done, or stop it.".to_string();
        }
        busy
    }

    fn start_job(&mut self, job: Job) {
        if self.is_busy() {
            return;
        }
        self.note.clear();
        self.undo = None;
        self.sure = None;
        match Running::start(job) {
            Ok(job) => {
                self.job = Some(job);
                self.going = None;
                self.chosen.clear();
                self.stale = true;
            }
            Err(error) => self.note = error,
        }
    }

    fn finish_job(&mut self, job: Job, outcome: Outcome) {
        let made = outcome.made.len();
        let done = |(one, more): (&str, &str)| match made {
            0 => String::new(),
            1 => format!("{} {one}", outcome.made.first().map(|path| format!("“{}”", shorten(&name_of(path), 40))).unwrap_or_default()),
            _ => format!("{} {more}", things(made)),
        };
        let mut note = match &job {
            Job::Copy { .. } => done(("was copied.", "were copied.")),
            Job::Move { .. } => done(("was moved.", "were moved.")),
            Job::Trash { .. } => done(("went to the trash.", "went to the trash.")),
            Job::Restore(_) => done(("is back where it was.", "are back where they were.")),
            Job::Destroy(what) if outcome.trouble.is_empty() && !outcome.stopped => match what.len() {
                1 => "It is gone.".to_string(),
                number => format!("{} are gone.", things(number)),
            },
            Job::Destroy(_) => String::new(),
        };
        if outcome.stopped {
            note = format!("{note} The rest was stopped.").trim_start().to_string();
        }
        for trouble in &outcome.trouble {
            note = format!("{note}\n{trouble}").trim_start().to_string();
        }
        self.note = note;
        match job {
            Job::Trash { .. } if made > 0 => self.undo = Some((outcome.made, Instant::now())),
            // What could not be carried can be tried elsewhere.
            Job::Copy { .. } | Job::Move { .. } if made > 0 => self.carried = None,
            _ => {}
        }
        self.refresh();
    }

    fn take_event(&mut self, cx: &mut Cx, ui: &WidgetRef, event: &Value) {
        if event["event"] != "going" {
            if let Some(path) = self.reading.take() {
                self.packing = None;
                self.going = None;
                if self.is_document() && self.reader.path() == path {
                    self.reader.take_event(cx, ui, event);
                }
                return;
            }
        }
        match event["event"].as_str() {
            Some("sound") => {
                self.packing = None;
                let path = |name: &str| PathBuf::from(event[name].as_str().unwrap_or_default());
                // Whoever has gone elsewhere does not want to hear it any more.
                if self.open {
                    self.wishes.push(Wish::Sound { path: path("ready"), named: path("file") });
                }
            }
            Some("going") => self.going = event["done"].as_u64().zip(event["total"].as_u64()),
            Some("inside") => {
                self.packing = None;
                if matches!(self.page(), Page::Archive(path) if path.to_str() == event["file"].as_str()) {
                    self.inside = Some(event.clone());
                }
            }
            Some("ejected") => {
                self.packing = None;
                let path = PathBuf::from(event["file"].as_str().unwrap_or_default());
                self.note = format!("You can pull out “{}” now.", shorten(&name_of(&path), 40));
                self.refresh();
            }
            Some("made") => {
                self.packing = None;
                self.going = None;
                let path = PathBuf::from(event["file"].as_str().unwrap_or_default());
                if matches!(self.page(), Page::Archive(_)) && self.steps.len() > 1 {
                    self.leave_page();
                    self.steps.pop();
                }
                self.chosen.clear();
                self.note = format!("“{}” is in {}.", shorten(&name_of(&path), 40), path.parent().map_or_else(String::new, |folder| self.title_of(folder)));
                self.refresh();
            }
            _ => {
                self.packing = None;
                self.going = None;
                self.note = event["message"].as_str().unwrap_or("This did not work.").to_string();
                self.refresh();
            }
        }
    }

    fn title_of(&self, folder: &Path) -> String {
        if folder == home() { "your home folder".to_string() } else { format!("“{}”", name_of(folder)) }
    }

    /// What is new. Returns whether Home's slate may say something else.
    pub fn poll(&mut self, cx: &mut Cx, ui: &WidgetRef) -> bool {
        let mut changed = false;
        let mut finished = false;
        let mut place = Place::Keep;
        while let Ok(found) = self.found.1.try_recv() {
            match found {
                Found::List { serial, entries, changed: when } if serial == self.serial => {
                    self.loading = false;
                    self.changed = when;
                    match entries {
                        Ok(entries) => self.entries = entries,
                        Err(error) => {
                            self.entries.clear();
                            self.note = error;
                        }
                    }
                    self.chosen.retain(|path| path.symlink_metadata().is_ok());
                    self.stale = true;
                    if let Some(step) = self.steps.last_mut().filter(|step| step.first > 0) {
                        place = Place::At(std::mem::take(&mut step.first));
                    }
                }
                Found::Sum { serial, files, bytes } if serial == self.serial => {
                    self.loading = false;
                    self.sum = Some((files, bytes));
                }
                _ => continue,
            }
            changed = true;
        }
        let news: Vec<_> = self.job.iter().flat_map(|job| job.news.try_iter()).collect();
        for news in news {
            changed = true;
            match news {
                News::Going(done, total) => self.going = Some((done, total)),
                News::Done(outcome) => {
                    self.going = None;
                    finished = true;
                    if let Some(job) = self.job.take() {
                        self.finish_job(job.job, outcome);
                    }
                }
            }
        }
        let (events, stopped) = self.service.events();
        for event in &events {
            changed = true;
            finished = true;
            self.take_event(cx, ui, event);
        }
        if stopped && self.packing.take().is_some() {
            self.going = None;
            self.note = "This did not work.".to_string();
            if self.reading.take().is_some() {
                self.reader.stopped();
            }
            changed = true;
        }
        if self.is_document() {
            changed |= self.reader.poll(cx, ui);
            self.ask_for_reader();
            if self.reader.take_done() {
                self.close_document(cx, ui);
            }
        }
        let requests: Vec<_> = self.door.iter().flat_map(|door| door.try_iter()).collect();
        for request in requests {
            // A sound is played elsewhere.
            self.wanted |= !matches!(&request, Request::File { kind: "media", .. });
            let handed = !self.open;
            match request {
                Request::Folder(path) => self.open_page(cx, ui, Page::Folder(path)),
                Request::File { path, kind: "media" } => self.play(path),
                Request::File { path, kind } => self.open_file(cx, ui, &path, kind, handed),
            }
        }
        if changed && self.open {
            self.show(cx, ui, place);
        }
        finished
    }

    fn open_page(&mut self, cx: &mut Cx, ui: &WidgetRef, page: Page) {
        if self.has_changes() {
            self.reader.note = format!("Save or leave “{}” first.", shorten(&name_of(self.reader.path()), 40));
        } else if *self.page() != page {
            if self.is_document() {
                self.reader.close(cx, ui);
                self.steps.pop();
            }
            self.go(cx, ui, page);
        }
    }

    pub fn play(&mut self, path: PathBuf) {
        self.wishes.push(Wish::Sound { named: path.clone(), path });
    }

    /// Shows a file or a folder that another part of the shell has.
    pub fn open_file(&mut self, cx: &mut Cx, ui: &WidgetRef, path: &Path, kind: &str, handed: bool) {
        match kind {
            _ if path.is_dir() => self.open_page(cx, ui, Page::Folder(path.to_path_buf())),
            "archive" => self.open_page(cx, ui, Page::Archive(path.to_path_buf())),
            _ => self.read(cx, ui, path.to_path_buf(), handed),
        }
    }

    /// Once a second.
    pub fn tick(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        if !self.open {
            if self.packing.is_none() && self.service.is_running() {
                self.service.stop();
            }
            self.reader.tick();
            return;
        }
        if self.undo.as_ref().is_some_and(|(_, since)| since.elapsed() > REGRET) {
            self.undo = None;
        }
        if self.sure.is_some_and(|since| since.elapsed() > SURE_FOR) {
            self.sure = None;
        }
        // Another app may have put something there.
        let folder = match self.page() {
            Page::Folder(folder) => Some(folder.clone()),
            Page::Trash => trash::folder(),
            _ => None,
        };
        if let Some(folder) = folder.filter(|_| !self.loading && !self.is_search() && self.job.is_none()) {
            let changed = folder.metadata().and_then(|about| about.modified()).ok();
            if changed != self.changed {
                self.refresh();
            }
        }
        // A drive was plugged in or pulled out.
        if *self.page() == Page::Places && !self.is_search() {
            let shown = self.spots.iter().filter_map(|spot| match &spot.page {
                Page::Folder(folder) if files::is_drive(folder) => Some(folder),
                _ => None,
            });
            if !shown.eq(mounted().iter()) {
                self.refresh();
            }
        }
        self.show(cx, ui, Place::Keep);
    }

    fn type_into(&mut self, cx: &mut Cx, ui: &WidgetRef, typing: Typing, text: &str) {
        let field = if typing == Typing::Search { ids!(citadel_words) } else { ids!(citadel_name) };
        ui.text_input(cx, field).set_text(cx, text);
        self.typing = Some(typing);
        self.words.clear();
        self.note.clear();
        self.focus = Some(field);
    }

    /// Takes the name that was typed.
    fn enter(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let text = ui.text_input(cx, ids!(citadel_name)).text();
        let name = match files::check_name(&text) {
            Ok(name) => name.to_string(),
            Err(error) => {
                self.note = error.to_string();
                return;
            }
        };
        let folder = self.folder().map_or_else(home, Path::to_path_buf);
        match self.typing.clone() {
            Some(Typing::NewFolder) => match std::fs::create_dir(folder.join(&name)) {
                Ok(()) => self.note.clear(),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    self.note = "There is something with this name already.".to_string();
                    return;
                }
                Err(error) => {
                    self.note = format!("The folder could not be made: {}.", work::reason(&error));
                    return;
                }
            },
            Some(Typing::Rename(path)) => {
                let to = path.with_file_name(&name);
                if to != path {
                    // On some drives "a" and "A" are the same, so this one may be there as itself.
                    let itself = name.to_lowercase() == name_of(&path).to_lowercase();
                    if to.symlink_metadata().is_ok() && !itself {
                        self.note = "There is something with this name already.".to_string();
                        return;
                    }
                    if let Err(error) = std::fs::rename(&path, &to) {
                        self.note = format!("It could not be renamed: {}.", work::reason(&error));
                        return;
                    }
                }
                self.chosen.clear();
            }
            Some(Typing::Pack(what)) => {
                if self.is_busy() {
                    return;
                }
                self.ask("Compressing…", json!({"do": "pack", "files": what, "to": folder, "name": name}));
                self.chosen.clear();
            }
            _ => return,
        }
        self.typing = None;
        cx.set_key_focus(Area::Empty);
        self.refresh();
    }

    pub fn handle_actions(&mut self, cx: &mut Cx, ui: &WidgetRef, actions: &Actions, store: Option<&DataStore>) {
        if actions.is_empty() {
            return;
        }
        let clicked = |cx: &mut Cx, id: &[LiveId]| ui.button(cx, id).clicked(actions);
        let mut place = Place::Keep;
        if let Some(words) = ui.text_input(cx, ids!(citadel_words)).changed(actions) {
            self.words = words;
            self.typed = Some(Instant::now());
            place = Place::Top;
        } else if clicked(cx, ids!(citadel_enter)) || ui.text_input(cx, ids!(citadel_name)).returned(actions).is_some() {
            self.enter(cx, ui);
        } else if clicked(cx, ids!(citadel_back)) {
            self.back(cx, ui);
            return;
        } else if self.is_document() && !clicked(cx, ids!(citadel_stop)) {
            self.reader.handle_actions(cx, ui, actions, beside);
            self.ask_for_reader();
            if self.reader.take_done() {
                self.close_document(cx, ui);
                return;
            }
        } else if clicked(cx, ids!(citadel_search)) {
            self.type_into(cx, ui, Typing::Search, "");
        } else if clicked(cx, ids!(citadel_new)) {
            self.type_into(cx, ui, Typing::NewFolder, "");
        } else if clicked(cx, ids!(citadel_order)) {
            self.order = self.order.next();
            self.keep(store);
            self.refresh();
            place = Place::Top;
        } else if clicked(cx, ids!(citadel_hidden)) {
            self.hidden = !self.hidden;
            self.keep(store);
        } else if clicked(cx, ids!(citadel_stop)) {
            if let Some(job) = &self.job {
                job.stop();
            } else if self.packing.take().is_some() {
                self.service.cut_off();
                self.going = None;
                if self.reading.take().is_some() {
                    self.reader.stopped();
                }
                self.note = "It was stopped.".to_string();
                self.refresh();
            }
        } else if clicked(cx, ids!(citadel_undo)) {
            if let Some((what, _)) = self.undo.take() {
                self.start_job(Job::Restore(what));
            }
        } else if clicked(cx, ids!(citadel_drop)) {
            self.carried = None;
        } else if clicked(cx, ids!(citadel_paste)) {
            if let (Some((what, moves)), Some(to)) = (self.carried.clone(), self.folder().map(Path::to_path_buf)) {
                self.start_job(if moves { Job::Move { what, to } } else { Job::Copy { what, to } });
            }
        } else if clicked(cx, ids!(citadel_unpack)) {
            if let Page::Archive(path) = self.page().clone() {
                if !self.is_busy() {
                    self.ask("Unpacking…", json!({"do": "unpack", "file": path, "to": beside(&path)}));
                }
            }
        } else if clicked(cx, ids!(citadel_text)) {
            if let Page::Details(what) = self.page().clone() {
                if let [path] = &what[..] {
                    self.read(cx, ui, path.clone(), false);
                    return;
                }
            }
        } else if clicked(cx, ids!(citadel_empty_trash)) {
            self.destroy(self.entries.iter().map(|entry| entry.path.clone()).collect());
        } else {
            self.act_on_chosen(cx, ui, clicked);
        }
        self.show(cx, ui, place);
    }

    /// Deletes for good with the second tap.
    fn destroy(&mut self, what: Vec<PathBuf>) {
        if what.is_empty() {
            return;
        }
        if self.sure.take().is_some_and(|since| since.elapsed() <= SURE_FOR) {
            self.start_job(Job::Destroy(what));
        } else {
            self.sure = Some(Instant::now());
            self.note = format!("{} will be gone for good.", if what.len() == 1 { "It".to_string() } else { things(what.len()) });
        }
    }

    fn act_on_chosen(&mut self, cx: &mut Cx, ui: &WidgetRef, clicked: impl Fn(&mut Cx, &[LiveId]) -> bool) {
        let what = self.chosen.clone();
        if clicked(cx, ids!(citadel_all)) {
            self.chosen = match self.chosen.len() == self.entries.len() {
                true => Vec::new(),
                false => self.entries.iter().map(|entry| entry.path.clone()).collect(),
            };
            self.stale = true;
        }
        let Some(first) = what.first() else { return };
        if clicked(cx, ids!(citadel_copy)) || clicked(cx, ids!(citadel_move)) {
            let moves = clicked(cx, ids!(citadel_move));
            self.carried = Some((what, moves));
            self.chosen.clear();
            self.stale = true;
            self.note = "Now open the folder that it should go to.".to_string();
        } else if clicked(cx, ids!(citadel_share)) {
            if what.iter().any(|path| path.is_dir()) {
                self.note = "An email cannot carry a folder. Compress it first, then share the archive.".to_string();
            } else {
                self.chosen.clear();
                self.stale = true;
                self.wishes.push(Wish::Email(what));
            }
        } else if clicked(cx, ids!(citadel_delete)) {
            match trash::folder() {
                Some(trash) => self.start_job(Job::Trash { what, trash }),
                None => self.note = "There is no trash to put it in.".to_string(),
            }
        } else if clicked(cx, ids!(citadel_rename)) {
            if what.len() == 1 {
                let name = name_of(first);
                self.type_into(cx, ui, Typing::Rename(first.clone()), &name);
            } else {
                self.note = "Choose one thing to rename it.".to_string();
            }
        } else if clicked(cx, ids!(citadel_pack)) {
            let name = first.file_stem().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            self.type_into(cx, ui, Typing::Pack(what), &name);
        } else if clicked(cx, ids!(citadel_details)) {
            self.go(cx, ui, Page::Details(what));
        } else if clicked(cx, ids!(citadel_destroy)) || clicked(cx, ids!(citadel_destroy_trash)) {
            self.destroy(what);
        } else if clicked(cx, ids!(citadel_restore)) {
            self.start_job(Job::Restore(what));
        }
    }

    pub fn handle_event(&mut self, cx: &mut Cx, ui: &WidgetRef, event: &Event) {
        if let Some(field) = self.focus.filter(|field| !ui.widget(cx, field).area().is_empty()) {
            // It can only get the cursor once it is on screen.
            self.focus = None;
            ui.text_input(cx, field).take_key_focus(cx);
            self.wants_keyboard = Some(field);
        }
        if self.typed.is_some_and(|typed| typed.elapsed() >= PAUSE) {
            self.typed = None;
            self.refresh();
            self.show(cx, ui, Place::Top);
        }
        if self.is_document() {
            if self.reader.handle_event(cx, ui, event) {
                self.show(cx, ui, Place::Keep);
            }
            return;
        }
        if pointer(event).is_none() {
            return;
        }
        let list = ui.widget(cx, ids!(citadel_list));
        let tapped = list.borrow_mut::<SlateList>().and_then(|mut list| list.take_tap_at());
        let Some((row, side)) = tapped else { return };
        cx.set_key_focus(Area::Empty);
        if *self.page() == Page::Places && !self.shows_entries() {
            let Some(spot) = self.spots.get(row) else { return };
            let page = spot.page.clone();
            match &page {
                Page::Folder(drive) if side && spot.drive => {
                    if !self.is_busy() {
                        self.note.clear();
                        self.ask("Writing everything to the drive…", json!({"do": "eject", "file": drive}));
                    }
                    self.show(cx, ui, Place::Keep);
                }
                _ => self.go(cx, ui, page),
            }
            return;
        }
        let Some(entry) = self.entries.get(row).cloned() else { return };
        if side || !self.chosen.is_empty() || *self.page() == Page::Trash {
            match self.chosen.iter().position(|path| *path == entry.path) {
                Some(place) => {
                    self.chosen.remove(place);
                }
                None => self.chosen.push(entry.path),
            }
            self.sure = None;
            self.stale = true;
            self.note.clear();
            self.show(cx, ui, Place::Keep);
        } else if entry.folder {
            self.go(cx, ui, Page::Folder(entry.path));
        } else {
            match kind_of(&entry.path) {
                Some("archive") => self.go(cx, ui, Page::Archive(entry.path)),
                Some("pdf" | "text" | "office") => self.read(cx, ui, entry.path, false),
                Some("media") => self.play(entry.path),
                Some(kind) => self.wishes.push(Wish::Open { path: entry.path, kind }),
                None if entry.size > 0 && text::looks_like_text(&entry.path) => self.read(cx, ui, entry.path, false),
                None => self.go(cx, ui, Page::Details(vec![entry.path])),
            }
        }
    }

    /// Whether the rows are files, and not the places to begin with.
    fn shows_entries(&self) -> bool {
        match self.page() {
            Page::Folder(_) | Page::Trash => true,
            Page::Places => self.is_search() && !self.words.trim().is_empty(),
            _ => false,
        }
    }

    fn rows(&self) -> Vec<Row> {
        if *self.page() == Page::Places && !self.shows_entries() {
            let row = |spot: &Spot| Row { title: spot.title.clone(), detail: spot.detail.clone(), side: if spot.drive { "EJECT" } else { "›" }.to_string(), ..Row::default() };
            return self.spots.iter().map(row).collect();
        }
        let (now, offset) = now();
        let (in_trash, in_search) = (*self.page() == Page::Trash, self.is_search());
        let base = self.folder().map_or_else(home, Path::to_path_buf);
        let row = |entry: &Entry| {
            let from = match (in_trash, in_search) {
                (true, _) => trash::origin(&entry.path).and_then(|path| Some(format!("from {}", self.title_of(path.parent()?)))),
                (_, true) => entry.path.parent().and_then(|folder| folder.strip_prefix(&base).ok()).map(|folder| folder.display().to_string()),
                _ => None,
            };
            let size = if entry.folder { "Folder".to_string() } else { size_text(entry.size) };
            let parts = [size, when(entry.changed, now, offset), from.unwrap_or_default()];
            let chosen = self.chosen.contains(&entry.path);
            Row {
                title: entry.name.clone(),
                detail: parts.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("  ·  "),
                side: if chosen { "CHOSEN" } else if self.chosen.is_empty() { "•••" } else { "" }.to_string(),
                style: if chosen { Style::Marked } else { Style::Plain },
            }
        };
        self.entries.iter().map(row).collect()
    }

    fn details(&self, what: &[PathBuf]) -> (String, String) {
        let sum = match self.sum {
            Some((files, bytes)) => format!("{} in {}", size_text(bytes), count(files as usize, "file")),
            None => "Counting…".to_string(),
        };
        let [path] = what else { return (things(what.len()), sum) };
        let Ok(entry) = Entry::read(path.clone()) else { return (name_of(path), "It is not there any more.".to_string()) };
        let (now, offset) = now();
        let mut lines = vec![if entry.folder { "Folder".to_string() } else { about(path) }];
        lines.push(if entry.folder { sum } else { format!("{} ({} bytes)", size_text(entry.size), entry.size) });
        lines.push(format!("Changed: {}", when(entry.changed, now, offset)));
        lines.push(format!("In: {}", path.parent().unwrap_or(path).display()));
        if entry.link {
            lines.push(format!("Leads to: {}", std::fs::read_link(path).unwrap_or_default().display()));
        }
        if !entry.folder && kind_of(path).is_none() {
            lines.push("\nNothing on this phone opens this kind of file.".to_string());
        }
        (entry.name, lines.join("\n"))
    }

    fn inside(&self) -> String {
        let Some(inside) = &self.inside else { return String::new() };
        let number = |value: &Value| value.as_u64().unwrap_or(0);
        let files = inside["files"].as_array().map_or(&[][..], Vec::as_slice);
        let mut lines = vec![match number(&inside["size"]) {
            0 => count(number(&inside["count"]) as usize, "file"),
            size => format!("{}, {} when unpacked", count(number(&inside["count"]) as usize, "file"), size_text(size)),
        }, String::new()];
        lines.extend(files.iter().take(MOST_INSIDE).map(|file| match number(&file["size"]) {
            0 => file["name"].as_str().unwrap_or_default().to_string(),
            size => format!("{}  ·  {}", file["name"].as_str().unwrap_or_default(), size_text(size)),
        }));
        if number(&inside["count"]) as usize > MOST_INSIDE {
            lines.push("And more.".to_string());
        }
        lines.join("\n")
    }

    fn show(&mut self, cx: &mut Cx, ui: &WidgetRef, place: Place) {
        if !self.open {
            return;
        }
        let see = |cx: &mut Cx, id: &[LiveId], visible: bool| ui.widget(cx, id).set_visible(cx, visible);
        let set = |cx: &mut Cx, id: &[LiveId], text: &str| ui.button(cx, id).set_text(cx, text);
        let page = self.page().clone();
        let chosen = self.chosen.len();
        let (places, in_trash, in_folder) = (page == Page::Places, page == Page::Trash, matches!(page, Page::Folder(_)));
        let searching = self.is_search();
        let naming = self.typing.is_some() && !searching;

        let title = match &page {
            _ if chosen > 0 && !naming => format!("{chosen} chosen"),
            _ if searching => "Search".to_string(),
            Page::Places => String::new(),
            Page::Folder(folder) if *folder == home() => "Home folder".to_string(),
            Page::Folder(path) => name_of(path),
            Page::Trash => "Trash".to_string(),
            Page::Details(_) => "Details".to_string(),
            Page::Archive(path) => name_of(path),
            // A copy that was saved has another name.
            Page::Document(_) => name_of(self.reader.path()),
        };
        see(cx, ids!(citadel_back), !title.is_empty());
        set(cx, ids!(citadel_back), &format!("←  {}", shorten(&title, 32)));
        let room = space(self.folder().unwrap_or(&home())).map_or(String::new(), |(free, all)| format!("{} of {} free", size_text(free), size_text(all)));
        let document = matches!(page, Page::Document(_));
        let room = if document { self.reader.place(cx, ui) } else { room };
        ui.label(cx, ids!(citadel_room)).set_text(cx, &room);

        let busy = self.packing.or_else(|| {
            Some(match &self.job.as_ref()?.job {
                Job::Copy { .. } => "Copying…",
                Job::Move { .. } => "Moving…",
                Job::Destroy(_) => "Deleting…",
                _ => "One moment…",
            })
        });
        see(cx, ids!(citadel_going), busy.is_some());
        if let Some(busy) = busy {
            let (done, total) = self.going.unwrap_or((0, 0));
            let told = if total > 0 { format!("{busy}  {} of {}", size_text(done), size_text(total)) } else { busy.to_string() };
            ui.label(cx, ids!(citadel_going_text)).set_text(cx, &told);
        }
        let note = if document && !self.reader.note.is_empty() { &self.reader.note } else { &self.note };
        show_note(cx, ui, ids!(citadel_note), note);
        see(cx, ids!(citadel_reader), document);
        if document {
            self.reader.show(cx, ui, busy.is_some());
        }

        see(cx, ids!(citadel_finder), searching);
        see(cx, ids!(citadel_naming), naming);
        set(cx, ids!(citadel_enter), match self.typing {
            Some(Typing::NewFolder) => "MAKE FOLDER",
            Some(Typing::Pack(_)) => "COMPRESS",
            _ => "RENAME",
        });

        let listed = places || in_trash || in_folder;
        let none = if self.shows_entries() { self.entries.is_empty() } else { self.spots.is_empty() };
        see(cx, ids!(citadel_list), listed && !none);
        if listed && (self.stale || place != Place::Keep) {
            let rows = self.rows();
            self.stale = false;
            if let Some(mut list) = ui.widget(cx, ids!(citadel_list)).borrow_mut::<SlateList>() {
                list.set_rows(cx, rows, place);
            }
        }
        see(cx, ids!(citadel_empty), listed && none);
        ui.label(cx, ids!(citadel_empty_text)).set_text(cx, match () {
            _ if self.loading || self.typed.is_some() => "One moment…",
            _ if searching && self.words.trim().is_empty() => "Type a part of the name.",
            _ if searching => "Nothing here has this name.",
            _ if in_trash => "The trash is empty.",
            _ => "This folder is empty.",
        });

        let (name, told) = match &page {
            Page::Details(what) => self.details(what),
            Page::Archive(path) => (name_of(path), self.inside()),
            _ => Default::default(),
        };
        see(cx, ids!(citadel_about), !listed && !document);
        if !listed {
            ui.label(cx, ids!(citadel_about_name)).set_text(cx, &name);
            ui.label(cx, ids!(citadel_about_text)).set_text(cx, &told);
        }
        let unknown = matches!(&page, Page::Details(what) if matches!(what.as_slice(), [path] if path.is_file() && kind_of(path).is_none()));
        see(cx, ids!(citadel_text), unknown);
        see(cx, ids!(citadel_unpack), matches!(page, Page::Archive(_)) && self.inside.is_some() && busy.is_none());

        // What can be done, in one or two lines at the lower edge.
        let quiet = chosen == 0 && !naming;
        see(cx, ids!(citadel_undo), self.undo.is_some() && quiet && busy.is_none());
        see(cx, ids!(citadel_carry), self.carried.is_some() && quiet && listed && !in_trash);
        if let Some((what, moves)) = &self.carried {
            see(cx, ids!(citadel_paste), in_folder && !searching);
            set(cx, ids!(citadel_paste), &format!("{} HERE", if *moves { "MOVE" } else { "COPY" }));
            set(cx, ids!(citadel_drop), &format!("FORGET {}", things(what.len()).to_uppercase()));
        }
        see(cx, ids!(citadel_folder_actions), quiet && (places || in_folder) && !searching);
        see(cx, ids!(citadel_new), in_folder);
        see(cx, ids!(citadel_order), in_folder);
        see(cx, ids!(citadel_hidden), places);
        set(cx, ids!(citadel_order), &format!("SORT: {}", self.order.name().to_uppercase()));
        set(cx, ids!(citadel_hidden), if self.hidden { "HIDDEN FILES: ON" } else { "HIDDEN FILES: OFF" });
        see(cx, ids!(citadel_chosen), chosen > 0 && !naming && !in_trash);
        see(cx, ids!(citadel_chosen_trash), chosen > 0 && in_trash);
        see(cx, ids!(citadel_empty_trash), chosen == 0 && in_trash && !self.entries.is_empty() && busy.is_none());
        let sure = self.sure.is_some();
        set(cx, ids!(citadel_destroy), if sure { "TAP AGAIN" } else { "DELETE FOR GOOD" });
        set(cx, ids!(citadel_destroy_trash), if sure { "TAP AGAIN" } else { "DELETE FOR GOOD" });
        set(cx, ids!(citadel_empty_trash), if sure { "TAP AGAIN TO EMPTY THE TRASH" } else { "EMPTY THE TRASH" });
        set(cx, ids!(citadel_all), if chosen == self.entries.len() { "NONE" } else { "ALL" });
    }
}

#[cfg(test)]
mod tests {
    use super::files::tests::Scratch;
    use super::*;

    #[test]
    fn the_door_takes_folders_and_archives() {
        let scratch = Scratch::new("door");
        let file = scratch.file("a.zip", "");
        assert_eq!(read_request(&json!({"kind": "files", "file": scratch.0})), Ok(Request::Folder(scratch.0.clone())));
        assert_eq!(read_request(&json!({"kind": "archive", "file": file})), Ok(Request::File { path: file.clone(), kind: "archive" }));
        assert_eq!(read_request(&json!({"kind": "office", "file": file})), Ok(Request::File { path: file.clone(), kind: "office" }));
        assert!(read_request(&json!({"kind": "program", "file": file})).is_err());
        assert!(read_request(&json!({"kind": "files", "file": file})).is_err());
        assert!(read_request(&json!({"kind": "files"})).is_err());
    }

    #[test]
    fn nothing_is_gone_for_good_with_one_tap() {
        let mut citadel = Citadel::default();
        let scratch = Scratch::new("sure");
        let file = scratch.file("a", "");
        citadel.destroy(vec![file.clone()]);
        assert!(citadel.job.is_none() && citadel.sure.is_some());
        // The second tap came too late.
        citadel.sure = Instant::now().checked_sub(SURE_FOR * 2);
        citadel.destroy(vec![file.clone()]);
        assert!(citadel.job.is_none() && file.exists());
        citadel.destroy(vec![file.clone()]);
        let job = citadel.job.take().unwrap();
        assert!(job.news.iter().any(|news| matches!(news, News::Done(_))) && !file.exists());
    }

    #[test]
    fn what_was_done_is_told() {
        let mut citadel = Citadel::default();
        let path = PathBuf::from("/x/Letter.pdf");
        let carried = Some((vec![path.clone()], true));
        citadel.carried.clone_from(&carried);
        let job = Job::Move { what: vec![path.clone()], to: "/y".into() };
        citadel.finish_job(job.clone(), Outcome { trouble: vec!["Letter.pdf: this is not allowed.".into()], ..Outcome::default() });
        assert_eq!((citadel.note.as_str(), &citadel.carried), ("Letter.pdf: this is not allowed.", &carried));
        citadel.finish_job(job, Outcome { made: vec![path.clone()], ..Outcome::default() });
        assert_eq!((citadel.note.as_str(), &citadel.carried), ("“Letter.pdf” was moved.", &None));
        citadel.finish_job(Job::Trash { what: vec![], trash: "/t".into() }, Outcome { made: vec![path.clone(), path], stopped: true, ..Outcome::default() });
        assert_eq!(citadel.note, "2 things went to the trash. The rest was stopped.");
        assert!(citadel.undo.is_some());
    }
}
