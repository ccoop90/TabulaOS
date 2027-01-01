#!/usr/bin/python3
"""Keeps the alarms, timers and reminders of Tabula Chronos, and shows and sounds them.

`run` watches what is due and `present` shows it. They are programs of their own, so that alarms
ring whatever the shell does. `chronos-service.py` passes on what the user wants.
"""
import datetime
import fcntl
import hashlib
import json
import os
import re
import secrets
import stat
import subprocess
import sys
import time
from contextlib import contextmanager, suppress
from pathlib import Path

RING_SECONDS = 600  # Then an alert that nobody answers is silent, but stays on the screen.
REMINDER_SECONDS = 30  # A reminder is heard once, and keeps the screen on for this long.
SNOOZE_MINUTES = 10
LONGEST_TIMER = 7 * 86400
MOST = 50  # alarms, and timers
KEPT_RUNG = 300  # reminders that have rung, which the calendars may still name
TIMER_ACTIONS = ("start-timer", "stop-timer", "pause-timer", "go-on-timer", "add-to-timer")
SOUNDS = Path("/usr/share/sounds/freedesktop/stereo")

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


def next_alarm(alarm, now):
    """When an alarm rings next. One without days of the week rings only once."""
    hour, minute = map(int, alarm["time"].split(":"))
    today = local_date(now)
    # A later date is left from a time when the clock was ahead.
    rung = alarm.get("last_date") == today.isoformat()
    for offset in range(1 if rung else 0, 16):
        target = today + datetime.timedelta(days=offset)
        if alarm["days"] and target.weekday() not in alarm["days"]:
            continue
        if alarm.get("skip") == target.isoformat():
            continue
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


def initial_alarm(alarm, now):
    local = time.localtime(now)
    today = local_date(now)
    if (alarm["time"] == "%02d:%02d" % (local.tm_hour, local.tm_min)
            and today.isoformat() not in (alarm.get("last_date"), alarm.get("skip"))
            and (not alarm["days"] or today.weekday() in alarm["days"])):
        return now
    return next_alarm(alarm, now)


def boot_clock():
    boot_id = Path("/proc/sys/kernel/random/boot_id").read_text(encoding="ascii").strip()
    return boot_id, time.clock_gettime(time.CLOCK_BOOTTIME)


def follow_zone(root):
    """Takes the time zone that Settings keeps, if it has one. Alarms then ring at their hour there."""
    with suppress(OSError, UnicodeError):
        zone = (root / "time-zone").read_text(encoding="ascii").strip()
        if (zone != os.environ.get("TZ") and re.fullmatch(r"[A-Za-z0-9_+-]+(/[A-Za-z0-9_+-]+)*", zone)
                and Path("/usr/share/zoneinfo", zone).is_file()):
            os.environ["TZ"] = zone
            time.tzset()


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


def reconcile_alarms(state, now, context):
    """Works the alarms out anew when the clock or the time zone has been changed."""
    previous = state.get("clock")
    changed = previous is not None and previous.get("zone") != context["zone"]
    same_boot = (previous is not None and context["boot_id"] is not None
                 and previous.get("boot_id") == context["boot_id"]
                 and previous.get("uptime") is not None and context["uptime"] is not None
                 and context["uptime"] >= previous["uptime"])
    if same_boot:
        elapsed_wall = now - previous["wall"]
        elapsed_boot = context["uptime"] - previous["uptime"]
        changed = changed or abs(elapsed_wall - elapsed_boot) > 5
    for alarm in state["alarms"]:
        # After a restart nothing tells whether the clock was ahead before. What is still to come
        # can be worked out again; what is overdue was missed and has to be shown.
        if alarm["on"] and (changed or not same_boot and alarm["due"] > now):
            alarm["due"] = initial_alarm(alarm, now)
    if changed or not same_boot:
        state["clock"] = context


def fresh_state():
    return {"alarms": [], "timers": [], "snoozed": [], "reminders": [], "rung": [], "pending": []}


