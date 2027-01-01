//! Finds the photos and videos on the device.

use crate::folders::user_folder;
use crate::trash;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

const MAX_DEPTH: usize = 12;

/// How a JPEG begins.
const JPEG: [u8; 2] = [0xff, 0xd8];

/// Year, month, day, hour, minute and second on the clock where the picture was taken.
pub type When = (i32, u32, u32, u32, u32, u32);

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub path: PathBuf,
    pub video: bool,
    pub taken: When,
    pub size: u64,
    /// When the file last changed, which tells an old still from a new one.
    pub changed: u128,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Library {
    /// The newest first.
    pub items: Vec<Arc<Item>>,
    /// What the user has deleted, in the same order.
    pub trash: Vec<Arc<Item>>,
    /// Pictures that are there but cannot be shown, such as HEIC.
    pub unsupported: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Album {
    pub folder: PathBuf,
    pub name: String,
    pub cover: Arc<Item>,
    pub count: usize,
}

/// Whether a file is a video (`Some(true)`), a photo, or neither.
pub fn kind_of(path: &Path) -> Option<bool> {
    match extension(path).as_str() {
        "jpg" | "jpeg" | "png" | "webp" | "gif" | "bmp" => Some(false),
        "mp4" | "m4v" | "mov" | "webm" | "mkv" | "avi" | "3gp" => Some(true),
        _ => None,
    }
}

fn extension(path: &Path) -> String {
    path.extension()
        .map(|extension| extension.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

/// Where photos and videos are looked for.
pub fn folders() -> Result<Vec<PathBuf>, String> {
    [("PICTURES", "Pictures"), ("VIDEOS", "Videos"), ("DOWNLOAD", "Downloads"), ("DCIM", "DCIM")]
        .into_iter()
        .map(|(key, name)| user_folder(key, name))
        .collect()
}

/// Looks through the folders and the trash. Of the files in `known`, only those that have changed are
/// read again.
pub fn scan(roots: &[PathBuf], trash: Option<PathBuf>, known: &Library) -> Library {
    let known: HashMap<&Path, &Arc<Item>> = known.all().map(|item| (item.path.as_path(), item)).collect();
    let mut library = Library::default();
    let mut visited = HashSet::new();
    let mut folders: Vec<_> = roots.iter().cloned().map(|root| (root, 0)).collect();
    // Folders in the trash are left to the app that has put them there.
    folders.extend(trash.map(|trash| (trash, MAX_DEPTH)));
    while let Some((folder, depth)) = folders.pop() {
        // One folder may be inside another, and a link may lead back to its parent.
        if !folder.canonicalize().is_ok_and(|real| visited.insert(real)) {
            continue;
        }
        let entries = fs::read_dir(&folder).into_iter().flatten().flatten();
        for path in entries.map(|entry| entry.path()) {
            if path.file_name().is_some_and(|name| name.to_string_lossy().starts_with('.')) {
                continue;
            }
            if path.is_dir() {
                if depth < MAX_DEPTH {
                    folders.push((path, depth + 1));
                }
                continue;
            }
            if kind_of(&path).is_some() {
                let Ok(state) = state_of(&path) else { continue };
                library.items.extend(match known.get(path.as_path()) {
                    Some(item) if (item.size, item.changed) == state => Some(Arc::clone(item)),
                    _ => look_at(&path).ok().map(Arc::new),
                });
            } else if matches!(extension(&path).as_str(), "heic" | "heif" | "avif" | "tif" | "tiff" | "dng" | "jxl") {
                library.unsupported += usize::from(!trash::holds(&path));
            }
        }
    }
    library
        .items
        .sort_by(|one, other| (other.taken, &other.path).cmp(&(one.taken, &one.path)));
    (library.trash, library.items) = library.items.into_iter().partition(|item| trash::holds(&item.path));
    library
}

/// A file's size, and when it last changed.
fn state_of(path: &Path) -> io::Result<(u64, u128)> {
    let details = fs::metadata(path)?;
    if !details.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let changed = details.modified()?.duration_since(UNIX_EPOCH).map_or(0, |time| time.as_nanos());
    Ok((details.len(), changed))
}

/// Reads what the library has to know about one file.
pub fn look_at(path: &Path) -> io::Result<Item> {
    let (size, changed) = state_of(path)?;
    let video = kind_of(path).unwrap_or(false);
    let own = if video { None } else { date_inside(path)? };
    let taken = own.or_else(|| date_in_name(path)).unwrap_or_else(|| {
        let time = makepad_civil_time::local_or_utc((changed / 1_000_000_000) as i64);
        (time.year, time.month, time.day, time.hour, time.minute, time.second)
    });
    Ok(Item { path: path.to_path_buf(), video, taken, size, changed })
}

/// The date that a photo itself has. It stands near the beginning, mostly in the first few KB.
fn date_inside(path: &Path) -> io::Result<Option<When>> {
    let mut file = File::open(path)?;
    let mut head = Vec::new();
    for more in [4 * 1024, 60 * 1024] {
        file.by_ref().take(more).read_to_end(&mut head)?;
        let date = exif_date(&head);
        if date.is_some() || !head.starts_with(&JPEG) {
            return Ok(date);
        }
    }
    Ok(None)
}

fn valid(when: When) -> Option<When> {
    let (year, month, day, hour, minute, second) = when;
    ((1900..=2200).contains(&year)
        && (1..=12).contains(&month)
        && (1..=makepad_civil_time::days_in_month(year, month)).contains(&day)
        && hour < 24
        && minute < 60
        && second < 61)
        .then_some(when)
}

/// The date in names like `IMG_20261227_223000.jpg` and `Screenshot from 2026-12-27 22-30-00.png`.
fn date_in_name(path: &Path) -> Option<When> {
    let name = path.file_stem()?.to_string_lossy().into_owned();
    let digits: Vec<(usize, u32)> = name
        .char_indices()
        .filter_map(|(place, letter)| Some((place, letter.to_digit(10)?)))
        .collect();
    let number = |from: usize, length: usize| {
        digits[from..from + length].iter().fold(0, |sum, (_, digit)| sum * 10 + digit)
    };
    (0..digits.len().saturating_sub(13)).find_map(|start| {
        // A longer number before it, or a wide gap in it, means that this is something else.
        let own_start = start == 0 || digits[start].0 > digits[start - 1].0 + 1;
        let close = digits[start..start + 14]
            .windows(2)
            .all(|pair| pair[1].0 - pair[0].0 <= 2);
        if !own_start || !close {
            return None;
        }
        valid((
            number(start, 4) as i32,
            number(start + 4, 2),
            number(start + 6, 2),
            number(start + 8, 2),
            number(start + 10, 2),
            number(start + 12, 2),
        ))
    })
}

/// When a JPEG says that it was taken.
fn exif_date(file: &[u8]) -> Option<When> {
    let mut place = JPEG.len();
    if !file.starts_with(&JPEG) {
        return None;
    }
    loop {
        let header = file.get(place..place + 4)?;
        let length = u16::from_be_bytes([header[2], header[3]]) as usize;
        if header[0] != 0xff || header[1] == 0xda {
            return None;
        }
        let end = place + 2 + length;
        if header[1] == 0xe1 {
            let segment = file.get(place + 4..end.min(file.len()))?;
            if let Some(tiff) = segment.strip_prefix(b"Exif\0\0") {
                return tiff_date(tiff);
            }
        }
        place = end;
    }
}

fn tiff_date(tiff: &[u8]) -> Option<When> {
    const DATE: u16 = 0x0132;
    const EXIF: u16 = 0x8769;
    const TAKEN: u16 = 0x9003;
    let little = match tiff.get(..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let bytes = |place: usize, length: usize| tiff.get(place..place.checked_add(length)?);
    let short = |place| {
        let bytes = bytes(place, 2)?.try_into().ok()?;
        Some(if little { u16::from_le_bytes(bytes) } else { u16::from_be_bytes(bytes) })
    };
    let long = |place| {
        let bytes = bytes(place, 4)?.try_into().ok()?;
        Some(if little { u32::from_le_bytes(bytes) } else { u32::from_be_bytes(bytes) } as usize)
    };
    // Where the value of a tag stands, or the place of its value if it is long.
    let find = |folder: usize, tag: u16| {
        (0..short(folder)? as usize)
            .map(|entry| folder + 2 + entry * 12)
            .find(|entry| short(*entry) == Some(tag))
            .and_then(|entry| long(entry + 8))
    };
    let main = long(4)?;
    let place = find(main, EXIF)
        .and_then(|exif| find(exif, TAKEN))
        .or_else(|| find(main, DATE))?;
    // "2026:12:27 22:30:00"
    let text = std::str::from_utf8(bytes(place, 19)?).ok()?;
    let mut parts = text.split([':', ' ']);
    let mut next = || parts.next()?.parse::<u32>().ok();
    valid((next()? as i32, next()?, next()?, next()?, next()?, next()?))
}

/// What a folder is called as an album.
pub fn album_name(folder: &Path) -> String {
    if trash::is_trash(folder) { "Trash".to_string() } else { super::name_of(folder) }
}

impl Library {
    /// The trash comes last.
    pub fn all(&self) -> impl Iterator<Item = &Arc<Item>> {
        self.items.iter().chain(&self.trash)
    }

    /// Looks at one file again, which is new, has changed or is gone.
    pub fn look_again(&mut self, path: &Path) {
        let items = if trash::holds(path) { &mut self.trash } else { &mut self.items };
        items.retain(|known| known.path != path);
        if let Ok(item) = look_at(path) {
            let place = items.partition_point(|known| (known.taken, &known.path) > (item.taken, &item.path));
            items.insert(place, Arc::new(item));
        }
    }

    /// Every folder with something in it. The one with the newest picture comes first, the trash last.
    pub fn albums(&self) -> Vec<Album> {
        let mut albums: Vec<Album> = Vec::new();
        for item in self.all() {
            let Some(folder) = item.path.parent() else { continue };
            match albums.iter_mut().find(|album| album.folder == folder) {
                Some(album) => album.count += 1,
                None => albums.push(Album {
                    folder: folder.to_path_buf(),
                    name: album_name(folder),
                    cover: item.clone(),
                    count: 1,
                }),
            }
        }
        // Cameras' folders are all called the same, whatever they hold.
        let names: Vec<_> = albums.iter().map(|album| album.name.clone()).collect();
        for album in &mut albums {
            if names.iter().filter(|name| **name == album.name).count() > 1 {
                if let Some(parent) = album.folder.parent().and_then(Path::file_name) {
                    album.name = format!("{}, {}", album.name, parent.to_string_lossy());
                }
            }
        }
        albums
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exif(little: bool) -> Vec<u8> {
        let short = |value: u16| if little { value.to_le_bytes() } else { value.to_be_bytes() };
        let long = |value: u32| if little { value.to_le_bytes() } else { value.to_be_bytes() };
        let mut tiff = if little { b"II".to_vec() } else { b"MM".to_vec() };
        tiff.extend(short(42));
        tiff.extend(long(8));
        for (tag, kind, value) in [(0x8769u16, 4u16, 26u32), (0x9003, 2, 44)] {
            tiff.extend(short(1));
            tiff.extend(short(tag));
            tiff.extend(short(kind));
            tiff.extend(long(1));
            tiff.extend(long(value));
            tiff.extend(long(0));
        }
        assert_eq!(tiff.len(), 44);
        tiff.extend(b"2024:02:29 08:07:06\0");
        let mut file = vec![0xff, 0xd8, 0xff, 0xe0, 0, 4, 0, 0, 0xff, 0xe1];
        file.extend(((tiff.len() + 8) as u16).to_be_bytes());
        file.extend(b"Exif\0\0");
        file.extend(tiff);
        file
    }

    #[test]
    fn a_photo_knows_when_it_was_taken() {
        for little in [true, false] {
            let file = exif(little);
            assert_eq!(exif_date(&file), Some((2024, 2, 29, 8, 7, 6)));
            // A file that ends anywhere must not stop the search.
            for length in 0..file.len() {
                exif_date(&file[..length]);
            }
        }
        assert_eq!(exif_date(b"\xff\xd8\xff\xda\0\x04\0\0"), None);
    }

    #[test]
    fn a_date_far_inside_a_photo_is_found() {
        let path = std::env::temp_dir().join(format!("vision-date-{}.jpg", std::process::id()));
        let mut file = exif(true);
        // A large part that something else has put first.
        let length = 20_000u16.to_be_bytes();
        file.splice(2..2, [&[0xff, 0xe2, length[0], length[1]][..], &[0; 19_998]].concat());
        fs::write(&path, &file).unwrap();
        let date = date_inside(&path).unwrap();
        fs::write(&path, b"\x89PNG").unwrap();
        let none = date_inside(&path).unwrap();
        fs::remove_file(&path).unwrap();
        assert_eq!((date, none), (Some((2024, 2, 29, 8, 7, 6)), None));
    }

    #[test]
    fn dates_are_read_from_names() {
        let date = |name: &str| date_in_name(Path::new(name));
        let expected = Some((2026, 12, 27, 22, 30, 5));
        for name in [
            "IMG_20261227_223005.jpg",
            "PXL_20261227_223005123.jpg",
            "Screenshot from 2026-12-27 22-30-05.png",
            "20261227223005.png",
        ] {
            assert_eq!(date(name), expected, "{name}");
        }
        for name in ["DSC00123.jpg", "99999999999999.jpg", "120261227223005.jpg", "2026 a long gap 1227223005.jpg"] {
            assert_eq!(date(name), None, "{name}");
        }
    }

    #[test]
    fn the_newest_comes_first_and_nothing_twice() {
        let root = std::env::temp_dir().join(format!("vision-library-{}", std::process::id()));
        let camera = root.join("Camera");
        fs::create_dir_all(&camera).unwrap();
        fs::create_dir_all(root.join("Other/Camera")).unwrap();
        fs::create_dir_all(root.join("Trash/files/Folder")).unwrap();
        for name in [
            "Camera/IMG_20250101_000000.jpg",
            "Camera/VID_20260101_000000.mp4",
            "Other/Camera/IMG_20240101_000000.PNG",
            "Camera/a.heic",
            "Camera/notes.txt",
            ".hidden.jpg",
            "Trash/files/IMG_20230101_000000.jpg",
            "Trash/files/b.heic",
            "Trash/files/Folder/IMG_20220101_000000.jpg",
        ] {
            fs::write(root.join(name), b"x").unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(&root, camera.join("loop")).unwrap();
        let roots = [camera, root.join("Other"), root.join("Other/Camera"), root.join("missing")];
        let trash = Some(root.join("Trash/files"));
        let mut library = scan(&roots, trash.clone(), &Library::default());
        let all = library.clone();
        // Only what has changed is read again.
        let mut known = all.clone();
        Arc::make_mut(&mut known.items[0]).size += 1;
        let again = scan(&roots, trash, &known);
        assert_eq!(again, all);
        let same: Vec<_> = again.all().zip(known.all()).map(|(one, other)| Arc::ptr_eq(one, other)).collect();
        assert_eq!(same, [false, true, true, true]);
        let new = root.join("Other/VID_20250601_000000.mp4");
        fs::write(&new, b"x").unwrap();
        library.look_again(&new);
        assert_eq!((library.items.len(), &library.items[1].path), (4, &new));
        fs::remove_file(&new).unwrap();
        library.look_again(&new);
        for item in all.all() {
            library.look_again(&item.path);
        }
        assert_eq!(library, all);
        fs::remove_dir_all(&root).unwrap();
        let years: Vec<_> = library.items.iter().map(|item| (item.taken.0, item.video)).collect();
        assert_eq!(years, [(2026, true), (2025, false), (2024, false)]);
        assert_eq!(library.trash.iter().map(|item| item.taken.0).collect::<Vec<_>>(), [2023]);
        assert_eq!(library.unsupported, 1);
        let albums = library.albums();
        assert_eq!(albums.iter().map(|album| album.count).collect::<Vec<_>>(), [2, 1, 1]);
        assert!(albums[0].name.starts_with("Camera, vision-library-"));
        assert_eq!([&albums[1].name, &albums[2].name], ["Camera, Other", "Trash"]);
    }
}
