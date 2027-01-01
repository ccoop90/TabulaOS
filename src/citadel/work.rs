//! Copies, moves and deletes, next to the shell.
//!
//! Nothing is ever replaced: what is there keeps its name, and the newcomer gets a number. A copy has a
//! hidden name until it is complete, so that half a file is never taken for a whole one.

use super::files::{is_hidden, name_of, sum};
use crate::trash;
use makepad_widgets::SignalToUI;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

const PIECE: usize = 1024 * 1024;
/// How often the page hears how far it is.
const OFTEN: Duration = Duration::from_millis(200);
/// Of many that failed, the first few are named.
const MOST_TROUBLE: usize = 3;
/// Left free for everything else that runs.
const SPARE: u64 = 64 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Job {
    Copy { what: Vec<PathBuf>, to: PathBuf },
    Move { what: Vec<PathBuf>, to: PathBuf },
    /// Into the trash in this folder.
    Trash { what: Vec<PathBuf>, trash: PathBuf },
    Restore(Vec<PathBuf>),
    Destroy(Vec<PathBuf>),
}

#[derive(Debug, PartialEq, Eq)]
pub enum News {
    /// Bytes so far, and all of them.
    Going(u64, u64),
    Done(Outcome),
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// Where the things are now.
    pub made: Vec<PathBuf>,
    pub trouble: Vec<String>,
    pub stopped: bool,
}

struct Worker<'a> {
    stop: &'a AtomicBool,
    tell: &'a mut dyn FnMut(News),
    done: u64,
    total: u64,
    told: Instant,
}

const STOPPED: &str = "stopped";

fn is_stop(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::Interrupted && error.to_string() == STOPPED
}

/// Why something failed, for people.
pub fn reason(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::PermissionDenied => "this is not allowed".to_string(),
        io::ErrorKind::NotFound => "it is not there any more".to_string(),
        io::ErrorKind::StorageFull => "there is no room left".to_string(),
        io::ErrorKind::ReadOnlyFilesystem => "nothing can be written there".to_string(),
        io::ErrorKind::CrossesDevices => "it lies on another drive".to_string(),
        io::ErrorKind::ResourceBusy => "something still uses it".to_string(),
        _ => error.to_string(),
    }
}

impl Worker<'_> {
    fn check(&self) -> io::Result<()> {
        match self.stop.load(Ordering::Relaxed) {
            true => Err(io::Error::new(io::ErrorKind::Interrupted, STOPPED)),
            false => Ok(()),
        }
    }

    fn add(&mut self, bytes: u64) {
        self.done += bytes;
        if self.told.elapsed() >= OFTEN {
            self.told = Instant::now();
            (self.tell)(News::Going(self.done, self.total.max(self.done)));
        }
    }

    fn copy_file(&mut self, from: &Path, to: &Path, about: &fs::Metadata) -> io::Result<()> {
        let mut input = File::open(from)?;
        let mut output = File::options().write(true).create_new(true).open(to)?;
        let mut piece = vec![0; PIECE.min(about.len() as usize + 1)];
        loop {
            self.check()?;
            let count = match input.read(&mut piece) {
                Ok(0) => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                count => count?,
            };
            output.write_all(&piece[..count])?;
            self.add(count as u64);
        }
        // A stick without permissions or times of its own is no reason to fail.
        let _ = output.set_permissions(about.permissions());
        if let Ok(time) = about.modified() {
            let _ = output.set_modified(time);
        }
        output.sync_data()
    }

    fn copy_all(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        self.check()?;
        let about = from.symlink_metadata()?;
        if about.is_symlink() {
            return std::os::unix::fs::symlink(fs::read_link(from)?, to);
        }
        if about.is_file() {
            return self.copy_file(from, to, &about);
        }
        if !about.is_dir() {
            return Err(io::Error::new(io::ErrorKind::Unsupported, "it is neither a file nor a folder"));
        }
        fs::create_dir(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            self.copy_all(&entry.path(), &to.join(entry.file_name()))?;
        }
        let _ = fs::set_permissions(to, about.permissions());
        if let (Ok(time), Ok(folder)) = (about.modified(), File::open(to)) {
            let _ = folder.set_modified(time);
        }
        Ok(())
    }

    /// Copies one thing into a folder, and returns its path there.
    fn copy(&mut self, from: &Path, to: &Path) -> io::Result<PathBuf> {
        let place = to.join(from.file_name().ok_or(io::ErrorKind::InvalidInput)?);
        // A name of its own, so a long one does not become too long.
        let half = trash::free_name(&to.join(format!(".citadel-{}", std::process::id()))).ok_or(io::ErrorKind::AlreadyExists)?;
        let copied = self.copy_all(from, &half).and_then(|()| {
            let free = trash::free_name(&place).ok_or(io::ErrorKind::AlreadyExists)?;
            fs::rename(&half, &free).map(|()| free)
        });
        if copied.is_err() {
            let _ = trash::destroy(&half);
        }
        copied
    }

    fn carry(&mut self, from: &Path, to: &Path) -> io::Result<PathBuf> {
        let place = to.join(from.file_name().ok_or(io::ErrorKind::InvalidInput)?);
        if from.parent().is_some_and(|folder| is_same(folder, to)) {
            return Ok(from.to_path_buf());
        }
        let free = trash::free_name(&place).ok_or(io::ErrorKind::AlreadyExists)?;
        match fs::rename(from, &free) {
            Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {
                let (files, bytes) = sum(&[from.to_path_buf()], self.stop);
                self.total += bytes;
                check_room(to, files, bytes)?;
                let copied = self.copy(from, to)?;
                // It is there now. What cannot be removed here stays as well.
                trash::destroy(from)?;
                Ok(copied)
            }
            moved => moved.map(|()| free),
        }
    }
}

