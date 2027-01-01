//! Tabula Beacon: a web browser that forgets.
//!
//! The shell draws the controls, the lists and the reading page. The web pages themselves are
//! drawn by WebKit in `scripts/beacon-service.py`, into a window that lies on `beacon_surface`.

use crate::almanac::page;
use crate::almanac::view::AlmanacPage;
use crate::list::{pointer, shorten, show_note, Place, Pointer, Row, SlateList, Style};
use crate::keyboard::{Bounds, Target};
use crate::service::Service;
use makepad_widgets::*;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

const HELPER: &str = "beacon-service.py";
/// How long the first tap on a button that needs two counts.
const SURE_FOR: Duration = Duration::from_secs(4);
/// This long after Beacon was left, the pages are closed and what sites stored is deleted.
const FORGET_AFTER: Duration = Duration::from_secs(10 * 60);
const FOCUS_WAIT: Duration = Duration::from_millis(1500);
const ENGINES: [&str; 3] = ["DuckDuckGo", "Startpage", "Mojeek"];
const ZOOMS: [f64; 7] = [0.75, 0.9, 1.0, 1.25, 1.5, 1.75, 2.0];
const USUAL_ZOOM: usize = 3;
/// The text on the reading page is this much larger than Beacon's zoom.
const READING: f64 = 10.4;
const MOST_FOUND: usize = 30;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Screen {
    /// The web page, or without one the saved pages.
    #[default]
    Page,
    /// The address is being typed.
    Typing,
    Reading,
    Pages,
    Site,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Link {
    title: String,
    address: String,
}

/// A page as the service knows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Tab {
    id: u64,
    link: Link,
}

/// What the user has chosen for one site.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Site {
    blocking: bool,
    scripts: bool,
    /// Its cookies and data are not deleted.
    keep: bool,
}

impl Default for Site {
    fn default() -> Self {
        Self { blocking: true, scripts: true, keep: false }
    }
}

impl Site {
    fn from_value(value: &Value) -> Self {
        Self {
            blocking: value["blocking"] != false,
            scripts: value["scripts"] != false,
            keep: value["keep"] == true,
        }
    }

    fn as_value(self) -> Value {
        json!({"blocking": self.blocking, "scripts": self.scripts, "keep": self.keep})
    }
}

/// The page on screen.
#[derive(Clone, Debug, Default, PartialEq)]
struct Shown {
    site: String,
    secure: bool,
    loading: bool,
    progress: f64,
    back: bool,
    forward: bool,
    readable: bool,
    /// Why there is no page, and whether it can be opened without a secure connection.
    error: Option<(String, bool)>,
}

impl Shown {
    fn from_value(value: &Value) -> Option<Self> {
        Some(Self {
            site: value["site"].as_str()?.to_string(),
            secure: value["secure"] == true,
            loading: value["loading"] == true,
            progress: value["progress"].as_f64().unwrap_or(0.0),
            back: value["back"] == true,
            forward: value["forward"] == true,
            readable: value["readable"] == true,
            error: value["error"]["text"]
                .as_str()
                .map(|text| (text.to_string(), !value["error"]["insecure"].is_null())),
        })
    }
}

/// A file that a page wants to save.
#[derive(Clone, Debug, PartialEq)]
enum Download {
    Offered { id: u64, name: String },
    Running { id: u64, name: String, share: f64 },
    Saved { path: PathBuf },
}

pub enum Wish {
    /// Another app has sent a link.
    Show,
    /// A finger swiped in from the edge over a web page, which the shell does not see.
    Back,
    OpenFile { path: PathBuf, kind: &'static str },
    /// A provider's page has sent the user back to Settings. The address holds a secret.
    SignedIn { page: u64, address: String },
}

#[derive(Default)]
pub struct Beacon {
    service: Service,
    door: Option<Receiver<String>>,
    folder: PathBuf,
    open: bool,
    /// Whether the service that runs knows the settings and the pages.
    told: bool,
    left: Option<Instant>,
    screen: Screen,
    tabs: Vec<Tab>,
    current: Option<u64>,
    shown: Option<Shown>,
    /// The next address gets a page of its own.
    fresh: bool,
    /// An address was sent off, and no page has answered yet.
    opening: bool,
    playing: bool,
    /// The filter lists that are in force.
    lists: Vec<String>,
    words: String,
    found: Vec<Link>,
    article: Option<(Link, page::Page)>,
    saved: Vec<Link>,
    sites: BTreeMap<String, Site>,
    engine: usize,
    zoom: Option<usize>,
    download: Option<Download>,
    note: String,
    sure: Option<Instant>,
    /// Counts the fields of web pages that got the cursor. The keyboard follows it.
    fields: u64,
    in_field: bool,
    /// What kind of field it is, and whether it was empty then.
    field: (&'static str, bool),
    bounds: Option<Bounds>,
    /// Since when the address waits for the cursor.
    typing_since: Option<Instant>,
    wishes: Vec<Wish>,
}

fn links(value: &Value) -> Vec<Link> {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
    value
        .as_array()
        .into_iter()
        .flatten()
        .map(|link| Link { title: text(&link["title"]), address: text(&link["address"]) })
        .filter(|link| is_web(&link.address))
        .collect()
}

/// The kinds of fields that the keyboard has keys for. Anything else gets its letters unchanged.
fn known_kind(kind: Option<&str>) -> &'static str {
    ["text", "search", "url", "email", "password", "number", "phone"]
        .into_iter()
        .find(|known| Some(*known) == kind)
        .unwrap_or("plain")
}

fn is_web(address: &str) -> bool {
    address.starts_with("https://") || address.starts_with("http://")
}

fn site_of(address: &str) -> &str {
    let rest = address.split_once("://").map_or(address, |(_, rest)| rest);
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
    host.strip_prefix("www.").unwrap_or(host)
}

impl Link {
    fn name(&self) -> String {
        let name = if self.title.trim().is_empty() { site_of(&self.address) } else { self.title.trim() };
        shorten(name, 120)
    }

