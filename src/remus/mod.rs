//! Tabula Remus: messages, posts and calls between saved contacts, readable for nobody else.
//!
//! `scripts/remus-service.py` keeps the identity, the contacts and all that was written in the keyring, and
//! holds the connection. Once there is an identity it runs all the time, unless that is switched off, so that
//! messages arrive while Remus is not on screen.

use crate::list::{choose_tab, count, pieces, pointer, shorten, show_note, Place, Row, SlateList, Style};
use crate::service::Service;
use crate::storage::keep;
use makepad_widgets::*;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const HELPER: &str = "remus-service.py";
/// How long the first tap on a button that needs two counts.
const SURE_FOR: Duration = Duration::from_secs(4);
/// How long the start of the phone goes before the messages.
const START_AFTER: Duration = Duration::from_secs(15);
const RELAY: &str = "relay.tabulaconnect.com:41415";
const TURN: &str = "146.190.70.31";

const ABOUT: &str = "Remus is experimental. Compare codes with your contact in person, or with the picture, so that nobody can take their place. \
A post waits for a week, until you two are connected.";
const WELCOME: &str = "Your identity is a code that belongs to this phone alone. Contacts need it to reach you, and only you can read what they send to it. \
It is kept in the phone's keyring.\n\nIf you had one on another phone, that one stays there: this will be a new one.";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Messages,
    Social,
    Me,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Lists,
    Add,
    Thread(String),
    Person(String),
    Rename(String),
    Direct(String),
    Servers,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Item {
    Nothing,
    Thread(String),
    /// A message that was never delivered.
    Again(String),
    Rename,
    Direct,
    CopyCode,
    Remove,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sure {
    Create,
    Remove,
}

#[derive(Default)]
pub struct Remus {
    /// A field that waits for the cursor, as its page was opened to write into it.
    wants_keyboard: Option<&'static [LiveId]>,
    service: Service,
    folder: PathBuf,
    relay: String,
    turn: String,
    /// Whether messages shall arrive while Remus is not on screen.
    reachable: bool,
    /// Whether there was an identity the last time. Without one there is nobody to reach.
    known: bool,
    loaded: Option<Instant>,
    open: bool,
    tab: Tab,
    page: Page,
    /// What the helper told last.
    state: Value,
    /// The conversation that is on screen, once it is known, with whom it is.
    history: Option<(String, Vec<Value>)>,
    feed: Option<Vec<Value>>,
    picture: bool,
    items: Vec<Item>,
    note: String,
    sure: Option<(Sure, Instant)>,
    /// What was written but not sent, for each contact.
    drafts: HashMap<String, String>,
    /// Since when the call runs.
    talking: Option<Instant>,
    rang: bool,
    wants_screen: bool,
}

fn text<'a>(value: &'a Value, name: &str) -> &'a str {
    value[name].as_str().unwrap_or_default()
}

fn delivery(item: &Value) -> &'static str {
    match text(item, "delivery") {
        "queued" => " · Waiting",
        "sent" => " · Sent",
        "delivered" => " · Delivered",
        "read" => " · Read",
        "expired" => " · NOT DELIVERED · Tap to send it again",
        _ => "",
    }
}

/// A bubble, or several for a very long text, of which the last one tells when it came.
fn bubbles(body: &str, style: Style, detail: &str, item: &Item) -> Vec<(Row, Item)> {
    let parts = pieces(body);
    let last = parts.len() - 1;
    let row = |(place, part): (usize, &str)| {
        let detail = if place == last { detail } else { "…" }.to_string();
        (Row { title: part.to_string(), detail, side: String::new(), style }, item.clone())
    };
    parts.into_iter().enumerate().map(row).collect()
}

impl Remus {
    pub fn load(&mut self, data: &Path) {
        self.folder = data.join("remus");
        let kept = std::fs::read_to_string(self.folder.join("servers.json")).ok();
        let kept = kept.and_then(|kept| serde_json::from_str::<Value>(&kept).ok()).unwrap_or_default();
        self.relay = kept["relay"].as_str().unwrap_or(RELAY).to_string();
        self.turn = kept["turn"].as_str().unwrap_or(TURN).to_string();
        self.reachable = kept["reachable"] != false;
        self.known = kept["known"] == true;
        self.loaded = Some(Instant::now());
    }

    fn save(&self) -> Result<(), String> {
        let saved = json!({"relay": self.relay, "turn": self.turn, "reachable": self.reachable, "known": self.known});
        keep(&self.folder, "servers.json", &saved.to_string()).map_err(|error| format!("This could not be saved: {error}"))
    }

    fn tell_servers(&mut self) {
        let _ = self.service.ask(json!({"do": "servers", "relay": self.relay, "turn": self.turn}));
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The field of a page that was opened to write into. It gets the cursor and the keyboard by itself.
    pub fn take_wants_keyboard(&mut self) -> Option<&'static [LiveId]> {
        self.wants_keyboard.take()
    }

    /// A call came in, so Remus has to be on screen.
    pub fn take_wants_screen(&mut self) -> bool {
        std::mem::take(&mut self.wants_screen)
    }

