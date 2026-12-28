#[cfg(target_os = "linux")]
use makepad_widgets::makepad_platform::thread::SignalToUI;
use std::path::PathBuf;
#[cfg(target_os = "linux")]
use std::process::{Command, Stdio};
#[cfg(target_os = "linux")]
use std::sync::mpsc;
use std::sync::mpsc::{Receiver, TryRecvError};

#[cfg(any(target_os = "linux", test))]
pub fn client_for_app(app_id: &str) -> Option<(&'static str, &'static str, &'static str)> {
    match app_id {
        "browser" => Some(("browser", "GNOME Web", "epiphany")),
        "files" => Some(("files", "Thunar", "thunar")),
        "maps" => Some(("maps", "GNOME Maps", "gnome-maps")),
        "notes" => Some(("notes", "Gnote", "gnote")),
        "calculator" => Some(("calculator", "GNOME Calculator", "gnome-calculator")),
        "photos" => Some(("photos", "gThumb", "gthumb")),
        "remus" => Some(("remus", "Remus", "tabula-remus")),
        "camera" => Some(("camera", "Cheese", "cheese")),
        "calendar" => Some(("calendar", "GNOME Calendar", "gnome-calendar")),
        "clock" => Some(("clock", "GNOME Clocks", "gnome-clocks")),
        "weather" => Some(("weather", "GNOME Weather", "gnome-weather")),
        "settings" => Some(("settings", "GNOME Settings", "gnome-control-center")),
        "bluetooth-settings" => {
            Some(("bluetooth-settings", "Bluetooth pairing", "blueman-manager"))
        }
        "online-accounts" => {
            Some(("online-accounts", "Online accounts", "gnome-control-center"))
        }
        _ => None,
    }
}

/// The apps that open a file, as `native-app-host.py` knows them.
#[cfg(any(target_os = "linux", test))]
fn reader_for(kind: &str) -> Option<(&'static str, &'static str)> {
    [
        ("pdf", "Document Reader"),
        ("text", "Text Editor"),
        ("image", "Photo Viewer"),
        ("media", "VLC"),
        ("archive", "Archive Manager"),
        ("office", "LibreOffice"),
    ]
    .into_iter()
    .find(|(known, _)| *known == kind)
}

#[cfg(any(target_os = "linux", test))]
fn host_failure_summary(stderr: &str) -> String {
    // Warnings precede the fatal error, which the host prints last.
    stderr
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .last()
        .map(|line| line.chars().take(1000).collect())
        .unwrap_or_else(|| "The app host exited without an error message.".to_string())
}

#[cfg(target_os = "linux")]
fn executable_on_path(name: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths).any(|directory| directory.join(name).is_file())
    })
}

#[derive(Default)]
struct AppSession {
    pending: Option<Receiver<Result<String, String>>>,
    geometry: Option<PathBuf>,
    active_client: Option<&'static str>,
    last_bounds: Option<(i32, i32, u32, u32)>,
    last_activity: Option<(String, String)>,
}

