//! Tabula Almanac: Wikipedia, Wikivoyage and field references that need no connection.
//!
//! The knowledge comes in packs, ZIM files from the Kiwix project. The shell reads their pages
//! itself; `scripts/almanac-service.py` searches them and keeps them up to date.

pub mod page;
mod schedule;
pub mod view;
mod zim;

use crate::list::{choose_tab, pointer, shorten, show_note, Place, Row, SlateList, Style};
use crate::service::Service;
use makepad_widgets::*;
use page::{Kind, Page as Content};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::hash::{BuildHasher, Hasher, RandomState};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use schedule::{hour_name, Every, Fetch, Plan};
use view::AlmanacPage;
use zim::Zim;

const HELPER: &str = "almanac-service.py";
/// How long the first tap on a button that needs two counts.
const SURE_FOR: Duration = Duration::from_secs(4);
/// Without a connection, or on mobile data, it is tried again after this time.
const RETRY: Duration = Duration::from_secs(60 * 60);
const KEPT_RECENT: usize = 20;
const SIZES: [f32; 5] = [11.0, 12.5, 14.0, 16.0, 18.5];
const USUAL_SIZE: usize = 1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Search,
    Saved,
    Packs,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Screen {
    #[default]
    Lists,
    Reading,
    Contents,
    /// The details of one pack.
    Pack(String),
    /// When new editions are looked for and fetched.
    Updates,
}

/// A page in a pack. `pack` stays the same when an update changes the file's name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Spot {
    pack: String,
    path: String,
    title: String,
}

/// A page that was read before the one on screen, and how far.
#[derive(Clone, Debug)]
struct Stop {
    spot: Spot,
    place: (usize, f64),
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Pack {
    id: String,
    title: String,
    about: String,
    essential: bool,
    file: Option<String>,
    version: String,
    offer: String,
    installed: u64,
    size: u64,
    /// How much of a download is there.
    part: u64,
    waiting: bool,
    /// Put there by the user; Almanac does not update it.
    own: bool,
}

impl Pack {
    fn from_value(value: &Value, own: bool) -> Option<Self> {
        let text = |name: &str| value[name].as_str().unwrap_or_default().to_string();
        let number = |name: &str| value[name].as_u64().unwrap_or(0);
        Some(Self {
            id: value["id"].as_str()?.to_string(),
            title: text("title"),
            about: text("about"),
            essential: value["essential"] == true,
            file: value["file"].as_str().map(str::to_string),
            version: text("version"),
            offer: text("offer"),
            installed: number("installed"),
            size: number("size"),
            part: number("part"),
            waiting: value["waiting"] == true,
            own,
        })
    }

    fn outdated(&self) -> bool {
        self.file.is_some() && self.offer > self.version
    }
}

/// Where a tap on a row of the search page leads.
#[derive(Clone, Debug, PartialEq)]
enum Goal {
    Spot(Spot),
    FrontPage(String),
    AnyPage,
}

enum Job {
    Open { files: Vec<(String, PathBuf)>, pack: String, path: String, fragment: String, place: (usize, f64) },
    Front { files: Vec<(String, PathBuf)>, pack: String },
    Any { files: Vec<(String, PathBuf)> },
}

struct Opened {
    spot: Spot,
    content: Content,
    place: (usize, f64),
}

#[derive(Default)]
pub struct Almanac {
    service: Service,
    folder: PathBuf,
    open: bool,
    loaded: bool,
    jobs: Option<Sender<Job>>,
    pages: Option<Receiver<Result<Opened, String>>>,
    /// A page that is on its way.
    opening: bool,
    packs: Vec<Pack>,
    /// Whether the service has told what there is.
    known: bool,
    /// When the library last answered.
    checked: u64,
    /// How far the pack is that is being fetched: its id, bytes and size, or nothing while it
    /// is checked.
    progress: Option<(String, Option<(u64, u64)>)>,
    /// Whether packs are being fetched.
    busy: bool,
    /// Whether an automatic update runs.
    syncing: bool,
    checking: bool,
    tab: Tab,
    screen: Screen,
    words: String,
    /// Pages whose title fits, with the other name that did if it was not the title itself.
    titles: Vec<(Spot, String)>,
    texts: Vec<(Spot, String)>,
    goals: Vec<Goal>,
    reading: Option<(Spot, Content)>,
    earlier: Vec<Stop>,
    /// The blocks that the rows of the contents stand for.
    headings: Vec<usize>,
    saved: Vec<Spot>,
    recent: Vec<Spot>,
    size: Option<usize>,
    plan: Plan,
    /// Whether there are packs that can be updated, and new editions of them. Kept for when the
    /// service does not run.
    has_packs: bool,
    has_updates: bool,
    tried: Option<Instant>,
    note: String,
    /// When DELETE was tapped for the first time.
    sure: Option<Instant>,
    /// A request that waits for a yes to using mobile data.
    costly: Option<Value>,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs())
}

/// A moment in the phone's own time.
fn local(seconds: u64) -> i64 {
    seconds as i64 + i64::from(makepad_civil_time::local_or_utc(seconds as i64).offset)
}

fn format_size(bytes: u64) -> String {
    match bytes {
        0..=999_999_999 => format!("{} MB", bytes.div_ceil(1_000_000)),
        _ => format!("{:.1} GB", bytes as f64 / 1e9),
    }
}

/// "2026-09" as "September 2026".
fn edition(version: &str) -> String {
    let mut parts = version.split('-');
    let year = parts.next().unwrap_or_default();
    let month = parts.next().and_then(|month| month.get(..2)?.parse().ok());
    match month.filter(|month| (1..=12).contains(month)) {
        Some(month) => format!("{} {year}", makepad_civil_time::month_name(month)),
        None => version.to_string(),
    }
}

fn spots(value: &Value) -> Vec<Spot> {
    let spot = |value: &Value| {
        Some(Spot {
            pack: value["pack"].as_str()?.to_string(),
            path: value["path"].as_str()?.to_string(),
            title: value["title"].as_str()?.to_string(),
        })
    };
    value.as_array().into_iter().flatten().filter_map(spot).collect()
}

fn as_value(spots: &[Spot]) -> Value {
    spots
        .iter()
        .map(|spot| json!({"pack": spot.pack, "path": spot.path, "title": spot.title}))
        .collect()
}

