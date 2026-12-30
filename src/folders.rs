//! The user's own folders, as XDG names them.

use std::fs;
use std::path::{Path, PathBuf};

/// The folder that XDG calls `key`, such as `MUSIC`, or `name` in the home directory.
pub fn user_folder(key: &str, name: &str) -> Result<PathBuf, String> {
    let variable = format!("XDG_{key}_DIR");
    if let Some(path) = std::env::var_os(&variable).filter(|path| !path.is_empty()) {
        return Ok(PathBuf::from(path));
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .ok_or_else(|| format!("There is no home directory to look for {name} in."))?;
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"));
    let configured = fs::read_to_string(config.join("user-dirs.dirs"))
        .ok()
        .and_then(|text| folder_from_user_dirs(&text, &variable, &home));
    Ok(configured.unwrap_or_else(|| home.join(name)))
}

/// Where the programs of this session meet. Nobody else can go there.
pub fn runtime_folder() -> Result<PathBuf, String> {
    let folder = std::env::var_os("XDG_RUNTIME_DIR").ok_or("The session has no XDG_RUNTIME_DIR.")?;
    Ok(PathBuf::from(folder))
}

fn folder_from_user_dirs(text: &str, variable: &str, home: &Path) -> Option<PathBuf> {
    let value = text
        .lines()
        .find_map(|line| line.trim().strip_prefix(variable)?.strip_prefix('='))?
        .trim()
        .trim_matches('"');
    let path = match value.strip_prefix("$HOME") {
        Some(rest) => home.join(rest.trim_start_matches('/')),
        None => PathBuf::from(value),
    };
    // XDG turns a folder off by pointing it at the home directory itself.
    (path.is_absolute() && path != home).then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_setting_is_read_and_a_disabled_one_ignored() {
        let home = Path::new("/home/me");
        let folder = |text| folder_from_user_dirs(text, "XDG_MUSIC_DIR", home);
        assert_eq!(
            folder("# comment\nXDG_VIDEOS_DIR=\"$HOME/V\"\nXDG_MUSIC_DIR=\"$HOME/Tunes\"\n"),
            Some(PathBuf::from("/home/me/Tunes"))
        );
        assert_eq!(folder("XDG_MUSIC_DIR=\"/data/music\""), Some(PathBuf::from("/data/music")));
        assert_eq!(folder("XDG_MUSIC_DIR=\"$HOME/\""), None);
        assert_eq!(folder("XDG_PICTURES_DIR=\"$HOME/P\""), None);
    }
}