    pub fn open(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        self.open = true;
        if self.state["locked"] == true && self.state["ready"] == true {
            // In the background nothing asked for the keyring's password.
            let _ = self.service.ask(json!({"do": "load"}));
        }
        self.wake();
        self.look();
        self.show(cx, ui, Place::Keep);
    }

    pub fn leave(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        self.keep_draft(cx, ui);
        self.open = false;
        self.sure = None;
        self.note.clear();
        self.look();
    }

    /// Goes back one page. Returns false if there was none to leave.
    pub fn back(&mut self, cx: &mut Cx, ui: &WidgetRef) -> bool {
        let page = match &self.page {
            Page::Lists => return false,
            Page::Add | Page::Thread(_) | Page::Servers => Page::Lists,
            Page::Person(key) => Page::Thread(key.clone()),
            Page::Rename(key) | Page::Direct(key) => Page::Person(key.clone()),
        };
        cx.set_key_focus(Area::Empty);
        self.go(cx, ui, page);
        true
    }

    fn keep_draft(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        if let Page::Thread(key) = &self.page {
            let text = ui.text_input(cx, ids!(remus_text)).text();
            if text.trim().is_empty() {
                self.drafts.remove(key);
            } else {
                self.drafts.insert(key.clone(), text);
            }
        }
    }

    fn go(&mut self, cx: &mut Cx, ui: &WidgetRef, page: Page) {
        self.keep_draft(cx, ui);
        self.note.clear();
        self.sure = None;
        let fill = |cx: &mut Cx, id: &[LiveId], text: &str| ui.text_input(cx, id).set_text(cx, text);
        let (mut name, mut code, mut other) = (String::new(), String::new(), String::new());
        match &page {
            Page::Thread(key) => {
                let draft = self.drafts.get(key).cloned().unwrap_or_default();
                fill(cx, ids!(remus_text), &draft);
            }
            Page::Rename(key) => name = self.name(key),
            Page::Servers => (code, other) = (self.relay.clone(), self.turn.clone()),
            _ => {}
        }
        fill(cx, ids!(remus_name), &name);
        fill(cx, ids!(remus_code), &code);
        fill(cx, ids!(remus_other), &other);
        self.wants_keyboard = match &page {
            Page::Add | Page::Rename(_) => Some(ids!(remus_name)),
            Page::Direct(_) => Some(ids!(remus_code)),
            _ => None,
        };
        self.page = page;
        self.look();
        self.show(cx, ui, Place::Top);
    }

    /// Tells the helper what is on screen, which is then not new any more.
    fn look(&mut self) {
        let peer = match &self.page {
            Page::Thread(key) if self.open => Some(key.clone()),
            _ => None,
        };
        if self.history.as_ref().map(|(of, _)| of) != peer.as_ref() {
            self.history = None;
        }
        let feed = self.open && self.page == Page::Lists && self.tab == Tab::Social;
        let _ = self.service.ask(json!({"do": "look", "peer": peer, "feed": feed}));
    }

    /// Starts the helper if it does not run.
    fn wake(&mut self) {
        let fresh = !self.service.is_running();
        if let Err(error) = self.service.keep_running(HELPER, &[]) {
            log!("mobile-os-shell: Remus: {error}");
            self.note = "Remus cannot start right now.".to_string();
        }
        if fresh && self.service.is_running() {
            self.tell_servers();
            let _ = self.service.ask(json!({"do": "load", "quiet": !self.open}));
            self.look();
        }
    }

    fn ask(&mut self, request: Value) -> bool {
        match self.service.ask(request) {
            Ok(()) => {
                self.note.clear();
                true
            }
            Err(error) => {
                self.note = error;
                false
            }
        }
    }

    fn contacts(&self) -> &[Value] {
        self.state["contacts"].as_array().map_or(&[], Vec::as_slice)
    }

    fn contact(&self, key: &str) -> Option<&Value> {
        self.contacts().iter().find(|contact| contact["key"] == key)
    }

    fn name(&self, key: &str) -> String {
        self.contact(key).map_or("Former contact", |contact| text(contact, "name")).to_string()
    }

    /// Whom the connection is with, and whether it is there already.
    fn session(&self) -> Option<(&str, bool)> {
        let session = &self.state["session"];
        Some((session["peer"].as_str()?, session["connected"] == true))
    }

    /// Whether Remus only goes on trying to connect, which nobody is waiting for any more.
    fn tries_on(&self) -> bool {
        self.state["session"]["again"] == true
    }

    fn unread(&self) -> usize {
        self.contacts().iter().filter_map(|contact| contact["unread"].as_u64()).sum::<u64>() as usize
    }

    /// The text of Home's slate.
    pub fn slate(&self) -> String {
        let call = &self.state["call"];
        let posts = self.state["new_posts"].as_u64().unwrap_or_default() as usize;
        let about = if let Some(peer) = call["peer"].as_str() {
            format!("{} {}", if call["phase"] == "ringing" { "Call from" } else { "Call with" }, self.name(peer))
        } else if self.unread() > 0 {
            count(self.unread(), "new message")
        } else if posts > 0 {
            count(posts, "new post")
        } else if let Some((peer, connected)) = self.session().filter(|(_, connected)| *connected || !self.tries_on()) {
            format!("{} {}", if connected { "Connected to" } else { "Connecting to" }, self.name(peer))
        } else {
            return "REMUS".to_string();
        };
        format!("REMUS\n{}", shorten(&about, 28))
    }

