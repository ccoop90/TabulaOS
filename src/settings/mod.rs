//! Tabula Settings. `pages.rs` says what each page shows, and `scripts/settings-service.py` reads and
//! changes the phone while Settings is on screen. Home's slate has a helper of its own that always runs.

mod pages;

use crate::list::{pointer, scrub, shorten, show_note, Place, Pointer, Scrub, SlateList};
use crate::power::PowerAction;
use crate::service::Service;
use makepad_widgets::*;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

const HELPER: &str = "settings-service.py";
const RADIOS: &str = "hardware-settings.py";
/// How long the first tap on a button that needs two counts.
const SURE_FOR: Duration = Duration::from_secs(4);
/// The zones are looked for when nothing was typed for this long.
const PAUSE: Duration = Duration::from_millis(300);
/// How often a finger on a slider is followed.
const FOLLOW: Duration = Duration::from_millis(100);
/// A sign-in on a provider's own page may take this long. The helper waits for it even after Settings was left.
const SIGNING_IN: Duration = Duration::from_secs(30 * 60);
/// After a slider was let go, what the phone says may still be older.
const SETTLE: Duration = Duration::from_millis(1500);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Page {
    Main,
    Wifi,
    Network(String),
    Hidden,
    Bluetooth,
    Device(String),
    Mobile,
    AccessPoint,
    Sound,
    Display,
    Battery,
    Accounts,
    Account(String),
    AddAccount,
    /// Signed in to on its own page. With the account that needs it again, or nothing for a new one.
    Google(String),
    AccountPassword(String),
    Microsoft,
    Email,
    Nextcloud,
    Dav,
    Clock,
    Zones,
    Storage,
    About,
    Power,
}

impl Page {
    /// The name that the helper has for it. It reads only what the page on screen shows.
    fn name(&self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Wifi | Self::Network(_) | Self::Hidden => "wifi",
            Self::Bluetooth | Self::Device(_) => "bluetooth",
            Self::Mobile | Self::AccessPoint => "mobile",
            Self::Sound => "sound",
            Self::Display => "display",
            Self::Battery => "battery",
            Self::Accounts | Self::Account(_) | Self::AddAccount | Self::Google(_) | Self::AccountPassword(_) | Self::Microsoft | Self::Email | Self::Nextcloud | Self::Dav => "accounts",
            Self::Storage => "storage",
            Self::About => "about",
            Self::Clock | Self::Zones | Self::Power => "",
        }
    }
}

/// What a row or a button does.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    Go(Page),
    Back,
    Ask(Value),
    /// The same, with a second tap.
    Sure(Value),
    Join(String),
    JoinHidden,
    Retype,
    AccessPoint,
    AddEmail,
    /// A server that keeps calendars and contacts: what the helper calls it.
    AddServer(&'static str),
    AccountPassword(String),
    GiveUp,
    Zone(String),
    Answer(bool),
    Percentage,
    Power(PowerAction),
    PowerNow,
    Files,
}

/// The fields that a page can have. Each has its own kind of keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Plain,
    Address,
    Name,
    Server,
    Other,
    Secret,
    Words,
}

/// Each field, and the view that hides it.
const FIELDS: [(Field, &[LiveId], &[LiveId]); 7] = [
    (Field::Address, ids!(settings_address), ids!(settings_address_place)),
    (Field::Server, ids!(settings_server), ids!(settings_server_place)),
    (Field::Other, ids!(settings_other), ids!(settings_other_place)),
    (Field::Plain, ids!(settings_plain), ids!(settings_plain_place)),
    (Field::Secret, ids!(settings_secret), ids!(settings_secret_place)),
    (Field::Name, ids!(settings_name), ids!(settings_name_place)),
    (Field::Words, ids!(settings_words), ids!(settings_words_place)),
];

/// What only the rest of the shell can do.
#[derive(Debug, PartialEq)]
pub enum Wish {
    /// Whether the battery's percentage is shown.
    Percentage(bool),
    Power(PowerAction),
    /// Another time zone, for everything that tells the time.
    Zone(String),
    /// The page on which a provider is signed in to.
    Visit(String),
    Files,
}

/// A sign-in that goes on in the browser.
struct SignIn {
    since: Instant,
    /// How the address begins that leads back, and what it has to hold.
    back: String,
    state: String,
}

