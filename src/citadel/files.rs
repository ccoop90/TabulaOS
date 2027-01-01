//! What lies in a folder, and how it is told.

use std::cmp::{Ordering, Reverse};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::UNIX_EPOCH;

/// A search ends with this many.
const MOST_FOUND: usize = 500;
/// How deep a search or a sum goes. Nobody's folders are, except by a mistake.
const DEEPEST: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    /// Also for a link that leads to one.
    pub folder: bool,
    pub link: bool,
    pub size: u64,
    /// When it was changed, in seconds since 1970.
    pub changed: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Order {
    #[default]
    Name,
    Newest,
    Largest,
    Kind,
}

impl Order {
    pub fn next(self) -> Self {
        match self {
            Self::Name => Self::Newest,
            Self::Newest => Self::Largest,
            Self::Largest => Self::Kind,
            Self::Kind => Self::Name,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Newest => "newest",
            Self::Largest => "largest",
            Self::Kind => "kind",
        }
    }

    pub fn from_name(name: &str) -> Self {
        [Self::Newest, Self::Largest, Self::Kind].into_iter().find(|order| order.name() == name).unwrap_or_default()
    }
}

pub fn name_of(path: &Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

pub fn is_hidden(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name.as_encoded_bytes().starts_with(b"."))
}

impl Entry {
    pub fn read(path: PathBuf) -> io::Result<Self> {
        let own = path.symlink_metadata()?;
        let link = own.is_symlink();
        // A link that leads nowhere is shown as it is.
        let about = if link { path.metadata().unwrap_or(own) } else { own };
        let changed = about.modified().ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok());
        Ok(Self {
            name: name_of(&path),
            folder: about.is_dir(),
            link,
            size: if about.is_file() { about.len() } else { 0 },
            changed: changed.map_or(0, |time| time.as_secs() as i64),
            path,
        })
    }
}

/// What lies in a folder. Something that disappears meanwhile is left out.
pub fn list(folder: &Path, hidden: bool) -> io::Result<Vec<Entry>> {
    let entries = fs::read_dir(folder)?.flatten().map(|entry| entry.path());
    Ok(entries.filter(|path| hidden || !is_hidden(path)).filter_map(|path| Entry::read(path).ok()).collect())
}

pub fn sort(entries: &mut [Entry], order: Order) {
    let named = |one: &Entry, other: &Entry| by_name(&one.name, &other.name);
    entries.sort_by(|one, other| {
        // Folders come first, and have no size of their own.
        Reverse(one.folder).cmp(&Reverse(other.folder)).then_with(|| match order {
            Order::Name => Ordering::Equal,
            Order::Newest => other.changed.cmp(&one.changed),
            Order::Largest => other.size.cmp(&one.size),
            Order::Kind => ending(&one.path).cmp(&ending(&other.path)),
        }).then_with(|| named(one, other))
    });
}

/// "Page 9" comes before "page 10".
fn by_name(one: &str, other: &str) -> Ordering {
    let (one_low, other_low) = (one.to_lowercase(), other.to_lowercase());
    let (mut left, mut right) = (one_low.as_str(), other_low.as_str());
    let digits = |text: &str| text.bytes().take_while(u8::is_ascii_digit).count();
    loop {
        let (Some(first), Some(second)) = (left.chars().next(), right.chars().next()) else {
            return left.len().cmp(&right.len()).then_with(|| one.cmp(other));
        };
        let (long, wide) = (digits(left), digits(right));
        if long > 0 && wide > 0 {
            let (number, same) = (left[..long].trim_start_matches('0'), right[..wide].trim_start_matches('0'));
            let order = number.len().cmp(&same.len()).then_with(|| number.cmp(same));
            if order != Ordering::Equal {
                return order;
            }
            (left, right) = (&left[long..], &right[wide..]);
        } else if first != second {
            return first.cmp(&second);
        } else {
            (left, right) = (&left[first.len_utf8()..], &right[second.len_utf8()..]);
        }
    }
}

pub fn ending(path: &Path) -> String {
    path.extension().unwrap_or_default().to_string_lossy().to_lowercase()
}