    fn take_event(&mut self, cx: &mut Cx, ui: &WidgetRef, event: Value) -> Place {
        match text(&event, "event") {
            "state" => {
                let call = &event["call"];
                let ringing = call["phase"] == "ringing";
                if ringing && !self.rang {
                    self.wants_screen = true;
                    if let Some(peer) = call["peer"].as_str().map(str::to_string) {
                        self.state = event.clone();
                        self.go(cx, ui, Page::Thread(peer));
                    }
                }
                self.rang = ringing;
                self.talking = (event["call"]["phase"] == "running").then(|| self.talking.unwrap_or_else(Instant::now));
                self.state = event;
                let known = !text(&self.state, "identity").is_empty();
                if known != self.known && self.state["ready"] == true && self.state["locked"] != true {
                    self.known = known;
                    if let Err(error) = self.save() {
                        log!("mobile-os-shell: Remus: {error}");
                    }
                }
                let gone = |key: &String| self.contact(key).is_none();
                if matches!(&self.page, Page::Thread(key) | Page::Person(key) | Page::Rename(key) | Page::Direct(key) if gone(key)) {
                    self.page = Page::Lists;
                }
            }
            "history" => {
                let (peer, items) = (text(&event, "peer"), event["items"].as_array().cloned().unwrap_or_default());
                if matches!(&self.page, Page::Thread(key) if key == peer) {
                    let grown = self.history.as_ref().is_none_or(|(_, old)| old.len() < items.len());
                    self.history = Some((peer.to_string(), items));
                    return if grown { Place::End } else { Place::Keep };
                }
            }
            "message" => {
                if let Some((_, items)) = self.history.as_mut().filter(|(peer, _)| event["peer"] == peer.as_str()) {
                    items.push(event["item"].clone());
                    return Place::End;
                }
            }
            "feed" => self.feed = Some(event["posts"].as_array().cloned().unwrap_or_default()),
            "sent" => {
                let peer = text(&event, "peer");
                self.drafts.remove(peer);
                if matches!(&self.page, Page::Thread(key) if key == peer) {
                    ui.text_input(cx, ids!(remus_text)).set_text(cx, "");
                }
            }
            "posted" => ui.text_input(cx, ids!(remus_post)).set_text(cx, ""),
            "saved" => {
                let peer = text(&event, "peer").to_string();
                match &self.page {
                    Page::Add => self.go(cx, ui, Page::Thread(peer)),
                    Page::Rename(_) => self.go(cx, ui, Page::Person(peer)),
                    _ => {}
                }
            }
            "removed" => {
                let peer = text(&event, "peer");
                self.drafts.remove(peer);
                if matches!(&self.page, Page::Person(key) | Page::Thread(key) if key == peer) {
                    self.go(cx, ui, Page::Lists);
                }
            }
            _ => {}
        }
        Place::Keep
    }

    /// What is new. Returns whether Home's slate may say something else.
    pub fn use_zone(&mut self, zone: &str) {
        self.service.tell_zone(zone);
    }

    pub fn poll(&mut self, cx: &mut Cx, ui: &WidgetRef) -> bool {
        let (events, stopped) = self.service.events();
        let picture = self.service.take_data();
        let changed = stopped || picture.is_some() || !events.is_empty();
        let mut place = Place::Keep;
        for event in events {
            match self.take_event(cx, ui, event) {
                Place::Keep => {}
                other => place = other,
            }
        }
        if let Some((_, bytes)) = picture {
            match ui.image(cx, ids!(remus_picture)).load_png_from_data(cx, &bytes) {
                Ok(()) => self.picture = true,
                Err(error) => log!("mobile-os-shell: Remus: the picture of the code: {error:?}"),
            }
        }
        if stopped {
            self.state = Value::Null;
            self.history = None;
            self.talking = None;
            self.rang = false;
            self.note = "Remus has stopped. It begins again in a moment.".to_string();
        }
        if changed && self.open {
            self.show(cx, ui, place);
        }
        changed
    }

    /// Once a second.
    pub fn tick(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        if self.open {
            self.wake();
            if self.sure.is_some_and(|(_, since)| since.elapsed() > SURE_FOR) {
                self.sure = None;
            }
            self.show(cx, ui, Place::Keep);
        } else if self.reachable && self.known {
            if self.loaded.is_none_or(|loaded| loaded.elapsed() > START_AFTER) {
                self.wake();
            }
        } else if self.service.is_running() && self.session().is_none() && self.unread() == 0 && self.state["new_posts"] == 0 {
            // Nobody can reach this phone without a connection, and it takes memory.
            self.service.stop();
            self.state = Value::Null;
            self.picture = false;
        }
    }

    /// Whether this is the second tap.
    fn is_sure(&mut self, what: Sure) -> bool {
        if self.sure.take().is_some_and(|(before, since)| before == what && since.elapsed() <= SURE_FOR) {
            return true;
        }
        self.sure = Some((what, Instant::now()));
        false
    }

