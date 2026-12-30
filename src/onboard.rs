//! Runs the Onboard on-screen keyboard (GPL-3.0, separate process) as an
//! always-on-top X11 window placed over the shell's keyboard panel, styled
//! after Gboard. Onboard's `--xid` plug cannot be used: without an XEmbed
//! socket it draws but ignores taps. Without X11 or Onboard no keyboard is shown.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::path::{Path, PathBuf};
#[cfg(target_os = "linux")]
use crate::folders::runtime_folder;

pub type Bounds = (i32, i32, u32, u32);

pub const THEME_NAME: &str = "Gboard";

/// Isolated GSettings keyfile so Onboard never touches the user's dconf
/// settings and always starts with the Mobile OS phone layout and theme.
pub fn settings_keyfile(theme: &Path) -> String {
    format!(
        "[org/onboard]\n\
         use-system-defaults=false\n\
         show-status-icon=false\n\
         start-minimized=true\n\
         show-tooltips=false\n\
         system-theme-tracking-enabled=false\n\
         layout='Phone'\n\
         theme='{}'\n\
         \n\
         [org/onboard/window]\n\
         force-to-top=true\n\
         window-decoration=false\n\
         docking-enabled=false\n\
         enable-inactive-transparency=false\n\
         window-handles=''\n\
         \n\
         [org/onboard/auto-show]\n\
         enabled=false\n\
         hide-on-key-press=false\n\
         \n\
         [org/onboard/keyboard]\n\
         input-event-source='GTK'\n\
         touch-feedback-enabled=false\n\
         long-press-delay=1.2\n\
         default-key-action='delayed-stroke'\n\
         key-synth='XTest'\n\
         \n\
         [org/onboard/typing-assistance]\n\
         auto-capitalization=false\n\
         \n\
         [org/onboard/typing-assistance/word-suggestions]\n\
         enabled=false\n\
         \n\
         [org/gnome/desktop/interface]\n\
         toolkit-accessibility=true\n",
        theme.display().to_string().replace('\'', "")
    )
}

/// Reads the client origin from `xwininfo -id` output. `xdotool getwindowgeometry`
/// adds the window frame offset twice under reparenting window managers.
pub fn parse_origin(info: &str) -> Option<(i32, i32)> {
    let value = |key: &str| {
        info.lines()
            .find_map(|line| line.trim().strip_prefix(key))
            .and_then(|value| value.trim().parse().ok())
    };
    Some((
        value("Absolute upper-left X:")?,
        value("Absolute upper-left Y:")?,
    ))
}

pub fn theme_source() -> PathBuf {
    if let Some(dir) = std::env::var_os("MOBILE_OS_KEYBOARD_THEME_DIR") {
        return PathBuf::from(dir);
    }
    let installed = PathBuf::from("/usr/local/lib/mobile-os-shell/runtime/keyboard");
    if installed.join(format!("{THEME_NAME}.theme")).is_file() {
        installed
    } else {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("os/keyboard")
    }
}

#[cfg(target_os = "linux")]
mod host {
    use super::*;
    use makepad_widgets::makepad_platform::thread::SignalToUI;
    use std::process::{Child, Command, Stdio};
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::time::{Duration, Instant};

    /// Onboard takes well over a minute to start under ARM64 emulation.
    const STARTUP_TIMEOUT: Duration = Duration::from_secs(300);

    enum Status {
        Ready,
        Hidden,
        Failed(String),
    }

    #[derive(Default)]
    pub struct Onboard {
        child: Option<Child>,
        ready: bool,
        status: Option<Receiver<Status>>,
        placements: Option<Sender<Option<Bounds>>>,
        placed: Option<Option<Bounds>>,
        hidden: bool,
    }