def modern(state):
    """What Old Clock and earlier versions have saved, which was one daily alarm and one timer."""
    if "alarms" in state:
        return state
    new = fresh_state()
    if state.get("alarm"):
        alarm = {"id": "old", "time": state["alarm"], "days": list(range(7)), "label": "", "on": True,
                 "snooze": SNOOZE_MINUTES, "due": state.get("alarm_due") or 0}
        if state.get("alarm_last_value") == state["alarm"] and state.get("alarm_last_date"):
            alarm["last_date"] = state["alarm_last_date"]
        new["alarms"].append(alarm)
    if state.get("timer_due") is not None:
        new["timers"].append({"id": "old", "label": "", "length": 0, "due": state["timer_due"]})
    new["pending"] = [{"kind": "alarm", "text": text} for text in state.get("pending", [])]
    for name, old in (("clock", "alarm_clock"), ("alert_due", "alert_due"), ("audio_error", "audio_error")):
        if old in state:
            new[name] = state[old]
    return new


@contextmanager
def locked_state(root):
    root.mkdir(parents=True, exist_ok=True)
    with (root / "clock.lock").open("a+") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        path = root / "clock-service.json"
        if path.exists():
            saved = json.loads(path.read_text(encoding="utf-8"))
            before = json.dumps(saved, sort_keys=True)
            state = modern(saved)
        else:
            before, state = None, fresh_state()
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


def clock_face(value):
    """"19:30" as the shell writes it: "7:30 PM"."""
    hour, minute = map(int, value.split(":"))
    return "%d:%02d %s" % (hour % 12 or 12, minute, "AM" if hour < 12 else "PM")


def countdown(seconds, now, boot):
    """The end of a countdown. It follows the time since the phone was started, so setting the
    clock does not change it; only after a restart is the clock all there is to go by."""
    boot_id, uptime = boot
    return {"due": now + seconds, "boot": boot_id, "end": None if uptime is None else uptime + seconds}


def left(one, now, boot):
    boot_id, uptime = boot
    if boot_id is not None and one.get("boot") == boot_id and one.get("end") is not None:
        return one["end"] - uptime
    return one["due"] - now


def advance(state, now, context):
    """Moves everything that is due to what the presenter shows."""
    boot = (context["boot_id"], context["uptime"])
    due = []

    def ring(kind, text, moment, **more):
        state["pending"].append({"kind": kind, "text": text, **more})
        due.append(moment)
    for timer in list(state["timers"]):
        if "left" not in timer and left(timer, now, boot) <= 0:
            ring("timer", "Timer finished" + (": " + timer["label"] if timer["label"] else ""),
                 now + left(timer, now, boot), label=timer["label"])
            state["timers"].remove(timer)
    for one in list(state["snoozed"]):
        if left(one, now, boot) <= 0:
            ring(moment=now + left(one, now, boot), **one["alert"])
            state["snoozed"].remove(one)
    for alarm in state["alarms"]:
        if alarm["on"] and alarm["due"] <= now:
            ring("alarm", "%s \u00b7 %s" % (alarm["label"] or "Alarm", clock_face(alarm["time"])),
                 alarm["due"], snooze=alarm["snooze"])
            alarm["last_date"] = local_date(alarm["due"]).isoformat()
            alarm.pop("skip", None)
            if alarm["days"]:
                alarm["due"] = next_alarm(alarm, now)
                state["clock"] = context
            else:
                alarm["on"], alarm["due"] = False, None
    for one in list(state["reminders"]):
        if one["due"] <= now:
            ring("event", one["text"], one["due"], snooze=SNOOZE_MINUTES)
            state["reminders"].remove(one)
            state["rung"] = [*state["rung"], one["id"]][-KEPT_RUNG:]
    if due:
        state["alert_due"] = max(due)


def text_of(value, limit=100):
    return " ".join(str(value or "").split())[:limit]


def whole(value, least, most, what):
    if isinstance(value, bool) or not isinstance(value, int) or not least <= value <= most:
        raise ValueError("%s must be from %d to %d" % (what, least, most))
    return value


def find(entries, identifier):
    for one in entries:
        if one["id"] == identifier:
            return one
    raise ValueError("it is no longer there")