impl AppSession {
    /// Launches the open-source client that fulfils a home-screen app.
    #[cfg(target_os = "linux")]
    pub fn launch_client(
        &mut self,
        app_id: &str,
        data_root: PathBuf,
    ) -> Result<&'static str, String> {
        let (kind, name, executable) = client_for_app(app_id)
            .ok_or_else(|| format!("No open-source client is configured for {app_id}."))?;
        if self.pending.is_some() {
            if self.active_client == Some(kind) {
                self.set_backgrounded(false)?;
                return Ok(name);
            }

            return Err("Another app is already open. Return to it and close it first.".to_string());
        }
        if !executable_on_path(executable) {
            return Err(format!("{name} is not installed ({executable})."));
        }
        let profile = data_root.join("native-apps").join("profiles").join(kind);
        self.spawn(kind, name, profile, &data_root, None)?;
        self.active_client = Some(kind);
        Ok(name)
    }

    #[cfg(target_os = "linux")]
    fn spawn(
        &mut self,
        kind: &'static str,
        name: &'static str,
        profile: PathBuf,
        data_root: &std::path::Path,
        file: Option<PathBuf>,
    ) -> Result<(), String> {
        if std::env::var_os("DISPLAY").is_none() {
            return Err("Contained apps require an X11 session; they are not supported in the Cage-only phone session yet.".to_string());
        }
        let host = std::env::var_os("MOBILE_OS_NATIVE_APP_HOST")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                let installed =
                    PathBuf::from("/usr/local/lib/mobile-os-shell/runtime/native-app-host.py");
                if installed.is_file() {
                    installed
                } else {
                    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scripts/native-app-host.py")
                }
            });
        if !host.is_file() {
            return Err(format!("Native app host is missing: {}", host.display()));
        }
        let directory = data_root.join("native-apps");
        std::fs::create_dir_all(&directory)
            .map_err(|error| format!("Cannot create app state directory: {error}"))?;
        let geometry = directory.join(format!("surface-{}-{kind}.bounds", std::process::id()));
        for path in [
            &geometry,
            &geometry.with_extension("close"),
            &geometry.with_extension("input"),
            &geometry.with_extension("activity"),
            &geometry.with_extension("hidden"),
        ] {
            match std::fs::remove_file(path) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(format!("Cannot clear old app state: {error}"))
                }
                _ => {}
            }
        }
        self.geometry = Some(geometry.clone());
        self.last_bounds = None;
        self.last_activity = None;
        let (sender, receiver) = mpsc::channel();
        std::thread::Builder::new()
            .name("native-app-task".to_string())
            .spawn(move || {
                let mut command = Command::new("/usr/bin/python3");
                command.arg(host).args(["--kind", kind]);
                command.env("GTK_THEME", "Adwaita:dark");
                if let Some(file) = file {
                    command.arg("--file").arg(file);
                }
                let result = command
                    .arg("--profile")
                    .arg(profile)
                    .arg("--geometry")
                    .arg(geometry)
                    .stdin(Stdio::null())
                    .output()
                    .map_err(|error| format!("Cannot start {name}: {error}"))
                    .and_then(|output| {
                        let stderr = String::from_utf8_lossy(&output.stderr);
                        if !stderr.trim().is_empty() {
                            eprintln!("mobile-os-shell: {name} host: {}", stderr.trim());
                        }
                        if output.status.success() {
                            Ok(format!("Closed {name}"))
                        } else {
                            Err(format!("{name}: {}", host_failure_summary(&stderr)))
                        }
                    });
                if let Err(error) = sender.send(result) {
                    eprintln!("mobile-os-shell: native app result was discarded: {error}");
                }
                SignalToUI::set_ui_signal();
            })
            .map_err(|error| format!("Cannot start app task: {error}"))?;
        self.pending = Some(receiver);
        Ok(())
    }
}

#[derive(Default)]
pub struct NativeApps {
    sessions: std::collections::BTreeMap<&'static str, AppSession>,
    active: Option<&'static str>,
}