fn is_same(one: &Path, other: &Path) -> bool {
    one == other || one.canonicalize().ok().zip(other.canonicalize().ok()).is_some_and(|(one, other)| one == other)
}

fn check_room(to: &Path, files: u64, bytes: u64) -> io::Result<()> {
    let free = super::files::space(to).map_or(u64::MAX, |(free, _)| free);
    // Small files take more room than they have bytes.
    match bytes.saturating_add(files * 4096).saturating_add(SPARE) > free {
        true => Err(io::ErrorKind::StorageFull.into()),
        false => Ok(()),
    }
}

/// A folder that would have to be in itself has no end.
fn check_place(what: &Path, to: &Path) -> io::Result<()> {
    let inside = what.symlink_metadata().is_ok_and(|about| about.is_dir())
        && what.canonicalize().ok().zip(to.canonicalize().ok()).is_some_and(|(what, to)| to.starts_with(what));
    match inside {
        true => Err(io::Error::new(io::ErrorKind::InvalidInput, "a folder cannot go into itself")),
        false => Ok(()),
    }
}

pub fn work(job: &Job, stop: &AtomicBool, tell: &mut dyn FnMut(News)) -> Outcome {
    let mut worker = Worker { stop, tell, done: 0, total: 0, told: Instant::now() };
    let mut outcome = Outcome::default();
    let (Job::Copy { what, .. } | Job::Move { what, .. } | Job::Trash { what, .. } | Job::Restore(what) | Job::Destroy(what)) = job;
    if let Job::Copy { to, .. } = job {
        let (files, bytes) = sum(what, stop);
        worker.total = bytes;
        if check_room(to, files, bytes).is_err() {
            outcome.trouble.push("There is not enough room for it.".to_string());
            return outcome;
        }
    }
    let mut failed = 0;
    for path in what {
        let done = worker.check().and_then(|()| match job {
            Job::Copy { to, .. } => check_place(path, to).and_then(|()| worker.copy(path, to)).map(Some),
            Job::Move { to, .. } => check_place(path, to).and_then(|()| worker.carry(path, to)).map(Some),
            Job::Trash { trash, .. } => trash::throw_away(path, trash).map(Some),
            Job::Restore(_) => trash::bring_back(path).map(Some).map_err(io::Error::other),
            Job::Destroy(_) => trash::destroy(path).map(|()| None),
        });
        match done {
            Ok(place) => outcome.made.extend(place),
            Err(error) if is_stop(&error) => {
                outcome.stopped = true;
                break;
            }
            Err(error) => {
                failed += 1;
                if failed <= MOST_TROUBLE {
                    outcome.trouble.push(format!("{}: {}.", name_of(path), reason(&error).trim_end_matches('.')));
                }
            }
        }
    }
    if failed > MOST_TROUBLE {
        outcome.trouble.push(format!("And {} more.", failed - MOST_TROUBLE));
    }
    outcome
}