def set_alarm(state, wanted, now):
    if not valid_alarm(str(wanted.get("time"))):
        raise ValueError("enter a 24-hour time such as 07:30")
    days = sorted({whole(day, 0, 6, "a day of the week") for day in wanted.get("days") or []})
    snooze = whole(wanted.get("snooze", SNOOZE_MINUTES), 1, 60, "the minutes to snooze")
    known = [one for one in state["alarms"] if one["id"] == wanted.get("id")]
    if known:
        alarm = known[0]
        if alarm["time"] != wanted["time"]:
            # It may ring today again, at its new time.
            alarm.pop("last_date", None)
        alarm.pop("skip", None)
    else:
        if len(state["alarms"]) >= MOST:
            raise ValueError("there are %d alarms already" % MOST)
        alarm = {"id": wanted.get("id") or secrets.token_hex(4)}
        state["alarms"].append(alarm)
    alarm.update(time=wanted["time"], days=days, label=text_of(wanted.get("label")), snooze=snooze)
    switch_alarm(alarm, wanted.get("on", True), now)
    state["alarms"].sort(key=lambda one: one["time"])


def switch_alarm(alarm, on, now):
    alarm["on"] = bool(on)
    alarm["due"] = initial_alarm(alarm, now) if on else None


def set_reminders(state, wanted, now):
    """Takes what the calendars want to be reminded of. `quiet` has those that were already due
    when somebody entered them, so they are of no use."""
    state["rung"] = [*state["rung"], *(str(one) for one in wanted.get("quiet", []))][-KEPT_RUNG:]
    state["reminders"] = [
        {"id": str(one["id"]), "due": float(one["due"]), "text": text_of(one["text"], 300)}
        for one in wanted["reminders"] if one["id"] not in state["rung"]]


def change_timer(state, action, wanted, now, boot):
    if action == "start-timer":
        seconds = whole(wanted.get("seconds"), 1, LONGEST_TIMER, "the seconds of a timer")
        if len(state["timers"]) >= MOST:
            raise ValueError("there are %d timers already" % MOST)
        state["timers"].append({
            "id": wanted.get("id") or secrets.token_hex(4), "label": text_of(wanted.get("label")),
            "length": seconds, **countdown(seconds, now, boot)})
        return
    timer = find(state["timers"], wanted.get("id"))
    rest = timer["left"] if "left" in timer else max(0, left(timer, now, boot))
    if action == "stop-timer":
        state["timers"].remove(timer)
    elif action == "pause-timer":
        timer["left"] = rest
    elif action == "go-on-timer":
        if "left" in timer:
            del timer["left"]
            timer.update(countdown(rest, now, boot))
    elif action == "add-to-timer":
        more = whole(wanted.get("seconds"), 1, LONGEST_TIMER, "the seconds to add")
        rest = min(rest + more, LONGEST_TIMER)
        timer["length"] = max(timer["length"], int(rest + 0.999))
        if "left" in timer:
            timer["left"] = rest
        else:
            timer.update(countdown(rest, now, boot))


def snooze(state, count, now, boot):
    """Puts what is shown off for a while. A timer gets another minute."""
    shown, state["pending"] = state["pending"][:count], state["pending"][count:]
    for alert in shown:
        if alert["kind"] == "timer":
            state["timers"].append({
                "id": secrets.token_hex(4), "label": alert.get("label", ""), "length": 60,
                **countdown(60, now, boot)})
        else:
            state["snoozed"].append({
                "id": secrets.token_hex(4), "alert": alert,
                **countdown(60 * alert.get("snooze", SNOOZE_MINUTES), now, boot)})


def soonest(state, now, boot):
    """Seconds until the next of all that is waiting, or nothing."""
    waiting = [left(one, now, boot) for one in state["timers"] + state["snoozed"] if "left" not in one]
    waiting += [one["due"] - now for one in state["alarms"] if one["on"]]
    waiting += [one["due"] - now for one in state["reminders"]]
    return min(waiting, default=None)