    fn connect(&mut self, key: &str) {
        let (relay, turn) = (self.relay.clone(), self.turn.clone());
        self.ask(json!({"do": "relay", "peer": key, "address": relay, "turn": turn}));
    }

    /// What the amber button does.
    fn enter(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let field = |cx: &mut Cx, id: &[LiveId]| ui.text_input(cx, id).text().trim().to_string();
        match self.page.clone() {
            Page::Lists if self.state["locked"] == true => {
                self.ask(json!({"do": "load"}));
            }
            Page::Lists if self.state["can_create"] == true => {
                if self.is_sure(Sure::Create) {
                    self.ask(json!({"do": "create"}));
                }
            }
            Page::Lists => return self.go(cx, ui, Page::Add),
            Page::Add => {
                let (name, code) = (field(cx, ids!(remus_name)), field(cx, ids!(remus_code)));
                if name.is_empty() || code.is_empty() {
                    self.note = "Enter a name and the code of your contact.".to_string();
                } else {
                    self.ask(json!({"do": "save", "name": name, "code": code}));
                }
            }
            Page::Rename(key) => {
                let name = field(cx, ids!(remus_name));
                self.ask(json!({"do": "save", "name": name, "code": key}));
            }
            Page::Direct(key) => {
                let address = field(cx, ids!(remus_code));
                if address.is_empty() {
                    self.note = "Enter the address that your contact sees while waiting.".to_string();
                } else if self.ask(json!({"do": "connect", "peer": key, "address": address})) {
                    return self.go(cx, ui, Page::Thread(key));
                }
            }
            Page::Servers => {
                let entered = (field(cx, ids!(remus_code)), field(cx, ids!(remus_other)));
                self.relay = if entered.0.is_empty() { RELAY.to_string() } else { entered.0 };
                self.turn = if entered.1.is_empty() { TURN.to_string() } else { entered.1 };
                self.tell_servers();
                match self.save() {
                    Err(error) => self.note = error,
                    Ok(()) => return self.go(cx, ui, Page::Lists),
                }
            }
            Page::Thread(_) | Page::Person(_) => {}
        }
        self.show(cx, ui, Place::Keep);
    }

    pub fn handle_actions(&mut self, cx: &mut Cx, ui: &WidgetRef, actions: &Actions) {
        if actions.is_empty() {
            return;
        }
        let clicked = |cx: &mut Cx, id: &[LiveId]| ui.button(cx, id).clicked(actions);
        for (id, tab) in [(ids!(remus_tab_messages), Tab::Messages), (ids!(remus_tab_social), Tab::Social), (ids!(remus_tab_me), Tab::Me)] {
            if clicked(cx, id) {
                self.tab = tab;
                return self.go(cx, ui, Page::Lists);
            }
        }
        let fields: [&[LiveId]; 3] = [ids!(remus_name), ids!(remus_code), ids!(remus_other)];
        let returned = fields.into_iter().any(|id| ui.text_input(cx, id).returned(actions).is_some());
        if returned || clicked(cx, ids!(remus_primary)) {
            cx.set_key_focus(Area::Empty);
            return self.enter(cx, ui);
        }
        if clicked(cx, ids!(remus_back)) {
            self.back(cx, ui);
            return;
        }
        let peer = match &self.page {
            Page::Thread(key) | Page::Direct(key) => key.clone(),
            _ => String::new(),
        };
        if clicked(cx, ids!(remus_send)) {
            let body = ui.text_input(cx, ids!(remus_text)).text();
            if !body.trim().is_empty() {
                self.ask(json!({"do": "send", "peer": peer, "text": body}));
            }
        } else if clicked(cx, ids!(remus_share)) {
            let body = ui.text_input(cx, ids!(remus_post)).text();
            if !body.trim().is_empty() {
                self.ask(json!({"do": "post", "text": body}));
            }
        } else if clicked(cx, ids!(remus_connect)) {
            if self.session().is_some_and(|(with, _)| with == peer) {
                self.ask(json!({"do": "end"}));
            } else {
                self.connect(&peer);
            }
        } else if clicked(cx, ids!(remus_call)) {
            let (relay, turn) = (self.relay.clone(), self.turn.clone());
            self.ask(json!({"do": "call", "peer": peer, "address": relay, "turn": turn}));
        } else if clicked(cx, ids!(remus_contact)) {
            return self.go(cx, ui, Page::Person(peer));
        } else if clicked(cx, ids!(remus_answer)) {
            self.ask(json!({"do": "answer", "yes": true}));
        } else if clicked(cx, ids!(remus_hang_up)) {
            let ringing = self.state["call"]["phase"] == "ringing";
            self.ask(if ringing { json!({"do": "answer", "yes": false}) } else { json!({"do": "hangup"}) });
        } else if clicked(cx, ids!(remus_mute)) {
            let muted = self.state["call"]["muted"] == true;
            self.ask(json!({"do": "mute", "on": !muted}));
        } else if clicked(cx, ids!(remus_wait)) {
            if self.ask(json!({"do": "listen", "peer": peer})) {
                return self.go(cx, ui, Page::Thread(peer));
            }
        } else if clicked(cx, ids!(remus_copy)) {
            cx.copy_to_clipboard(text(&self.state, "code"));
            self.note = "Your code is copied.".to_string();
        } else if clicked(cx, ids!(remus_reachable)) {
            self.reachable = !self.reachable;
            self.note = match self.save() {
                Err(error) => error,
                Ok(()) if self.reachable => "Messages arrive while Remus is not on screen.".to_string(),
                Ok(()) => "Messages arrive only while Remus is open or connected.".to_string(),
            };
        } else if clicked(cx, ids!(remus_servers)) {
            return self.go(cx, ui, Page::Servers);
        } else {
            return;
        }
        self.show(cx, ui, Place::Keep);
    }