pub struct Settings {
    /// A field that waits for the cursor, as its page was opened to write into it.
    wants_keyboard: Option<&'static [LiveId]>,
    service: Service,
    radios: Service,
    open: bool,
    /// Back leads from the first one out of Settings.
    steps: Vec<Page>,
    parts: BTreeMap<String, Value>,
    zones: Vec<Value>,
    zone: String,
    now: String,
    /// What was asked and has no answer yet.
    waiting: Vec<String>,
    note: String,
    /// What another Bluetooth device asks.
    question: Option<Value>,
    /// A network's password is typed again.
    retype: bool,
    /// Nobody knows the servers of the email address.
    servers: bool,
    signing: Option<SignIn>,
    power: Option<PowerAction>,
    pub percentage: bool,
    sure: Option<Instant>,
    typed: Option<Instant>,
    words: String,
    /// The slider under the finger, and where it is.
    held: Option<(usize, f64)>,
    told: Option<Instant>,
    /// Where a slider was let go.
    left: Option<(&'static str, f64, Instant)>,
    acts: Vec<Option<Act>>,
    sliders: Vec<&'static str>,
    primary: Option<Act>,
    second: Option<Act>,
    wishes: Vec<Wish>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            service: Service::default(),
            radios: Service::default(),
            open: false,
            steps: vec![Page::Main],
            parts: BTreeMap::new(),
            zones: Vec::new(),
            zone: String::new(),
            now: String::new(),
            waiting: Vec::new(),
            note: String::new(),
            question: None,
            retype: false,
            servers: false,
            signing: None,
            wants_keyboard: None,
            power: None,
            percentage: false,
            sure: None,
            typed: None,
            words: String::new(),
            held: None,
            told: None,
            left: None,
            acts: Vec::new(),
            sliders: Vec::new(),
            primary: None,
            second: None,
            wishes: Vec::new(),
        }
    }
}

/// Has this program, and every helper that it starts from now on, tell the time of this zone.
pub fn use_zone(zone: &str) {
    extern "C" {
        fn tzset();
    }
    std::env::set_var("TZ", zone);
    // SAFETY: it only reads the variable, and the C library has a lock around what it changes.
    unsafe { tzset() }
}

/// The time zone that this start of the shell uses.
fn zone_now() -> String {
    let set = std::env::var("TZ").ok().filter(|zone| zone.contains('/')).map(|zone| zone.trim_start_matches(':').to_string());
    set.or_else(|| {
        let link = std::fs::read_link("/etc/localtime").ok()?;
        Some(link.to_str()?.split_once("zoneinfo/")?.1.to_string())
    })
    .unwrap_or_else(|| "UTC".to_string())
}

impl Settings {
    /// Keeps following Wi-Fi, the mobile network, Bluetooth and the others for Home.
    pub fn watch_radios(&mut self) -> Result<(), String> {
        self.radios.keep_running(RADIOS, &["watch"])
    }

    /// The state of each radio, if it is news. It is null when nothing follows them any more.
    pub fn radios(&mut self) -> Option<Value> {
        let (mut events, stopped) = self.radios.events();
        if stopped {
            events.push(Value::Null);
        }
        events.pop()
    }

    pub fn load(&mut self, folder: &Path) {
        let kept = std::fs::read_to_string(folder.join("time-zone")).ok();
        self.zone = kept.map(|zone| zone.trim().to_string()).filter(|zone| !zone.is_empty()).unwrap_or_else(zone_now);
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn take_wishes(&mut self) -> Vec<Wish> {
        std::mem::take(&mut self.wishes)
    }

    pub fn say(&mut self, note: String) {
        self.note = note;
    }

    /// From elsewhere it begins at the beginning, or on a page of which Back leads out again.
    pub fn start(&mut self, page: Option<Page>) {
        self.steps = vec![page.unwrap_or(Page::Main)];
        self.turn_page();
        self.tell_page();
    }

    /// The field of a page that was opened to write into. It gets the cursor and the keyboard by itself.
    pub fn take_wants_keyboard(&mut self) -> Option<&'static [LiveId]> {
        self.wants_keyboard.take()
    }

    pub fn open(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        self.open = true;
        if self.service.is_running() {
            // It has waited for the browser.
            self.tell_page();
        }
        self.wake();
        self.show(cx, ui, Place::Keep);
    }

    pub fn leave(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        self.open = false;
        self.turn_page();
        self.empty_fields(cx, ui);
        if self.question.take().is_some() {
            let _ = self.service.ask(json!({"do": "answer", "yes": false}));
        }
        self.waiting.clear();
        // What it knows is old by the next time.
        self.parts.clear();
        if self.signing.is_some() {
            let _ = self.service.ask(json!({"do": "page", "name": ""}));
        } else {
            self.service.stop();
        }
    }

