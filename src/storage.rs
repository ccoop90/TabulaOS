use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static NEXT_FILE_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Calendar,
}

impl FileKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Calendar => "Calendar",
        }
    }

    fn directory(self) -> &'static str {
        match self {
            Self::Calendar => "calendar",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredFile {
    pub kind: FileKind,
    pub name: String,
    pub path: PathBuf,
    pub size: u64,
}

#[derive(Clone, Debug)]
pub struct DataStore {
    root: PathBuf,
}

impl DataStore {
    pub fn from_environment() -> io::Result<Self> {
        let root = if let Some(path) = std::env::var_os("MOBILE_OS_DATA_DIR") {
            PathBuf::from(path)
        } else if let Some(path) = std::env::var_os("XDG_DATA_HOME") {
            PathBuf::from(path).join("mobile-os-shell")
        } else if let Some(path) =
            std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
        {
            PathBuf::from(path)
                .join(".local")
                .join("share")
                .join("mobile-os-shell")
        } else {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "set MOBILE_OS_DATA_DIR or a home directory for persistent app data",
            ));
        };
        Self::new(root)
    }

    pub fn new(root: PathBuf) -> io::Result<Self> {
        fs::create_dir_all(&root)?;
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn save_state(&self, name: &str, contents: &str) -> io::Result<()> {
        let name = safe_filename(name);
        let directory = self.root.join("state");
        fs::create_dir_all(&directory)?;
        let path = directory.join(format!("{name}.txt"));
        let temporary = directory.join(format!("{name}-{}.tmp", unique_id()));
        fs::write(&temporary, contents)?;
        if let Err(error) = fs::rename(&temporary, &path) {
            if let Err(cleanup_error) = fs::remove_file(&temporary) {
                return Err(io::Error::new(
                    error.kind(),
                    format!("failed to replace state: {error}; temporary file cleanup failed: {cleanup_error}"),
                ));
            }
            return Err(error);
        }
        Ok(())
    }

    pub fn read_state(&self, name: &str) -> io::Result<Option<String>> {
        let name = safe_filename(name);
        let path = self.root.join("state").join(format!("{name}.txt"));
        match fs::read_to_string(path) {
            Ok(contents) => Ok(Some(contents)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub fn save_record(
        &self,
        kind: FileKind,
        extension: &str,
        contents: &str,
    ) -> io::Result<PathBuf> {
        let extension = extension.trim_start_matches('.').to_ascii_lowercase();
        if extension.is_empty() || !extension.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "file extension must contain only ASCII letters and numbers",
            ));
        }
        let directory = self.root.join(kind.directory());
        fs::create_dir_all(&directory)?;
        let path = directory.join(format!("{}.{}", unique_id(), extension));
        fs::write(&path, contents)?;
        Ok(path)
    }

    pub fn list_files(&self) -> io::Result<Vec<StoredFile>> {
        let mut files = Vec::new();
        for kind in [FileKind::Calendar] {
            let directory = self.root.join(kind.directory());
            let entries = match fs::read_dir(directory) {
                Ok(entries) => entries,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            for entry in entries {
                let entry = entry?;
                let metadata = entry.metadata()?;
                if metadata.is_file() {
                    files.push(StoredFile {
                        kind,
                        name: entry.file_name().to_string_lossy().into_owned(),
                        path: entry.path(),
                        size: metadata.len(),
                    });
                }
            }
        }
        files.sort_by(|left, right| left.name.cmp(&right.name));
        Ok(files)
    }
}

fn unique_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let sequence = NEXT_FILE_ID.fetch_add(1, Ordering::Relaxed);
    format!("{nanos:x}-{sequence:x}")
}

fn safe_filename(value: &str) -> String {
    let name = value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                character
            } else {
                '_'
            }
        })
        .take(64)
        .collect::<String>();
    if name.is_empty() {
        "import".to_string()
    } else {
        name
    }
}

#[cfg(test)]
mod tests {
    use super::{DataStore, FileKind};
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join(format!("mobile-os-storage-{unique}"));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn saves_and_indexes_records_by_supported_kind() {
        let temp = TestDirectory::new();
        let store = DataStore::new(temp.0.join("data")).unwrap();
        let path = store
            .save_record(FileKind::Calendar, "ics", "BEGIN:VCALENDAR")
            .unwrap();

        assert!(path.starts_with(store.root()));
        let files = store.list_files().unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].kind, FileKind::Calendar);
        assert_eq!(
            fs::read_to_string(&files[0].path).unwrap(),
            "BEGIN:VCALENDAR"
        );
    }

    #[test]
    fn persists_shell_state_separately_from_calendar_records() {
        let temp = TestDirectory::new();
        let store = DataStore::new(temp.0.join("data")).unwrap();
        store.save_state("clock-alarm", "07:30").unwrap();

        assert_eq!(
            store.read_state("clock-alarm").unwrap().as_deref(),
            Some("07:30")
        );
        store.save_state("clock-alarm", "off").unwrap();
        assert_eq!(
            store.read_state("clock-alarm").unwrap().as_deref(),
            Some("off")
        );
        assert_eq!(store.read_state("../clock-alarm").unwrap(), None);
    }

    #[test]
    fn failed_state_replace_preserves_destination_and_cleans_temporary_file() {
        let temp = TestDirectory::new();
        let store = DataStore::new(temp.0.join("data")).unwrap();
        let destination = store.root().join("state").join("settings.txt");
        fs::create_dir_all(&destination).unwrap();
        fs::write(destination.join("keep"), "original").unwrap();

        assert!(store.save_state("settings", "new").is_err());
        assert_eq!(
            fs::read_to_string(destination.join("keep")).unwrap(),
            "original"
        );
        let files = fs::read_dir(store.root().join("state"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<Vec<_>>();
        assert_eq!(files, vec!["settings.txt"]);
    }
}