    fn row(&self, style: Style, side: &str) -> Row {
        Row {
            title: self.name(),
            detail: shorten(site_of(&self.address), 60),
            side: side.to_string(),
            style,
        }
    }
}

/// The app for a file that was saved, as `native-app-open.py` knows them.
fn kind_of(path: &Path) -> Option<&'static str> {
    let extension = path.extension()?.to_str()?.to_lowercase();
    Some(match extension.as_str() {
        "pdf" => "pdf",
        "txt" | "md" | "csv" => "text",
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "mp4" | "m4v" | "mov" | "webm" | "mkv" | "avi"
        | "3gp" => "vision",
        "mp3" | "ogg" | "oga" | "opus" => "media",
        "ics" => "calendar",
        "zip" | "tar" | "gz" | "tgz" => "archive",
        "doc" | "docx" | "odt" | "rtf" | "xls" | "xlsx" | "ods" | "ppt" | "pptx" | "odp" => "office",
        _ => return None,
    })
}

fn format_size(bytes: u64) -> String {
    match bytes {
        0 => String::new(),
        1..=999_999 => format!("  ·  {} KB", bytes.div_ceil(1000)),
        _ => format!("  ·  {:.1} MB", bytes as f64 / 1e6),
    }
}

/// The address in a request of another app.
fn address_in(request: &Value) -> Result<String, &'static str> {
    let address = request["uri"].as_str().ok_or("The request names no address.")?;
    if !is_web(address) || address.chars().any(|letter| letter.is_whitespace() || letter.is_control()) {
        return Err("Beacon opens web addresses only.");
    }
    Ok(address.to_string())
}

impl Beacon {
    /// Lets other apps open links in Beacon, whether it is on screen or not.
    pub fn listen(&mut self) -> Result<(), String> {
        #[cfg(unix)]
        {
            self.door = Some(crate::door::listen("beacon", address_in)?);
        }
        Ok(())
    }

    /// Text for the Home slate.
    pub fn slate(&self) -> String {
        match self.tabs.len() {
            0 => "BEACON\nPrivate web".to_string(),
            pages => format!("BEACON\n{}", crate::list::count(pages, "page")),
        }
    }