    pub fn handle_event(&mut self, cx: &mut Cx, ui: &WidgetRef, event: &Event) {
        if pointer(event).is_none() {
            return;
        }
        let list = ui.widget(cx, ids!(remus_list));
        let tapped = list.borrow_mut::<SlateList>().and_then(|mut list| list.take_tap());
        let Some(item) = tapped.and_then(|row| self.items.get(row).cloned()) else {
            return;
        };
        let peer = match &self.page {
            Page::Thread(key) | Page::Person(key) => key.clone(),
            _ => String::new(),
        };
        match item {
            Item::Nothing => return,
            Item::Thread(key) => return self.go(cx, ui, Page::Thread(key)),
            Item::Rename => return self.go(cx, ui, Page::Rename(peer)),
            Item::Direct => return self.go(cx, ui, Page::Direct(peer)),
            Item::Again(body) => {
                self.ask(json!({"do": "send", "peer": peer, "text": body}));
            }
            Item::CopyCode => {
                cx.copy_to_clipboard(&format!("tabula-remus:key:v1:{peer}"));
                self.note = "The code is copied.".to_string();
            }
            Item::Remove => {
                if self.is_sure(Sure::Remove) {
                    self.ask(json!({"do": "remove", "peer": peer}));
                }
            }
        }
        self.show(cx, ui, Place::Keep);
    }

    fn rows(&self) -> Vec<(Row, Item)> {
        let plain = |title: &str, detail: &str, item| (Row { title: title.to_string(), detail: detail.to_string(), ..Row::default() }, item);
        match &self.page {
            Page::Lists if self.tab == Tab::Messages => {
                let mut contacts: Vec<_> = self.contacts().iter().collect();
                // Who wrote last comes first, then those who never did by their names.
                contacts.sort_by_key(|contact| (-contact["at"].as_i64().unwrap_or_default(), text(contact, "name").to_lowercase()));
                let session = self.session();
                let row = |contact: &Value| {
                    let key = text(contact, "key");
                    let unread = contact["unread"].as_u64().unwrap_or_default();
                    let last = text(contact, "last").split_whitespace().collect::<Vec<_>>().join(" ");
                    let detail = match session {
                        Some((with, true)) if with == key && last.is_empty() => "Connected".to_string(),
                        Some((with, false)) if with == key && !self.tries_on() => "Connecting…".to_string(),
                        _ if last.is_empty() => "No messages yet".to_string(),
                        _ => format!("{}{last}", if contact["sent"] == true { "You: " } else { "" }),
                    };
                    let side = if unread > 0 { format!("{unread} NEW") } else { text(contact, "when").to_string() };
                    let style = if unread > 0 { Style::Marked } else { Style::Plain };
                    (Row { title: text(contact, "name").to_string(), detail, side, style }, Item::Thread(key.to_string()))
                };
                contacts.into_iter().map(row).collect()
            }
            Page::Lists if self.tab == Tab::Social => {
                let posts = self.feed.iter().flatten();
                let row = |post: &Value| {
                    let own = post["own"] == true;
                    let detail = format!("{} · {}", if own { "You" } else { text(post, "name") }, text(post, "when"));
                    bubbles(text(post, "text"), if own { Style::Sent } else { Style::Received }, &detail, &Item::Nothing)
                };
                posts.flat_map(row).collect()
            }
            Page::Thread(_) => {
                let row = |item: &Value| {
                    let (sent, body) = (item["sent"] == true, text(item, "text"));
                    let again = if text(item, "delivery") == "expired" { Item::Again(body.to_string()) } else { Item::Nothing };
                    let detail = format!("{}{}", text(item, "when"), delivery(item));
                    bubbles(body, if sent { Style::Sent } else { Style::Received }, &detail, &again)
                };
                self.history.iter().flat_map(|(_, items)| items).flat_map(row).collect()
            }
            Page::Person(_) => {
                let sure = matches!(self.sure, Some((Sure::Remove, _)));
                vec![
                    plain("Change the name", "", Item::Rename),
                    plain("Copy the code", "To compare it with your contact", Item::CopyCode),
                    plain("Connect directly", "In the same network, without the relay", Item::Direct),
                    plain(
                        if sure { "Tap again to remove this contact" } else { "Remove this contact" },
                        "With all messages and posts",
                        Item::Remove,
                    ),
                ]
            }
            _ => Vec::new(),
        }
    }