/// Which part of Tabula opens it, in the words of `native-app-open.py`.
pub fn kind_of(path: &Path) -> Option<&'static str> {
    Some(match ending(path).as_str() {
        "pdf" => "pdf",
        "md" | "markdown" | "txt" => "folio",
        "csv" | "tsv" | "json" | "log" | "xml" | "html" | "htm" | "css" | "js" | "py" | "sh" | "toml" | "yaml" | "yml" | "ini"
        | "conf" | "cfg" | "c" | "h" | "cpp" | "rs" | "java" | "go" | "sql" | "tex" | "srt" | "vcf" => "text",
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" => "vision",
        ending if is_video(ending) => "vision",
        "mp3" | "ogg" | "oga" | "opus" | "flac" | "wav" | "m4a" | "aac" | "wma" | "amr" | "aif" | "aiff" => "media",
        "ics" => "calendar",
        "zip" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "tbz2" | "txz" | "7z" | "rar" | "zst" | "tzst" | "lz" | "lzma" | "cab" | "iso"
        | "lha" | "lzh" | "cpio" | "deb" | "rpm" | "xar" => "archive",
        "doc" | "docx" | "odt" | "rtf" | "xls" | "xlsx" | "ods" | "ppt" | "pptx" | "odp" => "office",
        _ => return None,
    })
}

fn is_video(ending: &str) -> bool {
    matches!(ending, "mp4" | "m4v" | "mov" | "webm" | "mkv" | "avi" | "3gp")
}

/// What kind of file it is, for people.
pub fn about(path: &Path) -> String {
    let ending = ending(path);
    let name = match kind_of(path) {
        Some("pdf") => "PDF document",
        Some("folio") => "Note or text",
        Some("text") if matches!(ending.as_str(), "csv" | "tsv") => "Table as text",
        Some("text") => return format!("{} text", ending.to_uppercase()),
        Some("vision") if is_video(&ending) => "Video",
        Some("vision") => "Picture",
        Some("media") => "Sound",
        Some("calendar") => "Calendar file",
        Some("archive") => "Archive",
        Some("office") => match ending.as_str() {
            "xls" | "xlsx" | "ods" => "Spreadsheet",
            "ppt" | "pptx" | "odp" => "Presentation",
            _ => "Document",
        },
        _ if ending.is_empty() => "File",
        _ => return format!("{} file", ending.to_uppercase()),
    };
    name.to_string()
}

/// The time of a file. `offset` is how far the local clocks are from UTC.
pub fn when(changed: i64, now: i64, offset: i64) -> String {
    let (time, today) = ((changed + offset).div_euclid(86_400), (now + offset).div_euclid(86_400));
    let start = i64::from(makepad_civil_time::from_ymd(1970, 1, 1));
    let (year, month, day) = makepad_civil_time::to_ymd((start + time) as makepad_civil_time::Day);
    let minutes = (changed + offset).rem_euclid(86_400) / 60;
    let clock = crate::format_clock_time((minutes / 60) as u32, (minutes % 60) as u32);
    match today - time {
        0 => format!("Today, {clock}"),
        1 => format!("Yesterday, {clock}"),
        _ => format!("{} {day}, {year}", &makepad_civil_time::month_name(month)[..3]),
    }
}

/// How much of the storage that holds this is free, and how much there is.
pub fn space(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut answer = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
    // SAFETY: both pointers are valid, and the answer is only read if it was written.
    let answer = unsafe {
        if libc::statvfs(path.as_ptr(), answer.as_mut_ptr()) != 0 {
            return None;
        }
        answer.assume_init()
    };
    let block = answer.f_frsize as u64;
    Some((answer.f_bavail as u64 * block, answer.f_blocks as u64 * block))
}

pub fn is_drive(place: &Path) -> bool {
    ["/media/", "/run/media/", "/mnt/"].iter().any(|start| place.to_string_lossy().starts_with(start))
}

