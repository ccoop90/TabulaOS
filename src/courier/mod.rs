//! Tabula Courier: calls, texts, email and contacts in one place.
//!
//! The screens are here; `scripts/courier-service.py` does the work. It runs as long as
//! the shell does, so that calls and texts arrive whatever is on screen.

mod model;

use crate::list::{choose_tab, pieces, pointer, shorten, show_note, Picture, Place, Pointer, Row, SlateList, Style};
use crate::service::Service;
use makepad_widgets::makepad_draw::text::selection::Cursor;
use makepad_widgets::*;
use model::{is_dialable, number_key, person, NewTexts, Person, State, Text, Thread};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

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

/// What the service does for the user, who has to wait for it before asking for more of the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Task {
    /// Saving, deleting or adding contacts.
    Contacts,
    /// Deleting an email, or getting a file from it.
    Mailbox,
    /// Taking a text. It is sent after that, while another can be written.
    Text,
    /// Sending an email. Only `mail_sent` or `mail_failed` ends this.
    Mail,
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

const CALL_FIRST: &str = "End the call first, and then try again.";

/// How long the first tap on a delete button counts.
const SURE_FOR: Duration = Duration::from_secs(4);

/// The pictures of the open email.
#[derive(Default)]
struct Pictures {
    /// Whether it has any, as far as is known.
    some: bool,
    /// Those of this sender are loaded without asking.
    always: bool,
    loading: bool,
    /// The text with a mark for each of them, once they have been loaded.
    text: Option<String>,
}

/// Cuts a text at its marks for pictures, which are a number between two of these signs.
fn between_pictures(text: &str) -> Vec<Result<&str, usize>> {
    let mut parts = Vec::new();
    for (place, part) in text.split('\u{fffc}').enumerate() {
        match part.parse() {
            Ok(number) if place % 2 == 1 => parts.push(Err(number)),
            _ if part.trim().is_empty() => {}
            _ => parts.push(Ok(part.trim_matches('\n'))),
        }
    }
    parts
}