/// Which pack has the pages of another wiki that one page links to.
fn pack_of_site(site: &str) -> &'static [&'static str] {
    match site {
        "en.wikipedia.org" | "simple.wikipedia.org" => &["wikipedia", "wikipedia-short"],
        "en.wikivoyage.org" => &["wikivoyage"],
        "wikem.org" | "www.wikem.org" => &["wikem"],
        "www.appropedia.org" | "appropedia.org" => &["appropedia"],
        _ => &[],
    }
}

/// Stands between the pack, path and fragment of a link inside Almanac. No path has it.
const PART: char = '\u{1f}';

/// Reads pages on a thread of its own, so that a slow one does not stop the screen.
fn read_pages(jobs: Receiver<Job>, pages: Sender<Result<Opened, String>>) {
    let mut open: HashMap<PathBuf, Zim> = HashMap::new();
    while let Ok(mut job) = jobs.recv() {
        // Only the last thing that was tapped counts.
        while let Ok(later) = jobs.try_recv() {
            job = later;
        }
        let result = read_page(&mut open, job);
        if pages.send(result).is_err() {
            return;
        }
        SignalToUI::set_ui_signal();
    }
}

fn damaged(error: std::io::Error) -> String {
    format!("The pack cannot be read: {error}.")
}

fn open_pack<'a>(
    open: &'a mut HashMap<PathBuf, Zim>,
    files: &[(String, PathBuf)],
    pack: &str,
) -> Result<&'a mut Zim, String> {
    let (_, path) = files
        .iter()
        .find(|(id, _)| id == pack)
        .ok_or("The pack with this page is not installed.")?;
    if !open.contains_key(path) {
        open.insert(path.clone(), Zim::open(path).map_err(damaged)?);
    }
    open.get_mut(path).ok_or_else(|| "The pack is gone.".to_string())
}

fn read_page(open: &mut HashMap<PathBuf, Zim>, job: Job) -> Result<Opened, String> {
    let files = match &job {
        Job::Open { files, .. } | Job::Front { files, .. } | Job::Any { files } => files.clone(),
    };
    open.retain(|path, _| files.iter().any(|(_, file)| file == path));
    let missing = || "This page is not in the pack.".to_string();
    let (pack, entry, fragment, place) = match job {
        Job::Open { pack, path, fragment, place, .. } => {
            let zim = open_pack(open, &files, &pack)?;
            let mut entry = zim.page(&path).map_err(damaged)?;
            if entry.is_none() {
                // Packs do not agree on how a space in a path is written.
                let other = if path.contains('_') { path.replace('_', " ") } else { path.replace(' ', "_") };
                entry = zim.page(&other).map_err(damaged)?;
            }
            (pack, entry.ok_or_else(missing)?, fragment, place)
        }
        Job::Front { pack, .. } => {
            let entry = open_pack(open, &files, &pack)?.main_page().map_err(damaged)?.ok_or_else(missing)?;
            (pack, entry, String::new(), (0, 0.0))
        }
        Job::Any { .. } => {
            let random = || RandomState::new().build_hasher().finish();
            let pack = files
                .get(random() as usize % files.len().max(1))
                .map(|(id, _)| id.clone())
                .ok_or("There is no pack yet.")?;
            let entry = open_pack(open, &files, &pack)?
                .some_page(std::iter::repeat_with(random).take(200))
                .map_err(damaged)?
                .ok_or_else(missing)?;
            (pack, entry, String::new(), (0, 0.0))
        }
    };
    let html = open_pack(open, &files, &pack)?.content(&entry).map_err(damaged)?;
    let keep = |link: &str| {
        if let Some((path, fragment)) = page::resolve(&entry.path, link) {
            return Some(format!("{pack}{PART}{path}{PART}{fragment}"));
        }
        let (site, path) = page::other_wiki(link)?;
        let other = pack_of_site(&site).iter().find(|other| files.iter().any(|(id, _)| id == *other))?;
        Some(format!("{other}{PART}{path}{PART}"))
    };
    let title = entry.title();
    let content = page::read(&String::from_utf8_lossy(&html), &title, keep);
    if content.blocks.is_empty() {
        return Err("This page has no text.".to_string());
    }
    let place = match content.anchors.get(&fragment).filter(|_| !fragment.is_empty()) {
        Some(block) => (*block, 0.0),
        None => place,
    };
    Ok(Opened { spot: Spot { pack, path: entry.path.clone(), title }, content, place })
}

impl Almanac {
    /// Text for the Home slate.
    pub fn slate(&self) -> String {
        match self.recent.first() {
            Some(spot) => format!("ALMANAC\n{}", shorten(&spot.title, 17)),
            None => "ALMANAC\nOffline".to_string(),
        }
    }

