//! The trash of the home directory: what DELETE takes away stays there until the user empties it.
//! Vision, Folio and Citadel share it.
//!
//! It follows freedesktop.org's trash specification, so other apps can use the same one. A note
//! beside each file tells where it was.

use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const FILES: &str = "Trash/files";

/// Where the files in the trash lie.
pub fn folder() -> Option<PathBuf> {
    let set = |name: &str| std::env::var_os(name).filter(|path| !path.is_empty()).map(PathBuf::from);
    let data = set("XDG_DATA_HOME").or_else(|| Some(set("HOME")?.join(".local/share")))?;
    Some(data.join(FILES))
}

pub fn is_trash(folder: &Path) -> bool {
    folder.ends_with(FILES)
}

/// Whether this file lies in the trash.
pub fn holds(path: &Path) -> bool {
    path.parent().is_some_and(is_trash)
}

/// The note that belongs to a file in the trash.
fn note_of(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".trashinfo");
    path.parent().unwrap_or(path).with_file_name("info").join(name)
}

/// Where the trash has this from, if that is known.
pub fn origin(path: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(note_of(path)).ok()?;
    let place = text.lines().find_map(|line| line.strip_prefix("Path=")).map(decoded)?;
    place.is_absolute().then_some(place)
}

/// The path itself, or one like it that nothing has yet.
pub fn free_name(path: &Path) -> Option<PathBuf> {
    names_for(path).find(|path| path.symlink_metadata().is_err())
}

/// The names that a file can have if others have its own, which comes first.
fn names_for(path: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    let others = (2..).map(|number| {
        let mut name = path.file_stem().unwrap_or_default().to_os_string();
        name.push(format!(".{number}"));
        if let Some(extension) = path.extension() {
            name.push(".");
            name.push(extension);
        }
        path.with_file_name(name)
    });
    std::iter::once(path.to_path_buf()).chain(others)
}

/// Moves a file to the trash in `folder`, and returns where it lies there.
pub fn throw_away(path: &Path, folder: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(folder)?;
    fs::create_dir_all(folder.with_file_name("info"))?;
    #[cfg(unix)]
    if let Some(trash) = folder.parent() {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(trash, fs::Permissions::from_mode(0o700))?;
    }
    let now = makepad_civil_time::local_now();
    let text = format!(
        "[Trash Info]\nPath={}\nDeletionDate={:04}-{:02}-{:02}T{:02}:{:02}:{:02}\n",
        encoded(path), now.year, now.month, now.day, now.hour, now.minute, now.second,
    );
    let place = folder.join(path.file_name().ok_or(io::ErrorKind::InvalidInput)?);
    for place in names_for(&place).filter(|place| place.symlink_metadata().is_err()) {
        let note = note_of(&place);
        // The note reserves the name.
        let mut file = match OpenOptions::new().write(true).create_new(true).open(&note) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            file => file?,
        };
        let moved = file.write_all(text.as_bytes()).and_then(|()| fs::rename(path, &place));
        if let Err(error) = moved {
            let _ = fs::remove_file(&note);
            return Err(error);
        }
        return Ok(place);
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// Takes a file out of the trash, back to where it was, and returns where it is now.
pub fn bring_back(path: &Path) -> Result<PathBuf, String> {
    let place = origin(path).ok_or("It is not known where this was.")?;
    let moved = || {
        fs::create_dir_all(place.parent().unwrap_or(&place))?;
        let free = free_name(&place).ok_or(io::ErrorKind::AlreadyExists)?;
        fs::rename(path, &free).map(|()| free)
    };
    let place = moved().map_err(|error: io::Error| format!("It could not be restored: {error}"))?;
    let _ = fs::remove_file(note_of(path));
    Ok(place)
}

/// Deletes a file or a folder for good, whether it is in the trash or not.
pub fn destroy(path: &Path) -> io::Result<()> {
    // A link to a folder is not the folder.
    let folder = path.symlink_metadata().is_ok_and(|about| about.is_dir());
    match if folder { fs::remove_dir_all(path) } else { fs::remove_file(path) } {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    if holds(path) {
        let _ = fs::remove_file(note_of(path));
    }
    Ok(())
}

/// A path as a note has it, which is how it would stand in an address.
fn encoded(path: &Path) -> String {
    let mut text = String::new();
    for byte in path.as_os_str().as_encoded_bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'.' | b'-' | b'_' | b'~' => text.push(*byte as char),
            _ => text.push_str(&format!("%{byte:02X}")),
        }
    }
    text
}