/// Copies that a restart has cut off. Nobody else uses such names.
pub fn sweep(folder: &Path) {
    let own = format!(".citadel-{}", std::process::id());
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let (name, path) = (entry.file_name().to_string_lossy().into_owned(), entry.path());
        let number = name.strip_prefix(".citadel-").map(|rest| rest.split('.').next().unwrap_or(rest));
        let ours = number.is_some_and(|number| !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()));
        if ours && is_hidden(&path) && !name.starts_with(&own) {
            let _ = trash::destroy(&path);
        }
    }
}

/// A job that runs, with what it has to say.
pub struct Running {
    pub job: Job,
    stop: Arc<AtomicBool>,
    pub news: Receiver<News>,
}

impl Running {
    pub fn start(job: Job) -> Result<Self, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let (sender, news) = mpsc::channel();
        let (shared, own) = (stop.clone(), job.clone());
        spawn("citadel-work", &sender, move |tell| {
            let outcome = work(&own, &shared, tell);
            tell(News::Done(outcome));
        })?;
        Ok(Self { job, stop, news })
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Does something next to the shell, which hears of it.
pub fn spawn<T: Send + 'static>(
    name: &str,
    sender: &Sender<T>,
    work: impl FnOnce(&mut dyn FnMut(T)) + Send + 'static,
) -> Result<(), String> {
    let sender = sender.clone();
    let task = move || {
        work(&mut |news| {
            let _ = sender.send(news);
            SignalToUI::set_ui_signal();
        })
    };
    std::thread::Builder::new().name(name.to_string()).spawn(task).map(|_| ()).map_err(|error| format!("This cannot be done now: {error}"))
}

#[cfg(test)]
mod tests {
    use super::super::files::tests::Scratch;
    use super::*;

    fn run(job: Job) -> Outcome {
        work(&job, &AtomicBool::new(false), &mut |_| {})
    }

    fn text(path: &Path) -> String {
        fs::read_to_string(path).unwrap()
    }

    fn left(scratch: &Scratch) -> usize {
        fs::read_dir(&scratch.0).unwrap().flatten().filter(|entry| entry.file_name().to_string_lossy().starts_with(".citadel")).count()
    }

    #[test]
    fn a_copy_is_whole_and_replaces_nothing() {
        let scratch = Scratch::new("copy");
        let old = scratch.file("to/a.txt", "old");
        let what = vec![scratch.file("a.txt", "new"), scratch.0.join("tree")];
        scratch.file("tree/deep/b.txt", "b");
        std::os::unix::fs::symlink("deep/b.txt", scratch.0.join("tree/link")).unwrap();
        let time = std::time::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        File::open(&what[0]).unwrap().set_modified(time).unwrap();
        let to = scratch.0.join("to");
        let outcome = run(Job::Copy { what: what.clone(), to: to.clone() });
        assert_eq!(outcome, Outcome { made: vec![to.join("a.2.txt"), to.join("tree")], ..Outcome::default() });
        assert_eq!((text(&old), text(&outcome.made[0]), text(&to.join("tree/link"))), ("old".into(), "new".into(), "b".into()));
        assert_eq!(outcome.made[0].metadata().unwrap().modified().unwrap(), time);
        assert!(to.join("tree/link").is_symlink() && what[1].exists());
        // A copy beside itself.
        let again = run(Job::Copy { what: what[..1].to_vec(), to: scratch.0.clone() });
        assert_eq!(again.made, [scratch.0.join("a.2.txt")]);
        assert_eq!(left(&scratch), 0);
    }

    #[test]
    fn a_move_keeps_both_of_one_name() {
        let scratch = Scratch::new("move");
        scratch.file("to/x/1", "one");
        let other = scratch.file("x/2", "two");
        let to = scratch.0.join("to");
        let outcome = run(Job::Move { what: vec![scratch.0.join("x")], to: to.clone() });
        assert_eq!(outcome.made, [to.join("x.2")]);
        assert!(!other.exists() && to.join("x/1").exists() && to.join("x.2/2").exists());
        // It is there already.
        let same = run(Job::Move { what: outcome.made.clone(), to: to.clone() });
        assert_eq!(same.made, outcome.made);
    }