    /// Reads what was saved, before Almanac is opened, for Home and for automatic updates.
    pub fn load(&mut self, data: &Path) {
        self.folder = data.join("almanac");
        self.loaded = true;
        let text = match fs::read_to_string(self.folder.join("library.json")) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
            Err(error) => {
                log!("mobile-os-shell: Almanac: {error}");
                return;
            }
        };
        match serde_json::from_str::<Value>(&text) {
            Ok(value) => {
                self.saved = spots(&value["saved"]);
                self.recent = spots(&value["recent"]);
                self.size = value["size"].as_u64().map(|size| (size as usize).min(SIZES.len() - 1));
                self.plan = Plan::from_value(&value["plan"]);
                self.has_packs = value["has_packs"] == true;
                self.has_updates = value["has_updates"] == true;
                self.checked = value["checked"].as_u64().unwrap_or(0);
            }
            Err(error) => log!("mobile-os-shell: Almanac: {error}"),
        }
    }

    fn keep(&mut self) {
        let value = json!({
            "saved": as_value(&self.saved), "recent": as_value(&self.recent),
            "size": self.size, "checked": self.checked, "plan": self.plan.as_value(),
            "has_packs": self.has_packs, "has_updates": self.has_updates,
        });
        let part = self.folder.join("library.part");
        let kept = fs::create_dir_all(&self.folder)
            .and_then(|()| fs::write(&part, value.to_string()))
            .and_then(|()| fs::rename(&part, self.folder.join("library.json")));
        if let Err(error) = kept {
            self.note = format!("Saved pages could not be kept: {error}");
        }
    }

    // The service

    fn keep_running(&mut self) -> Result<(), String> {
        let folder = self.folder.to_str().ok_or("The data folder has an unreadable name.")?;
        self.service.keep_running(HELPER, &[folder])
    }

    fn ask(&mut self, request: Value) {
        if let Err(error) = self.keep_running().and_then(|()| self.service.ask(request)) {
            self.note = error;
        }
    }

    fn files(&self) -> Vec<(String, PathBuf)> {
        self.packs
            .iter()
            .filter_map(|pack| Some((pack.id.clone(), self.folder.join(pack.file.as_ref()?))))
            .collect()
    }

    fn name_of(&self, pack: &str) -> String {
        self.packs
            .iter()
            .find(|known| known.id == pack)
            .map_or_else(|| pack.to_string(), |pack| pack.title.clone())
    }

    fn found(&self, value: &Value) -> Vec<(Spot, String)> {
        let spot = |value: &Value| {
            let file = value["file"].as_str()?;
            let pack = self.packs.iter().find(|pack| pack.file.as_deref() == Some(file))?;
            let path = value["path"].as_str()?.to_string();
            let title = value["title"].as_str().filter(|title| !title.is_empty());
            let title = title.map_or_else(|| path.replace('_', " "), str::to_string);
            let name = value["name"].as_str().unwrap_or_default().to_string();
            Some((Spot { pack: pack.id.clone(), path, title }, name))
        };
        value.as_array().into_iter().flatten().filter_map(spot).collect()
    }

    fn follow_service(&mut self) -> bool {
        let (events, stopped) = self.service.events();
        let changed = !events.is_empty() || stopped;
        for event in events {
            match event["event"].as_str().unwrap_or_default() {
                "packs" => {
                    let list = |name: &str, own: bool| {
                        let values = event[name].as_array().cloned().unwrap_or_default();
                        values.iter().filter_map(|value| Pack::from_value(value, own)).collect::<Vec<_>>()
                    };
                    self.packs = list("packs", false);
                    self.packs.extend(list("own", true));
                    self.known = true;
                    let checked = event["checked"].as_f64().unwrap_or(0.0) as u64;
                    let has_packs = self.packs.iter().any(|pack| pack.file.is_some() && !pack.own);
                    let has_updates = self.packs.iter().any(Pack::outdated);
                    if (checked, has_packs, has_updates) != (self.checked, self.has_packs, self.has_updates) {
                        (self.checked, self.has_packs, self.has_updates) = (checked, has_packs, has_updates);
                        self.keep();
                    }
                    self.busy = self.packs.iter().any(|pack| pack.waiting);
                    if !self.busy {
                        self.progress = None;
                    }
                }
                "found" if event["words"] == self.words.trim() => {
                    if !event["titles"].is_null() {
                        self.titles = self.found(&event["titles"]);
                        self.texts.clear();
                    } else {
                        let mut texts = self.found(&event["texts"]);
                        texts.retain(|(spot, _)| !self.titles.iter().any(|(known, _)| same(known, spot)));
                        self.texts = texts;
                    }
                }
                "found" | "got" => {}
                "progress" => {
                    let part = match (event["done"].as_u64(), event["size"].as_u64()) {
                        (Some(done), Some(size)) => Some((done, size)),
                        _ => None,
                    };
                    self.progress = Some((event["pack"].as_str().unwrap_or_default().to_string(), part));
                }
                "checked" => {
                    self.checking = false;
                    self.note = match event["updates"].as_u64() {
                        Some(0) => "Everything is up to date.".to_string(),
                        _ => String::new(),
                    };
                }
                "metered" => {
                    self.costly = Some(event["request"].clone());
                    self.note = "This would use mobile data. Tap again to go on.".to_string();
                }
                "problem" => {
                    self.checking = false;
                    let pack = event["pack"].as_str().map(|pack| format!("{}: ", self.name_of(pack)));
                    let message = event["message"].as_str().unwrap_or("Something went wrong.");
                    self.note = format!("{}{message}", pack.unwrap_or_default());
                }
                "idle" => {
                    self.busy = false;
                    self.syncing = false;
                    self.progress = None;
                }
                other => log!("mobile-os-shell: Almanac: unknown event {other}"),
            }
        }
        if stopped {
            self.known = false;
            self.busy = false;
            self.syncing = false;
            self.checking = false;
            self.progress = None;
        }
        changed
    }

    // Pages

    fn read(&mut self, job: Job) {
        if self.jobs.is_none() {
            let (sender, jobs) = mpsc::channel();
            let (pages, receiver) = mpsc::channel();
            let started = std::thread::Builder::new()
                .name("almanac-pages".to_string())
                .spawn(move || read_pages(jobs, pages));
            if let Err(error) = started {
                self.note = format!("Pages cannot be read: {error}");
                return;
            }
            self.jobs = Some(sender);
            self.pages = Some(receiver);
        }
        self.note.clear();
        if self.jobs.as_ref().is_some_and(|jobs| jobs.send(job).is_ok()) {
            self.opening = true;
        } else {
            self.jobs = None;
            self.note = "The reader stopped. Try again.".to_string();
        }
    }

    fn open_spot(&mut self, spot: &Spot, fragment: &str, place: (usize, f64)) {
        let (pack, path) = (spot.pack.clone(), spot.path.clone());
        self.read(Job::Open { files: self.files(), pack, path, fragment: fragment.to_string(), place });
    }

    /// Puts a page on screen. The one before it is there for Back.
    fn show_page(&mut self, cx: &mut Cx, ui: &WidgetRef, opened: Opened) {
        let place = with_page(ui, cx, |page, cx| page.place(cx)).unwrap_or_default();
        if self.screen == Screen::Reading {
            if let Some((spot, _)) = self.reading.take().filter(|(spot, _)| !same(spot, &opened.spot)) {
                self.earlier.push(Stop { spot, place });
            }
        }
        self.put(cx, ui, opened);
    }

    fn put(&mut self, cx: &mut Cx, ui: &WidgetRef, opened: Opened) {
        self.recent.retain(|spot| !same(spot, &opened.spot));
        self.recent.insert(0, opened.spot.clone());
        self.recent.truncate(KEPT_RECENT);
        let blocks = opened.content.blocks.clone();
        with_page(ui, cx, |page, cx| page.show(cx, blocks, opened.place));
        self.reading = Some((opened.spot, opened.content));
        self.screen = Screen::Reading;
        self.keep();
    }

    fn tap_link(&mut self, cx: &mut Cx, ui: &WidgetRef, link: &str) {
        let mut parts = link.split(PART);
        let (Some(pack), Some(path), Some(fragment)) = (parts.next(), parts.next(), parts.next()) else {
            return;
        };
        let here = self.reading.as_ref().filter(|(spot, _)| spot.pack == pack && spot.path == path);
        if let Some((spot, content)) = here {
            if let Some(block) = content.anchors.get(fragment).copied() {
                let spot = spot.clone();
                if let Some(place) = with_page(ui, cx, |page, cx| {
                    let place = page.place(cx);
                    page.go_to(cx, (block, 0.0));
                    place
                }) {
                    self.earlier.push(Stop { spot, place });
                }
            }
            return;
        }
        let spot = Spot { pack: pack.to_string(), path: path.to_string(), title: String::new() };
        self.open_spot(&spot, fragment, (0, 0.0));
    }

    // Opening and leaving

    pub fn open(&mut self, cx: &mut Cx, ui: &WidgetRef, data: &Path) {
        if !self.loaded {
            self.load(data);
        }
        self.open = true;
        self.note.clear();
        self.sure = None;
        if let Err(error) = self.keep_running() {
            self.note = error;
        } else if self.known {
            self.ask(json!({"do": "tell"}));
        }
        let size = SIZES[self.size.unwrap_or(USUAL_SIZE)];
        with_page(ui, cx, |page, cx| page.set_size(cx, size));
        self.show(cx, ui, Place::Keep);
    }

    /// The shell shows something else. Downloads go on; without one, the service can end.
    pub fn leave(&mut self) {
        self.open = false;
        self.costly = None;
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Goes back one page. Returns false if there was none to leave.
    pub fn back(&mut self, cx: &mut Cx, ui: &WidgetRef) -> bool {
        self.note.clear();
        self.sure = None;
        self.costly = None;
        match self.screen {
            Screen::Lists => {
                if self.tab != Tab::Search || self.words.is_empty() {
                    return false;
                }
                self.clear_words(cx, ui);
            }
            Screen::Contents => self.screen = Screen::Reading,
            Screen::Pack(_) | Screen::Updates => self.screen = Screen::Lists,
            Screen::Reading => match self.earlier.pop() {
                Some(stop) => {
                    // Gone before it is read again, so that it is not put on the way back.
                    self.reading = None;
                    self.open_spot(&stop.spot, "", stop.place);
                }
                None => self.screen = Screen::Lists,
            },
        }
        self.show(cx, ui, Place::Keep);
        true
    }

    fn clear_words(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        self.words.clear();
        self.titles.clear();
        self.texts.clear();
        ui.text_input(cx, ids!(almanac_words)).set_text(cx, "");
    }

    // Input

    fn is_sure(&self) -> bool {
        self.sure.is_some_and(|since| since.elapsed() < SURE_FOR)
    }

    /// Sends a request that may move much data. The second time, it goes over mobile data too.
    fn ask_for_data(&mut self, mut request: Value) {
        self.note.clear();
        if self.costly.take().is_some_and(|costly| costly == request) {
            request["anyway"] = json!(true);
        }
        self.ask(request);
    }

    fn essentials(&self) -> Vec<&Pack> {
        self.packs.iter().filter(|pack| pack.essential && pack.file.is_none()).collect()
    }

    fn act_on_pack(&mut self, id: &str) {
        let Some(pack) = self.packs.iter().find(|pack| pack.id == id).cloned() else {
            return;
        };
        if pack.waiting {
            self.ask(json!({"do": "pause", "pack": id}));
        } else if pack.file.is_none() || pack.outdated() {
            self.ask_for_data(json!({"do": "get", "packs": [id]}));
        } else if pack.file.is_some() {
            self.read(Job::Front { files: self.files(), pack: id.to_string() });
        }
    }

    pub fn handle_actions(&mut self, cx: &mut Cx, ui: &WidgetRef, actions: &Actions) {
        let clicked = |cx: &mut Cx, id: &[LiveId]| ui.button(cx, id).clicked(actions);
        let mut place = Place::Keep;
        for (id, tab) in [
            (ids!(almanac_tab_search), Tab::Search),
            (ids!(almanac_tab_saved), Tab::Saved),
            (ids!(almanac_tab_packs), Tab::Packs),
        ] {
            if clicked(cx, id) {
                self.tab = tab;
                self.note.clear();
                self.costly = None;
                place = Place::Top;
            }
        }
        if let Some(words) = ui.text_input(cx, ids!(almanac_words)).changed(actions) {
            self.words = words;
            if self.words.trim().is_empty() {
                self.titles.clear();
                self.texts.clear();
            } else {
                self.ask(json!({"do": "search", "words": self.words.trim()}));
            }
            place = Place::Top;
        }
        if clicked(cx, ids!(almanac_clear)) {
            self.clear_words(cx, ui);
            place = Place::Top;
        }
        if clicked(cx, ids!(almanac_back)) {
            self.back(cx, ui);
        }
        if clicked(cx, ids!(almanac_contents)) {
            self.screen = Screen::Contents;
            place = Place::Top;
        }
        if clicked(cx, ids!(almanac_save)) {
            if let Some((spot, _)) = &self.reading {
                let spot = spot.clone();
                if self.is_saved(&spot) {
                    self.saved.retain(|known| !same(known, &spot));
                } else {
                    self.saved.insert(0, spot);
                }
                self.keep();
            }
        }
        for (id, step) in [(ids!(almanac_smaller), -1), (ids!(almanac_larger), 1)] {
            if clicked(cx, id) {
                let size = self.size.unwrap_or(USUAL_SIZE).saturating_add_signed(step).min(SIZES.len() - 1);
                self.size = Some(size);
                with_page(ui, cx, |page, cx| page.set_size(cx, SIZES[size]));
                self.keep();
            }
        }
        if clicked(cx, ids!(almanac_main)) {
            self.press_main();
        }
        if clicked(cx, ids!(almanac_updates)) {
            self.screen = Screen::Updates;
            self.note.clear();
        }
        self.change_plan(|id| clicked(cx, id));
        if clicked(cx, ids!(almanac_delete)) {
            if let Screen::Pack(id) = self.screen.clone() {
                if self.is_sure() {
                    self.sure = None;
                    self.ask(json!({"do": "delete", "pack": id}));
                    self.screen = Screen::Lists;
                } else {
                    self.sure = Some(Instant::now());
                }
            }
        }
        if !actions.is_empty() {
            self.show(cx, ui, place);
        }
    }

    /// Follows the buttons on the page with the plan.
    fn change_plan(&mut self, mut clicked: impl FnMut(&[LiveId]) -> bool) {
        let mut plan = self.plan.clone();
        if clicked(ids!(almanac_automatic)) {
            plan.on = !plan.on;
        }
        if clicked(ids!(almanac_every)) {
            plan.every = match plan.every {
                Every::Day => Every::Week,
                Every::Week => Every::Month,
                Every::Month => Every::Day,
            };
        }
        if clicked(ids!(almanac_weekday)) {
            plan.weekday = (plan.weekday + 1) % 7;
        }
        if clicked(ids!(almanac_fetch)) {
            plan.fetch = match plan.fetch {
                Fetch::AfterCheck => Fetch::AtHour,
                Fetch::AtHour => Fetch::ByHand,
                Fetch::ByHand => Fetch::AfterCheck,
            };
        }
        for (earlier, later, hour) in [
            (ids!(almanac_earlier), ids!(almanac_later), &mut plan.hour),
            (ids!(almanac_fetch_earlier), ids!(almanac_fetch_later), &mut plan.fetch_hour),
        ] {
            if clicked(earlier) {
                *hour = (*hour + 23) % 24;
            }
            if clicked(later) {
                *hour = (*hour + 1) % 24;
            }
        }
        if plan != self.plan {
            plan.changed = local(now());
            self.plan = plan;
            self.tried = None;
            self.keep();
        }
    }

    /// The large button below the lists.
    fn press_main(&mut self) {
        if let Screen::Pack(id) = self.screen.clone() {
            self.act_on_pack(&id);
        } else if self.busy {
            for pack in self.packs.clone().into_iter().filter(|pack| pack.waiting) {
                self.ask(json!({"do": "pause", "pack": pack.id}));
            }
        } else if self.packs.iter().all(|pack| pack.file.is_none()) {
            let packs: Vec<_> = self.essentials().iter().map(|pack| pack.id.clone()).collect();
            self.ask_for_data(json!({"do": "get", "packs": packs}));
        } else if self.packs.iter().any(Pack::outdated) {
            self.ask_for_data(json!({"do": "update"}));
        } else {
            self.note.clear();
            self.checking = true;
            self.ask(json!({"do": "check"}));
        }
    }

    fn tap_row(&mut self, cx: &mut Cx, ui: &WidgetRef, row: usize) {
        match (&self.screen, self.tab) {
            (Screen::Contents, _) => {
                if let Some(block) = self.headings.get(row).copied() {
                    self.screen = Screen::Reading;
                    with_page(ui, cx, |page, cx| page.go_to(cx, (block, 0.0)));
                }
            }
            (Screen::Lists, Tab::Search | Tab::Saved) => match self.goals.get(row).cloned() {
                Some(Goal::Spot(spot)) => {
                    self.earlier.clear();
                    self.open_spot(&spot, "", (0, 0.0));
                }
                Some(Goal::FrontPage(pack)) => {
                    self.earlier.clear();
                    self.read(Job::Front { files: self.files(), pack });
                }
                Some(Goal::AnyPage) => {
                    self.earlier.clear();
                    self.read(Job::Any { files: self.files() });
                }
                None => {}
            },
            (Screen::Lists, Tab::Packs) => {
                if let Some(pack) = self.packs.get(row) {
                    self.screen = Screen::Pack(pack.id.clone());
                    self.note.clear();
                }
            }
            _ => {}
        }
        self.show(cx, ui, Place::Keep);
    }

    /// Follows the finger. Called for every event while Almanac is on screen.
    pub fn handle_event(&mut self, cx: &mut Cx, ui: &WidgetRef, event: &Event) {
        if self.screen == Screen::Reading {
            let link = pointer(event)
                .and_then(|pointer| with_page(ui, cx, |page, cx| page.follow(cx, pointer)).flatten());
            if let Some(link) = link {
                self.tap_link(cx, ui, &link);
                self.show(cx, ui, Place::Keep);
            }
            return;
        }
        let tapped = ui
            .widget(cx, ids!(almanac_list))
            .borrow_mut::<SlateList>()
            .and_then(|mut list| list.take_tap());
        if let Some(row) = tapped {
            self.tap_row(cx, ui, row);
        }
    }

    /// Follows the reader and the service. Returns true if Home's slate has to change.
    pub fn poll(&mut self, cx: &mut Cx, ui: &WidgetRef) -> bool {
        let mut changed = self.follow_service();
        let mut read = false;
        let pages: Vec<_> = self.pages.iter().flat_map(|pages| pages.try_iter()).collect();
        for opened in pages {
            self.opening = false;
            changed = true;
            match opened {
                Ok(opened) if self.open => {
                    self.show_page(cx, ui, opened);
                    read = true;
                }
                Ok(_) => {}
                Err(error) => {
                    self.note = error;
                    if self.screen == Screen::Reading && self.reading.is_none() {
                        self.screen = Screen::Lists;
                    }
                }
            }
        }
        if changed && self.open {
            self.show(cx, ui, Place::Keep);
        }
        read
    }

    /// Runs once a second.
    pub fn tick(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        if self.sure.is_some_and(|since| since.elapsed() >= SURE_FOR) {
            self.sure = None;
            if self.open {
                self.show(cx, ui, Place::Keep);
            }
        }
        if self.open {
            // Restarts a service that has stopped.
            if let Err(error) = self.keep_running() {
                log!("mobile-os-shell: Almanac: {error}");
            }
        } else if !self.busy && !self.syncing && self.known {
            self.service.stop();
            self.known = false;
        }
        if self.busy || self.syncing || !self.has_packs || self.tried.is_some_and(|tried| tried.elapsed() < RETRY) {
            return;
        }
        let (checked, now) = (local(self.checked), local(now()));
        let request = if self.plan.wants_check(checked, now) {
            json!({"do": "sync", "fetch": self.plan.fetch == Fetch::AfterCheck})
        } else if self.has_updates && self.plan.wants_fetch(checked, now) {
            json!({"do": "fetch"})
        } else {
            return;
        };
        self.tried = Some(Instant::now());
        // The service says "idle" when it is done.
        self.syncing = true;
        self.ask(request);
    }

    // Output

    fn is_saved(&self, spot: &Spot) -> bool {
        self.saved.iter().any(|known| same(known, spot))
    }

    fn state_of(&self, pack: &Pack) -> String {
        if let Some((_, part)) = self.progress.as_ref().filter(|(id, _)| *id == pack.id && pack.waiting) {
            return match part {
                Some((done, size)) if *size > 0 => {
                    format!("{}% of {}", done * 100 / size, format_size(*size))
                }
                _ => "Checking…".to_string(),
            };
        }
        if pack.waiting {
            "Waiting…".to_string()
        } else if pack.own {
            format!("{}  ·  Your own file", format_size(pack.installed))
        } else if pack.outdated() {
            format!("{}  ·  {} is available", edition(&pack.version), edition(&pack.offer))
        } else if pack.file.is_some() {
            format!("{}  ·  {}", format_size(pack.installed), edition(&pack.version))
        } else if pack.part > 0 {
            format!("Paused at {} of {}", format_size(pack.part), format_size(pack.size))
        } else {
            format_size(pack.size)
        }
    }

    fn list_rows(&mut self) -> Vec<Row> {
        let mut goals = Vec::new();
        let mut rows = Vec::new();
        let mut add = |goal: Goal, title: String, detail: String, side: &str, style: Style| {
            goals.push(goal);
            rows.push(Row { title, detail, side: side.to_string(), style });
        };
        match self.tab {
            Tab::Packs => {
                return self
                    .packs
                    .iter()
                    .map(|pack| Row {
                        title: pack.title.clone(),
                        detail: self.state_of(pack),
                        side: match () {
                            _ if pack.waiting => "",
                            _ if pack.outdated() => "UPDATE",
                            _ if pack.file.is_some() => "",
                            _ if pack.part > 0 => "RESUME",
                            _ => "GET",
                        }
                        .to_string(),
                        style: if pack.file.is_some() { Style::Marked } else { Style::Plain },
                    })
                    .collect();
            }
            Tab::Saved => {
                for spot in &self.saved {
                    add(Goal::Spot(spot.clone()), spot.title.clone(), self.name_of(&spot.pack), "", Style::Plain);
                }
            }
            Tab::Search if self.words.trim().is_empty() => {
                let installed: Vec<_> = self.packs.iter().filter(|pack| pack.file.is_some()).collect();
                for pack in &installed {
                    let goal = Goal::FrontPage(pack.id.clone());
                    add(goal, pack.title.clone(), "Front page".to_string(), "", Style::Marked);
                }
                if !installed.is_empty() {
                    add(Goal::AnyPage, "Any page".to_string(), "Let chance decide".to_string(), "", Style::Marked);
                }
                for spot in self.recent.iter().filter(|spot| installed.iter().any(|pack| pack.id == spot.pack)) {
                    add(Goal::Spot(spot.clone()), spot.title.clone(), self.name_of(&spot.pack), "", Style::Plain);
                }
            }
            Tab::Search => {
                for (spot, name) in &self.titles {
                    let mut detail = self.name_of(&spot.pack);
                    if !name.is_empty() {
                        detail += &format!("  ·  {name}");
                    }
                    add(Goal::Spot(spot.clone()), spot.title.clone(), detail, "", Style::Plain);
                }
                for (spot, _) in &self.texts {
                    let detail = format!("{}  ·  in the text", self.name_of(&spot.pack));
                    add(Goal::Spot(spot.clone()), spot.title.clone(), detail, "", Style::Plain);
                }
            }
        }
        self.goals = goals;
        rows
    }

    fn contents_rows(&mut self) -> Vec<Row> {
        self.headings.clear();
        let Some((spot, content)) = &self.reading else {
            return Vec::new();
        };
        let mut rows = vec![Row { title: spot.title.clone(), detail: "Beginning".to_string(), ..Row::default() }];
        self.headings.push(0);
        for (place, block) in content.blocks.iter().enumerate() {
            if let Kind::Heading(level) = block.kind {
                self.headings.push(place);
                rows.push(Row {
                    title: format!("{}{}", "\u{2003}".repeat(level as usize - 1), page::plain(&block.html)),
                    ..Row::default()
                });
            }
        }
        rows
    }

    fn show(&mut self, cx: &mut Cx, ui: &WidgetRef, place: Place) {
        let rows = match self.screen {
            Screen::Lists => self.list_rows(),
            Screen::Contents => self.contents_rows(),
            _ => Vec::new(),
        };
        let lists = self.screen == Screen::Lists;
        let reading = self.screen == Screen::Reading;
        let installed = self.packs.iter().any(|pack| pack.file.is_some());
        let searching = lists && self.tab == Tab::Search && installed;
        let pack = match &self.screen {
            Screen::Pack(id) => self.packs.iter().find(|pack| pack.id == *id).cloned(),
            _ => None,
        };
        let empty = lists && rows.is_empty();
        let plan = self.screen == Screen::Updates;
        let main = match (&pack, lists && (self.tab == Tab::Packs || !installed && self.known)) {
            (Some(pack), _) if pack.waiting => "PAUSE".to_string(),
            (Some(pack), _) if pack.outdated() => format!("UPDATE  ·  {}", format_size(pack.size)),
            (Some(pack), _) if pack.file.is_some() => "OPEN".to_string(),
            (Some(pack), _) if pack.part > 0 => "RESUME".to_string(),
            (Some(pack), _) => format!("GET  ·  {}", format_size(pack.size)),
            (None, false) => String::new(),
            (None, true) if self.busy => "PAUSE".to_string(),
            (None, true) if !installed => {
                let size = self.essentials().iter().map(|pack| pack.size).sum();
                format!("GET THE ESSENTIALS  ·  {}", format_size(size))
            }
            (None, true) if self.packs.iter().any(Pack::outdated) => "UPDATE ALL".to_string(),
            (None, true) if self.checking => "CHECKING…".to_string(),
            (None, true) => "CHECK FOR UPDATES".to_string(),
        };
        let back = match (&self.screen, &self.reading, &pack) {
            (Screen::Reading, Some((spot, _)), _) => spot.title.clone(),
            (Screen::Contents, _, _) => "Contents".to_string(),
            (Screen::Pack(_), _, Some(pack)) => pack.title.clone(),
            (Screen::Updates, _, _) => "Updates".to_string(),
            _ => String::new(),
        };
        let mut visible = |id: &[LiveId], on: bool| ui.widget(cx, id).set_visible(cx, on);
        visible(ids!(almanac_header), !reading);
        visible(ids!(almanac_tabs), lists);
        visible(ids!(almanac_back), !lists);
        visible(ids!(almanac_search_box), searching);
        visible(ids!(almanac_clear), !self.words.is_empty());
        visible(ids!(almanac_list), !reading && !plan && pack.is_none() && !empty);
        visible(ids!(almanac_page), reading);
        visible(ids!(almanac_reading_actions), reading);
        visible(ids!(almanac_empty), empty || pack.is_some());
        visible(ids!(almanac_main), !main.is_empty());
        visible(ids!(almanac_delete), pack.as_ref().is_some_and(|pack| pack.file.is_some() || pack.part > 0));
        visible(ids!(almanac_updates), lists && self.tab == Tab::Packs && installed);
        visible(ids!(almanac_plan), plan);
        visible(ids!(almanac_planned), self.plan.on);
        visible(ids!(almanac_weekday), self.plan.every == Every::Week);
        visible(ids!(almanac_fetch_time), self.plan.fetch == Fetch::AtHour);

        if let Some(mut list) = ui.widget(cx, ids!(almanac_list)).borrow_mut::<SlateList>() {
            list.set_rows(cx, rows, place);
        }
        for (id, tab) in [
            (ids!(almanac_tab_search), Tab::Search),
            (ids!(almanac_tab_saved), Tab::Saved),
            (ids!(almanac_tab_packs), Tab::Packs),
        ] {
            choose_tab(cx, ui, id, self.tab == tab);
        }
        let used: u64 = self.packs.iter().map(|pack| pack.installed).sum();
        let used = if used > 0 { format_size(used) } else { String::new() };
        ui.label(cx, ids!(almanac_used)).set_text(cx, &used);
        ui.button(cx, ids!(almanac_back)).set_text(cx, &format!("←  {back}"));
        ui.button(cx, ids!(almanac_main)).set_text(cx, &main);
        show_note(cx, ui, ids!(almanac_note), &self.note);
        let saved = self.reading.as_ref().is_some_and(|(spot, _)| self.is_saved(spot));
        ui.button(cx, ids!(almanac_save)).set_text(cx, if saved { "SAVED" } else { "SAVE" });
        let sure = self.is_sure();
        ui.button(cx, ids!(almanac_delete)).set_text(cx, if sure { "SURE?" } else { "DELETE" });
        ui.button(cx, ids!(almanac_updates)).set_text(cx, &self.plan.name());
        if plan {
            self.show_plan(cx, ui);
        }
        let text = match &pack {
            Some(pack) => self.about(pack),
            None => self.empty_text(installed),
        };
        ui.label(cx, ids!(almanac_empty_text)).set_text(cx, &text);
        ui.widget(cx, ids!(almanac_panel)).redraw(cx);
    }

    fn show_plan(&self, cx: &mut Cx, ui: &WidgetRef) {
        let plan = &self.plan;
        let weekday = makepad_civil_time::weekday_name(plan.weekday).to_uppercase();
        for (id, text) in [
            (ids!(almanac_automatic), format!("AUTOMATIC UPDATES: {}", if plan.on { "ON" } else { "OFF" })),
            (ids!(almanac_every), match plan.every {
                Every::Day => "CHECK EVERY DAY",
                Every::Week => "CHECK EVERY WEEK",
                Every::Month => "CHECK ON THE 1ST OF THE MONTH",
            }.to_string()),
            (ids!(almanac_weekday), format!("ON {weekday}S")),
            (ids!(almanac_fetch), match plan.fetch {
                Fetch::AfterCheck => "DOWNLOAD: RIGHT AFTER THE CHECK",
                Fetch::AtHour => "DOWNLOAD: AT A TIME OF ITS OWN",
                Fetch::ByHand => "DOWNLOAD: ONLY WHEN I TAP UPDATE",
            }.to_string()),
        ] {
            ui.button(cx, id).set_text(cx, &text);
        }
        ui.label(cx, ids!(almanac_hour)).set_text(cx, &hour_name(plan.hour));
        ui.label(cx, ids!(almanac_fetch_hour)).set_text(cx, &hour_name(plan.fetch_hour));
        let checked = if self.checked == 0 { 0 } else { local(self.checked) };
        ui.label(cx, ids!(almanac_plan_text)).set_text(cx, &plan.about(checked, local(now())));
    }

    fn about(&self, pack: &Pack) -> String {
        let mut text = if pack.about.is_empty() {
            "A pack that you put into Almanac's folder. Almanac does not update it.".to_string()
        } else {
            pack.about.clone()
        };
        text += &format!("\n\n{}", self.state_of(pack));
        if pack.outdated() {
            text += "\n\nAn update fetches the whole pack again. The old one stays until the new one is complete.";
        }
        text
    }

    fn empty_text(&self, installed: bool) -> String {
        if !self.known {
            "Looking for packs…".to_string()
        } else if !installed && self.tab != Tab::Packs {
            let essentials: Vec<_> = self
                .essentials()
                .iter()
                .map(|pack| format!("{}\n{}  ·  {}", pack.title, format_size(pack.size), pack.about))
                .collect();
            let progress = self.packs.iter().find(|pack| pack.waiting && self.progress.as_ref().is_some_and(|(id, _)| *id == pack.id));
            let progress = progress.map_or(String::new(), |pack| format!("{}: {}\n\n", pack.title, self.state_of(pack)));
            format!(
                "{progress}Almanac keeps knowledge on the phone, for when there is no connection. It needs \
                 to fetch it once.\n\n{}",
                essentials.join("\n\n")
            )
        } else if self.tab == Tab::Saved {
            "Nothing saved yet. SAVE on a page keeps it here.".to_string()
        } else {
            "Nothing found.".to_string()
        }
    }
}

