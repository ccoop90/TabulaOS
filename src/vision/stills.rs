//! Small stills for the grid and whole pictures for the viewer, made beside the screen.

use super::decoder::{self, Decoded, Size};
use super::library::Item;
use jpeg_encoder::{ColorType, Encoder};
use makepad_widgets::image_cache::ImageBuffer;
use makepad_widgets::*;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

/// More than fill the screen, so that scrolling back is quick.
const KEPT_STILLS: usize = 90;
const WORKERS: usize = 2;

/// What is known about a video before it is played.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Film {
    pub seconds: f64,
    pub width: usize,
    pub height: usize,
    /// Quarter turns to the right that bring it upright.
    pub turn: u8,
}

impl Film {
    pub fn from_value(value: &Value) -> Option<Self> {
        Some(Self {
            seconds: value["seconds"].as_f64().unwrap_or(0.0),
            width: value["width"].as_u64()? as usize,
            height: value["height"].as_u64()? as usize,
            turn: (value["turn"].as_u64()? % 4) as u8,
        })
    }
}

pub enum Done {
    Still { key: String, result: Result<ImageBuffer, String>, film: Option<Film> },
    /// There is no such file any more. It may come back, such as from the trash.
    Gone(String),
    /// A video that the service has to look into first.
    Unknown { key: String, item: Arc<Item> },
    Picture { path: PathBuf, result: Result<Decoded, String> },
}

#[derive(Default)]
struct Work {
    /// Both are taken from the end.
    stills: Vec<(String, Arc<Item>)>,
    pictures: Vec<PathBuf>,
    /// Stills that a worker or the service has in hand.
    taken: HashSet<String>,
    /// Pictures that a worker has in hand, or that Vision has not received yet.
    opening: HashSet<PathBuf>,
}

impl Work {
    /// Puts these before all others, the most wanted first.
    fn want(&mut self, wanted: Vec<(String, Arc<Item>)>) {
        for (key, item) in wanted.into_iter().rev() {
            if !self.taken.contains(&key) {
                self.stills.retain(|(other, _)| *other != key);
                self.stills.push((key, item));
            }
        }
    }

    fn open(&mut self, paths: Vec<PathBuf>) {
        self.pictures = paths.into_iter().rev().filter(|path| !self.opening.contains(path)).collect();
    }

    fn next_picture(&mut self) -> Option<PathBuf> {
        let path = self.pictures.pop()?;
        self.opening.insert(path.clone());
        Some(path)
    }
}

type Shared = Arc<(Mutex<Work>, Condvar)>;

/// The stills on hand, shared with the grid that draws them.
#[derive(Default)]
pub struct Stills {
    pub textures: HashMap<String, Texture>,
    /// Newest last.
    order: Vec<String>,
    /// What the grid shows and does not have, the most wanted first.
    pub wanted: Vec<(String, Arc<Item>)>,
    /// What the grid shows, with or without a still.
    pub visible: HashSet<String>,
}

pub type SharedStills = Rc<RefCell<Stills>>;

impl Stills {
    fn keep(&mut self, key: String, texture: Texture) {
        self.order.retain(|known| *known != key);
        self.order.push(key.clone());
        self.textures.insert(key, texture);
        let mut place = 0;
        while self.order.len() > KEPT_STILLS && place < self.order.len() {
            if self.visible.contains(&self.order[place]) {
                place += 1;
            } else {
                self.textures.remove(&self.order.remove(place));
            }
        }
    }

    /// Keeps only what the grid showed last, so that it is there at once the next time.
    pub fn forget_unseen(&mut self, cx: &mut Cx) {
        let (visible, textures) = (&self.visible, &mut self.textures);
        self.order.retain(|key| {
            let keep = visible.contains(key);
            if !keep {
                if let Some(texture) = textures.remove(key) {
                    free(cx, &texture);
                }
            }
            keep
        });
    }
}

/// Gives back the memory of a picture that nothing shows any more. Makepad itself keeps that of a
/// dropped texture until another one takes its place.
pub fn free(cx: &mut Cx, texture: &Texture) {
    texture.release(cx);
    *texture.get_format(cx) =
        TextureFormat::VecBGRAu8_32 { width: 1, height: 1, data: Some(vec![0]), updated: TextureUpdated::Full };
}

