//! Tabula Zephyr, the built-in music player.
//!
//! It plays inside the shell, so music goes on at Home and behind other apps.

mod library;
mod player;
mod queue;

use crate::list::{pointer, Place, Pointer, Row, SlateList, Style};
use crate::storage::DataStore;
use library::{Group, Library, Track};
use makepad_widgets::makepad_platform::audio::AudioDeviceId;
use makepad_widgets::*;
use player::{Outcome, Player};
use queue::{Queue, Repeat};
use serde_json::json;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;

const STATE: &str = "zephyr";
/// Back restarts a track that has played for longer than this.
const RESTART_SECONDS: f64 = 3.0;
/// A silent speaker is let go after this many seconds, because it costs power.
const SPEAKER_IDLE_SECONDS: u32 = 5;

/// Remus's ink and secondary text.
const TAB_CHOSEN: Vec4 = vec4(236.0 / 255.0, 234.0 / 255.0, 228.0 / 255.0, 1.0);
const TAB_OTHER: Vec4 = vec4(163.0 / 255.0, 168.0 / 255.0, 179.0 / 255.0, 1.0);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Tracks,
    Albums,
    Artists,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Saved {
    shuffle: bool,
    repeat: Repeat,
    track: Option<PathBuf>,
    position: f64,
}

impl Saved {
    fn from_state(state: &str) -> Result<Self, String> {
        let value: serde_json::Value = serde_json::from_str(state)
            .map_err(|error| format!("Invalid Zephyr state: {error}"))?;
        Ok(Self {
            shuffle: value["shuffle"].as_bool().ok_or("Invalid Zephyr shuffle setting.")?,
            repeat: value["repeat"]
                .as_str()
                .and_then(Repeat::from_name)
                .ok_or("Invalid Zephyr repeat setting.")?,
            track: value["track"].as_str().map(PathBuf::from),
            position: value["position"].as_f64().unwrap_or(0.0).max(0.0),
        })
    }

    fn to_state(&self) -> String {
        json!({
            "shuffle": self.shuffle,
            "repeat": self.repeat.name(),
            "track": self.track.as_ref().and_then(|path| path.to_str()),
            "position": self.position,
        })
        .to_string()
    }
}

#[derive(Default)]
pub struct Zephyr {
    library: Library,
    /// Why there is no library, if there is none.
    library_error: Option<String>,
    folder: PathBuf,
    scanned: bool,
    scan: Option<Receiver<Result<Library, String>>>,
    tab: Tab,
    /// The album or artist that is open.
    group: Option<Group>,
    groups: Vec<Group>,
    shown: Vec<Arc<Track>>,
    queue: Queue,
    player: Player,
    /// Whether the player holds the current track, as opposed to only remembering it.
    loaded: bool,
    resume_at: f64,
    failures: usize,
    message: String,
    outputs: Vec<AudioDeviceId>,
    speaker_installed: bool,
    speaker_open: bool,
    speaker_idle: u32,
    scrubbing: Option<f64>,
    restore: Option<Saved>,
}

/// The default speaker, through the sound server where there is one: opening the hardware
/// directly could keep alarms and calls from being heard.
fn choose_output(devices: &AudioDevicesEvent) -> Vec<AudioDeviceId> {
    let working: Vec<_> = devices
        .descs
        .iter()
        .filter(|device| device.device_type.is_output() && !device.has_failed)
        .cloned()
        .collect();
    let mut shared: Vec<_> = working
        .iter()
        .filter(|device| device.name.starts_with("[Pulse Audio]"))
        .cloned()
        .collect();
    let descs = if shared.is_empty() {
        working
    } else {
        // A sound server without a sound card offers this one, which plays to nobody.
        // ALSA's default leads to the same place, so there is nothing to fall back on.
        shared.retain(|device| device.name != "[Pulse Audio] Dummy Output");
        shared
    };
    AudioDevicesEvent { descs }.default_output()
}

