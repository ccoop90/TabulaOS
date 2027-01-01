#!/usr/bin/env python3
"""Checks TabulaOS on the phone without anyone touching it.

Taps every app on Home with a simulated finger, times how long each takes to
open and finish drawing and Home to come back, saves pictures, and checks the
panel and the network. It ends the run by pressing the power button.

native-session.sh starts it, as root, when Android arms a run with
tabula.selftest=1, or with a list of apps such as tabula.selftest=files,notes.
The results are in /var/log/tabula-self-test.log and /var/log/tabula-self-test/.
"""
import fcntl
import hashlib
import json
import os
from pathlib import Path
import random
import re
import signal
import statistics
import struct
import subprocess
import sys
import time
import urllib.request

os.environ["GDK_SCALE"] = "1"
import gi
gi.require_version("Gdk", "3.0")
gi.require_version("GdkPixbuf", "2.0")
from gi.repository import Gdk, GdkPixbuf

RESULTS = Path("/var/log/tabula-self-test")
DATA = Path("/home/mobile/.local/share/mobile-os-shell")
# Where the shell keeps its notes about open apps: the XDG_RUNTIME_DIR from native-session.sh.
NOTES = Path("/run/user/1000")
TOUCHSCREEN = "/dev/input/tabula-touch"
TRACING = Path("/sys/kernel/tracing")
PANEL_EVENTS = TRACING / "events/sde/sde_evtlog/enable"
# How long the picture must stay the same. Drawing is far slower in the emulator.
EMULATED = "tabula.qemu=1" in Path("/proc/cmdline").read_text()
STILL_SECONDS = 6 if EMULATED else 1.5
OPEN_SECONDS = 180 if EMULATED else 45

EV_SYN, EV_KEY, EV_ABS = 0, 1, 3
KEY_POWER, BTN_TOOL_FINGER, BTN_TOUCH = 116, 0x145, 0x14A
SLOT, X, Y, TRACKING_ID = 0x2F, 0x35, 0x36, 0x39

# Pixels on the 1440x3168 panel.
HOME_KEY = (952, 3090)
ALL_APPS = (720, 2880)
TILE_COLUMNS = (260, 720, 1180)
TILE_ROWS = (1334, 1560, 1790, 2016, 2246)
GNOME_SETTINGS = (720, 514)

# The order Home starts with; it then sorts by use. See HOME_APPS in main.rs.
APPS = ["courier", "browser", "camera", "photos", "maps", "music", "chronos",
        "weather", "files", "notes", "calculator", "settings", "almanac"]
# Pages of the shell itself.
BUILT_IN = {"courier", "music", "photos", "camera", "almanac", "browser", "maps", "chronos", "calculator"}


def report(message):
    print(f"[{time.monotonic():.1f}] {message}", flush=True)


def input_events(*events):
    events += ((EV_SYN, 0, 0),)
    return b"".join(struct.pack("llHHi", 0, 0, *event) for event in events)


class Finger:
    """Sends touches through the touchscreen's own device, as its driver does."""

    def __init__(self, width, height):
        self.device = os.open(TOUCHSCREEN, os.O_RDWR)
        self.scale = (self.maximum(X) / width, self.maximum(Y) / height)
        self.touch = 1000

    def maximum(self, axis):
        details = fcntl.ioctl(self.device, 0x80184540 + axis, bytes(24))
        return struct.unpack("6i", details)[2]

    def send(self, *events):
        os.write(self.device, input_events(*events))

    def place(self, x, y):
        return ((EV_ABS, X, round(x * self.scale[0])), (EV_ABS, Y, round(y * self.scale[1])))

    def press(self, x, y):
        self.touch += 1
        self.send((EV_ABS, SLOT, 0), (EV_ABS, TRACKING_ID, self.touch), (EV_KEY, BTN_TOUCH, 1),
                  (EV_KEY, BTN_TOOL_FINGER, 1), *self.place(x, y))

    def release(self):
        self.send((EV_ABS, SLOT, 0), (EV_ABS, TRACKING_ID, -1), (EV_KEY, BTN_TOUCH, 0),
                  (EV_KEY, BTN_TOOL_FINGER, 0))

    def tap(self, x, y):
        # A real finger rolls by a few pixels between landing and lifting.
        self.press(x, y)
        for step in range(1, 9):
            time.sleep(0.011)
            self.send(*self.place(x + step * 0.6 + random.uniform(-1, 1),
                                  y + step * 1.1 + random.uniform(-1, 1)))
        time.sleep(0.011)
        self.release()

    def drag(self, x, start, end):
        self.press(x, start)
        for step in range(1, 31):
            time.sleep(0.011)
            self.send(*self.place(x, start + (end - start) * step / 30))
        time.sleep(0.15)
        self.release()


