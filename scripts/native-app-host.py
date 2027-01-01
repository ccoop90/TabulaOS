#!/usr/bin/env python3
"""Run full apps edge-to-edge within the Mobile OS client area."""
import argparse
import ctypes as C
import importlib.util
import itertools
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import traceback
import gi
gi.require_version('Atspi', '2.0')
gi.require_version('Gtk', '3.0')
from gi.repository import Atspi, GLib, Gio, Gtk

spec = importlib.util.spec_from_file_location(
    "native_app_open", Path(__file__).with_name("native-app-open.py")
)
app_open = importlib.util.module_from_spec(spec)
spec.loader.exec_module(app_open)

APP_NAMES = {
    "office": "LibreOffice",
    "pdf": "Document Reader",
    "text": "Text Editor",
    "media": "VLC",
    "archive": "Archive Manager",
}

# Home-screen apps fulfilled by open-source clients; they launch without a file.
CLIENT_APPS = {
    "files": "Thunar",
    "maps": "GNOME Maps",
    "notes": "Gnote",
    "calculator": "GNOME Calculator",
    "remus": "Remus",
    "calendar": "GNOME Calendar",
    "clock": "GNOME Clocks",
    "weather": "GNOME Weather",
    "settings": "GNOME Settings",
    "bluetooth-settings": "Bluetooth pairing",
    "online-accounts": "Online accounts",
}

def client_command_for(kind):
    if kind in ("calendar", "clock", "weather", "settings"):
        return [{
            "calendar": "gnome-calendar",
            "clock": "gnome-clocks",
            "weather": "gnome-weather",
            "settings": "gnome-control-center",
        }[kind]]
    if kind == "bluetooth-settings":
        return ["blueman-manager"]
    if kind == "online-accounts":
        return ["gnome-control-center", "online-accounts"]
    if kind == "files":
        return ["thunar", str(Path.home())]
    if kind == "maps":
        return ["gnome-maps"]
    if kind == "notes":
        return ["gnote"]
    if kind == "calculator":
        return ["gnome-calculator"]
    if kind == "remus":
        return ["tabula-remus"]
    raise ValueError("Unsupported client application: " + kind)

def display_name(kind):
    return APP_NAMES.get(kind) or CLIENT_APPS[kind]

def client_environment(environment, kind):
    result = environment.copy()
    if kind == "office":
        result["SAL_USE_VCLPLUGIN"] = "gtk3"
    return result

def configure_gtk_theme(environment, roots):
    variants = {"Adwaita": "Tabula", "Adwaita:dark": "Tabula:dark"}
    selected = variants.get(environment.get("GTK_THEME"))
    if selected is None:
        return
    for root in roots:
        theme = root / "themes" / "Tabula"
        if all((theme / version / filename).is_file()
               for version in ("gtk-3.0", "gtk-4.0")
               for filename in ("gtk.css", "gtk-dark.css")):
            data_dirs = environment.get("XDG_DATA_DIRS") or "/usr/local/share:/usr/share"
            environment["XDG_DATA_DIRS"] = f"{root}:{data_dirs}"
            environment["GTK_THEME"] = selected
            return
    print("Mobile OS theme assets are missing; using Adwaita.", file=sys.stderr, flush=True)

def last_words(output):
    """The end of what the apps printed, where the reason for a failure is."""
    # The apps write at the position that they share with this file, so it must not move.
    descriptor = output.fileno()
    start = max(0, os.fstat(descriptor).st_size - 2048)
    return os.pread(descriptor, 2048, start).decode("utf-8", errors="replace")

def report_handoff_exit(process, name, output, checked, notify):
    result = process.poll()
    if result is None or process.pid in checked:
        return
    checked.add(process.pid)
    if result:
        notify(f"{name} handoff failed ({result}): {last_words(output)}")

APP_WINDOW_TIMEOUT = 180

def app_output(kind):
    # A stuck app never reports its messages, so devices can keep them in files.
    directory = os.environ.get("MOBILE_OS_APP_LOG_DIR")
    if not directory:
        return tempfile.TemporaryFile(mode="w+b")
    path = Path(directory) / f"{kind}.log"
    path.unlink(missing_ok=True)
    return open(path, "a+b")

def expire_handoffs(pending, now, notify):
    for pid, (deadline, name, _) in list(pending.items()):
        if now >= deadline:
            del pending[pid]
            notify(f"{name} did not create a window within {APP_WINDOW_TIMEOUT} seconds.")

def handed_on(process, launchers, names):
    """Whether a program that has ended left its task to its app in another host.

    An app that is already running takes over what a second start of it was asked to do.
    """
    return process.poll() == 0 and not any(
        names[other.pid] == names[process.pid] and session_processes(other.pid)
        for other in launchers if other is not process)

class StateFile:
    """A file for the shell. One that could not be written, as the storage was full, is still due."""

    def __init__(self, path):
        self.path = path
        self.wanted = self.written = None
        self.failed = False

    def publish(self, text=None):
        if text is not None:
            self.wanted = text
        if self.wanted == self.written:
            return
        temporary = self.path.with_name(self.path.name + ".tmp")
        try:
            temporary.write_text(self.wanted)
            temporary.replace(self.path)
        except OSError as error:
            if not self.failed:
                print(f"Mobile OS app host: cannot write {self.path.name}: {error}",
                      file=sys.stderr, flush=True)
            self.failed = True
            return
        self.written, self.failed = self.wanted, False

    def remove(self):
        self.path.unlink(missing_ok=True)
        self.path.with_name(self.path.name + ".tmp").unlink(missing_ok=True)

def editable_contains_point(editor, x, y):
    component = editor.get_component_iface()
    if component is None:
        raise RuntimeError("Focused text field does not expose accessibility bounds.")
    rect = component.get_extents(Atspi.CoordType.SCREEN)
    return rect.width > 0 and rect.height > 0 and (
        rect.x <= x < rect.x + rect.width and rect.y <= y < rect.y + rect.height)


def editor_still_at(editor, x, y):
    # The remembered field can disappear with its page or dialog.
    try:
        return editor is not None and editable_contains_point(editor, x, y)
    except (GLib.Error, RuntimeError):
        return False


def editable_at_point(node, x, y):
    for _ in range(64):
        if node.get_state_set().contains(Atspi.StateType.EDITABLE):
            return node if editable_contains_point(node, x, y) else None
        component = node.get_component_iface()
        if component is None:
            return None
        child = component.get_accessible_at_point(x, y, Atspi.CoordType.SCREEN)
        if child is None or child == node:
            return None
        node = child
    raise RuntimeError("Native editor accessibility path exceeds 64 levels.")


def waiting_text(app, from_bottom):
    """The long text of a GTK 4 app that has the cursor, if a tap so far above the bottom can be on it.

    GTK 4 does not say where a field is, nor that one has the cursor from the beginning.
    """
    nodes = [app]
    for node in itertools.islice(nodes, 400):
        states = node.get_state_set()
        if all(states.contains(state) for state in (
                Atspi.StateType.EDITABLE, Atspi.StateType.FOCUSED, Atspi.StateType.MULTI_LINE)):
            # Such a text fills its window up to the buttons at the top.
            height = node.get_component_iface().get_extents(Atspi.CoordType.SCREEN).height
            return node if from_bottom <= height else None
        nodes += [node.get_child_at_index(index) for index in range(min(node.get_child_count(), 64))]
    return None


