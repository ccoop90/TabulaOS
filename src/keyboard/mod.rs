//! Tabula's keyboard: a program of its own, so that it stays quick whatever the shell does.
//!
//! The shell starts itself with `--keyboard FOLDER` and talks to it in lines of JSON. It says
//! which field has the cursor and where the keyboard belongs, and learns how high it wants to
//! be. What the user types goes from the keyboard to the app and never to the shell. What it
//! learns lies in FOLDER, and only the user may read it.

mod board;
mod buzz;
mod emoji;
mod focus;
mod glide;
mod layout;
mod paint;
mod typist;
mod window;
mod words;

pub use focus::{InputState, NativeInputFocus};

use crate::service::Service;
use board::{Board, Phase, Settings};
use makepad_widgets::log;
use serde_json::{json, Value};
use std::ffi::{c_int, c_short, c_ulong, OsString};
use std::fs;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use typist::{Field, Kind, Typist};
use window::Input;

pub type Bounds = (i32, i32, u32, u32);

pub const OPTION: &str = "--keyboard";
/// A finger that came down elsewhere has had its time to be reported as on the keyboard.
const ELSEWHERE: Duration = Duration::from_millis(60);
/// An app has read what was typed by then.
const SETTLED: Duration = Duration::from_millis(350);
const SAVE_AFTER: Duration = Duration::from_secs(20);

// The shell's side

/// What the shell knows of a field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// Differs for each field, and when the same one is chosen anew.
    pub name: String,
    /// As in `Kind::from_name`.
    pub kind: &'static str,
    pub empty: bool,
    /// Whether the keyboard may remember words from it.
    pub learn: bool,
}

#[derive(Default)]
pub struct Keyboard {
    service: Service,
    /// Its height as a part of its width, once it runs.
    height: Option<f64>,
    target: Option<Target>,
    placed: Option<Bounds>,
}

impl Keyboard {
    /// Starts the keyboard unless it runs already. It keeps what it learns in `folder`.
    pub fn start(&mut self, folder: &Path) -> Result<(), String> {
        let program = std::env::current_exe().map_err(|error| format!("The keyboard cannot start: {error}"))?;
        let mut command = Command::new(program);
        command.arg(OPTION).arg(folder);
        self.service.keep_program_running("keyboard", command)
    }

    pub fn ready(&self) -> bool {
        self.height.is_some()
    }

    /// How high the keyboard wants to be at a width.
    pub fn height(&self, width: f64) -> f64 {
        (self.height.unwrap_or(0.66) * width).round()
    }

    /// Returns whether something has changed for the layout of the page.
    pub fn poll(&mut self) -> bool {
        let before = self.height;
        let (events, ended) = self.service.events();
        for event in events {
            match event["event"].as_str() {
                Some("height") => self.height = event["share"].as_f64().filter(|share| (0.2..1.5).contains(share)),
                _ => log!("mobile-os-shell: the keyboard says something unknown"),
            }
        }
        if ended {
            log!("mobile-os-shell: the keyboard has ended");
            (self.height, self.placed, self.target) = (None, None, None);
        }
        before != self.height
    }

    fn tell(&mut self, request: Value) {
        if let Err(error) = self.service.ask(request) {
            log!("mobile-os-shell: keyboard: {error}");
        }
    }

    /// The field that has the cursor. Has to be told again and again, as its text comes and goes.
    pub fn follow(&mut self, target: Target) {
        if !self.ready() {
            return;
        }
        match &self.target {
            Some(known) if known.name == target.name && known.kind == target.kind => {
                if known.empty != target.empty {
                    self.tell(json!({"do": "empty", "empty": target.empty}));
                }
            }
            _ => self.tell(json!({"do": "field", "kind": target.kind, "empty": target.empty, "learn": target.learn})),
        }
        self.target = Some(target);
    }

    /// Shows the keyboard at a place in the shell's window, in pixels, or hides it.
    pub fn place(&mut self, bounds: Option<Bounds>) {
        let bounds = bounds.filter(|bounds| bounds.2 > 0 && bounds.3 > 0);
        if self.ready() && self.placed != bounds {
            self.placed = bounds;
            if bounds.is_none() {
                self.target = None;
            }
            self.tell(json!({"do": "place", "at": bounds.map(|(x, y, width, height)| json!([x, y, width, height]))}));
        }
    }
}

// The keyboard's side

#[repr(C)]
struct Waiting {
    file: c_int,
    events: c_short,
    found: c_short,
}

extern "C" {
    fn poll(files: *mut Waiting, count: c_ulong, milliseconds: c_int) -> c_int;
}

/// The files with what the user has chosen and taught.
struct Store {
    folder: PathBuf,
}