/// Where sticks and cards are, in the way that `/proc/self/mounts` tells it.
pub fn drives(mounts: &str) -> Vec<PathBuf> {
    let places = mounts.lines().filter_map(|line| line.split(' ').nth(1)).map(|place| {
        place.replace("\\040", " ").replace("\\011", "\t").replace("\\012", "\n").replace("\\134", "\\")
    });
    let mut drives: Vec<_> = places.map(PathBuf::from).filter(|place| is_drive(place)).collect();
    drives.sort();
    drives.dedup();
    drives
}

/// What lies in all of these together: files and bytes. Links are not followed.
pub fn sum(paths: &[PathBuf], stop: &AtomicBool) -> (u64, u64) {
    let mut total = (0, 0);
    let mut rest: Vec<_> = paths.iter().map(|path| (path.clone(), 0)).collect();
    while let Some((path, depth)) = rest.pop().filter(|_| !stop.load(Relaxed)) {
        let Ok(about) = path.symlink_metadata() else { continue };
        if about.is_dir() && depth < DEEPEST {
            rest.extend(fs::read_dir(&path).into_iter().flatten().flatten().map(|entry| (entry.path(), depth + 1)));
        } else {
            total.0 += 1;
            total.1 += about.len();
        }
    }
    total
}

/// Everything below a folder whose name has all of the words in it.
pub fn find(folder: &Path, words: &str, hidden: bool, stop: &AtomicBool) -> Vec<Entry> {
    let words: Vec<_> = words.split_whitespace().map(str::to_lowercase).collect();
    let mut found = Vec::new();
    // The folders nearby come first.
    let mut rest = std::collections::VecDeque::from([(folder.to_path_buf(), 0)]);
    while let Some((folder, depth)) = rest.pop_front().filter(|_| !stop.load(Relaxed)) {
        for entry in list(&folder, hidden).unwrap_or_default() {
            if entry.folder && !entry.link && depth < DEEPEST {
                rest.push_back((entry.path.clone(), depth + 1));
            }
            let name = entry.name.to_lowercase();
            if words.iter().all(|word| name.contains(word)) {
                found.push(entry);
                if found.len() == MOST_FOUND {
                    return found;
                }
            }
        }
    }
    found
}

