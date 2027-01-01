//! Tabula Vision: photos, videos and the camera in one place.
//!
//! The shell plays videos itself, and decodes photos in processes of its own program.
//! `scripts/vision-service.py` runs the camera and looks into videos, and only runs while Vision is
//! open.

pub mod decoder;
#[cfg(unix)]
mod door;
pub mod grid;
mod library;
pub mod stage;
pub mod stills;

use crate::list::{choose_tab, count, pointer, scrub, show_note, Place, Pointer, Scrub};
use crate::keyboard::Bounds;
use crate::service::Service;
use crate::trash;
use decoder::Decoded;
use grid::{lines, Tile, VisionGrid};
use library::{album_name, Item, Library};
use makepad_widgets::*;
use serde_json::{json, Value};
use stage::{Picture, Playing, StageAction, VisionStage};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};
use stills::{key_of, Done, Film, Loader};

const SERVICE: &str = "vision-service.py";
/// How long the first tap on DELETE or EMPTY TRASH counts.
const SURE_FOR: Duration = Duration::from_secs(4);
/// A second tap on RESTORE within this time is not meant for the next picture.
const DOUBLE_TAP: Duration = Duration::from_millis(600);
const NO_VIDEO: &str = "This video cannot be played. The file may be damaged or of an unknown kind.";
/// What is on the stage, followed by what is beside it.
const NEAREST_FIRST: [isize; 3] = [0, 1, -1];
const COLUMNS: usize = 3;
const ALBUM_COLUMNS: usize = 2;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    All,
    Photos,
    Videos,
    Albums,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Library,
    View,
    Camera,
}

/// What the player does with the video on the stage.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Player {
    #[default]
    Idle,
    /// It shall play as soon as its details are known and the player is free.
    Wanted,
    Open,
}

/// Something that only the shell can do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wish {
    /// Another app has given Vision a file.
    Show(PathBuf),
    Email(PathBuf),
    /// Music would run into the sound of a video or recording.
    Quiet,
}

#[derive(Default)]
struct Lens {
    /// Which of the cameras is open.
    place: u64,
    count: u64,
    front: bool,
    open: bool,
    filming: bool,
    /// The user wants a recording, which may not have begun or ended yet.
    recording: bool,
    since: Option<Instant>,
    /// A photo is being saved.
    shooting: bool,
    last: Option<PathBuf>,
    /// The place of the finder, as the service knows it.
    finder: Option<Bounds>,
    /// What the camera sees, where the service cannot show it by itself.
    texture: Option<(Texture, usize, usize)>,
}

impl Lens {
    /// Forgets all but what the user chose and took last.
    fn reset(&mut self) {
        *self = Self { place: self.place, filming: self.filming, last: self.last.take(), ..Self::default() };
    }
}

#[derive(Default)]
pub struct Vision {
    service: Service,
    open: bool,
    /// Vision was left a moment ago, and the pictures that it dropped still take up memory.
    just_left: bool,
    loader: Option<Loader>,
    library: Library,
    scanned: bool,
    scan: Option<Receiver<Library>>,
    /// Files that came or went while the scan ran, which may have missed that.
    changed: Vec<PathBuf>,
    /// The service was away when it was needed.
    ask_again: bool,
    #[cfg(unix)]
    door: Option<Receiver<PathBuf>>,
    tab: Tab,
    /// The album that is open.
    album: Option<PathBuf>,
    /// How far the grid was scrolled when the album was opened.
    grid_place: Option<(usize, f64)>,
    /// The page on screen, and the ones that Back returns to.
    page: Page,
    earlier: Vec<Page>,
    /// What can be swiped through, and what is on the stage.
    showing: Vec<Arc<Item>>,
    place: usize,
    /// The size of the picture on the stage.
    size: Option<(usize, usize)>,
    /// Whether the controls are put away.
    bare: bool,
    sure: Option<Instant>,
    /// When something came back from the trash.
    restored: Option<Instant>,
    /// What is on the stage cannot be moved to the trash, only be deleted for good.
    no_trash: bool,
    note: String,
    player: Player,
    /// Whether the play button shows that a video plays.
    shown_playing: bool,
    film_size: Option<(f64, f64)>,
    film_length: f64,
    film_muted: bool,
    scrubbing: Option<f64>,
    /// Where the user has gone. The player tells this only when it shows the next picture.
    sought: Option<f64>,
    progress_shown: Option<Instant>,
    lens: Lens,
    wishes: Vec<Wish>,
}

fn format_size(bytes: u64) -> String {
    match bytes {
        0..=999_999 => format!("{} KB", bytes.div_ceil(1000)),
        1_000_000..=999_999_999 => format!("{:.1} MB", bytes as f64 / 1e6),
        _ => format!("{:.1} GB", bytes as f64 / 1e9),
    }
}

fn month(item: &Item) -> String {
    format!("{} {}", makepad_civil_time::month_name(item.taken.1), item.taken.0)
}

fn moment(item: &Item) -> String {
    let (year, month, day, hour, minute, _) = item.taken;
    let time = crate::format_clock_time(hour, minute);
    format!("{} {day}, {year}  {time}", makepad_civil_time::month_name(month))
}

