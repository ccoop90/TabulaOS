//! The notes themselves: plain files in a folder that every other program can read too.
//!
//! Nothing is kept beside them but which ones are pinned. A file is replaced in one step, so
//! that it is never half written, and never over what another program has written since.

use super::markup::words_of;
use super::typing::{item_of, Fences};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

/// A longer file is not read.
pub const MOST_BYTES: u64 = 2 * 1024 * 1024;
/// The text field lays all of its text out for every letter. In a longer note, typing would lag.
pub const MOST_TO_WRITE: usize = 200 * 1024;
const MOST_NOTES: usize = 5000;
const DEEPEST: usize = 4;
/// Notes in this folder are drafts.
pub const DRAFTS: &str = "Drafts";
const LONGEST_NAME: usize = 60;

static NEXT: AtomicU64 = AtomicU64::new(0);

/// When a file was written and how long it is, to notice that someone else has changed it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub changed: SystemTime,
    length: u64,
}

impl Stamp {
    pub fn of(path: &Path) -> io::Result<Self> {
        let about = fs::metadata(path)?;
        Ok(Self { changed: about.modified()?, length: about.len() })
    }
}

/// How a file marks its beginning and its lines. It stays that way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Form {
    mark: bool,
    crlf: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub path: PathBuf,
    /// With plain line ends.
    pub text: String,
    pub form: Form,
    pub stamp: Stamp,
    /// The first line that has words, or else the name of the file.
    pub title: String,
    /// The line after it.
    pub preview: String,
    /// The done and all tasks, if it has any.
    pub tasks: Option<(usize, usize)>,
    /// The title and the text in small letters, for the search.
    folded: String,
}

impl Note {
    pub fn new(path: PathBuf, text: String, form: Form, stamp: Stamp) -> Self {
        let markdown = is_markdown(&path);
        let mut lines = lines_of(&text, markdown).take(2).collect::<Vec<_>>().into_iter();
        let title = lines.next().unwrap_or_else(|| stem(&path));
        let preview = lines.next().unwrap_or_default();
        let tasks = Some(tasks_in(&text)).filter(|(_, all)| markdown && *all > 0);
        let folded = format!("{}\n{text}", stem(&path)).to_lowercase();
        Self { path, text, form, stamp, title, preview, tasks, folded }
    }

    pub fn read(path: &Path) -> Result<Self, String> {
        let fail = |error: io::Error| format!("This file cannot be read: {error}");
        // Before the text: what is written in between is then noticed.
        let stamp = Stamp::of(path).map_err(fail)?;
        if stamp.length > MOST_BYTES {
            return Err(format!("This file is too long for Folio, which takes up to {} MB.", MOST_BYTES >> 20));
        }
        let text = String::from_utf8(fs::read(path).map_err(fail)?)
            .ok()
            .filter(|text| !text.contains('\0'))
            .ok_or("This file is not text in UTF-8.")?;
        let (text, form) = plain_lines(text);
        Ok(Self::new(path.to_path_buf(), text, form, stamp))
    }

    pub fn is_draft(&self, folder: &Path) -> bool {
        is_draft(&self.path, folder)
    }

    /// Whether all of these words, in small letters, are in it.
    pub fn has(&self, words: &[String]) -> bool {
        words.iter().all(|word| self.folded.contains(word.as_str()))
    }
}

fn plain_lines(text: String) -> (String, Form) {
    let mark = text.starts_with('\u{feff}');
    let text = if mark { text['\u{feff}'.len_utf8()..].to_string() } else { text };
    let all = text.matches('\n').count();
    let crlf = text.matches("\r\n").count();
    if crlf == 0 {
        return (text, Form { mark, crlf: false });
    }
    // Where both are in use, the more common one wins once the note is changed.
    (text.replace("\r\n", "\n"), Form { mark, crlf: crlf * 2 > all })
}

fn with_form(text: &str, form: Form) -> String {
    let lines = if form.crlf { text.replace('\n', "\r\n") } else { text.to_string() };
    if form.mark { format!("\u{feff}{lines}") } else { lines }
}

pub fn stem(path: &Path) -> String {
    path.file_stem().unwrap_or_default().to_string_lossy().into_owned()
}

pub fn is_note(path: &Path) -> bool {
    let kind = path.extension().map(|kind| kind.to_string_lossy().to_ascii_lowercase());
    matches!(kind.as_deref(), Some("md" | "markdown" | "txt"))
}

pub fn is_markdown(path: &Path) -> bool {
    is_note(path) && !path.extension().is_some_and(|kind| kind.eq_ignore_ascii_case("txt"))
}

