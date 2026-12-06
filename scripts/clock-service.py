#!/usr/bin/python3
"""Persistent clock scheduler and X11 alert presenter for Mobile OS."""
import datetime
import hashlib
import json
import os
import re
import stat
import subprocess
import sys
import time
from contextlib import contextmanager
from pathlib import Path

try:
    import fcntl
except ImportError:
    fcntl = None

_timezone_source = None


def root_path():
    return Path(os.environ.get("MOBILE_OS_DATA_DIR") or
                Path(os.environ.get("XDG_DATA_HOME") or Path.home() / ".local/share") / "mobile-os-shell")


def local_date(timestamp):
    return datetime.date.fromtimestamp(timestamp)


def next_alarm(value, now, last_date=None):
    hour, minute = map(int, value.split(":"))
    day = local_date(now)
    if last_date:
        day = max(day, datetime.date.fromisoformat(last_date) + datetime.timedelta(days=1))
    for offset in range(3):
        target = day + datetime.timedelta(days=offset)
        candidates = []
        for isdst in (-1, 0, 1):
            candidate = time.mktime((target.year, target.month, target.day, hour, minute, 0, -1, -1, isdst))
            actual = time.localtime(candidate)
            if (actual.tm_year, actual.tm_mon, actual.tm_mday, actual.tm_hour, actual.tm_min) == (
                    target.year, target.month, target.day, hour, minute) and candidate > now:
                candidates.append(candidate)
        if candidates:
            return min(candidates)
    raise ValueError("could not calculate the next alarm")


def valid_alarm(value):
    return bool(re.fullmatch(r"(?:[01][0-9]|2[0-3]):[0-5][0-9]", value))


def initial_alarm(value, now, last_date=None):
    local = time.localtime(now)
    today = local_date(now).isoformat()
    if value == "%02d:%02d" % (local.tm_hour, local.tm_min) and (not last_date or today > last_date):
        return now
    return next_alarm(value, now, last_date)


def boot_clock():
    if sys.platform != "linux":
        return None, None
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
    if hasattr(time, "tzset") and source != _timezone_source:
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
    if changed:
        state["alarm_due"] = initial_alarm(state["alarm"], now, state.get("alarm_last_date"))
    if changed or previous is None or not same_boot:
        state["alarm_clock"] = context


@contextmanager
def locked_state(root):
    if fcntl is None:
        raise RuntimeError("clock service requires Linux file locking")
    root.mkdir(parents=True, exist_ok=True)
    with (root / "clock.lock").open("a+") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        path = root / "clock-service.json"
        if path.exists():
            state = json.loads(path.read_text(encoding="utf-8"))
        else:
            state = {"alarm": None, "alarm_due": None, "timer_due": None, "pending": []}
            legacy = root / "state" / "clock-alarm.txt"
            if legacy.exists():
                value = legacy.read_text(encoding="utf-8").strip()
                if valid_alarm(value):
                    state["alarm"] = value
                    now = time.time()
                    state["alarm_clock"] = clock_context(now)
                    state["alarm_due"] = initial_alarm(value, now)
                elif value.lower() != "off":
                    state["alarm_legacy_invalid"] = True
        before = json.dumps(state, sort_keys=True) if path.exists() else None
        yield state
        if before == json.dumps(state, sort_keys=True):
            return
        temporary = root / ("clock-service.%d.tmp" % os.getpid())
        try:
            with temporary.open("w", encoding="utf-8") as output:
                json.dump(state, output)
                output.flush()
                os.fsync(output.fileno())
            os.replace(temporary, path)
        finally:
            if temporary.exists():
                temporary.unlink()


def advance(state, now, context):
    if state.get("timer_due") is not None and state["timer_due"] <= now:
        state["pending"].append("Timer finished")
        state["timer_due"] = None
    if state.get("alarm_due") is not None and state["alarm_due"] <= now:
        state["pending"].append("Daily alarm: " + state["alarm"])
        state["alarm_last_date"] = local_date(state["alarm_due"]).isoformat()
        state["alarm_last_value"] = state["alarm"]
        state["alarm_due"] = next_alarm(state["alarm"], now, state["alarm_last_date"])
        state["alarm_clock"] = context


def command(root, action, argument=None, now=None):
    with locked_state(root) as state:
        now = time.time() if now is None else now
        if action == "set-alarm":
            if argument != "off" and not valid_alarm(argument):
                raise ValueError("enter a 24-hour time such as 07:30, or off")
            state.pop("alarm_legacy_invalid", None)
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
            if state["pending"]:
                state["pending"].pop(0)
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


def present(root):
    import gi
    gi.require_version("Gtk", "3.0")
    from gi.repository import Gtk
    active = [False]
    playing = [False]

    def poll():
        try:
            state = command(root, "presenter")
            if state["pending"] and not active[0] and not playing[0]:
                dialog = Gtk.MessageDialog(
                    message_type=Gtk.MessageType.INFO, buttons=Gtk.ButtonsType.OK,
                    text=state["pending"][0])
                dialog.set_title("Clock")
                dialog.set_keep_above(True)
                active[0] = True

                def dismissed(widget, _response):
                    try:
                        command(root, "dismiss")
                    except Exception as error:
                        print("clock presenter: %s" % error, file=sys.stderr, flush=True)
                        try:
                            heartbeat(root, "presenter").unlink(missing_ok=True)
                        except OSError as cleanup_error:
                            print("clock presenter heartbeat: %s" % cleanup_error, file=sys.stderr, flush=True)
                    active[0] = False
                    widget.destroy()

                dialog.connect("response", dismissed)
                dialog.show_all()

                def report_sound(error):
                    if error:
                        print("clock alert sound: %s" % error, file=sys.stderr, flush=True)
                        if dialog.get_visible():
                            dialog.format_secondary_text("Sound playback failed: " + error)
                    try:
                        command(root, "audio-result", error or "")
                    except Exception as state_error:
                        print("clock sound status: %s" % state_error, file=sys.stderr, flush=True)
                        if dialog.get_visible():
                            dialog.format_secondary_text("Could not save sound status: " + str(state_error))

                player, error = start_alert_sound()
                if player is None:
                    report_sound(error or "could not start paplay")
                else:
                    playing[0] = True
                    started = time.monotonic()

                    def check_sound():
                        done, error = poll_alert_sound(player, started, time.monotonic())
                        if done:
                            playing[0] = False
                            report_sound(error)
                        return not done

                    GLib.timeout_add(250, check_sound)
        except Exception as error:
            print("clock presenter: %s" % error, file=sys.stderr, flush=True)
        return True

    from gi.repository import GLib
    GLib.timeout_add_seconds(1, poll)
    Gtk.main()


def main():
    root = root_path()
    action = sys.argv[1]
    if action == "run":
        while True:
            command(root, "worker")
            time.sleep(1)
    elif action == "present":
        present(root)
    else:
        print(json.dumps(command(root, action, sys.argv[2] if len(sys.argv) > 2 else None)))


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        print("clock service: %s" % error, file=sys.stderr)
        sys.exit(1)
