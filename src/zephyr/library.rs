//! Finds the music on the device and groups it into albums and artists.

use makepad_audio_decode::{head_needed, probe_ends, Tags};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const HEAD_BYTES: usize = 64 * 1024;
const TAIL_BYTES: u64 = 128 * 1024;
/// Cover pictures sit in front of the sound, but a header may not ask for any amount.
const MAX_HEAD_BYTES: usize = 32 * 1024 * 1024;
const MAX_DEPTH: usize = 12;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
    pub path: PathBuf,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// Tells apart two albums of the same name.
    pub album_key: String,
    pub disc: u32,
    pub number: u32,
    pub seconds: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Library {
    /// Ordered by title.
    pub tracks: Vec<Arc<Track>>,
    /// Music that is there but cannot be played, such as M4A and Opus.
    pub unsupported: usize,
    /// Files and folders that could not be read.
    pub unreadable: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub key: String,
    pub name: String,
    pub detail: String,
}

/// The user's music folder: XDG's setting, or `Music` in the home directory.
pub fn music_folder() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("XDG_MUSIC_DIR").filter(|path| !path.is_empty()) {
        return Ok(PathBuf::from(path));
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .ok_or("There is no home directory to look for music in.")?;
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"));
    let configured = fs::read_to_string(config.join("user-dirs.dirs"))
        .ok()
        .and_then(|text| folder_from_user_dirs(&text, &home));
    Ok(configured.unwrap_or_else(|| home.join("Music")))
}

fn folder_from_user_dirs(text: &str, home: &Path) -> Option<PathBuf> {
    let value = text
        .lines()
        .find_map(|line| line.trim().strip_prefix("XDG_MUSIC_DIR="))?
        .trim()
        .trim_matches('"');
    let path = match value.strip_prefix("$HOME") {
        Some(rest) => home.join(rest.trim_start_matches('/')),
        None => PathBuf::from(value),
    };
    // XDG turns a folder off by pointing it at the home directory itself.
    (path.is_absolute() && path != home).then_some(path)
}

pub fn scan(root: &Path) -> io::Result<Library> {
    let mut library = Library::default();
    let mut visited = HashSet::new();
    visited.insert(root.canonicalize()?);
    let mut folders = vec![(root.to_path_buf(), 0)];
    while let Some((folder, depth)) = folders.pop() {
        let entries = match fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(error) if depth == 0 => return Err(error),
            Err(_) => {
                library.unreadable += 1;
                continue;
            }
        };
        for entry in entries {
            let Ok(path) = entry.map(|entry| entry.path()) else {
                library.unreadable += 1;
                continue;
            };
            if path.file_name().is_some_and(|name| name.to_string_lossy().starts_with('.')) {
                continue;
            }
            if path.is_dir() {
                // A link back to a parent folder must not be followed for ever.
                if depth < MAX_DEPTH && path.canonicalize().is_ok_and(|real| visited.insert(real)) {
                    folders.push((path, depth + 1));
                }
                continue;
            }
            let extension = path
                .extension()
                .map(|extension| extension.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            match extension.as_str() {
                "mp3" | "flac" | "ogg" | "oga" => match probe(&path) {
                    Ok((tags, seconds)) => library
                        .tracks
                        .push(Arc::new(describe(path, root, &tags, seconds))),
                    Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                        library.unsupported += 1
                    }
                    Err(_) => library.unreadable += 1,
                },
                "m4a" | "aac" | "opus" | "wav" | "wma" | "aiff" | "aif" | "alac" | "ape" => {
                    library.unsupported += 1
                }
                _ => {}
            }
        }
    }
    library
        .tracks
        .sort_by_cached_key(|track| (track.title.to_lowercase(), track.path.clone()));
    Ok(library)
}