impl NativeApps {
    #[cfg(target_os = "linux")]
    pub fn launch_client(&mut self, app_id: &str, data_root: PathBuf) -> Result<&'static str, String> {
        let (kind, name, _) = client_for_app(app_id)
            .ok_or_else(|| format!("No open-source client is configured for {app_id}."))?;
        if !self.sessions.contains_key(kind) {
            let mut session = AppSession::default();
            session.launch_client(app_id, data_root)?;
            self.sessions.insert(kind, session);
        }
        self.bring_forward(kind)?;
        Ok(name)
    }

    #[cfg(target_os = "linux")]
    pub fn open_file(&mut self, kind: &str, file: PathBuf, data_root: PathBuf) -> Result<&'static str, String> {
        let (kind, name) =
            reader_for(kind).ok_or_else(|| format!("No app opens this kind of file: {kind}."))?;
        if self.sessions.contains_key(kind) {
            return Err(format!("{name} still has another file open. Close it first."));
        }
        let mut session = AppSession::default();
        let profile = data_root.join("native-apps").join("profiles").join(kind);
        session.spawn(kind, name, profile, &data_root, Some(file))?;
        session.active_client = Some(kind);
        self.sessions.insert(kind, session);
        self.bring_forward(kind)?;
        Ok(name)
    }

    #[cfg(target_os = "linux")]
    fn bring_forward(&mut self, kind: &'static str) -> Result<(), String> {
        if let Some(previous) = self.active.filter(|previous| *previous != kind) {
            self.sessions.get_mut(previous).unwrap().set_backgrounded(true)?;
        }
        self.sessions.get_mut(kind).unwrap().set_backgrounded(false)?;
        self.active = Some(kind);
        Ok(())
    }

    fn active_session(&mut self) -> Option<&mut AppSession> {
        self.sessions.get_mut(self.active?)
    }

    pub fn input_path(&self) -> Option<PathBuf> {
        self.sessions.get(self.active?)?.geometry.as_ref()
            .map(|path| path.with_extension("input"))
    }

    pub fn update_bounds(&mut self, bounds: (i32, i32, u32, u32)) -> Result<(), String> {
        match self.active_session() {
            Some(session) => session.update_bounds(bounds),
            None => Ok(()),
        }
    }

    pub fn request_close(&mut self) -> Result<(), String> {
        match self.active_session() {
            Some(session) => session.request_close(),
            None => Ok(()),
        }
    }

    pub fn set_backgrounded(&mut self, hidden: bool) -> Result<(), String> {
        let session = self.active_session().ok_or("No app is available to background.")?;
        session.set_backgrounded(hidden)?;
        #[cfg(target_os = "linux")]
        if let Some(path) = session.geometry.as_ref().filter(|_| hidden) {
            // The host may be blocked in accessibility or client startup. Hide
            // its X11 container independently, without closing unsaved windows.
            let hidden = path.with_extension("hidden");
            let stem = path.file_stem().ok_or("Missing app surface name.")?;
            let name = format!("^{}$", stem.to_string_lossy());
            if let Err(error) = std::thread::Builder::new()
                .name("native-app-hide".into())
                .spawn(move || {
                    if !hidden.is_file() {
                        return;
                    }
                    match Command::new("xdotool")
                        .args(["search", "--onlyvisible", "--name", &name, "windowunmap"])
                        .output()
                    {
                        // No match if the host already hid the window or hasn't opened it yet.
                        Ok(output) if output.status.success()
                            || (output.status.code() == Some(1) && output.stderr.is_empty()) => {}
                        Ok(output) => eprintln!("mobile-os-shell: cannot hide {name} ({}): {}",
                            output.status, String::from_utf8_lossy(&output.stderr)),
                        Err(error) => eprintln!("mobile-os-shell: cannot hide {name}: {error}"),
                    }
                })
            {
                eprintln!("mobile-os-shell: cannot start app hide task: {error}");
            }
        }
        Ok(())
    }

    pub fn activity(&mut self) -> Result<Option<(String, String)>, String> {
        match self.active_session() {
            Some(session) => session.activity(),
            None => Ok(None),
        }
    }

    pub fn poll(&mut self) -> Option<(bool, Result<String, String>)> {
        let finished = self.sessions.iter_mut()
            .find_map(|(kind, session)| session.poll().map(|result| (*kind, result)))?;
        let foreground = self.active == Some(finished.0);
        self.sessions.remove(finished.0);
        if foreground {
            self.active = None;
        }
        Some((foreground, finished.1))
    }
}

impl AppSession {
    pub fn update_bounds(&mut self, bounds: (i32, i32, u32, u32)) -> Result<(), String> {
        let Some(path) = &self.geometry else {
            return Ok(());
        };
        if self.last_bounds == Some(bounds) || bounds.2 == 0 || bounds.3 == 0 {
            return Ok(());
        }
        let temporary = path.with_extension("tmp");
        std::fs::write(
            &temporary,
            format!("{},{},{},{}", bounds.0, bounds.1, bounds.2, bounds.3),
        )
        .and_then(|_| std::fs::rename(temporary, path))
        .map_err(|error| format!("Cannot update app surface: {error}"))?;
        self.last_bounds = Some(bounds);
        Ok(())
    }

