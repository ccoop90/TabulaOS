#!/usr/bin/python3
"""Gives the phone's sensors to its programs, over the socket /run/tabula-sensors/link.

A program sends one word and stays connected for as long as it wants the sensor:
    ear        while a call is held to the ear: the screen goes dark and deaf to touches when something
               is near it, and comes back when that is gone. Answers "near" and "away".
    heading    answers "heading 123.4", the degrees clockwise from magnetic north that the phone points to
    light      answers "light 120.5", in lux
or "automatic on", "automatic off" or "automatic", which answers "automatic on" or "automatic off":
whether the brightness of the screen follows the light.

A sensor runs only while somebody needs it. The screen's brightness belongs to three: native-init.c, which sets
it to 0 when the power button turns the screen off, the slider in Settings, and this.
"""
import fcntl
import math
import os
from pathlib import Path
import select
import signal
import socket
import statistics
import struct
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import sensor_link

FOLDER = Path(os.environ.get("TABULA_SENSORS_RUN", "/run/tabula-sensors"))
STATE = Path(os.environ.get("TABULA_SENSORS_STATE", "/var/lib/tabula-sensors/service"))
BACKLIGHT = Path(os.environ.get("TABULA_BACKLIGHT", "/sys/class/backlight/panel0-backlight"))
TOUCH = os.environ.get("TABULA_TOUCH", "/dev/input/tabula-touch")
EVIOCGRAB = 0x40044590
WORDS = ("ear", "heading", "light")
# How bright the screen is for how much light: (lux, share of the brightest).
CURVE = ((0, .03), (5, .10), (50, .22), (200, .35), (1000, .55), (5000, .85), (20000, 1))
DARKEST = .02
# The light sensor looks out of the back. When the phone lies on it, this little light says nothing.
COVERED, ON_ITS_BACK = 3, 8.5


def say(text):
    print(f"[{time.monotonic():.1f}] sensors: {text}", flush=True)


def heading(turn):
    """The degrees from north of where the phone points, from its turn as a quaternion (x, y, z, w).

    Flat in the hand that is its upper edge, and upright it is its back: half of each serves everywhere between.
    """
    x, y, z, w = turn[:4]
    # The world's east and north parts of the phone's own y and -z axes.
    east = 2 * (x * y - z * w) - 2 * (x * z + y * w)
    north = 1 - 2 * (x * x + z * z) - 2 * (y * z - x * w)
    return math.degrees(math.atan2(east, north)) % 360


def brightness_for(lux):
    at = math.log10(1 + max(0, lux))
    for (low, dark), (high, bright) in zip(CURVE, CURVE[1:]):
        if lux <= high:
            low, high = math.log10(1 + low), math.log10(1 + high)
            return dark + (bright - dark) * (at - low) / (high - low)
    return CURVE[-1][1]