fn same(one: &Spot, other: &Spot) -> bool {
    one.pack == other.pack && one.path == other.path
}

fn with_page<T>(ui: &WidgetRef, cx: &mut Cx, work: impl FnOnce(&mut AlmanacPage, &mut Cx) -> T) -> Option<T> {
    let widget = ui.widget(cx, ids!(almanac_page));
    let mut page = widget.borrow_mut::<AlmanacPage>()?;
    Some(work(&mut page, cx))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(files: &[(String, PathBuf)], pack: &str, path: &str, fragment: &str) -> Result<Opened, String> {
        let job = Job::Open {
            files: files.to_vec(),
            pack: pack.to_string(),
            path: path.to_string(),
            fragment: fragment.to_string(),
            place: (0, 0.0),
        };
        read_page(&mut HashMap::new(), job)
    }

    #[test]
    fn pages_link_to_each_other_across_packs() {
        let folder = std::env::temp_dir().join(format!("almanac-pages-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let wiki = "<p>See <a href=\"Rome\">Rome</a>, <a href=\"https://en.wikivoyage.org/wiki/Rome\">go</a>
            and <a href=\"https://example.org/\">out</a>.</p><h2 id=\"More\">More</h2><p>x</p>";
        let packs = [
            ("wikipedia", zim::tests::pack(&[("Italy", "", Ok(wiki)), ("Rome", "", Ok("<p>City</p>"))])),
            ("wikivoyage", zim::tests::pack(&[("Rome", "", Ok("<p>Trip</p>"))])),
        ];
        let mut files = Vec::new();
        for (id, data) in packs {
            let path = folder.join(format!("{id}_2026-09.zim"));
            fs::write(&path, data).unwrap();
            files.push((id.to_string(), path));
        }
        let italy = open(&files, "wikipedia", "Italy", "More").unwrap();
        assert_eq!(italy.place, (1, 0.0));
        let links: Vec<_> = italy.content.blocks[0].html.split("<a href=\"").skip(1)
            .map(|link| link.split('"').next().unwrap().replace(PART, "|")).collect();
        assert_eq!(links, ["wikipedia|Rome|", "wikivoyage|Rome|"]);
        assert_eq!(open(&files, "wikivoyage", "Rome", "").unwrap().content.blocks[0].html, "Trip");
        // Without that pack, the link is plain text.
        let alone = open(&files[..1], "wikipedia", "Italy", "").unwrap();
        assert_eq!(alone.content.blocks[0].html.matches("<a ").count(), 1);
        assert!(open(&files, "wikem", "Rome", "").is_err());
        assert!(open(&files, "wikipedia", "Paris", "").is_err());
        fs::remove_dir_all(&folder).unwrap();
    }

    /// Reads every page of a real pack: `ALMANAC_PACK=file.zim cargo test -- --ignored real_pack`.
    #[test]
    #[ignore = "needs a pack"]
    fn a_real_pack_is_readable() {
        let path = PathBuf::from(std::env::var_os("ALMANAC_PACK").expect("ALMANAC_PACK names no file"));
        let mut zim = Zim::open(&path).unwrap();
        println!("title: {:?}", zim.detail("Title").unwrap());
        let (mut pages, mut empty, mut blocks) = (0, 0, 0);
        // A large pack gives a sample of its pages.
        let (start, mut slowest) = (Instant::now(), Duration::ZERO);
        for number in 0..u64::from(u16::MAX) {
            if start.elapsed() > Duration::from_secs(60) {
                break;
            }
            let began = Instant::now();
            let Some(entry) = zim.some_page([number]).unwrap() else { continue };
            let html = zim.content(&entry).unwrap();
            let content = page::read(&String::from_utf8_lossy(&html), &entry.title(), |_| None);
            pages += 1;
            blocks += content.blocks.len();
            empty += usize::from(content.blocks.is_empty());
            slowest = slowest.max(began.elapsed());
        }
        println!("{pages} pages, {empty} without text, {blocks} blocks, the slowest in {slowest:?}");
        assert!(empty * 20 < pages);
    }

    #[test]
    fn saved_pages_survive_and_damage_is_ignored() {
        let data = std::env::temp_dir().join(format!("almanac-saved-{}", std::process::id()));
        let mut almanac = Almanac::default();
        almanac.load(&data);
        let spot = Spot { pack: "wikipedia".into(), path: "Water".into(), title: "Water".into() };
        almanac.saved = vec![spot.clone()];
        almanac.recent = vec![spot.clone()];
        almanac.size = Some(4);
        almanac.plan = Plan { hour: 22, fetch: Fetch::ByHand, ..Plan::default() };
        almanac.has_packs = true;
        almanac.keep();
        let mut again = Almanac::default();
        again.load(&data);
        assert_eq!((again.saved, again.size, again.plan), (vec![spot], Some(4), almanac.plan));
        assert!(again.has_packs && !again.has_updates);
        assert_eq!(again.recent.len(), 1);
        fs::write(data.join("almanac/library.json"), "{\"size\": 99, \"saved\": [1, {}]}").unwrap();
        let mut damaged = Almanac::default();
        damaged.load(&data);
        assert_eq!((damaged.saved.len(), damaged.size), (0, Some(SIZES.len() - 1)));
        fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn packs_say_how_they_are() {
        let pack = |value: Value| Pack::from_value(&value, false).unwrap();
        let mut almanac = Almanac::default();
        let fresh = pack(json!({"id": "a", "size": 273_000_000u64, "version": null, "file": null}));
        assert_eq!(almanac.state_of(&fresh), "273 MB");
        let old = pack(json!({"id": "a", "file": "a.zim", "version": "2026-06", "offer": "2026-09b", "installed": 5}));
        assert!(old.outdated());
        assert_eq!(almanac.state_of(&old), "June 2026  ·  September 2026 is available");
        almanac.progress = Some(("a".to_string(), Some((50, 200))));
        let busy = Pack { waiting: true, ..old };
        assert_eq!(almanac.state_of(&busy), "25% of 1 MB");
        assert_eq!(format_size(1_714_000_000), "1.7 GB");
    }
}