impl Store {
    fn read(&self, name: &str) -> String {
        match fs::read_to_string(self.folder.join(name)) {
            Ok(text) => text,
            Err(error) => {
                if error.kind() != io::ErrorKind::NotFound {
                    eprintln!("Tabula Keyboard: {name}: {error}");
                }
                String::new()
            }
        }
    }

    /// Writes a file that only the user may read, whole or not at all.
    fn write(&self, name: &str, text: &str) -> io::Result<()> {
        fs::DirBuilder::new().recursive(true).mode(0o700).create(&self.folder)?;
        let part = self.folder.join(format!("{name}.part"));
        match fs::remove_file(&part) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&part)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        fs::rename(part, self.folder.join(name))
    }
}

struct Desk {
    board: Board,
    window: window::Keyboard,
    painter: paint::Painter,
    motor: Option<buzz::Motor>,
    store: Store,
    shown: Option<Bounds>,
    /// How high the shell knows the keyboard to be.
    told: f32,
    /// Whether the app says that its field is empty.
    empty: bool,
    /// Since when it says so although something was typed.
    emptied: bool,
    typed: Option<Instant>,
    /// Fingers that came down and may be elsewhere.
    elsewhere: Vec<(u64, Instant)>,
    saved: Instant,
}

/// Runs the keyboard until the shell ends.
pub fn run(mut arguments: impl Iterator<Item = OsString>) -> Result<(), String> {
    let folder = arguments.next().ok_or("the keyboard needs a folder")?;
    let store = Store { folder: PathBuf::from(folder) };
    let [list, next, signs] = words::parts()?;
    let mut words = words::Words::new(&list, &next);
    words.own = words::Own::load(&store.read("words.json"));
    let typist = Typist::new(words, emoji::by_word(&signs));
    let settings = serde_json::from_str(&store.read("settings.json")).unwrap_or(Value::Null);
    let motor = buzz::Motor::open();
    let mut desk = Desk {
        board: Board::new(typist, emoji::groups(&signs), Settings::from_value(&settings), motor.is_some()),
        window: window::Keyboard::open()?,
        painter: paint::Painter::new()?,
        motor,
        store,
        shown: None,
        told: 0.0,
        empty: false,
        emptied: false,
        typed: None,
        elsewhere: Vec::new(),
        saved: Instant::now(),
    };
    drop((list, next, signs));
    let result = desk.work();
    desk.save();
    result
}

impl Desk {
    fn work(&mut self) -> Result<(), String> {
        // Without a buffer, so that nothing waits in it unseen.
        let input = io::stdin().as_fd().try_clone_to_owned().map_err(|error| error.to_string())?;
        let mut input = fs::File::from(input);
        let mut lines = Vec::new();
        loop {
            self.tell_height()?;
            let now = Instant::now();
            let next = [self.board.tick(now), self.next_settling(now)].into_iter().flatten().min();
            self.show();
            let wait = next.map_or(-1, |next| next.saturating_duration_since(now).as_millis().min(60_000) as c_int + 1);
            let asked = |file| Waiting { file, events: 1, found: 0 };
            let mut files = [asked(self.window.connection()), asked(input.as_raw_fd())];
            // Xlib may have read events already.
            let mut events = self.window.inputs();
            if events.is_empty() {
                // SAFETY: two files, as it says.
                unsafe { poll(files.as_mut_ptr(), 2, wait) };
                events = self.window.inputs();
            }
            if files[0].found & !1 != 0 {
                return Err("the screen has gone".to_string());
            }
            let now = Instant::now();
            for event in events {
                self.input(event, now);
            }
            if files[1].found != 0 {
                let mut part = [0; 4096];
                match input.read(&mut part) {
                    Ok(0) | Err(_) => return Ok(()),
                    Ok(size) => lines.extend_from_slice(&part[..size]),
                }
                while let Some(end) = lines.iter().position(|byte| *byte == b'\n') {
                    let line: Vec<u8> = lines.drain(..=end).collect();
                    match serde_json::from_slice(&line) {
                        Ok(request) => self.request(&request),
                        Err(error) => eprintln!("Tabula Keyboard: {error}"),
                    }
                }
            }
            self.settle(Instant::now());
        }
    }

