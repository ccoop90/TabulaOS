#!/usr/bin/python3
"""Persistent clock scheduler and X11 alert presenter for Mobile OS."""
import datetime
import fcntl
import hashlib
import json
import os
import re
import stat
import subprocess
import sys
import time
from contextlib import contextmanager, suppress
from pathlib import Path

RING_SECONDS = 600  # Then an alert that nobody answers is silent, but stays on the screen.

_timezone_source = None
_last_problem = None


def complain(what, error):
    """Reports a problem once, because the same one can come back every second."""
    global _last_problem
    problem = "clock %s: %s" % (what, error)
    if problem != _last_problem:
        _last_problem = problem
        # The log may lie on a full storage, and the next alarm must ring all the same.
        with suppress(OSError):
            print(problem, file=sys.stderr, flush=True)


def root_path():
    return Path(os.environ.get("MOBILE_OS_DATA_DIR") or
                Path(os.environ.get("XDG_DATA_HOME") or Path.home() / ".local/share") / "mobile-os-shell")


def local_date(timestamp):
    return datetime.date.fromtimestamp(timestamp)


def next_alarm(value, now, last_date=None):
    hour, minute = map(int, value.split(":"))
    day = local_date(now)
    # A later date is left from a time when the clock was ahead.
    if last_date == day.isoformat():
        day += datetime.timedelta(days=1)
    for offset in range(3):
        target = day + datetime.timedelta(days=offset)
        moments = [time.mktime((target.year, target.month, target.day, hour, minute, 0, -1, -1, isdst))
                   for isdst in (-1, 0, 1)]
        exact = [moment for moment in moments if time.localtime(moment)[:5] == (
            target.year, target.month, target.day, hour, minute)]
        # An alarm in the hour that is skipped when the clocks go forward rings an hour later.
        candidates = [moment for moment in exact or [max(moments)] if moment > now]
        if candidates:
            return min(candidates)
    raise ValueError("could not calculate the next alarm")


def valid_alarm(value):
    return bool(re.fullmatch(r"(?:[01][0-9]|2[0-3]):[0-5][0-9]", value))


def initial_alarm(value, now, last_date=None):
    local = time.localtime(now)
    if (value == "%02d:%02d" % (local.tm_hour, local.tm_min)
            and last_date != local_date(now).isoformat()):
        return now
    return next_alarm(value, now, last_date)


def boot_clock():
    boot_id = Path("/proc/sys/kernel/random/boot_id").read_text(encoding="ascii").strip()
    return boot_id, time.clock_gettime(time.CLOCK_BOOTTIME)


def clock_context(now):
    global _timezone_source
    tz = os.environ.get("TZ")
    if tz is None:
        zone_path = Path("/etc/localtime")
    else:
        zone_path = Path(tz.lstrip(":"))
        if not zone_path.is_absolute():
            zone_path = Path(os.environ.get("TZDIR", "/usr/share/zoneinfo")) / zone_path
    try:
        info = zone_path.stat()
        if stat.S_ISREG(info.st_mode) and info.st_size <= 1024 * 1024:
            zone_file = hashlib.sha256(zone_path.read_bytes()).hexdigest()
        else:
            zone_file = None
    except OSError:
        zone_file = None
    source = (tz, os.environ.get("TZDIR"), zone_file)
    if source != _timezone_source:
        # libc may cache a TZ file even after tzset() when TZ itself is unchanged.
        try:
            os.environ["TZ"] = "GMT0" if tz == "UTC0" else "UTC0"
            time.tzset()
        finally:
            if tz is None:
                os.environ.pop("TZ", None)
            else:
                os.environ["TZ"] = tz
            time.tzset()
        _timezone_source = source
    boot_id, uptime = boot_clock()
    return {
        "zone": [tz, os.environ.get("TZDIR"), list(time.tzname), time.timezone,
                 time.altzone, zone_file],
        "boot_id": boot_id,
        "uptime": uptime,
        "wall": now,
    }


def reconcile_alarm(state, now, context):
    previous = state.get("alarm_clock")
    changed = previous is not None and previous.get("zone") != context["zone"]
    same_boot = (previous is not None and context["boot_id"] is not None
                 and previous.get("boot_id") == context["boot_id"]
                 and previous.get("uptime") is not None and context["uptime"] is not None
                 and context["uptime"] >= previous["uptime"])
    if same_boot:
        elapsed_wall = now - previous["wall"]
        elapsed_boot = context["uptime"] - previous["uptime"]
        changed = changed or abs(elapsed_wall - elapsed_boot) > 5
    # A daily alarm is only further away than this if the clock was ahead before a restart.
    changed = changed or state["alarm_due"] - now > 3 * 86400
    if changed:
        state["alarm_due"] = initial_alarm(state["alarm"], now, state.get("alarm_last_date"))
    if changed or previous is None or not same_boot:
        state["alarm_clock"] = context