    impl Onboard {
        /// Starts the keyboard unless it runs already.
        pub fn start(&mut self) -> Result<(), String> {
            if self.child.is_some() {
                return Ok(());
            }
            self.hidden = false;
            if std::env::var_os("DISPLAY").is_none() {
                return Err("Onboard needs an X11 session".into());
            }
            // Everything here is written anew at each start. In memory it also fits when the
            // storage is full; with an empty settings file the keyboard would lie behind the shell.
            let profile = runtime_folder()?.join("mobile-os-keyboard");
            let source = theme_source();
            let themes = profile.join("data/onboard/themes");
            let layouts = profile.join("data/onboard/layouts");
            let settings = profile.join("config/glib-2.0/settings");
            for directory in [&themes, &layouts, &settings] {
                std::fs::create_dir_all(directory)
                    .map_err(|error| format!("Cannot create {}: {error}", directory.display()))?;
            }
            // Phone includes this row from the private profile, but resolves
            // its SVG relative to the system layout unless given an absolute path.
            let svg = layouts.join("Editing.svg");
            std::fs::write(&svg, include_str!("../os/keyboard/Editing.svg"))
                .map_err(|error| format!("Cannot install keyboard editing row: {error}"))?;
            let path = svg.canonicalize()
                .map_err(|error| format!("Cannot locate keyboard editing row: {error}"))?;
            let escaped = path.to_string_lossy().replace('&', "&amp;")
                .replace('<', "&lt;").replace('"', "&quot;");
            let row = include_str!("../os/keyboard/Editing.xml").replace("Editing.svg", &escaped);
            std::fs::write(layouts.join("word_suggestions.xml"), row)
                .map_err(|error| format!("Cannot configure keyboard editing row: {error}"))?;
            for extension in ["theme", "colors"] {
                let name = format!("{THEME_NAME}.{extension}");
                std::fs::copy(source.join(&name), themes.join(&name))
                    .map_err(|error| format!("Cannot install keyboard theme {name}: {error}"))?;
            }
            let theme = themes.join(format!("{THEME_NAME}.theme"));
            std::fs::write(settings.join("keyfile"), settings_keyfile(&theme))
                .map_err(|error| format!("Cannot write keyboard settings: {error}"))?;
            let log = std::fs::File::create(profile.join("onboard.log"))
                .map_err(|error| format!("Cannot create keyboard log: {error}"))?;
            // Onboard loses finger releases during fast typing without this.
            let launcher = profile.join("onboard-launcher.py");
            std::fs::write(&launcher, include_str!("../os/keyboard/onboard-launcher.py"))
                .map_err(|error| format!("Cannot install keyboard launcher: {error}"))?;
            let mut child = Command::new("/usr/bin/python3")
                .arg(&launcher)
                .args(["--allow-multiple-instances", "--layout", "Phone", "--theme"])
                .arg(&theme)
                .env("GSETTINGS_BACKEND", "keyfile")
                .env("XDG_CONFIG_HOME", profile.join("config"))
                .env("XDG_DATA_HOME", profile.join("data"))
                .env("GDK_BACKEND", "x11")
                .env_remove("WAYLAND_DISPLAY")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(log)
                .spawn()
                .map_err(|error| format!("Cannot start Onboard keyboard: {error}"))?;
            let pid = child.id().to_string();
            let (placements, requests) = mpsc::channel::<Option<Bounds>>();
            let (status, statuses) = mpsc::channel();
            let spawned = std::thread::Builder::new()
                .name("onboard-window".into())
                .spawn(move || {
                    let report = |message| {
                        let _ = status.send(message);
                        SignalToUI::set_ui_signal();
                    };
                    let window = match find_window(&pid, &requests) {
                        Ok(window) => window,
                        Err(error) => return report(Status::Failed(error)),
                    };
                    let service = match keyboard_service(&pid) {
                        Ok(service) => service,
                        Err(error) => return report(Status::Failed(error)),
                    };
                    let mut shell = None;
                    if let Err(error) = place_window(&window, &service, &mut shell, None) {
                        return report(Status::Failed(error));
                    }
                    report(Status::Ready);
                    let mut shown = false;
                    loop {
                        match requests.recv_timeout(Duration::from_millis(500)) {
                            Ok(mut bounds) => {
                                while let Ok(latest) = requests.try_recv() {
                                    bounds = latest;
                                }
                                if let Err(error) =
                                    place_window(&window, &service, &mut shell, bounds)
                                {
                                    return report(Status::Failed(error));
                                }
                                shown = bounds.is_some();
                            }
                            Err(mpsc::RecvTimeoutError::Timeout) => {
                                if shown {
                                    match run("xwininfo", &["-id", &window]) {
                                        Ok(info) if !window_is_viewable(&info) => {
                                            shown = false;
                                            report(Status::Hidden);
                                        }
                                        Ok(_) => {}
                                        Err(error) => return report(Status::Failed(error)),
                                    }
                                }
                            }
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        }
                    }
                });
            if let Err(error) = spawned {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("Cannot watch Onboard keyboard: {error}"));
            }
            self.child = Some(child);
            self.status = Some(statuses);
            self.placements = Some(placements);
            Ok(())
        }