    fn tell_height(&mut self) -> Result<(), String> {
        let height = self.board.height();
        if height != self.told {
            self.told = height;
            let mut output = io::stdout().lock();
            writeln!(output, "{}", json!({"event": "height", "share": height / layout::WIDTH}))
                .and_then(|()| output.flush())
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    fn request(&mut self, request: &Value) {
        let empty = request["empty"] == true;
        match request["do"].as_str() {
            Some("field") => {
                let kind = Kind::from_name(request["kind"].as_str().unwrap_or_default());
                let learn = request["learn"] == true && kind != Kind::Password;
                self.board.enter_field(Field { kind, empty, learn });
                (self.empty, self.emptied) = (empty, false);
            }
            Some("empty") => (self.empty, self.emptied) = (empty, empty),
            Some("place") => {
                let number = |place: usize| request["at"][place].as_i64();
                let bounds = match (number(0), number(1), number(2), number(3)) {
                    (Some(x), Some(y), Some(width), Some(height)) => {
                        Some((x as i32, y as i32, width.clamp(0, 8192) as u32, height.clamp(0, 8192) as u32))
                    }
                    _ => None,
                };
                match bounds {
                    Some(bounds) => self.window.show(bounds),
                    None => {
                        self.window.hide();
                        self.board.rest();
                        self.save();
                    }
                }
                self.shown = bounds;
                if let Some((_, _, width, height)) = bounds {
                    self.painter.resize(width as usize, height as usize);
                    self.painter.forget();
                }
            }
            _ => eprintln!("Tabula Keyboard: an unknown request"),
        }
    }

    fn input(&mut self, input: Input, now: Instant) {
        let Some((_, _, width, _)) = self.shown else { return };
        let unit = layout::WIDTH / width.max(1) as f32;
        let (id, phase, x, y) = match input {
            Input::Begin(id, x, y) => {
                self.elsewhere.retain(|(other, _)| *other != id);
                (id, Phase::Begin, x, y)
            }
            Input::Move(id, x, y) => (id, Phase::Move, x, y),
            Input::End(id, x, y) => (id, Phase::End, x, y),
            Input::Somewhere(id) => return self.elsewhere.push((id, now)),
            Input::Uncovered => return self.painter.forget(),
        };
        self.board.touch(id, phase, (x * unit, y * unit), now);
        let out = self.board.typist.take_out();
        if !out.is_empty() {
            self.window.type_out(&out);
            self.typed = Some(now);
        }
        if self.board.take_vibration() {
            if let Some(motor) = &self.motor {
                motor.knock();
            }
        }
    }

    /// When `settle` has something to do.
    fn next_settling(&self, now: Instant) -> Option<Instant> {
        let elsewhere = self.elsewhere.first().map(|(_, since)| *since + ELSEWHERE);
        let emptied = self.emptied.then(|| self.typed.map_or(now, |typed| typed + SETTLED));
        elsewhere.into_iter().chain(emptied).min()
    }

    fn settle(&mut self, now: Instant) {
        // Repeated keys come with time and not with a finger.
        let out = self.board.typist.take_out();
        if !out.is_empty() {
            self.window.type_out(&out);
            self.typed = Some(now);
        }
        if self.elsewhere.iter().any(|(_, since)| now >= *since + ELSEWHERE) {
            self.elsewhere.clear();
            // The cursor may be at another place now.
            if self.empty && self.typed.is_none_or(|typed| now >= typed + SETTLED) {
                self.board.typist.cleared();
            } else {
                self.board.typist.moved();
            }
        }
        if self.emptied && self.typed.is_none_or(|typed| now >= typed + SETTLED) {
            self.emptied = false;
            if self.board.typist.has_text() {
                self.board.typist.cleared();
            }
        }
        if now >= self.saved + SAVE_AFTER {
            self.save();
        }
    }

    fn show(&mut self) {
        if self.shown.is_some() {
            let parts = self.painter.paint(self.board.scene());
            let (width, height) = (self.painter.width, self.painter.height);
            self.window.put(&mut self.painter.pixels, width, height, &parts);
        }
    }

    fn save(&mut self) {
        self.saved = Instant::now();
        let own = &mut self.board.typist.words.own;
        if std::mem::take(&mut own.changed) {
            if let Err(error) = self.store.write("words.json", &own.save()) {
                eprintln!("Tabula Keyboard: cannot keep what it has learned: {error}");
            }
        }
        if std::mem::take(&mut self.board.changed) {
            if let Err(error) = self.store.write("settings.json", &self.board.settings.as_value().to_string()) {
                eprintln!("Tabula Keyboard: cannot keep its settings: {error}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn only_the_user_may_read_what_is_kept() {
        let folder = std::env::temp_dir().join(format!("tabula-keyboard-{}", std::process::id()));
        let store = Store { folder: folder.join("keyboard") };
        assert_eq!(store.read("words.json"), "");
        store.write("words.json", "one").unwrap();
        store.write("words.json", "two").unwrap();
        assert_eq!(store.read("words.json"), "two");
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&store.folder), mode(&store.folder.join("words.json"))), (0o700, 0o600));
        fs::remove_dir_all(folder).unwrap();
    }
}
