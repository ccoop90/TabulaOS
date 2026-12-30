#!/usr/bin/env python3
"""Change the volume of sounds or of a phone call with the volume keys and show the level."""
import contextlib
import glob
import os
from pathlib import Path
import re
import select
import socket
import struct
import subprocess
import time

EVENT = struct.Struct("@llHHi")
VOLUME_DOWN, VOLUME_UP, POWER = 114, 115, 116
KEYS = {VOLUME_DOWN, VOLUME_UP, POWER}
STEP = 5
HOLD_DELAY, REPEAT_DELAY = 0.45, 0.12
RESCAN_DELAY = 5
SINK = "@DEFAULT_SINK@"
CALL_SOUND = "/run/tabula-audio/call"


def log(message):
    # The log may lie on a full storage, which must not end this.
    with contextlib.suppress(OSError):
        print(f"Volume keys: {message}", flush=True)


def device_keys(capabilities):
    """Decode the kernel's key bitmap: hexadecimal words, highest first."""
    bits = 0
    for word in capabilities.split():
        bits = bits << 64 | int(word, 16)
    return {code for code in KEYS if bits >> code & 1}


class VolumeKeys:
    """Turn held keys into volume steps. Power combinations are left alone."""

    def __init__(self):
        self.active = None
        self.next_step = None
        self.blocked = False

    def update(self, down, now):
        volume = down & {VOLUME_DOWN, VOLUME_UP}
        if not volume:
            self.active = None
            self.blocked = False
            return 0
        if POWER in down or len(volume) == 2:
            self.blocked = True
        if self.blocked:
            self.active = None
            return 0
        key, = volume
        if key != self.active:
            self.active = key
            self.next_step = now + HOLD_DELAY
        elif now < self.next_step:
            return 0
        else:
            self.next_step = now + REPEAT_DELAY
        return STEP if key == VOLUME_UP else -STEP

    def timeout(self, now):
        if self.active is None:
            return RESCAN_DELAY
        return max(0, self.next_step - now)


def pactl(*arguments):
    return subprocess.run(
        ["pactl", *arguments], env={**os.environ, "LC_ALL": "C"}, timeout=5,
        check=True, capture_output=True, text=True,
    ).stdout


def change_call_volume(step):
    """Asks the phone's sound program (call.c). Returns None if there is no call."""
    with socket.socket(socket.AF_UNIX, socket.SOCK_SEQPACKET) as link:
        link.settimeout(1)
        try:
            link.connect(CALL_SOUND)
            link.send(b"louder" if step > 0 else b"quieter")
            return int(link.recv(64))
        except (OSError, ValueError):
            return None


def change_volume(step):
    level = change_call_volume(step)
    if level is not None:
        return level
    match = re.search(r"(\d+)%", pactl("get-sink-volume", SINK))
    if match is None:
        raise ValueError("PulseAudio did not report a volume")
    level = max(0, min(100, int(match[1]) + step))
    pactl("set-sink-volume", SINK, f"{level}%")
    if step > 0:
        pactl("set-sink-mute", SINK, "0")
    return level


class Popup:
    def __init__(self):
        from gi.repository import Gio, GLib
        self.variant = GLib.Variant
        self.bus = Gio.bus_get_sync(Gio.BusType.SESSION)
        self.flags = Gio.DBusCallFlags.NONE

    def show(self, level):
        hints = {
            "value": self.variant("i", level),
            "urgency": self.variant("y", 0),
            "transient": self.variant("b", True),
            "x-dunst-stack-tag": self.variant("s", "tabula-volume"),
        }
        self.bus.call(
            "org.freedesktop.Notifications", "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications", "Notify",
            self.variant("(susssasa{sv}i)", (
                "Tabula Volume", 0, "", f"Volume {level}%", "", [], hints, 1500)),
            None, self.flags, 2000, None, None)


class Devices:
    """Read only the devices with volume or power keys, never the touchscreen."""

    def __init__(self, sys_root="/sys/class/input", dev_root="/dev/input"):
        self.sys_root, self.dev_root = Path(sys_root), Path(dev_root)
        self.files = {}
        self.held = {}
        self.failed = set()

    def scan(self):
        for entry in glob.glob(str(self.sys_root / "event*")):
            name = os.path.basename(entry)
            if name in self.files:
                continue
            try:
                keys = device_keys((Path(entry) / "device/capabilities/key").read_text())
                if not keys:
                    continue
                self.files[name] = os.open(self.dev_root / name, os.O_RDONLY | os.O_NONBLOCK)
                self.held[name] = set()
                self.failed.discard(name)
            except FileNotFoundError:
                continue
            except OSError as error:
                if name not in self.failed:
                    log(f"cannot read {name}: {error}")
                    self.failed.add(name)

    def read(self, timeout):
        """Yield the keys held down after each key event."""
        ready, _, _ = select.select(list(self.files.values()), [], [], timeout)
        for name, fd in list(self.files.items()):
            if fd not in ready:
                continue
            try:
                data = os.read(fd, EVENT.size * 64)
            except OSError:
                data = b""
            if not data:
                os.close(fd)
                del self.files[name], self.held[name]
                yield self.down()
                continue
            for _, _, kind, code, value in EVENT.iter_unpack(data):
                if kind == 1 and code in KEYS:
                    (self.held[name].add if value else self.held[name].discard)(code)
                    yield self.down()
                elif kind == 0 and code == 3:
                    # Events were lost, so a release may be missing.
                    self.held[name].clear()
                    yield self.down()

    def down(self):
        return set().union(*self.held.values())


def main():
    devices = Devices()
    keys = VolumeKeys()
    popup = None
    scanned = None
    while True:
        now = time.monotonic()
        if scanned is None or now - scanned >= RESCAN_DELAY:
            devices.scan()
            scanned = now
        steps = [keys.update(down, time.monotonic()) for down in devices.read(keys.timeout(now))]
        steps.append(keys.update(devices.down(), time.monotonic()))
        for step in filter(None, steps):
            try:
                level = change_volume(step)
            except (OSError, subprocess.SubprocessError, ValueError) as error:
                log(f"could not change the volume: {error}")
                continue
            try:
                popup = popup or Popup()
                popup.show(level)
            except Exception as error:
                log(f"could not show the volume: {error}")


if __name__ == "__main__":
    main()