    pub fn request_close(&self) -> Result<(), String> {
        if let Some(path) = &self.geometry {
            std::fs::write(
                path.with_extension("close"),
                format!("{:?}", std::time::SystemTime::now()),
            )
            .map_err(|error| format!("Cannot close app: {error}"))?;
        }
        Ok(())
    }

    pub fn set_backgrounded(&mut self, backgrounded: bool) -> Result<(), String> {
        let path = self.geometry.as_ref()
            .ok_or_else(|| "No app is available to background.".to_string())?
            .with_extension("hidden");
        if backgrounded {
            std::fs::write(&path, b"")
                .map_err(|error| format!("Cannot return Home: {error}"))
        } else {
            match std::fs::remove_file(path) {
                Ok(()) => {
                    self.last_activity = None;
                    Ok(())
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    self.last_activity = None;
                    Ok(())
                }
                Err(error) => Err(format!("Cannot reopen app: {error}")),
            }
        }
    }

    pub fn activity(&mut self) -> Result<Option<(String, String)>, String> {
        let Some(path) = &self.geometry else {
            return Ok(None);
        };
        let value = match std::fs::read_to_string(path.with_extension("activity")) {
            Ok(value) => value,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("Cannot read app activity: {error}")),
        };
        let (title, back) = value
            .split_once('\n')
            .ok_or_else(|| "Invalid app activity state.".to_string())?;
        let activity = (title.to_string(), back.to_string());
        if self.last_activity.as_ref() == Some(&activity) {
            return Ok(None);
        }
        self.last_activity = Some(activity.clone());
        Ok(Some(activity))
    }

    pub fn poll(&mut self) -> Option<Result<String, String>> {
        let result = match self.pending.as_ref()?.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err("Native app task disconnected.".to_string()),
        };
        self.pending = None;
        self.active_client = None;
        if let Some(path) = self.geometry.take() {
            for path in [
                &path,
                &path.with_extension("close"),
                &path.with_extension("input"),
                &path.with_extension("activity"),
                &path.with_extension("hidden"),
            ] {
                if let Err(error) = std::fs::remove_file(path) {
                    if error.kind() != std::io::ErrorKind::NotFound {
                        eprintln!("mobile-os-shell: cannot remove app surface state: {error}");
                    }
                }
            }
        }
        Some(result)
    }
}

