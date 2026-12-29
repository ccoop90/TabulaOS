//! Tabula Courier: calls, texts, email and contacts in one place.
//!
//! The screens are here; `scripts/courier-service.py` does the work. It runs as long as
//! the shell does, so that calls and texts arrive whatever is on screen.

mod model;

use crate::list::{pointer, Place, Pointer, Row, SlateList, Style};
use crate::service::Service;
use makepad_widgets::makepad_draw::text::selection::Cursor;
use makepad_widgets::*;
use model::{number_key, person, Person, State, Text, Thread};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const TAB_CHOSEN: Vec4 = vec4(236.0 / 255.0, 234.0 / 255.0, 228.0 / 255.0, 1.0);
const TAB_OTHER: Vec4 = vec4(163.0 / 255.0, 168.0 / 255.0, 179.0 / 255.0, 1.0);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Inbox,
    Calls,
    Texts,
    Email,
    People,
}

/// What a file is being chosen for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Purpose {
    Attach,
    AddPeople,
}

#[derive(Clone, Debug, Default, PartialEq)]
enum Page {
    #[default]
    Lists,
    Dial,
    Call,
    NewText,
    Thread { key: String, number: String, name: String },
    Mail(u64),
    Write,
    Pick(PathBuf, Purpose),
    Person(String),
    /// Changing a contact, or adding one.
    Edit(Option<String>),
}

/// What a row of the list stands for.
#[derive(Clone, Debug, PartialEq)]
enum Item {
    Call(String),
    Thread { key: String, number: String, name: String },
    Mail(u64),
    /// Someone's number or address, to fill in.
    Address(String),
    Person(String),
    TextTo(String),
    MailTo(String),
    /// A text that did not get out.
    Retry(u64),
    Folder(PathBuf),
    File(PathBuf),
    Nothing,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Draft {
    to: String,
    subject: String,
    body: String,
    files: Vec<PathBuf>,
}

/// The fields of a contact. A contact can have more numbers; those are kept as they are.
const PERSON_FIELDS: [&[LiveId]; 6] = [
    ids!(person_name),
    ids!(person_phone),
    ids!(person_other_phone),
    ids!(person_email),
    ids!(person_other_email),
    ids!(person_note),
];

/// Something that only the shell can do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wish {
    /// A call or a link needs Courier on screen.
    Show,
    OnlineAccounts,
    OpenFile { path: PathBuf, kind: String },
}

/// How long the first tap on a delete button counts.
const SURE_FOR: Duration = Duration::from_secs(4);

#[derive(Default)]
pub struct Courier {
    service: Service,
    state: State,
    tab: Tab,
    page: Page,
    items: Vec<Item>,
    texts: Vec<Text>,
    dialed: String,
    /// Unfinished texts, by conversation.
    unsent: HashMap<String, String>,
    /// A new text that was left before it was sent: to whom, and what.
    unsent_new: (String, String),
    /// `None` until the address book has answered.
    people: Option<Vec<Person>>,
    people_problem: String,
    /// The open email, once it has arrived.
    mail_body: Option<(u64, String, String)>,
    files: Vec<(String, u64)>,
    /// Files to go with the email being written.
    attached: Vec<PathBuf>,
    /// What is searched for, and the conversations that contain it.
    words: String,
    found: Vec<Thread>,
    /// Writing starts by itself once the page is on screen.
    focus_body: bool,
    /// Deleting takes a second tap, soon after the first and on the same page.
    sure: Option<(Page, Instant)>,
    /// Unsent texts and email as last given to the service, which keeps them.
    kept: Value,
    restored: bool,
    /// The email that the one being written answers.
    reply: Option<u64>,
    /// What Courier filled in. A draft that still looks like this can be replaced.
    filled: Draft,
    account: usize,
    sending: bool,
    keypad: bool,
    notice: String,
    wishes: Vec<Wish>,
    shown_call: Option<String>,
    /// The page to return to after the call.
    before_call: Page,
    /// The Inbox, which lists missed calls too, has been on screen since Home was.
    inbox_shown: bool,
}

fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |time| time.as_secs_f64())
}