/// Lets the system have the memory back that the shell has freed. Otherwise the C library keeps
/// hundreds of megabytes after a look at a few photos, for whoever may want them next.
pub fn return_memory() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        extern "C" {
            fn malloc_trim(keep: usize) -> std::ffi::c_int;
        }
        // SAFETY: this only looks through free memory, under the C library's own locks.
        unsafe { malloc_trim(0) };
    }
}

pub struct Loader {
    folder: PathBuf,
    work: Shared,
    done: Receiver<Done>,
    pub stills: SharedStills,
    pub films: HashMap<String, Film>,
    /// Files without a still, so that they are not tried over and over.
    failed: HashSet<String>,
    /// Videos that crashed the service.
    crashed: HashSet<String>,
    /// The video that the service is looking into. The others wait here, where a more wanted one can
    /// still go before them.
    asked: Option<String>,
}

/// Names an item's still. A changed file gets a new name.
pub fn key_of(item: &Item) -> String {
    // FNV-1a: unlike the standard hasher, it is the same in every version of the shell.
    let mut hash = 0xcbf29ce484222325u64;
    let parts = [item.path.to_string_lossy().as_bytes(), &item.size.to_le_bytes(), &item.changed.to_le_bytes()]
        .concat();
    for byte in parts {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

fn lock(work: &Mutex<Work>) -> MutexGuard<'_, Work> {
    work.lock().unwrap_or_else(|work| work.into_inner())
}

impl Loader {
    pub fn new(folder: PathBuf) -> Result<Self, String> {
        fs::create_dir_all(&folder)
            .map_err(|error| format!("Cannot keep small pictures in {}: {error}", folder.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // Stills show as much as the pictures do.
            fs::set_permissions(&folder, fs::Permissions::from_mode(0o700))
                .map_err(|error| format!("Cannot protect {}: {error}", folder.display()))?;
        }
        let work = Shared::default();
        let (sender, done) = mpsc::channel();
        for number in 0..=WORKERS {
            let (work, sender, folder) = (work.clone(), sender.clone(), folder.clone());
            std::thread::Builder::new()
                .name("vision-pictures".to_string())
                // The first worker only opens pictures, which the user is waiting for.
                .spawn(move || run(&work, &sender, &folder, number == 0, decoder::decode))
                .map_err(|error| format!("Cannot read pictures: {error}"))?;
        }
        Ok(Self {
            folder,
            work,
            done,
            stills: SharedStills::default(),
            films: HashMap::new(),
            failed: HashSet::new(),
            crashed: HashSet::new(),
            asked: None,
        })
    }

    pub fn still_file(&self, key: &str) -> PathBuf {
        still_file(&self.folder, key)
    }

    /// Hands what the grid misses to the workers. What it no longer shows is dropped.
    pub fn follow_wishes(&mut self) {
        let mut wanted = std::mem::take(&mut self.stills.borrow_mut().wanted);
        if wanted.is_empty() {
            return;
        }
        wanted.retain(|(key, _)| !self.has_failed(key));
        let mut work = lock(&self.work.0);
        work.stills.clear();
        work.want(wanted);
        drop(work);
        self.work.1.notify_all();
    }

    /// Asks for what is not known yet about these videos, before anything else.
    pub fn look_into(&mut self, videos: Vec<Arc<Item>>) {
        let mut wanted: Vec<_> = videos.into_iter().map(|item| (key_of(&item), item)).collect();
        wanted.retain(|(key, _)| {
            let known = self.films.contains_key(key) && self.stills.borrow().textures.contains_key(key);
            !known && !self.has_failed(key)
        });
        lock(&self.work.0).want(wanted);
        self.work.1.notify_all();
    }

    /// Opens these pictures, the most wanted first, and no others that were asked for before.
    pub fn open(&self, paths: Vec<PathBuf>) {
        lock(&self.work.0).open(paths);
        self.work.1.notify_all();
    }

    pub fn finished(&mut self) -> Vec<Done> {
        let finished: Vec<_> = self.done.try_iter().collect();
        let mut work = lock(&self.work.0);
        for done in &finished {
            if let Done::Picture { path, .. } = done {
                work.opening.remove(path);
            }
        }
        finished
    }

    pub fn keep(&mut self, cx: &mut Cx, key: String, image: ImageBuffer) {
        lock(&self.work.0).taken.remove(&key);
        let texture = image.into_new_mip_texture(cx);
        self.stills.borrow_mut().keep(key, texture);
    }

    fn has_failed(&self, key: &str) -> bool {
        self.failed.contains(key) || self.crashed.contains(key)
    }

    /// Gives what has failed another chance, as a full storage may have been the reason. Nothing that
    /// crashed the service gets one.
    pub fn try_again(&mut self) {
        self.failed.clear();
    }

    /// Whether nothing can be found out about a video.
    pub fn is_no_film(&self, key: &str) -> bool {
        self.has_failed(key) && !self.films.contains_key(key)
    }

    pub fn give_up(&mut self, key: String) {
        lock(&self.work.0).taken.remove(&key);
        self.failed.insert(key);
    }

    /// Whether the service is free to look into a video.
    pub fn may_ask(&self) -> bool {
        self.asked.is_none()
    }

    /// The service is looking into this video.
    pub fn asked(&mut self, key: String) {
        self.asked = Some(key);
    }

    /// The service has looked into the video that was at `path`. If it has written the still, that can
    /// be wanted again.
    pub fn described(&mut self, path: &Path, film: Option<Film>, still: bool) {
        // The file may have been moved, deleted or written to since it was asked about.
        let Some(key) = self.service_is_free() else { return };
        if let Some(film) = film {
            self.films.insert(key.clone(), film);
        }
        match film.filter(|_| still) {
            Some(film) => {
                if let Err(error) = write_film(&self.folder, &key, film) {
                    log!("mobile-os-shell: Vision: {error}");
                }
            }
            None if path.exists() => {
                self.failed.insert(key);
            }
            None => {}
        }
    }

    /// The service has answered, or will not answer any more. Returns what it was looking into.
    pub fn service_is_free(&mut self) -> Option<String> {
        let key = self.asked.take()?;
        lock(&self.work.0).taken.remove(&key);
        Some(key)
    }

    /// The video that the service was looking into would make it crash again.
    pub fn service_crashed(&mut self) {
        let key = self.service_is_free();
        self.crashed.extend(key);
    }

    /// Lets a still that could not be asked for now be wanted again.
    pub fn put_back(&mut self, key: &str) {
        lock(&self.work.0).taken.remove(key);
    }

    /// Removes the stills of pictures that are gone.
    pub fn tidy<'a>(&self, items: impl Iterator<Item = &'a Arc<Item>>) {
        let known: HashSet<String> = items.map(|item| key_of(item)).collect();
        let folder = self.folder.clone();
        let started = std::thread::Builder::new().name("vision-tidy".to_string()).spawn(move || {
            for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
                let path = entry.path();
                let key = path.file_stem().map(|stem| stem.to_string_lossy().into_owned());
                if key.is_some_and(|key| !known.contains(&key)) {
                    if let Err(error) = fs::remove_file(&path) {
                        log!("mobile-os-shell: Vision: cannot remove {}: {error}", path.display());
                    }
                }
            }
        });
        if let Err(error) = started {
            log!("mobile-os-shell: Vision: {error}");
        }
    }
}