    /// What is said where a list would be.
    fn empty(&self) -> String {
        let ready = self.state["ready"] == true;
        match &self.page {
            _ if !ready => "One moment…".to_string(),
            Page::Lists if self.state["can_create"] == true => WELCOME.to_string(),
            Page::Lists if self.state["locked"] == true => {
                "Your identity, contacts and messages are in the phone's keyring, which could not be opened. Nothing is lost. Unlock it when it asks for its password.".to_string()
            }
            Page::Lists if self.tab == Tab::Messages => {
                "No contacts yet. Exchange codes: yours is under ME. Your contact can read it from the picture, or you copy it into a message.".to_string()
            }
            Page::Lists if self.tab == Tab::Social => "What you and your contacts share is here for seven days.".to_string(),
            Page::Thread(_) if self.history.is_some() => format!("Nothing was written yet. {}", self.while_away()),
            Page::Thread(_) => "One moment…".to_string(),
            Page::Add => "The code begins with tabula-remus:key. Only add one that you got from your contact in person or in another safe way.".to_string(),
            Page::Direct(_) => "Both phones must be in the same network. One of you waits and tells the other the address that Remus then shows.".to_string(),
            Page::Servers => "The relay passes on what it cannot read. The second server does the same for calls. They learn who writes to whom, and a relay that keeps messages also learns who your contacts are. Your contact must use the same ones. Leave a line empty for Tabula's own.".to_string(),
            _ => String::new(),
        }
    }