    pub fn load(&mut self, data: &Path) {
        self.folder = data.join("beacon");
        let text = match fs::read_to_string(self.folder.join("beacon.json")) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
            Err(error) => {
                log!("mobile-os-shell: Beacon: {error}");
                return;
            }
        };
        match serde_json::from_str::<Value>(&text) {
            Ok(value) => {
                self.saved = links(&value["saved"]);
                let sites = value["sites"].as_object().into_iter().flatten();
                self.sites = sites.map(|(name, site)| (name.clone(), Site::from_value(site))).collect();
                let engine = value["engine"].as_str().unwrap_or_default();
                self.engine = ENGINES.iter().position(|known| *known == engine).unwrap_or(0);
                self.zoom = value["zoom"].as_u64().map(|zoom| (zoom as usize).min(ZOOMS.len() - 1));
            }
            Err(error) => log!("mobile-os-shell: Beacon: {error}"),
        }
    }

    fn sites_value(&self) -> Value {
        self.sites.iter().map(|(name, site)| (name.clone(), site.as_value())).collect::<serde_json::Map<_, _>>().into()
    }

    fn keep(&mut self) {
        let saved: Vec<_> =
            self.saved.iter().map(|link| json!({"title": link.title, "address": link.address})).collect();
        let value = json!({
            "saved": saved, "sites": self.sites_value(), "engine": ENGINES[self.engine], "zoom": self.zoom,
        });
        let part = self.folder.join("beacon.part");
        let kept = fs::create_dir_all(&self.folder)
            .and_then(|()| fs::write(&part, value.to_string()))
            .and_then(|()| fs::rename(&part, self.folder.join("beacon.json")));
        if let Err(error) = kept {
            self.note = format!("This could not be saved: {error}");
        }
    }

    // The service

    fn zoom(&self) -> f64 {
        ZOOMS[self.zoom.unwrap_or(USUAL_ZOOM)]
    }

    fn settings(&self) -> Value {
        json!({
            "do": "settings", "engine": ENGINES[self.engine], "zoom": self.zoom(), "sites": self.sites_value(),
        })
    }

    /// Starts the service if it does not run, and gives it back the pages that were open.
    fn keep_running(&mut self) -> Result<(), String> {
        let folder = self.folder.to_str().ok_or("The data folder has an unreadable name.")?;
        self.service.keep_running(HELPER, &[folder])?;
        if !self.told {
            self.service.ask(self.settings())?;
            if !self.tabs.is_empty() {
                let pages: Vec<_> = self
                    .tabs
                    .iter()
                    .map(|tab| {
                        json!({
                            "title": tab.link.title, "address": tab.link.address,
                            "current": Some(tab.id) == self.current,
                        })
                    })
                    .collect();
                self.service.ask(json!({"do": "restore", "pages": pages}))?;
            }
            self.told = true;
            self.bounds = None;
        }
        Ok(())
    }

    fn ask(&mut self, request: Value) {
        if let Err(error) = self.keep_running().and_then(|()| self.service.ask(request)) {
            self.note = error;
            self.opening = false;
        }
    }

    fn follow_service(&mut self) -> bool {
        let (events, stopped) = self.service.events();
        let changed = !events.is_empty() || stopped;
        for event in events {
            let text = |name: &str| event[name].as_str().unwrap_or_default().to_string();
            let id = event["id"].as_u64().unwrap_or(0);
            match event["event"].as_str().unwrap_or_default() {
                "state" => {
                    let tabs = event["pages"].as_array().into_iter().flatten();
                    let before = std::mem::take(&mut self.tabs);
                    self.tabs = tabs
                        .map(|tab| Tab {
                            id: tab["id"].as_u64().unwrap_or(0),
                            link: Link {
                                title: tab["title"].as_str().unwrap_or_default().to_string(),
                                address: tab["address"].as_str().unwrap_or_default().to_string(),
                            },
                        })
                        .collect();
                    if self.tabs.is_empty() && self.opening {
                        // It has only started, and will get to the page.
                        self.tabs = before;
                    }
                    self.current = event["current"].as_u64();
                    self.shown = Shown::from_value(&event["page"]);
                    self.opening &= self.shown.is_none();
                    self.playing = event["playing"] == true;
                    self.lists = event["lists"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|name| Some(name.as_str()?.to_string()))
                        .collect();
                    if self.shown.is_none() && matches!(self.screen, Screen::Reading | Screen::Site) {
                        self.screen = Screen::Page;
                    }
                }
                "field" => {
                    self.in_field = event["on"] == true;
                    self.fields += u64::from(self.in_field);
                    self.field = (known_kind(event["kind"].as_str()), event["empty"] == true);
                }
                "article" => {
                    let address = text("address");
                    if self.screen == Screen::Page && self.current == event["page"].as_u64() {
                        let title = text("title");
                        let keep = |link: &str| is_web(link).then(|| link.to_string());
                        let mut article = page::read(&text("html"), "", keep);
                        let mut head = vec![page::Block {
                            kind: page::Kind::Heading(1),
                            marker: String::new(),
                            html: page::escape(&title),
                        }];
                        let author = text("byline");
                        let from = [author.trim(), site_of(&address)];
                        let from: Vec<_> = from.into_iter().filter(|part| !part.is_empty()).collect();
                        head.push(page::Block {
                            kind: page::Kind::Quote,
                            marker: String::new(),
                            html: page::escape(&shorten(&from.join("  ·  "), 160)),
                        });
                        head.append(&mut article.blocks);
                        article.blocks = head;
                        self.article = Some((Link { title, address }, article));
                        self.screen = Screen::Reading;
                    }
                }
                "offer" => {
                    let name = text("name") + &format_size(event["size"].as_u64().unwrap_or(0));
                    if let Some(Download::Offered { id, .. }) = self.download.take() {
                        self.ask(json!({"do": "refuse", "id": id}));
                    }
                    self.download = Some(Download::Offered { id, name });
                }
                "download" => {
                    if let Some(Download::Running { id: known, share, .. }) = &mut self.download {
                        if *known == id {
                            *share = event["share"].as_f64().unwrap_or(0.0);
                        }
                    }
                }
                "saved" => {
                    let ours = matches!(self.download,
                        Some(Download::Running { id: known, .. } | Download::Offered { id: known, .. }) if known == id);
                    if let Some(path) = event["path"].as_str() {
                        self.download = Some(Download::Saved { path: PathBuf::from(path) });
                    } else if ours {
                        self.download = None;
                        self.note = text("problem");
                    }
                }
                "back" => self.wishes.push(Wish::Back),
                "signed_in" => self.wishes.push(Wish::SignedIn { page: event["page"].as_u64().unwrap_or(0), address: text("uri") }),
                "note" => self.note = text("text"),
                "forgotten" => self.note = "Everything is forgotten.".to_string(),
                other => log!("mobile-os-shell: Beacon: unknown event {other}"),
            }
        }
        if stopped {
            self.told = false;
            self.shown = None;
            self.bounds = None;
            self.in_field = false;
            self.playing = false;
            if !matches!(self.download, Some(Download::Saved { .. })) {
                self.download = None;
            }
        }
        changed
    }

    // Opening and leaving

    pub fn open(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        self.open = true;
        self.left = None;
        self.sure = None;
        if let Err(error) = self.keep_running() {
            self.note = error;
        }
        self.show(cx, ui, Place::Keep);
    }

    /// The shell shows something else. The pages stay for a while.
    pub fn leave(&mut self) {
        self.open = false;
        self.left = Some(Instant::now());
        self.in_field = false;
        if self.screen == Screen::Typing {
            self.screen = Screen::Page;
        }
        self.place(None);
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Goes back one step. Returns false if there was none.
    pub fn back(&mut self, cx: &mut Cx, ui: &WidgetRef) -> bool {
        self.note.clear();
        self.sure = None;
        match self.screen {
            Screen::Page => {
                if !self.shown.as_ref().is_some_and(|shown| shown.back) {
                    return false;
                }
                self.ask(json!({"do": "back"}));
            }
            _ => {
                self.article = None;
                self.fresh = false;
                self.screen = Screen::Page;
            }
        }
        cx.set_key_focus(Area::Empty);
        self.show(cx, ui, Place::Keep);
        true
    }

    /// Says something above the page.
    pub fn say(&mut self, note: String) {
        self.note = note;
    }

    pub fn take_wishes(&mut self) -> Vec<Wish> {
        std::mem::take(&mut self.wishes)
    }

    // Input

    /// Which field of a web page has the cursor. The number changes with every field.
    pub fn field(&self) -> Option<Target> {
        let (kind, empty) = self.field;
        // What is written on web pages is not remembered.
        let target = || Target { name: format!("beacon-{}", self.fields), kind, empty, learn: false };
        (self.in_field && self.screen == Screen::Page).then(target)
    }

    fn go(&mut self, words: &str, new: bool) {
        if words.trim().is_empty() {
            return;
        }
        self.opening = true;
        self.article = None;
        self.screen = Screen::Page;
        let new = std::mem::take(&mut self.fresh) || new;
        self.ask(json!({"do": "open", "words": words, "new": new}));
    }

    /// Opens an address on a page of its own.
    pub fn visit(&mut self, address: &str) {
        self.go(address, true);
    }

    pub fn close(&mut self, page: u64) {
        self.ask(json!({"do": "close", "id": page}));
    }

    pub fn use_zone(&mut self, zone: &str) {
        self.service.tell_zone(zone);
    }

    fn is_sure(&self) -> bool {
        self.sure.is_some_and(|since| since.elapsed() < SURE_FOR)
    }

    fn here(&self) -> Option<&Link> {
        let current = self.current?;
        self.tabs.iter().find(|tab| tab.id == current).map(|tab| &tab.link)
    }

    fn is_saved(&self) -> bool {
        self.here().is_some_and(|here| self.saved.iter().any(|link| link.address == here.address))
    }

    fn site(&self) -> Site {
        let name = self.shown.as_ref().map(|shown| shown.site.as_str()).unwrap_or_default();
        self.sites.get(name).copied().unwrap_or_default()
    }

    /// Changes something for the site on screen.
    fn change_site(&mut self, change: impl FnOnce(&mut Site)) {
        let Some(name) = self.shown.as_ref().map(|shown| shown.site.clone()).filter(|name| !name.is_empty())
        else {
            return;
        };
        let mut site = self.site();
        change(&mut site);
        if site == Site::default() {
            self.sites.remove(&name);
        } else {
            self.sites.insert(name, site);
        }
        self.changed_settings();
    }

    fn changed_settings(&mut self) {
        self.keep();
        self.ask(self.settings());
    }

    /// Saved and open pages that fit what is typed. Nothing of it is sent anywhere.
    fn find(&mut self) {
        let words: Vec<_> = self.words.to_lowercase().split_whitespace().map(str::to_string).collect();
        let open = self.tabs.iter().map(|tab| &tab.link);
        let mut found: Vec<Link> = Vec::new();
        for link in self.saved.iter().chain(open) {
            let text = format!("{} {}", link.title, link.address).to_lowercase();
            if words.iter().all(|word| text.contains(word))
                && !found.iter().any(|known| known.address == link.address)
                && is_web(&link.address)
            {
                found.push(link.clone());
            }
        }
        found.truncate(MOST_FOUND);
        self.found = found;
    }

    pub fn handle_actions(&mut self, cx: &mut Cx, ui: &WidgetRef, actions: &Actions) {
        if actions.is_empty() {
            return;
        }
        let clicked = |cx: &mut Cx, id: &[LiveId]| ui.button(cx, id).clicked(actions);
        let mut place = Place::Keep;
        let address = ui.text_input(cx, ids!(beacon_words));
        if let Some(words) = address.changed(actions) {
            self.words = words;
            self.find();
            place = Place::Top;
        }
        if let Some((words, _)) = address.returned(actions) {
            cx.set_key_focus(Area::Empty);
            self.go(&words, false);
        }
        if clicked(cx, ids!(beacon_reload)) {
            if self.screen == Screen::Typing {
                self.words.clear();
                self.find();
                address.set_text(cx, "");
            } else {
                let loading = self.shown.as_ref().is_some_and(|shown| shown.loading);
                self.ask(json!({"do": if loading { "stop" } else { "reload" }}));
            }
        }
        if clicked(cx, ids!(beacon_back)) {
            self.back(cx, ui);
        }
        if clicked(cx, ids!(beacon_forward)) {
            self.ask(json!({"do": "forward"}));
        }
        if clicked(cx, ids!(beacon_read)) {
            self.note.clear();
            if self.screen == Screen::Reading {
                self.article = None;
                self.screen = Screen::Page;
            } else {
                self.ask(json!({"do": "read"}));
            }
        }
        for (id, screen) in [(ids!(beacon_pages), Screen::Pages), (ids!(beacon_menu), Screen::Site)] {
            if clicked(cx, id) {
                self.screen = if self.screen == screen { Screen::Page } else { screen };
                self.article = None;
                self.note.clear();
                place = Place::Top;
            }
        }
        if clicked(cx, ids!(beacon_main)) {
            match (self.screen, self.shown.as_ref().and_then(|shown| shown.error.as_ref())) {
                (Screen::Pages, _) => {
                    // The next page starts with the saved ones and an empty address.
                    self.start_typing(cx, ui, "");
                    self.fresh = true;
                }
                (_, Some(_)) => self.ask(json!({"do": "reload"})),
                _ => {}
            }
        }
        if clicked(cx, ids!(beacon_insecure)) {
            self.ask(json!({"do": "insecure"}));
        }
        if clicked(cx, ids!(beacon_save)) {
            if let Some(here) = self.here().cloned() {
                if self.is_saved() {
                    self.saved.retain(|link| link.address != here.address);
                } else {
                    self.saved.insert(0, here);
                }
                self.keep();
            }
        }
        if clicked(cx, ids!(beacon_blocking)) {
            self.change_site(|site| site.blocking = !site.blocking);
        }
        if clicked(cx, ids!(beacon_scripts)) {
            self.change_site(|site| site.scripts = !site.scripts);
        }
        if clicked(cx, ids!(beacon_keep)) {
            self.change_site(|site| site.keep = !site.keep);
        }
        if clicked(cx, ids!(beacon_engine)) {
            self.engine = (self.engine + 1) % ENGINES.len();
            self.changed_settings();
        }
        for (id, step) in [(ids!(beacon_smaller), -1), (ids!(beacon_larger), 1)] {
            if clicked(cx, id) {
                let zoom = self.zoom.unwrap_or(USUAL_ZOOM).saturating_add_signed(step);
                self.zoom = Some(zoom.min(ZOOMS.len() - 1));
                self.changed_settings();
            }
        }
        if clicked(cx, ids!(beacon_forget)) {
            if self.is_sure() {
                self.sure = None;
                self.tabs.clear();
                self.current = None;
                self.shown = None;
                self.article = None;
                self.screen = Screen::Page;
                self.ask(json!({"do": "forget"}));
            } else {
                self.sure = Some(Instant::now());
            }
        }
        if clicked(cx, ids!(beacon_yes)) {
            self.answer_download(true);
        }
        if clicked(cx, ids!(beacon_no)) {
            self.answer_download(false);
        }
        self.show(cx, ui, place);
    }

    fn answer_download(&mut self, yes: bool) {
        match (self.download.take(), yes) {
            (Some(Download::Offered { id, name }), true) => {
                self.ask(json!({"do": "accept", "id": id}));
                self.download = Some(Download::Running { id, name, share: 0.0 });
            }
            (Some(Download::Offered { id, .. } | Download::Running { id, .. }), _) => {
                self.ask(json!({"do": "refuse", "id": id}));
            }
            (Some(Download::Saved { path }), true) => {
                if let Some(kind) = kind_of(&path) {
                    self.wishes.push(Wish::OpenFile { path, kind });
                }
            }
            _ => {}
        }
    }

    /// The web page has the keys until its window is gone, and takes the cursor from the address
    /// with them. This gives it back.
    pub fn finish_focus(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let Some(since) = self.typing_since else {
            return;
        };
        if self.screen != Screen::Typing || since.elapsed() > FOCUS_WAIT {
            self.typing_since = None;
        } else if !ui.widget(cx, ids!(beacon_words)).key_focus(cx) {
            ui.text_input(cx, ids!(beacon_words)).take_key_focus(cx);
        }
    }

    fn start_typing(&mut self, cx: &mut Cx, ui: &WidgetRef, words: &str) {
        self.screen = Screen::Typing;
        self.typing_since = Some(Instant::now());
        self.in_field = false;
        self.words.clear();
        self.find();
        self.note.clear();
        let address = ui.text_input(cx, ids!(beacon_words));
        address.set_text(cx, words);
        address.take_key_focus(cx);
        if let Some(mut address) = address.borrow_mut() {
            address.select_all(cx);
        }
        self.show(cx, ui, Place::Top);
    }

    fn tap_row(&mut self, cx: &mut Cx, ui: &WidgetRef, row: usize) {
        match self.screen {
            Screen::Pages => {
                if let Some(id) = self.tabs.get(row).map(|tab| tab.id) {
                    self.screen = Screen::Page;
                    self.ask(json!({"do": "select", "id": id}));
                }
            }
            Screen::Typing => {
                if let Some(link) = self.found.get(row).cloned() {
                    cx.set_key_focus(Area::Empty);
                    self.go(&link.address, false);
                }
            }
            Screen::Page if self.shown.is_none() => {
                if let Some(link) = self.saved.get(row).cloned() {
                    self.go(&link.address, false);
                }
            }
            _ => {}
        }
        self.show(cx, ui, Place::Keep);
    }

    /// Follows the finger. Called for every event while Beacon is on screen.
    pub fn handle_event(&mut self, cx: &mut Cx, ui: &WidgetRef, event: &Event) {
        let Some(pointer) = pointer(event) else {
            return;
        };
        if let Pointer::Down(at) = pointer {
            let on_address = ui.widget(cx, ids!(beacon_words)).point_hits_area(cx, at);
            if on_address && self.screen != Screen::Typing {
                let address = match self.screen {
                    Screen::Pages => String::new(),
                    _ => self.here().map(|here| here.address.clone()).unwrap_or_default(),
                };
                self.start_typing(cx, ui, &address);
                return;
            }
            if self.in_field {
                // Keys go to the shell again, not into the page.
                self.in_field = false;
                self.ask(json!({"do": "keys"}));
            }
        }
        if self.screen == Screen::Reading {
            let link = with_page(ui, cx, |page, cx| page.follow(cx, pointer)).flatten();
            if let Some(link) = link {
                self.go(&link, false);
                self.show(cx, ui, Place::Keep);
            }
            return;
        }
        let tapped = ui
            .widget(cx, ids!(beacon_list))
            .borrow_mut::<SlateList>()
            .and_then(|mut list| list.take_tap());
        if let Some(row) = tapped {
            // The end of a row in the list of pages closes it.
            let list = ui.widget(cx, ids!(beacon_list)).area().rect(cx);
            let at_end = matches!(pointer, Pointer::Up(at) if at.x > list.pos.x + list.size.x - 72.0);
            if self.screen == Screen::Pages && at_end {
                if let Some(id) = self.tabs.get(row).map(|tab| tab.id) {
                    self.ask(json!({"do": "close", "id": id}));
                    self.tabs.remove(row);
                }
                self.show(cx, ui, Place::Keep);
            } else {
                self.tap_row(cx, ui, row);
            }
        }
    }

    /// Follows the service and other apps. Returns true if Home's slate has to change.
    pub fn poll(&mut self, cx: &mut Cx, ui: &WidgetRef) -> bool {
        let before = self.tabs.len();
        let reading = self.screen == Screen::Reading;
        let changed = self.follow_service();
        if self.screen == Screen::Reading && !reading {
            if let Some((_, article)) = &self.article {
                let blocks = article.blocks.clone();
                with_page(ui, cx, |page, cx| page.show(cx, blocks, (0, 0.0)));
            }
        }
        let asked: Vec<_> = self.door.iter().flat_map(|door| door.try_iter()).collect();
        for address in asked {
            self.go(&address, true);
            self.wishes.push(Wish::Show);
        }
        if changed && self.open {
            self.show(cx, ui, Place::Keep);
        }
        self.tabs.len() != before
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
            // Starts a service again that has stopped.
            if let Err(error) = self.keep_running() {
                log!("mobile-os-shell: Beacon: {error}");
            }
        } else if self.told && !self.playing && !matches!(self.download, Some(Download::Running { .. })) {
            let left = *self.left.get_or_insert_with(Instant::now);
            if left.elapsed() >= FORGET_AFTER {
                self.service.stop();
                self.told = false;
                self.shown = None;
                self.download = None;
                self.tabs.clear();
                self.current = None;
                self.article = None;
                self.screen = Screen::Page;
                ui.button(cx, ids!(slate_beacon)).set_text(cx, &self.slate());
            }
        } else {
            self.left = None;
        }
    }

    // Output

    fn shows_web(&self) -> bool {
        self.screen == Screen::Page && self.shown.as_ref().is_some_and(|shown| shown.error.is_none())
    }

    /// Tells the service where the page belongs, in the pixels of the shell's window.
    fn place(&mut self, bounds: Option<Bounds>) {
        if bounds == self.bounds || !self.told {
            return;
        }
        let request = match bounds {
            Some((x, y, width, height)) => json!({"do": "place", "bounds": [x, y, width, height]}),
            None => json!({"do": "place"}),
        };
        match self.service.ask(request) {
            Ok(()) => self.bounds = bounds,
            Err(error) => log!("mobile-os-shell: Beacon: {error}"),
        }
    }

    /// Keeps the page on its place while Beacon is on screen. `surface` is that place.
    pub fn follow_surface(&mut self, surface: Bounds) {
        let drawn = surface.2 > 0 && surface.3 > 0;
        self.place((self.shows_web() && drawn).then_some(surface));
    }

    fn rows(&self) -> Vec<Row> {
        let plain = |links: &[Link]| links.iter().map(|link| link.row(Style::Plain, "")).collect();
        match self.screen {
            Screen::Pages => self
                .tabs
                .iter()
                .map(|tab| {
                    let style = if Some(tab.id) == self.current { Style::Marked } else { Style::Plain };
                    tab.link.row(style, "CLOSE")
                })
                .collect(),
            Screen::Typing => plain(&self.found),
            Screen::Page if self.shown.is_none() && !self.opening => plain(&self.saved),
            _ => Vec::new(),
        }
    }

    fn show(&mut self, cx: &mut Cx, ui: &WidgetRef, place: Place) {
        let rows = self.rows();
        let error = self.shown.as_ref().and_then(|shown| shown.error.clone());
        let error = error.filter(|_| self.screen == Screen::Page);
        let site = self.site();
        let on_site = self.screen == Screen::Site;
        let typing = self.screen == Screen::Typing;
        let reading = self.screen == Screen::Reading;
        let has_page = self.shown.is_some();
        let text = if let Some((error, _)) = &error {
            error.clone()
        } else if !rows.is_empty() || self.shows_web() || on_site || reading {
            String::new()
        } else if self.opening {
            "Opening…".to_string()
        } else {
            match self.screen {
                Screen::Pages => "No page is open.".to_string(),
                Screen::Typing if !self.words.trim().is_empty() => {
                    format!("Enter opens the address, or searches with {}.", ENGINES[self.engine])
                }
                _ => "Type an address or words to search for.\n\nBeacon blocks advertisements and trackers. \
                      It keeps no history, and deletes what sites have stored soon after you leave it."
                    .to_string(),
            }
        };
        let main = match (&error, self.screen) {
            (Some(_), _) => "TRY AGAIN",
            (None, Screen::Pages) => "NEW PAGE",
            _ => "",
        };
        let (offer, yes, no) = match &self.download {
            Some(Download::Offered { name, .. }) => (format!("Save {name}?"), "SAVE", "NO"),
            Some(Download::Running { name, share, .. }) => {
                (format!("{:.0}% of {name}", share * 100.0), "", "STOP")
            }
            Some(Download::Saved { path }) => (
                format!("{} is in Downloads.", path.file_name().unwrap_or_default().to_string_lossy()),
                if kind_of(path).is_some() { "OPEN" } else { "" },
                "OK",
            ),
            None => (String::new(), "", ""),
        };
        let mut visible = |id: &[LiveId], on: bool| ui.widget(cx, id).set_visible(cx, on);
        let plain = self.shown.as_ref().is_some_and(|shown| !shown.secure);
        visible(ids!(beacon_plain), plain && error.is_none() && !typing && self.screen != Screen::Pages);
        visible(ids!(beacon_reload), self.screen == Screen::Page && has_page || typing && !self.words.is_empty());
        visible(ids!(beacon_offer), !offer.is_empty());
        visible(ids!(beacon_yes), !yes.is_empty());
        visible(ids!(beacon_surface), self.shows_web());
        visible(ids!(beacon_list), !rows.is_empty());
        visible(ids!(beacon_reader), reading);
        visible(ids!(beacon_empty), !text.is_empty());
        visible(ids!(beacon_site), on_site);
        visible(ids!(beacon_of_site), on_site && has_page);
        visible(ids!(beacon_insecure), error.as_ref().is_some_and(|(_, insecure)| *insecure));
        visible(ids!(beacon_main), !main.is_empty());

        if let Some(mut list) = ui.widget(cx, ids!(beacon_list)).borrow_mut::<SlateList>() {
            list.set_rows(cx, rows, place);
        }
        show_note(cx, ui, ids!(beacon_note), &self.note);
        ui.label(cx, ids!(beacon_offer_text)).set_text(cx, &offer);
        ui.label(cx, ids!(beacon_empty_text)).set_text(cx, &text);
        let mut button = |id: &[LiveId], text: &str| ui.button(cx, id).set_text(cx, text);
        let on = |on: bool| if on { "ON" } else { "OFF" };
        let loading = self.shown.as_ref().is_some_and(|shown| shown.loading);
        button(ids!(beacon_reload), if typing { "CLEAR" } else if loading { "STOP" } else { "RELOAD" });
        button(ids!(beacon_yes), yes);
        button(ids!(beacon_no), no);
        button(ids!(beacon_main), main);
        button(ids!(beacon_read), if reading { "WEB" } else { "READ" });
        button(ids!(beacon_pages), &format!("PAGES {}", self.tabs.len().max(usize::from(has_page))));
        button(ids!(beacon_save), if self.is_saved() { "SAVED" } else { "SAVE THIS PAGE" });
        button(ids!(beacon_blocking), &format!("BLOCK ADS AND TRACKERS: {}", on(site.blocking)));
        button(ids!(beacon_scripts), &format!("SCRIPTS: {}", on(site.scripts)));
        button(ids!(beacon_keep), &format!("STAY SIGNED IN: {}", on(site.keep)));
        button(ids!(beacon_engine), &format!("SEARCH WITH: {}", ENGINES[self.engine].to_uppercase()));
        button(ids!(beacon_forget), if self.is_sure() { "SURE?" } else { "FORGET EVERYTHING NOW" });
        ui.label(cx, ids!(beacon_zoom)).set_text(cx, &format!("{:.0}%", self.zoom() * 100.0));
        let name = self.shown.as_ref().map(|shown| shown.site.clone()).unwrap_or_default();
        ui.label(cx, ids!(beacon_site_name)).set_text(cx, &name);
        let lists = match self.lists.iter().any(|list| list == "basics") || self.lists.is_empty() {
            true => "The filter lists are not here yet. Until then the best known trackers are blocked.",
            false => "Blocks with EasyList and EasyPrivacy, by the EasyList authors (easylist.to).",
        };
        ui.label(cx, ids!(beacon_lists)).set_text(cx, lists);

        // What can be done is bright.
        let ink = |on: bool| if on { vec4(0.925, 0.918, 0.894, 1.0) } else { vec4(0.36, 0.38, 0.43, 1.0) };
        let state = self.shown.clone().unwrap_or_default();
        for (id, on) in [
            (ids!(beacon_back), state.back || self.screen != Screen::Page),
            (ids!(beacon_forward), state.forward && self.screen == Screen::Page),
            (ids!(beacon_read), reading || state.readable && self.screen == Screen::Page),
        ] {
            let mut button = ui.widget(cx, id);
            let ink = ink(on);
            script_apply_eval!(cx, button, {draw_text.color: #(ink), draw_text.color_hover: #(ink)});
        }
        let progress = if state.loading { state.progress.max(0.05) as f32 } else { 0.0 };
        ui.view(cx, ids!(beacon_progress)).set_uniform(cx, live_id!(progress), &[progress]);
        if !typing {
            let address = ui.text_input(cx, ids!(beacon_words));
            let text = match self.screen {
                Screen::Pages => String::new(),
                _ => name,
            };
            if address.text() != text {
                address.set_text(cx, &text);
            }
        }
        let size = (self.zoom() * READING) as f32;
        with_page(ui, cx, |page, cx| page.set_size(cx, size));
        ui.widget(cx, ids!(beacon_panel)).redraw(cx);
    }
}

fn with_page<T>(ui: &WidgetRef, cx: &mut Cx, work: impl FnOnce(&mut AlmanacPage, &mut Cx) -> T) -> Option<T> {
    let widget = ui.widget(cx, ids!(beacon_reader));
    let mut page = widget.borrow_mut::<AlmanacPage>()?;
    Some(work(&mut page, cx))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sites_are_named_by_their_host() {
        for (address, site) in [
            ("https://www.example.org/a?b#c", "example.org"),
            ("http://localhost:8080/", "localhost:8080"),
            // What stands before the @ is not where the page comes from.
            ("https://bank.com@evil.test/", "evil.test"),
            ("https://example.org?x@y", "example.org"),
        ] {
            assert_eq!(site_of(address), site, "{address}");
        }
    }

    #[test]
    fn only_web_addresses_are_taken_from_other_apps() {
        assert_eq!(address_in(&json!({"uri": "https://a.test/b"})), Ok("https://a.test/b".to_string()));
        for bad in ["javascript:alert(1)", "file:///etc/passwd", "https://a b", "https://a\nb", ""] {
            assert!(address_in(&json!({"uri": bad})).is_err(), "{bad}");
        }
        assert!(address_in(&json!({})).is_err());
    }

    #[test]
    fn choices_survive_and_damage_is_ignored() {
        let data = std::env::temp_dir().join(format!("beacon-{}", std::process::id()));
        let mut beacon = Beacon::default();
        beacon.load(&data);
        beacon.saved = vec![Link { title: "A".into(), address: "https://a.test/".into() }];
        beacon.sites.insert("a.test".into(), Site { scripts: false, keep: true, ..Site::default() });
        beacon.engine = 2;
        beacon.zoom = Some(0);
        beacon.keep();
        let mut again = Beacon::default();
        again.load(&data);
        assert_eq!((again.saved, again.sites), (beacon.saved, beacon.sites));
        assert_eq!((again.engine, again.zoom), (2, Some(0)));
        fs::write(data.join("beacon/beacon.json"),
            "{\"zoom\": 99, \"engine\": \"X\", \"sites\": 3, \"saved\": [1, {\"address\": \"javascript:x\"}]}").unwrap();
        let mut damaged = Beacon::default();
        damaged.load(&data);
        assert_eq!((damaged.saved.len(), damaged.engine, damaged.zoom), (0, 0, Some(ZOOMS.len() - 1)));
        fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn the_address_finds_saved_and_open_pages_once() {
        let link = |title: &str, address: &str| Link { title: title.into(), address: address.into() };
        let mut beacon = Beacon {
            saved: vec![link("Harbour News", "https://harbour.test/")],
            tabs: vec![
                Tab { id: 1, link: link("Harbour News", "https://harbour.test/") },
                Tab { id: 2, link: link("Tides", "https://harbour.test/tides") },
            ],
            ..Beacon::default()
        };
        beacon.find();
        assert_eq!(beacon.found.len(), 2);
        beacon.words = "TIDE harb".into();
        beacon.find();
        assert_eq!(beacon.found, [link("Tides", "https://harbour.test/tides")]);
    }

    #[test]
    fn files_open_in_the_same_apps_as_from_elsewhere() {
        let opener = include_str!("../../scripts/native-app-open.py");
        for (name, kind) in [("a.PDF", "pdf"), ("b.jpg", "vision"), ("c.zip", "archive"), ("e.ics", "calendar"), ("d.odt", "office")] {
            assert_eq!(kind_of(Path::new(name)), Some(kind));
            assert!(opener.contains(&format!("\"{kind}\": \".")), "{kind}");
        }
        assert_eq!(kind_of(Path::new("run.sh")), None);
    }
}