fn format_time(seconds: f64) -> String {
    let seconds = seconds.max(0.0) as u64;
    if seconds >= 3600 {
        format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

fn shorten(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let kept: String = text.chars().take(limit.saturating_sub(1)).collect();
    format!("{}…", kept.trim_end())
}

/// Breaks a name between words so that it fits a slate.
fn two_lines(text: &str, width: usize) -> String {
    let mut first = String::new();
    let mut words = text.split_whitespace().peekable();
    while let Some(word) = words.peek() {
        let length = first.chars().count() + word.chars().count();
        if length + usize::from(!first.is_empty()) > width {
            break;
        }
        if !first.is_empty() {
            first.push(' ');
        }
        first.push_str(word);
        words.next();
    }
    let rest = words.collect::<Vec<_>>().join(" ");
    if first.is_empty() || rest.is_empty() {
        shorten(text.trim(), width)
    } else {
        format!("{first}\n{}", shorten(&rest, width))
    }
}

fn seed() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(1, |time| time.as_nanos() as u64)
}

impl Zephyr {
    pub fn load_settings(&mut self, store: &DataStore) {
        let saved = store
            .read_state(STATE)
            .map_err(|error| format!("Cannot read Zephyr state: {error}"))
            .and_then(|state| state.as_deref().map(Saved::from_state).transpose());
        match saved {
            Ok(Some(saved)) => {
                self.queue.shuffle = saved.shuffle;
                self.queue.repeat = saved.repeat;
                self.restore = Some(saved);
            }
            Ok(None) => {}
            Err(error) => log!("mobile-os-shell: {error}"),
        }
    }

    fn save(&self, store: Option<&DataStore>) {
        let Some(store) = store else { return };
        // Until the library is read, the track of last time is still the one to return to.
        let (track, position) = match (self.queue.current(), &self.restore) {
            (Some(track), _) => (Some(track.path.clone()), self.position()),
            (None, Some(saved)) => (saved.track.clone(), saved.position),
            (None, None) => (None, 0.0),
        };
        let saved = Saved {
            shuffle: self.queue.shuffle,
            repeat: self.queue.repeat,
            track,
            position,
        };
        if let Err(error) = store.save_state(STATE, &saved.to_state()) {
            log!("mobile-os-shell: cannot save Zephyr state: {error}");
        }
    }

    /// Looks through the music folder every time, since files come and go.
    pub fn open(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        if self.scan.is_none() {
            match library::music_folder() {
                Ok(folder) => {
                    self.folder = folder.clone();
                    let (sender, receiver) = mpsc::channel();
                    let started = std::thread::Builder::new()
                        .name("zephyr-library".to_string())
                        .spawn(move || {
                            let result = std::fs::create_dir_all(&folder)
                                .and_then(|()| library::scan(&folder))
                                .map_err(|error| format!("Cannot read {}: {error}", folder.display()));
                            // The page may have been closed; then nobody needs the answer.
                            let _ = sender.send(result);
                            SignalToUI::set_ui_signal();
                        });
                    match started {
                        Ok(_) => self.scan = Some(receiver),
                        Err(error) => {
                            self.library_error = Some(format!("Cannot look for music: {error}"))
                        }
                    }
                }
                Err(error) => self.library_error = Some(error),
            }
        }
        self.show_list(cx, ui, Place::Keep);
        self.show_player(cx, ui);
    }

    /// Goes from an album or artist back to its tab. Returns false if there was nothing to leave.
    pub fn back(&mut self, cx: &mut Cx, ui: &WidgetRef) -> bool {
        if self.group.take().is_none() {
            return false;
        }
        self.show_list(cx, ui, Place::Top);
        true
    }

    /// Text for the Home slate.
    pub fn slate(&self) -> String {
        match self.queue.current() {
            Some(track) => format!(
                "ZEPHYR\n{}\n{}{}",
                two_lines(&track.title, 15),
                shorten(&track.artist, 15),
                if self.player.playing() { "" } else { "\nPaused" },
            ),
            None => "ZEPHYR\nMusic".to_string(),
        }
    }

    fn position(&self) -> f64 {
        if self.loaded {
            self.player.position()
        } else {
            self.resume_at
        }
    }

    pub fn audio_devices(&mut self, cx: &mut Cx, devices: &AudioDevicesEvent) {
        self.outputs = choose_output(devices);
        if self.speaker_open {
            cx.use_audio_outputs(&self.outputs);
        }
    }

    fn open_speaker(&mut self, cx: &mut Cx) {
        if !self.speaker_installed {
            let player = self.player.clone();
            cx.audio_output(0, move |info, buffer| player.fill(info, buffer));
            self.speaker_installed = true;
        }
        self.speaker_idle = 0;
        if !self.speaker_open {
            cx.use_audio_outputs(&self.outputs);
            self.speaker_open = true;
        }
    }

    fn start(&mut self, cx: &mut Cx, position: f64, play: bool) {
        let Some(track) = self.queue.current().cloned() else {
            return;
        };
        match self.player.load(track.path.clone(), position) {
            Ok(()) => {
                self.loaded = true;
                self.set_playing(cx, play);
            }
            Err(error) => {
                self.message = error;
                self.set_playing(cx, false);
            }
        }
    }

    fn set_playing(&mut self, cx: &mut Cx, playing: bool) {
        if playing {
            self.open_speaker(cx);
        }
        self.player.set_playing(playing);
    }

    fn toggle(&mut self, cx: &mut Cx) {
        if self.queue.current().is_none() {
            if self.shown.is_empty() {
                return;
            }
            self.queue.set(self.shown.clone(), 0, seed());
        }
        self.message.clear();
        if self.player.playing() {
            self.set_playing(cx, false);
        } else if self.loaded {
            self.set_playing(cx, true);
        } else {
            self.start(cx, self.resume_at, true);
        }
    }

    fn stop_at_end(&mut self) {
        self.player.set_playing(false);
        self.loaded = false;
        self.resume_at = 0.0;
    }

    fn move_on(&mut self, cx: &mut Cx, ended: bool) {
        // Still true after a track plays out. A paused track can end too, by dragging to
        // its end or failing to load, and must not start the next one aloud.
        let playing = self.player.playing();
        if self.queue.advance(ended) {
            self.start(cx, 0.0, playing);
        } else if ended {
            self.stop_at_end();
        }
    }

    /// Follows the library scan and the end of tracks. Returns true if anything changed.
    pub fn poll(&mut self, cx: &mut Cx, ui: &WidgetRef, store: Option<&DataStore>, open: bool) -> bool {
        let mut changed = false;
        if let Some(result) = self.scan.as_ref().and_then(|scan| match scan.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err("The music search stopped.".to_string())),
        }) {
            self.scan = None;
            self.scanned = true;
            match result {
                Ok(library) => {
                    self.library = library;
                    self.library_error = None;
                    self.return_to_last_track();
                }
                Err(error) => {
                    log!("mobile-os-shell: Zephyr: {error}");
                    self.library = Library::default();
                    self.library_error = Some(error);
                }
            }
            if open {
                self.show_list(cx, ui, Place::Keep);
            }
            changed = true;
        }
        if let Some(outcome) = self.player.poll() {
            match outcome {
                Outcome::Finished => {
                    self.failures = 0;
                    self.message.clear();
                    self.move_on(cx, true);
                }
                Outcome::Failed(error) => {
                    if let Some(track) = self.queue.current() {
                        self.message = format!("Skipped {}: {error}", track.title);
                    }
                    self.failures += 1;
                    // Repeating a broken track, or a whole broken queue, would never end.
                    if self.failures >= self.queue.len() || self.queue.repeat == Repeat::One {
                        self.stop_at_end();
                    } else {
                        self.move_on(cx, true);
                    }
                }
            }
            self.save(store);
            if open {
                self.show_list(cx, ui, Place::Keep);
            }
            changed = true;
        }
        if changed && open {
            self.show_player(cx, ui);
        }
        changed
    }

    /// Runs once a second.
    pub fn tick(&mut self, cx: &mut Cx, ui: &WidgetRef, open: bool) {
        if self.player.playing() {
            // Does nothing while the speaker is open, and opens one that had just been let go.
            cx.use_audio_outputs(&self.outputs);
            if open {
                self.show_progress(cx, ui);
            }
        } else if self.speaker_open {
            self.speaker_idle += 1;
            if self.speaker_idle >= SPEAKER_IDLE_SECONDS {
                cx.use_audio_outputs(&[]);
                self.speaker_open = false;
            }
        }
    }

    fn return_to_last_track(&mut self) {
        let Some(saved) = self.restore.take() else {
            return;
        };
        if self.queue.current().is_some() {
            return;
        }
        let place = self
            .library
            .tracks
            .iter()
            .position(|track| Some(&track.path) == saved.track.as_ref());
        if let Some(place) = place {
            self.queue.set(self.library.tracks.clone(), place, seed());
            self.resume_at = saved.position;
        }
    }

    /// Returns true if Home's slate has to change too.
    pub fn handle_actions(
        &mut self,
        cx: &mut Cx,
        ui: &WidgetRef,
        actions: &Actions,
        store: Option<&DataStore>,
    ) -> bool {
        for (button, tab) in [
            (ids!(zephyr_tab_tracks), Tab::Tracks),
            (ids!(zephyr_tab_albums), Tab::Albums),
            (ids!(zephyr_tab_artists), Tab::Artists),
        ] {
            if ui.button(cx, button).clicked(actions) {
                self.tab = tab;
                self.group = None;
                self.show_list(cx, ui, Place::Top);
            }
        }
        if ui.button(cx, ids!(zephyr_group_back)).clicked(actions) {
            self.back(cx, ui);
        }
        let mut changed = false;
        if ui.button(cx, ids!(zephyr_play)).clicked(actions) {
            self.toggle(cx);
            changed = true;
        }
        if ui.button(cx, ids!(zephyr_next)).clicked(actions) {
            self.failures = 0;
            self.message.clear();
            self.move_on(cx, false);
            changed = true;
        }
        if ui.button(cx, ids!(zephyr_previous)).clicked(actions) {
            self.failures = 0;
            self.message.clear();
            if self.position() < RESTART_SECONDS {
                self.queue.go_back();
            }
            self.start(cx, 0.0, self.player.playing());
            changed = true;
        }
        if ui.button(cx, ids!(zephyr_shuffle)).clicked(actions) {
            self.queue.set_shuffle(!self.queue.shuffle, seed());
            changed = true;
        }
        if ui.button(cx, ids!(zephyr_repeat)).clicked(actions) {
            self.queue.repeat = self.queue.repeat.next();
            changed = true;
        }
        if changed {
            self.save(store);
            self.show_list(cx, ui, Place::Keep);
            self.show_player(cx, ui);
        }
        changed
    }

    /// Follows the finger on the list and the progress line, after the widgets have seen it.
    /// Returns true if Home's slate has to change too.
    pub fn handle_pointer(
        &mut self,
        cx: &mut Cx,
        ui: &WidgetRef,
        event: &Event,
        store: Option<&DataStore>,
    ) -> bool {
        let Some(pointer) = pointer(event) else {
            return false;
        };
        self.scrub(cx, ui, pointer, store);
        let tapped = ui
            .widget(cx, ids!(zephyr_list))
            .borrow_mut::<SlateList>()
            .and_then(|mut list| list.take_tap());
        let Some(index) = tapped else {
            return false;
        };
        if self.showing_groups() {
            self.group = self.groups.get(index).cloned();
            self.show_list(cx, ui, Place::Top);
            return false;
        }
        if index >= self.shown.len() {
            return false;
        }
        self.failures = 0;
        self.message.clear();
        self.queue.set(self.shown.clone(), index, seed());
        self.start(cx, 0.0, true);
        self.save(store);
        self.show_list(cx, ui, Place::Keep);
        self.show_player(cx, ui);
        true
    }

    /// Only the end of a drag along the progress line moves the music.
    fn scrub(&mut self, cx: &mut Cx, ui: &WidgetRef, pointer: Pointer, store: Option<&DataStore>) {
        let Some(length) = self.queue.current().and_then(|track| track.seconds) else {
            self.scrubbing = None;
            return;
        };
        let rect = ui.widget(cx, ids!(zephyr_progress)).area().rect(cx);
        let place = |at: Vec2d| ((at.x - rect.pos.x) / rect.size.x.max(1.0)).clamp(0.0, 1.0) * length;
        match pointer {
            Pointer::Down(at) if rect.contains(at) => self.scrubbing = Some(place(at)),
            Pointer::Move(at) if self.scrubbing.is_some() => self.scrubbing = Some(place(at)),
            Pointer::Up(at) if self.scrubbing.is_some() => {
                self.scrubbing = None;
                self.start(cx, place(at), self.player.playing());
                self.save(store);
            }
            Pointer::Cancel if self.scrubbing.is_some() => self.scrubbing = None,
            _ => return,
        }
        self.show_progress(cx, ui);
    }

    /// The progress line owns its drags; one that starts there is not a swipe.
    pub fn scrubbing(&self) -> bool {
        self.scrubbing.is_some()
    }

    fn showing_groups(&self) -> bool {
        self.tab != Tab::Tracks && self.group.is_none()
    }

    fn show_list(&mut self, cx: &mut Cx, ui: &WidgetRef, place: Place) {
        for (id, text, tab) in [
            (ids!(zephyr_tab_tracks), "TRACKS", Tab::Tracks),
            (ids!(zephyr_tab_albums), "ALBUMS", Tab::Albums),
            (ids!(zephyr_tab_artists), "ARTISTS", Tab::Artists),
        ] {
            let mut button = ui.widget(cx, id);
            let chosen = if self.tab == tab { 1.0f32 } else { 0.0 };
            let ink = if self.tab == tab { TAB_CHOSEN } else { TAB_OTHER };
            script_apply_eval!(cx, button, {
                draw_bg.chosen: #(chosen),
                draw_text.color: #(ink),
                draw_text.color_hover: #(ink)
            });
            ui.button(cx, id).set_text(cx, text);
        }
        self.groups = match self.tab {
            Tab::Tracks => Vec::new(),
            Tab::Albums => self.library.albums(),
            Tab::Artists => self.library.artists(),
        };
        // Its music may have been removed.
        if self.group.as_ref().is_some_and(|open| !self.groups.iter().any(|group| group.key == open.key)) {
            self.group = None;
        }
        self.shown = match (&self.group, self.tab) {
            (Some(group), Tab::Albums) => self.library.album(&group.key),
            (Some(group), _) => self.library.artist(&group.key),
            (None, _) => self.library.tracks.clone(),
        };
        let back = ui.button(cx, ids!(zephyr_group_back));
        ui.widget(cx, ids!(zephyr_group_back)).set_visible(cx, self.group.is_some());
        if let Some(group) = &self.group {
            back.set_text(cx, &format!("←  {}", shorten(&group.name, 34)));
        }
        let rows: Vec<Row> = if self.showing_groups() {
            self.groups
                .iter()
                .map(|group| Row {
                    title: group.name.clone(),
                    detail: group.detail.clone(),
                    side: "›".to_string(),
                    style: Style::Plain,
                })
                .collect()
        } else {
            let current = self.queue.current().map(|track| &track.path);
            self.shown
                .iter()
                .map(|track| Row {
                    title: track.title.clone(),
                    detail: format!("{} · {}", track.artist, track.album),
                    side: track.seconds.map(format_time).unwrap_or_default(),
                    style: if current == Some(&track.path) { Style::Marked } else { Style::Plain },
                })
                .collect()
        };
        let empty = rows.is_empty();
        if let Some(mut list) = ui.widget(cx, ids!(zephyr_list)).borrow_mut::<SlateList>() {
            list.set_rows(cx, rows, place);
        }
        ui.widget(cx, ids!(zephyr_list)).set_visible(cx, !empty);
        ui.widget(cx, ids!(zephyr_empty)).set_visible(cx, empty);
        ui.label(cx, ids!(zephyr_empty_text)).set_text(cx, &self.empty_text());
        ui.label(cx, ids!(zephyr_summary)).set_text(cx, &self.summary());
    }

    fn empty_text(&self) -> String {
        if let Some(error) = &self.library_error {
            return error.clone();
        }
        if !self.scanned {
            return "Looking for music…".to_string();
        }
        format!(
            "No music yet.\n\nPut MP3, FLAC or Ogg Vorbis files in\n{}\nthen open Zephyr again.",
            self.folder.display()
        )
    }

    fn summary(&self) -> String {
        let mut parts = Vec::new();
        if !self.library.tracks.is_empty() {
            parts.push(library::count(self.library.tracks.len(), "track"));
        }
        if self.library.unsupported > 0 {
            parts.push(format!("{} not playable", library::count(self.library.unsupported, "file")));
        }
        if self.library.unreadable > 0 {
            parts.push(format!("{} unreadable", self.library.unreadable));
        }
        parts.join(" · ")
    }

    fn show_player(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let playing = self.player.playing();
        let track = self.queue.current();
        ui.widget(cx, ids!(zephyr_now)).set_visible(cx, track.is_some());
        if let Some(track) = track {
            ui.label(cx, ids!(zephyr_now_title)).set_text(cx, &track.title);
            ui.label(cx, ids!(zephyr_now_artist)).set_text(cx, &track.artist);
        }
        let mut play = ui.widget(cx, ids!(zephyr_play));
        let shown = if playing { 1.0f32 } else { 0.0 };
        script_apply_eval!(cx, play, {draw_bg.playing: #(shown)});
        play.redraw(cx);
        ui.button(cx, ids!(zephyr_shuffle))
            .set_text(cx, if self.queue.shuffle { "SHUFFLE\nON" } else { "SHUFFLE\nOFF" });
        ui.button(cx, ids!(zephyr_repeat)).set_text(
            cx,
            match self.queue.repeat {
                Repeat::Off => "REPEAT\nOFF",
                Repeat::All => "REPEAT\nALL",
                Repeat::One => "REPEAT\nONE",
            },
        );
        self.show_progress(cx, ui);
    }

    fn show_progress(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let length = self.queue.current().and_then(|track| track.seconds);
        let position = self.scrubbing.unwrap_or_else(|| self.position());
        let position = length.map_or(position, |length| position.min(length));
        let mut line = ui.widget(cx, ids!(zephyr_progress));
        let progress = length.map_or(0.0, |length| position / length) as f32;
        script_apply_eval!(cx, line, {draw_bg.progress: #(progress)});
        line.redraw(cx);
        ui.label(cx, ids!(zephyr_elapsed)).set_text(cx, &format_time(position));
        ui.label(cx, ids!(zephyr_length))
            .set_text(cx, &length.map(format_time).unwrap_or_default());
        let message = if self.player.playing() && self.outputs.is_empty() {
            "No working speaker or headphones were found."
        } else {
            &self.message
        };
        ui.label(cx, ids!(zephyr_message)).set_text(cx, message);
        ui.widget(cx, ids!(zephyr_message)).set_visible(cx, !message.is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sound_goes_through_the_sound_server_unless_it_fails() {
        use makepad_widgets::makepad_platform::audio::{AudioDeviceDesc, AudioDeviceType};
        let device = |id, name: &str, is_default, has_failed| AudioDeviceDesc {
            device_id: AudioDeviceId(LiveId(id)),
            device_type: AudioDeviceType::Output,
            is_default,
            has_failed,
            channel_count: 2,
            name: name.to_string(),
        };
        let choose = |pulse_failed| {
            choose_output(&AudioDevicesEvent {
                descs: vec![
                    device(1, "[ALSA] default", true, false),
                    device(2, "[Pulse Audio] Bluetooth", false, pulse_failed),
                    device(3, "[Pulse Audio] Speaker", true, pulse_failed),
                ],
            })
        };
        assert_eq!(choose(false), [AudioDeviceId(LiveId(3))]);
        assert_eq!(choose(true), [AudioDeviceId(LiveId(1))]);
        assert!(choose_output(&AudioDevicesEvent { descs: Vec::new() }).is_empty());
        let no_card = vec![
            device(1, "[ALSA] default", true, false),
            device(2, "[Pulse Audio] Dummy Output", true, false),
        ];
        assert!(choose_output(&AudioDevicesEvent { descs: no_card }).is_empty());
    }

    #[test]
    fn times_and_long_names_fit_their_places() {
        assert_eq!(format_time(5.9), "0:05");
        assert_eq!(format_time(754.0), "12:34");
        assert_eq!(format_time(3725.0), "1:02:05");
        assert_eq!(format_time(-1.0), "0:00");
        assert_eq!(shorten("Zephyr", 6), "Zephyr");
        assert_eq!(shorten("Zéphyr song", 8), "Zéphyr…");
        assert_eq!(two_lines("Breakwater", 15), "Breakwater");
        assert_eq!(two_lines("The Long Way Home", 15), "The Long Way\nHome");
        assert_eq!(two_lines("A Very Long Song Title That", 15), "A Very Long\nSong Title That");
        assert_eq!(two_lines("A Very Long Song Title Which", 15), "A Very Long\nSong Title Whi…");
        assert_eq!(two_lines("Donaudampfschifffahrt", 15), "Donaudampfschi…");
    }

    #[test]
    fn saved_state_survives_a_restart_and_bad_state_is_reported() {
        let saved = Saved {
            shuffle: true,
            repeat: Repeat::One,
            track: Some(PathBuf::from("/m/a \"b\".mp3")),
            position: 12.5,
        };
        assert_eq!(Saved::from_state(&saved.to_state()), Ok(saved));
        assert_eq!(Saved::from_state(&Saved::default().to_state()), Ok(Saved::default()));
        assert!(Saved::from_state("{}").is_err());
        assert!(Saved::from_state("nonsense").is_err());
    }
}
