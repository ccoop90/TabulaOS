#[cfg(target_os = "linux")]
use crate::folders::runtime_folder;
use crate::onboard::Bounds;
#[cfg(target_os = "linux")]
use makepad_widgets::{log, SignalToUI};
use std::path::{Path, PathBuf};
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
        "remus" => Some(("remus", "Remus", "tabula-remus")),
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

#[cfg(target_os = "linux")]
fn app_host() -> Result<PathBuf, String> {
    let host = std::env::var_os("MOBILE_OS_NATIVE_APP_HOST")
        .map_or_else(|| crate::service::helper("native-app-host.py"), PathBuf::from);
    if host.is_file() {
        Ok(host)
    } else {
        Err(format!("Native app host is missing: {}", host.display()))
    }
}

/// Whether both are the same program. All pages of GNOME Settings are.
#[cfg(target_os = "linux")]
fn same_app(one: &str, other: &str) -> bool {
    let program = |kind| client_for_app(kind).map(|(_, _, program)| program);
    one == other || program(one).is_some_and(|name| program(other) == Some(name))
}

const CLOCKS: &str = "clock";

/// GNOME Clocks saves when an alarm rings next, if it is on. Old versions say that it is active.
#[cfg(any(target_os = "linux", test))]
fn alarm_is_on(alarms: &str) -> bool {
    alarms.contains("'ring_time'") || alarms.contains("'active': <true>")
}

/// GNOME Settings runs only once. This turns the one that runs, or is still starting, to the
/// page for online accounts.
#[cfg(target_os = "linux")]
fn turn_to_accounts() -> Result<(), String> {
    let mut page = Command::new("sh")
        .args(["-c", "gdbus wait --session --timeout 60 org.gnome.Settings && \
            exec gnome-control-center online-accounts"])
        .env("XDG_CURRENT_DESKTOP", "MobileOS:GNOME")
        .stdin(Stdio::null())
        .spawn()
        .map_err(|error| format!("Cannot open online accounts: {error}"))?;
    std::thread::spawn(move || page.wait());
    Ok(())
}

/// The folder in which the shell and the app hosts leave each other notes. They keep working
/// when the storage is full, if there is a folder in memory.
#[cfg(any(target_os = "linux", test))]
fn note_folder(runtime: Option<PathBuf>, data_root: &Path) -> Result<PathBuf, String> {
    if let Some(runtime) = runtime.filter(|folder| folder.is_dir()) {
        return Ok(runtime);
    }
    let folder = data_root.join("native-apps");
    std::fs::create_dir_all(&folder)
        .map_err(|error| format!("Cannot create app state directory: {error}"))?;
    Ok(folder)
}

/// Every note about one app. They have its name, and one of these endings.
const NOTES: [&str; 7] = ["bounds", "close", "input", "activity", "hidden", "show", "holds"];

fn remove_note(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[derive(Default)]
struct AppSession {
    pending: Option<Receiver<Result<String, String>>>,
    geometry: Option<PathBuf>,
    last_bounds: Option<Bounds>,
    last_activity: Option<String>,
}

impl AppSession {
    #[cfg(target_os = "linux")]
    fn spawn(
        &mut self,
        kind: &'static str,
        name: &'static str,
        data_root: &Path,
        file: Option<PathBuf>,
    ) -> Result<(), String> {
        if std::env::var_os("DISPLAY").is_none() {
            return Err("Contained apps need an X11 session.".to_string());
        }
        let host = app_host()?;
        let profile = data_root.join("native-apps").join("profiles").join(kind);
        let folder = note_folder(runtime_folder().ok(), data_root)?;
        let geometry = folder.join(format!("surface-{}-{kind}.bounds", std::process::id()));
        for note in NOTES {
            remove_note(&geometry.with_extension(note))
                .map_err(|error| format!("Cannot clear old app state: {error}"))?;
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
                            log!("mobile-os-shell: {name} host: {}", stderr.trim());
                        }
                        if output.status.success() {
                            Ok(format!("Closed {name}"))
                        } else {
                            Err(format!("{name}: {}", host_failure_summary(&stderr)))
                        }
                    });
                if let Err(error) = sender.send(result) {
                    log!("mobile-os-shell: native app result was discarded: {error}");
                }
                SignalToUI::set_ui_signal();
            })
            .map_err(|error| format!("Cannot start app task: {error}"))?;
        self.pending = Some(receiver);
        Ok(())
    }

    /// Asks the app host as another app would: for a file, or with `--client` for an app that a
    /// link has started in it. The program that asks says so if that fails.
    #[cfg(target_os = "linux")]
    fn ask(&self, request: &[&std::ffi::OsStr]) -> Result<(), String> {
        let stem = self.geometry.as_ref().and_then(|path| path.file_stem())
            .ok_or("Missing app surface name.")?;
        let socket = runtime_folder()?
            .join(format!("mobile-os-app-open-{}.sock", stem.to_string_lossy()));
        let mut opener = Command::new("/usr/bin/python3")
            .arg(app_host()?.with_file_name("native-app-open.py"))
            .args(request)
            .env("MOBILE_OS_APP_SOCKET", socket)
            .stdin(Stdio::null())
            .spawn()
            .map_err(|error| format!("Cannot ask the running app: {error}"))?;
        std::thread::spawn(move || opener.wait());
        Ok(())
    }
}