    /// The browser has come to an address that leads back from a sign-in. Returns whether it is the one that was begun here.
    pub fn signed_in(&mut self, address: &str) -> bool {
        let ours = |signing: &SignIn| address.starts_with(&signing.back) && address.contains(&format!("state={}", signing.state));
        if !self.signing.as_ref().is_some_and(ours) {
            return false;
        }
        self.ask(json!({"do": "account-back", "uri": address}));
        true
    }

    /// Nobody finds a password on a page that was left.
    fn empty_fields(&self, cx: &mut Cx, ui: &WidgetRef) {
        for (_, id, _) in FIELDS {
            ui.text_input(cx, id).set_text(cx, "");
        }
    }

    fn page(&self) -> &Page {
        self.steps.last().expect("The first page is never closed.")
    }

    fn turn_page(&mut self) {
        self.note.clear();
        self.retype = false;
        self.servers = false;
        self.power = None;
        self.sure = None;
        self.typed = None;
        self.words.clear();
        self.held = None;
        self.left = None;
    }

    /// Starts the helper if it does not run, and tells it which page is on screen.
    fn wake(&mut self) {
        let fresh = !self.service.is_running();
        if let Err(error) = self.service.keep_running(HELPER, &[]) {
            log!("mobile-os-shell: Settings: {error}");
            self.note = "The phone's settings cannot be read right now.".to_string();
        }
        if fresh && self.service.is_running() {
            self.tell_page();
        }
    }

    fn tell_page(&mut self) {
        let page = self.page().clone();
        let _ = self.service.ask(json!({"do": "page", "name": page.name()}));
        if page == Page::Zones {
            self.look_for_zones();
        }
    }

    fn look_for_zones(&mut self) {
        let words = self.words.clone();
        let _ = self.service.ask(json!({"do": "zones", "words": words}));
    }

    fn go(&mut self, cx: &mut Cx, ui: &WidgetRef, page: Page) {
        self.turn_page();
        self.empty_fields(cx, ui);
        if page == Page::AccessPoint {
            let apn = self.parts.get("mobile").and_then(|mobile| mobile["apn"].as_str()).unwrap_or_default().to_string();
            ui.text_input(cx, ids!(settings_plain)).set_text(cx, &apn);
        }
        self.steps.push(page);
        self.tell_page();
        self.show(cx, ui, Place::Top);
        // Cities are chosen from a list, which the keyboard would cover.
        let first = self.layout().fields.first().map(|(field, _)| *field).filter(|field| *field != Field::Words);
        let first = FIELDS.iter().find(|(field, ..)| Some(*field) == first).map(|(_, id, _)| *id);
        self.wants_keyboard = first.filter(|id| ui.text_input(cx, id).text().is_empty());
    }

    /// Goes back one page. Returns false if there was none to leave.
    pub fn back(&mut self, cx: &mut Cx, ui: &WidgetRef) -> bool {
        cx.set_key_focus(Area::Empty);
        if self.question.is_some() {
            self.answer(cx, ui, false);
            return true;
        }
        if self.power.take().is_some() {
            self.show(cx, ui, Place::Keep);
            return true;
        }
        if self.steps.len() < 2 {
            return false;
        }
        self.steps.pop();
        self.turn_page();
        self.empty_fields(cx, ui);
        self.tell_page();
        self.show(cx, ui, Place::Top);
        true
    }

    fn answer(&mut self, cx: &mut Cx, ui: &WidgetRef, yes: bool) {
        self.question = None;
        let code = ui.text_input(cx, ids!(settings_plain)).text();
        self.empty_fields(cx, ui);
        let _ = self.service.ask(json!({"do": "answer", "yes": yes, "code": code}));
        self.show(cx, ui, Place::Keep);
    }

    fn ask(&mut self, request: Value) {
        let what = request["do"].as_str().unwrap_or_default().to_string();
        if self.waiting.contains(&what) {
            return;
        }
        match self.service.ask(request) {
            Ok(()) => {
                self.note.clear();
                self.waiting.push(what);
            }
            Err(error) => self.note = error,
        }
    }