fn still_file(folder: &Path, key: &str) -> PathBuf {
    folder.join(format!("{key}.jpg"))
}

fn film_file(folder: &Path, key: &str) -> PathBuf {
    folder.join(format!("{key}.json"))
}

fn write_film(folder: &Path, key: &str, film: Film) -> Result<(), String> {
    let text = serde_json::json!({
        "seconds": film.seconds, "width": film.width, "height": film.height, "turn": film.turn,
    });
    fs::write(film_file(folder, key), text.to_string())
        .map_err(|error| format!("Cannot keep a video's details: {error}"))
}

fn read_film(folder: &Path, key: &str) -> Option<Film> {
    let text = fs::read_to_string(film_file(folder, key)).ok()?;
    Film::from_value(&serde_json::from_str(&text).ok()?)
}

fn run(
    work: &Shared,
    sender: &Sender<Done>,
    folder: &Path,
    pictures_only: bool,
    decode: fn(&Path, Size) -> Result<Decoded, String>,
) {
    enum Job {
        Still(String, Arc<Item>),
        Picture(PathBuf),
    }
    loop {
        let job = {
            let mut waiting = lock(&work.0);
            loop {
                let job = if pictures_only {
                    waiting.next_picture().map(Job::Picture)
                } else {
                    waiting.stills.pop().map(|(key, item)| {
                        waiting.taken.insert(key.clone());
                        Job::Still(key, item)
                    })
                };
                if let Some(job) = job {
                    break job;
                }
                waiting = work.1.wait(waiting).unwrap_or_else(|waiting| waiting.into_inner());
            }
        };
        let done = match job {
            Job::Picture(path) => Done::Picture { result: decode(&path, Size::Whole), path },
            Job::Still(key, item) => {
                let film = if item.video { read_film(folder, &key) } else { None };
                if item.video && film.is_none() {
                    Done::Unknown { key, item }
                } else {
                    match read_still(folder, &key, &item, decode) {
                        Err(_) if !item.path.exists() => Done::Gone(key),
                        result => Done::Still { key, result, film },
                    }
                }
            }
        };
        if sender.send(done).is_err() {
            return;
        }
        SignalToUI::set_ui_signal();
    }
}