pub fn is_draft(path: &Path, folder: &Path) -> bool {
    path.starts_with(folder.join(DRAFTS))
}

/// The text without the settings that some programs write at the top of a Markdown file.
fn body_of(text: &str, markdown: bool) -> &str {
    let settings = text.strip_prefix("---\n").filter(|_| markdown);
    let rest = settings.and_then(|rest| Some(&rest[rest.find("\n---\n")? + 5..]));
    rest.unwrap_or(text)
}

/// The words of a line, without what Markdown puts around them.
fn bare(line: &str, markdown: bool) -> String {
    if !markdown {
        return line.trim().to_string();
    }
    let mut rest = line.trim();
    loop {
        let before = rest;
        rest = rest.trim_start_matches('>').trim_start();
        let hashes = rest.len() - rest.trim_start_matches('#').len();
        if (1..=6).contains(&hashes) && rest[hashes..].chars().next().is_none_or(char::is_whitespace) {
            rest = rest[hashes..].trim();
        }
        if let Some(item) = item_of(rest) {
            rest = rest[item.body..].trim();
        }
        if rest == before {
            break;
        }
    }
    if rest.len() >= 3 && ['-', '*', '_', '='].iter().any(|sign| rest.chars().all(|other| other == *sign)) {
        return String::new();
    }
    words_of(rest)
}

/// The lines that have words.
fn lines_of(text: &str, markdown: bool) -> impl Iterator<Item = String> + '_ {
    body_of(text, markdown).lines().map(move |line| bare(line, markdown)).filter(|line| !line.is_empty())
}

pub fn title_of(text: &str, markdown: bool) -> Option<String> {
    lines_of(text, markdown).next()
}

pub fn tasks_in(text: &str) -> (usize, usize) {
    let mut fences = Fences::default();
    let boxes = text.lines().filter(|line| !fences.hides(line)).filter_map(|line| item_of(line)?.done);
    boxes.fold((0, 0), |(done, all), this| (done + usize::from(this), all + 1))
}

/// A file name that says what is in the note, and that every file system takes.
fn name_for(title: &str) -> String {
    let words: String = title
        .chars()
        .map(|sign| if sign.is_control() || "/\\:*?\"<>|".contains(sign) { ' ' } else { sign })
        .collect();
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    let words = words.trim_start_matches(['.', '-', ' ']);
    let mut name = String::new();
    for word in words.split(' ') {
        if name.chars().count() + word.chars().count() >= LONGEST_NAME && !name.is_empty() {
            break;
        }
        if !name.is_empty() {
            name.push(' ');
        }
        name.extend(word.chars().take(LONGEST_NAME));
    }
    // A name can have 255 bytes, and some signs need four of them.
    let name = name.trim_end_matches(['.', ' ', ',', ';', '!']);
    if name.is_empty() {
        let now = makepad_civil_time::local_now();
        return format!("Note {:04}-{:02}-{:02} {:02}.{:02}", now.year, now.month, now.day, now.hour, now.minute);
    }
    name.to_string()
}

