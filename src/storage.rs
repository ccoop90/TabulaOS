use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static NEXT_FILE_ID: AtomicU64 = AtomicU64::new(0);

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
}

/// Writes a file of an app whole or not at all, and for its owner only.
pub fn keep(folder: &Path, name: &str, contents: &str) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let temporary = folder.join(format!("{name}-{}.tmp", unique_id()));
    let write = || {
        fs::create_dir_all(folder)?;
        let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temporary)?;
        file.write_all(contents.as_bytes())?;
        fs::rename(&temporary, folder.join(name))
    };
    write().map_err(|error| {
        let _ = fs::remove_file(&temporary);
        format!("{}: {error}", folder.join(name).display())
    })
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
    use super::DataStore;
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
    fn persists_shell_state() {
        let temp = TestDirectory::new();
        let store = DataStore::new(temp.0.join("data")).unwrap();
        store.save_state("first-run", "complete").unwrap();

        assert_eq!(
            store.read_state("first-run").unwrap().as_deref(),
            Some("complete")
        );
        store.save_state("first-run", "again").unwrap();
        assert_eq!(
            store.read_state("first-run").unwrap().as_deref(),
            Some("again")
        );
        assert_eq!(store.read_state("../first-run").unwrap(), None);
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