fn name_of(path: &Path) -> String {
    path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

fn with_stage<T>(ui: &WidgetRef, cx: &mut Cx, id: &[LiveId], work: impl FnOnce(&mut VisionStage, &mut Cx) -> T) -> Option<T> {
    let widget = ui.widget(cx, id);
    let mut stage = widget.borrow_mut::<VisionStage>()?;
    Some(work(&mut stage, cx))
}

fn movie(ui: &WidgetRef, cx: &mut Cx) -> VideoRef {
    with_stage(ui, cx, ids!(vision_stage), |stage, _| stage.movie()).unwrap_or_default()
}

impl Vision {
    /// Lets other apps open files in Vision, whether it is on screen or not.
    pub fn listen(&mut self) -> Result<(), String> {
        #[cfg(unix)]
        {
            self.door = Some(crate::door::listen("vision", door::file_in)?);
        }
        Ok(())
    }

    /// Text for the Home slate.
    pub fn slate(&self) -> String {
        if self.scanned && !self.library.items.is_empty() {
            format!("VISION\n{}", self.summary().replace(" · ", "\n"))
        } else {
            "VISION\nPhotos & videos".to_string()
        }
    }

    fn summary(&self) -> String {
        let videos = self.library.items.iter().filter(|item| item.video).count();
        let photos = self.library.items.len() - videos;
        [(photos, "photo"), (videos, "video")]
            .into_iter()
            .filter(|(number, _)| *number > 0)
            .map(|(number, thing)| count(number, thing))
            .collect::<Vec<_>>()
            .join(" · ")
    }

    pub fn take_wishes(&mut self) -> Vec<Wish> {
        std::mem::take(&mut self.wishes)
    }

    // Opening and leaving

    fn begin(&mut self, cx: &mut Cx, ui: &WidgetRef, data: &Path) {
        self.stop(cx, ui);
        self.open = true;
        self.note.clear();
        self.sure = None;
        self.bare = false;
        if let Some(loader) = &mut self.loader {
            loader.try_again();
        } else {
            match Loader::new(data.join("vision")) {
                Ok(loader) => {
                    if let Some(mut grid) = ui.widget(cx, ids!(vision_grid)).borrow_mut::<VisionGrid>() {
                        grid.set_stills(loader.stills.clone());
                    }
                    self.loader = Some(loader);
                }
                Err(error) => self.note = error,
            }
        }
        if let Err(error) = self.service.keep_running(SERVICE, &[]) {
            log!("mobile-os-shell: {error}");
        }
    }

    /// Opens the library. Files come and go, so it is read every time.
    pub fn open(&mut self, cx: &mut Cx, ui: &WidgetRef, data: &Path) {
        self.begin(cx, ui, data);
        // The user may want the camera next.
        if let Err(error) = self.service.ask(json!({"do": "prepare_camera"})) {
            log!("mobile-os-shell: {error}");
        }
        self.page = Page::Library;
        self.earlier.clear();
        self.album = None;
        self.look_for_files();
        self.show_grid(cx, ui, Place::Keep);
        self.show_frame(cx, ui);
    }

    pub fn open_camera(&mut self, cx: &mut Cx, ui: &WidgetRef, data: &Path) {
        self.begin(cx, ui, data);
        self.look_for_files();
        self.start_camera(cx, ui);
        self.earlier.clear();
    }

    pub fn open_file(&mut self, cx: &mut Cx, ui: &WidgetRef, data: &Path, path: &Path) -> Result<(), String> {
        if library::kind_of(path).is_none() {
            return Err("Vision cannot show this kind of file.".to_string());
        }
        let item = library::look_at(path).map_err(|error| format!("The file cannot be read: {error}"))?;
        self.begin(cx, ui, data);
        self.view(cx, ui, vec![Arc::new(item)], 0, true);
        self.earlier.clear();
        Ok(())
    }

    /// Whether a camera, a video or the service may still be running.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The shell shows something else. Nothing may go on filming or playing unseen.
    pub fn leave(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        self.stop(cx, ui);
        // It completes a recording first.
        self.service.stop();
        if let Some(loader) = &mut self.loader {
            loader.service_is_free();
            loader.stills.borrow_mut().forget_unseen(cx);
        }
        self.open = false;
        self.just_left = true;
    }

    /// Ends what the viewer or the camera does, and forgets the photos on the stage, which are large.
    fn stop(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        self.stop_film(cx, ui);
        with_stage(ui, cx, ids!(vision_stage), |stage, cx| stage.show(cx));
        self.close_camera();
    }

    fn look_for_files(&mut self) {
        if self.scan.is_some() {
            return;
        }
        let folders = match library::folders() {
            Ok(folders) => folders,
            Err(error) => {
                self.note = error;
                return;
            }
        };
        let (sender, receiver) = mpsc::channel();
        let known = self.library.clone();
        let started = std::thread::Builder::new().name("vision-library".to_string()).spawn(move || {
            // The page may have been closed; then nobody needs the answer.
            let _ = sender.send(library::scan(&folders, trash::folder(), &known));
            SignalToUI::set_ui_signal();
        });
        match started {
            Ok(_) => self.scan = Some(receiver),
            Err(error) => self.note = format!("Cannot look for pictures: {error}"),
        }
    }

    /// Goes back one page. Returns false if there was none to leave.
    pub fn back(&mut self, cx: &mut Cx, ui: &WidgetRef) -> bool {
        self.sure = None;
        self.note.clear();
        if self.page == Page::Library {
            if self.album.take().is_none() {
                return false;
            }
            self.show_grid(cx, ui, Place::Top);
            self.return_to_place(cx, ui);
            self.show_frame(cx, ui);
            return true;
        }
        let Some(page) = self.earlier.pop() else {
            return false;
        };
        self.stop(cx, ui);
        self.page = page;
        match page {
            Page::Camera => self.start_camera(cx, ui),
            _ => {
                self.show_grid(cx, ui, Place::Keep);
                self.show_frame(cx, ui);
            }
        }
        true
    }

    /// Goes back, or to the library if Vision was opened with something else.
    fn leave_page(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        if !self.back(cx, ui) {
            self.stop(cx, ui);
            self.page = Page::Library;
            self.look_for_files();
            self.show_grid(cx, ui, Place::Keep);
        }
    }

    fn turn_to(&mut self, page: Page) {
        if self.page != page {
            self.earlier.push(self.page);
        }
        self.page = page;
        self.note.clear();
        self.sure = None;
    }

    // The library

    fn tiles(&self) -> Vec<Arc<Item>> {
        if let (Tab::Albums, Some(folder)) = (self.tab, &self.album) {
            return self.library.all().filter(|item| item.path.parent() == Some(folder)).cloned().collect();
        }
        let wanted = |item: &&Arc<Item>| match self.tab {
            Tab::Photos => !item.video,
            Tab::Videos => item.video,
            _ => true,
        };
        self.library.items.iter().filter(wanted).cloned().collect()
    }

    fn showing_trash(&self) -> bool {
        self.tab == Tab::Albums && self.album.as_deref().is_some_and(trash::is_trash)
    }

    fn showing_albums(&self) -> bool {
        self.tab == Tab::Albums && self.album.is_none()
    }

    fn show_grid(&mut self, cx: &mut Cx, ui: &WidgetRef, place: Place) {
        if self.album.is_some() && self.tiles().is_empty() {
            self.album = None;
        }
        let films = self.loader.as_ref().map(|loader| &loader.films);
        let (lines, columns) = if self.showing_albums() {
            let tiles = self.library.albums().into_iter().map(|album| Tile {
                item: album.cover,
                mark: String::new(),
                caption: Some((album.name, count(album.count, "item"))),
            });
            (lines(tiles.collect(), ALBUM_COLUMNS, |_| None), ALBUM_COLUMNS)
        } else {
            let tiles = self.tiles().into_iter().map(|item| Tile {
                mark: match films.and_then(|films| films.get(&key_of(&item))) {
                    Some(film) if item.video => format_clock(film.seconds),
                    _ => String::new(),
                },
                item,
                caption: None,
            });
            (lines(tiles.collect(), COLUMNS, |item| Some(month(item))), COLUMNS)
        };
        if let Some(mut grid) = ui.widget(cx, ids!(vision_grid)).borrow_mut::<VisionGrid>() {
            grid.set_lines(cx, lines, columns, place);
        }
    }

    fn return_to_place(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        if let (Some(place), Some(mut grid)) =
            (self.grid_place.take(), ui.widget(cx, ids!(vision_grid)).borrow_mut::<VisionGrid>())
        {
            grid.return_to(cx, place);
        }
    }

    fn tap_tile(&mut self, cx: &mut Cx, ui: &WidgetRef, place: usize) {
        if self.showing_albums() {
            if let Some(album) = self.library.albums().into_iter().nth(place) {
                self.grid_place = ui
                    .widget(cx, ids!(vision_grid))
                    .borrow_mut::<VisionGrid>()
                    .map(|mut grid| grid.place(cx));
                self.album = Some(album.folder);
                self.sure = None;
                self.show_grid(cx, ui, Place::Top);
                self.show_frame(cx, ui);
            }
            return;
        }
        let items = self.tiles();
        if place < items.len() {
            self.view(cx, ui, items, place, true);
        }
    }

    /// This file is new or gone.
    fn look_again_at(&mut self, path: &Path) {
        self.library.look_again(path);
        if self.scan.is_some() {
            self.changed.push(path.to_path_buf());
        }
    }

    fn look_again(&mut self, cx: &mut Cx, ui: &WidgetRef, path: &Path) {
        self.look_again_at(path);
        // Its tiles are counted, so they always have to be those of the library.
        if self.page == Page::Library {
            self.show_grid(cx, ui, Place::Keep);
        }
    }

    // One picture

    fn view(&mut self, cx: &mut Cx, ui: &WidgetRef, items: Vec<Arc<Item>>, place: usize, play: bool) {
        self.turn_to(Page::View);
        self.showing = items;
        self.place = place;
        with_stage(ui, cx, ids!(vision_stage), |stage, cx| stage.show(cx));
        self.show_item(cx, ui, play);
    }

    /// The item that many places after the one on the stage.
    fn beside(&self, step: isize) -> Option<&Arc<Item>> {
        self.showing.get(self.place.checked_add_signed(step)?)
    }

    fn neighbours(&self) -> (bool, bool) {
        (self.beside(-1).is_some(), self.beside(1).is_some())
    }

    fn item(&self) -> Option<Arc<Item>> {
        self.beside(0).cloned()
    }

    fn still(&self, cx: &mut Cx, key: &str) -> Option<Picture> {
        let texture = self.loader.as_ref()?.stills.borrow().textures.get(key)?.clone();
        let (width, height) = texture.get_format(cx).vec_width_height()?;
        Some(Picture { texture, width: width as f64, height: height as f64, mirror: false, whole: false })
    }

    /// Fills the stage for the item at `place`, with its neighbours ready beside it.
    fn show_item(&mut self, cx: &mut Cx, ui: &WidgetRef, play: bool) {
        self.sure = None;
        self.no_trash = false;
        self.note.clear();
        self.size = None;
        self.stop_film(cx, ui);
        let Some(item) = self.item() else { return };
        let neighbours = self.neighbours();
        with_stage(ui, cx, ids!(vision_stage), |stage, cx| {
            stage.set_neighbours(neighbours);
            stage.set_playable(cx, item.video && !play);
        });
        // Until the whole pictures are there, their stills do.
        for step in [-1, 0, 1] {
            let Some(still) = self.beside(step).and_then(|item| self.still(cx, &key_of(item))) else {
                continue;
            };
            with_stage(ui, cx, ids!(vision_stage), |stage, cx| {
                // A neighbour that has just been the picture on the stage is whole already.
                if !stage.has(step) {
                    stage.set_picture(cx, step, still);
                }
            });
        }
        self.ask_for_photos(cx, ui);
        self.ask_for_videos();
        if item.video && play {
            self.play(cx, ui);
        }
        self.show_frame(cx, ui);
    }

    /// Has the photos opened that the stage and its sides do not have yet.
    fn ask_for_photos(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let mut missing = Vec::new();
        for step in NEAREST_FIRST {
            let Some(item) = self.beside(step).filter(|item| !item.video) else { continue };
            let path = item.path.clone();
            match with_stage(ui, cx, ids!(vision_stage), |stage, _| stage.whole_size(step)).flatten() {
                Some(size) if step == 0 => self.size = Some(size),
                Some(_) => {}
                None => missing.push(path),
            }
        }
        if let Some(loader) = &self.loader {
            loader.open(missing);
        }
    }

    /// Videos come as their stills, which the grid may not have made yet.
    fn ask_for_videos(&mut self) {
        let near = NEAREST_FIRST.into_iter().filter_map(|step| self.beside(step));
        let videos = near.filter(|item| item.video).cloned().collect();
        if let Some(loader) = &mut self.loader {
            loader.look_into(videos);
        }
    }

    fn picture_is_ready(&mut self, cx: &mut Cx, ui: &WidgetRef, path: &Path, result: Result<Decoded, String>) {
        let Some(place) = self.showing.iter().position(|item| item.path == path) else {
            return;
        };
        let step = place as isize - self.place as isize;
        if self.page != Page::View || step.abs() > 1 {
            return;
        }
        match result {
            Ok(decoded) => {
                let (width, height) = (decoded.width, decoded.height);
                let texture = decoded.image.into_new_mip_texture(cx);
                let picture =
                    Picture { texture, width: width as f64, height: height as f64, mirror: false, whole: true };
                with_stage(ui, cx, ids!(vision_stage), |stage, cx| stage.set_picture(cx, step, picture));
                if step == 0 {
                    self.size = Some((width, height));
                }
            }
            Err(error) => {
                log!("mobile-os-shell: Vision: {}: {error}", path.display());
                if step == 0 {
                    self.note = "This picture cannot be shown. The file may be damaged or too large.".to_string();
                }
            }
        }
        if step == 0 {
            self.show_frame(cx, ui);
        }
    }

    /// Whether this is the second tap on something that cannot be undone.
    fn is_sure(&mut self) -> bool {
        let sure = self.sure.take().is_some_and(|since| since.elapsed() < SURE_FOR);
        if !sure {
            self.sure = Some(Instant::now());
        }
        sure
    }

    /// Moves what is on the stage to the trash, or deletes it for good if it is there already or
    /// cannot go there.
    fn delete(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let Some(item) = self.item() else { return };
        if !self.is_sure() {
            return;
        }
        self.stop_film(cx, ui);
        if self.no_trash || trash::holds(&item.path) {
            if let Err(error) = trash::destroy(&item.path) {
                self.note = format!("It was not deleted: {error}");
                return;
            }
        } else {
            let missing = || std::io::Error::other("there is no home directory");
            let thrown = trash::folder().ok_or_else(missing).and_then(|trash| trash::throw_away(&item.path, &trash));
            match thrown {
                Ok(place) => self.look_again(cx, ui, &place),
                // Its folder tells that it is gone already.
                Err(_) if !item.path.exists() => {}
                Err(error) => {
                    self.no_trash = true;
                    self.note = format!("The trash cannot take it: {error}. It can only be deleted for good.");
                    return;
                }
            }
        }
        self.take_off_stage(cx, ui, &item);
    }

    fn restore(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let Some(item) = self.item() else { return };
        if self.restored.is_some_and(|since| since.elapsed() < DOUBLE_TAP) {
            return;
        }
        self.stop_film(cx, ui);
        match trash::bring_back(&item.path) {
            Ok(place) => {
                self.restored = Some(Instant::now());
                self.look_again(cx, ui, &place);
                self.take_off_stage(cx, ui, &item);
                self.note = format!("{} is back in {}.", name_of(&place), place.parent().map(album_name).unwrap_or_default());
            }
            Err(error) => self.note = error,
        }
    }

    fn empty_trash(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        if !self.is_sure() {
            return;
        }
        let mut problem = None;
        for item in self.library.trash.clone() {
            if let Err(error) = trash::destroy(&item.path) {
                problem = Some(format!("{} was not deleted: {error}", name_of(&item.path)));
            }
            self.look_again_at(&item.path);
        }
        self.back(cx, ui);
        self.note = problem.unwrap_or_default();
    }

    /// Goes on to the next picture, because this one is no longer where it was.
    fn take_off_stage(&mut self, cx: &mut Cx, ui: &WidgetRef, item: &Item) {
        self.look_again(cx, ui, &item.path);
        self.showing.remove(self.place);
        if self.lens.last.as_ref() == Some(&item.path) {
            self.lens.last = None;
        }
        if self.showing.is_empty() {
            self.leave_page(cx, ui);
            return;
        }
        self.place = self.place.min(self.showing.len() - 1);
        with_stage(ui, cx, ids!(vision_stage), |stage, cx| stage.show(cx));
        self.show_item(cx, ui, false);
    }

    // Videos

    fn film_details(&self) -> Option<Film> {
        self.loader.as_ref()?.films.get(&key_of(&*self.item()?)).copied()
    }

    fn play(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let Some(item) = self.item().filter(|item| item.video) else { return };
        self.note.clear();
        self.player = Player::Wanted;
        with_stage(ui, cx, ids!(vision_stage), |stage, cx| stage.set_playable(cx, false));
        if let Some(loader) = &mut self.loader {
            loader.look_into(vec![item]);
        }
        self.start_wanted_film(cx, ui);
        if self.player != Player::Idle {
            self.wishes.push(Wish::Quiet);
        }
    }

    /// Starts the video once its turn is known and the player has let go of the last one.
    fn start_wanted_film(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let (Player::Wanted, Some(item), Some(loader)) = (self.player, self.item(), &self.loader) else {
            return;
        };
        let Some(film) = self.film_details() else {
            if loader.is_no_film(&key_of(&item)) {
                self.player = Player::Idle;
                self.note = NO_VIDEO.to_string();
                with_stage(ui, cx, ids!(vision_stage), |stage, cx| stage.set_playable(cx, true));
                self.show_frame(cx, ui);
            }
            return;
        };
        let movie = movie(ui, cx);
        if !movie.is_unprepared() {
            movie.stop_and_cleanup_resources(cx);
            return;
        }
        movie.set_source(VideoDataSource::Filesystem { path: item.path.to_string_lossy().into_owned() });
        movie.begin_playback(cx);
        self.player = Player::Open;
        self.film_length = film.seconds;
        self.film_size = None;
        self.sought = None;
        self.film_muted = false;
        self.show_frame(cx, ui);
    }

    fn stop_film(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        self.scrubbing = None;
        if std::mem::take(&mut self.player) == Player::Open {
            movie(ui, cx).stop_and_cleanup_resources(cx);
            with_stage(ui, cx, ids!(vision_stage), |stage, cx| stage.set_playing(cx, None));
        }
    }

    fn toggle_film(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let movie = movie(ui, cx);
        if self.player != Player::Open {
            self.play(cx, ui);
        } else if movie.is_playing() {
            movie.pause_playback(cx);
        } else if movie.is_paused() {
            self.wishes.push(Wish::Quiet);
            movie.resume_playback(cx);
        } else if movie.has_completed() {
            self.wishes.push(Wish::Quiet);
            // The player only resumes what is paused.
            movie.pause_playback(cx);
            movie.seek_to(cx, 0);
            movie.resume_playback(cx);
        }
    }

    fn follow_film(&mut self, cx: &mut Cx, ui: &WidgetRef, event: &Event) {
        match event {
            Event::VideoPlaybackPrepared(event) => {
                self.film_size = Some((event.video_width as f64, event.video_height as f64));
                if event.duration > 0 {
                    self.film_length = event.duration as f64 / 1000.0;
                }
                self.show_frame(cx, ui);
            }
            Event::VideoTextureUpdated(_) if self.player == Player::Open => {
                if let (Some((width, height)), Some(film)) = (self.film_size, self.film_details()) {
                    let playing = Playing { width, height, turn: film.turn };
                    with_stage(ui, cx, ids!(vision_stage), |stage, cx| stage.set_playing(cx, Some(playing)));
                }
                if !self.progress_shown.is_some_and(|shown| shown.elapsed() < Duration::from_millis(200)) {
                    self.sought = None;
                    self.progress_shown = Some(Instant::now());
                    self.show_progress(cx, ui);
                }
            }
            Event::VideoPlaybackCompleted(_) if self.player == Player::Open => self.show_frame(cx, ui),
            Event::VideoPlaybackResourcesReleased(_) => self.start_wanted_film(cx, ui),
            Event::VideoDecodingError(event) if self.player == Player::Open => {
                self.player = Player::Idle;
                log!("mobile-os-shell: Vision: {}", event.error);
                // The service could read the file, so the fault may lie elsewhere.
                self.note = format!("This video cannot be played. {}", event.error);
                with_stage(ui, cx, ids!(vision_stage), |stage, cx| {
                    stage.set_playing(cx, None);
                    stage.set_playable(cx, true);
                });
                self.show_frame(cx, ui);
            }
            _ => {}
        }
    }

    fn scrub(&mut self, cx: &mut Cx, ui: &WidgetRef, pointer: Pointer) {
        if self.player != Player::Open || self.film_length <= 0.0 {
            self.scrubbing = None;
            return;
        }
        if self.bare && matches!(pointer, Pointer::Down(_)) {
            return;
        }
        let line = ui.widget(cx, ids!(vision_progress)).area().rect(cx);
        match scrub(&mut self.scrubbing, line, self.film_length, pointer) {
            Scrub::Nothing => return,
            Scrub::Held => {}
            Scrub::LetGo(place) => {
                let movie = movie(ui, cx);
                let again = movie.has_completed();
                if again {
                    movie.pause_playback(cx);
                }
                movie.seek_to(cx, (place * 1000.0) as u64);
                if again {
                    movie.resume_playback(cx);
                }
                self.sought = Some(place);
                self.progress_shown = Some(Instant::now());
            }
        }
        self.show_progress(cx, ui);
    }

    // The camera

    fn ask_service(&mut self, request: Value) -> bool {
        match self.service.keep_running(SERVICE, &[]).and_then(|()| self.service.ask(request)) {
            Ok(()) => true,
            Err(error) => {
                self.note = error;
                false
            }
        }
    }

    fn start_camera(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        self.stop_film(cx, ui);
        self.turn_to(Page::Camera);
        self.lens.reset();
        with_stage(ui, cx, ids!(vision_finder), |stage, cx| stage.show(cx));
        self.ask_service(json!({"do": "open_camera", "place": self.lens.place}));
        self.show_frame(cx, ui);
    }

    fn close_camera(&mut self) {
        if self.page == Page::Camera {
            // An unfinished recording is completed.
            if let Err(error) = self.service.ask(json!({"do": "close_camera"})) {
                log!("mobile-os-shell: {error}");
            }
        }
        self.lens.reset();
    }

    fn press_shutter(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        if !self.lens.open {
            // It is still being opened, unless a note says why it is not.
            if !self.note.is_empty() {
                self.start_camera(cx, ui);
            }
            return;
        }
        self.note.clear();
        if self.lens.recording {
            self.lens.recording = !self.ask_service(json!({"do": "stop_recording"}));
        } else if self.lens.filming {
            self.wishes.push(Wish::Quiet);
            self.lens.recording = self.ask_service(json!({"do": "record"}));
        } else if !self.lens.shooting {
            self.lens.shooting = self.ask_service(json!({"do": "shoot"}));
        }
    }

    /// Tells the service where the page has the finder. The service shows there what the camera sees.
    fn place_finder(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let place = crate::pixels(ui, cx, ids!(vision_finder));
        let (left, top, width, height) = place;
        if width == 0 || height == 0 || self.lens.finder == Some(place) {
            return;
        }
        match self.service.ask(json!({"do": "finder", "box": [left, top, width, height]})) {
            Ok(()) => self.lens.finder = Some(place),
            Err(error) => log!("mobile-os-shell: {error}"),
        }
    }

    fn show_camera_picture(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let Some((event, bytes)) = self.service.take_data() else { return };
        // The service prepares the next picture only now, so it never works for pictures that nobody sees.
        if let Err(error) = self.service.ask(json!({"do": "picture"})) {
            log!("mobile-os-shell: {error}");
        }
        let size = |name: &str| event[name].as_u64().unwrap_or(0) as usize;
        let (width, height) = (size("width"), size("height"));
        if self.page != Page::Camera || !self.lens.open || width == 0 || bytes.len() != width * height * 4 {
            return;
        }
        let mut data: Vec<u32> = bytes
            .chunks_exact(4)
            .map(|pixel| 0xff000000 | u32::from_le_bytes([pixel[0], pixel[1], pixel[2], 0]))
            .collect();
        match &self.lens.texture {
            Some((texture, known_width, known_height)) if (*known_width, *known_height) == (width, height) => {
                texture.swap_vec_u32(cx, &mut data);
                ui.widget(cx, ids!(vision_finder)).redraw(cx);
            }
            _ => {
                let texture = Texture::new_with_format(cx, TextureFormat::VecBGRAu8_32 {
                    width,
                    height,
                    data: Some(data),
                    updated: TextureUpdated::Full,
                });
                let picture = Picture {
                    texture: texture.clone(),
                    width: width as f64,
                    height: height as f64,
                    // People know themselves from mirrors. The photo is not mirrored.
                    mirror: self.lens.front,
                    whole: false,
                };
                with_stage(ui, cx, ids!(vision_finder), |stage, cx| stage.set_picture(cx, 0, picture));
                self.lens.texture = Some((texture, width, height));
            }
        }
    }

    fn follow_service(&mut self, cx: &mut Cx, ui: &WidgetRef) -> bool {
        let (events, stopped) = self.service.events();
        let changed = !events.is_empty() || stopped;
        for event in events {
            let path = event["path"].as_str().map(PathBuf::from);
            let message = event["message"].as_str().map(str::to_string);
            match event["event"].as_str().unwrap_or_default() {
                "described" => {
                    let Some(path) = path else { continue };
                    let error = event["error"].as_str();
                    if let Some(error) = error {
                        log!("mobile-os-shell: Vision: {}: {error}", path.display());
                    }
                    let item = self.library.all().chain(&self.showing).find(|item| item.path == path).cloned();
                    if let Some(loader) = &mut self.loader {
                        loader.described(&path, Film::from_value(&event), error.is_none());
                        loader.look_into(item.into_iter().collect());
                    }
                    self.start_wanted_film(cx, ui);
                    // The service is free for the next one, which is wanted anew: the user may have
                    // gone on in the meantime.
                    match self.page {
                        Page::Library => self.show_grid(cx, ui, Place::Keep),
                        Page::View => self.ask_for_videos(),
                        Page::Camera => {}
                    }
                }
                "camera" if self.page == Page::Camera => {
                    self.lens.open = true;
                    self.lens.place = event["place"].as_u64().unwrap_or(0);
                    self.lens.count = event["count"].as_u64().unwrap_or(1);
                    self.lens.front = event["front"].as_bool().unwrap_or(false);
                    self.lens.texture = None;
                    self.note.clear();
                }
                "camera_failed" if self.page == Page::Camera => {
                    self.lens.open = false;
                    self.lens.recording = false;
                    self.lens.shooting = false;
                    self.lens.since = None;
                    self.note = message.unwrap_or_default();
                }
                "problem" => {
                    match event["for"].as_str() {
                        Some("record") => self.lens.recording = false,
                        Some("shoot") => self.lens.shooting = false,
                        _ => {}
                    }
                    self.note = message.unwrap_or_default();
                }
                "shot" => {
                    self.lens.shooting = false;
                    if let Some(path) = path {
                        self.look_again(cx, ui, &path);
                        self.lens.last = Some(path);
                    }
                }
                "recording" => {
                    self.lens.since = Some(Instant::now());
                    if event["sound"] == false {
                        self.note = "No microphone was found. This recording has no sound.".to_string();
                    }
                }
                "recorded" => {
                    self.lens.recording = false;
                    self.lens.since = None;
                    self.note = message.unwrap_or_default();
                    if let Some(path) = path {
                        self.look_again(cx, ui, &path);
                        self.lens.last = Some(path);
                    }
                }
                "camera" | "camera_failed" => {}
                other => log!("mobile-os-shell: Vision: unknown event {other}"),
            }
        }
        if stopped {
            self.ask_again = true;
            if let Some(loader) = &mut self.loader {
                loader.service_crashed();
            }
            self.start_wanted_film(cx, ui);
            if self.page == Page::Camera {
                self.lens.reset();
                self.note = "The camera stopped.".to_string();
            }
        }
        changed
    }

    fn open_last_shot(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let Some(last) = self.lens.last.clone() else { return };
        let Some(place) = self.library.items.iter().position(|item| item.path == last) else {
            return;
        };
        let items = self.library.items.clone();
        self.close_camera();
        self.view(cx, ui, items, place, false);
    }

    // Input

    pub fn handle_actions(&mut self, cx: &mut Cx, ui: &WidgetRef, actions: &Actions) {
        let clicked = |cx: &mut Cx, id: &[LiveId]| ui.button(cx, id).clicked(actions);
        for (id, tab) in [
            (ids!(vision_tab_all), Tab::All),
            (ids!(vision_tab_photos), Tab::Photos),
            (ids!(vision_tab_videos), Tab::Videos),
            (ids!(vision_tab_albums), Tab::Albums),
        ] {
            if clicked(cx, id) {
                self.tab = tab;
                self.album = None;
                self.sure = None;
                self.show_grid(cx, ui, Place::Top);
            }
        }
        if clicked(cx, ids!(vision_album_back)) || clicked(cx, ids!(vision_back)) || clicked(cx, ids!(vision_lens_back)) {
            self.leave_page(cx, ui);
        }
        if clicked(cx, ids!(vision_camera)) {
            self.start_camera(cx, ui);
        }
        if clicked(cx, ids!(vision_play)) {
            self.toggle_film(cx, ui);
        }
        if clicked(cx, ids!(vision_sound)) && self.player == Player::Open {
            let movie = movie(ui, cx);
            self.film_muted = !self.film_muted;
            if self.film_muted {
                movie.mute_playback(cx);
            } else {
                movie.unmute_playback(cx);
            }
        }
        if clicked(cx, ids!(vision_turn)) {
            with_stage(ui, cx, ids!(vision_stage), |stage, cx| stage.turn_right(cx));
        }
        if clicked(cx, ids!(vision_email)) {
            if let Some(item) = self.item() {
                self.wishes.push(Wish::Email(item.path.clone()));
            }
        }
        if clicked(cx, ids!(vision_delete)) {
            self.delete(cx, ui);
        }
        if clicked(cx, ids!(vision_restore)) {
            self.restore(cx, ui);
        }
        if clicked(cx, ids!(vision_empty_trash)) {
            self.empty_trash(cx, ui);
        }
        for (id, filming) in [(ids!(vision_photo_mode), false), (ids!(vision_video_mode), true)] {
            if clicked(cx, id) && !self.lens.recording {
                self.lens.filming = filming;
            }
        }
        if clicked(cx, ids!(vision_shutter)) {
            self.press_shutter(cx, ui);
        }
        if clicked(cx, ids!(vision_flip)) && !self.lens.recording && self.lens.count > 1 {
            let place = self.lens.place + 1;
            self.ask_service(json!({"do": "open_camera", "place": place}));
        }
        if clicked(cx, ids!(vision_last)) && !self.lens.recording {
            self.open_last_shot(cx, ui);
        }
        if !actions.is_empty() {
            self.show_frame(cx, ui);
        }
    }

    /// Follows the finger, the clock and the video. Called for every event while Vision is open.
    pub fn handle_event(&mut self, cx: &mut Cx, ui: &WidgetRef, event: &Event) {
        self.follow_film(cx, ui, event);
        if self.page == Page::View {
            let mut action = with_stage(ui, cx, ids!(vision_stage), |stage, cx| stage.pass_time(cx, event)).flatten();
            if let Some(pointer) = pointer(event) {
                self.scrub(cx, ui, pointer);
                if self.scrubbing.is_none() {
                    let followed = with_stage(ui, cx, ids!(vision_stage), |stage, cx| stage.follow(cx, pointer));
                    action = action.or(followed.flatten());
                }
            }
            match action {
                Some(StageAction::Tap) => {
                    let video = self.item().is_some_and(|item| item.video);
                    if video && self.player == Player::Idle {
                        self.play(cx, ui);
                    } else {
                        self.bare = !self.bare;
                    }
                    self.show_frame(cx, ui);
                }
                Some(StageAction::Step(step)) => {
                    if let Some(place) = self.place.checked_add_signed(step) {
                        self.place = place.min(self.showing.len().saturating_sub(1));
                    }
                    self.show_item(cx, ui, false);
                }
                None => {}
            }
        } else if self.page == Page::Library {
            if let Some(pointer) = pointer(event) {
                let tapped = ui
                    .widget(cx, ids!(vision_grid))
                    .borrow_mut::<VisionGrid>()
                    .and_then(|mut grid| grid.follow(cx, pointer));
                if let Some(place) = tapped {
                    self.tap_tile(cx, ui, place);
                }
            }
        } else if matches!(event, Event::Draw(_)) {
            self.place_finder(cx, ui);
        }
    }

    /// Dragging along a video or a large picture can end up looking like a swipe back.
    pub fn holding(&self, cx: &mut Cx, ui: &WidgetRef) -> bool {
        self.scrubbing.is_some()
            || self.page == Page::View
                && with_stage(ui, cx, ids!(vision_stage), |stage, _| stage.holding()).unwrap_or(false)
    }

    /// Follows the scan, the workers and the service. Returns true if Home's slate has to change.
    pub fn use_zone(&mut self, zone: &str) {
        self.service.tell_zone(zone);
    }

    pub fn poll(&mut self, cx: &mut Cx, ui: &WidgetRef) -> bool {
        #[cfg(unix)]
        if let Some(path) = self.door.as_ref().and_then(|door| door.try_iter().last()) {
            self.wishes.push(Wish::Show(path));
        }
        let mut changed = false;
        if let Some(mut library) = self.scan.as_ref().and_then(|scan| match scan.try_recv() {
            Ok(library) => Some(library),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Library::default()),
        }) {
            self.scan = None;
            self.scanned = true;
            for path in self.changed.drain(..) {
                library.look_again(&path);
            }
            if self.library != library {
                self.library = library;
                if self.open && self.page == Page::Library {
                    self.show_grid(cx, ui, Place::Keep);
                }
            }
            if let Some(loader) = &self.loader {
                loader.tidy(self.library.all());
            }
            changed = true;
        }
        if !self.open {
            return changed;
        }
        self.follow_workers(cx, ui);
        self.show_camera_picture(cx, ui);
        if self.follow_service(cx, ui) || changed {
            self.show_frame(cx, ui);
        }
        changed
    }

    fn follow_workers(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let Some(loader) = &mut self.loader else { return };
        loader.follow_wishes();
        let mut lengths = false;
        let mut stills = false;
        let mut nameless = false;
        for done in loader.finished() {
            match done {
                Done::Picture { path, result } => self.picture_is_ready(cx, ui, &path, result),
                Done::Gone(key) => {
                    let Some(loader) = &mut self.loader else { return };
                    loader.put_back(&key);
                }
                Done::Unknown { key, item } => {
                    let Some(loader) = &mut self.loader else { return };
                    if !loader.may_ask() {
                        loader.put_back(&key);
                        continue;
                    }
                    let still = loader.still_file(&key);
                    let (Some(path), Some(still)) = (item.path.to_str(), still.to_str()) else {
                        log!("mobile-os-shell: Vision: {}: a name that is no text", item.path.display());
                        loader.give_up(key);
                        nameless = true;
                        continue;
                    };
                    let request = json!({"do": "describe", "path": path, "picture": still});
                    match self.service.keep_running(SERVICE, &[]).and_then(|()| self.service.ask(request)) {
                        Ok(()) => loader.asked(key),
                        Err(_) => {
                            loader.put_back(&key);
                            self.ask_again = true;
                        }
                    }
                }
                Done::Still { key, result, film } => {
                    let Some(loader) = &mut self.loader else { return };
                    if let Some(film) = film {
                        lengths |= loader.films.insert(key.clone(), film).is_none();
                    }
                    match result {
                        Ok(image) => {
                            loader.keep(cx, key.clone(), image);
                            stills = true;
                            self.still_is_ready(cx, ui, &key);
                        }
                        Err(error) => {
                            log!("mobile-os-shell: Vision: {error}");
                            loader.give_up(key);
                        }
                    }
                }
            }
        }
        if lengths || nameless {
            self.start_wanted_film(cx, ui);
        }
        if self.page == Page::Library {
            if lengths {
                self.show_grid(cx, ui, Place::Keep);
            } else if stills {
                ui.widget(cx, ids!(vision_grid)).redraw(cx);
            }
        }
    }

    /// Gives the stage the still of a video beside or on it.
    fn still_is_ready(&mut self, cx: &mut Cx, ui: &WidgetRef, key: &str) {
        if self.page != Page::View {
            return;
        }
        for step in [-1, 0, 1] {
            if !self.beside(step).is_some_and(|item| item.video && key_of(item) == key) {
                continue;
            }
            if let Some(still) = self.still(cx, key) {
                with_stage(ui, cx, ids!(vision_stage), |stage, cx| stage.set_picture(cx, step, still));
            }
        }
    }

    /// Runs once a second.
    pub fn tick(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        if !self.open {
            if std::mem::take(&mut self.just_left) {
                stills::return_memory();
            }
            return;
        }
        if std::mem::take(&mut self.ask_again) {
            if self.page == Page::View {
                self.ask_for_videos();
            } else {
                ui.widget(cx, ids!(vision_grid)).redraw(cx);
            }
        }
        if self.sure.is_some_and(|since| since.elapsed() >= SURE_FOR) {
            self.sure = None;
            self.show_frame(cx, ui);
        } else if self.lens.since.is_some() {
            self.show_frame(cx, ui);
        }
        // A video that ended or was paused by the player itself.
        self.show_play_button(cx, ui);
    }

    // Output

    fn show_frame(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let visible = |cx: &mut Cx, id: &[LiveId], visible: bool| ui.widget(cx, id).set_visible(cx, visible);
        visible(cx, ids!(vision_library), self.page == Page::Library);
        visible(cx, ids!(vision_look), self.page == Page::View);
        visible(cx, ids!(vision_lens), self.page == Page::Camera);
        match self.page {
            Page::Library => self.show_library(cx, ui),
            Page::View => self.show_view(cx, ui),
            Page::Camera => self.show_lens(cx, ui),
        }
    }

    fn show_library(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        for (id, tab) in [
            (ids!(vision_tab_all), Tab::All),
            (ids!(vision_tab_photos), Tab::Photos),
            (ids!(vision_tab_videos), Tab::Videos),
            (ids!(vision_tab_albums), Tab::Albums),
        ] {
            choose_tab(cx, ui, id, self.tab == tab);
        }
        ui.label(cx, ids!(vision_summary)).set_text(cx, &self.summary());
        let album = self.album.as_ref().map(|folder| format!("←  {}", album_name(folder)));
        ui.widget(cx, ids!(vision_album_back)).set_visible(cx, album.is_some());
        ui.button(cx, ids!(vision_album_back)).set_text(cx, &album.unwrap_or_default());
        let empty = self.tiles().is_empty();
        ui.widget(cx, ids!(vision_grid)).set_visible(cx, !empty);
        ui.widget(cx, ids!(vision_empty)).set_visible(cx, empty);
        let mut text = if !self.scanned {
            "Looking for photos and videos…".to_string()
        } else {
            let things = match self.tab {
                Tab::Photos => "photos",
                Tab::Videos => "videos",
                _ => "photos or videos",
            };
            format!("No {things} yet.\n\nVision looks in Pictures, Videos, Downloads and DCIM.")
        };
        if self.library.unsupported > 0 {
            text += &format!("\n\n{} cannot be shown, such as HEIC.", count(self.library.unsupported, "picture"));
        }
        ui.label(cx, ids!(vision_empty_text)).set_text(cx, &text);
        show_note(cx, ui, ids!(vision_note), &self.note);
        let trash = self.showing_trash();
        ui.widget(cx, ids!(vision_camera)).set_visible(cx, !trash);
        ui.widget(cx, ids!(vision_empty_trash)).set_visible(cx, trash);
        ui.button(cx, ids!(vision_empty_trash))
            .set_text(cx, if self.sure.is_some() { "SURE?" } else { "EMPTY TRASH" });
    }

    fn show_view(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let Some(item) = self.item() else { return };
        ui.button(cx, ids!(vision_back)).set_text(cx, &format!("←  {}", moment(&item)));
        let size = self.size.or_else(|| {
            let film = self.film_details()?;
            let turned = film.turn % 2 == 1;
            Some(if turned { (film.height, film.width) } else { (film.width, film.height) })
        });
        let mut detail = name_of(&item.path);
        if let Some((width, height)) = size {
            detail += &format!("  ·  {width} × {height}");
        }
        detail += &format!("  ·  {}", format_size(item.size));
        ui.label(cx, ids!(vision_detail)).set_text(cx, &detail);
        for id in [ids!(vision_back), ids!(vision_detail), ids!(vision_actions)] {
            ui.widget(cx, id).set_visible(cx, !self.bare);
        }
        for id in [ids!(vision_film), ids!(vision_play), ids!(vision_sound)] {
            ui.widget(cx, id).set_visible(cx, !self.bare && item.video);
        }
        show_note(cx, ui, ids!(vision_view_note), &self.note);
        let trashed = trash::holds(&item.path);
        ui.widget(cx, ids!(vision_email)).set_visible(cx, !trashed);
        ui.widget(cx, ids!(vision_restore)).set_visible(cx, trashed);
        ui.button(cx, ids!(vision_delete)).set_text(cx, match self.sure {
            Some(_) => "SURE?",
            None if trashed || self.no_trash => "DELETE\nFOR GOOD",
            None => "DELETE",
        });
        ui.button(cx, ids!(vision_sound))
            .set_text(cx, if self.film_muted { "SOUND\nOFF" } else { "SOUND\nON" });
        self.show_play_button(cx, ui);
        self.show_progress(cx, ui);
        ui.widget(cx, ids!(vision_look)).redraw(cx);
    }

    fn show_play_button(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        if self.page != Page::View {
            return;
        }
        let movie = movie(ui, cx);
        // A video that is still being opened will play.
        let playing = match self.player {
            Player::Idle => false,
            Player::Wanted => true,
            Player::Open => !movie.is_paused() && !movie.has_completed(),
        };
        if std::mem::replace(&mut self.shown_playing, playing) == playing {
            return;
        }
        let playing = if playing { 1.0f32 } else { 0.0 };
        let mut button = ui.widget(cx, ids!(vision_play));
        script_apply_eval!(cx, button, {draw_bg.playing: #(playing)});
        button.redraw(cx);
    }

    fn show_progress(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let (position, length) = if self.player == Player::Open {
            let movie = movie(ui, cx);
            let position = self.scrubbing.or(self.sought).unwrap_or_else(|| {
                if movie.has_completed() { self.film_length } else { movie.current_position_ms() as f64 / 1000.0 }
            });
            (position, self.film_length)
        } else {
            (0.0, self.film_details().map_or(0.0, |film| film.seconds))
        };
        let progress = if length > 0.0 { (position / length).clamp(0.0, 1.0) } else { 0.0 } as f32;
        let mut line = ui.widget(cx, ids!(vision_progress));
        script_apply_eval!(cx, line, {draw_bg.progress: #(progress)});
        line.redraw(cx);
        ui.label(cx, ids!(vision_elapsed)).set_text(cx, &format_clock(position));
        ui.label(cx, ids!(vision_length)).set_text(cx, &format_clock(length));
    }

    fn show_lens(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let lens = &self.lens;
        let time = lens.since.map(|since| format!("●  {}", format_clock(since.elapsed().as_secs_f64())));
        ui.label(cx, ids!(vision_lens_time)).set_text(cx, &time.unwrap_or_default());
        choose_tab(cx, ui, ids!(vision_photo_mode), !lens.filming);
        choose_tab(cx, ui, ids!(vision_video_mode), lens.filming);
        let flag = |on: bool| if on { 1.0f32 } else { 0.0 };
        let mut shutter = ui.widget(cx, ids!(vision_shutter));
        script_apply_eval!(cx, shutter, {
            draw_bg.filming: #(flag(lens.filming)),
            draw_bg.recording: #(flag(lens.recording)),
            draw_bg.ready: #(flag(lens.open && !lens.shooting))
        });
        shutter.redraw(cx);
        let free = !lens.recording;
        ui.button(cx, ids!(vision_flip))
            .set_text(cx, if lens.count > 1 && free { "SWITCH\nCAMERA" } else { "" });
        ui.button(cx, ids!(vision_last))
            .set_text(cx, if lens.last.is_some() && free { "VIEW\nLAST" } else { "" });
        let text = match (self.note.as_str(), lens.open) {
            ("", false) => "Opening the camera…".to_string(),
            (note, false) => format!("{note} Tap the button to try again."),
            (note, true) => note.to_string(),
        };
        show_note(cx, ui, ids!(vision_lens_note), &text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, video: bool) -> Arc<Item> {
        Arc::new(Item {
            path: PathBuf::from("/p").join(name),
            video,
            taken: (2026, 12, 27, 22, 5, 0),
            size: 3_250_000,
            changed: 1,
        })
    }

    #[test]
    fn tabs_show_what_they_name() {
        let mut vision = Vision::default();
        vision.library.items = vec![item("a.jpg", false), item("b.mp4", true), item("c/d.jpg", false)];
        let mut names = |tab, album: Option<&str>| {
            vision.tab = tab;
            vision.album = album.map(PathBuf::from);
            vision.tiles().iter().map(|item| name_of(&item.path)).collect::<Vec<_>>()
        };
        assert_eq!(names(Tab::All, None), ["a.jpg", "b.mp4", "d.jpg"]);
        assert_eq!(names(Tab::Photos, None), ["a.jpg", "d.jpg"]);
        assert_eq!(names(Tab::Videos, None), ["b.mp4"]);
        assert_eq!(names(Tab::Albums, Some("/p/c")), ["d.jpg"]);
        assert_eq!(vision.summary(), "2 photos · 1 video");
    }

    #[test]
    fn details_read_well() {
        assert_eq!(moment(&item("a.jpg", false)), "December 27, 2026  10:05 PM");
        assert_eq!(month(&item("a.jpg", false)), "December 2026");
        assert_eq!([14, 181_000, 3_250_000, 4_000_000_000].map(format_size), ["1 KB", "181 KB", "3.2 MB", "4.0 GB"]);
    }

    #[test]
    fn the_first_and_last_picture_have_one_neighbour() {
        let mut vision = Vision::default();
        vision.showing = vec![item("a.jpg", false), item("b.jpg", false)];
        assert_eq!(vision.neighbours(), (false, true));
        vision.place = 1;
        assert_eq!(vision.neighbours(), (true, false));
    }
}