/// A free name in a folder. It belongs to an empty file from then on, so that nobody else takes it.
fn reserve(folder: &Path, name: &str, kind: &str) -> io::Result<PathBuf> {
    fs::create_dir_all(folder)?;
    for number in 1.. {
        let name = if number == 1 { format!("{name}.{kind}") } else { format!("{name} {number}.{kind}") };
        let path = folder.join(name);
        match private().create_new(true).open(&path) {
            Ok(_) => return Ok(path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// Nobody else on the phone needs to read new notes.
fn private() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
}

/// Puts a text in the place of a file. Until all of it is stored, the old one stays.
pub fn replace(path: &Path, bytes: &[u8]) -> io::Result<Stamp> {
    // A link goes on leading to the file that it leads to.
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let folder = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let part = folder.join(format!(".folio-{}-{}.part", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let written = (|| {
        let mut file = private().create_new(true).open(&part)?;
        file.write_all(bytes)?;
        if let Ok(old) = fs::metadata(&path) {
            file.set_permissions(old.permissions())?;
        }
        file.sync_all()?;
        fs::rename(&part, &path)?;
        Stamp::of(&path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&part);
    }
    written
}

/// Writes a new note into a folder, under a name that its text gives it.
pub fn create(folder: &Path, text: &str, markdown: bool) -> Result<Note, String> {
    let name = name_for(&title_of(text, markdown).unwrap_or_default());
    write_new(folder, &name, if markdown { "md" } else { "txt" }, text, Form::default())
}

fn write_new(folder: &Path, name: &str, kind: &str, text: &str, form: Form) -> Result<Note, String> {
    let path = reserve(folder, name, kind).map_err(|error| format!("The note could not be saved: {error}"))?;
    match replace(&path, with_form(text, form).as_bytes()) {
        Ok(stamp) => Ok(Note::new(path, text.to_string(), form, stamp)),
        Err(error) => {
            let _ = fs::remove_file(&path);
            Err(format!("The note could not be saved: {error}"))
        }
    }
}

/// Saves another text into the file of a note. If something else has changed that file, it stays
/// as it is, and the text goes into a new one beside it. Returns the note, and whether that was so.
pub fn save(note: &Note, text: &str) -> Result<(Note, bool), String> {
    let fail = |error: io::Error| format!("The note could not be saved: {error}");
    match Stamp::of(&note.path) {
        Ok(stamp) if stamp != note.stamp => {
            // Written anew, but perhaps with the same text.
            let other = Note::read(&note.path).ok().map(|other| other.text);
            if other.as_deref() != Some(&note.text) && other.as_deref() != Some(text) {
                let folder = note.path.parent().ok_or("The note has no folder.")?;
                let kind = note.path.extension().unwrap_or_default().to_string_lossy().into_owned();
                let name = format!("{} (from Folio)", stem(&note.path));
                return Ok((write_new(folder, &name, &kind, text, note.form)?, true));
            }
        }
        // It was deleted or its folder moved. What the user has on screen is worth keeping.
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(note.path.parent().unwrap_or(&note.path)).map_err(fail)?;
        }
        Err(error) => return Err(fail(error)),
        Ok(_) => {}
    }
    let stamp = replace(&note.path, with_form(text, note.form).as_bytes()).map_err(fail)?;
    Ok((Note::new(note.path.clone(), text.to_string(), note.form, stamp), false))
}

/// Gives a note another folder, name or kind. Nothing that is there already is replaced.
fn go_to(note: &Note, folder: &Path, name: &str, kind: &str) -> Result<Note, String> {
    let fail = |error: io::Error| format!("The note could not be moved: {error}");
    let place = reserve(folder, name, kind).map_err(fail)?;
    if let Err(error) = fs::rename(&note.path, &place) {
        let _ = fs::remove_file(&place);
        return Err(fail(error));
    }
    Ok(Note::new(place, note.text.clone(), note.form, note.stamp))
}

fn kind_of(note: &Note) -> String {
    note.path.extension().unwrap_or_default().to_string_lossy().into_owned()
}

/// Names the file of a note after its title, unless it is already.
pub fn name_by_title(note: &Note) -> Result<Option<Note>, String> {
    let Some(title) = title_of(&note.text, is_markdown(&note.path)) else { return Ok(None) };
    let name = name_for(&title);
    let now = stem(&note.path);
    let numbered = now.strip_prefix(&name).and_then(|rest| rest.strip_prefix(' '));
    if now == name || numbered.is_some_and(|number| number.parse::<u32>().is_ok()) {
        return Ok(None);
    }
    go_to(note, note.path.parent().unwrap_or(&note.path), &name, &kind_of(note)).map(Some)
}

/// Moves a note into the drafts, or out of them.
pub fn set_draft(note: &Note, folder: &Path, draft: bool) -> Result<Note, String> {
    let place = if draft { folder.join(DRAFTS) } else { folder.to_path_buf() };
    go_to(note, &place, &stem(&note.path), &kind_of(note))
}

/// Makes Markdown of a plain text, or the other way round. Only the name of the file changes.
pub fn set_markdown(note: &Note, markdown: bool) -> Result<Note, String> {
    go_to(note, note.path.parent().unwrap_or(&note.path), &stem(&note.path), if markdown { "md" } else { "txt" })
}

#[derive(Debug, Default)]
pub struct Found {
    pub notes: Vec<Note>,
    /// Files that are too long or not in UTF-8.
    pub unreadable: usize,
}

/// Reads all notes in a folder and the folders in it. `known` saves reading those that are the same.
pub fn scan(folder: &Path, known: &[Note]) -> io::Result<Found> {
    let known: std::collections::HashMap<&Path, &Note> = known.iter().map(|note| (note.path.as_path(), note)).collect();
    let mut found = Found::default();
    let mut folders = vec![(folder.to_path_buf(), 0)];
    while let Some((place, depth)) = folders.pop() {
        let entries = match fs::read_dir(&place) {
            Ok(entries) => entries,
            // There is no such folder before the first note.
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) if depth == 0 => return Err(error),
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            if entry.file_name().as_encoded_bytes().starts_with(b".") {
                continue;
            }
            let path = entry.path();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => {
                    if depth < DEEPEST {
                        folders.push((path, depth + 1));
                    }
                }
                Ok(_) if is_note(&path) && path.is_file() && found.notes.len() < MOST_NOTES => {
                    let same = known.get(path.as_path()).filter(|note| Stamp::of(&path).is_ok_and(|stamp| stamp == note.stamp));
                    match same.map(|note| Ok((*note).clone())).unwrap_or_else(|| Note::read(&path)) {
                        Ok(note) => found.notes.push(note),
                        Err(_) => found.unreadable += 1,
                    }
                }
                _ => {}
            }
        }
    }
    sort(&mut found.notes);
    Ok(found)
}

/// The note that was changed last comes first.
pub fn sort(notes: &mut [Note]) {
    notes.sort_by(|one, other| other.stamp.changed.cmp(&one.stamp.changed).then_with(|| one.path.cmp(&other.path)));
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A folder of its own for each test.
    pub struct Folder(pub PathBuf);

    impl Folder {
        pub fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("folio-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }

        pub fn write(&self, name: &str, text: &str) -> PathBuf {
            let path = self.0.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            path
        }

        pub fn names(&self) -> Vec<String> {
            let mut names: Vec<_> =
                fs::read_dir(&self.0).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
            names.sort();
            names
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_title_is_the_first_line_with_words() {
        let title = |text| title_of(text, true);
        assert_eq!(title("\n\n# **Tide** tables #1\nmore").as_deref(), Some("Tide tables #1"));
        assert_eq!(title("- [x] Milk").as_deref(), Some("Milk"));
        assert_eq!(title("> 1. `cargo` test").as_deref(), Some("cargo test"));
        assert_eq!(title("---\ntags: a\n---\n\nReal title").as_deref(), Some("Real title"));
        assert_eq!(title("---\nAfter a line").as_deref(), Some("After a line"));
        assert_eq!(title("*a* [b](https://c.test) & `d_e_` ![f](g.png) 2 * 3").as_deref(), Some("a b & d_e_ [f] 2 * 3"));
        assert_eq!(title("#hashtag first").as_deref(), Some("#hashtag first"));
        assert_eq!(title(" \n# \n- [ ] \n"), None);
        assert_eq!(title_of("# not a heading", false).as_deref(), Some("# not a heading"));
    }

    #[test]
    fn tasks_are_counted_but_not_those_in_code() {
        assert_eq!(tasks_in("- [x] a\n  * [ ] b\n1. [X] c\n- [] d\n- [ ]e\n```\n- [ ] f\n```\n- [ ]\n"), (2, 4));
    }

    #[test]
    fn names_suit_every_file_system() {
        assert_eq!(name_for("Trip: Lisbon / Porto?"), "Trip Lisbon Porto");
        assert_eq!(name_for("../../etc/passwd"), "etc passwd");
        assert_eq!(name_for(".hidden."), "hidden");
        assert_eq!(name_for("Dear all,"), "Dear all");
        assert!(name_for("???").starts_with("Note 2"));
        let long = name_for(&"word ".repeat(50));
        assert!(long.chars().count() <= LONGEST_NAME && long.ends_with("word"), "{long}");
        assert!(name_for(&"🜁".repeat(300)).len() <= 250);
    }

    #[test]
    fn a_note_gets_a_name_and_keeps_it_free_for_others() {
        let folder = Folder::new("create");
        let first = create(&folder.0, "# Groceries\n", true).unwrap();
        let second = create(&folder.0, "Groceries", true).unwrap();
        assert_eq!(folder.names(), ["Groceries 2.md", "Groceries.md"]);
        assert_eq!(Note::read(&first.path).unwrap(), first);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&first.path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        // The title grows while it is typed, and the file follows once.
        assert_eq!(name_by_title(&second).unwrap(), None);
        let (longer, _) = save(&second, "Groceries for Sunday").unwrap();
        let named = name_by_title(&longer).unwrap().unwrap();
        assert_eq!(stem(&named.path), "Groceries for Sunday");
        assert_eq!(folder.names(), ["Groceries for Sunday.md", "Groceries.md"]);
    }

    #[test]
    fn a_file_keeps_its_line_ends_mark_and_rights() {
        let folder = Folder::new("form");
        let path = folder.write("windows.txt", "\u{feff}one\r\ntwo\r\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        }
        let note = Note::read(&path).unwrap();
        assert_eq!(note.text, "one\ntwo\n");
        save(&note, "one\ntwo\nthree").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "\u{feff}one\r\ntwo\r\nthree");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o640);
        }
        assert_eq!(folder.names(), ["windows.txt"]);
    }

    #[test]
    fn what_another_program_wrote_is_never_lost() {
        let folder = Folder::new("conflict");
        let path = folder.write("plan.md", "first");
        let note = Note::read(&path).unwrap();
        fs::write(&path, "theirs, and longer").unwrap();
        let (mine, apart) = save(&note, "mine").unwrap();
        assert!(apart);
        assert_eq!(mine.path.file_name().unwrap(), "plan (from Folio).md");
        assert_eq!(fs::read_to_string(&path).unwrap(), "theirs, and longer");
        assert_eq!(fs::read_to_string(&mine.path).unwrap(), "mine");
        // The next change goes there too, without another copy.
        let (again, apart) = save(&mine, "mine again").unwrap();
        assert!(!apart && again.path == mine.path);
        // Written by another program, but the same.
        let note = Note::read(&path).unwrap();
        fs::write(&path, "theirs, and longer").unwrap();
        assert!(!save(&note, "changed").unwrap().1);
        // A note that was deleted comes back with what is on screen.
        let note = Note::read(&path).unwrap();
        fs::remove_file(&path).unwrap();
        assert!(!save(&note, "still here").unwrap().1);
        assert_eq!(fs::read_to_string(&path).unwrap(), "still here");
    }

    #[test]
    #[cfg(unix)]
    fn a_save_that_fails_leaves_the_old_text() {
        let folder = Folder::new("fails");
        let path = folder.write("a.md", "old");
        let note = Note::read(&path).unwrap();
        // Something that is no file is in the way of the new one.
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        fs::write(path.join("inside"), "x").unwrap();
        assert!(save(&Note { stamp: Stamp::of(&path).unwrap(), ..note }, "new").is_err());
        assert!(path.join("inside").exists());
        assert_eq!(folder.names(), ["a.md"]);
    }

    #[test]
    fn notes_move_between_drafts_and_kinds_without_replacing_others() {
        let folder = Folder::new("move");
        folder.write("Drafts/Speech.md", "another one");
        let note = Note::read(&folder.write("Speech.md", "Speech")).unwrap();
        let draft = set_draft(&note, &folder.0, true).unwrap();
        assert!(draft.is_draft(&folder.0) && !note.is_draft(&folder.0));
        assert_eq!(draft.path, folder.0.join("Drafts/Speech 2.md"));
        let plain = set_markdown(&draft, false).unwrap();
        assert_eq!(plain.path, folder.0.join("Drafts/Speech 2.txt"));
        assert!(!is_markdown(&plain.path));
        assert_eq!(fs::read_to_string(folder.0.join("Drafts/Speech.md")).unwrap(), "another one");
        assert!(set_draft(&note, &folder.0, true).is_err());
        assert_eq!(folder.names(), ["Drafts"]);
    }

    #[test]
    fn a_folder_is_read_with_its_folders() {
        let folder = Folder::new("scan");
        assert!(scan(&folder.0.join("none"), &[]).unwrap().notes.is_empty());
        folder.write("a.md", "Alpha\n\n- [ ] one\n- [x] two");
        folder.write("Work/b.txt", "Beta");
        folder.write(".hidden.md", "no");
        folder.write(".git/c.md", "no");
        folder.write("picture.png", "no");
        folder.write("long.md", &"x".repeat(MOST_BYTES as usize + 1));
        fs::write(folder.0.join("latin.txt"), b"caf\xe9").unwrap();
        let found = scan(&folder.0, &[]).unwrap();
        let mut titles: Vec<_> = found.notes.iter().map(|note| note.title.clone()).collect();
        titles.sort();
        assert_eq!((titles, found.unreadable), (vec!["Alpha".to_string(), "Beta".to_string()], 2));
        let alpha = found.notes.iter().find(|note| note.title == "Alpha").unwrap();
        assert_eq!((alpha.tasks, alpha.preview.as_str()), (Some((1, 2)), "one"));
        let words = |text: &str| text.split(' ').map(str::to_string).collect::<Vec<_>>();
        assert!(alpha.has(&words("two alp")) && !alpha.has(&words("alpha beta")));
        assert_eq!(scan(&folder.0, &found.notes).unwrap().notes, found.notes);
    }
}