# An app gives its field this description if messages are written there that nobody may remember.
PRIVATE = "private message"


def field_kind(editor):
    """What the keyboard should know: whether prose, a word or a password is written, and if it begins."""
    try:
        if editor.get_role() == Atspi.Role.PASSWORD_TEXT:
            return "password", False
        if editor.get_description() == PRIVATE:
            kind = "private"
        else:
            kind = "text" if editor.get_state_set().contains(Atspi.StateType.MULTI_LINE) else "search"
        text = editor.get_text_iface()
        return kind, text is not None and text.get_character_count() == 0
    except (AttributeError, GLib.Error):
        # A field without a voice gets its letters unchanged.
        return "password", False


def reveal_editor(editor, bottom, previous_overflow):
    component = editor.get_component_iface()
    if component is None:
        raise RuntimeError("Focused text field does not expose accessibility bounds.")
    rect = component.get_extents(Atspi.CoordType.SCREEN)
    if rect.y != -(2 ** 31):
        overflow = rect.y + rect.height - bottom
        if overflow <= 0:
            return
    else:
        overflow = previous_overflow
    if component.scroll_to(Atspi.ScrollType.ANYWHERE):
        return
    node = editor
    for _ in range(64):
        node = node.get_parent()
        if node is None or node.get_role() in (Atspi.Role.FRAME, Atspi.Role.DIALOG):
            break
        if node.get_role() != Atspi.Role.SCROLL_PANE:
            continue
        for index in range(min(node.get_child_count(), 64)):
            bar = node.get_child_at_index(index)
            if (bar.get_role() != Atspi.Role.SCROLL_BAR or
                    not bar.get_state_set().contains(Atspi.StateType.VERTICAL)):
                continue
            value = bar.get_value_iface()
            if value is None:
                continue
            current = Atspi.Value.get_current_value(value)
            target = min(Atspi.Value.get_maximum_value(value), current + overflow)
            if target > current and Atspi.Value.set_current_value(value, target):
                return
    raise RuntimeError("The app cannot scroll its focused text field into view.")

def dispatch_accessibility(context):
    # GTK can keep an idle source pending; containment must not starve.
    for _ in range(16):
        if not context.pending():
            break
        context.iteration(False)

class AppHandoff:
    def __init__(self, path=None):
        self.default_path = app_open.socket_path()
        self.path = path or self.default_path
        self.server = app_open.listen(self.path)

    def activate(self):
        if self.path == self.default_path:
            return
        if self.default_path.exists() and not self.default_path.is_symlink():
            raise RuntimeError("Another legacy app host owns the shared handoff socket.")
        temporary = self.default_path.with_name(f"{self.default_path.name}.{os.getpid()}.tmp")
        temporary.symlink_to(self.path)
        try:
            temporary.replace(self.default_path)
        finally:
            if temporary.is_symlink():
                temporary.unlink()

    def poll(self, launch):
        def accept(request):
            if "service" in request:
                if not isinstance(request["service"], str):
                    raise ValueError("App handoff service must be text.")
                validated = app_open.request_for_service(request["service"])
            elif "uri" in request:
                if not isinstance(request["uri"], str):
                    raise ValueError("App handoff URI must be text.")
                validated = app_open.request_for(request["uri"])
            elif "file" in request:
                if not isinstance(request["file"], str):
                    raise ValueError("App handoff file must be text.")
                validated = app_open.request_for(Path(request["file"]).as_uri())
            elif isinstance(request.get("kind"), str) and request["kind"] in CLIENT_APPS:
                # The shell wants to see this app, which a link has started here.
                validated = {"kind": request["kind"]}
            else:
                raise ValueError("Missing app handoff URI.")
            app = app_open.SHELL_APPS.get(validated["kind"])
            if app:
                raise ValueError(f"Tabula {app.capitalize()} opens this itself.")
            if request != validated:
                raise ValueError("App handoff type does not match its URI.")
            launch(validated)
        app_open.answer(self.server, accept)

    def close(self):
        self.server.close()
        if self.default_path.is_symlink() and self.default_path.readlink() == self.path:
            self.default_path.unlink()
        self.path.unlink()

def required_executables(command):
    return [command[0], "wmctrl", "xdotool"]

def command_for(kind, path, profile):
    if kind == "office":
        return ["libreoffice", "-env:UserInstallation=" + profile.as_uri(), "--norestore", "--nodefault", str(path)]
    if kind == "pdf":
        return ["evince", str(path)]
    if kind == "text":
        return ["mousepad", "--disable-server", "--opening-mode=window", str(path)]
    if kind == "media":
        return ["vlc", "--no-one-instance", "--no-video-title-show", "--no-qt-video-autoresize", "--no-qt-privacy-ask", "--no-metadata-network-access", str(path)]
    if kind == "archive":
        return ["xarchiver", str(path)]
    raise ValueError("Unsupported native application: " + kind)


def handoff_command_for(request, profile):
    kind = request["kind"]
    if len(request) == 1:
        return client_command_for(kind)
    if kind == "files":
        return ["thunar", request["file"]]
    if "service" in request:
        # Activated by the session bus; the client then receives the caller's action.
        return [client_command_for(kind)[0], "--gapplication-service"]
    if kind in CLIENT_APPS:
        command = client_command_for(kind)
        command.append(request["uri"])
        return command
    profile = profile / kind
    profile.mkdir(parents=True, exist_ok=True)
    return command_for(kind, Path(request["file"]), profile)


def window_list(x):
    """The windows that the window manager looks after, each with its process or 0."""
    return [(f"0x{window:08x}", next(iter(x.numbers(window, b"_NET_WM_PID")), 0))
            for window in x.numbers(x.root, b"_NET_CLIENT_LIST")]

def belongs_to(pid, ancestor):
    visited = set()
    while pid > 1 and pid not in visited:
        if pid == ancestor:
            return True
        visited.add(pid)
        try:
            status = Path(f"/proc/{pid}/status").read_text()
        except OSError:
            return False
        pid = next((int(line.split()[1]) for line in status.splitlines() if line.startswith("PPid:")), 0)
    return False

def owns_process(pid, launcher):
    if belongs_to(pid, launcher):
        return True
    try:
        return os.getsid(pid) == launcher
    except OSError:
        return False

def session_processes(launcher):
    processes = []
    for entry in Path("/proc").iterdir():
        if entry.name.isdigit():
            pid = int(entry.name)
            try:
                if os.getsid(pid) == launcher:
                    processes.append(pid)
            except OSError:
                pass
    return processes

def become_subreaper():
    libc = C.CDLL(None, use_errno=True)
    if libc.prctl(36, 1, 0, 0, 0) != 0:
        raise OSError(C.get_errno(), "Cannot track orphaned reader processes")

PR_CAP_AMBIENT = 47
PR_CAP_AMBIENT_CLEAR_ALL = 4