impl Drop for NativeApps {
    fn drop(&mut self) {
        for session in self.sessions.values() {
            if let Err(error) = session.request_close() {
                eprintln!("mobile-os-shell: cannot close app session: {error}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_failures_report_the_final_error_after_warnings() {
        assert_eq!(
            host_failure_summary("Mobile OS X11 error 9\n\nMobile OS app host: window lost\n"),
            "Mobile OS app host: window lost"
        );
        assert_eq!(host_failure_summary(" \n"), "The app host exited without an error message.");
        assert_eq!(host_failure_summary(&"x".repeat(2000)).chars().count(), 1000);
    }

    #[test]
    fn home_apps_map_to_open_source_clients() {
        assert_eq!(
            client_for_app("remus"),
            Some(("remus", "Remus", "tabula-remus"))
        );
        assert_eq!(
            client_for_app("browser"),
            Some(("browser", "GNOME Web", "epiphany"))
        );
        for app in [
            "files",
            "maps",
            "notes",
            "calculator",
            "photos",
            "camera",
            "calendar",
            "clock",
            "weather",
            "settings",
        ] {
            assert!(client_for_app(app).is_some(), "{app} needs a client");
        }
        for native in ["phone", "connectivity", "music", "courier", "contacts"] {
            assert_eq!(client_for_app(native), None);
        }
    }

    #[test]
    fn readers_match_the_app_host() {
        let host = include_str!("../scripts/native-app-host.py");
        for kind in ["pdf", "text", "image", "media", "archive", "office"] {
            let (kind, name) = reader_for(kind).unwrap();
            assert!(host.contains(&format!("\"{kind}\": \"{name}\",")), "{kind}");
        }
        assert_eq!(reader_for("files"), None);
    }

    #[test]
    fn replacement_apps_map_to_their_gnome_clients() {
        for (id, name, executable) in [
            ("calendar", "GNOME Calendar", "gnome-calendar"),
            ("clock", "GNOME Clocks", "gnome-clocks"),
            ("weather", "GNOME Weather", "gnome-weather"),
            ("settings", "GNOME Settings", "gnome-control-center"),
        ] {
            assert_eq!(client_for_app(id), Some((id, name, executable)));
        }
    }
}

#[cfg(test)]
mod surface_tests {
    use super::*;
    #[test]
    fn surface_updates_are_complete_and_zero_size_is_not_published() {
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join(format!("native-app-surface-{}", std::process::id()));
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join("task.bounds");
        let mut apps = AppSession {
            geometry: Some(path.clone()),
            ..Default::default()
        };
        apps.update_bounds((28, 162, 0, 0)).unwrap();
        assert!(!path.exists());
        apps.update_bounds((28, 162, 470, 510)).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "28,162,470,510");
        apps.update_bounds((28, 162, 1044, 510)).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "28,162,1044,510");
        apps.request_close().unwrap();
        assert!(path.with_extension("close").is_file());
        apps.set_backgrounded(true).unwrap();
        assert!(path.with_extension("hidden").is_file());
        apps.set_backgrounded(false).unwrap();
        assert!(!path.with_extension("hidden").exists());
        apps.set_backgrounded(false).unwrap();
        std::fs::remove_file(path.with_extension("close")).unwrap();
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(directory).unwrap();
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn backgrounded_app_can_be_resumed_without_starting_another_process() {
        let directory = std::env::temp_dir().join(format!("mobile-app-resume-{}", std::process::id()));
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join("task.bounds");
        let (_sender, receiver) = mpsc::channel();
        let mut apps = AppSession {
            geometry: Some(path.clone()),
            active_client: Some("notes"),
            pending: Some(receiver),
            ..Default::default()
        };
        apps.set_backgrounded(true).unwrap();
        assert_eq!(apps.launch_client("notes", directory.clone()).unwrap(), "Gnote");
        assert!(!path.with_extension("hidden").exists());
        std::fs::remove_dir(directory).unwrap();
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn switching_apps_keeps_sessions_and_background_exit_does_not_close_foreground() {
        let directory = std::env::temp_dir().join(format!("mobile-app-switch-{}", std::process::id()));
        std::fs::create_dir(&directory).unwrap();
        let mut apps = NativeApps::default();
        let (notes_sender, notes_receiver) = mpsc::channel();
        let (_calculator_sender, calculator_receiver) = mpsc::channel();
        for (kind, receiver) in [("notes", notes_receiver), ("calculator", calculator_receiver)] {
            apps.sessions.insert(kind, AppSession {
                geometry: Some(directory.join(format!("{kind}.bounds"))),
                active_client: Some(kind),
                pending: Some(receiver),
                ..Default::default()
            });
        }
        apps.active = Some("notes");
        apps.launch_client("calculator", directory.clone()).unwrap();
        assert!(directory.join("notes.hidden").exists());
        assert_eq!(apps.sessions.len(), 2);
        apps.request_close().unwrap();
        assert!(directory.join("calculator.close").exists());
        assert!(!directory.join("notes.close").exists());
        std::fs::remove_file(directory.join("calculator.close")).unwrap();
        apps.launch_client("notes", directory.clone()).unwrap();
        assert!(!directory.join("notes.hidden").exists());
        assert!(directory.join("calculator.hidden").exists());
        apps.launch_client("calculator", directory.clone()).unwrap();
        notes_sender.send(Ok("Closed Gnote".into())).unwrap();
        assert!(matches!(apps.poll(), Some((false, Ok(_)))));
        assert_eq!(apps.active, Some("calculator"));
        assert!(apps.sessions.contains_key("calculator"));
        apps.set_backgrounded(false).unwrap();
        drop(apps);
        std::fs::remove_file(directory.join("calculator.close")).unwrap();
        std::fs::remove_dir(directory).unwrap();
    }
}