    fn act(&mut self, cx: &mut Cx, ui: &WidgetRef, act: Act) {
        let text = |cx: &mut Cx, id: &[LiveId]| ui.text_input(cx, id).text();
        match act {
            Act::Go(page) => return self.go(cx, ui, page),
            Act::Back => {
                self.back(cx, ui);
                return;
            }
            Act::Ask(request) => self.ask(request),
            Act::Sure(request) => {
                if self.sure.take().is_some_and(|since| since.elapsed() <= SURE_FOR) {
                    self.ask(request);
                } else {
                    self.sure = Some(Instant::now());
                    self.note = match request["do"].as_str() {
                        Some("radio") if request["value"] == false => "Without it nobody can call you, and you cannot call for help. Tap again if you want that.",
                        Some("radio") => "Tap again to switch it on.",
                        Some("account-remove") => "Its email and events will not be on this phone any more.",
                        _ => "",
                    }
                    .to_string();
                }
            }
            Act::Join(id) => {
                let password = text(cx, ids!(settings_secret));
                self.ask(json!({"do": "wifi-join", "id": id, "password": password}));
            }
            Act::JoinHidden => {
                let (name, password) = (text(cx, ids!(settings_plain)), text(cx, ids!(settings_secret)));
                self.ask(json!({"do": "wifi-join", "name": name, "password": password}));
            }
            Act::Retype => self.retype = true,
            Act::AccessPoint => {
                let apn = text(cx, ids!(settings_plain));
                let on = self.parts.get("mobile").is_some_and(|mobile| mobile["data"] == true);
                self.ask(json!({"do": "data", "value": on, "apn": if apn.trim().is_empty() { "auto" } else { apn.trim() }}));
            }
            Act::AddEmail => {
                let servers = if self.servers { (text(cx, ids!(settings_server)), text(cx, ids!(settings_other))) } else { Default::default() };
                let (address, password, name) = (text(cx, ids!(settings_address)), text(cx, ids!(settings_secret)), text(cx, ids!(settings_name)));
                self.ask(json!({"do": "account-email", "address": address, "password": password, "name": name, "imap": servers.0, "smtp": servers.1}));
            }
            Act::AddServer(what) => {
                let (server, user, password) = (text(cx, ids!(settings_server)), text(cx, ids!(settings_plain)), text(cx, ids!(settings_secret)));
                self.ask(json!({"do": what, "server": server, "user": user, "password": password}));
            }
            Act::AccountPassword(id) => {
                let password = text(cx, ids!(settings_secret));
                self.ask(json!({"do": "account-password", "id": id, "password": password}));
            }
            Act::GiveUp => self.signing = None,
            Act::Zone(zone) => {
                let words = self.words.clone();
                self.ask(json!({"do": "zone", "zone": zone, "words": words}));
            }
            Act::Answer(yes) => return self.answer(cx, ui, yes),
            Act::Percentage => self.wishes.push(Wish::Percentage(!self.percentage)),
            Act::Power(action) => self.power = Some(action),
            Act::PowerNow => self.wishes.extend(self.power.take().map(Wish::Power)),
            Act::Files => self.wishes.push(Wish::Files),
        }
        self.show(cx, ui, Place::Keep);
    }

    fn take_event(&mut self, cx: &mut Cx, ui: &WidgetRef, event: &Value) {
        let what = event["do"].as_str().unwrap_or_default();
        match event["event"].as_str() {
            Some("part") => {
                self.parts.insert(event["name"].as_str().unwrap_or_default().to_string(), event["value"].clone());
            }
            Some("zones") => {
                self.zones = event["zones"].as_array().cloned().unwrap_or_default();
                if let Some(kept) = event["kept"].as_str().filter(|kept| !kept.is_empty()) {
                    self.zone = kept.to_string();
                }
            }
            Some("ask") => self.question = Some(event["ask"].clone()).filter(|question| !question.is_null()),
            Some("servers") => self.servers = true,
            Some("visit") => {
                let text = |name: &str| event[name].as_str().unwrap_or_default().to_string();
                self.signing = Some(SignIn { since: Instant::now(), back: text("back"), state: text("state") });
                self.wishes.push(Wish::Visit(text("uri")));
            }
            Some("done") => {
                self.waiting.retain(|waiting| waiting != what);
                self.note = event["note"].as_str().unwrap_or_default().to_string();
                if what == "account-back" {
                    self.signing = None;
                }
                let leaves = match (what, self.page()) {
                    ("wifi-join", Page::Network(_) | Page::Hidden) | ("wifi-forget", Page::Network(_)) => 1,
                    ("bluetooth-forget", Page::Device(_)) | ("account-remove", Page::Account(_)) | ("data", Page::AccessPoint) => 1,
                    ("account-email" | "account-nextcloud" | "account-dav", Page::Email | Page::Nextcloud | Page::Dav) => 2,
                    ("account-back", Page::Google(again)) => if again.is_empty() { 2 } else { 1 },
                    ("account-password", Page::AccountPassword(_)) => 1,
                    _ => 0,
                };
                for _ in 0..leaves {
                    let note = std::mem::take(&mut self.note);
                    self.back(cx, ui);
                    self.note = note;
                }
                if what == "zone" {
                    self.wishes.push(Wish::Zone(self.zone.clone()));
                }
            }
            Some("failed") => {
                self.waiting.retain(|waiting| waiting != what);
                self.note = event["note"].as_str().unwrap_or("This did not work.").to_string();
                if what == "account-back" {
                    self.signing = None;
                }
                if what == "wifi-join" && matches!(self.page(), Page::Network(_)) {
                    self.retype = true;
                }
            }
            _ => {}
        }
    }