def clear_ambient_capabilities(libc=None):
    # Login sessions grant ambient CAP_WAKE_ALARM; bubblewrap (WebKit's sandbox) refuses to start with it.
    if libc is None:
        try:
            cap_ambient = next(
                int(line.split()[1], 16)
                for line in Path("/proc/self/status").read_text().splitlines()
                if line.startswith("CapAmb:")
            )
        except (OSError, StopIteration, ValueError) as error:
            raise OSError("Cannot inspect ambient capabilities") from error
        if cap_ambient == 0:
            return
    libc = libc or C.CDLL(None, use_errno=True)
    if libc.prctl(PR_CAP_AMBIENT, PR_CAP_AMBIENT_CLEAR_ALL, 0, 0, 0) != 0:
        raise OSError(C.get_errno(), "Cannot drop inherited session capabilities")

def reap_session(launcher):
    while True:
        try:
            pid, _status = os.waitpid(-launcher, os.WNOHANG)
        except ChildProcessError:
            return
        if pid == 0:
            return

class ClientData(C.Union):
    _fields_ = [("l", C.c_long * 5), ("b", C.c_char * 20)]

class ClientMessage(C.Structure):
    _fields_ = [("type", C.c_int), ("serial", C.c_ulong), ("send_event", C.c_int),
        ("display", C.c_void_p), ("window", C.c_ulong), ("message_type", C.c_ulong),
        ("format", C.c_int), ("data", ClientData)]

class EventCookie(C.Structure):
    _fields_ = [("type", C.c_int), ("serial", C.c_ulong), ("send_event", C.c_int),
        ("display", C.c_void_p), ("extension", C.c_int), ("evtype", C.c_int),
        ("cookie", C.c_uint), ("data", C.c_void_p)]

class RawPointerEvent(C.Structure):
    _fields_ = [("type", C.c_int), ("serial", C.c_ulong), ("send_event", C.c_int),
        ("display", C.c_void_p), ("extension", C.c_int), ("evtype", C.c_int),
        ("time", C.c_ulong), ("deviceid", C.c_int), ("sourceid", C.c_int),
        ("detail", C.c_int), ("flags", C.c_int), ("valuators_len", C.c_int),
        ("valuators_mask", C.POINTER(C.c_ubyte)), ("valuators", C.POINTER(C.c_double))]

class InputDeviceInfo(C.Structure):
    _fields_ = [("deviceid", C.c_int), ("name", C.c_char_p), ("use", C.c_int),
        ("attachment", C.c_int), ("enabled", C.c_int), ("num_classes", C.c_int),
        ("classes", C.POINTER(C.POINTER(C.c_int)))]

class ValuatorClass(C.Structure):
    _fields_ = [("type", C.c_int), ("sourceid", C.c_int), ("number", C.c_int),
        ("label", C.c_ulong), ("min", C.c_double), ("max", C.c_double)]

class InputEventMask(C.Structure):
    _fields_ = [("deviceid", C.c_int), ("mask_len", C.c_int),
        ("mask", C.POINTER(C.c_ubyte))]

class XEvent(C.Union):
    _fields_ = [("client", ClientMessage), ("cookie", EventCookie),
        ("padding", C.c_long * 24)]

class XError(C.Structure):
    _fields_ = [("type", C.c_int), ("display", C.c_void_p), ("resource", C.c_ulong),
        ("serial", C.c_ulong), ("error_code", C.c_ubyte),
        ("request_code", C.c_ubyte), ("minor_code", C.c_ubyte)]

class XWindowAttributes(C.Structure):
    _fields_ = [("x", C.c_int), ("y", C.c_int), ("width", C.c_int), ("height", C.c_int),
        ("border_width", C.c_int), ("depth", C.c_int), ("visual", C.c_void_p),
        ("root", C.c_ulong), ("c_class", C.c_int), ("bit_gravity", C.c_int),
        ("win_gravity", C.c_int), ("backing_store", C.c_int), ("backing_planes", C.c_ulong),
        ("backing_pixel", C.c_ulong), ("save_under", C.c_int), ("colormap", C.c_ulong),
        ("map_installed", C.c_int), ("map_state", C.c_int), ("all_event_masks", C.c_long),
        ("your_event_mask", C.c_long), ("do_not_propagate_mask", C.c_long),
        ("override_redirect", C.c_int), ("screen", C.c_void_p)]

RAW_BUTTON_RELEASE, RAW_TOUCH_BEGIN, RAW_TOUCH_END = 16, 22, 24
# A finger that travels further than this (in layout pixels) scrolls; it does not select a field.
TAP_TRAVEL = 16

# Resident apps (e.g. GNOME Clocks) hide their last window instead of exiting.
WINDOWLESS_TERM_AFTER = 5.0
WINDOWLESS_KILL_AFTER = 10.0

def windowless_action(since, now):
    if since is None or now - since < WINDOWLESS_TERM_AFTER:
        return None
    return "kill" if now - since >= WINDOWLESS_KILL_AFTER else "term"

def unclaimed_too_long(waiting, windows, now):
    """Returns the windows that no app has claimed for a second, each of them once.

    Every window opens behind Home, where an app's is out of sight until it fills
    the screen. One from another program, such as a password prompt, would stay there.
    """
    for window in set(waiting) - set(windows):
        del waiting[window]
    overdue = [window for window in windows
               if (since := waiting.setdefault(window, now)) is not None and now - since >= 1]
    waiting.update(dict.fromkeys(overdue))
    return overdue

def set_container_backgrounded(x, container, hidden, previous, children, suspended):
    if hidden != previous:
        if hidden:
            # Home may already have unmapped the parent while this host was busy.
            suspended[:] = [wid for wid in children if x.mapped(wid, include_unviewable=True)]
            for wid in suspended:
                x.call("XUnmapWindow", wid)
            x.call("XUnmapWindow", container)
        elif children:
            x.call("XMapWindow", container)
            # GTK needs its own map notification to restart painting after resume.
            for wid in suspended:
                if x.exists(wid):
                    x.call("XMapWindow", wid)
            suspended.clear()
        x.call("XFlush")
    return hidden


def navigation_activity(navigation, window_sessions, launcher_names):
    title = launcher_names[window_sessions[navigation[-1]]]
    previous = (launcher_names[window_sessions[navigation[-2]]]
                if len(navigation) > 1 else "Home")
    return f"{title}\nBack to {previous}"


def resume_client(navigation, window_sessions, launcher_names, name):
    window = next((window for window in reversed(navigation)
                   if launcher_names[window_sessions[window]] == name), None)
    if window is not None:
        navigation.remove(window)
        navigation.append(window)
        return True
    return False


def transient_owner(x, window, pid, window_sessions):
    try:
        if Path(f"/proc/{pid}").stat().st_uid != os.getuid():
            return None
    except FileNotFoundError:
        return None
    parent = x.transient_for(int(window, 16))
    return next((owner for known, owner in window_sessions.items()
                 if int(known, 16) == parent), None)