@contextmanager
def locked_state(root):
    root.mkdir(parents=True, exist_ok=True)
    with (root / "clock.lock").open("a+") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        path = root / "clock-service.json"
        if path.exists():
            state = json.loads(path.read_text(encoding="utf-8"))
        else:
            state = {"alarm": None, "alarm_due": None, "timer_due": None, "pending": []}
        before = json.dumps(state, sort_keys=True) if path.exists() else None
        yield state
        if before == json.dumps(state, sort_keys=True):
            return
        temporary = root / ("clock-service.%d.tmp" % os.getpid())
        try:
            write_synced(temporary, "w", json.dumps(state))
            os.replace(temporary, path)
        except OSError:
            if not path.exists():
                raise
            # A full storage has no room for a second file, but alarms must still ring. This one
            # can be changed in its place. Spaces cover the rest of a longer one.
            write_synced(path, "r+", json.dumps(state).ljust(path.stat().st_size))
        finally:
            temporary.unlink(missing_ok=True)


def write_synced(path, mode, text):
    with path.open(mode, encoding="utf-8") as output:
        output.write(text)
        output.flush()
        os.fsync(output.fileno())


@contextmanager
def alone(root, role):
    """Waits until no other process has this role. Two of them would ring twice."""
    root.mkdir(parents=True, exist_ok=True)
    with (root / ("clock-%s.lock" % role)).open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        yield


def advance(state, now, context):
    due = []
    if state.get("timer_due") is not None and state["timer_due"] <= now:
        state["pending"].append("Timer finished")
        due.append(state["timer_due"])
        state["timer_due"] = None
    if state.get("alarm_due") is not None and state["alarm_due"] <= now:
        state["pending"].append("Daily alarm: " + state["alarm"])
        due.append(state["alarm_due"])
        state["alarm_last_date"] = local_date(state["alarm_due"]).isoformat()
        state["alarm_last_value"] = state["alarm"]
        state["alarm_due"] = next_alarm(state["alarm"], now, state["alarm_last_date"])
        state["alarm_clock"] = context
    if due:
        state["alert_due"] = max(due)


def command(root, action, argument=None, now=None):
    with locked_state(root) as state:
        now = time.time() if now is None else now
        if action == "set-alarm":
            if argument != "off" and not valid_alarm(argument):
                raise ValueError("enter a 24-hour time such as 07:30, or off")
            state["alarm"] = None if argument == "off" else argument
            if state["alarm"]:
                context = clock_context(now)
                if state.get("alarm_last_value") != argument:
                    state.pop("alarm_last_date", None)
                state["alarm_due"] = initial_alarm(argument, now, state.get("alarm_last_date"))
                state["alarm_clock"] = context
            else:
                state["alarm_due"] = None
                state.pop("alarm_clock", None)
        elif action == "start-timer":
            seconds = int(argument)
            if not 1 <= seconds <= 604800:
                raise ValueError("timer duration must be from 1 to 604800 seconds")
            state["timer_due"] = now + seconds
        elif action == "stop-timer":
            state["timer_due"] = None
        elif action == "worker":
            context = clock_context(now) if state.get("alarm") else None
            if context is not None:
                reconcile_alarm(state, now, context)
            advance(state, now, context)
        elif action == "presenter":
            pass
        elif action == "audio-result":
            if argument:
                state["audio_error"] = argument[:300]
            else:
                state.pop("audio_error", None)
        elif action == "dismiss":
            del state["pending"][:int(argument or 1)]
        elif action != "status":
            raise ValueError("unknown clock command")
        result = dict(state)
    if action in ("worker", "presenter"):
        heartbeat(root, action).touch()
    for role in ("worker", "presenter"):
        try:
            result[role + "_seen"] = heartbeat(root, role).stat().st_mtime
        except FileNotFoundError:
            pass
    return result


def heartbeat(root, role):
    digest = hashlib.sha256(os.fsencode(str(root.absolute()))).hexdigest()[:16]
    directory = Path("/dev/shm") / ("mobile-os-clock-%d-%s" % (os.getuid(), digest))
    directory.mkdir(mode=0o700, exist_ok=True)
    if directory.stat().st_uid != os.getuid() or directory.is_symlink():
        raise RuntimeError("unsafe clock heartbeat directory")
    return directory / role


def start_alert_sound():
    try:
        return subprocess.Popen(
            ["/usr/bin/paplay", "/usr/share/sounds/freedesktop/stereo/alarm-clock-elapsed.oga"],
            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL), None
    except OSError as error:
        return None, str(error) or type(error).__name__


def poll_alert_sound(player, started, now):
    try:
        status = player.poll()
    except OSError as error:
        return True, "could not check paplay: %s" % error
    if status is not None:
        return True, None if status == 0 else "paplay exited with status %s" % status
    if now - started < 20:
        return False, None
    try:
        player.kill()
        player.wait(timeout=1)
    except (OSError, subprocess.TimeoutExpired) as error:
        return True, "paplay timed out; could not stop playback: %s" % error
    return True, "paplay timed out"