/// Reads a file's tags and length from its two ends.
fn probe(path: &Path) -> io::Result<(Tags, Option<f64>)> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    let mut head = Vec::new();
    file.by_ref().take(HEAD_BYTES as u64).read_to_end(&mut head)?;
    while let Some(needed) = head_needed(&head, length) {
        let more = needed.min(MAX_HEAD_BYTES).saturating_sub(head.len());
        if more == 0 || file.by_ref().take(more as u64).read_to_end(&mut head)? == 0 {
            break;
        }
    }
    file.seek(SeekFrom::Start(length.saturating_sub(TAIL_BYTES)))?;
    let mut tail = Vec::new();
    file.take(TAIL_BYTES).read_to_end(&mut tail)?;
    probe_ends(&head, &tail, length)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.to_string()))
}

fn describe(path: PathBuf, root: &Path, tags: &Tags, seconds: Option<f64>) -> Track {
    let name = |path: &Path| path.to_string_lossy().into_owned();
    let folder = path.parent().unwrap_or(root).to_path_buf();
    let album = tags.album.clone().unwrap_or_else(|| {
        folder
            .file_name()
            .filter(|_| folder != root)
            .map(|folder| folder.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Unknown album".to_string())
    });
    // Compilations have many artists, so an artist cannot identify their album.
    let owner = ["TPE2", "ALBUMARTIST", "ALBUM ARTIST"]
        .iter()
        .find_map(|key| tags.get(key))
        .map(str::to_lowercase)
        .unwrap_or_else(|| name(&folder));
    Track {
        title: tags.title.clone().unwrap_or_else(|| {
            path.file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_else(|| name(&path))
        }),
        artist: ["ARTIST", "TPE1", "TP1"]
            .iter()
            .find_map(|key| tags.get(key))
            .or(tags.artist.as_deref())
            .unwrap_or("Unknown artist")
            .to_string(),
        album_key: format!("{}\n{owner}", album.to_lowercase()),
        album,
        disc: tags
            .get("TPOS")
            .or_else(|| tags.get("DISCNUMBER"))
            .map_or(0, leading_number),
        number: tags.track.as_deref().map_or(0, leading_number),
        seconds: seconds.filter(|seconds| seconds.is_finite() && *seconds > 0.0),
        path,
    }
}

/// Track numbers are often written `3/12`.
fn leading_number(value: &str) -> u32 {
    value
        .trim()
        .split(|character: char| !character.is_ascii_digit())
        .next()
        .and_then(|digits| digits.parse().ok())
        .unwrap_or(0)
}

pub fn count(number: usize, thing: &str) -> String {
    format!("{number} {thing}{}", if number == 1 { "" } else { "s" })
}

impl Library {
    pub fn albums(&self) -> Vec<Group> {
        self.groups(
            |track| track.album_key.clone(),
            |tracks| {
                let artist = &tracks[0].artist;
                let artist = if tracks.iter().all(|track| track.artist == *artist) {
                    artist
                } else {
                    "Various artists"
                };
                Group {
                    key: tracks[0].album_key.clone(),
                    name: tracks[0].album.clone(),
                    detail: format!("{artist} · {}", count(tracks.len(), "track")),
                }
            },
        )
    }

    pub fn artists(&self) -> Vec<Group> {
        self.groups(
            |track| track.artist.to_lowercase(),
            |tracks| Group {
                key: tracks[0].artist.to_lowercase(),
                name: tracks[0].artist.clone(),
                detail: count(tracks.len(), "track"),
            },
        )
    }

    fn groups(
        &self,
        key: impl Fn(&Track) -> String,
        group: impl Fn(&[Arc<Track>]) -> Group,
    ) -> Vec<Group> {
        let mut found = std::collections::BTreeMap::<String, Vec<Arc<Track>>>::new();
        for track in &self.tracks {
            found.entry(key(track)).or_default().push(track.clone());
        }
        let mut groups: Vec<_> = found.values().map(|tracks| group(tracks)).collect();
        groups.sort_by_cached_key(|group| group.name.to_lowercase());
        groups
    }

    pub fn album(&self, key: &str) -> Vec<Arc<Track>> {
        self.ordered_by_album(|track| track.album_key == key)
    }

    pub fn artist(&self, key: &str) -> Vec<Arc<Track>> {
        self.ordered_by_album(|track| track.artist.to_lowercase() == key)
    }

    fn ordered_by_album(&self, wanted: impl Fn(&Track) -> bool) -> Vec<Arc<Track>> {
        let mut tracks: Vec<_> = self.tracks.iter().filter(|track| wanted(track)).cloned().collect();
        tracks.sort_by_cached_key(|track| {
            (track.album_key.clone(), track.disc, track.number, track.path.clone())
        });
        tracks
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tagged(path: &str, pairs: &[(&str, &str)]) -> Arc<Track> {
        let mut tags = Tags::default();
        for (key, value) in pairs {
            tags.push(key, value);
        }
        Arc::new(describe(PathBuf::from(path), Path::new("/m"), &tags, Some(1.0)))
    }

    #[test]
    fn untagged_files_are_named_after_their_file_and_folder() {
        let track = tagged("/m/Demos/first take.mp3", &[]);
        assert_eq!(
            (track.title.as_str(), track.artist.as_str(), track.album.as_str()),
            ("first take", "Unknown artist", "Demos")
        );
        assert_eq!(tagged("/m/loose.mp3", &[]).album, "Unknown album");
    }

    #[test]
    fn albums_keep_disc_and_track_order_and_compilations_stay_whole() {
        let library = Library {
            tracks: vec![
                tagged("/m/a/1.mp3", &[("TALB", "Mix"), ("TPE1", "One"), ("TRCK", "10/12")]),
                tagged("/m/a/2.mp3", &[("TALB", "Mix"), ("TPE1", "Two"), ("TRCK", "2/12")]),
                tagged("/m/a/3.mp3", &[("TALB", "Mix"), ("TPE1", "One"), ("TPOS", "2"), ("TRCK", "1")]),
                tagged("/m/b/1.mp3", &[("TALB", "Mix"), ("TPE1", "Three")]),
            ],
            ..Default::default()
        };
        let albums = library.albums();
        assert_eq!(albums.len(), 2);
        assert_eq!(albums[0].detail, "Various artists · 3 tracks");
        let order: Vec<_> = library.album(&albums[0].key).iter().map(|t| (t.disc, t.number)).collect();
        assert_eq!(order, [(0, 2), (0, 10), (2, 1)]);
        assert_eq!(library.artist("one").len(), 2);
        assert_eq!(library.artists().len(), 3);
    }

    #[test]
    fn performer_wins_over_album_artist() {
        let track = tagged("/m/1.ogg", &[("ALBUMARTIST", "Various"), ("ARTIST", "Singer")]);
        assert_eq!(track.artist, "Singer");
    }

    #[test]
    fn music_folder_setting_is_read_and_a_disabled_one_ignored() {
        let home = Path::new("/home/mobile");
        assert_eq!(
            folder_from_user_dirs("# x\nXDG_MUSIC_DIR=\"$HOME/Tunes\"\n", home),
            Some(PathBuf::from("/home/mobile/Tunes"))
        );
        assert_eq!(folder_from_user_dirs("XDG_MUSIC_DIR=\"$HOME/\"", home), None);
        assert_eq!(folder_from_user_dirs("", home), None);
    }

    #[test]
    #[cfg(unix)]
    fn scan_counts_what_it_cannot_play_and_survives_link_loops() {
        let root = std::env::temp_dir().join(format!("zephyr-scan-{}", std::process::id()));
        fs::create_dir_all(root.join("sub")).unwrap();
        std::os::unix::fs::symlink(&root, root.join("sub/loop")).unwrap();
        fs::write(root.join("a.m4a"), b"x").unwrap();
        fs::write(root.join("sub/broken.mp3"), b"not music").unwrap();
        fs::write(root.join("cover.jpg"), b"x").unwrap();
        fs::write(root.join(".hidden.mp3"), b"x").unwrap();
        let library = scan(&root).unwrap();
        fs::remove_dir_all(&root).unwrap();
        assert_eq!((library.tracks.len(), library.unsupported), (0, 2));
        assert!(scan(&root).is_err());
    }
}