def command(root, action, argument=None, now=None):
    follow_zone(root)
    with locked_state(root) as state:
        now = time.time() if now is None else now
        boot = boot_clock()
        if action in ("set-alarm", "switch-alarm", "skip-alarm", "delete-alarm"):
            # The worker may not have run since the clock or the time zone was changed.
            reconcile_alarms(state, now, clock_context(now))
            if action == "set-alarm":
                set_alarm(state, argument, now)
            else:
                alarm = find(state["alarms"], argument.get("id"))
                if action == "delete-alarm":
                    state["alarms"].remove(alarm)
                elif action == "switch-alarm":
                    alarm.pop("skip", None)
                    switch_alarm(alarm, argument.get("on"), now)
                elif alarm["on"] and alarm["days"]:
                    if argument.get("skip", True):
                        alarm["skip"] = local_date(alarm["due"]).isoformat()
                    else:
                        alarm.pop("skip", None)
                    alarm["due"] = next_alarm(alarm, now)
            state["clock"] = clock_context(now)
        elif action in TIMER_ACTIONS:
            change_timer(state, action, argument, now, boot)
        elif action == "set-reminders":
            set_reminders(state, argument, now)
        elif action == "worker":
            # Only alarms follow the time zone, which is a file to read.
            if any(one["on"] for one in state["alarms"]):
                context = clock_context(now)
                reconcile_alarms(state, now, context)
            else:
                state.pop("clock", None)
                context = {"boot_id": boot[0], "uptime": boot[1]}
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
        elif action == "snooze":
            snooze(state, int(argument or 1), now, boot)
        elif action == "unsnooze":
            state["snoozed"].remove(find(state["snoozed"], argument.get("id")))
        elif action != "status":
            raise ValueError("unknown clock command")
        result = {**state, "soonest": soonest(state, now, boot)}
    if action in ("worker", "presenter"):
        heartbeat(root, action).touch()
    for role in ("worker", "presenter"):
        try:
            result[role + "_seen"] = heartbeat(root, role).stat().st_mtime
        except FileNotFoundError:
            pass
    return result


def pause(state):
    """How long to sleep until the next look. What is due sooner than that is waited for exactly."""
    seconds = state.get("soonest")
    return 1 if seconds is None else min(1, max(0.005, seconds))


def heartbeat(root, role):
    digest = hashlib.sha256(os.fsencode(str(root.absolute()))).hexdigest()[:16]
    directory = Path("/dev/shm") / ("mobile-os-clock-%d-%s" % (os.getuid(), digest))
    directory.mkdir(mode=0o700, exist_ok=True)
    if directory.stat().st_uid != os.getuid() or directory.is_symlink():
        raise RuntimeError("unsafe clock heartbeat directory")
    return directory / role