def ask_screen(what):
    """Asks native-init.c to wake the screen or let it rest: it owns the backlight."""
    try:
        (Path(os.environ.get("XDG_RUNTIME_DIR") or "/nonexistent") / f"tabula-{what}-clock").touch(mode=0o600)
    except OSError as error:
        complain("screen", error)


class Presenter:
    """Shows the alerts that the scheduler has queued, and sounds until they are answered."""

    def __init__(self, root, window):
        self.root, self.window = root, window
        self.shown = 0
        self.ringing = False
        self.player = None

    def step(self, now):
        """Keeps the sound going and looks for new alerts."""
        self.sound(now)
        state = command(self.root, "presenter")
        pending = state["pending"]
        if len(pending) > self.shown:
            self.shown = len(pending)
            self.window.show("\n".join(dict.fromkeys(pending)))
            # One that was due while the phone was off is only shown, as if it had already rung.
            late = max(0, time.time() - state.get("alert_due", time.time()))
            if late < RING_SECONDS:
                ask_screen("wake")
                self.ringing, self.until, self.next_sound = True, now + RING_SECONDS - late, now
                self.error = "not played yet"

    def sound(self, now):
        if self.player is not None:
            done, error = poll_alert_sound(self.player, self.started, now)
            if not done:
                return
            self.player = None
            self.heard(error, now)
        if self.ringing and now >= self.until:
            # Nobody is here, so the screen can rest too.
            self.ringing = False
            ask_screen("rest")
        elif self.ringing and now >= self.next_sound:
            self.started = now
            self.player, error = start_alert_sound()
            if self.player is None:
                self.heard(error, now)

    def heard(self, error, now):
        """Lets the sound play again. Tells when it has begun to fail, or to work."""
        self.next_sound = now + (5 if error else 0)
        if error != self.error:
            self.error = error
            if error:
                complain("alert sound", error)
            self.window.note("Sound playback failed: " + error if error else "")
            command(self.root, "audio-result", error or "")

    def answered(self):
        self.ringing = False
        self.window.close()
        try:
            if self.player is not None:
                self.player.kill()
                self.player.wait(timeout=1)
                self.player = None
        finally:
            # If this fails, `shown` still tells these alerts from newer ones.
            command(self.root, "dismiss", self.shown)
            self.shown = 0


class AlertWindow:
    dialog = None
    attached = False

    def show(self, text):
        from gi.repository import Gtk
        if self.dialog is None:
            self.dialog = Gtk.MessageDialog(
                message_type=Gtk.MessageType.INFO, buttons=Gtk.ButtonsType.OK)
            self.dialog.set_title("Clock")
            self.dialog.set_keep_above(True)
            # Its frame has a button that would hide it for good.
            self.dialog.set_decorated(False)
            # Someone who is typing must not answer it by accident.
            self.dialog.set_accept_focus(False)
            self.dialog.connect("response", self.on_answer)
            self.attached = False
        self.dialog.props.text = text
        self.dialog.show_all()

    def attach(self):
        """Makes the alert belong to the shell, which otherwise covers it while it has the focus.

        The shell may still be starting, so this is repeated until it works.
        """
        if self.dialog is None or self.attached:
            return
        found = subprocess.run(["xdotool", "search", "--onlyvisible", "--class", "^mobile-os-shell$"],
                               capture_output=True, text=True, timeout=2).stdout.split()
        if len(found) != 1:
            return
        from gi.repository import GdkX11
        window = self.dialog.get_window()
        shell = GdkX11.X11Window.foreign_new_for_display(window.get_display(), int(found[0]))
        if shell is not None:
            window.set_transient_for(shell)
            window.raise_()
            self.attached = True

    def note(self, text):
        if self.dialog is not None:
            self.dialog.format_secondary_text(text)

    def close(self):
        dialog, self.dialog = self.dialog, None
        if dialog is not None:
            dialog.destroy()


def present(root):
    import gi
    gi.require_version("Gtk", "3.0")
    gi.require_version("GdkX11", "3.0")
    from gi.repository import GLib, Gtk
    window = AlertWindow()
    presenter = Presenter(root, window)

    def on_answer(*_):
        try:
            presenter.answered()
        except Exception as error:
            complain("presenter", error)

    def step():
        try:
            presenter.step(time.monotonic())
            window.attach()
        except Exception as error:
            complain("presenter", error)
        if presenter.ringing:
            GLib.timeout_add(250, step)
        else:
            GLib.timeout_add_seconds(1, step)

    window.on_answer = on_answer
    step()
    Gtk.main()


def run(root):
    while True:
        try:
            command(root, "worker")
        except Exception as error:  # Whatever it is, the next alarm must ring.
            complain("scheduler", error)
        time.sleep(1)


def main():
    root = root_path()
    action = sys.argv[1]
    if action in ("run", "present"):
        with alone(root, action):
            (run if action == "run" else present)(root)
    else:
        print(json.dumps(command(root, action, sys.argv[2] if len(sys.argv) > 2 else None)))


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        print("clock service: %s" % error, file=sys.stderr)
        sys.exit(1)