        pub fn ready(&self) -> bool {
            self.ready
        }

        pub fn take_hidden(&mut self) -> bool {
            std::mem::take(&mut self.hidden)
        }

        /// Returns `Some(message)` when Onboard stops; the shell hides its reserved panel.
        pub fn poll(&mut self) -> Option<String> {
            if let Some(statuses) = &self.status {
                match statuses.try_recv() {
                    Ok(Status::Ready) => self.ready = true,
                    Ok(Status::Hidden) => {
                        self.hidden = true;
                        self.placed = Some(None);
                    }
                    Ok(Status::Failed(error)) => return Some(self.stop(error)),
                    Err(mpsc::TryRecvError::Empty) => {}
                    Err(mpsc::TryRecvError::Disconnected) => {
                        return Some(self.stop("Onboard keyboard worker stopped".into()));
                    }
                }
            }
            if let Some(child) = &mut self.child {
                if let Ok(Some(status)) = child.try_wait() {
                    return Some(self.stop(format!("Onboard keyboard exited ({status})")));
                }
            }
            None
        }

        /// Shows Onboard at `bounds` (physical pixels inside the shell window) or hides it.
        pub fn place(&mut self, bounds: Option<Bounds>) {
            let bounds = bounds.filter(|bounds| bounds.2 > 0 && bounds.3 > 0);
            if !self.ready || self.placed == Some(bounds) {
                return;
            }
            if let Some(placements) = &self.placements {
                if placements.send(bounds).is_ok() {
                    self.placed = Some(bounds);
                }
            }
        }