class XConnection:
    def __init__(self):
        self.lib = C.CDLL("libX11.so.6")
        signatures = {
            "XOpenDisplay": ([C.c_char_p], C.c_void_p),
            "XCreateSimpleWindow": ([C.c_void_p, C.c_ulong, C.c_int, C.c_int,
                C.c_uint, C.c_uint, C.c_uint, C.c_ulong, C.c_ulong], C.c_ulong),
            "XStoreName": ([C.c_void_p, C.c_ulong, C.c_char_p], C.c_int),
            "XMoveResizeWindow": ([C.c_void_p, C.c_ulong, C.c_int, C.c_int, C.c_uint, C.c_uint], C.c_int),
            "XMapWindow": ([C.c_void_p, C.c_ulong], C.c_int),
            "XRaiseWindow": ([C.c_void_p, C.c_ulong], C.c_int),
            "XUnmapWindow": ([C.c_void_p, C.c_ulong], C.c_int),
            "XReparentWindow": ([C.c_void_p, C.c_ulong, C.c_ulong, C.c_int, C.c_int], C.c_int),
            "XFlush": ([C.c_void_p], C.c_int),
            "XSync": ([C.c_void_p, C.c_int], C.c_int),
            "XDestroyWindow": ([C.c_void_p, C.c_ulong], C.c_int),
            "XCloseDisplay": ([C.c_void_p], C.c_int),
            "XInternAtom": ([C.c_void_p, C.c_char_p, C.c_int], C.c_ulong),
            "XSendEvent": ([C.c_void_p, C.c_ulong, C.c_int, C.c_long, C.POINTER(XEvent)], C.c_int),
            "XGetGeometry": ([C.c_void_p, C.c_ulong, C.POINTER(C.c_ulong), C.POINTER(C.c_int),
                C.POINTER(C.c_int), C.POINTER(C.c_uint), C.POINTER(C.c_uint),
                C.POINTER(C.c_uint), C.POINTER(C.c_uint)], C.c_int),
            "XTranslateCoordinates": ([C.c_void_p, C.c_ulong, C.c_ulong, C.c_int, C.c_int,
                C.POINTER(C.c_int), C.POINTER(C.c_int), C.POINTER(C.c_ulong)], C.c_int),
            "XGetWindowAttributes": ([C.c_void_p, C.c_ulong, C.POINTER(XWindowAttributes)], C.c_int),
            "XGetTransientForHint": ([C.c_void_p, C.c_ulong, C.POINTER(C.c_ulong)], C.c_int),
            "XGetWindowProperty": ([C.c_void_p, C.c_ulong, C.c_ulong, C.c_long, C.c_long, C.c_int,
                C.c_ulong, C.POINTER(C.c_ulong), C.POINTER(C.c_int), C.POINTER(C.c_ulong),
                C.POINTER(C.c_ulong), C.POINTER(C.POINTER(C.c_ulong))], C.c_int),
            "XQueryTree": ([C.c_void_p, C.c_ulong, C.POINTER(C.c_ulong), C.POINTER(C.c_ulong),
                C.POINTER(C.POINTER(C.c_ulong)), C.POINTER(C.c_uint)], C.c_int),
            "XFree": ([C.c_void_p], C.c_int),
            "XDefaultRootWindow": ([C.c_void_p], C.c_ulong),
            "XQueryExtension": ([C.c_void_p, C.c_char_p, C.POINTER(C.c_int),
                C.POINTER(C.c_int), C.POINTER(C.c_int)], C.c_int),
            "XPending": ([C.c_void_p], C.c_int),
            "XGetInputFocus": ([C.c_void_p, C.POINTER(C.c_ulong), C.POINTER(C.c_int)], C.c_int),
            "XNextEvent": ([C.c_void_p, C.POINTER(XEvent)], C.c_int),
            "XGetEventData": ([C.c_void_p, C.POINTER(EventCookie)], C.c_int),
            "XFreeEventData": ([C.c_void_p, C.POINTER(EventCookie)], None),
            "XQueryPointer": ([C.c_void_p, C.c_ulong, C.POINTER(C.c_ulong),
                C.POINTER(C.c_ulong), C.POINTER(C.c_int), C.POINTER(C.c_int),
                C.POINTER(C.c_int), C.POINTER(C.c_int), C.POINTER(C.c_uint)], C.c_int),
        }
        for name, (args, result) in signatures.items():
            function = getattr(self.lib, name)
            function.argtypes, function.restype = args, result
        handler = C.CFUNCTYPE(C.c_int, C.c_void_p, C.POINTER(XError))
        def on_error(_display, pointer):
            if pointer.contents.error_code not in (3, 9):
                print(f"Mobile OS X11 error {pointer.contents.error_code}", file=sys.stderr, flush=True)
            return 0
        self.handler = handler(on_error)
        self.lib.XSetErrorHandler.argtypes = [handler]
        self.lib.XSetErrorHandler.restype = C.c_void_p
        self.lib.XSetErrorHandler(self.handler)
        self.display = self.lib.XOpenDisplay(None)
        if not self.display:
            raise RuntimeError("The Mobile OS app host requires X11.")

    def watch_pointer(self):
        opcode, first_event, first_error = C.c_int(), C.c_int(), C.c_int()
        if not self.call("XQueryExtension", b"XInputExtension", C.byref(opcode),
                         C.byref(first_event), C.byref(first_error)):
            raise RuntimeError("Native field selection requires XInput2.")
        self.pointer_opcode = opcode.value
        self.root = self.call("XDefaultRootWindow")
        self.xi = C.CDLL("libXi.so.6")
        self.xi.XIQueryVersion.argtypes = [C.c_void_p, C.POINTER(C.c_int), C.POINTER(C.c_int)]
        self.xi.XIQueryVersion.restype = C.c_int
        # 2.1 delivers raw releases even while GTK owns an implicit pointer grab.
        major, minor = C.c_int(2), C.c_int(1)
        if (self.xi.XIQueryVersion(self.display, C.byref(major), C.byref(minor)) != 0
                or (major.value, minor.value) < (2, 1)):
            raise RuntimeError("Native field selection requires XInput2 version 2.1.")
        self.xi.XISelectEvents.argtypes = [C.c_void_p, C.c_ulong,
            C.POINTER(InputEventMask), C.c_int]
        self.xi.XISelectEvents.restype = C.c_int
        self.xi.XIQueryDevice.argtypes = [C.c_void_p, C.c_int, C.POINTER(C.c_int)]
        self.xi.XIQueryDevice.restype = C.POINTER(InputDeviceInfo)
        self.xi.XIFreeDeviceInfo.argtypes = [C.POINTER(InputDeviceInfo)]
        self.xi.XIFreeDeviceInfo.restype = None
        self.touches, self.touch_axes = {}, {}
        # Observe left-button releases and touches without grabbing input or relying on
        # AT-SPI mouse events. A touchscreen sends no raw button events.
        bits = (C.c_ubyte * 4)()
        for event in (RAW_BUTTON_RELEASE, RAW_TOUCH_BEGIN, RAW_TOUCH_END):
            bits[event >> 3] |= 1 << (event & 7)
        mask = InputEventMask(1, len(bits), bits)  # XIAllMasterDevices.
        if self.xi.XISelectEvents(self.display, self.root, C.byref(mask), 1) != 0:
            raise RuntimeError("Cannot subscribe to native pointer selection.")
        self.call("XFlush")

    def focus(self):
        window, revert = C.c_ulong(), C.c_int()
        self.call("XGetInputFocus", C.byref(window), C.byref(revert))
        return window.value

    def pointer_selections(self):
        points = []
        for _ in range(64):
            if not self.call("XPending"):
                break
            event = XEvent()
            self.call("XNextEvent", C.byref(event))
            cookie = event.cookie
            if (cookie.type != 35 or cookie.extension != self.pointer_opcode
                    or cookie.evtype not in (RAW_BUTTON_RELEASE, RAW_TOUCH_BEGIN, RAW_TOUCH_END)):
                continue
            if not self.call("XGetEventData", C.byref(cookie)):
                raise RuntimeError("Cannot read native pointer selection.")
            try:
                raw = C.cast(cookie.data, C.POINTER(RawPointerEvent)).contents
                if cookie.evtype != RAW_BUTTON_RELEASE:
                    point = self.touch_selection(cookie.evtype, raw)
                    if point is not None:
                        points.append(point)
                    continue
                if raw.detail != 1:
                    continue
                root, child = C.c_ulong(), C.c_ulong()
                rx, ry, wx, wy, mask = C.c_int(), C.c_int(), C.c_int(), C.c_int(), C.c_uint()
                if self.call("XQueryPointer", self.root, C.byref(root), C.byref(child),
                             C.byref(rx), C.byref(ry), C.byref(wx), C.byref(wy), C.byref(mask)):
                    points.append((rx.value, ry.value))
            finally:
                self.call("XFreeEventData", C.byref(cookie))
        return points

    def touch_selection(self, evtype, raw):
        """Returns the screen point of a finished tap, or None."""
        position = None
        if raw.valuators_len > 0 and raw.valuators_mask[0] & 3 == 3:
            position = self.touch_position(raw.sourceid, raw.valuators[0], raw.valuators[1])
        if evtype == RAW_TOUCH_BEGIN:
            self.touches[raw.detail] = position
            return None
        start = self.touches.pop(raw.detail, None)
        if start is None or position is None:
            return None
        limit = TAP_TRAVEL * max(1, int(os.environ.get("GDK_SCALE") or "1"))
        if max(abs(position[0] - start[0]), abs(position[1] - start[1])) > limit:
            return None
        return start

    def touch_position(self, source, x, y):
        if source not in self.touch_axes:
            self.touch_axes[source] = self.query_touch_axes(source)
        axes = self.touch_axes[source]
        screen = self.geometry(self.root)
        if axes is None or screen is None:
            return None
        return tuple(int((value - low) * size / (high - low + 1))
                     for value, (low, high), size in zip((x, y), axes, screen[2:]))

    def query_touch_axes(self, source):
        count = C.c_int()
        devices = self.xi.XIQueryDevice(self.display, source, C.byref(count))
        if not devices:
            return None
        try:
            axes = {}
            for index in range(devices[0].num_classes if count.value else 0):
                pointer = devices[0].classes[index]
                if pointer.contents.value == 2:  # XIValuatorClass.
                    valuator = C.cast(pointer, C.POINTER(ValuatorClass)).contents
                    if valuator.max > valuator.min:
                        axes[valuator.number] = (valuator.min, valuator.max)
            return (axes[0], axes[1]) if 0 in axes and 1 in axes else None
        finally:
            self.xi.XIFreeDeviceInfo(devices)

    def call(self, name, *args):
        return getattr(self.lib, name)(self.display, *args)

    def geometry(self, window):
        root, x, y = C.c_ulong(), C.c_int(), C.c_int()
        width, height, border, depth = C.c_uint(), C.c_uint(), C.c_uint(), C.c_uint()
        if not self.call("XGetGeometry", window, C.byref(root), C.byref(x), C.byref(y),
            C.byref(width), C.byref(height), C.byref(border), C.byref(depth)):
            return None
        return (x.value, y.value, width.value, height.value)

    def screen_position(self, window, x, y):
        screen_x, screen_y, child = C.c_int(), C.c_int(), C.c_ulong()
        if not self.call("XTranslateCoordinates", window, self.root, x, y,
                         C.byref(screen_x), C.byref(screen_y), C.byref(child)):
            raise RuntimeError("Cannot locate the native app surface on screen.")
        return screen_x.value, screen_y.value

    def exists(self, window):
        return self.geometry(window) is not None

    def mapped(self, window, *, include_unviewable=False):
        attributes = XWindowAttributes()
        if not self.call("XGetWindowAttributes", window, C.byref(attributes)):
            return False
        return attributes.map_state == 2 or (include_unviewable and attributes.map_state == 1)

    def numbers(self, window, name):
        """The numbers in a property of a window. Asking for them here is far cheaper than starting
        a program, which would happen several times a second for as long as an app is open."""
        kind, size, count, rest = C.c_ulong(), C.c_int(), C.c_ulong(), C.c_ulong()
        data = C.POINTER(C.c_ulong)()
        failed = self.call("XGetWindowProperty", window, self.call("XInternAtom", name, 0), 0, 4096,
                           0, 0, C.byref(kind), C.byref(size), C.byref(count), C.byref(rest),
                           C.byref(data))
        if failed or not data:
            return []
        try:
            return data[:count.value] if size.value == 32 else []
        finally:
            self.lib.XFree(data)

    def transient_for(self, window):
        parent = C.c_ulong()
        if not self.call("XGetTransientForHint", window, C.byref(parent)):
            return None
        return parent.value

    def request_close(self, window):
        event = XEvent()
        event.client.type = 33
        event.client.display = self.display
        event.client.window = window
        event.client.message_type = self.call("XInternAtom", b"WM_PROTOCOLS", 0)
        event.client.format = 32
        event.client.data.l[0] = self.call("XInternAtom", b"WM_DELETE_WINDOW", 0)
        self.call("XSendEvent", window, 0, 0, C.byref(event))
        self.call("XFlush")