    #[test]
    fn a_folder_never_goes_into_itself() {
        let scratch = Scratch::new("self");
        scratch.file("a/b/c", "c");
        for to in ["a", "a/b"] {
            for copy in [true, false] {
                let (what, to) = (vec![scratch.0.join("a")], scratch.0.join(to));
                let outcome = run(if copy { Job::Copy { what, to } } else { Job::Move { what, to } });
                assert_eq!(outcome.trouble, ["a: a folder cannot go into itself."]);
            }
        }
        assert_eq!(sum(&[scratch.0.clone()], &AtomicBool::new(false)), (1, 1));
    }

    #[test]
    fn what_was_thrown_away_comes_back_or_goes_for_good() {
        let scratch = Scratch::new("trash");
        let what = vec![scratch.file("docs/a", "a").parent().unwrap().to_path_buf(), scratch.file("b", "b")];
        let trash = scratch.0.join("Trash/files");
        let thrown = run(Job::Trash { what: what.clone(), trash: trash.clone() });
        assert_eq!(thrown.made, [trash.join("docs"), trash.join("b")]);
        assert_eq!(trash::origin(&thrown.made[0]), Some(what[0].clone()));
        assert_eq!(run(Job::Restore(thrown.made[..1].to_vec())).made, what[..1]);
        assert!(run(Job::Destroy(vec![trash.join("b")])).trouble.is_empty());
        assert!(!what[1].exists() && what[0].join("a").exists());
        assert_eq!(fs::read_dir(scratch.0.join("Trash/info")).unwrap().count(), 0);
        // A link goes, and not what it leads to.
        let link = scratch.0.join("link");
        std::os::unix::fs::symlink(&what[0], &link).unwrap();
        run(Job::Destroy(vec![link.clone()]));
        assert!(!link.is_symlink() && what[0].join("a").exists());
    }

    #[test]
    fn a_stopped_copy_leaves_nothing_behind() {
        let scratch = Scratch::new("stop");
        let what = vec![scratch.file("big", &"x".repeat(3 * PIECE)), scratch.file("other", "")];
        let to = scratch.0.join("to");
        fs::create_dir(&to).unwrap();
        let stop = AtomicBool::new(false);
        let mut worker = Worker { stop: &stop, tell: &mut |_| stop.store(true, Ordering::Relaxed), done: 0, total: 0,
            told: Instant::now() - OFTEN * 2 };
        assert!(is_stop(&worker.copy(&what[0], &to).unwrap_err()));
        let outcome = work(&Job::Copy { what: what.clone(), to: to.clone() }, &stop, &mut |_| {});
        assert!(outcome.stopped && outcome.made.is_empty() && what[0].exists());
        assert_eq!(fs::read_dir(&to).unwrap().count(), 0);
    }

    #[test]
    fn failures_are_named_and_the_rest_goes_on() {
        let scratch = Scratch::new("fail");
        let good = scratch.file("good", "g");
        let mut what: Vec<_> = (0..5).map(|number| scratch.0.join(format!("none{number}"))).collect();
        what.push(good);
        let to = scratch.0.join("to");
        fs::create_dir(&to).unwrap();
        let outcome = run(Job::Move { what, to: to.clone() });
        assert_eq!(outcome.made, [to.join("good")]);
        assert_eq!(outcome.trouble.len(), 4);
        assert_eq!((outcome.trouble[0].as_str(), outcome.trouble[3].as_str()), ("none0: it is not there any more.", "And 2 more."));
    }

    #[test]
    fn only_half_copies_of_others_are_swept_away() {
        let scratch = Scratch::new("sweep");
        for name in [".citadel-1", ".citadel-1.2", ".citadel-notes", ".citadel-", "citadel-1"] {
            scratch.file(name, "");
        }
        scratch.file(&format!(".citadel-{}", std::process::id()), "");
        sweep(&scratch.0);
        assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 4);
    }
}