    pub fn poll(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let (events, stopped) = self.service.events();
        for event in &events {
            self.take_event(cx, ui, event);
        }
        if stopped {
            self.waiting.clear();
            self.question = None;
            self.signing = None;
            self.note = "This did not work. Settings begins again in a moment.".to_string();
        }
        if self.open && (stopped || !events.is_empty()) {
            self.show(cx, ui, Place::Keep);
        }
        if !self.open && self.signing.is_none() && self.service.is_running() {
            // The sign-in has ended while something else was on screen.
            self.service.stop();
        }
    }

    /// Once a second.
    pub fn tick(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        if self.signing.as_ref().is_some_and(|signing| signing.since.elapsed() > SIGNING_IN) {
            self.signing = None;
        }
        if !self.open {
            return;
        }
        self.wake();
        if self.sure.is_some_and(|since| since.elapsed() > SURE_FOR) {
            self.sure = None;
            self.note.clear();
        }
        self.show(cx, ui, Place::Keep);
    }

    pub fn handle_actions(&mut self, cx: &mut Cx, ui: &WidgetRef, actions: &Actions) {
        if actions.is_empty() {
            return;
        }
        if let Some(words) = ui.text_input(cx, ids!(settings_words)).changed(actions) {
            self.words = words;
            self.typed = Some(Instant::now());
        }
        let entered = FIELDS.iter().any(|(field, id, _)| *field != Field::Words && ui.text_input(cx, id).returned(actions).is_some());
        if ui.button(cx, ids!(settings_back)).clicked(actions) {
            self.back(cx, ui);
        } else if entered || ui.button(cx, ids!(settings_primary)).clicked(actions) {
            if let Some(act) = self.primary.clone() {
                cx.set_key_focus(Area::Empty);
                self.act(cx, ui, act);
            }
        } else if ui.button(cx, ids!(settings_second)).clicked(actions) {
            if let Some(act) = self.second.clone() {
                self.act(cx, ui, act);
            }
        }
    }

    pub fn handle_event(&mut self, cx: &mut Cx, ui: &WidgetRef, event: &Event) {
        if self.typed.is_some_and(|typed| typed.elapsed() >= PAUSE) {
            self.typed = None;
            self.look_for_zones();
        }
        let Some(pointer) = pointer(event) else { return };
        if self.slide(cx, ui, pointer) {
            return;
        }
        let tapped = ui.widget(cx, ids!(settings_list)).borrow_mut::<SlateList>().and_then(|mut list| list.take_tap());
        let Some(act) = tapped.and_then(|row| self.acts.get(row).cloned().flatten()) else { return };
        cx.set_key_focus(Area::Empty);
        self.act(cx, ui, act);
    }

    /// A finger that began on a slider is not a swipe.
    pub fn sliding(&self) -> bool {
        self.held.is_some()
    }

    /// Follows a finger along the sliders. Returns whether it is on one.
    fn slide(&mut self, cx: &mut Cx, ui: &WidgetRef, pointer: Pointer) -> bool {
        for (index, name) in self.sliders.clone().into_iter().enumerate() {
            let mut held = self.held.filter(|(which, _)| *which == index).map(|(_, level)| level);
            let line = ui.widget(cx, SLIDERS[index].1).area().rect(cx);
            let level = match scrub(&mut held, line, 100.0, pointer) {
                Scrub::Nothing => continue,
                Scrub::Held => {
                    self.held = held.map(|level| (index, level));
                    held.filter(|_| self.told.is_none_or(|told| told.elapsed() >= FOLLOW))
                }
                Scrub::LetGo(level) => {
                    self.held = None;
                    self.left = Some((name, level, Instant::now()));
                    Some(level)
                }
            };
            if let Some(level) = level {
                self.told = Some(Instant::now());
                let _ = self.service.ask(json!({"do": name, "value": level.round()}));
            }
            self.show(cx, ui, Place::Keep);
            return true;
        }
        false
    }