def press_power():
    """Presses the power button in software; returns whether there is one."""
    for name in Path("/sys/class/input").glob("event*/device/name"):
        if name.read_text().strip() == "pmic_pwrkey":
            with open(f"/dev/input/{name.parts[-3]}", "wb", buffering=0) as button:
                button.write(input_events((EV_KEY, KEY_POWER, 1)))
                time.sleep(0.1)
                button.write(input_events((EV_KEY, KEY_POWER, 0)))
            return True
    return False


def screen():
    root = Gdk.get_default_root_window()
    return Gdk.pixbuf_get_from_window(root, 0, 0, root.get_width(), root.get_height())


def save(name, picture=None):
    picture = picture or screen()
    # Settings lists nearby networks, whose names are private: keep only its layout.
    shrink = 24 if name == "settings" else 2
    smaller = picture.scale_simple(picture.get_width() // shrink, picture.get_height() // shrink,
                                   GdkPixbuf.InterpType.BILINEAR)
    smaller.savev(str(RESULTS / f"{name}.png"), "png", [], [])


def settle(limit):
    """Waits until the screen stops changing; returns the last picture and when it changed.

    A screen that never stops, or is still empty at the end, changed at infinity.
    """
    start = changed = time.monotonic()
    previous = None
    while time.monotonic() - start < limit:
        picture = screen()
        # The clock and battery are above this line.
        pixels = picture.new_subpixbuf(0, 200, picture.get_width(), 2600).get_pixels()
        fingerprint = hashlib.md5(pixels).digest()
        if fingerprint != previous:
            previous, changed = fingerprint, time.monotonic()
        elif time.monotonic() - changed > STILL_SECONDS and len(set(pixels[::997])) > 4:
            return picture, changed
        time.sleep(0.1)
    return picture, float("inf")


def usage_order():
    try:
        counts = json.loads((DATA / "state" / "app-usage.txt").read_text())
    except (OSError, ValueError):
        counts = {}
    return sorted(APPS, key=lambda app: -counts.get(app, 0))


def chosen_apps():
    """The apps to open in this run. A wrong name must not end it."""
    wanted = os.environ.get("TABULA_SELF_TEST", "1")
    if wanted == "1":
        return APPS
    names = wanted.split(",")
    for name in names:
        if name not in APPS:
            report(f"{name}: SKIPPED, Home has no app of this name")
    return [name for name in names if name in APPS]


def go_home(finger):
    tapped = time.monotonic()
    finger.tap(*HOME_KEY)
    _, drawn = settle(30)
    report(f"home: back after {drawn - tapped:.1f} s")


def open_all_apps(finger):
    """Opens the app list, which is below the end of Home, and scrolls to its end.

    Returns how long the list took to appear.
    """
    finger.drag(720, 2500, 700)
    settle(30)
    tapped = time.monotonic()
    finger.tap(*ALL_APPS)
    _, drawn = settle(30)
    for _ in range(2):
        finger.drag(720, 2500, 700)
        settle(30)
    return drawn - tapped


def open_built_in(finger, app, tap):
    """Taps an app that is a page of the shell, so there is no window to wait for."""
    start = time.monotonic()
    finger.tap(*tap)
    picture, changed = settle(60)
    save(app, picture)
    report(f"{app}: built in, finished drawing after {changed - start:.1f} s")


def open_app(finger, app, tap):
    """Taps something that should open an app, and reports what happened."""
    start = time.monotonic()
    finger.tap(*tap)
    while not list(NOTES.glob(f"surface-*-{app}.activity")):
        if time.monotonic() - start > OPEN_SECONDS:
            save(app)
            report(f"{app}: DID NOT OPEN within {OPEN_SECONDS} s")
            return
        time.sleep(0.05)
    opened = time.monotonic() - start
    picture, changed = settle(60)
    save(app, picture)
    report(f"{app}: window after {opened:.1f} s, finished drawing after {changed - start:.1f} s")


def output(*command):
    result = subprocess.run(command, capture_output=True, text=True, timeout=40)
    return (result.stdout + result.stderr).strip()


def check_processor():
    speeds = []
    for policy in sorted(Path("/sys/devices/system/cpu/cpufreq").glob("policy*")):
        speed, limit = (int((policy / name).read_text()) / 1e6
                        for name in ("scaling_cur_freq", "cpuinfo_max_freq"))
        speeds.append(f"{speed:.1f} of {limit:.1f} GHz")
    report("processor: " + (", ".join(speeds) or "speed unknown"))