#[derive(Default)]
pub struct Courier {
    /// A field that waits for the cursor, as its page was opened to write into it.
    wants_keyboard: Option<&'static [LiveId]>,
    service: Service,
    state: State,
    tab: Tab,
    page: Page,
    items: Vec<Item>,
    /// What the list shows, up to which text.
    listed: (Page, Tab, Option<u64>),
    texts: Vec<Text>,
    dialed: String,
    /// Unfinished texts, by conversation.
    unsent: HashMap<String, String>,
    unsent_new: NewTexts,
    /// `None` until the address book has answered.
    people: Option<Vec<Person>>,
    people_problem: String,
    /// The open email, once it has arrived.
    mail_body: Option<(u64, String, String)>,
    pictures: Pictures,
    /// An email that could not be opened, and why.
    unopened: Option<(u64, String)>,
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
    /// The account it goes out from, or nothing for the first one.
    account: String,
    waiting: Vec<Task>,
    keypad: bool,
    notice: String,
    /// The notice came while something else was on screen.
    unseen: bool,
    /// What Home says about an email that did not get out meanwhile.
    mail_news: &'static str,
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

/// One bubble, or several for a very long text, of which the last one tells when it came.
fn text_rows(text: &Text) -> Vec<(f64, Row, Item)> {
    let style = if text.incoming { Style::Received } else { Style::Sent };
    let item = match text.status.as_str() {
        "failed" | "unknown" => Item::Retry(text.id),
        _ => Item::Nothing,
    };
    let body = pieces(&text.body);
    let last = body.len() - 1;
    let row = |(place, piece): (usize, &str)| {
        let detail = if place == last { status(text) } else { "…".to_string() };
        (0.0, Row { title: piece.to_string(), detail, side: String::new(), style }, item.clone())
    };
    body.into_iter().enumerate().map(row).collect()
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
        // The service cannot be told a name that is no text.
        .filter(|entry| entry.file_name().to_str().is_some_and(|name| !name.starts_with('.')))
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

/// The email under an answer to it. The input lays all of it out for every letter that is typed.
fn quoted(name: &str, body: &str) -> String {
    let lines: Vec<_> = shorten(body, 4000).lines().map(|line| format!("> {line}")).collect();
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

    /// The field of a page that was opened to write into. It gets the cursor and the keyboard by itself.
    pub fn take_wants_keyboard(&mut self) -> Option<&'static [LiveId]> {
        self.wants_keyboard.take()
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
            Page::NewText => new.keep(ui.text_input(cx, ids!(courier_number)).text(), text),
            _ => {}
        }
        let (new, older) = new.split();
        texts.retain(|_, text| !text.trim().is_empty());
        let draft = self.draft(cx, ui);
        let mail = if draft == self.filled {
            Value::Null
        } else {
            json!({"to": draft.to, "subject": draft.subject, "body": draft.body,
                   "files": draft.files, "reply": self.reply, "account": self.account})
        };
        let drafts = json!({"texts": texts, "new": new, "older": older, "mail": mail});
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
            self.account = model::text(mail, "account");
            // It is the user's writing, not something to replace.
            self.filled = Draft::default();
        }
        self.unsent_new = NewTexts::read(drafts);
    }

    /// The page that is open, or that a call has covered for now.
    fn page_beneath(&self) -> &Page {
        if self.page == Page::Call { &self.before_call } else { &self.page }
    }

    /// Returns false, and says why, if the service cannot be asked.
    fn ask(&mut self, request: Value) -> bool {
        match self.service.ask(request) {
            Ok(()) => true,
            Err(error) => {
                self.notice = error;
                false
            }
        }
    }

    /// Asks for something that the user has to wait for.
    fn start(&mut self, task: Task, request: Value) -> bool {
        self.notice.clear();
        let asked = self.ask(request);
        if asked {
            self.waiting.push(task);
        }
        asked
    }

    fn end(&mut self, task: Task) {
        self.waiting.retain(|one| *one != task);
    }

    fn waits(&self, task: Task) -> bool {
        self.waiting.contains(&task)
    }

    pub fn say(&mut self, notice: String) {
        self.notice = notice;
    }

    /// Makes room for the next notice, unless nobody can have seen this one.
    fn clear_notice(&mut self) {
        if !self.unseen {
            self.notice.clear();
        }
    }

    /// Something went wrong or was done while Courier was not on screen.
    fn announce(&mut self) {
        self.unseen = true;
        // Without the service, it is only said when Courier is opened again.
        let _ = self.service.ask(json!({"do": "notify", "body": self.notice}));
    }

    pub fn take_wishes(&mut self) -> Vec<Wish> {
        std::mem::take(&mut self.wishes)
    }

    /// Follows the service. Returns true if Home's slates have to change too.
    pub fn use_zone(&mut self, zone: &str) {
        self.service.tell_zone(zone);
    }

    pub fn poll(&mut self, cx: &mut Cx, ui: &WidgetRef, open: bool) -> bool {
        let (events, stopped) = self.service.events();
        let pictures = self.service.take_data();
        if events.is_empty() && pictures.is_none() && !stopped {
            return false;
        }
        for event in &events {
            let notice = self.notice.clone();
            self.follow(cx, ui, event, open);
            if !open && !self.notice.is_empty() && self.notice != notice {
                self.announce();
            }
        }
        if let Some((event, points)) = pictures {
            self.take_pictures(cx, ui, &event, &points);
        }
        if stopped {
            log!("mobile-os-shell: Courier's service stopped");
            self.service_stopped(open);
        }
        if open {
            self.see_thread();
            self.show(cx, ui, Place::Keep);
        }
        true
    }

    fn take_pictures(&mut self, cx: &mut Cx, ui: &WidgetRef, event: &Value, points: &[u8]) {
        if !matches!(self.page_beneath(), Page::Mail(id) if event["id"] == *id) {
            return;
        }
        self.pictures.loading = false;
        if let Some(problem) = event["problem"].as_str() {
            self.notice = format!("The images could not be loaded. {problem}");
            return;
        }
        let mut points = points.chunks_exact(4).map(|point| u32::from_le_bytes([point[0], point[1], point[2], point[3]]));
        let about = event["pictures"].as_array().map_or(&[][..], Vec::as_slice);
        let pictures: Vec<_> = about
            .iter()
            .map(|one| {
                let number = |key: &str| one[key].as_u64().map(|number| number as usize).filter(|number| *number > 0);
                let (width, height) = (number("width")?, number("height")?);
                let shown = number("shown").unwrap_or(width) as f64;
                let data: Vec<u32> = points.by_ref().take(width * height).collect();
                let format = TextureFormat::VecBGRAu8_32 { width, height, data: Some(data), updated: TextureUpdated::Full };
                Some(Picture { texture: Texture::new_with_format(cx, format), size: dvec2(shown, shown * height as f64 / width as f64) })
            })
            .collect();
        self.notice = match event["missing"].as_u64() {
            _ if pictures.is_empty() => "This email has no images.".to_string(),
            Some(missing) => count(missing, "image", "images").map_or(String::new(), |lost| format!("{lost} could not be loaded.")),
            None => String::new(),
        };
        self.pictures.some = !pictures.is_empty();
        self.pictures.text = self.pictures.some.then(|| {
            let lost = (0..pictures.len()).filter(|number| pictures[*number].is_none());
            lost.fold(model::text(event, "body"), |text, number| text.replace(&format!("\u{fffc}{number}\u{fffc}"), ""))
        });
        if let Some(mut list) = ui.widget(cx, ids!(courier_list)).borrow_mut::<SlateList>() {
            list.set_pictures(cx, pictures);
        }
    }

    fn service_stopped(&mut self, open: bool) {
        self.unseen |= !open && !self.waiting.is_empty();
        if self.waits(Task::Mail) {
            let message = "Courier had to start again while it was sending your email. \
                           It may have arrived, so ask before you send it again.";
            self.mail_failed(message.to_string(), true, open);
        } else if !self.waiting.is_empty() {
            self.notice = "Courier had to start again. Please try once more.".to_string();
        }
        self.waiting.clear();
        if let Page::Mail(id) = *self.page_beneath() {
            // If it was being opened, it will not come any more.
            self.unopened = Some((id, "Courier had to start again.".to_string()));
        }
        self.state.call = None;
        self.follow_call();
        let problem = "Courier is starting again.".to_string();
        self.state.call_problem = problem.clone();
        self.state.tries_emergencies = false;
        self.state.text_problem = problem;
    }

    /// `unsure` if the email may have arrived after all.
    fn mail_failed(&mut self, message: String, unsure: bool, open: bool) {
        self.end(Task::Mail);
        self.notice = if unsure { message } else { format!("The email was not sent. {message}") };
        if !open {
            self.mail_news = if unsure { "Email not confirmed" } else { "Email not sent" };
        }
    }

    /// The service has saved a text, so it need not be where it was written any more.
    fn text_taken(&mut self, cx: &mut Cx, ui: &WidgetRef, event: &Value) {
        self.end(Task::Text);
        let [key, number, name, body] =
            ["key", "number", "name", "body"].map(|field| model::text(event, field));
        let input = ui.text_input(cx, ids!(courier_text));
        let here = match self.page_beneath() {
            Page::Thread { key: open, .. } => *open == key,
            page => *page == Page::NewText,
        };
        if here && input.text() == body {
            input.set_text(cx, "");
            if *self.page_beneath() == Page::NewText {
                // Its conversation takes over.
                self.texts.clear();
                self.turn_to(Page::Thread { key, number, name });
            }
        } else {
            // The page was left in the same moment.
            self.unsent.retain(|open, text| *open != key || *text != body);
            self.unsent_new.forget(&number, &body);
        }
    }

    /// A text that arrives in the open conversation has been read, and one that failed there seen.
    fn see_thread(&mut self) {
        if let Page::Thread { key, number, .. } = &self.page {
            let news = |thread: &Thread| thread.key == *key && thread.unread + thread.unsent > 0;
            if self.state.threads.iter().any(news) {
                let request = json!({"do": "read_thread", "number": number});
                self.ask(request);
            }
        }
    }

    /// `open` if Courier is on screen.
    fn follow(&mut self, cx: &mut Cx, ui: &WidgetRef, event: &Value, open: bool) {
        match event["event"].as_str().unwrap_or_default() {
            "drafts" if !self.restored => self.restore_drafts(cx, ui, &event["drafts"]),
            "found" if event["words"] == self.words.as_str() => {
                self.found = model::read_threads(event);
            }
            "file" => {
                self.end(Task::Mailbox);
                let (name, kind) = (model::text(event, "name"), model::text(event, "kind"));
                self.notice = format!("{name} was saved in Downloads.");
                if kind.is_empty() {
                    self.notice.push_str(" No app here opens this kind of file.");
                } else if open && matches!(self.page, Page::Mail(id) if event["mail"] == id) {
                    // Whoever has gone on to something else must not be taken away from it.
                    let path = PathBuf::from(model::text(event, "path"));
                    self.wishes.push(Wish::OpenFile { path, kind });
                }
            }
            "people" => {
                let people = model::read_people(event);
                self.people_problem = model::text(event, "problem");
                if matches!(self.page_beneath(), Page::Person(id) if !people.iter().any(|one| one.id == *id)) {
                    self.turn_to(Page::Lists);
                }
                self.people = Some(people);
            }
            "person_saved" => {
                self.end(Task::Contacts);
                if matches!(self.page_beneath(), Page::Edit(_)) {
                    self.clear_person(cx, ui);
                    self.turn_to(Page::Person(model::text(event, "id")));
                }
            }
            "person_deleted" => self.end(Task::Contacts),
            "person_failed" => {
                self.end(Task::Contacts);
                self.notice = model::text(event, "message");
            }
            "people_added" => {
                self.end(Task::Contacts);
                self.notice = model::text(event, "note");
            }
            "state" => {
                self.restored = true;
                self.state = State::read(event);
                self.follow_call();
            }
            "text_taken" => self.text_taken(cx, ui, event),
            "thread" => {
                if matches!(self.page_beneath(), Page::Thread { key, .. } if event["key"] == key.as_str()) {
                    self.texts = model::read_texts(event);
                }
            }
            "mail" => {
                let id = event["id"].as_u64().unwrap_or(0);
                // The user may have gone on to another one while this was on its way.
                if *self.page_beneath() == Page::Mail(id) {
                    self.mail_body =
                        Some((id, model::text(event, "body"), model::text(event, "reply_to")));
                    self.files = model::read_files(event);
                    self.pictures = Pictures {
                        some: event["pictures"] == true,
                        always: event["always"] == true,
                        loading: event["loading"] == true,
                        text: None,
                    };
                }
            }
            "mail_unopened" => {
                self.unopened = Some((event["id"].as_u64().unwrap_or(0), model::text(event, "message")));
            }
            "mail_deleted" => {
                self.end(Task::Mailbox);
                if *self.page_beneath() == Page::Mail(event["id"].as_u64().unwrap_or(0)) {
                    self.turn_to(Page::Lists);
                }
            }
            "mail_sent" => {
                self.end(Task::Mail);
                self.fill(cx, ui, Draft::default(), None);
                self.notice = model::text(event, "note");
                self.mail_news = "";
                if *self.page_beneath() == Page::Write {
                    self.turn_to(Page::Lists);
                }
            }
            "mail_failed" => {
                self.mail_failed(model::text(event, "message"), event["unsure"] == true, open);
            }
            "problem" => {
                // An email that is on its way must not be sent again.
                self.waiting.retain(|task| *task == Task::Mail);
                self.notice = model::text(event, "message");
            }
            "open" => {
                self.open_link(cx, ui, event);
                self.wishes.push(Wish::Show);
            }
            _ => {}
        }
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
            self.clear_notice();
            self.wishes.push(Wish::Show);
        } else if self.page == Page::Call {
            if self.notice == CALL_FIRST {
                self.notice.clear();
            }
            // Back to what the call interrupted, such as a half-written text.
            self.page = std::mem::take(&mut self.before_call);
            if matches!(self.page, Page::Lists | Page::Dial) {
                self.page = Page::Lists;
                self.tab = Tab::Calls;
            }
        }
        self.shown_call = path;
    }

    /// Says why the page on screen has to stay, if it has to.
    fn is_busy(&mut self) -> bool {
        match self.page {
            Page::Call => self.notice = CALL_FIRST.to_string(),
            Page::Edit(_) => self.notice = "Save this contact or go back first, and then try again.".to_string(),
            _ => return false,
        }
        true
    }

    fn open_link(&mut self, cx: &mut Cx, ui: &WidgetRef, event: &Value) {
        if self.is_busy() {
            return;
        }
        let to = model::text(event, "to");
        self.keep_unsent(cx, ui);
        self.clear_notice();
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
            count(self.state.unsent_texts(), "text not sent", "texts not sent"),
            (!self.mail_news.is_empty()).then(|| self.mail_news.to_string()),
            count(self.state.unread_texts(), "new text", "new texts"),
            count(self.state.unread_mails() as u64, "new email", "new emails"),
        ]
        .into_iter()
        .flatten()
        .collect();
        if news.is_empty() {
            return "COURIER\nCalls, texts,\nemail and contacts".to_string();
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
            self.clear_notice();
            self.ask(json!({"do": "refresh"}));
            self.see_calls();
        }
        self.unseen = false;
        self.mail_news = "";
        self.show(cx, ui, if tab.is_some() { Place::Top } else { Place::Keep });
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
            self.unsent_new.keep(ui.text_input(cx, ids!(courier_number)).text(), input.text());
            input.set_text(cx, "");
        }
    }

    // Texts and email

    /// Without words, it goes on with those that were left unsent for this number.
    fn new_text(&mut self, cx: &mut Cx, ui: &WidgetRef, to: &str, body: &str) {
        let left = if body.is_empty() { self.unsent_new.take_for(to) } else { None };
        ui.text_input(cx, ids!(courier_number)).set_text(cx, to);
        ui.text_input(cx, ids!(courier_text)).set_text(cx, left.as_deref().unwrap_or(body));
        self.wants_keyboard = Some(if to.is_empty() { ids!(courier_number) } else { ids!(courier_text) });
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
        self.wants_keyboard = person.name.is_empty().then_some(ids!(person_name));
        self.page = Page::Edit((!person.id.is_empty()).then(|| person.id.clone()));
    }

    fn save_person(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let Page::Edit(id) = self.page.clone() else { return };
        let [name, phone, other_phone, email, other_email, note] =
            PERSON_FIELDS.map(|field| ui.text_input(cx, field).text());
        self.start(Task::Contacts, json!({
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
        self.account.clear();
    }

    /// Opens the email page. What the user has written there before is not thrown away.
    fn write(&mut self, cx: &mut Cx, ui: &WidgetRef, draft: Draft, reply: Option<u64>) {
        self.page = Page::Write;
        if self.waits(Task::Mail) || self.draft(cx, ui) != self.filled {
            if draft != Draft::default() {
                self.notice = "You have an unsent email. Send or discard it first.".to_string();
            }
            return;
        }
        self.wants_keyboard = draft.to.is_empty().then_some(ids!(courier_to));
        self.fill(cx, ui, draft, reply);
    }

    /// Adds a file to the email being written, or starts one with it.
    pub fn attach(&mut self, cx: &mut Cx, ui: &WidgetRef, file: PathBuf) {
        if self.is_busy() {
            return;
        }
        self.page = Page::Write;
        if self.waits(Task::Mail) {
            self.notice = "Wait until the last email has been sent, then attach the file.".to_string();
        } else if file.to_str().is_none() {
            self.notice = "Give this file another name first. The one it has cannot be sent.".to_string();
        } else {
            self.notice.clear();
            if self.draft(cx, ui) == self.filled {
                // It must not go into an untouched answer to someone else.
                self.fill(cx, ui, Draft::default(), None);
            } else {
                self.notice = "It was added to the email that you had begun.".to_string();
            }
            if !self.attached.contains(&file) {
                self.attached.push(file);
            }
        }
        self.show(cx, ui, Place::Keep);
    }

    /// The account that the email being written goes out from.
    fn from(&self) -> Option<&(String, String)> {
        let accounts = self.state.accounts.as_deref()?;
        accounts.iter().find(|(id, _)| *id == self.account).or(accounts.first())
    }

    fn send_mail(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let Some((account, _)) = self.from() else {
            self.notice = "Add an email account first.".to_string();
            return;
        };
        let draft = self.draft(cx, ui);
        let request = json!({
            "do": "send_mail", "account": account, "to": draft.to, "subject": draft.subject,
            "body": draft.body, "reply": self.reply, "files": draft.files,
        });
        self.start(Task::Mail, request);
    }

    fn send_text(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        // It stays in its field until the service has saved it.
        let body = ui.text_input(cx, ids!(courier_text)).text();
        let number = match &self.page {
            Page::Thread { number, .. } => number.clone(),
            _ => ui.text_input(cx, ids!(courier_number)).text(),
        };
        if !body.trim().is_empty() {
            self.start(Task::Text, json!({"do": "text", "number": number, "body": body}));
        }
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
        if clicked(cx, ids!(courier_attach)) && !self.waits(Task::Mail) {
            self.notice.clear();
            self.page = Page::Pick(home(), Purpose::Attach);
            place = Some(Place::Top);
        }
        if clicked(cx, ids!(courier_add_people)) && !self.waits(Task::Contacts) {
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
        if clicked(cx, ids!(courier_cancel_person)) && !self.waits(Task::Contacts) {
            self.back(cx, ui);
        }
        if clicked(cx, ids!(courier_save_person)) && !self.waits(Task::Contacts) {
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
        if clicked(cx, ids!(courier_delete_thread)) {
            if let Page::Person(id) = &self.page {
                if self.waits(Task::Contacts) {
                    // One after the other.
                } else if self.is_sure() {
                    let request = json!({"do": "delete_person", "id": id});
                    self.sure = None;
                    self.start(Task::Contacts, request);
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
            let (to, body) = self.unsent_new.take().unwrap_or_default();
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
        if clicked(cx, ids!(courier_send_text)) && !self.waits(Task::Text) {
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
                    self.notice.clear();
                    self.write(cx, ui, draft, Some(id));
                    if self.notice.is_empty() {
                        self.account = account;
                        self.focus_body = true;
                    }
                    place = Some(Place::Top);
                }
            }
        }
        if clicked(cx, ids!(courier_delete)) && !self.waits(Task::Mailbox) {
            if let Page::Mail(id) = self.page {
                self.start(Task::Mailbox, json!({"do": "delete_mail", "id": id}));
                place = Some(Place::Keep);
            }
        }
        if clicked(cx, ids!(courier_pictures)) && !self.pictures.loading {
            if let Page::Mail(id) = self.page {
                if self.pictures.text.is_some() {
                    let always = !self.pictures.always;
                    if self.ask(json!({"do": "always_pictures", "id": id, "on": always})) {
                        self.pictures.always = always;
                        self.notice = if always { "Images from this sender now load by themselves.".into() } else { "You are asked before images from this sender load.".into() };
                    }
                } else if self.ask(json!({"do": "load_pictures", "id": id})) {
                    self.pictures.loading = true;
                    self.notice.clear();
                }
                place = Some(Place::Keep);
            }
        }
        if clicked(cx, ids!(courier_from)) {
            let accounts = self.state.accounts.as_deref().unwrap_or_default();
            let current = accounts.iter().position(|account| Some(account) == self.from()).unwrap_or(0);
            if let Some((next, _)) = accounts.get(current + 1).or(accounts.first()) {
                self.account = next.clone();
            }
            place = Some(Place::Keep);
        }
        if clicked(cx, ids!(courier_discard)) && !self.waits(Task::Mail) {
            self.fill(cx, ui, Draft::default(), None);
            self.notice.clear();
            self.page = Page::Lists;
            place = Some(Place::Top);
        }
        if clicked(cx, ids!(courier_send_mail)) && !self.waits(Task::Mail) {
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
        if let Some(place) = file {
            match self.page {
                Page::Write if place < self.attached.len() && !self.waits(Task::Mail) => {
                    self.attached.remove(place);
                }
                Page::Mail(id) if place < self.files.len() && !self.waits(Task::Mailbox) => {
                    if self.start(Task::Mailbox, json!({"do": "open_file", "id": id, "place": place})) {
                        self.notice = "Getting the attachment…".to_string();
                    }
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
        let item = tapped.and_then(|index| self.items.get(index).cloned()).unwrap_or(Item::Nothing);
        if item != Item::Nothing {
            self.notice.clear();
        }
        match item {
            // Only the dial page calls, so that a stray tap cannot.
            Item::Call(number) => {
                self.dialed = number;
                self.page = Page::Dial;
            }
            Item::Thread { key, number, name } => self.open_thread(cx, ui, key, number, name),
            Item::Mail(id) => {
                self.mail_body = None;
                self.pictures = Pictures::default();
                if let Some(mut list) = ui.widget(cx, ids!(courier_list)).borrow_mut::<SlateList>() {
                    // They are large.
                    list.set_pictures(cx, Vec::new());
                }
                self.unopened = None;
                self.files.clear();
                self.page = Page::Mail(id);
                if !self.ask(json!({"do": "open_mail", "id": id})) {
                    self.unopened = Some((id, std::mem::take(&mut self.notice)));
                }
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
                self.page = Page::Lists;
                if self.start(Task::Contacts, json!({"do": "add_people", "file": path})) {
                    self.notice = "Adding contacts…".to_string();
                }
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
        if self.page == Page::Call {
            self.show_call(cx, ui);
        }
        ui.button(cx, ids!(courier_pictures)).set_text(cx, match &self.pictures {
            Pictures { loading: true, .. } => "LOADING…",
            Pictures { text: None, .. } => "LOAD IMAGES",
            Pictures { always: true, .. } => "ASK FIRST",
            _ => "ALWAYS LOAD",
        });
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
            choose_tab(cx, ui, id, self.tab == tab);
        }
        let lists = self.page == Page::Lists;
        let writing = self.page == Page::Write;
        let texting = matches!(self.page, Page::NewText | Page::Thread { .. });
        let thread = matches!(self.page, Page::Thread { .. });
        let answerable = !matches!(&self.page, Page::Thread { number, .. } if !is_dialable(number));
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
            (ids!(courier_call_person), thread && answerable),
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
            (ids!(courier_text_row), texting && answerable),
            (ids!(courier_dialed), self.page == Page::Dial),
            (ids!(courier_dial_row), self.page == Page::Dial),
            (ids!(courier_keys), self.page == Page::Dial || calling && self.keypad),
            (ids!(courier_call), calling),
            (ids!(courier_call_end), calling),
            (ids!(courier_mail_actions), in_mail),
            (ids!(courier_pictures), in_mail && self.pictures.some),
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
            .set_text(cx, if self.waits(Task::Contacts) { "SAVING…" } else { "SAVE" });
        ui.label(cx, ids!(courier_dialed)).set_text(cx, &self.dialed_text());
        ui.button(cx, ids!(courier_send_mail))
            .set_text(cx, if self.waits(Task::Mail) { "SENDING…" } else { "SEND" });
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
        ui.button(cx, ids!(courier_new_text))
            .set_text(cx, if self.unsent_new.is_empty() { "+ TEXT" } else { "UNSENT TEXT" });
        let several = self.state.accounts.as_ref().is_some_and(|accounts| accounts.len() > 1);
        ui.button(cx, ids!(courier_from)).set_text(cx, &match self.from() {
            Some((_, address)) if several => format!("From {address}  ›"),
            Some((_, address)) => format!("From {address}"),
            None => "No email account".to_string(),
        });
        show_note(cx, ui, ids!(courier_notice), &self.notice_text());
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
                let emergencies = if state.tries_emergencies {
                    "Only emergency calls can be tried, and they may fail."
                } else {
                    "You cannot make calls, including emergency calls."
                };
                format!("{} {emergencies}", state.call_problem)
            }
            (Page::Thread { number, .. }, _) if !is_dialable(number) => {
                "This sender has no number, so you cannot answer.".to_string()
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
                    (true, true) => format!("Incoming call · {}", format_clock(call.seconds as f64)),
                    (true, false) if call.seen => "Unanswered call".to_string(),
                    (true, false) => "Missed call".to_string(),
                    (false, true) => format!("Outgoing call · {}", format_clock(call.seconds as f64)),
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
                    style: if thread.unread + thread.unsent > 0 { Style::Marked } else { Style::Plain },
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
            Page::Thread { .. } => self.texts.iter().flat_map(text_rows).collect(),
            Page::Mail(id) => self.letter_rows(*id),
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
        if let Some(place) = self.place(place) {
            if let Some(mut list) = ui.widget(cx, ids!(courier_list)).borrow_mut::<SlateList>() {
                list.set_rows(cx, rows, place);
            }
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
            (_, Tab::Email) if offer => "No email account yet.\n\nAccounts are added in Settings. Courier itself does not store passwords.",
            (_, Tab::Email) if self.state.accounts.is_none() => "Looking for email…",
            _ => "The inbox is empty.",
        });
    }

    /// Where the list has to stand. A conversation is shown from its end and everything else from its
    /// top. What was there before stays where it is, unless a text was added. Beneath a call, the list
    /// is not touched at all.
    fn place(&mut self, place: Place) -> Option<Place> {
        if self.page == Page::Call {
            return None;
        }
        let listed = (self.page.clone(), self.tab, self.texts.last().map(|text| text.id));
        let same = self.listed == listed;
        self.listed = listed;
        Some(match self.page {
            _ if same && place == Place::Keep => Place::Keep,
            Page::Thread { .. } => Place::End,
            _ => Place::Top,
        })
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
            (_, Some(answered)) => format_clock(now() - answered),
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

    fn letter_rows(&self, id: u64) -> Vec<(f64, Row, Item)> {
        let row = |style, title, item| (0.0, Row { title, style, ..Default::default() }, item);
        let mut rows = Vec::new();
        if let Some(mail) = self.state.mails.iter().find(|mail| mail.id == id) {
            rows.push(row(Style::Subject, mail.subject.clone(), Item::Nothing));
            // A name can be anything, so the address is always next to it.
            let sender = format!("{}\n{} · {}", mail.name, mail.address, mail.when);
            rows.push(row(Style::Sender, sender, Item::Nothing));
        }
        match (&self.mail_body, &self.unopened) {
            (Some((opened, body, _)), _) if *opened == id => {
                for part in between_pictures(self.pictures.text.as_ref().unwrap_or(body)) {
                    match part {
                        Ok(text) => rows.extend(pieces(text).into_iter().map(|piece| row(Style::Lines, piece.to_string(), Item::Nothing))),
                        Err(number) => rows.push(row(Style::Picture(number), String::new(), Item::Nothing)),
                    }
                }
            }
            (_, Some((unopened, reason))) if *unopened == id => {
                let text = format!("This email could not be opened. {reason}\n\nTap here to try again.");
                rows.push(row(Style::Lines, text, Item::Mail(id)));
            }
            _ => rows.push(row(Style::Lines, "Opening…".to_string(), Item::Nothing)),
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_email_is_cut_where_its_pictures_belong() {
        assert_eq!(between_pictures("Hello"), [Ok("Hello")]);
        let text = "Hello\n\u{fffc}0\u{fffc}\n\nand\n\u{fffc}12\u{fffc}\n\u{fffc}x\u{fffc}";
        assert_eq!(between_pictures(text), [Ok("Hello"), Err(0), Ok("and"), Err(12), Ok("x")]);
    }

    #[test]
    fn the_slate_says_what_is_new_or_what_courier_is_for() {
        let mut courier = Courier::default();
        assert_eq!(courier.slate(), "COURIER\nCalls, texts,\nemail and contacts");
        courier.state = State::read(&json!({
            "calls": [{"seen": 0}], "threads": [{"unread": 2}], "mails": [{"seen": 0}]
        }));
        assert_eq!(courier.slate(), "COURIER\n1 missed call\n2 new texts\n1 new email");
        courier.state = State::read(&json!({"threads": [{"unsent": 1}]}));
        courier.mail_failed("No server.".into(), false, false);
        assert_eq!(courier.slate(), "COURIER\n1 text not sent\nEmail not sent");
        // Whoever has it on screen need not be told at Home too.
        courier.mail_news = "";
        courier.mail_failed("No server.".into(), false, true);
        assert_eq!(courier.slate(), "COURIER\n1 text not sent");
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
    fn an_email_on_its_way_holds_up_nothing_else_and_may_have_arrived() {
        let mut courier = Courier::default();
        // Nobody waits for a service that does not run.
        assert!(!courier.start(Task::Text, json!({})) && !courier.waits(Task::Text));
        assert_ne!(courier.notice, "");
        courier.waiting = vec![Task::Mail];
        assert!(courier.waits(Task::Mail) && !courier.waits(Task::Text));
        courier.service_stopped(false);
        assert!(courier.waiting.is_empty() && courier.notice.contains("may have arrived"));
        assert_eq!(courier.slate(), "COURIER\nEmail not confirmed");
        // It is still there when Courier is opened, even if a call has been first.
        courier.state = State::read(&json!({"call": {"path": "/1", "state": "incoming"}}));
        courier.follow_call();
        assert!(courier.unseen && courier.notice.contains("may have arrived"));
        courier.waiting = vec![Task::Contacts];
        courier.service_stopped(true);
        assert!(courier.waiting.is_empty() && courier.notice.contains("try once more"));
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
        courier.state = State::read(&json!({"call_problem": "No cellular modem was found."}));
        courier.page = Page::Dial;
        assert!(courier.notice_text().contains("cannot make calls, including emergency"));
        courier.state = State::read(&json!({"call_problem": "The radio is off.", "tries_emergencies": true}));
        assert!(courier.notice_text().contains("Only emergency calls can be tried"));
        courier.page = Page::Write;
        assert_eq!(courier.notice_text(), "");
        courier.state = State::read(&json!({"text_problem": "No SIM card."}));
        let thread = |number: &str| Page::Thread { key: "1".into(), number: number.into(), name: String::new() };
        courier.page = thread("+15550100");
        assert_eq!(courier.notice_text(), "No SIM card.");
        courier.page = thread("Example Bank");
        assert!(courier.notice_text().contains("cannot answer"));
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
    fn the_list_keeps_its_place_beneath_a_call_unless_a_text_was_added() {
        let text = |id: u64| model::read_texts(&json!({"texts": [{"id": id, "body": "Hello"}]}));
        let thread = Page::Thread { key: "1".into(), number: "1".into(), name: String::new() };
        let mut courier = Courier { page: thread, ..Default::default() };
        let show = |courier: &mut Courier| courier.place(Place::Keep);
        courier.texts = text(1);
        assert_eq!([show(&mut courier), show(&mut courier)], [Some(Place::End), Some(Place::Keep)]);
        let call = |courier: &mut Courier, texts: Vec<Text>| {
            courier.state = State::read(&json!({"call": {"path": "/1", "state": "incoming"}}));
            courier.follow_call();
            courier.texts = texts;
            assert_eq!([courier.place(Place::Top), courier.place(Place::Keep)], [None, None]);
            courier.state = State::default();
            courier.follow_call();
            courier.place(Place::Keep)
        };
        assert_eq!(call(&mut courier, text(1)), Some(Place::Keep));
        assert_eq!(call(&mut courier, text(2)), Some(Place::End));
        courier.page = Page::Mail(7);
        assert_eq!([show(&mut courier), show(&mut courier)], [Some(Place::Top), Some(Place::Keep)]);
        assert_eq!(call(&mut courier, text(2)), Some(Place::Keep));
        // After a call, the lists show the calls.
        courier.page = Page::Lists;
        assert_eq!(show(&mut courier), Some(Place::Top));
        assert_eq!(call(&mut courier, text(2)), Some(Place::Top));
        assert_eq!([courier.place(Place::Top), show(&mut courier)], [Some(Place::Top), Some(Place::Keep)]);
    }

    #[test]
    fn an_email_that_was_not_opened_says_why_until_it_is() {
        let mut courier = Courier { page: Page::Mail(7), ..Default::default() };
        let last = |courier: &Courier| courier.letter_rows(7).pop().map(|(_, row, item)| (row.title, item)).unwrap();
        assert_eq!(last(&courier), ("Opening…".into(), Item::Nothing));
        courier.unopened = Some((6, "This was another one.".into()));
        assert_eq!(last(&courier), ("Opening…".into(), Item::Nothing));
        courier.unopened = Some((7, "The mail server cannot be reached.".into()));
        // Other notices come and go meanwhile.
        for notice in ["", "Getting the attachment…"] {
            courier.notice = notice.into();
            let (text, item) = last(&courier);
            assert!(text.contains("could not be opened. The mail server cannot be reached."));
            assert_eq!(item, Item::Mail(7));
        }
        courier.mail_body = Some((7, "Hello".into(), String::new()));
        assert_eq!(last(&courier), ("Hello".into(), Item::Nothing));
        // The service crashes while it opens the next one.
        courier.page = Page::Mail(8);
        courier.service_stopped(true);
        assert!(courier.letter_rows(8)[0].1.title.contains("had to start again"));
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