    fn show(&mut self, cx: &mut Cx, ui: &WidgetRef, place: Place) {
        if !self.open {
            return;
        }
        let now = makepad_civil_time::local_now();
        self.now = crate::format_clock_time(now.hour, now.minute);
        let layout = self.layout();
        let see = |cx: &mut Cx, id: &[LiveId], visible: bool| ui.widget(cx, id).set_visible(cx, visible);

        see(cx, ids!(settings_back), !layout.title.is_empty());
        ui.button(cx, ids!(settings_back)).set_text(cx, &format!("←  {}", shorten(&layout.title, 32)));
        let note = if self.waiting.is_empty() || self.question.is_some() { &self.note } else { "One moment…" };
        show_note(cx, ui, ids!(settings_note), note);
        show_note(cx, ui, ids!(settings_about), &layout.about);

        for (field, id, place) in FIELDS {
            let wanted = layout.fields.iter().find(|(one, _)| *one == field);
            see(cx, place, wanted.is_some());
            if let Some((_, hint)) = wanted {
                ui.text_input(cx, id).set_empty_text(cx, hint.to_string());
            }
        }

        for (index, (whole, line, name, number)) in SLIDERS.into_iter().enumerate() {
            let slider = layout.sliders.get(index);
            see(cx, whole, slider.is_some());
            let Some((what, label, level)) = slider else { continue };
            let held = self.held.filter(|(which, _)| *which == index).map(|(_, level)| level);
            let left = self.left.filter(|(one, _, since)| one == what && since.elapsed() < SETTLE).map(|(_, level, _)| level);
            let level = held.or(left).unwrap_or(*level);
            ui.label(cx, name).set_text(cx, label);
            ui.label(cx, number).set_text(cx, &format!("{level:.0}%"));
            let mut line = ui.widget(cx, line);
            let progress = (level / 100.0) as f32;
            script_apply_eval!(cx, line, {draw_bg.progress: #(progress)});
            line.redraw(cx);
        }

        let (rows, acts) = layout.rows.into_iter().unzip();
        self.acts = acts;
        self.sliders = layout.sliders.iter().map(|(what, _, _)| *what).collect();
        if let Some(mut list) = ui.widget(cx, ids!(settings_list)).borrow_mut::<SlateList>() {
            list.set_rows(cx, rows, place);
        }
        let offer = |cx: &mut Cx, id: &[LiveId], button: Option<(String, Act)>| {
            see(cx, id, button.is_some());
            let (text, act) = button.unzip();
            ui.button(cx, id).set_text(cx, &text.unwrap_or_default());
            act
        };
        self.primary = offer(cx, ids!(settings_primary), layout.primary);
        self.second = offer(cx, ids!(settings_second), layout.second);
    }
}

/// The places for sliders: the whole, the line for the finger, the name and the number.
const SLIDERS: [(&[LiveId], &[LiveId], &[LiveId], &[LiveId]); 2] = [
    (ids!(settings_slider), ids!(settings_line), ids!(settings_slider_name), ids!(settings_slider_level)),
    (ids!(settings_other_slider), ids!(settings_other_line), ids!(settings_other_name), ids!(settings_other_level)),
];

#[cfg(test)]
mod tests {
    use super::pages::zone_offset;
    use super::*;

    fn on(page: Page, parts: Value) -> Settings {
        let mut settings = Settings::default();
        settings.steps.push(page);
        settings.parts = parts.as_object().unwrap().clone().into_iter().collect();
        settings
    }

    fn titles(settings: &Settings) -> Vec<String> {
        settings.layout().rows.iter().map(|(row, _)| row.title.clone()).collect()
    }

    fn wifi(saved: bool, lock: &str, state: &str) -> Value {
        json!({"wifi": {"there": true, "on": true, "state": state, "address": "10.0.0.2", "networks": [
            {"id": "4f", "name": "Oak", "lock": lock, "state": state, "near": true, "saved": saved, "quality": "Good"}]}})
    }

    #[test]
    fn every_page_says_something_before_the_phone_has_answered() {
        for page in [
            Page::Main, Page::Wifi, Page::Network("4f".into()), Page::Hidden, Page::Bluetooth, Page::Device("A".into()), Page::Mobile,
            Page::AccessPoint, Page::Sound, Page::Display, Page::Battery, Page::Accounts, Page::Account("a".into()), Page::AddAccount,
            Page::Google(String::new()), Page::AccountPassword("a".into()), Page::Microsoft, Page::Dav,
            Page::Email, Page::Nextcloud, Page::Clock, Page::Storage, Page::About, Page::Power,
        ] {
            for parts in [json!({}), json!({"wifi": null, "bluetooth": null, "mobile": null, "sound": null, "display": null,
                "battery": null, "accounts": null, "storage": null, "about": null})] {
                let layout = on(page.clone(), parts).layout();
                assert!(!layout.about.is_empty() || !layout.rows.is_empty() || !layout.fields.is_empty(), "{page:?}");
                assert_eq!(layout.title.is_empty(), page == Page::Main, "{page:?}");
            }
        }
    }

    #[test]
    fn a_new_network_asks_for_its_password_and_a_saved_one_does_not() {
        let settings = on(Page::Network("4f".into()), wifi(false, "password", ""));
        let layout = settings.layout();
        assert_eq!(layout.fields, [(Field::Secret, "Password")]);
        assert_eq!(layout.primary.unwrap().1, Act::Join("4f".into()));
        assert!(layout.second.is_none());
        let mut settings = on(Page::Network("4f".into()), wifi(true, "password", ""));
        let layout = settings.layout();
        assert!(layout.fields.is_empty() && layout.rows.iter().any(|(_, act)| *act == Some(Act::Retype)));
        settings.retype = true;
        assert_eq!(settings.layout().fields.len(), 1);
    }

    #[test]
    fn networks_that_cannot_be_joined_are_not_offered() {
        for lock in ["company", "old"] {
            let layout = on(Page::Network("4f".into()), wifi(false, lock, "")).layout();
            assert!(layout.primary.is_none() && !layout.about.is_empty());
        }
        let layout = on(Page::Network("4f".into()), wifi(false, "open", "")).layout();
        assert!(layout.fields.is_empty() && layout.primary.is_some());
    }

    #[test]
    fn the_network_in_use_can_be_left_and_forgotten() {
        let mut settings = on(Page::Network("4f".into()), wifi(true, "password", "connected"));
        let layout = settings.layout();
        assert_eq!(layout.primary.unwrap().1, Act::Ask(json!({"do": "wifi-leave"})));
        assert_eq!(layout.second.unwrap().0, "FORGET THIS NETWORK");
        settings.sure = Some(Instant::now());
        assert_eq!(settings.layout().second.unwrap().0, "TAP AGAIN");
        assert_eq!(on(Page::Wifi, wifi(true, "password", "connected")).layout().rows[1].0.detail, "Connected  ·  Good");
    }

    #[test]
    fn switches_ask_for_the_opposite_of_what_is() {
        let mut settings = on(Page::Mobile, json!({"mobile": {"there": true, "signal": "LTE 50%", "carrier": "", "data_there": true,
            "data": true, "data_text": "Mobile data is on.", "apn": "", "radio": true}}));
        let acts: Vec<_> = settings.layout().rows.into_iter().filter_map(|(_, act)| act).collect();
        assert!(acts.contains(&Act::Ask(json!({"do": "data", "value": false}))));
        // Calls for help need the radio, so it takes two taps.
        assert!(acts.contains(&Act::Sure(json!({"do": "radio", "value": false}))));
        settings.parts.get_mut("mobile").unwrap()["data_there"] = json!(false);
        assert_eq!(titles(&settings), ["Signal", "Mobile radio"]);
    }

    #[test]
    fn a_silent_phone_says_so() {
        let sound = json!({"sound": {"speaker": {"level": 40, "muted": true}, "microphone": null}});
        let layout = on(Page::Sound, sound.clone()).layout();
        assert_eq!(layout.sliders, [("speaker", "Volume", 40.0)]);
        assert_eq!((layout.rows.len(), layout.rows[0].0.side.as_str()), (1, "ON"));
        let mut settings = on(Page::Main, sound);
        settings.steps.pop();
        assert!(settings.layout().rows.iter().any(|(row, _)| row.title == "Sound" && row.detail == "Silent"));
    }

    #[test]
    fn the_phone_ends_only_after_a_second_step() {
        let mut settings = on(Page::Power, json!({}));
        let layout = settings.layout();
        assert!(layout.primary.is_none());
        assert_eq!(layout.rows[1].1, Some(Act::Power(PowerAction::Shutdown)));
        settings.power = Some(PowerAction::Shutdown);
        let layout = settings.layout();
        assert_eq!(layout.primary.unwrap(), ("SWITCH OFF NOW".to_string(), Act::PowerNow));
        assert!(layout.rows.is_empty());
    }

    #[test]
    fn pairing_takes_the_page() {
        let mut settings = on(Page::Bluetooth, json!({}));
        for (kind, fields, buttons) in [("compare", 0, 2), ("enter", 1, 2), ("allow", 0, 2), ("show", 0, 1)] {
            settings.question = Some(json!({"kind": kind, "device": "Horn", "code": "012345"}));
            let layout = settings.layout();
            assert_eq!(layout.title, "Pairing");
            assert!(layout.about.contains("Horn"));
            assert_eq!((layout.fields.len(), usize::from(layout.primary.is_some()) + usize::from(layout.second.is_some())), (fields, buttons), "{kind}");
        }
    }

    #[test]
    fn unknown_mail_servers_can_be_typed() {
        let mut settings = on(Page::Email, json!({}));
        assert_eq!(settings.layout().fields.len(), 3);
        settings.servers = true;
        assert_eq!(settings.layout().fields.len(), 5);
    }

    #[test]
    fn a_sign_in_waits_for_the_address_that_leads_back() {
        let mut settings = on(Page::Google(String::new()), json!({}));
        let begin = Act::Ask(json!({"do": "account-page", "provider": "google", "id": ""}));
        assert_eq!(settings.layout().primary.unwrap().1, begin);
        assert!(!settings.signed_in("app:/back?state=abc&code=1"));
        settings.signing = Some(SignIn { since: Instant::now(), back: "app:/back".into(), state: "abc".into() });
        let layout = settings.layout();
        assert_eq!((layout.primary.unwrap().1, layout.second.unwrap().1), (begin, Act::GiveUp));
        for other in ["app:/other?state=abc&code=1", "app:/back?state=abd&code=1", "https://example.org/?app:/back?state=abc"] {
            assert!(!settings.signed_in(other), "{other}");
        }
        assert!(settings.signed_in("app:/back?state=abc&code=1"));
    }

    #[test]
    fn a_refused_account_is_signed_in_to_the_way_it_was_before() {
        let account = |again: &str, attention: bool| json!({"accounts": [
            {"id": "a", "name": "anna@example.org", "provider": "P", "uses": [], "again": again, "attention": attention}]});
        let button = |parts| on(Page::Account("a".into()), parts).layout().primary.map(|(_, act)| act);
        assert_eq!(button(account("page", true)), Some(Act::Go(Page::Google("a".into()))));
        assert_eq!(button(account("password", true)), Some(Act::Go(Page::AccountPassword("a".into()))));
        assert_eq!(button(account("", true)), None);
        assert_eq!(button(account("page", false)), None);
        assert_eq!(on(Page::Google("a".into()), account("page", true)).layout().rows.len(), 1);
    }

    /// In a process of its own, since the other tests read the clock too.
    #[test]
    fn another_zone_counts_at_once() {
        if std::env::var_os("TABULA_ZONE_TEST").is_none() {
            let again = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "settings::tests::another_zone_counts_at_once"])
                .env("TABULA_ZONE_TEST", "1")
                .output()
                .unwrap();
            assert!(again.status.success(), "{}", String::from_utf8_lossy(&again.stdout));
            return;
        }
        let hours = |zone: &str| {
            use_zone(zone);
            makepad_civil_time::local_or_utc(1_798_800_000).offset / 3600
        };
        assert_eq!(["Asia/Tokyo", "America/New_York", "Europe/Berlin"].map(hours), [9, -5, 1]);
    }