fn length(seconds: u64) -> String {
    if seconds >= 3600 {
        format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

fn count(number: u64, one: &str, many: &str) -> Option<String> {
    (number > 0).then(|| format!("{number} {}", if number == 1 { one } else { many }))
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn status(text: &Text) -> String {
    let state = match text.status.as_str() {
        "sending" => " · Sending…",
        "failed" => " · NOT SENT · Tap to try again",
        // The phone stopped before the network answered.
        "unknown" => " · May not have been sent · Tap to send again",
        _ => "",
    };
    format!("{}{state}", text.when)
}

fn file_size(bytes: u64) -> String {
    match bytes {
        0..=999 => format!("{bytes} B"),
        1000..=999_999 => format!("{} KB", bytes.div_ceil(1000)),
        _ => format!("{:.1} MB", bytes as f64 / 1e6),
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from)
}

/// Folders first, and nothing hidden.
fn folder_rows(folder: &Path, purpose: Purpose) -> Result<Vec<(f64, Row, Item)>, String> {
    let entries = std::fs::read_dir(folder)
        .map_err(|error| format!("Cannot open {}: {error}", folder.display()))?;
    let mut found: Vec<_> = entries
        .flatten()
        .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|entry| Some((entry.path(), std::fs::metadata(entry.path()).ok()?)))
        .filter(|(path, about)| {
            let card = path.extension().is_some_and(|end| end.eq_ignore_ascii_case("vcf"));
            about.is_dir() || about.is_file() && (purpose == Purpose::Attach || card)
        })
        .collect();
    found.sort_by_cached_key(|(path, about)| (about.is_file(), file_name(path).to_lowercase()));
    Ok(found
        .into_iter()
        .map(|(path, about)| {
            let row = Row {
                title: file_name(&path),
                detail: if about.is_dir() { "Folder".into() } else { file_size(about.len()) },
                side: if about.is_dir() { "›".into() } else { String::new() },
                style: Style::Plain,
            };
            (0.0, row, if about.is_dir() { Item::Folder(path) } else { Item::File(path) })
        })
        .collect())
}

fn reply_subject(subject: &str) -> String {
    if subject.get(..3).is_some_and(|start| start.eq_ignore_ascii_case("re:")) {
        subject.to_string()
    } else {
        format!("Re: {subject}")
    }
}

fn quoted(name: &str, body: &str) -> String {
    let lines: Vec<_> = body.lines().take(200).map(|line| format!("> {line}")).collect();
    format!("\n\n{name} wrote:\n{}", lines.join("\n"))
}

impl Courier {
    // The connection

    pub fn tick(&mut self, cx: &mut Cx, ui: &WidgetRef, open: bool) {
        if self.sure.is_some() && !self.is_sure() {
            self.sure = None;
            if open {
                self.show_frame(cx, ui);
            }
        }
        // Incoming calls depend on it.
        if let Err(error) = self.service.keep_running("courier-service.py", &[]) {
            log!("mobile-os-shell: {error}");
            self.notice = error;
        }
        if open && self.page == Page::Call {
            self.show_call(cx, ui);
        }
        self.keep_drafts(cx, ui);
    }

    fn is_sure(&self) -> bool {
        self.sure
            .as_ref()
            .is_some_and(|(page, since)| *page == self.page && since.elapsed() < SURE_FOR)
    }

    /// A field can only take the keyboard after it has been drawn.
    pub fn finish_focus(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        if !self.focus_body {
            return;
        }
        if self.page != Page::Write {
            self.focus_body = false;
        } else if ui.widget(cx, ids!(courier_body)).area().rect(cx).size.y > 0.0 {
            self.focus_body = false;
            let input = ui.text_input(cx, ids!(courier_body));
            input.take_key_focus(cx);
            // Above the quoted email.
            input.set_cursor(cx, Cursor { index: 0, prefer_next_row: false }, false);
        }
    }

    /// Hands unsent writing to the service, so that it is there after a restart.
    fn keep_drafts(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        if !self.restored {
            return;
        }
        let mut texts = self.unsent.clone();
        let text = ui.text_input(cx, ids!(courier_text)).text();
        let mut new = self.unsent_new.clone();
        match self.page_beneath() {
            Page::Thread { key, .. } => {
                texts.insert(key.clone(), text);
            }
            Page::NewText => new = (ui.text_input(cx, ids!(courier_number)).text(), text),
            _ => {}
        }
        let new = if new.1.trim().is_empty() {
            Value::Null
        } else {
            json!({"to": new.0, "body": new.1})
        };
        texts.retain(|_, text| !text.trim().is_empty());
        let draft = self.draft(cx, ui);
        let mail = if draft == self.filled {
            Value::Null
        } else {
            json!({"to": draft.to, "subject": draft.subject, "body": draft.body,
                   "files": draft.files, "reply": self.reply})
        };
        let drafts = json!({"texts": texts, "new": new, "mail": mail});
        if drafts != self.kept && self.service.ask(json!({"do": "keep_drafts", "drafts": drafts})).is_ok() {
            self.kept = drafts;
        }
    }

    fn restore_drafts(&mut self, cx: &mut Cx, ui: &WidgetRef, drafts: &Value) {
        if let Some(texts) = drafts["texts"].as_object() {
            self.unsent = texts
                .iter()
                .map(|(key, text)| (key.clone(), text.as_str().unwrap_or_default().to_string()))
                .collect();
        }
        let mail = &drafts["mail"];
        if mail.is_object() {
            let draft = Draft {
                to: model::text(mail, "to"),
                subject: model::text(mail, "subject"),
                body: model::text(mail, "body"),
                files: mail["files"]
                    .as_array()
                    .map(|files| files.iter().filter_map(Value::as_str).map(PathBuf::from).collect())
                    .unwrap_or_default(),
            };
            self.fill(cx, ui, draft, mail["reply"].as_u64());
            // It is the user's writing, not something to replace.
            self.filled = Draft::default();
        }
        if drafts["new"].is_object() {
            self.unsent_new = (model::text(&drafts["new"], "to"), model::text(&drafts["new"], "body"));
        }
    }

    /// The page that is open, or that a call has covered for now.
    fn page_beneath(&self) -> &Page {
        if self.page == Page::Call { &self.before_call } else { &self.page }
    }

    fn ask(&mut self, request: Value) {
        if let Err(error) = self.service.ask(request) {
            self.sending = false;
            self.notice = error;
        }
    }

    pub fn say(&mut self, notice: String) {
        self.notice = notice;
    }

    pub fn take_wishes(&mut self) -> Vec<Wish> {
        std::mem::take(&mut self.wishes)
    }

    /// Follows the service. Returns true if Home's slates have to change too.
    pub fn poll(&mut self, cx: &mut Cx, ui: &WidgetRef, open: bool) -> bool {
        let (events, stopped) = self.service.events();
        if stopped {
            log!("mobile-os-shell: Courier's service stopped");
            self.sending = false;
            self.state.call = None;
            self.follow_call();
            let problem = "Courier is starting again.".to_string();
            self.state.call_problem = problem.clone();
            self.state.text_problem = problem;
        }
        if events.is_empty() && !stopped {
            return false;
        }
        let mut place = Place::Keep;
        for event in &events {
            if self.follow(cx, ui, event) {
                place = Place::End;
            }
        }
        if open {
            self.see_thread();
            self.show(cx, ui, place);
        }
        true
    }

    /// A text that arrives in the open conversation has been read.
    fn see_thread(&mut self) {
        if let Page::Thread { key, number, .. } = &self.page {
            if self.state.threads.iter().any(|thread| thread.key == *key && thread.unread > 0) {
                let request = json!({"do": "read_thread", "number": number});
                self.ask(request);
            }
        }
    }

    /// Returns true if a conversation on screen has grown.
    fn follow(&mut self, cx: &mut Cx, ui: &WidgetRef, event: &Value) -> bool {
        match event["event"].as_str().unwrap_or_default() {
            "drafts" if !self.restored => self.restore_drafts(cx, ui, &event["drafts"]),
            "found" if event["words"] == self.words.as_str() => {
                self.found = model::read_threads(event);
            }
            "file" => {
                self.sending = false;
                let (name, kind) = (model::text(event, "name"), model::text(event, "kind"));
                self.notice = format!("{name} was saved in Downloads.");
                if kind.is_empty() {
                    self.notice.push_str(" No app here opens this kind of file.");
                } else if matches!(self.page, Page::Mail(_)) {
                    let path = PathBuf::from(model::text(event, "path"));
                    self.wishes.push(Wish::OpenFile { path, kind });
                }
            }
            "people" => {
                let people = model::read_people(event);
                self.people_problem = model::text(event, "problem");
                if matches!(&self.page, Page::Person(id) if !people.iter().any(|one| one.id == *id)) {
                    self.page = Page::Lists;
                }
                self.people = Some(people);
            }
            "person_saved" => {
                self.sending = false;
                if matches!(self.page_beneath(), Page::Edit(_)) {
                    self.clear_person(cx, ui);
                    self.turn_to(Page::Person(model::text(event, "id")));
                }
            }
            "person_deleted" => self.sending = false,
            "person_failed" => {
                self.sending = false;
                self.notice = model::text(event, "message");
            }
            "people_added" => {
                self.sending = false;
                self.notice = model::text(event, "note");
            }
            "state" => {
                self.restored = true;
                self.state = State::read(event);
                self.follow_call();
            }
            "thread" => {
                let number = model::text(event, "number");
                // Someone else's text can arrive at the same moment.
                let new_text = matches!(self.page_beneath(), Page::NewText)
                    && self.sending
                    && number_key(&ui.text_input(cx, ids!(courier_number)).text()) == number_key(&number);
                if new_text {
                    // The new text is on its way, so its conversation takes over.
                    self.sending = false;
                    ui.text_input(cx, ids!(courier_text)).set_text(cx, "");
                    self.turn_to(Page::Thread {
                        key: model::text(event, "key"),
                        number,
                        name: model::text(event, "name"),
                    });
                }
                if let Page::Thread { key, .. } = self.page_beneath() {
                    if *key == model::text(event, "key") {
                        let texts = model::read_texts(event);
                        let grown = texts.len() != self.texts.len() || new_text;
                        self.texts = texts;
                        return grown;
                    }
                }
            }
            "mail" => {
                self.mail_body = Some((
                    event["id"].as_u64().unwrap_or(0),
                    model::text(event, "body"),
                    model::text(event, "reply_to"),
                ));
                self.files = model::read_files(event);
            }
            "mail_deleted" => {
                if self.page == Page::Mail(event["id"].as_u64().unwrap_or(0)) {
                    self.page = Page::Lists;
                }
                self.sending = false;
            }
            "mail_sent" => {
                self.sending = false;
                self.fill(cx, ui, Draft::default(), None);
                self.notice = model::text(event, "note");
                if self.page == Page::Write {
                    self.page = Page::Lists;
                }
            }
            "mail_failed" => {
                self.sending = false;
                self.notice = format!("The email was not sent. {}", model::text(event, "message"));
            }
            "problem" => {
                self.sending = false;
                self.notice = model::text(event, "message");
            }
            "open" => {
                self.open_link(cx, ui, event);
                self.wishes.push(Wish::Show);
            }
            _ => {}
        }
        false
    }

    /// Opens a page, or has it wait beneath a call.
    fn turn_to(&mut self, page: Page) {
        if self.page == Page::Call {
            self.before_call = page;
        } else {
            self.page = page;
        }
    }

    /// Whoever has this number in the address book.
    fn known(&self, number: &str) -> Option<&Person> {
        let key = number_key(number);
        self.people.iter().flatten().find(|person| {
            !key.is_empty() && person.phones.iter().any(|one| number_key(&one.value) == key)
        })
    }

    fn follow_call(&mut self) {
        let path = self.state.call.as_ref().map(|call| call.path.clone());
        if path == self.shown_call {
            return;
        }
        if path.is_some() {
            // The Inbox has not shown this call yet, and it may be missed.
            self.inbox_shown = false;
            if self.page != Page::Call {
                self.before_call = std::mem::replace(&mut self.page, Page::Call);
            }
            self.keypad = false;
            self.notice.clear();
            self.wishes.push(Wish::Show);
        } else if self.page == Page::Call {
            // Back to what the call interrupted, such as a half-written text.
            self.page = std::mem::take(&mut self.before_call);
            if matches!(self.page, Page::Lists | Page::Dial) {
                self.page = Page::Lists;
                self.tab = Tab::Calls;
            }
        }
        self.shown_call = path;
    }

    fn open_link(&mut self, cx: &mut Cx, ui: &WidgetRef, event: &Value) {
        if self.page == Page::Call {
            self.notice = "End the call before opening this link.".to_string();
            return;
        }
        let to = model::text(event, "to");
        self.keep_unsent(cx, ui);
        self.notice.clear();
        match event["kind"].as_str().unwrap_or_default() {
            "calls" => {
                self.dialed = to;
                self.page = Page::Dial;
            }
            "messages" => {
                self.new_text(cx, ui, &to, &model::text(event, "body"));
            }
            _ => {
                let draft = Draft {
                    to,
                    subject: model::text(event, "subject"),
                    body: model::text(event, "body"),
                    files: Vec::new(),
                };
                self.write(cx, ui, draft, None);
            }
        }
    }

    // Home

    /// The text of Home's slate: what is new or, when nothing is, what Courier is for.
    pub fn slate(&self) -> String {
        let news: Vec<_> = [
            self.state.call.as_ref().map(|_| "Call in progress".to_string()),
            count(self.state.missed() as u64, "missed call", "missed calls"),
            count(self.state.unread_texts(), "new text", "new texts"),
            count(self.state.unread_mails() as u64, "new email", "new emails"),
        ]
        .into_iter()
        .flatten()
        .collect();
        if news.is_empty() {
            return "COURIER\nCalls, texts, email and contacts".to_string();
        }
        format!("COURIER\n{}", news.join("\n"))
    }

    /// Home is on screen again. Missed calls that the Inbox has shown are not news any more.
    pub fn leave(&mut self) {
        if std::mem::take(&mut self.inbox_shown) && self.state.missed() > 0 {
            self.ask(json!({"do": "see_calls"}));
        }
    }

    pub fn open(&mut self, cx: &mut Cx, ui: &WidgetRef, tab: Option<Tab>) {
        if let Some(tab) = tab {
            self.keep_unsent(cx, ui);
            // A half-written contact is still there when Courier is opened again.
            if !matches!(self.page, Page::Call | Page::Edit(_)) {
                self.page = Page::Lists;
                self.tab = tab;
            }
            self.sure = None;
            self.stop_search(cx, ui);
            self.notice.clear();
            self.ask(json!({"do": "refresh"}));
            self.see_calls();
        }
        self.show(cx, ui, Place::Top);
    }

    /// Returns false if Home is next.
    pub fn back(&mut self, cx: &mut Cx, ui: &WidgetRef) -> bool {
        // A call stays on until it is ended with its own button.
        if matches!(self.page, Page::Lists | Page::Call) {
            return false;
        }
        self.keep_unsent(cx, ui);
        self.page = match &self.page {
            // Up to the home folder, and from there back to where the file is wanted.
            Page::Pick(folder, purpose) => match folder.parent() {
                Some(parent) if *folder != home() => Page::Pick(parent.to_path_buf(), *purpose),
                _ if *purpose == Purpose::Attach => Page::Write,
                _ => Page::Lists,
            },
            Page::Edit(Some(id)) => Page::Person(id.clone()),
            _ => Page::Lists,
        };
        self.sure = None;
        self.notice.clear();
        self.show(cx, ui, Place::Top);
        true
    }

    fn stop_search(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        self.words.clear();
        self.found.clear();
        ui.text_input(cx, ids!(courier_search)).set_text(cx, "");
    }

    fn see_calls(&mut self) {
        if self.tab == Tab::Calls && self.state.missed() > 0 {
            self.ask(json!({"do": "see_calls"}));
        }
    }

    fn keep_unsent(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        if let Page::Thread { key, .. } = &self.page {
            let input = ui.text_input(cx, ids!(courier_text));
            self.unsent.insert(key.clone(), input.text());
            input.set_text(cx, "");
        } else if self.page == Page::NewText {
            let input = ui.text_input(cx, ids!(courier_text));
            self.unsent_new = (ui.text_input(cx, ids!(courier_number)).text(), input.text());
            input.set_text(cx, "");
        }
    }

    // Texts and email

    fn new_text(&mut self, cx: &mut Cx, ui: &WidgetRef, to: &str, body: &str) {
        ui.text_input(cx, ids!(courier_number)).set_text(cx, to);
        ui.text_input(cx, ids!(courier_text)).set_text(cx, body);
        self.page = Page::NewText;
    }

    fn open_thread(&mut self, cx: &mut Cx, ui: &WidgetRef, key: String, number: String, name: String) {
        let unsent = self.unsent.remove(&key).unwrap_or_default();
        ui.text_input(cx, ids!(courier_text)).set_text(cx, &unsent);
        self.texts.clear();
        self.ask(json!({"do": "read_thread", "number": number}));
        self.page = Page::Thread { key, number, name };
    }

    /// Continues the conversation with this number, or starts one.
    fn text_to(&mut self, cx: &mut Cx, ui: &WidgetRef, number: &str) {
        let key = number_key(number);
        let thread = self.state.threads.iter().find(|thread| number_key(&thread.number) == key).cloned();
        match thread {
            Some(thread) => self.open_thread(cx, ui, thread.key, thread.number, thread.name),
            None => self.new_text(cx, ui, number, ""),
        }
    }

    // Contacts

    fn person(&self, id: &str) -> Option<&Person> {
        self.people.iter().flatten().find(|person| person.id == id)
    }

    fn clear_person(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        for field in PERSON_FIELDS {
            ui.text_input(cx, field).set_text(cx, "");
        }
    }

    fn edit_person(&mut self, cx: &mut Cx, ui: &WidgetRef, person: &Person) {
        let value = |addresses: &[model::Address], place: usize| {
            addresses.get(place).map(|one| one.value.clone()).unwrap_or_default()
        };
        // Someone without a name is shown by number, which is not a name to keep.
        let addresses = || person.phones.iter().chain(&person.emails);
        let unnamed = addresses().any(|one| one.value == person.name);
        let values = [
            if unnamed { String::new() } else { person.name.clone() },
            value(&person.phones, 0),
            value(&person.phones, 1),
            value(&person.emails, 0),
            value(&person.emails, 1),
            person.note.clone(),
        ];
        for (field, value) in PERSON_FIELDS.into_iter().zip(values) {
            ui.text_input(cx, field).set_text(cx, &value);
        }
        self.notice.clear();
        self.page = Page::Edit((!person.id.is_empty()).then(|| person.id.clone()));
    }

    fn save_person(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let Page::Edit(id) = self.page.clone() else { return };
        let [name, phone, other_phone, email, other_email, note] =
            PERSON_FIELDS.map(|field| ui.text_input(cx, field).text());
        self.sending = true;
        self.notice.clear();
        self.ask(json!({
            "do": "save_person", "id": id, "name": name, "phones": [phone, other_phone],
            "emails": [email, other_email], "note": note,
        }));
    }

    fn draft(&self, cx: &mut Cx, ui: &WidgetRef) -> Draft {
        Draft {
            to: ui.text_input(cx, ids!(courier_to)).text(),
            subject: ui.text_input(cx, ids!(courier_subject)).text(),
            body: ui.text_input(cx, ids!(courier_body)).text(),
            files: self.attached.clone(),
        }
    }

    fn fill(&mut self, cx: &mut Cx, ui: &WidgetRef, draft: Draft, reply: Option<u64>) {
        ui.text_input(cx, ids!(courier_to)).set_text(cx, &draft.to);
        ui.text_input(cx, ids!(courier_subject)).set_text(cx, &draft.subject);
        ui.text_input(cx, ids!(courier_body)).set_text(cx, &draft.body);
        self.attached = draft.files.clone();
        self.filled = draft;
        self.reply = reply;
    }

    /// Opens the email page. What the user has written there before is not thrown away.
    fn write(&mut self, cx: &mut Cx, ui: &WidgetRef, draft: Draft, reply: Option<u64>) {
        self.page = Page::Write;
        if self.sending || self.draft(cx, ui) != self.filled {
            if draft != Draft::default() {
                self.notice = "You have an unsent email. Send or discard it first.".to_string();
            }
            return;
        }
        self.fill(cx, ui, draft, reply);
    }

    fn send_mail(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let accounts = self.state.accounts.clone().unwrap_or_default();
        let Some((account, _)) = accounts.get(self.account).or(accounts.first()) else {
            self.notice = "Add an email account first.".to_string();
            return;
        };
        let draft = self.draft(cx, ui);
        self.sending = true;
        self.notice.clear();
        self.ask(json!({
            "do": "send_mail", "account": account, "to": draft.to, "subject": draft.subject,
            "body": draft.body, "reply": self.reply, "files": draft.files,
        }));
    }

    fn send_text(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let input = ui.text_input(cx, ids!(courier_text));
        let body = input.text();
        let number = match &self.page {
            Page::Thread { number, .. } => number.clone(),
            _ => ui.text_input(cx, ids!(courier_number)).text(),
        };
        if body.trim().is_empty() {
            return;
        }
        self.notice.clear();
        if matches!(self.page, Page::Thread { .. }) {
            // It appears in the conversation at once, and says there if it fails.
            input.set_text(cx, "");
        } else {
            self.sending = true;
        }
        self.ask(json!({"do": "text", "number": number, "body": body}));
    }

    // Input

    pub fn handle_actions(&mut self, cx: &mut Cx, ui: &WidgetRef, actions: &Actions) {
        let clicked = |cx: &mut Cx, id: &[LiveId]| ui.button(cx, id).clicked(actions);
        let mut place = None;
        if let Some(words) = ui.text_input(cx, ids!(courier_search)).changed(actions) {
            self.words = words;
            self.found.clear();
            self.ask(json!({"do": "search", "words": self.words}));
            place = Some(Place::Top);
        }
        if clicked(cx, ids!(courier_unlock)) {
            self.ask(json!({"do": "unlock"}));
        }
        if clicked(cx, ids!(courier_attach)) && !self.sending {
            self.notice.clear();
            self.page = Page::Pick(home(), Purpose::Attach);
            place = Some(Place::Top);
        }
        if clicked(cx, ids!(courier_add_people)) && !self.sending {
            self.notice.clear();
            let downloads = home().join("Downloads");
            let folder = if downloads.is_dir() { downloads } else { home() };
            self.page = Page::Pick(folder, Purpose::AddPeople);
            place = Some(Place::Top);
        }
        if clicked(cx, ids!(courier_new_person)) {
            self.edit_person(cx, ui, &Person::default());
            place = Some(Place::Top);
        }
        if clicked(cx, ids!(courier_edit_person)) {
            let number = match &self.page {
                Page::Thread { number, .. } => Some(number.clone()),
                Page::Dial => Some(self.dialed.clone()),
                _ => None,
            };
            let person = match (&self.page, number) {
                (Page::Person(id), _) => self.person(id).cloned(),
                (_, Some(value)) => Some(Person {
                    phones: vec![model::Address { value, ..Default::default() }],
                    ..Default::default()
                }),
                _ => None,
            };
            if let Some(person) = person {
                self.keep_unsent(cx, ui);
                self.edit_person(cx, ui, &person);
                place = Some(Place::Top);
            }
        }
        if clicked(cx, ids!(courier_cancel_person)) && !self.sending {
            self.back(cx, ui);
        }
        if clicked(cx, ids!(courier_save_person)) && !self.sending {
            self.save_person(cx, ui);
            place = Some(Place::Keep);
        }
        if clicked(cx, ids!(courier_clear_calls)) {
            if self.is_sure() {
                self.ask(json!({"do": "clear_calls"}));
                self.sure = None;
            } else {
                self.sure = Some((self.page.clone(), Instant::now()));
            }
            place = Some(Place::Keep);
        }
        if clicked(cx, ids!(courier_delete_thread)) && !self.sending {
            if let Page::Person(id) = &self.page {
                if self.is_sure() {
                    let request = json!({"do": "delete_person", "id": id});
                    self.sure = None;
                    self.sending = true;
                    self.notice.clear();
                    self.ask(request);
                } else {
                    self.sure = Some((self.page.clone(), Instant::now()));
                }
                place = Some(Place::Keep);
            }
            if let Page::Thread { key, number, .. } = &self.page {
                if !self.is_sure() {
                    self.sure = Some((self.page.clone(), Instant::now()));
                } else {
                    self.sure = None;
                    let (key, request) = (key.clone(), json!({"do": "delete_thread", "number": number}));
                    self.ask(request);
                    ui.text_input(cx, ids!(courier_text)).set_text(cx, "");
                    self.unsent.remove(&key);
                    self.page = Page::Lists;
                }
                place = Some(Place::Keep);
            }
        }
        for (id, tab) in [
            (ids!(courier_tab_inbox), Tab::Inbox),
            (ids!(courier_tab_calls), Tab::Calls),
            (ids!(courier_tab_texts), Tab::Texts),
            (ids!(courier_tab_email), Tab::Email),
            (ids!(courier_tab_people), Tab::People),
        ] {
            if clicked(cx, id) {
                self.tab = tab;
                self.sure = None;
                self.notice.clear();
                self.see_calls();
                place = Some(Place::Top);
            }
        }
        if clicked(cx, ids!(courier_back)) {
            self.back(cx, ui);
        }
        if clicked(cx, ids!(courier_new_call)) {
            self.dialed.clear();
            self.notice.clear();
            self.page = Page::Dial;
            place = Some(Place::Top);
        }
        if clicked(cx, ids!(courier_new_text)) {
            self.notice.clear();
            let (to, body) = std::mem::take(&mut self.unsent_new);
            self.new_text(cx, ui, &to, &body);
            place = Some(Place::Top);
        }
        if clicked(cx, ids!(courier_new_mail)) {
            self.notice.clear();
            self.write(cx, ui, Draft::default(), None);
            place = Some(Place::Top);
        }
        if clicked(cx, ids!(courier_accounts)) {
            self.wishes.push(Wish::OnlineAccounts);
        }
        for (id, key) in [
            (ids!(key_1), "1"), (ids!(key_2), "2"), (ids!(key_3), "3"),
            (ids!(key_4), "4"), (ids!(key_5), "5"), (ids!(key_6), "6"),
            (ids!(key_7), "7"), (ids!(key_8), "8"), (ids!(key_9), "9"),
            (ids!(key_star), "*"), (ids!(key_0), "0"), (ids!(key_hash), "#"),
        ] {
            if clicked(cx, id) {
                if let (Page::Call, Some(call)) = (&self.page, &self.state.call) {
                    let request = json!({"do": "tone", "path": call.path, "tone": key});
                    self.ask(request);
                } else {
                    self.dialed.push_str(key);
                }
                place = Some(Place::Keep);
            }
        }
        if clicked(cx, ids!(courier_plus)) && !self.dialed.contains('+') {
            self.dialed.insert(0, '+');
            place = Some(Place::Keep);
        }
        if clicked(cx, ids!(courier_erase)) {
            self.dialed.pop();
            place = Some(Place::Keep);
        }
        if clicked(cx, ids!(courier_dial)) && !self.dialed.is_empty() {
            self.notice.clear();
            self.ask(json!({"do": "dial", "number": self.dialed}));
            place = Some(Place::Keep);
        }
        if let Some(call) = self.state.call.clone() {
            for (id, action) in [
                (ids!(courier_answer), "answer"),
                (ids!(courier_hang_up), "hang_up"),
            ] {
                if clicked(cx, id) {
                    self.notice.clear();
                    self.ask(json!({"do": action, "path": call.path}));
                }
            }
            for (id, action, on) in [
                (ids!(courier_mute), "mute", call.muted),
                (ids!(courier_speaker), "speaker", call.speaker),
            ] {
                if clicked(cx, id) {
                    self.notice.clear();
                    self.ask(json!({"do": action, "on": !on}));
                }
            }
            if clicked(cx, ids!(courier_keypad_toggle)) {
                self.keypad = !self.keypad;
                place = Some(Place::Keep);
            }
        }
        if clicked(cx, ids!(courier_send_text)) && !self.sending {
            self.send_text(cx, ui);
            place = Some(Place::Keep);
        }
        if clicked(cx, ids!(courier_call_person)) {
            if let Page::Thread { number, .. } = &self.page {
                self.dialed = number.clone();
                self.keep_unsent(cx, ui);
                self.page = Page::Dial;
                place = Some(Place::Top);
            }
        }
        if clicked(cx, ids!(courier_reply)) {
            if let (Page::Mail(id), Some((opened, body, to))) = (&self.page, self.mail_body.clone()) {
                if let Some(mail) = self.state.mails.iter().find(|mail| mail.id == *id && opened == *id) {
                    let (account, id) = (mail.account.clone(), mail.id);
                    let draft = Draft {
                        to,
                        subject: reply_subject(&mail.subject),
                        body: quoted(&mail.name, &body),
                        files: Vec::new(),
                    };
                    let accounts = self.state.accounts.as_deref().unwrap_or_default();
                    self.account = accounts.iter().position(|(one, _)| *one == account).unwrap_or(0);
                    self.notice.clear();
                    self.write(cx, ui, draft, Some(id));
                    self.focus_body = self.notice.is_empty();
                    place = Some(Place::Top);
                }
            }
        }
        if clicked(cx, ids!(courier_delete)) && !self.sending {
            if let Page::Mail(id) = self.page {
                self.sending = true;
                self.notice.clear();
                self.ask(json!({"do": "delete_mail", "id": id}));
                place = Some(Place::Keep);
            }
        }
        if clicked(cx, ids!(courier_from)) {
            let accounts = self.state.accounts.as_ref().map_or(0, Vec::len);
            self.account = (self.account + 1) % accounts.max(1);
            place = Some(Place::Keep);
        }
        if clicked(cx, ids!(courier_discard)) && !self.sending {
            self.fill(cx, ui, Draft::default(), None);
            self.notice.clear();
            self.page = Page::Lists;
            place = Some(Place::Top);
        }
        if clicked(cx, ids!(courier_send_mail)) && !self.sending {
            self.send_mail(cx, ui);
            place = Some(Place::Keep);
        }
        for id in [ids!(courier_number), ids!(courier_to)] {
            if ui.text_input(cx, id).changed(actions).is_some() {
                place = Some(Place::Top);
            }
        }
        if let Some(place) = place {
            self.show(cx, ui, place);
        }
    }

    /// Follows taps on the list, after the widgets have seen the finger.
    pub fn handle_pointer(&mut self, cx: &mut Cx, ui: &WidgetRef, event: &Event) {
        if !matches!(pointer(event), Some(Pointer::Up(_))) {
            return;
        }
        let file = ui
            .widget(cx, ids!(courier_files))
            .borrow_mut::<SlateList>()
            .and_then(|mut list| list.take_tap());
        if let Some(place) = file.filter(|_| !self.sending) {
            match self.page {
                Page::Write if place < self.attached.len() => {
                    self.attached.remove(place);
                }
                Page::Mail(id) if place < self.files.len() => {
                    self.sending = true;
                    self.notice = "Getting the attachment…".to_string();
                    self.ask(json!({"do": "open_file", "id": id, "place": place}));
                }
                _ => {}
            }
            self.show(cx, ui, Place::Keep);
            return;
        }
        let tapped = ui
            .widget(cx, ids!(courier_list))
            .borrow_mut::<SlateList>()
            .and_then(|mut list| list.take_tap());
        let Some(item) = tapped.and_then(|index| self.items.get(index).cloned()) else {
            return;
        };
        self.notice.clear();
        match item {
            // Only the dial page calls, so that a stray tap cannot.
            Item::Call(number) => {
                self.dialed = number;
                self.page = Page::Dial;
            }
            Item::Thread { key, number, name } => self.open_thread(cx, ui, key, number, name),
            Item::Mail(id) => {
                self.mail_body = None;
                self.files.clear();
                self.page = Page::Mail(id);
                self.ask(json!({"do": "open_mail", "id": id}));
            }
            Item::Person(id) => self.page = Page::Person(id),
            Item::TextTo(number) => self.text_to(cx, ui, &number),
            Item::MailTo(to) => self.write(cx, ui, Draft { to, ..Default::default() }, None),
            Item::Address(value) => {
                let field = if self.page == Page::Write { ids!(courier_to) } else { ids!(courier_number) };
                ui.text_input(cx, field).set_text(cx, &value);
            }
            Item::Retry(id) => {
                self.ask(json!({"do": "retry_text", "id": id}));
                self.show(cx, ui, Place::Keep);
                return;
            }
            Item::Folder(path) => {
                if let Page::Pick(_, purpose) = self.page {
                    self.page = Page::Pick(path, purpose);
                }
            }
            Item::File(path) if matches!(self.page, Page::Pick(_, Purpose::AddPeople)) => {
                self.sending = true;
                self.notice = "Adding contacts…".to_string();
                self.page = Page::Lists;
                self.ask(json!({"do": "add_people", "file": path}));
            }
            Item::File(path) => {
                if !self.attached.contains(&path) {
                    self.attached.push(path);
                }
                self.page = Page::Write;
            }
            Item::Nothing => return,
        }
        self.show(cx, ui, Place::Top);
    }

    // Drawing

    fn show(&mut self, cx: &mut Cx, ui: &WidgetRef, place: Place) {
        self.show_frame(cx, ui);
        self.show_list(cx, ui, place);
        self.show_files(cx, ui);
        match self.page {
            Page::Call => self.show_call(cx, ui),
            Page::Mail(id) => self.show_mail(cx, ui, id),
            _ => {}
        }
        ui.widget(cx, ids!(courier_panel)).redraw(cx);
    }

    fn show_frame(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        for (id, tab) in [
            (ids!(courier_tab_inbox), Tab::Inbox),
            (ids!(courier_tab_calls), Tab::Calls),
            (ids!(courier_tab_texts), Tab::Texts),
            (ids!(courier_tab_email), Tab::Email),
            (ids!(courier_tab_people), Tab::People),
        ] {
            let mut button = ui.widget(cx, id);
            let chosen = if self.tab == tab { 1.0f32 } else { 0.0 };
            let ink = if self.tab == tab { TAB_CHOSEN } else { TAB_OTHER };
            script_apply_eval!(cx, button, {
                draw_bg.chosen: #(chosen),
                draw_text.color: #(ink),
                draw_text.color_hover: #(ink)
            });
        }
        let lists = self.page == Page::Lists;
        let writing = self.page == Page::Write;
        let texting = matches!(self.page, Page::NewText | Page::Thread { .. });
        let thread = matches!(self.page, Page::Thread { .. });
        let calling = self.page == Page::Call;
        let in_mail = matches!(self.page, Page::Mail(_));
        let inbox = self.tab == Tab::Inbox;
        let editing = matches!(self.page, Page::Edit(_));
        let own_person = match &self.page {
            Page::Person(id) => self.person(id).is_some_and(|person| person.editable),
            _ => false,
        };
        // Someone who is not in the address book yet can be added from here.
        let stranger = match &self.page {
            Page::Dial => Some(&self.dialed),
            Page::Thread { number, .. } => Some(number),
            _ => None,
        }
        .is_some_and(|number| {
            number_key(number).len() >= 3
                && !number.chars().any(char::is_alphabetic)
                && self.known(number).is_none()
        });
        for (id, visible) in [
            (ids!(courier_tabs), lists),
            (ids!(courier_back), !lists && !calling),
            (ids!(courier_call_person), thread),
            (ids!(courier_delete_thread), thread || own_person),
            (ids!(courier_edit_person), stranger || own_person),
            (ids!(courier_person), editing),
            (ids!(courier_person_actions), editing),
            (ids!(courier_new_person), self.tab == Tab::People),
            (ids!(courier_add_people), self.tab == Tab::People),
            (ids!(courier_search_box), lists),
            (ids!(courier_unlock_box), lists && self.state.keyring_locked
                && matches!(self.tab, Tab::Inbox | Tab::Email)),
            (ids!(courier_clear_calls), self.tab == Tab::Calls && !self.state.calls.is_empty()),
            (ids!(courier_actions), lists),
            (ids!(courier_new_call), inbox || self.tab == Tab::Calls),
            (ids!(courier_new_text), inbox || self.tab == Tab::Texts),
            (ids!(courier_new_mail), inbox || self.tab == Tab::Email),
            (ids!(courier_number_box), self.page == Page::NewText),
            (ids!(courier_text_row), texting),
            (ids!(courier_dialed), self.page == Page::Dial),
            (ids!(courier_dial_row), self.page == Page::Dial),
            (ids!(courier_keys), self.page == Page::Dial || calling && self.keypad),
            (ids!(courier_call), calling),
            (ids!(courier_call_end), calling),
            (ids!(courier_mail), in_mail),
            (ids!(courier_mail_actions), in_mail),
            (ids!(courier_write), writing),
            (ids!(courier_write_actions), writing),
        ] {
            ui.widget(cx, id).set_visible(cx, visible);
        }
        let back = match &self.page {
            Page::Dial => "←  New call".to_string(),
            Page::NewText => "←  New text (SMS)".to_string(),
            Page::Thread { number, name, .. } => format!("←  {}", person(name, number)),
            Page::Mail(_) => "←  Email".to_string(),
            Page::Pick(_, Purpose::AddPeople) => "←  Choose a contact file (.vcf)".to_string(),
            Page::Pick(folder, _) if *folder == home() => "←  Attach a file".to_string(),
            Page::Pick(folder, _) => format!("←  {}", file_name(folder)),
            Page::Person(id) => {
                format!("←  {}", self.person(id).map_or("Contact", |person| person.name.as_str()))
            }
            Page::Edit(Some(_)) => "←  Edit contact".to_string(),
            Page::Edit(None) => "←  New contact".to_string(),
            _ if self.reply.is_some() => "←  Reply".to_string(),
            _ => "←  New email".to_string(),
        };
        ui.button(cx, ids!(courier_back)).set_text(cx, &back);
        ui.button(cx, ids!(courier_edit_person)).set_text(cx, if own_person { "EDIT" } else { "ADD" });
        ui.button(cx, ids!(courier_save_person))
            .set_text(cx, if self.sending { "SAVING…" } else { "SAVE" });
        ui.label(cx, ids!(courier_dialed)).set_text(cx, &self.dialed_text());
        ui.button(cx, ids!(courier_send_mail))
            .set_text(cx, if self.sending { "SENDING…" } else { "SEND" });
        for id in [ids!(courier_delete_thread), ids!(courier_clear_calls)] {
            ui.button(cx, id).set_text(cx, match (self.is_sure(), id == ids!(courier_clear_calls)) {
                (true, _) => "SURE?",
                (false, true) => "CLEAR LIST",
                (false, false) => "DELETE",
            });
        }
        let unsent = self.draft(cx, ui) != self.filled;
        ui.button(cx, ids!(courier_new_mail))
            .set_text(cx, if unsent { "UNSENT EMAIL" } else { "+ EMAIL" });
        let accounts = self.state.accounts.as_deref().unwrap_or_default();
        let from = accounts.get(self.account).or(accounts.first());
        ui.button(cx, ids!(courier_from)).set_text(cx, &match from {
            Some((_, address)) if accounts.len() > 1 => format!("From {address}  ›"),
            Some((_, address)) => format!("From {address}"),
            None => "No email account".to_string(),
        });
        let notice = self.notice_text();
        ui.label(cx, ids!(courier_notice)).set_text(cx, &notice);
        ui.widget(cx, ids!(courier_notice)).set_visible(cx, !notice.is_empty());
        ui.label(cx, ids!(courier_summary)).set_text(cx, &self.summary());
    }

    fn dialed_text(&self) -> String {
        let name = self.known(&self.dialed).map(|one| format!("\n{}", one.name)).unwrap_or_default();
        if self.dialed.is_empty() { "Enter a number".to_string() } else { format!("{}{name}", self.dialed) }
    }

    /// What has just gone wrong, or else what cannot work on this page now.
    fn notice_text(&self) -> String {
        if !self.notice.is_empty() {
            return self.notice.clone();
        }
        let state = &self.state;
        match (&self.page, self.tab) {
            (Page::Dial, _) | (Page::Lists, Tab::Calls) if !state.call_problem.is_empty() => {
                format!("{} You cannot make calls, including emergency calls.", state.call_problem)
            }
            (Page::NewText | Page::Thread { .. }, _) | (Page::Lists, Tab::Texts) => {
                state.text_problem.clone()
            }
            (Page::Lists, Tab::Email) if state.keyring_locked => {
                "Email is not checked while the keyring is locked.".to_string()
            }
            (Page::Lists, Tab::Email) => state.mail_problem.clone(),
            (Page::Lists, Tab::People) => self.people_problem.clone(),
            (Page::Lists, Tab::Inbox) if !state.call_problem.is_empty() => {
                format!("{} Calls and texts will not arrive.", state.call_problem)
            }
            _ => String::new(),
        }
    }

    fn summary(&self) -> String {
        let parts: Vec<_> = [
            count(self.state.missed() as u64, "missed", "missed"),
            count(self.state.unread_texts() + self.state.unread_mails() as u64, "unread", "unread"),
        ]
        .into_iter()
        .flatten()
        .collect();
        parts.join(" · ")
    }

    fn call_rows(&self) -> Vec<(f64, Row, Item)> {
        self.state
            .calls
            .iter()
            .map(|call| {
                let what = match (call.incoming, call.answered) {
                    (true, true) => format!("Incoming call · {}", length(call.seconds)),
                    (true, false) if call.seen => "Unanswered call".to_string(),
                    (true, false) => "Missed call".to_string(),
                    (false, true) => format!("Outgoing call · {}", length(call.seconds)),
                    (false, false) => "Outgoing call · No answer".to_string(),
                };
                let row = Row {
                    title: person(&call.name, &call.number).to_string(),
                    detail: what,
                    side: call.when.clone(),
                    style: if call.seen { Style::Plain } else { Style::Marked },
                };
                (call.at, row, Item::Call(call.number.clone()))
            })
            .collect()
    }

    fn thread_rows(&self) -> Vec<(f64, Row, Item)> {
        let words = self.words.trim().to_lowercase();
        let found = &self.found;
        let threads = self.state.threads.iter().filter(|thread| {
            words.is_empty()
                || (thread.name.to_lowercase().contains(&words) || thread.number.contains(&words))
                    && !found.iter().any(|other| other.key == thread.key)
        });
        found
            .iter()
            .chain(threads)
            .map(|thread| {
                let failed = if thread.status == "failed" { "NOT SENT: " } else { "" };
                let own = if thread.incoming { "" } else { "You: " };
                let row = Row {
                    title: person(&thread.name, &thread.number).to_string(),
                    detail: format!("{failed}{own}{}", one_line(&thread.body)),
                    side: thread.when.clone(),
                    style: if thread.unread > 0 { Style::Marked } else { Style::Plain },
                };
                let item = Item::Thread {
                    key: thread.key.clone(),
                    number: thread.number.clone(),
                    name: thread.name.clone(),
                };
                (thread.at, row, item)
            })
            .collect()
    }

    fn mail_rows(&self) -> Vec<(f64, Row, Item)> {
        self.state
            .mails
            .iter()
            .map(|mail| {
                let row = Row {
                    title: mail.name.clone(),
                    detail: mail.subject.clone(),
                    side: mail.when.clone(),
                    style: if mail.seen { Style::Plain } else { Style::Marked },
                };
                (mail.at, row, Item::Mail(mail.id))
            })
            .collect()
    }

    fn people_rows(&self) -> Vec<(f64, Row, Item)> {
        let words = self.words.trim().to_lowercase();
        self.people
            .iter()
            .flatten()
            .filter(|person| person.contains(&words))
            .map(|person| {
                let detail = person.phones.iter().chain(&person.emails).find(|one| one.value != person.name);
                let row = Row {
                    title: person.name.clone(),
                    detail: detail.map(|one| one.value.clone()).unwrap_or_default(),
                    ..Default::default()
                };
                (0.0, row, Item::Person(person.id.clone()))
            })
            .collect()
    }

    /// Everything that can be done with one person.
    fn person_rows(&self, id: &str) -> Vec<(f64, Row, Item)> {
        let Some(person) = self.person(id) else { return Vec::new() };
        let row = |what: &str, one: &model::Address| Row {
            title: format!("{what} {}", one.value),
            detail: one.label.clone(),
            side: "›".to_string(),
            style: Style::Plain,
        };
        let mut rows = Vec::new();
        for one in &person.phones {
            rows.push((0.0, row("Call", one), Item::Call(one.value.clone())));
            rows.push((0.0, row("Text", one), Item::TextTo(one.value.clone())));
        }
        for one in &person.emails {
            rows.push((0.0, row("Email", one), Item::MailTo(one.value.clone())));
        }
        if !person.note.trim().is_empty() {
            let note = Row {
                title: person.note.trim().to_string(),
                detail: "Note".to_string(),
                side: String::new(),
                style: Style::Received,
            };
            rows.push((0.0, note, Item::Nothing));
        }
        rows
    }

    fn show_list(&mut self, cx: &mut Cx, ui: &WidgetRef, place: Place) {
        let people = |typed: String, phones: bool| {
            model::matching(self.people.as_deref().unwrap_or_default(), &typed, phones)
                .take(50)
                .map(|(person, one)| {
                    let row = Row {
                        title: person.name.clone(),
                        detail: one.value.clone(),
                        side: one.label.clone(),
                        ..Default::default()
                    };
                    (0.0, row, Item::Address(one.value.clone()))
                })
                .collect::<Vec<_>>()
        };
        let mut pick_error = match &self.page {
            Page::Pick(_, Purpose::AddPeople) => "There are no contact files (.vcf) in this folder.",
            _ => "This folder is empty.",
        }
        .to_string();
        let rows: Vec<(f64, Row, Item)> = match &self.page {
            Page::Lists => {
                self.inbox_shown |= self.tab == Tab::Inbox;
                let mut rows = Vec::new();
                if matches!(self.tab, Tab::Inbox | Tab::Calls) {
                    rows.extend(self.call_rows());
                }
                if matches!(self.tab, Tab::Inbox | Tab::Texts) {
                    rows.extend(self.thread_rows());
                }
                if matches!(self.tab, Tab::Inbox | Tab::Email) {
                    rows.extend(self.mail_rows());
                }
                let words = self.words.trim().to_lowercase();
                if self.tab == Tab::People || self.tab == Tab::Inbox && !words.is_empty() {
                    rows.extend(self.people_rows());
                }
                rows.retain(|(_, row, item)| {
                    // The service has looked through whole conversations.
                    words.is_empty()
                        || matches!(item, Item::Thread { .. } | Item::Person(_))
                        || row.title.to_lowercase().contains(&words)
                        || row.detail.to_lowercase().contains(&words)
                });
                rows.sort_by(|one, other| other.0.total_cmp(&one.0));
                rows
            }
            Page::Thread { .. } => self
                .texts
                .iter()
                .map(|text| {
                    let row = Row {
                        title: text.body.clone(),
                        detail: status(text),
                        side: String::new(),
                        style: if text.incoming { Style::Received } else { Style::Sent },
                    };
                    let item = match text.status.as_str() {
                        "failed" | "unknown" => Item::Retry(text.id),
                        _ => Item::Nothing,
                    };
                    (0.0, row, item)
                })
                .collect(),
            Page::NewText => people(ui.text_input(cx, ids!(courier_number)).text(), true),
            Page::Write => {
                let to = ui.text_input(cx, ids!(courier_to));
                // The list takes room from the email, so it is there only while it helps.
                if to.key_focus(cx) && !to.text().is_empty() {
                    people(to.text(), false)
                } else {
                    Vec::new()
                }
            }
            Page::Person(id) => self.person_rows(id),
            Page::Pick(folder, purpose) => folder_rows(folder, *purpose).unwrap_or_else(|error| {
                pick_error = error;
                Vec::new()
            }),
            _ => Vec::new(),
        };
        let empty = rows.is_empty();
        let (rows, items): (Vec<_>, Vec<_>) =
            rows.into_iter().map(|(_, row, item)| (row, item)).unzip();
        self.items = items;
        if let Some(mut list) = ui.widget(cx, ids!(courier_list)).borrow_mut::<SlateList>() {
            list.set_rows(cx, rows, place);
        }
        let writing = self.page == Page::Write;
        let has_list = matches!(self.page, Page::Lists | Page::Thread { .. } | Page::NewText | Page::Pick(..) | Page::Person(_));
        ui.widget(cx, ids!(courier_list)).set_visible(cx, !empty);
        ui.widget(cx, ids!(courier_body_box)).set_visible(cx, writing && empty);
        ui.widget(cx, ids!(courier_empty)).set_visible(cx, has_list && empty);
        let no_accounts = self.state.accounts.as_ref().is_some_and(Vec::is_empty);
        let offer = self.page == Page::Lists && self.tab == Tab::Email && no_accounts;
        ui.widget(cx, ids!(courier_accounts)).set_visible(cx, offer);
        ui.label(cx, ids!(courier_empty_text)).set_text(cx, match (&self.page, self.tab) {
            (Page::NewText, _) | (Page::Thread { .. }, _) => "",
            (Page::Pick(..), _) => &pick_error,
            (Page::Person(_), _) => "This contact has no number or email address.",
            _ if !self.words.trim().is_empty() => "Nothing was found.",
            (_, Tab::Inbox) => "Nothing here yet.\n\nCalls, texts and email arrive here together.",
            (_, Tab::Calls) => "No calls yet.",
            (_, Tab::Texts) => "No texts yet.\n\nTexts are sent as SMS. RCS chats and picture messages are not supported.",
            (_, Tab::People) if self.people.is_none() => "Looking for contacts…",
            (_, Tab::People) => "No contacts yet.\n\nIMPORT adds the people of a .vcf file, which Android and iPhones can export.",
            (_, Tab::Email) if offer => "No email account yet.\n\nAccounts are added in Online accounts, which keeps your sign-in. Courier itself does not store passwords.",
            (_, Tab::Email) if self.state.accounts.is_none() => "Looking for email…",
            _ => "The inbox is empty.",
        });
    }

    /// The files of the email that is open or being written.
    fn show_files(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let row = |title: String, detail: String, side: &str| Row {
            title,
            detail,
            side: side.to_string(),
            style: Style::Plain,
        };
        let rows: Vec<Row> = match self.page {
            Page::Mail(id) if self.mail_body.as_ref().is_some_and(|(opened, ..)| *opened == id) => self
                .files
                .iter()
                .map(|(name, size)| row(name.clone(), file_size(*size), "OPEN"))
                .collect(),
            Page::Write => self
                .attached
                .iter()
                .map(|path| {
                    let size = std::fs::metadata(path).map(|about| file_size(about.len()));
                    row(file_name(path), size.unwrap_or_else(|_| "This file is gone".into()), "REMOVE")
                })
                .collect(),
            _ => Vec::new(),
        };
        let mut area = ui.widget(cx, ids!(courier_files_box));
        area.set_visible(cx, !rows.is_empty());
        // More than two scroll, with half of the third to show it.
        let height = (rows.len() as f64 * 64.0).min(160.0);
        script_apply_eval!(cx, area, {height: #(height)});
        if let Some(mut list) = ui.widget(cx, ids!(courier_files)).borrow_mut::<SlateList>() {
            list.set_rows(cx, rows, Place::Keep);
        }
    }

    fn show_call(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let Some(call) = &self.state.call else { return };
        let incoming = call.state == "incoming";
        ui.label(cx, ids!(courier_call_name))
            .set_text(cx, if call.number.is_empty() && call.name.is_empty() {
                "Unknown number"
            } else {
                person(&call.name, &call.number)
            });
        ui.label(cx, ids!(courier_call_number))
            .set_text(cx, if call.name.is_empty() { "" } else { &call.number });
        let state = match (call.state.as_str(), call.answered) {
            ("incoming", _) => "Incoming call".to_string(),
            ("held", _) => "On hold".to_string(),
            (_, Some(answered)) => length((now() - answered).max(0.0) as u64),
            ("ringing", _) => "Ringing…".to_string(),
            _ => "Calling…".to_string(),
        };
        ui.label(cx, ids!(courier_call_state)).set_text(cx, &state);
        ui.button(cx, ids!(courier_mute))
            .set_text(cx, if call.muted { "MUTE\nON" } else { "MUTE\nOFF" });
        ui.button(cx, ids!(courier_speaker))
            .set_text(cx, if call.speaker { "SPEAKER\nON" } else { "SPEAKER\nOFF" });
        ui.button(cx, ids!(courier_keypad_toggle))
            .set_text(cx, if self.keypad { "HIDE\nKEYPAD" } else { "KEYPAD\n1 2 3" });
        ui.button(cx, ids!(courier_hang_up))
            .set_text(cx, if incoming { "DECLINE" } else { "END CALL" });
        ui.widget(cx, ids!(courier_answer)).set_visible(cx, incoming);
        ui.widget(cx, ids!(courier_call_tools)).set_visible(cx, !incoming);
    }

    fn show_mail(&mut self, cx: &mut Cx, ui: &WidgetRef, id: u64) {
        if let Some(mail) = self.state.mails.iter().find(|mail| mail.id == id) {
            ui.label(cx, ids!(courier_mail_subject)).set_text(cx, &mail.subject);
            // A name can be anything, so the address is always next to it.
            ui.label(cx, ids!(courier_mail_from))
                .set_text(cx, &format!("{}\n{} · {}", mail.name, mail.address, mail.when));
        }
        let body = match &self.mail_body {
            Some((opened, body, _)) if *opened == id => body.as_str(),
            _ if self.notice.is_empty() => "Opening…",
            _ => "",
        };
        ui.label(cx, ids!(courier_mail_body)).set_text(cx, body);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_slate_says_what_is_new_or_what_courier_is_for() {
        let mut courier = Courier::default();
        assert_eq!(courier.slate(), "COURIER\nCalls, texts, email and contacts");
        courier.state = State::read(&json!({
            "calls": [{"seen": 0}], "threads": [{"unread": 2}], "mails": [{"seen": 0}]
        }));
        assert_eq!(courier.slate(), "COURIER\n1 missed call\n2 new texts\n1 new email");
        courier.state = State::read(&json!({"call": {"path": "/1", "state": "active"}}));
        assert_eq!(courier.slate(), "COURIER\nCall in progress");
    }

    #[test]
    fn missed_calls_are_seen_once_the_inbox_that_showed_them_is_left() {
        let mut courier = Courier::default();
        courier.state = State::read(&json!({"calls": [{"seen": 0}]}));
        // Without a running service, asking it for something leaves a notice.
        courier.leave();
        assert_eq!(courier.notice, "");
        courier.inbox_shown = true;
        courier.leave();
        assert_ne!(courier.notice, "");
        assert!(!courier.inbox_shown);
        // A call that comes later is news again, even if a conversation covers the Inbox.
        courier.notice.clear();
        courier.inbox_shown = true;
        courier.page = Page::Thread { key: "1".into(), number: "1".into(), name: String::new() };
        for value in [json!({"call": {"path": "/1", "state": "incoming"}}), json!({"calls": [{"seen": 0}]})] {
            courier.state = State::read(&value);
            courier.follow_call();
        }
        courier.leave();
        assert_eq!(courier.notice, "");
    }

    #[test]
    fn a_call_takes_the_screen_once_and_gives_it_back() {
        let mut courier = Courier { tab: Tab::Email, ..Default::default() };
        let ringing = json!({"call": {"path": "/1", "state": "incoming"}});
        courier.state = State::read(&ringing);
        courier.follow_call();
        assert_eq!((courier.page.clone(), courier.take_wishes()), (Page::Call, vec![Wish::Show]));
        // The user may look at something else during the call.
        courier.follow_call();
        assert!(courier.take_wishes().is_empty());
        courier.state = State::default();
        courier.follow_call();
        assert_eq!((courier.page, courier.tab), (Page::Lists, Tab::Calls));
    }

    #[test]
    fn missing_modem_is_said_where_calls_are_made() {
        let mut courier = Courier::default();
        courier.state.call_problem = "No cellular modem was found.".into();
        courier.page = Page::Dial;
        assert!(courier.notice_text().contains("emergency"));
        courier.page = Page::Write;
        assert_eq!(courier.notice_text(), "");
    }

    #[test]
    fn search_looks_in_names_and_uses_what_the_service_found_in_texts() {
        let mut courier = Courier::default();
        courier.state = State::read(&json!({"threads": [
            {"key": "1", "name": "Dana", "body": "newest"}, {"key": "2", "name": "Lee", "body": "newest"},
            {"key": "3", "name": "Danilo", "body": "newest"}]}));
        courier.words = "Dan".into();
        courier.found = model::read_threads(&json!({"threads": [
            {"key": "2", "name": "Lee", "body": "ask Dana"}, {"key": "1", "name": "Dana", "body": "Dan here"}]}));
        let rows: Vec<_> = courier.thread_rows().into_iter().map(|(_, row, _)| (row.title, row.detail)).collect();
        assert_eq!(rows.len(), 3);
        assert!(rows.contains(&("Lee".into(), "You: ask Dana".into())));
        assert!(rows.contains(&("Danilo".into(), "You: newest".into())));
    }

    #[test]
    fn folders_come_first_and_hidden_files_not_at_all() {
        let folder = std::env::temp_dir().join(format!("courier-pick-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("Zoo")).unwrap();
        for name in ["b.txt", "A.pdf", ".secret"] {
            std::fs::write(folder.join(name), b"12345").unwrap();
        }
        std::fs::write(folder.join("People.VCF"), b"12345").unwrap();
        let cards = folder_rows(&folder, Purpose::AddPeople).unwrap();
        let names: Vec<_> = cards.iter().map(|(_, row, _)| row.title.as_str()).collect();
        assert_eq!(names, ["Zoo", "People.VCF"]);
        std::fs::remove_file(folder.join("People.VCF")).unwrap();
        let rows = folder_rows(&folder, Purpose::Attach).unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
        let names: Vec<_> = rows.iter().map(|(_, row, _)| row.title.as_str()).collect();
        assert_eq!(names, ["Zoo", "A.pdf", "b.txt"]);
        assert_eq!(rows[1].1.detail, "5 B");
        assert!(folder_rows(&folder, Purpose::Attach).is_err());
        assert_eq!((file_size(1200), file_size(2_500_000)), ("2 KB".into(), "2.5 MB".into()));
    }

    #[test]
    fn replies_are_quoted_and_named_once() {
        assert_eq!(reply_subject("Hike"), "Re: Hike");
        assert_eq!(reply_subject("RE: Hike"), "RE: Hike");
        assert_eq!(reply_subject("né"), "Re: né");
        assert_eq!(quoted("Dana", "a\nb"), "\n\nDana wrote:\n> a\n> b");
    }

    #[test]
    fn deleting_needs_a_second_tap_soon_and_on_the_same_page() {
        let mut courier = Courier::default();
        assert!(!courier.is_sure());
        courier.sure = Some((Page::Lists, Instant::now()));
        assert!(courier.is_sure());
        courier.page = Page::Dial;
        assert!(!courier.is_sure());
        courier.page = Page::Lists;
        courier.sure = Instant::now().checked_sub(SURE_FOR).map(|then| (Page::Lists, then));
        assert!(!courier.is_sure());
    }

    #[test]
    fn numbers_are_matched_like_the_service_does() {
        assert_eq!(number_key("+1 (555) 010-0142"), "5550100142");
        assert_eq!(number_key("911"), "911");
    }

    #[test]
    fn a_call_returns_to_the_text_it_interrupted() {
        let thread = Page::Thread { key: "1".into(), number: "1".into(), name: String::new() };
        let mut courier = Courier { page: thread.clone(), ..Default::default() };
        courier.state = State::read(&json!({"call": {"path": "/1", "state": "incoming"}}));
        courier.follow_call();
        assert_eq!((&courier.page, courier.page_beneath()), (&Page::Call, &thread));
        // A second caller must not take the place of the text.
        courier.state = State::read(&json!({"call": {"path": "/2", "state": "incoming"}}));
        courier.follow_call();
        courier.state = State::default();
        courier.follow_call();
        assert_eq!(courier.page, thread);
    }

    #[test]
    fn a_person_offers_what_can_be_done() {
        let mut courier = Courier::default();
        courier.people = Some(model::read_people(&json!({"people": [
            {"id": "b 1", "name": "Dana", "phones": [{"value": "+1 555 010 0142", "label": "Work"}],
             "emails": [{"value": "d@x"}], "note": "Climbs"},
            {"id": "b 2", "name": "555-0199", "phones": [{"value": "555-0199"}]}]})));
        let titles: Vec<_> = courier.person_rows("b 1").into_iter().map(|(_, row, _)| row.title).collect();
        assert_eq!(titles, ["Call +1 555 010 0142", "Text +1 555 010 0142", "Email d@x", "Climbs"]);
        assert_eq!(courier.known("5550100142").map(|one| one.name.as_str()), Some("Dana"));
        assert!(courier.known("").is_none() && courier.known("142").is_none());
        let shown = |courier: &Courier| {
            courier.people_rows().into_iter().map(|(_, row, _)| (row.title, row.detail)).collect::<Vec<_>>()
        };
        assert_eq!(shown(&courier)[1], ("555-0199".into(), String::new()));
        courier.words = "0100142".into();
        assert_eq!(shown(&courier), [("Dana".into(), "+1 555 010 0142".into())]);
    }
}