def check_panel(finger):
    """Times the pictures on their way to the panel while Home scrolls.

    The panel redraws itself in 8.3 ms. A picture that takes longer is torn.
    """
    problem = ""
    if not PANEL_EVENTS.exists():
        problem = output("mount", "-t", "tracefs", "nodev", str(TRACING))
    if not PANEL_EVENTS.exists():
        report(f"panel: the driver's timing is not available {problem}")
        return
    PANEL_EVENTS.write_text("1")
    for start, end in ((2500, 700), (700, 2500)) * 3:
        finger.drag(720, start, end)
        time.sleep(0.6)
    PANEL_EVENTS.write_text("0")
    started, sent = None, []
    for event in (TRACING / "trace").read_text(errors="replace").splitlines():
        moment = re.search(r" (\d+\.\d+): sde_evtlog: \S*?\|(\w+)", event)
        if moment and moment[2] == "sde_encoder_phys_cmd_wr_ptr_irq":
            started = float(moment[1])
        elif moment and started and moment[2] == "_sde_encoder_phys_signal_frame_done":
            sent.append((float(moment[1]) - started) * 1000)
            started = None
    if sent:
        report(f"panel: {len(sent)} pictures while scrolling, each sent in "
               f"{statistics.median(sent):.1f} ms, the slowest in {max(sent):.1f} ms")
    else:
        report("panel: the driver reported no pictures")


def check_network():
    # Names of nearby networks are private, so only count them.
    report("network: " + output("nmcli", "-t", "-f", "DEVICE,TYPE,STATE", "device").replace("\n", ", "))
    report("Wi-Fi state: " + output(
        "nmcli", "-g", "GENERAL.STATE,GENERAL.REASON", "device", "show", "wlan0").replace("\n", ", "))
    networks = output("nmcli", "-t", "-f", "ACTIVE,FREQ,SIGNAL,RATE,SECURITY",
                      "device", "wifi", "list", "--rescan", "yes").splitlines()
    report(f"Wi-Fi networks nearby: {len(networks)}; in use: "
           + (", ".join(network for network in networks if network.startswith("yes")) or "none"))
    try:
        with urllib.request.urlopen("https://api.zippopotam.us/us/97216", timeout=15) as answer:
            report(f"internet: answered with {answer.status}")
    except OSError as error:
        report(f"internet: {error}")


def shell_window():
    result = subprocess.run(["xdotool", "search", "--onlyvisible", "--class", "^mobile-os-shell$"],
                            capture_output=True, text=True)
    return result.stdout.split()


def run():
    RESULTS.mkdir(parents=True, exist_ok=True)
    for old in RESULTS.glob("*"):
        old.unlink()
    # A run that was cut off leaves these behind, and they would look like open apps.
    for old in NOTES.glob("surface-*.activity"):
        old.unlink(missing_ok=True)  # An app that is just ending removes its own.
    while not shell_window():
        time.sleep(0.5)
    settle(60)
    root = Gdk.get_default_root_window()
    finger = Finger(root.get_width(), root.get_height())
    save("home")
    report(f"home is ready, {root.get_width()}x{root.get_height()}")
    check_processor()
    check_panel(finger)
    settle(30)
    for app in chosen_apps():
        report(f"app list: drawn after {open_all_apps(finger):.1f} s")
        slot = usage_order().index(app)
        tile = (TILE_COLUMNS[slot % 3], TILE_ROWS[slot // 3])
        if app == "settings":
            # Tabula's own settings open first; GNOME's are a button in them.
            finger.tap(*tile)
            save("tabula-settings", settle(30)[0])
            tile = GNOME_SETTINGS
        if app in BUILT_IN:
            open_built_in(finger, app, tile)
        else:
            open_app(finger, app, tile)
        go_home(finger)
    save("home-after")
    check_network()
    save("home-end")


def main():
    try:
        run()
        report("finished")
    except Exception as error:  # Any failure must still end the run.
        report(f"stopped: {type(error).__name__}: {error}")
        raise
    finally:
        os.sync()
        if press_power():
            time.sleep(10)
            report("the power button did not end the run")
        subprocess.run(["pkill", "-TERM", "-x", "Xorg"], check=False)


if __name__ == "__main__":
    signal.signal(signal.SIGHUP, signal.SIG_IGN)
    sys.exit(main())