/// The kept still, or a new one that is kept for next time.
fn read_still(
    folder: &Path,
    key: &str,
    item: &Item,
    decode: impl Fn(&Path, Size) -> Result<Decoded, String>,
) -> Result<ImageBuffer, String> {
    let file = still_file(folder, key);
    if let Ok(image) = decoder::decode_file(&file) {
        return Ok(image);
    }
    if item.video {
        // Without its details, the service makes both anew the next time.
        let _ = fs::remove_file(film_file(folder, key));
        return Err(format!("{}: the still is missing or damaged", item.path.display()));
    }
    let image = decode(&item.path, Size::Still)?.image;
    if let Err(error) = write_still(&file, &image) {
        log!("mobile-os-shell: Vision: {error}");
    }
    Ok(image)
}

fn write_still(file: &Path, image: &ImageBuffer) -> Result<(), String> {
    // JPEG has no transparency; the page behind the picture shows through instead.
    let bytes: Vec<u8> = image.data.iter().flat_map(|pixel| over_page(*pixel).to_le_bytes()).collect();
    let mut data = Vec::new();
    Encoder::new(&mut data, 85)
        .encode(&bytes, image.width as u16, image.height as u16, ColorType::Bgra)
        .map_err(|error| format!("Cannot make a small picture: {error}"))?;
    let part = file.with_extension("part");
    fs::write(&part, data)
        .and_then(|()| fs::rename(&part, file))
        .map_err(|error| format!("Cannot keep a small picture: {error}"))
}

fn over_page(pixel: u32) -> u32 {
    const PAGE: u32 = 0x101114;
    let alpha = pixel >> 24;
    if alpha == 255 {
        return pixel;
    }
    let mix = |shift: u32| {
        let (over, under) = (pixel >> shift & 0xff, PAGE >> shift & 0xff);
        ((over * alpha + under * (255 - alpha)) / 255) << shift
    };
    0xff000000 | mix(16) | mix(8) | mix(0)
}

#[cfg(test)]
mod tests {
    use super::super::decoder::{decode_here, tests::picture};
    use super::*;

    #[test]
    fn a_picture_in_hand_is_not_opened_twice() {
        let paths = |names: &[&str]| names.iter().map(PathBuf::from).collect::<Vec<_>>();
        let mut work = Work::default();
        work.open(paths(&["a", "b", "c"]));
        assert_eq!(work.next_picture(), Some(PathBuf::from("a")));
        // The user has gone on to b.
        work.open(paths(&["b", "d", "a"]));
        assert_eq!(work.next_picture(), Some(PathBuf::from("b")));
        assert_eq!(work.next_picture(), Some(PathBuf::from("d")));
        assert_eq!(work.next_picture(), None);
    }