    /// What becomes of a message to someone who is away.
    fn while_away(&self) -> &'static str {
        match text(&self.state, "mailbox") {
            "ready" => "A message waits for up to a day, sealed, at the relay. It arrives when your contact is there again.",
            "none" => "This relay keeps nothing, so a message waits on this phone for up to a day, until you two are connected.",
            "unreachable" => "The relay cannot be reached now. A message waits for up to a day.",
            _ => "A message waits for up to a day.",
        }
    }

    fn told(&self) -> String {
        let mut status = text(&self.state, "status");
        if let (Page::Thread(key), true) = (&self.page, status.is_empty()) {
            if self.contact(key).is_some_and(|contact| contact["unlisted"] == true) {
                status = "Your contact has not saved your code, or has not opened Remus with this relay yet. Messages wait on this phone.";
            }
        }
        let address = self.state["session"]["address"].as_str();
        let here = match (&self.page, self.session()) {
            (Page::Thread(key) | Page::Person(key) | Page::Direct(key), Some((with, _))) => with == key,
            _ => true,
        };
        if !self.note.is_empty() {
            self.note.clone()
        } else if let (Some(address), Some((_, false)), true) = (address, self.session(), here) {
            format!("Waiting. Your contact connects directly to {address}")
        } else {
            status.to_string()
        }
    }

    fn show(&mut self, cx: &mut Cx, ui: &WidgetRef, place: Place) {
        if !self.open {
            return;
        }
        let see = |cx: &mut Cx, id: &[LiveId], visible: bool| ui.widget(cx, id).set_visible(cx, visible);
        let set = |cx: &mut Cx, id: &[LiveId], text: &str| ui.button(cx, id).set_text(cx, text);
        let usable = self.state["ready"] == true && self.state["identity"].as_str().is_some_and(|identity| !identity.is_empty());
        let lists = self.page == Page::Lists;
        let on = |tab: Tab| lists && usable && self.tab == tab;

        let summary = match self.session() {
            Some((with, true)) => format!("Connected to {}", shorten(&self.name(with), 20)),
            Some((with, false)) => format!("Connecting to {}", shorten(&self.name(with), 20)),
            None => String::new(),
        };
        ui.label(cx, ids!(remus_summary)).set_text(cx, &summary);
        see(cx, ids!(remus_tabs), lists);
        let social = self.state["new_posts"].as_u64().unwrap_or_default();
        set(cx, ids!(remus_tab_social), &if social > 0 { format!("SOCIAL ({social})") } else { "SOCIAL".to_string() });
        for (id, tab) in [(ids!(remus_tab_messages), Tab::Messages), (ids!(remus_tab_social), Tab::Social), (ids!(remus_tab_me), Tab::Me)] {
            choose_tab(cx, ui, id, self.tab == tab);
        }
        see(cx, ids!(remus_back), !lists);
        let heading = match &self.page {
            Page::Lists => String::new(),
            Page::Add => "NEW CONTACT".to_string(),
            Page::Servers => "SERVERS".to_string(),
            Page::Thread(key) | Page::Person(key) | Page::Rename(key) | Page::Direct(key) => self.name(key),
        };
        set(cx, ids!(remus_back), &format!("←  {heading}"));
        show_note(cx, ui, ids!(remus_note), &self.told());

        let call = self.state["call"].clone();
        see(cx, ids!(remus_call_bar), !call.is_null());
        if !call.is_null() {
            let name = self.name(text(&call, "peer"));
            let phase = text(&call, "phase");
            let told = match (phase, self.talking) {
                ("ringing", _) => format!("{name} is calling"),
                (_, Some(since)) => format!("Talking to {name}  {}:{:02}", since.elapsed().as_secs() / 60, since.elapsed().as_secs() % 60),
                _ => format!("Calling {name}…"),
            };
            ui.label(cx, ids!(remus_call_text)).set_text(cx, &told);
            see(cx, ids!(remus_answer), phase == "ringing");
            see(cx, ids!(remus_mute), phase == "running");
            set(cx, ids!(remus_mute), if call["muted"] == true { "MUTE: ON" } else { "MUTE: OFF" });
            set(cx, ids!(remus_hang_up), if phase == "ringing" { "DECLINE" } else { "HANG UP" });
        }

        // The fields, and what each page calls them.
        let fields: [Option<&str>; 3] = match &self.page {
            Page::Add => [Some("Name"), Some("Code of your contact"), None],
            Page::Rename(_) => [Some("Name"), None, None],
            Page::Direct(_) => [None, Some("Address of your contact, such as 192.168.1.5:40123"), None],
            Page::Servers => [None, Some(RELAY), Some(TURN)],
            _ => [None, None, None],
        };
        let places = [
            (ids!(remus_name_place), ids!(remus_name)),
            (ids!(remus_code_place), ids!(remus_code)),
            (ids!(remus_other_place), ids!(remus_other)),
        ];
        for ((place, field), hint) in places.into_iter().zip(fields) {
            see(cx, place, hint.is_some());
            if let Some(hint) = hint {
                ui.text_input(cx, field).set_empty_text(cx, hint.to_string());
            }
        }

        let (rows, items): (Vec<_>, Vec<_>) = if usable { self.rows() } else { Vec::new() }.into_iter().unzip();
        self.items = items;
        let me = on(Tab::Me);
        see(cx, ids!(remus_empty), rows.is_empty() && !me);
        ui.label(cx, ids!(remus_empty_text)).set_text(cx, &if rows.is_empty() { self.empty() } else { String::new() });
        see(cx, ids!(remus_list), !rows.is_empty());
        if let Some(mut list) = ui.widget(cx, ids!(remus_list)).borrow_mut::<SlateList>() {
            list.set_rows(cx, rows, place);
        }
        see(cx, ids!(remus_me), me);
        if me {
            if !self.picture {
                let _ = self.service.ask(json!({"do": "picture"}));
            }
            see(cx, ids!(remus_picture), self.picture);
            ui.label(cx, ids!(remus_own_code)).set_text(cx, text(&self.state, "code"));
            ui.label(cx, ids!(remus_about)).set_text(cx, &format!("{ABOUT}\n\n{}", self.while_away()));
            set(cx, ids!(remus_reachable), if self.reachable { "REACHABLE IN THE BACKGROUND: ON" } else { "REACHABLE IN THE BACKGROUND: OFF" });
        }

        let thread = match &self.page {
            Page::Thread(key) if usable => Some(key.clone()),
            _ => None,
        };
        see(cx, ids!(remus_write), thread.is_some());
        see(cx, ids!(remus_thread_actions), thread.is_some());
        if let Some(key) = thread {
            let session = self.session().filter(|(with, _)| *with == key).map(|(_, connected)| connected);
            set(cx, ids!(remus_connect), match session {
                None => "CONNECT",
                Some(false) => "STOP CONNECTING",
                Some(true) => "DISCONNECT",
            });
            see(cx, ids!(remus_call), call.is_null());
        }
        see(cx, ids!(remus_share_row), on(Tab::Social) && !self.contacts().is_empty());

        let sure = matches!(self.sure, Some((Sure::Create, _)));
        let primary = match &self.page {
            _ if self.state["ready"] != true => "",
            Page::Lists if self.state["locked"] == true => "TRY AGAIN",
            Page::Lists if self.state["can_create"] == true && sure => "TAP AGAIN TO CREATE IT",
            Page::Lists if self.state["can_create"] == true => "CREATE MY IDENTITY",
            Page::Lists if self.tab == Tab::Messages => "+ CONTACT",
            Page::Add | Page::Rename(_) | Page::Servers => "SAVE",
            Page::Direct(_) => "CONNECT TO THIS ADDRESS",
            _ => "",
        };
        see(cx, ids!(remus_primary), !primary.is_empty());
        set(cx, ids!(remus_primary), primary);
        see(cx, ids!(remus_wait), matches!(self.page, Page::Direct(_)));
        ui.widget(cx, ids!(remus_panel)).redraw(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn remus() -> Remus {
        let contact = |key: &str, name: &str, at: i64, unread: u32| json!({"key": key, "name": name, "at": at, "last": "Hi\nyou", "sent": unread == 0, "when": "Mon", "unread": unread});
        Remus {
            state: json!({"ready": true, "identity": "ab", "new_posts": 0, "session": null, "call": null, "status": "",
                "contacts": [contact("1", "Ada", 5, 0), contact("2", "Ben", 9, 2), {"key": "3", "name": "Cid", "unread": 0}]}),
            ..Remus::default()
        }
    }

    #[test]
    fn who_wrote_last_comes_first() {
        let rows = remus().rows();
        let told: Vec<_> = rows.iter().map(|(row, _)| (row.title.as_str(), row.detail.as_str(), row.side.as_str())).collect();
        assert_eq!(told, [("Ben", "Hi you", "2 NEW"), ("Ada", "You: Hi you", "Mon"), ("Cid", "No messages yet", "")]);
        assert_eq!(rows[0].0.style, Style::Marked);
        assert_eq!(rows[2].1, Item::Thread("3".to_string()));
    }

    #[test]
    fn the_slate_says_what_matters_most() {
        let mut remus = remus();
        assert_eq!(remus.slate(), "REMUS\n2 new messages");
        remus.state["session"] = json!({"peer": "1", "connected": false});
        remus.state["call"] = json!({"peer": "1", "phase": "ringing"});
        assert_eq!(remus.slate(), "REMUS\nCall from Ada");
        remus.state["call"] = Value::Null;
        remus.state["contacts"][1]["unread"] = json!(0);
        assert_eq!(remus.slate(), "REMUS\nConnecting to Ada");
        // Nobody waits for what goes on in the background.
        remus.state["session"]["again"] = json!(true);
        assert_eq!(remus.slate(), "REMUS");
        remus.state["session"]["connected"] = json!(true);
        assert_eq!(remus.slate(), "REMUS\nConnected to Ada");
        remus.state["session"] = Value::Null;
        assert_eq!(remus.slate(), "REMUS");
        assert_eq!(Remus::default().slate(), "REMUS");
    }

    #[test]
    fn a_conversation_tells_what_became_of_each_message() {
        let mut remus = remus();
        remus.page = Page::Thread("1".to_string());
        let item = |sent: bool, delivery: &str| json!({"sent": sent, "text": "Hello", "when": "9:05 AM", "delivery": delivery});
        remus.history = Some(("1".to_string(), vec![item(false, ""), item(true, "queued"), item(true, "expired"), item(true, "sent")]));
        let rows = remus.rows();
        assert_eq!(rows.iter().map(|(row, _)| row.detail.as_str()).collect::<Vec<_>>(),
            ["9:05 AM", "9:05 AM · Waiting", "9:05 AM · NOT DELIVERED · Tap to send it again", "9:05 AM · Sent"]);
        assert_eq!(rows.iter().map(|(row, _)| row.style).collect::<Vec<_>>(), [Style::Received, Style::Sent, Style::Sent, Style::Sent]);
        assert_eq!((&rows[1].1, &rows[2].1), (&Item::Nothing, &Item::Again("Hello".to_string())));
        // A very long message is several bubbles, and only the last one says when.
        let long = bubbles(&"word ".repeat(1000), Style::Sent, "9:05 AM", &Item::Nothing);
        assert!(long.len() > 2 && long[0].0.detail == "…" && long.last().unwrap().0.detail == "9:05 AM");
    }

    #[test]
    fn the_address_is_told_while_waiting_for_the_one_it_is_for() {
        let mut remus = remus();
        remus.state["status"] = json!("Something");
        remus.state["session"] = json!({"peer": "1", "connected": false, "address": "10.0.0.2:40123"});
        remus.page = Page::Thread("1".to_string());
        assert!(remus.told().ends_with("10.0.0.2:40123"));
        remus.page = Page::Thread("2".to_string());
        assert_eq!(remus.told(), "Something");
        remus.state["session"]["connected"] = json!(true);
        remus.page = Page::Thread("1".to_string());
        assert_eq!(remus.told(), "Something");
    }

    #[test]
    fn a_conversation_says_when_the_contact_does_not_know_us() {
        let mut remus = remus();
        remus.state["contacts"][0]["unlisted"] = json!(true);
        remus.page = Page::Thread("1".to_string());
        assert!(remus.told().starts_with("Your contact has not saved your code"));
        remus.page = Page::Thread("2".to_string());
        assert_eq!(remus.told(), "");
        for (condition, told) in [("ready", "sealed, at the relay"), ("none", "keeps nothing"), ("unreachable", "cannot be reached"), ("", "up to a day")] {
            remus.state["mailbox"] = json!(condition);
            assert!(remus.while_away().contains(told));
        }
    }

    #[test]
    fn servers_are_tabulas_unless_others_were_entered() {
        let folder = std::env::temp_dir().join(format!("remus-servers-{}", std::process::id()));
        let mut remus = Remus::default();
        remus.load(&folder);
        assert_eq!((remus.relay.as_str(), remus.turn.as_str()), (RELAY, TURN));
        keep(&folder.join("remus"), "servers.json", r#"{"relay": "example.org:1", "turn": "192.0.2.1"}"#).unwrap();
        remus.load(&folder);
        assert_eq!((remus.relay.as_str(), remus.turn.as_str()), ("example.org:1", "192.0.2.1"));
        // What earlier versions saved says nothing of the background. It is on, for those who have an identity.
        assert_eq!((remus.reachable, remus.known), (true, false));
        (remus.reachable, remus.known) = (false, true);
        remus.save().unwrap();
        let mut again = Remus::default();
        again.load(&folder);
        assert_eq!((again.reachable, again.known, again.relay.as_str()), (false, true, "example.org:1"));
        std::fs::remove_dir_all(folder).unwrap();
    }
}