#[derive(Default)]
pub struct NativeApps {
    sessions: std::collections::BTreeMap<&'static str, AppSession>,
    active: Option<&'static str>,
    /// Tells whether an alarm in GNOME Clocks is on.
    #[cfg(target_os = "linux")]
    alarm_search: Option<Receiver<bool>>,
}

impl NativeApps {
    #[cfg(target_os = "linux")]
    pub fn launch_client(&mut self, app_id: &str, data_root: PathBuf) -> Result<&'static str, String> {
        let (kind, name, _) = client_for_app(app_id)
            .ok_or_else(|| format!("No open-source client is configured for {app_id}."))?;
        match self.find(kind)? {
            Some(host) => {
                if kind == "online-accounts" {
                    turn_to_accounts()?;
                }
                self.show(host)?;
            }
            None => {
                self.start_client(kind, &data_root)?;
                self.show(kind)?;
            }
        }
        Ok(name)
    }

    #[cfg(target_os = "linux")]
    fn start_client(&mut self, app_id: &str, data_root: &Path) -> Result<(), String> {
        let (kind, name, executable) = client_for_app(app_id)
            .ok_or_else(|| format!("No open-source client is configured for {app_id}."))?;
        if !executable_on_path(executable) {
            return Err(format!("{name} is not installed ({executable})."));
        }
        self.start(kind, name, data_root, None)
    }

    #[cfg(target_os = "linux")]
    pub fn open_file(&mut self, kind: &str, file: PathBuf, data_root: PathBuf) -> Result<&'static str, String> {
        let (kind, name) =
            reader_for(kind).ok_or_else(|| format!("No app opens this kind of file: {kind}."))?;
        match self.sessions.get(kind) {
            Some(session) => session.ask(&[file.as_os_str()])?,
            None => self.start(kind, name, &data_root, Some(file))?,
        }
        self.show(kind)?;
        Ok(name)
    }

    #[cfg(target_os = "linux")]
    fn start(
        &mut self,
        kind: &'static str,
        name: &'static str,
        data_root: &Path,
        file: Option<PathBuf>,
    ) -> Result<(), String> {
        let mut session = AppSession::default();
        session.spawn(kind, name, data_root, file)?;
        self.sessions.insert(kind, session);
        Ok(())
    }

    /// The alarms of GNOME Clocks ring only while it runs. If one is on, this starts it behind
    /// Home, once. `bounds` is the place that it would have on screen.
    #[cfg(target_os = "linux")]
    pub fn keep_alarms(&mut self, data_root: &Path, bounds: Bounds) -> Result<(), String> {
        if bounds.2 == 0 {
            return Ok(());
        }
        let search = self.alarm_search.get_or_insert_with(|| {
            let (sender, search) = mpsc::channel();
            std::thread::spawn(move || {
                let alarms = Command::new("gsettings").args(["get", "org.gnome.clocks", "alarms"]).output();
                let _ = sender.send(alarms.is_ok_and(|alarms| {
                    alarm_is_on(&String::from_utf8_lossy(&alarms.stdout))
                }));
            });
            search
        });
        if search.try_recv() != Ok(true) || self.sessions.contains_key(CLOCKS) {
            return Ok(());
        }
        self.start_client(CLOCKS, data_root)?;
        let session = self.sessions.get_mut(CLOCKS).ok_or("The app has ended.")?;
        // Hidden first, because it starts as soon as it has bounds.
        session.set_backgrounded(true)?;
        session.update_bounds(bounds)
    }

    /// The running app for this kind. If a link has started it inside another app, that is the
    /// other app, and the name by which this one is known there.
    #[cfg(target_os = "linux")]
    fn running(&self, kind: &str) -> Option<(&'static str, Option<String>)> {
        if let Some(own) = self.sessions.keys().find(|running| same_app(running, kind)) {
            return Some((*own, None));
        }
        self.sessions.iter().find_map(|(running, session)| {
            let holds = std::fs::read_to_string(session.geometry.as_ref()?.with_extension("holds"));
            let held = holds.ok()?.lines().find(|held| same_app(held, kind))?.to_string();
            Some((*running, Some(held)))
        })
    }

    /// The app to show for this kind, if it runs. Inside another app, its window comes to the front.
    #[cfg(target_os = "linux")]
    fn find(&self, kind: &str) -> Result<Option<&'static str>, String> {
        let Some((host, held)) = self.running(kind) else {
            return Ok(None);
        };
        if let Some(held) = held {
            self.sessions[host].ask(&["--client".as_ref(), held.as_ref()])?;
        }
        Ok(Some(host))
    }

    /// The app on screen. One that was sent Home, or that Vision covers, is not.
    pub fn foreground(&self) -> Option<&'static str> {
        self.active
    }

    /// Puts a running app on screen. Another one that was there goes behind Home.
    pub fn show(&mut self, kind: &'static str) -> Result<(), String> {
        if self.active != Some(kind) {
            self.hide()?;
        }
        self.sessions.get_mut(kind).ok_or("The app has ended.")?.set_backgrounded(false)?;
        self.active = Some(kind);
        Ok(())
    }

    /// A running app that has to be shown, because the one on screen has sent it a link.
    #[cfg(target_os = "linux")]
    pub fn take_wanted(&mut self) -> Option<&'static str> {
        let note = self.active_session()?.geometry.as_ref()?.with_extension("show");
        let kind = std::fs::read_to_string(&note).ok().filter(|kind| !kind.trim().is_empty())?;
        if let Err(error) = remove_note(&note) {
            log!("mobile-os-shell: cannot remove {}: {error}", note.display());
        }
        let host = self.find(kind.trim()).unwrap_or_else(|error| {
            log!("mobile-os-shell: {error}");
            None
        });
        host.filter(|host| self.active != Some(host))
    }

    fn active_session(&mut self) -> Option<&mut AppSession> {
        self.sessions.get_mut(self.active?)
    }

    pub fn input_path(&self) -> Option<PathBuf> {
        self.sessions.get(self.active?)?.geometry.as_ref()
            .map(|path| path.with_extension("input"))
    }

    pub fn update_bounds(&mut self, bounds: Bounds) -> Result<(), String> {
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

    /// Whether Back only hides this app. The alarms of GNOME Clocks ring only while it runs.
    /// Another window on top of it is closed as usual.
    pub fn stays(&mut self) -> bool {
        self.active == Some(CLOCKS) && self.active_session().is_some_and(|session| {
            let activity = session.geometry.as_ref()
                .and_then(|path| std::fs::read_to_string(path.with_extension("activity")).ok());
            activity.is_none_or(|activity| activity.ends_with("\nBack to Home"))
        })
    }

    /// Takes the app off the screen. It goes on running.
    pub fn hide(&mut self) -> Result<(), String> {
        let Some(session) = self.active.and_then(|kind| self.sessions.get_mut(kind)) else {
            return Ok(());
        };
        session.set_backgrounded(true)?;
        self.active = None;
        #[cfg(target_os = "linux")]
        if let Some(path) = session.geometry.as_ref() {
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
                        Ok(output) => log!("mobile-os-shell: cannot hide {name} ({}): {}",
                            output.status, String::from_utf8_lossy(&output.stderr)),
                        Err(error) => log!("mobile-os-shell: cannot hide {name}: {error}"),
                    }
                })
            {
                log!("mobile-os-shell: cannot start app hide task: {error}");
            }
        }
        Ok(())
    }

    /// The name of the app on screen, whenever it has opened, or shows another window.
    pub fn activity(&mut self) -> Result<Option<String>, String> {
        match self.active_session() {
            Some(session) => session.activity(),
            None => Ok(None),
        }
    }

    /// Whether the app on screen has a window by now.
    pub fn has_opened(&mut self) -> bool {
        self.active_session().is_some_and(|session| session.last_activity.is_some())
    }

    /// An app that has ended, whether it was on screen, and how it ended.
    pub fn poll(&mut self) -> Option<(&'static str, bool, Result<String, String>)> {
        let finished = self.sessions.iter_mut()
            .find_map(|(kind, session)| session.poll().map(|result| (*kind, result)))?;
        let foreground = self.active == Some(finished.0);
        self.sessions.remove(finished.0);
        if foreground {
            self.active = None;
        }
        #[cfg(target_os = "linux")]
        if finished.0 == CLOCKS && finished.1.is_ok() {
            // It has a button to close it. An alarm that is on needs it all the same.
            self.alarm_search = None;
        }
        Some((finished.0, foreground, finished.1))
    }
}