def start_alert_sound(name):
    try:
        return subprocess.Popen(
            ["/usr/bin/paplay", str(SOUNDS / name)],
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
        """Keeps the sound going and looks for new alerts. Returns when to look again."""
        self.sound(now)
        state = command(self.root, "presenter")
        pending = state["pending"]
        if len(pending) > self.shown:
            new, self.shown = pending[self.shown:], len(pending)
            self.window.show("\n".join(dict.fromkeys(one["text"] for one in pending)), later(pending))
            # One that was due while the phone was off is only shown, as if it had already rung.
            late = max(0, time.time() - state.get("alert_due", time.time()))
            if late < RING_SECONDS:
                ask_screen("wake")
                # A reminder is heard once. An alarm must not fall silent because one comes.
                self.lasting = (self.ringing and self.lasting
                                or any(one["kind"] != "event" for one in new))
                self.ringing, self.next_sound = True, now
                self.until = now + (RING_SECONDS - late if self.lasting else REMINDER_SECONDS)
                self.error = "not played yet"
        # Soon after the scheduler has seen that something is due.
        return 0.25 if self.ringing else min(1, pause(state) + 0.02)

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
            self.player, error = start_alert_sound(
                "alarm-clock-elapsed.oga" if self.lasting else "complete.oga")
            if self.player is None:
                self.heard(error, now)

    def heard(self, error, now):
        """Lets the sound play again. Tells when it has begun to fail, or to work."""
        self.next_sound = now + 5 if error else now if self.lasting else self.until
        if error != self.error:
            self.error = error
            if error:
                complain("alert sound", error)
            self.window.note("Sound playback failed: " + error if error else "")
            command(self.root, "audio-result", error or "")

    def answered(self, answer="dismiss"):
        self.ringing = False
        self.window.close()
        try:
            if self.player is not None:
                self.player.kill()
                self.player.wait(timeout=1)
                self.player = None
        finally:
            # If this fails, `shown` still tells these alerts from newer ones.
            command(self.root, answer, self.shown)
            self.shown = 0


def later(pending):
    """What the button says that puts the alerts off."""
    minutes = {1 if one["kind"] == "timer" else one.get("snooze", SNOOZE_MINUTES) for one in pending}
    if all(one["kind"] == "timer" for one in pending):
        return "1 MORE MINUTE"
    return "SNOOZE" if len(minutes) > 1 else "SNOOZE %d MIN" % minutes.pop()


# Tabula's slates.
ALERT_STYLE = b"""
window { background: #17191e; border: 1px solid #d49a42; }
label { color: #eceae4; font-size: 20px; font-weight: bold; }
label.head, label.note { color: #a3a8b3; font-size: 13px; }
label.note { font-weight: normal; }
button { background: #2e323b; color: #eceae4; border: none; border-radius: 0; box-shadow: none;
         text-shadow: none; min-height: 72px; font-size: 14px; font-weight: bold; }
button.stop { background: #d49a42; color: #101114; }
button label { color: inherit; font-size: inherit; }
button:active { background: #262a33; color: #eceae4; }
"""


class AlertWindow:
    dialog = None
    attached = False

    def build(self):
        from gi.repository import Gdk, Gtk
        self.dialog = Gtk.Window(title="Chronos", type_hint=Gdk.WindowTypeHint.DIALOG,
                                 window_position=Gtk.WindowPosition.CENTER_ALWAYS, resizable=False)
        self.dialog.set_keep_above(True)
        # Its frame has a button that would hide it for good.
        self.dialog.set_decorated(False)
        # Someone who is typing must not answer it by accident.
        self.dialog.set_accept_focus(False)
        self.dialog.connect("delete-event", lambda *_: self.on_answer("dismiss") or True)
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=14, margin=20)

        def label(text, name=None):
            one = Gtk.Label(label=text, xalign=0, wrap=True, max_width_chars=26, width_chars=26)
            if name:
                one.get_style_context().add_class(name)
            box.pack_start(one, False, False, 0)
            return one
        label("TABULA CHRONOS", "head")
        self.text, self.trouble = label(""), label("", "note")
        self.trouble.set_no_show_all(True)
        buttons = Gtk.Box(spacing=8, homogeneous=True)
        self.later, stop = Gtk.Button(), Gtk.Button(label="STOP")
        stop.get_style_context().add_class("stop")
        for button, answer in ((self.later, "snooze"), (stop, "dismiss")):
            button.set_can_focus(False)
            button.connect("clicked", lambda _, answer: self.on_answer(answer), answer)
            buttons.pack_start(button, True, True, 0)
        box.pack_start(buttons, False, False, 0)
        self.dialog.add(box)
        self.attached = False

    def show(self, text, later):
        if self.dialog is None:
            self.build()
        self.text.set_text(text)
        self.later.set_label(later)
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
            self.trouble.set_text(text)
            self.trouble.set_visible(bool(text))

    def close(self):
        dialog, self.dialog = self.dialog, None
        if dialog is not None:
            dialog.destroy()


def present(root):
    import gi
    gi.require_version("Gdk", "3.0")
    gi.require_version("Gtk", "3.0")
    gi.require_version("GdkX11", "3.0")
    from gi.repository import Gdk, GLib, Gtk
    style = Gtk.CssProvider()
    style.load_from_data(ALERT_STYLE)
    Gtk.StyleContext.add_provider_for_screen(
        Gdk.Screen.get_default(), style, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION)
    window = AlertWindow()
    presenter = Presenter(root, window)

    def on_answer(answer):
        try:
            presenter.answered(answer)
        except Exception as error:
            complain("presenter", error)

    def step():
        wait = 1
        try:
            wait = presenter.step(time.monotonic())
            window.attach()
        except Exception as error:
            complain("presenter", error)
        GLib.timeout_add(round(wait * 1000), step)

    window.on_answer = on_answer
    step()
    Gtk.main()


def run(root):
    while True:
        wait = 1
        try:
            wait = pause(command(root, "worker"))
        except Exception as error:  # Whatever it is, the next alarm must ring.
            complain("scheduler", error)
        time.sleep(wait)


def main():
    root = root_path()
    action = sys.argv[1]
    if action in ("run", "present"):
        with alone(root, action):
            (run if action == "run" else present)(root)
    else:
        argument = sys.argv[2] if len(sys.argv) > 2 else None
        if argument and argument.startswith("{"):
            argument = json.loads(argument)
        print(json.dumps(command(root, action, argument)))


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        print("clock service: %s" % error, file=sys.stderr)
        sys.exit(1)