    #[test]
    fn zones_are_told_by_their_distance() {
        assert_eq!([0, 60, -300, 345, -210].map(zone_offset), ["UTC+0", "UTC+1", "UTC-5", "UTC+5:45", "UTC-3:30"]);
        let mut settings = on(Page::Zones, json!({}));
        settings.zones = vec![json!({"zone": "America/New_York", "minutes": -300})];
        settings.zone = "America/New_York".into();
        let (row, act) = settings.layout().rows.remove(0);
        assert_eq!((row.title.as_str(), row.detail.as_str(), row.side.as_str()), ("New York", "America", "UTC-5"));
        assert_eq!(act, Some(Act::Zone("America/New_York".into())));
    }

    #[test]
    fn the_latest_radio_state_counts_and_none_is_left_when_the_helper_ends() {
        let script = std::env::temp_dir().join(format!("tabula-radios-{}.py", std::process::id()));
        std::fs::write(&script, "print('{\"wifi\": 1}\\n{\"wifi\": 2}')\n").unwrap();
        let mut settings = Settings::default();
        assert_eq!(settings.radios(), None);
        settings.radios.keep_running(script.to_str().unwrap(), &[]).unwrap();
        let mut seen = Vec::new();
        while seen.last() != Some(&Value::Null) {
            seen.extend(settings.radios());
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        std::fs::remove_file(&script).unwrap();
        assert!(seen.len() == 1 || seen[seen.len() - 2]["wifi"] == 2);
        assert_eq!(settings.radios(), None);
    }
}