impl AppSession {
    pub fn update_bounds(&mut self, bounds: Bounds) -> Result<(), String> {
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
            .ok_or_else(|| "No app is available to background.".to_string())?;
        if backgrounded {
            return std::fs::write(path.with_extension("hidden"), b"")
                .map_err(|error| format!("Cannot return Home: {error}"));
        }
        // What was asked of the app before it was hidden does not count any more.
        for note in ["close", "show", "hidden"] {
            remove_note(&path.with_extension(note))
                .map_err(|error| format!("Cannot reopen app: {error}"))?;
        }
        self.last_activity = None;
        Ok(())
    }

    pub fn activity(&mut self) -> Result<Option<String>, String> {
        let Some(path) = &self.geometry else {
            return Ok(None);
        };
        let value = match std::fs::read_to_string(path.with_extension("activity")) {
            Ok(value) => value,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("Cannot read app activity: {error}")),
        };
        if self.last_activity.as_ref() == Some(&value) {
            return Ok(None);
        }
        let (title, _) = value
            .split_once('\n')
            .ok_or_else(|| "Invalid app activity state.".to_string())?;
        let title = title.to_string();
        self.last_activity = Some(value);
        Ok(Some(title))
    }

    pub fn poll(&mut self) -> Option<Result<String, String>> {
        let result = match self.pending.as_ref()?.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err("Native app task disconnected.".to_string()),
        };
        self.pending = None;
        if let Some(path) = self.geometry.take() {
            for note in NOTES {
                if let Err(error) = remove_note(&path.with_extension(note)) {
                    log!("mobile-os-shell: cannot remove app surface state: {error}");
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
                log!("mobile-os-shell: cannot close app session: {error}");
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
            "calendar",
            "clock",
            "weather",
            "settings",
        ] {
            assert!(client_for_app(app).is_some(), "{app} needs a client");
        }
        for native in ["phone", "connectivity", "music", "courier", "photos", "camera"] {
            assert_eq!(client_for_app(native), None);
        }
    }

    #[test]
    fn readers_match_the_app_host() {
        let host = include_str!("../scripts/native-app-host.py");
        for kind in ["pdf", "text", "media", "archive", "office"] {
            let (kind, name) = reader_for(kind).unwrap();
            assert!(host.contains(&format!("\"{kind}\": \"{name}\",")), "{kind}");
        }
        assert!(host.contains("mobile-os-app-open-{args.geometry.stem}.sock"));
        assert!(host.contains("\\nBack to {previous}") && host.contains("else \"Home\""));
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
    use std::sync::mpsc::Sender;

    type End = Sender<Result<String, String>>;

    /// A folder of its own for each test.
    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("mobile-apps-{name}-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        folder
    }

    /// Apps that seem to run. They end when something is sent to them.
    fn running(folder: &Path, kinds: &[&'static str]) -> (NativeApps, Vec<End>) {
        let mut apps = NativeApps::default();
        let ends = kinds.iter().map(|kind| {
            let (end, ended) = std::sync::mpsc::channel();
            apps.sessions.insert(kind, AppSession {
                geometry: Some(folder.join(format!("{kind}.bounds"))),
                pending: Some(ended),
                ..Default::default()
            });
            end
        });
        let ends = ends.collect();
        (apps, ends)
    }

    #[test]
    fn surface_updates_are_complete_and_zero_size_is_not_published() {
        let directory = folder("bounds");
        let path = directory.join("task.bounds");
        let mut app = AppSession {
            geometry: Some(path.clone()),
            ..Default::default()
        };
        app.update_bounds((28, 162, 0, 0)).unwrap();
        assert!(!path.exists());
        app.update_bounds((28, 162, 470, 510)).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "28,162,470,510");
        app.update_bounds((28, 162, 1044, 510)).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "28,162,1044,510");
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_running_app_comes_back_without_what_was_asked_of_it_before() {
        let directory = folder("resume");
        let (mut apps, _ends) = running(&directory, &["notes"]);
        apps.show("notes").unwrap();
        apps.request_close().unwrap();
        std::fs::write(directory.join("notes.show"), "browser").unwrap();
        apps.hide().unwrap();
        assert!(directory.join("notes.hidden").exists());
        apps.show("notes").unwrap();
        for note in ["hidden", "close", "show"] {
            assert!(!directory.join(format!("notes.{note}")).exists(), "{note}");
        }
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn only_the_app_on_screen_is_in_the_foreground() {
        let directory = folder("foreground");
        let (mut apps, ends) = running(&directory, &["notes", "calculator"]);
        apps.show("notes").unwrap();
        assert_eq!(apps.foreground(), Some("notes"));
        apps.show("calculator").unwrap();
        assert!(directory.join("notes.hidden").exists());
        assert_eq!(apps.foreground(), Some("calculator"));
        apps.request_close().unwrap();
        assert!(directory.join("calculator.close").exists());
        assert!(!directory.join("notes.close").exists());
        // One ends behind the other, and the other one after it was sent Home.
        ends[0].send(Ok("Closed Gnote".into())).unwrap();
        assert!(matches!(apps.poll(), Some(("notes", false, Ok(_)))));
        assert_eq!(apps.foreground(), Some("calculator"));
        apps.hide().unwrap();
        assert_eq!(apps.foreground(), None);
        ends[1].send(Ok("Closed GNOME Calculator".into())).unwrap();
        assert!(matches!(apps.poll(), Some(("calculator", false, Ok(_)))));
        assert!(apps.show("notes").is_err());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn the_app_on_screen_reports_its_end() {
        let directory = folder("end");
        let (mut apps, ends) = running(&directory, &["notes"]);
        apps.show("notes").unwrap();
        assert!(apps.poll().is_none());
        ends[0].send(Err("window lost".into())).unwrap();
        assert!(matches!(apps.poll(), Some(("notes", true, Err(_)))));
        assert_eq!(apps.foreground(), None);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_link_brings_the_app_that_opens_it_forward() {
        let directory = folder("link");
        let (mut apps, _ends) = running(&directory, &["browser", "notes"]);
        apps.show("notes").unwrap();
        assert_eq!(apps.take_wanted(), None);
        let note = directory.join("notes.show");
        for (kind, wanted) in [("browser", Some("browser")), ("maps", None), ("notes", None)] {
            std::fs::write(&note, kind).unwrap();
            assert_eq!(apps.take_wanted(), wanted, "{kind}");
            assert!(!note.exists());
        }
        // Still being written.
        std::fs::write(&note, "").unwrap();
        assert_eq!(apps.take_wanted(), None);
        assert!(note.exists());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn all_pages_of_gnome_settings_are_one_app() {
        let directory = folder("settings");
        let (apps, _ends) = running(&directory, &["online-accounts", "notes"]);
        for page in ["settings", "online-accounts"] {
            assert_eq!(apps.running(page), Some(("online-accounts", None)));
        }
        for other in ["bluetooth-settings", "pdf"] {
            assert_eq!(apps.running(other), None);
        }
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn an_app_that_a_link_has_started_is_found_inside_the_other_one() {
        let directory = folder("inside");
        let (apps, _ends) = running(&directory, &["calendar", "notes"]);
        std::fs::write(directory.join("calendar.holds"), "online-accounts").unwrap();
        std::fs::write(directory.join("notes.holds"), "browser
maps").unwrap();
        let held = |host, name: &str| Some((host, Some(name.to_string())));
        assert_eq!(apps.running("browser"), held("notes", "browser"));
        assert_eq!(apps.running("maps"), held("notes", "maps"));
        assert_eq!(apps.running("settings"), held("calendar", "online-accounts"));
        assert_eq!(apps.running("notes"), Some(("notes", None)));
        assert_eq!(apps.running("files"), None);
        // It has been closed there.
        std::fs::write(directory.join("notes.holds"), "").unwrap();
        assert_eq!(apps.running("browser"), None);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn back_hides_clocks_and_closes_what_lies_on_top_of_it() {
        let directory = folder("clocks");
        let (mut apps, _ends) = running(&directory, &["clock", "notes"]);
        apps.show("notes").unwrap();
        std::fs::write(directory.join("notes.activity"), "Gnote\nBack to Home").unwrap();
        assert!(!apps.stays());
        apps.show("clock").unwrap();
        // It is still loading.
        assert!(apps.stays());
        for (activity, stays) in [
            ("GNOME Clocks\nBack to Home", true),
            ("Mobile browser\nBack to GNOME Clocks", false),
        ] {
            std::fs::write(directory.join("clock.activity"), activity).unwrap();
            assert_eq!(apps.stays(), stays, "{activity}");
        }
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn clocks_is_started_only_for_an_alarm_and_only_once() {
        let directory = folder("alarms");
        let found = |alarm| {
            let (sender, search) = mpsc::channel();
            sender.send(alarm).unwrap();
            Some(search)
        };
        let place = (0, 0, 480, 960);
        let (mut apps, ends) = running(&directory, &["clock"]);
        apps.show("clock").unwrap();
        apps.alarm_search = found(true);
        apps.keep_alarms(&directory, place).unwrap();
        assert!(!directory.join("clock.hidden").exists());
        ends[0].send(Ok("Closed GNOME Clocks".into())).unwrap();
        assert!(apps.poll().is_some());
        // Home is not on screen yet.
        apps.keep_alarms(&directory, (0, 0, 0, 0)).unwrap();
        assert!(apps.alarm_search.is_none());
        apps.alarm_search = found(false);
        apps.keep_alarms(&directory, place).unwrap();
        assert!(apps.sessions.is_empty());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn clocks_comes_back_for_an_alarm_when_it_was_closed_but_not_when_it_failed() {
        let directory = folder("closed");
        for (end, again) in
            [(Ok("Closed GNOME Clocks".into()), true), (Err("window lost".into()), false)]
        {
            let (mut apps, ends) = running(&directory, &["clock"]);
            apps.alarm_search = Some(mpsc::channel().1);
            ends[0].send(end).unwrap();
            assert!(apps.poll().is_some());
            assert_eq!(apps.alarm_search.is_none(), again);
        }
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn notes_are_kept_in_memory_if_possible() {
        let directory = folder("runtime");
        let (runtime, data) = (directory.join("run"), directory.join("data"));
        for (given, wanted) in [
            (None, data.join("native-apps")),
            (Some(runtime.clone()), data.join("native-apps")),
        ] {
            assert_eq!(note_folder(given, &data), Ok(wanted.clone()));
            assert!(wanted.is_dir());
        }
        std::fs::create_dir(&runtime).unwrap();
        assert_eq!(note_folder(Some(runtime.clone()), &data), Ok(runtime));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn an_alarm_counts_only_while_it_is_on() {
        for on in [
            "[{'name': <''>, 'hour': <7>, 'minute': <30>, 'ring_time': <'2026-12-30T07:30:00-05'>, 'days': <@ai []>}]",
            "[{'name': <''>, 'active': <true>, 'hour': <7>, 'minute': <30>, 'days': <[0, 1]>}]",
        ] {
            assert!(alarm_is_on(on), "{on}");
        }
        for off in [
            "[{'name': <''>, 'hour': <7>, 'minute': <30>, 'days': <@ai []>}]",
            "[{'name': <''>, 'active': <false>, 'hour': <7>, 'minute': <30>, 'days': <[0, 1]>}]",
            "@aa{sv} []",
            "",
        ] {
            assert!(!alarm_is_on(off), "{off}");
        }
    }
}