        fn stop(&mut self, reason: String) -> String {
            if let Some(mut child) = self.child.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
            self.ready = false;
            self.status = None;
            self.placements = None;
            self.placed = None;
            reason
        }
    }

    impl Drop for Onboard {
        fn drop(&mut self) {
            self.stop(String::new());
        }
    }

    fn xdotool(args: &[&str]) -> Result<String, String> {
        run("xdotool", args)
    }

    fn run(program: &str, args: &[&str]) -> Result<String, String> {
        let output = Command::new(program)
            .args(args)
            .output()
            .map_err(|error| format!("Cannot run {program}: {error}"))?;
        if output.status.success() {
            Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
        } else {
            Err(format!(
                "Onboard placement failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ))
        }
    }

    /// Waits for Onboard's keyboard window. xdotool matches names without case,
    /// and the helper windows are named "onboard", so compare exactly here.
    /// `requests` is closed when Onboard has ended.
    pub(super) fn find_window(
        pid: &str,
        requests: &Receiver<Option<Bounds>>,
    ) -> Result<String, String> {
        let deadline = Instant::now() + STARTUP_TIMEOUT;
        loop {
            if let Ok(found) = xdotool(&["search", "--pid", pid]) {
                for window in found.split_whitespace() {
                    if xdotool(&["getwindowname", window]).is_ok_and(|name| name == "Onboard") {
                        return Ok(window.to_string());
                    }
                }
            }
            if Instant::now() >= deadline {
                return Err("Onboard keyboard window did not appear".into());
            }
            let ended = requests.recv_timeout(Duration::from_millis(500));
            if ended == Err(mpsc::RecvTimeoutError::Disconnected) {
                return Err("Onboard keyboard has ended".into());
            }
        }
    }

    fn place_window(
        window: &str,
        service: &str,
        shell: &mut Option<String>,
        bounds: Option<Bounds>,
    ) -> Result<(), String> {
        if bounds.is_none() {
            run(
                "gdbus",
                &[
                    "call", "--session", "--dest", service,
                    "--object-path", "/org/onboard/Onboard/Keyboard",
                    "--method", "org.onboard.Onboard.Keyboard.Hide",
                ],
            )?;
            return Ok(());
        }
        let (x, y, width, height) = bounds.unwrap();
        if shell.is_none() {
            let found = xdotool(&["search", "--onlyvisible", "--class", "^mobile-os-shell$"])?;
            let shells: Vec<_> = found.split_whitespace().collect();
            if shells.len() != 1 {
                return Err("Onboard placement needs exactly one visible Mobile OS window".into());
            }
            *shell = Some(shells[0].to_string());
        }
        let info = run("xwininfo", &["-id", shell.as_deref().unwrap()])?;
        let (origin_x, origin_y) =
            parse_origin(&info).ok_or("Cannot read the Mobile OS window position")?;
        let (x, y, width, height) = (
            (origin_x + x).to_string(),
            (origin_y + y).to_string(),
            width.to_string(),
            height.to_string(),
        );
        xdotool(&["windowsize", window, &width, &height,
            "windowmove", window, &x, &y])?;
        run(
            "gdbus",
            &[
                "call",
                "--session",
                "--dest",
                service,
                "--object-path",
                "/org/onboard/Onboard/Keyboard",
                "--method",
                "org.onboard.Onboard.Keyboard.Show",
            ],
        )?;
        let deadline = Instant::now() + Duration::from_secs(15);
        while !window_is_viewable(&run("xwininfo", &["-id", window])?) {
            if Instant::now() >= deadline {
                return Err("Onboard did not show its keyboard window".into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        xdotool(&[
            "windowsize",
            window,
            &width,
            &height,
            "windowmove",
            window,
            &x,
            &y,
            "windowraise",
            window,
        ])
        .map(|_| ())
    }

    fn keyboard_service(pid: &str) -> Result<String, String> {
        let service = run(
            "python3",
            &[
                "-c",
                r#"import dbus, sys, time
bus = dbus.SessionBus()
registry = dbus.Interface(bus.get_object("org.freedesktop.DBus", "/org/freedesktop/DBus"), "org.freedesktop.DBus")
pid = int(sys.argv[1])
deadline = time.monotonic() + 15
while True:
    names = [name for name in bus.list_names() if name.startswith(":")]
    # Other GTK connections can belong to the same PID but never answer
    # introspection requests. Try the registered keyboard service first.
    try:
        owner = bus.get_name_owner("org.onboard.Onboard")
        names.sort(key=lambda name: name != owner)
    except dbus.exceptions.DBusException as error:
        if error.get_dbus_name() != "org.freedesktop.DBus.Error.NameHasNoOwner":
            raise
    for name in names:
        try:
            if registry.GetConnectionUnixProcessID(name) != pid:
                continue
            properties = dbus.Interface(bus.get_object(name, "/org/onboard/Onboard/Keyboard",
                                                       introspect=False),
                                        "org.freedesktop.DBus.Properties")
            properties.Get("org.onboard.Onboard.Keyboard", "Visible", timeout=1)
        except dbus.exceptions.DBusException as error:
            if error.get_dbus_name() in (
                "org.freedesktop.DBus.Error.NameHasNoOwner",
                "org.freedesktop.DBus.Error.ServiceUnknown",
                "org.freedesktop.DBus.Error.UnknownObject",
                "org.freedesktop.DBus.Error.UnknownInterface",
                "org.freedesktop.DBus.Error.UnknownMethod",
                "org.freedesktop.DBus.Error.NoReply",
            ):
                continue
            raise
        print(name)
        sys.exit(0)
    if time.monotonic() >= deadline:
        raise RuntimeError("Onboard did not export its keyboard D-Bus service.")
    time.sleep(0.1)
"#,
                pid,
            ],
        )?;
        if !service.starts_with(':') {
            return Err("Onboard returned an invalid D-Bus service name".into());
        }
        Ok(service)
    }
}

#[cfg(target_os = "linux")]
pub use host::Onboard;

/// Non-Linux builds do not offer an on-screen keyboard.
#[cfg(not(target_os = "linux"))]
#[derive(Default)]
pub struct Onboard;

#[cfg(not(target_os = "linux"))]
impl Onboard {
    pub fn ready(&self) -> bool {
        false
    }
    pub fn poll(&mut self) -> Option<String> {
        None
    }
    pub fn take_hidden(&mut self) -> bool {
        false
    }
    pub fn place(&mut self, _bounds: Option<Bounds>) {}
}

pub fn window_is_viewable(info: &str) -> bool {
    info.lines()
        .any(|line| line.trim() == "Map State: IsViewable")
}

#[cfg(test)]
mod onboard_tests {
    use super::*;

    #[test]
    fn settings_select_isolated_phone_layout_and_gboard_theme() {
        let keyfile = settings_keyfile(Path::new("/data/keyboard/Gboard.theme"));
        assert!(keyfile.contains("layout='Phone'"));
        assert!(keyfile.contains("theme='/data/keyboard/Gboard.theme'"));
        assert!(keyfile.contains("[org/onboard/auto-show]\nenabled=false\nhide-on-key-press=false"));
        assert!(keyfile.contains("start-minimized=true"));
        assert!(keyfile.contains("show-status-icon=false"));
        // Onboard's XInput event filter segfaults on the first touch.
        assert!(keyfile.contains("input-event-source='GTK'"));
        // Stays above the shell, which raises itself on every tap.
        assert!(keyfile.contains("[org/onboard/window]\nforce-to-top=true"));
        assert!(keyfile.contains("window-handles=''"));
        assert!(keyfile.contains("touch-feedback-enabled=false"));
        assert!(keyfile.contains("[org/gnome/desktop/interface]\ntoolkit-accessibility=true"));
    }

    #[test]
    fn theme_path_quotes_cannot_break_keyfile() {
        let keyfile = settings_keyfile(Path::new("/data/it's/Gboard.theme"));
        assert!(keyfile.contains("theme='/data/its/Gboard.theme'"));
    }

    #[test]
    fn shell_origin_comes_from_xwininfo() {
        let info = "xwininfo: Window id: 0x1c00002 \"Mobile OS\"\n\n  Absolute upper-left X:  0\n  Absolute upper-left Y:  24\n  Relative upper-left X:  0\n  Relative upper-left Y:  24\n  Width: 448\n";
        assert_eq!(parse_origin(info), Some((0, 24)));
        let negative = "  Absolute upper-left X:  -5\n  Absolute upper-left Y:  7\n";
        assert_eq!(parse_origin(negative), Some((-5, 7)));
        assert_eq!(parse_origin("  Absolute upper-left X:  1\n"), None);
        assert_eq!(
            parse_origin("  Absolute upper-left X:  a\n  Absolute upper-left Y:  2\n"),
            None
        );
    }

    #[test]
    fn bundled_theme_files_exist() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("os/keyboard");
        for name in ["Gboard.theme", "Gboard.colors"] {
            let text = std::fs::read_to_string(dir.join(name)).unwrap();
            assert!(text.contains("name=\"Gboard\""), "{name}");
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn nothing_waits_for_the_window_of_a_keyboard_that_has_ended() {
        let (placements, requests) = std::sync::mpsc::channel();
        drop(placements);
        assert_eq!(host::find_window("0", &requests), Err("Onboard keyboard has ended".into()));
    }
}

#[derive(Default)]
pub struct InputState {
    pub visible: bool,
    pub target: String,
    dismissed: String,
    manual: bool,
}

impl InputState {
    pub fn select(&mut self, target: String) {
        self.dismissed.clear();
        self.target = target;
        self.visible = !self.target.is_empty();
    }

    pub fn follow(&mut self, target: String) {
        if self.manual {
            self.target = target;
            return;
        }
        if target != self.target {
            self.dismissed.clear();
            self.target = target;
            self.visible = !self.target.is_empty();
        }
        if !self.target.is_empty() && self.dismissed != self.target {
            self.visible = true;
        }
    }

    pub fn hide(&mut self) {
        self.manual = false;
        self.dismissed = self.target.clone();
        self.visible = false;
    }

    pub fn toggle(&mut self) {
        if self.visible {
            self.hide();
        } else {
            self.dismissed.clear();
            self.manual = true;
            self.visible = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn focus_shows_keyboard_and_blur_hides_it() {
        let mut keyboard = InputState::default();
        keyboard.follow("name".into());
        assert!(keyboard.visible);
        keyboard.follow(String::new());
        assert!(!keyboard.visible);
    }
    #[test]
    fn dismissal_persists_until_focus_changes() {
        let mut keyboard = InputState::default();
        keyboard.follow("name".into());
        keyboard.hide();
        keyboard.follow("name".into());
        assert!(!keyboard.visible);
        keyboard.follow("password".into());
        assert!(keyboard.visible);
    }
    #[test]
    fn selecting_the_same_field_reopens_a_dismissed_keyboard() {
        let mut keyboard = InputState::default();
        keyboard.select("name".into());
        keyboard.hide();
        keyboard.follow("name".into());
        assert!(!keyboard.visible);
        keyboard.select("name".into());
        assert!(keyboard.visible);
    }
    #[test]
    fn externally_hidden_window_is_distinguished_from_a_visible_window() {
        assert!(window_is_viewable("  Map State: IsViewable\n"));
        assert!(!window_is_viewable("  Map State: IsUnMapped\n"));
        assert!(!window_is_viewable("  Map State: IsUnviewable\n"));
    }
    #[test]
    fn manual_toggle_works_without_accessibility() {
        let mut keyboard = InputState::default();
        keyboard.toggle();
        keyboard.follow(String::new());
        assert!(keyboard.visible);
        keyboard.follow("field".into());
        keyboard.follow(String::new());
        assert!(keyboard.visible);
        keyboard.toggle();
        assert!(!keyboard.visible);
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct NativeInputFocus {
    pub serial: u64,
    pub editable: bool,
}

impl NativeInputFocus {
    pub fn parse(state: &str) -> Result<Self, String> {
        let fields: Vec<_> = state.split_whitespace().collect();
        if fields.len() != 3 {
            return Err("Invalid native keyboard focus state".into());
        }
        let serial = fields[0]
            .parse()
            .map_err(|_| "Invalid native focus serial")?;
        let editable = match fields[1] {
            "0" => false,
            "1" => true,
            _ => return Err("Invalid native editable state".into()),
        };
        let window: u64 = fields[2]
            .parse()
            .map_err(|_| "Invalid native input window")?;
        if window <= 1 {
            return Err("Invalid native input window".into());
        }
        Ok(Self { serial, editable })
    }
}

#[cfg(test)]
mod focus_tests {
    use super::*;
    #[test]
    fn focus_ipc_has_only_serial_editability_and_window() {
        assert_eq!(
            NativeInputFocus::parse("4 1 39845924").unwrap(),
            NativeInputFocus { serial: 4, editable: true }
        );
        assert!(!NativeInputFocus::parse("5 0 39845924").unwrap().editable);
    }
    #[test]
    fn invalid_native_focus_is_explicitly_rejected() {
        for state in [
            "",
            "4 1",
            "4 2 123",
            "4 1 0",
            "4 1 1",
            "4 1 -3",
            "x 1 123",
            "4 1 123 extra",
        ] {
            assert!(NativeInputFocus::parse(state).is_err(), "{state}");
        }
    }
}