fn decoded(text: &str) -> PathBuf {
    let mut bytes = Vec::new();
    let mut rest = text.as_bytes();
    while let Some((first, after)) = rest.split_first() {
        let code = after.get(..2).filter(|_| *first == b'%');
        let code = code.and_then(|code| u8::from_str_radix(std::str::from_utf8(code).ok()?, 16).ok());
        bytes.push(code.unwrap_or(*first));
        rest = if code.is_some() { &after[2..] } else { after };
    }
    #[cfg(unix)]
    let name = <OsString as std::os::unix::ffi::OsStringExt>::from_vec(bytes);
    #[cfg(not(unix))]
    let name = OsString::from(String::from_utf8_lossy(&bytes).into_owned());
    PathBuf::from(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Home(PathBuf);

    impl Home {
        fn new(name: &str) -> Self {
            let home = std::env::temp_dir().join(format!("vision-trash-{name}-{}", std::process::id()));
            fs::create_dir_all(home.join("Pictures")).unwrap();
            Self(home)
        }

        fn picture(&self, name: &str, text: &str) -> PathBuf {
            let path = self.0.join("Pictures").join(name);
            fs::write(&path, text).unwrap();
            path
        }

        fn trash(&self) -> PathBuf {
            self.0.join(FILES)
        }

        fn count(&self, folder: &str) -> usize {
            fs::read_dir(self.0.join(folder)).unwrap().count()
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn what_was_thrown_away_comes_back() {
        let home = Home::new("back");
        let path = home.picture("100% größer.jpg", "first");
        let first = throw_away(&path, &home.trash()).unwrap();
        assert!(!path.exists() && holds(&first) && !holds(&path));
        let note = fs::read_to_string(note_of(&first)).unwrap();
        assert!(note.contains("/Pictures/100%25%20gr%C3%B6%C3%9Fer.jpg\nDeletionDate=2"), "{note}");
        // Another one of that name goes beside it, and is still known as a picture.
        home.picture("100% größer.jpg", "second");
        let second = throw_away(&path, &home.trash()).unwrap();
        assert_eq!(second.file_name().unwrap(), "100% größer.2.jpg");
        // Neither takes the place of a new picture, nor of each other.
        home.picture("100% größer.jpg", "third");
        fs::rename(home.0.join("Pictures"), home.0.join("Moved")).unwrap();
        assert_eq!(bring_back(&second).unwrap(), path);
        assert_eq!(bring_back(&first).unwrap(), path.with_file_name("100% größer.2.jpg"));
        assert_eq!(fs::read_to_string(&path).unwrap(), "second");
        assert_eq!((home.count("Trash/files"), home.count("Trash/info")), (0, 0));
    }

    #[test]
    fn what_fails_changes_nothing() {
        let home = Home::new("fails");
        let missing = home.0.join("Pictures/none.jpg");
        assert!(throw_away(&missing, &home.trash()).is_err());
        assert_eq!((home.count("Trash/files"), home.count("Trash/info")), (0, 0));
        // Something else has put this there without a note, or with one that says nothing.
        let path = home.trash().join("a.jpg");
        fs::write(&path, "a").unwrap();
        assert!(bring_back(&path).is_err());
        for text in ["", "[Trash Info]\nPath=\n", "[Trash Info]\nPath=Pictures/a.jpg\n"] {
            fs::write(note_of(&path), text).unwrap();
            assert!(bring_back(&path).is_err());
        }
        assert!(path.exists());
        destroy(&path).unwrap();
        destroy(&path).unwrap();
        assert_eq!((home.count("Trash/files"), home.count("Trash/info")), (0, 0));
    }

    #[test]
    #[cfg(unix)]
    fn any_name_survives_a_note() {
        use std::os::unix::ffi::OsStringExt;
        for name in [&b"/a b%41\n\xff.jpg"[..], b"/%", b"/%4", b"/%zz"] {
            let path = PathBuf::from(OsString::from_vec(name.to_vec()));
            assert_eq!(decoded(&encoded(&path)), path);
        }
        assert_eq!(decoded("/a%2"), PathBuf::from("/a%2"));
    }
}