    #[test]
    fn stills_are_made_once_and_follow_the_file() {
        let folder = std::env::temp_dir().join(format!("vision-stills-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("photo.jpg");
        write_still(&path, &picture(1600, 1200, 0xff336699)).unwrap();
        let mut item = super::super::library::look_at(&path).unwrap();
        let key = key_of(&item);
        let made = read_still(&folder, &key, &item, decode_here).unwrap();
        assert_eq!((made.width, made.height), (683, 512));
        fs::remove_file(&path).unwrap();
        assert_eq!(read_still(&folder, &key, &item, decode_here).unwrap().width, 683);
        item.changed += 1;
        assert_ne!(key_of(&item), key);
        assert!(read_still(&folder, &key_of(&item), &item, decode_here).is_err());
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn what_is_wanted_last_comes_first_and_nothing_twice() {
        let wanted = |names: &[&str]| -> Vec<_> {
            let item = |name: &&str| Item {
                path: name.into(), video: true, taken: (2026, 12, 29, 8, 0, 0), size: 1, changed: 1,
            };
            names.iter().map(|name| (name.to_string(), Arc::new(item(name)))).collect()
        };
        let mut work = Work::default();
        work.taken.insert("in hand".to_string());
        work.want(wanted(&["a", "b", "c"]));
        work.want(wanted(&["x", "b", "in hand"]));
        let mut order = Vec::new();
        while let Some((key, _)) = work.stills.pop() {
            order.push(key);
        }
        assert_eq!(order, ["x", "b", "a", "c"]);
    }

    #[test]
    fn only_a_video_that_crashes_the_service_is_never_tried_again() {
        let folder = std::env::temp_dir().join(format!("vision-crash-{}", std::process::id()));
        let mut loader = Loader::new(folder.clone()).unwrap();
        let (there, gone) = (folder.as_path(), Path::new("/nonexistent.mp4"));
        let film = Some(Film::default());
        for (key, answer) in [
            ("watched", Some((there, film, true))),
            // Its still could not be kept, but it can be watched.
            ("no still", Some((there, film, false))),
            ("no video", Some((there, None, false))),
            ("deleted", Some((gone, None, false))),
            ("crashes", None),
        ] {
            loader.asked(key.to_string());
            assert!(!loader.may_ask());
            match answer {
                Some((path, film, still)) => loader.described(path, film, still),
                None => loader.service_crashed(),
            }
            assert!(loader.may_ask());
        }
        let keys = ["watched", "no still", "no video", "deleted", "crashes"];
        let states = |loader: &Loader| keys.map(|key| (loader.has_failed(key), loader.is_no_film(key)));
        let (fine, lost) = ((false, false), (true, true));
        assert_eq!(states(&loader), [fine, (true, false), lost, fine, lost]);
        loader.try_again();
        assert_eq!(states(&loader), [fine, fine, fine, fine, lost]);
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_picture_that_is_gone_has_not_failed() {
        let folder = std::env::temp_dir().join(format!("vision-gone-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let item = |name: &str| Arc::new(Item {
            path: folder.join(name), video: false, taken: (2026, 12, 29, 8, 0, 0), size: 1, changed: 1,
        });
        fs::write(folder.join("damaged.jpg"), "no picture").unwrap();
        let work = Shared::default();
        lock(&work.0).want(vec![("gone".into(), item("gone.jpg")), ("damaged".into(), item("damaged.jpg"))]);
        let (sender, done) = mpsc::channel();
        let place = folder.clone();
        std::thread::spawn(move || run(&work, &sender, &place, false, decode_here));
        assert!(matches!(done.recv(), Ok(Done::Gone(key)) if key == "gone"));
        assert!(matches!(done.recv(), Ok(Done::Still { key, result: Err(_), .. }) if key == "damaged"));
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn transparent_pictures_stand_on_the_page() {
        assert_eq!(over_page(0x00ffffff), 0xff101114);
        assert_eq!(over_page(0xffabcdef), 0xffabcdef);
    }
}