/// Whether a file or a folder can have this name.
pub fn check_name(name: &str) -> Result<&str, &'static str> {
    let name = name.trim();
    match name {
        "" => Err("It needs a name."),
        "." | ".." => Err("Nothing can have this name."),
        _ if name.contains('/') || name.contains('\0') => Err("A name cannot have a / in it."),
        _ if name.len() > 255 => Err("This name is too long."),
        _ => Ok(name),
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A folder that is gone after the test.
    pub struct Scratch(pub PathBuf);

    impl Scratch {
        pub fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("tabula-citadel-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }

        pub fn file(&self, name: &str, text: &str) -> PathBuf {
            let path = self.0.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            path
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn names(entries: &[Entry]) -> Vec<&str> {
        entries.iter().map(|entry| entry.name.as_str()).collect()
    }

    #[test]
    fn a_folder_is_listed_in_any_order() {
        let scratch = Scratch::new("list");
        for (name, text) in [("page 10.txt", "1"), ("Page 9.txt", "333"), ("b.jpg", "22"), (".secret", ""), ("sub/x", "")] {
            scratch.file(name, text);
        }
        std::os::unix::fs::symlink("nowhere", scratch.0.join("broken")).unwrap();
        std::os::unix::fs::symlink("sub", scratch.0.join("also")).unwrap();
        let mut found = list(&scratch.0, false).unwrap();
        sort(&mut found, Order::Name);
        assert_eq!(names(&found), ["also", "sub", "b.jpg", "broken", "Page 9.txt", "page 10.txt"]);
        assert!(found[0].folder && found[0].link && !found[3].folder);
        sort(&mut found, Order::Largest);
        assert_eq!(names(&found)[2..4], ["Page 9.txt", "b.jpg"]);
        sort(&mut found, Order::Kind);
        assert_eq!(names(&found)[2..], ["broken", "b.jpg", "Page 9.txt", "page 10.txt"]);
        assert_eq!(list(&scratch.0, true).unwrap().len(), 7);
        assert!(list(&scratch.0.join("none"), true).is_err());
    }

    #[test]
    fn names_are_compared_as_people_do() {
        let mut names = ["a10", "a9", "A1", "b", "a", "a 2", "a09", "é", "a10b2", "a10b10"];
        names.sort_by(|one, other| by_name(one, other));
        assert_eq!(names, ["a", "a 2", "A1", "a09", "a9", "a10", "a10b2", "a10b10", "b", "é"]);
    }

    #[test]
    fn a_search_and_a_sum_go_deep_but_not_through_links() {
        let scratch = Scratch::new("find");
        scratch.file("a/b/Holiday Photo.JPG", "1234");
        scratch.file("photo of a holiday.txt", "12");
        scratch.file("a/.hidden/holiday photo", "");
        std::os::unix::fs::symlink(&scratch.0, scratch.0.join("a/loop")).unwrap();
        let go = AtomicBool::new(false);
        assert_eq!(names(&find(&scratch.0, "photo HOLI", false, &go)), ["photo of a holiday.txt", "Holiday Photo.JPG"]);
        assert_eq!(find(&scratch.0, "holiday", true, &go).len(), 3);
        let link = scratch.0.join("a/loop").symlink_metadata().unwrap().len();
        assert_eq!(sum(&[scratch.0.clone()], &go), (4, 6 + link));
        assert!(find(&scratch.0, "photo", false, &AtomicBool::new(true)).is_empty());
    }

    #[test]
    fn the_kinds_are_those_that_other_apps_get() {
        // `native-app-open.py` sends files of other apps to the same places.
        let script = include_str!("../../scripts/native-app-open.py");
        let table = script.split("FILE_KINDS = ").nth(1).unwrap().split(".items()").next().unwrap();
        let mut count = 0;
        for line in table.lines().filter(|line| line.trim_start().starts_with('"')) {
            let mut parts = line.split('"').skip(1).step_by(2);
            let (kind, endings) = (parts.next().unwrap(), parts.next().unwrap());
            for ending in endings.split(' ') {
                assert_eq!(kind_of(Path::new(&format!("A{}", ending.to_uppercase()))), Some(kind), "{ending}");
                count += 1;
            }
        }
        assert!(count > 30);
        assert_eq!((kind_of(Path::new("a.apk")), about(Path::new("a.apk")), about(Path::new("a"))), (None, "APK file".into(), "File".into()));
    }

    #[test]
    fn numbers_and_times_are_short() {
        let sizes = [0, 1, 999, 1000, 1550, 999_499, 999_999, 12_345_678, 439_000_000_000].map(crate::list::size_text);
        assert_eq!(sizes, ["0 bytes", "1 byte", "999 bytes", "1.0 KB", "1.6 KB", "999 KB", "1.0 MB", "12 MB", "439 GB"]);
        // 2027-01-02, 03:00 UTC is still the first of January in New York.
        let now = 1_798_858_800;
        let new_york = -5 * 3600;
        assert_eq!(when(now - 3600, now, new_york), "Today, 9:00 PM");
        assert_eq!(when(now - 86_400, now, new_york), "Yesterday, 10:00 PM");
        assert_eq!(when(now - 5 * 86_400, now, new_york), "Dec 27, 2026");
    }

    #[test]
    fn drives_are_told_from_the_rest_of_the_system() {
        let mounts = "/dev/sda1 / ext4 rw 0 0\n/dev/sdb1 /media/me/My\\040Stick vfat rw 0 0\nx /run/media/a exfat rw 0 0\n";
        assert_eq!(drives(mounts), [PathBuf::from("/media/me/My Stick"), PathBuf::from("/run/media/a")]);
        let (free, all) = space(Path::new("/")).unwrap();
        assert!(free <= all && all > 0);
        assert!(space(Path::new("/none at all")).is_none());
    }

    #[test]
    fn names_that_cannot_be_are_refused() {
        assert_eq!(check_name("  My notes "), Ok("My notes"));
        for name in ["", "  ", "..", "a/b", &"x".repeat(256)] {
            assert!(check_name(name).is_err());
        }
    }
}