class Screen:
    """The backlight, as this service changes it."""

    def __init__(self):
        self.most = int((BACKLIGHT / "max_brightness").read_text())
        self.lit = FOLDER / "brightness-before-ear"
        self.touch = None
        self.last = None  # what this service has set
        try:
            self.taste = min(3.0, max(.3, float((STATE / "taste").read_text())))
        except (OSError, ValueError):
            self.taste = 1.0
        self.goal = None
        if self.lit.exists():  # An earlier run of this ended while the screen was dark.
            self.write(int(self.lit.read_text() or 0) or self.most // 3)
            self.lit.unlink()

    def read(self):
        return int((BACKLIGHT / "brightness").read_text())

    def write(self, level):
        (BACKLIGHT / "brightness").write_text(f"{level}\n")

    @property
    def dark_for_ear(self):
        return self.touch is not None

    def near(self):
        level = self.read()
        if self.dark_for_ear or level <= 0:
            return
        try:
            touch = os.open(TOUCH, os.O_RDONLY | os.O_NONBLOCK | os.O_CLOEXEC)
        except OSError as error:
            return say(f"cannot open the touchscreen: {error}")
        try:
            fcntl.ioctl(touch, EVIOCGRAB, 1)
            self.lit.write_text(str(level))
            self.write(0)
        except OSError as error:  # The power button has turned the screen off.
            os.close(touch)
            return say(f"the screen stays as it is: {error}")
        self.touch = touch

    def away(self):
        if not self.dark_for_ear:
            return
        self.write(int(self.lit.read_text()))
        self.lit.unlink(missing_ok=True)
        os.close(self.touch)  # which also lets go of it
        self.touch = None

    def follow(self, lux):
        """Takes the brightness for this light as the goal, unless the change would hardly be seen."""
        now = self.read()
        if self.dark_for_ear or now <= 0:
            self.goal = None
            return
        fitting = brightness_for(lux)
        if self.last is None:
            self.last = now
        if self.goal is None and abs(now - self.last) > self.most / 200:
            # Somebody has moved the slider: from now on, this much brighter or darker.
            self.taste = min(3.0, max(.3, now / self.most / fitting))
            self.last = now
            try:
                STATE.mkdir(parents=True, exist_ok=True)
                (STATE / "taste").write_text(f"{self.taste:.3f}\n")
            except OSError as error:
                say(f"cannot keep the brightness that was chosen: {error}")
            return
        goal = round(self.most * min(1, max(DARKEST, fitting * self.taste)))
        if abs(goal - now) > .12 * now:
            self.goal = goal

    def step(self):
        """One step towards the goal. Whether there are more."""
        now = self.read()
        if self.goal is None or now <= 0 or self.dark_for_ear:
            self.goal = None
            return False
        if self.last is not None and abs(now - self.last) > self.most / 200:
            self.goal = None  # The slider is being moved.
            return False
        far = self.goal - now
        self.last = self.goal if abs(far) <= 3 else now + int(far / 6) + (1 if far > 0 else -1)
        self.write(self.last)
        if self.last == self.goal:
            self.goal = None
        return self.goal is not None


class Service:
    def __init__(self, sensors, screen):
        self.sensors, self.screen = sensors, screen
        self.clients = {}  # the connection: its word, or None
        self.running = {}  # the kind of sensor: how it was asked for
        self.again = {}  # when to look again for one that was not there
        self.lux, self.up = [], 0
        self.asleep = False
        FOLDER.mkdir(exist_ok=True)
        path = FOLDER / "link"
        path.unlink(missing_ok=True)
        self.door = socket.socket(socket.AF_UNIX)
        self.door.bind(str(path))
        if os.geteuid() == 0:
            import pwd
            os.chown(path, pwd.getpwnam(os.environ.get("TABULA_USER", "mobile")).pw_uid, -1)
        os.chmod(path, 0o600)
        self.door.listen(8)
        self.door.setblocking(False)

    @property
    def automatic(self):
        return (STATE / "automatic").exists()

    def set_automatic(self, on):
        STATE.mkdir(parents=True, exist_ok=True)
        if on:
            self.screen.last = self.screen.goal = None
            (STATE / "automatic").touch()
        else:
            (STATE / "automatic").unlink(missing_ok=True)

    def arrange(self):
        """Starts and stops sensors for what is wanted now."""
        words = set(self.clients.values())
        wanted = {}
        if "ear" in words:
            wanted["proximity"] = None
        if "heading" in words:
            wanted["rotv"] = 10
        if "light" in words or self.automatic and not self.asleep:
            wanted["ambient_light_rear"] = 2
            wanted["accel"] = 2
        for kind in [*self.running]:
            if kind not in wanted:
                self.sensors.stop(kind)
                del self.running[kind]
        for kind, rate in wanted.items():
            if kind in self.running:
                continue
            if kind not in self.sensors.ids:
                # They come up one after the other, some seconds after their processor.
                if time.monotonic() < self.again.get(kind, 0):
                    continue
                if not self.sensors.find(kind, 1):
                    say(f"there is no {kind} yet")
                    self.again[kind] = time.monotonic() + 10
                    continue
            self.sensors.follow(kind) if rate is None else self.sensors.stream(kind, rate)
            self.running[kind] = rate
        if "ear" not in words:
            self.screen.away()

    def tell(self, word, text):
        for client in [one for one, its in self.clients.items() if its == word]:
            try:
                client.send(f"{text}\n".encode())
            except BlockingIOError:
                pass  # It does not listen. The next one is as good.
            except OSError:
                self.leave(client)

    def leave(self, client):
        self.clients.pop(client, None)
        client.close()

    def sensed(self, kind, number, contents):
        try:
            parts = dict(sensor_link.fields(contents))
        except (ValueError, IndexError):
            return
        if kind == "proximity" and number == sensor_link.NEARNESS:
            near = parts.get(1) == 1
            if "ear" in self.clients.values():
                self.screen.near() if near else self.screen.away()
                self.tell("ear", "near" if near else "away")
            return
        if number != sensor_link.READING or not isinstance(parts.get(1), bytes):
            return
        values = sensor_link.floats(parts[1])
        if kind == "rotv" and len(values) >= 4:
            self.tell("heading", f"heading {heading(values):.1f}")
        elif kind == "accel" and len(values) >= 3:
            self.up = values[2]
        elif kind == "ambient_light_rear" and values:
            self.tell("light", f"light {values[0]:.1f}")
            if values[0] < COVERED and self.up > ON_ITS_BACK:
                self.lux.clear()
                return
            self.lux = self.lux[-4:] + [values[0]]
            if self.automatic and len(self.lux) >= 3:
                self.screen.follow(statistics.median(self.lux))

    def hear(self, client):
        try:
            words = client.recv(200).decode(errors="replace").split()
        except OSError:
            words = []
        if not words:
            return self.leave(client)
        if words[0] == "automatic":
            if len(words) > 1:
                self.set_automatic(words[1] == "on")
            try:
                client.send(f"automatic {'on' if self.automatic else 'off'}\n".encode())
            except OSError:
                self.leave(client)
        elif words[0] in WORDS:
            self.clients[client] = words[0]
        else:
            self.leave(client)

    def turn(self):
        """Waits for news and handles them."""
        moving = self.screen.goal is not None
        wait = .03 if moving else 1
        ready = select.select([self.door, self.sensors, *self.clients], [], [], wait)[0]
        if self.door in ready:
            client, _ = self.door.accept()
            client.setblocking(False)
            self.clients[client] = None
        for client in [one for one in self.clients if one in ready]:
            self.hear(client)
        if self.sensors in ready:
            kinds = {found: kind for kind, found in self.sensors.ids.items()}
            for sensor, number, contents in self.sensors.receive():
                if kinds.get(sensor) in self.running:
                    self.sensed(kinds[sensor], number, contents)
        if moving:
            self.screen.step()
        # Nobody sees how bright a dark screen would be.
        asleep = self.screen.read() <= 0 and not self.screen.dark_for_ear
        if asleep and not self.asleep:
            self.lux.clear()
        self.asleep = asleep
        self.arrange()

    def close(self):
        self.screen.away()
        for kind in self.running:
            self.sensors.stop(kind)


def main():
    FOLDER.mkdir(exist_ok=True)
    screen = Screen()
    sensors = sensor_link.Sensors(60)
    service = Service(sensors, screen)
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    say("ready")
    try:
        while True:
            service.turn()
    finally:
        service.close()


if __name__ == "__main__":
    main()