def wait_for_withdrawal(x, window):
    deadline = time.monotonic() + 10
    while True:
        root, parent = C.c_ulong(), C.c_ulong()
        children, count = C.POINTER(C.c_ulong)(), C.c_uint()
        found = x.call("XQueryTree", int(window, 16), C.byref(root), C.byref(parent),
            C.byref(children), C.byref(count))
        if children:
            x.lib.XFree(children)
        if not found:
            print("Mobile OS app window closed during withdrawal.", file=sys.stderr, flush=True)
            return False
        tracked = any(int(wid, 16) == int(window, 16) for wid, _ in window_list(x))
        if found and parent.value == root.value and not tracked:
            return True
        if time.monotonic() >= deadline:
            raise RuntimeError("Window manager did not release the app window.")
        time.sleep(0.05)

def client_bounds(bounds, dialog_size=None):
    width, height = bounds[2:]
    if dialog_size is None:
        return (0, 0, width, height)
    w, h = min(width, dialog_size[0]), min(height, dialog_size[1])
    return ((width - w) // 2, (height - h) // 2, w, h)


def contain_window(x, window, container, bounds):
    wid = int(window, 16)
    x.call("XUnmapWindow", wid)
    x.call("XFlush")
    # Openbox otherwise reparents the window back to root after we contain it.
    if not wait_for_withdrawal(x, window):
        return None
    try:
        checked("xdotool", "set_window", "--overrideredirect", "1", window)
    except RuntimeError:
        if x.exists(wid):
            raise
        print("Mobile OS app window closed during containment.", file=sys.stderr, flush=True)
        return None
    x.call("XReparentWindow", wid, container, bounds[0], bounds[1])
    x.call("XMoveResizeWindow", wid, *bounds)
    x.call("XMapWindow", wid)
    activate_window(x, wid)
    return wid


def activate_window(x, wid):
    x.call("XRaiseWindow", wid)
    # Flush alone does not wait for mapping before xdotool's second connection.
    x.call("XSync", 0)
    if not x.mapped(wid):
        return False
    try:
        checked("xdotool", "windowfocus", str(wid))
    except RuntimeError:
        if x.exists(wid) and x.mapped(wid):
            raise
        print("Mobile OS app window closed or hidden before focus.", file=sys.stderr, flush=True)
        return False
    return True


def reclaim_editor_focus(x, parent, wid, focused):
    # A page selects its field on press, and the keyboard can cover that point
    # before release. Take typing back from the shell now, but never from
    # another process's modal prompt.
    if focused == str(parent) and activate_window(x, wid):
        return str(wid)
    return focused


def editable_source(source, ancestor):
    return owns_process(source.get_process_id(), ancestor) and source.get_state_set().contains(Atspi.StateType.EDITABLE)

def geometry_from(path):
    values = [int(value) for value in path.read_text().split(",")]
    if len(values) != 4 or values[2] <= 0 or values[3] <= 0:
        raise ValueError("Invalid Mobile OS reader surface geometry.")
    return tuple(values)

def point_in_surface(x, parent, bounds, px, py):
    left, top = x.screen_position(parent, bounds[0], bounds[1])
    return left <= px < left + bounds[2] and top <= py < top + bounds[3]

def parent_window(timeout=5):
    # The search can miss the shell while other windows open or close.
    deadline = time.monotonic() + timeout
    while True:
        result = subprocess.run(["xdotool", "search", "--onlyvisible", "--class", "^mobile-os-shell$"],
            capture_output=True, text=True)
        windows = result.stdout.split()
        if len(windows) == 1:
            return int(windows[0])
        if time.monotonic() >= deadline:
            raise RuntimeError(f"Expected exactly one visible Mobile OS window, found {len(windows)}. "
                               + result.stderr.strip())
        time.sleep(0.1)

def checked(*args):
    try:
        return subprocess.run(args, check=True, capture_output=True, text=True)
    except subprocess.CalledProcessError as error:
        raise RuntimeError(f"{args[0]} failed ({error.returncode}): "
                           f"{error.stderr or error.stdout or error}") from error

def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--kind", choices=[*APP_NAMES, *CLIENT_APPS], required=True)
    parser.add_argument("--file", type=Path)
    parser.add_argument("--profile", type=Path, required=True)
    parser.add_argument("--geometry", type=Path, required=True)
    args = parser.parse_args()
    args.profile.mkdir(parents=True, exist_ok=True)
    profile = args.profile.resolve()
    if args.kind in CLIENT_APPS:
        if args.file is not None:
            raise ValueError(f"{CLIENT_APPS[args.kind]} does not open a file argument.")
        command = client_command_for(args.kind)
    else:
        if args.file is None:
            raise ValueError(f"{APP_NAMES[args.kind]} requires --file.")
        path = args.file.resolve(strict=True)
        if not path.is_file():
            raise ValueError("Selected path is not a regular file.")
        command = command_for(args.kind, path, profile)
    for executable in required_executables(command):
        if not shutil.which(executable):
            raise RuntimeError(f"Native app dependency is missing: {executable}")
    deadline = time.monotonic() + 15
    while not args.geometry.is_file():
        if time.monotonic() > deadline:
            raise RuntimeError("Mobile OS did not provide a reader surface.")
        time.sleep(0.1)
    bounds = geometry_from(args.geometry)
    parent = parent_window()
    x = XConnection()
    container = x.call("XCreateSimpleWindow", parent, *bounds, 0, 0, 0x111111)
    x.call("XStoreName", container, args.geometry.stem.encode())
    x.call("XFlush")
    closing = args.geometry.with_suffix(".close")
    hidden = args.geometry.with_suffix(".hidden")
    backgrounded = False
    suspended_windows = []
    waiting_windows = {}
    opened = False
    close_request = None
    windowless_since = None
    terminated = None
    children = {}
    dialog_sizes = {}
    window_sessions = {}
    window_pids = {}
    navigation = []
    launchers = []
    launcher_names = {}
    checked_launchers = set()
    pending_handoffs = {}
    handoff_kinds = {}
    activity = StateFile(args.geometry.with_suffix(".activity"))
    active_window = None
    handoff = None
    takes_links = False
    error_dialogs = []
    show = args.geometry.with_suffix(".show")
    holds = StateFile(args.geometry.with_suffix(".holds"))
    input_state = StateFile(args.geometry.with_suffix(".input"))
    focus_serial = 0
    editable = False
    focused_editor = None
    focused_window = str(parent)
    pending_reveal = None
    def publish_input():
        kind, empty = field_kind(focused_editor) if editable else ("text", False)
        input_state.publish(f"{focus_serial} {int(editable)} {focused_window} {kind} {int(empty)}")
    def notify_handoff_error(message):
        print(f"Mobile OS app handoff: {message}", file=sys.stderr, flush=True)
        dialog = Gtk.MessageDialog(
            message_type=Gtk.MessageType.ERROR, buttons=Gtk.ButtonsType.CLOSE,
            text="Cannot open the requested app",
        )
        dialog.format_secondary_text(message)
        dialog.connect("response", lambda dialog, response: dialog.destroy())
        dialog.connect("destroy", lambda dialog: error_dialogs.remove(dialog))
        error_dialogs.append(dialog)
        launcher_names[os.getpid()] = "App error"
        dialog.show_all()
    def focus_changed(event):
        nonlocal focus_serial, editable, focused_window, focused_editor
        if hidden.is_file():
            return
        try:
            if not event.detail1:
                return
            pid = event.source.get_process_id()
            owner = next((process.pid for process in launchers
                          if owns_process(pid, process.pid)), None)
            if owner is not None or pid in window_pids.values():
                editable = event.source.get_state_set().contains(Atspi.StateType.EDITABLE)
                focused_editor = event.source if editable else None
                focused = checked("xdotool", "getwindowfocus", "-f").stdout.strip()
                if editable and active_window in children:
                    focused = reclaim_editor_focus(x, parent, children[active_window], focused)
                if focused != str(parent):
                    focused_window = focused
                focus_serial += 1
                publish_input()
        except (GLib.Error, RuntimeError) as error:
            print(f"Mobile OS keyboard accessibility: {error}", file=sys.stderr, flush=True)
    def give_focus_back():
        try:
            if not hidden.is_file() and active_window in children and x.focus() == parent:
                activate_window(x, children[active_window])
        except RuntimeError as error:
            print(f"Mobile OS keyboard focus: {error}", file=sys.stderr, flush=True)
        return False
    def field_selected(px, py):
        nonlocal focus_serial, editable, focused_editor, focused_window
        try:
            if hidden.is_file() or active_window not in children:
                return
            if not point_in_surface(x, parent, bounds, px, py):
                # A tap on the shell's bar takes the focus. The keyboard has to type into the app.
                GLib.timeout_add(200, give_focus_back)
                return
            wid = children[active_window]
            focus = checked("xdotool", "getwindowfocus", "-f").stdout.strip()
            if focus == str(parent):
                activate_window(x, wid)
            elif focus != str(wid):
                # Do not reclaim focus from another process's modal prompt.
                return
            # A dialog can focus its entry before the focus event is observed.
            found = editor_still_at(focused_editor, px, py)
            if not found:
                desktop = Atspi.get_desktop(0)
                for index in range(desktop.get_child_count()):
                    app = desktop.get_child_at_index(index)
                    if app.get_process_id() != window_pids[active_window]:
                        continue
                    if (app.get_toolkit_version() or "").startswith("4"):
                        _, top = x.screen_position(parent, bounds[0], bounds[1])
                        scale = max(1, int(os.environ.get("GDK_SCALE") or "1"))
                        editor = waiting_text(app, (top + bounds[3] - py) // scale)
                        if editor is not None:
                            focused_editor, found = editor, True
                        break
                    for window_index in range(app.get_child_count()):
                        editor = editable_at_point(
                            app.get_child_at_index(window_index), px, py)
                        if editor is not None:
                            focused_editor = editor
                            break
                    break
            if found or editor_still_at(focused_editor, px, py):
                editable = True
                focused_window = str(wid)
                focus_serial += 1
                publish_input()
        except (GLib.Error, RuntimeError) as error:
            print(f"Mobile OS keyboard selection: {error}", file=sys.stderr, flush=True)
    # X11 can advertise another session's accessibility bus; pin both peers.
    bus = Gio.DBusProxy.new_for_bus_sync(
        Gio.BusType.SESSION, Gio.DBusProxyFlags.NONE, None,
        "org.a11y.Bus", "/org/a11y/bus", "org.a11y.Bus", None)
    address = bus.call_sync("GetAddress", None, Gio.DBusCallFlags.NONE, 5000, None)
    os.environ["AT_SPI_BUS_ADDRESS"] = address.unpack()[0]
    # Subscribe before launching the app so initial editor focus is not missed.
    Atspi.init()
    Atspi.set_timeout(250, 500)
    listener = Atspi.EventListener.new(focus_changed)
    if not listener.register("object:state-changed:focused"):
        raise RuntimeError("Cannot subscribe to native editor accessibility focus.")
    x.watch_pointer()
    context = GLib.MainContext.default()
    try:
        with app_output(args.kind) as output:
            environment = os.environ.copy()
            environment.update(GTK_MODULES="gail:atk-bridge", QT_ACCESSIBILITY="1")
            host_dir = Path(__file__).resolve().parent
            configure_gtk_theme(environment, (host_dir, host_dir.parent / "os"))
            # Containment reparents X11 windows, so clients must not pick a Wayland backend.
            environment.update(GDK_BACKEND="x11", MOZ_ENABLE_WAYLAND="0", QT_QPA_PLATFORM="xcb")
            environment["XDG_CURRENT_DESKTOP"] = "MobileOS:GNOME"
            environment.pop("WAYLAND_DISPLAY", None)
            become_subreaper()
            clear_ambient_capabilities()
            handoff = AppHandoff(app_open.runtime_socket(
                f"mobile-os-app-open-{args.geometry.stem}.sock"))
            if not hidden.is_file():
                handoff.activate()
                takes_links = True
            environment["MOBILE_OS_APP_SOCKET"] = str(handoff.path)
            child = subprocess.Popen(
                command, env=client_environment(environment, args.kind),
                stdin=subprocess.DEVNULL, stdout=output, stderr=output, start_new_session=True)
            launchers.append(child)
            launcher_names[child.pid] = display_name(args.kind)
            def launch_handoff(request):
                kind = request["kind"]
                if len(request) == 1 and resume_client(
                        navigation, window_sessions, launcher_names, display_name(kind)):
                    return
                requested = handoff_command_for(request, profile)
                for executable in required_executables(requested):
                    if not shutil.which(executable):
                        raise RuntimeError(f"Native app dependency is missing: {executable}")
                process = subprocess.Popen(
                    requested, env=client_environment(environment, kind), stdin=subprocess.DEVNULL,
                    stdout=output, stderr=output, start_new_session=True,
                )
                launchers.append(process)
                launcher_names[process.pid] = display_name(kind)
                handoff_kinds[process.pid] = kind
                pending_handoffs[process.pid] = (
                    time.monotonic() + APP_WINDOW_TIMEOUT, display_name(kind), frozenset(navigation))
                if kind == "maps":
                    # Single-instance apps can activate an already-contained window.
                    if resume_client(navigation, window_sessions, launcher_names, display_name(kind)):
                        pending_handoffs.pop(process.pid, None)
            deadline = time.monotonic() + APP_WINDOW_TIMEOUT
            while True:
                handoff.poll(launch_handoff)
                status = child.poll()
                elsewhere = None
                for process in launchers:
                    result = process.poll()
                    if result is not None:
                        reap_session(process.pid)
                        if process is not child:
                            report_handoff_exit(
                                process, launcher_names[process.pid], output,
                                checked_launchers, notify_handoff_error,
                            )
                            if result:
                                pending_handoffs.pop(process.pid, None)
                            elif (process.pid in pending_handoffs and process.pid in handoff_kinds
                                    and not session_processes(process.pid)):
                                kind = handoff_kinds.pop(process.pid)
                                if handed_on(process, launchers, launcher_names):
                                    elsewhere = kind
                # The shell finds an app here that a link has started in this host.
                holds.publish("\n".join(sorted(
                    {handoff_kinds[process.pid] for process in launchers
                     if process.pid in handoff_kinds and process.poll() is None})))
                if elsewhere is not None:
                    # The shell removes this file and shows that app instead.
                    StateFile(show).publish(elsewhere)
                dispatch_accessibility(context)
                for px, py in x.pointer_selections():
                    field_selected(px, py)
                children = {window: wid for window, wid in children.items() if x.exists(wid)}
                dialog_sizes = {window: size for window, size in dialog_sizes.items()
                                if window in children}
                navigation = [window for window in navigation if window in children]
                window_sessions = {window: owner for window, owner in window_sessions.items()
                                   if window in children}
                window_pids = {window: pid for window, pid in window_pids.items()
                               if window in children}
                unclaimed = []
                for window, pid in window_list(x):
                    owner = next((process.pid for process in launchers
                                  if owns_process(pid, process.pid)), None)
                    if pid == os.getpid() and error_dialogs:
                        owner = os.getpid()
                    if owner is None and window not in children:
                        owner = transient_owner(x, window, pid, window_sessions)
                    if window not in children and owner is not None:
                        wid = int(window, 16)
                        size = None
                        if x.transient_for(wid) in children.values():
                            geometry = x.geometry(wid)
                            if geometry is None:
                                continue
                            size = geometry[2:]
                            dialog_sizes[window] = size
                        wid = contain_window(x, window, container, client_bounds(bounds, size))
                        if wid is None:
                            continue
                        children[window] = wid
                        opened = True
                        if backgrounded:
                            x.call("XUnmapWindow", wid)
                            suspended_windows.append(wid)
                        window_sessions[window] = owner
                        window_pids[window] = pid
                        navigation.append(window)
                    elif window not in children:
                        unclaimed.append(window)
                for window in unclaimed_too_long(waiting_windows, unclaimed, time.monotonic()):
                    # Not checked, because it may have closed in the meantime.
                    subprocess.run(["wmctrl", "-ir", window, "-b", "remove,below"],
                                   check=False, capture_output=True)
                # Recheck after slow startup/withdrawal and before exposing any client.
                hide = hidden.is_file()
                if hide:
                    # Nobody is waiting here for what a link was to open.
                    pending_handoffs.clear()
                elif not takes_links:
                    handoff.activate()
                takes_links = not hide
                was_backgrounded = backgrounded
                backgrounded = set_container_backgrounded(
                    x, container, hide, backgrounded, children.values(), suspended_windows)
                if backgrounded != was_backgrounded:
                    if backgrounded:
                        focused_editor = None
                    active_window = None
                    editable = False
                    focus_serial += 1
                    publish_input()
                if children and not backgrounded and not x.mapped(container):
                    # First window, or a fast Home/reopen that skipped a poll.
                    x.call("XMapWindow", container)
                    active_window = None
                visible_navigation = [window for window in navigation if x.mapped(children[window])]
                for window in visible_navigation:
                    name = launcher_names[window_sessions[window]]
                    for pending_pid, (_, expected, previous) in list(pending_handoffs.items()):
                        if name == expected and window not in previous:
                            del pending_handoffs[pending_pid]
                if visible_navigation:
                    # Clients can raise their main window after creating a modal.
                    x.call("XRaiseWindow", children[visible_navigation[-1]])
                    if visible_navigation[-1] != active_window:
                        if activate_window(x, children[visible_navigation[-1]]):
                            active_window = visible_navigation[-1]
                            focused_window = str(children[active_window])
                            publish_input()
                    activity.publish(navigation_activity(
                        visible_navigation, window_sessions, launcher_names))
                input_state.publish()
                updated = geometry_from(args.geometry)
                if updated != bounds:
                    if focused_editor is not None and updated[3] < bounds[3]:
                        try:
                            component = focused_editor.get_component_iface()
                            if component is None:
                                raise RuntimeError("Focused text field does not expose accessibility bounds.")
                            rect = component.get_extents(Atspi.CoordType.SCREEN)
                            _, top = x.screen_position(parent, updated[0], updated[1])
                            bottom = top + updated[3]
                            if rect.y != -(2 ** 31) and rect.height > 0:
                                overflow = rect.y + rect.height - bottom
                                if overflow > 0:
                                    pending_reveal = (time.monotonic() + 0.5, focus_serial,
                                                      focused_editor, bottom, overflow)
                            elif pending_reveal is not None and pending_reveal[1] == focus_serial:
                                _, _, _, old_bottom, old_overflow = pending_reveal
                                pending_reveal = (time.monotonic() + 0.5, focus_serial,
                                                  focused_editor, bottom,
                                                  old_overflow + old_bottom - bottom)
                        except (GLib.Error, RuntimeError) as error:
                            print(f"Mobile OS keyboard reveal: {error}", file=sys.stderr, flush=True)
                    elif updated[3] > bounds[3]:
                        pending_reveal = None
                    bounds = updated
                    x.call("XMoveResizeWindow", container, *bounds)
                for window, wid in children.items():
                    target = client_bounds(bounds, dialog_sizes.get(window))
                    if x.geometry(wid) != target:
                        x.call("XMoveResizeWindow", wid, *target)
                x.call("XFlush")
                if pending_reveal is not None and time.monotonic() >= pending_reveal[0]:
                    _, serial, editor, bottom, overflow = pending_reveal
                    pending_reveal = None
                    if serial == focus_serial and editor == focused_editor:
                        try:
                            reveal_editor(editor, bottom, overflow)
                        except (GLib.Error, RuntimeError) as error:
                            print(f"Mobile OS keyboard reveal: {error}", file=sys.stderr, flush=True)
                request = closing.read_text() if closing.is_file() else None
                if request is not None and request != close_request and visible_navigation:
                    x.request_close(children[visible_navigation[-1]])
                    close_request = request
                if not opened and time.monotonic() > deadline:
                    raise RuntimeError(f"The reader app did not create a window within {APP_WINDOW_TIMEOUT} seconds. "
                                       + last_words(output))
                if status is not None and not children and not any(
                        session_processes(process.pid) for process in launchers):
                    break
                now = time.monotonic()
                expire_handoffs(pending_handoffs, now, notify_handoff_error)
                if (opened and not backgrounded and not hidden.is_file()
                        and not any(x.mapped(wid) for wid in children.values())):
                    windowless_since = windowless_since or now
                else:
                    windowless_since = None
                action = windowless_action(windowless_since, now)
                if action is not None and action != terminated:
                    for process in launchers:
                        for pid in session_processes(process.pid):
                            try:
                                os.kill(pid, signal.SIGKILL if action == "kill" else signal.SIGTERM)
                            except ProcessLookupError:
                                pass
                    terminated = action
                time.sleep(0.15)
            if child.returncode and not terminated:
                raise RuntimeError(f"{display_name(args.kind)} exited with code {child.returncode}: "
                                   + last_words(output))
            if not opened:
                raise RuntimeError("The app exited without opening a reader window.")
    finally:
        if sys.exc_info()[1] is not None:
            print(f"Mobile OS app host: {sys.exc_info()[1]}", file=sys.stderr, flush=True)
        if handoff is not None:
            handoff.close()
        for dialog in list(error_dialogs):
            dialog.destroy()
        # Keep unsaved editor windows alive until the app exits, even on host errors.
        if "child" in locals() and child.poll() is None:
            print("The app host encountered an error. Close the reader normally to preserve unsaved changes.",
                file=sys.stderr, flush=True)
            child.wait()
        for process in launchers:
            while session_processes(process.pid):
                reap_session(process.pid)
                time.sleep(0.15)
        listener.deregister("object:state-changed:focused")
        for state in (input_state, activity, holds, StateFile(show)):
            state.remove()
        x.call("XDestroyWindow", container)
        x.call("XFlush")
        if x.exists(parent):
            checked("xdotool", "windowfocus", str(parent))
        x.call("XCloseDisplay")
    return 0

if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError, GLib.Error) as error:
        print(f"Mobile OS app: {error}", file=sys.stderr)
        traceback.print_exc(file=sys.stderr)
        sys.exit(1)
