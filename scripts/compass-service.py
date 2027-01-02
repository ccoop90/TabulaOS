#!/usr/bin/env python3
"""Tabula Compass's service: gets the live map, places and ways from servers, asks the modem where
the phone is, and speaks. It also gets whole regions for use without a connection.

Usage: compass-service.py FOLDER SHELL

Tiles of the live map (OpenFreeMap) are kept in FOLDER/tiles. Places come from Photon and Overpass,
ways from FOSSGIS' Valhalla, all with the data of OpenStreetMap. Maps of whole regions are made on the
phone, by the shell itself, from the extracts that Geofabrik offers. FOLDER keeps them as `<region>.map`. The shell writes one JSON object per line to standard
input and reads the same from standard output.

A position goes to the shell: not to a file, not to the log, and other programs are not
told of it. A server learns only what the shell asks it for. Live traffic (TomTom) gets the way that it
is asked about, and public transport (Transitous) where a journey begins and ends.

Indoors, satellites are faint. The receiver hears them all the same if it knows where they will be, which a
file says that Qualcomm offers to every phone. If the user agrees, beaconDB tells where the Wi-Fi networks
around the phone are.
"""
import collections
import contextlib
from datetime import datetime, timezone
from email.utils import parsedate_to_datetime
import gzip
import hashlib
import http.client
import json
import math
import os
from pathlib import Path
import queue
import re
import select
import shutil
import signal
import socket
import struct
import subprocess
import sys
import threading
import time
import unicodedata
import urllib.error
import urllib.parse
import urllib.request

LIBRARY = os.environ.get("TABULA_COMPASS_LIBRARY", "https://download.geofabrik.de/index-v1-nogeom.json")
# Sentences of a satellite receiver (NMEA 0183) from a file or a pipe instead of the modem.
RECEIVER = os.environ.get("TABULA_COMPASS_NMEA")
# The modem's helpers, whose qmi.py knows how its messages are written.
MODEM = os.environ.get("TABULA_MODEM", "/usr/local/lib/tabula-modem/bin")
TRAFFIC = os.environ.get("TABULA_COMPASS_TRAFFIC", "https://api.tomtom.com")
TRANSIT = os.environ.get("TABULA_COMPASS_TRANSIT", "https://api.transitous.org")
TILES = os.environ.get("TABULA_COMPASS_TILES", "https://tiles.openfreemap.org/planet")
PLACES = os.environ.get("TABULA_COMPASS_PLACES", "https://photon.komoot.io")
TAGS = os.environ.get("TABULA_COMPASS_TAGS", "https://overpass-api.de/api/interpreter")
WAYS = os.environ.get("TABULA_COMPASS_WAYS", "https://valhalla1.openstreetmap.de")
# Where the satellites will be in the next seven days, as the modem reads it.
ORBITS = os.environ.get("TABULA_COMPASS_ORBITS", "https://path1.xtracloud.net/xtra3Mgrbeji.bin")
ORBITS_AGE = 24 * 60 * 60
MAX_ORBITS = 200_000
NEARBY = os.environ.get("TABULA_COMPASS_NEARBY", "https://api.beacondb.net/v1/geolocate")
SENSORS = "/run/tabula-sensors/link"  # os/oneplus12/sensors
AGENT = {"User-Agent": "TabulaCompass/1.0"}
# Only Transitous wants to know whom to write to.
CONTACT = {"User-Agent": "TabulaCompass/1.0 (+https://github.com/ccoop90/TabulaOS)"}
TIMEOUT = 30
CHUNK = 256 * 1024
MAX_LIBRARY = 16 * 1024 * 1024
MAX_ANSWER = 16 * 1024 * 1024
# So many points of a way are sent at most.
MAX_POINTS = 3000
LIBRARY_AGE = 7 * 24 * 60 * 60
# The phone needs some room for everything else.
RESERVE = 500_000_000
# Making a map takes this many times the download in memory.
MEMORY = 9.5
REGION = re.compile(r"[a-z0-9][a-z0-9-]*(/[a-z0-9][a-z0-9-]*)*")
RESULTS = 60
# So much of the live map is kept, and until when.
TILE_ROOM = int(os.environ.get("TABULA_COMPASS_TILE_ROOM", 250_000_000))
TILE_AGE = 20 * 24 * 60 * 60
MAX_TILE = 8 * 1024 * 1024
LOADERS = 6
# Letters that are typed quickly one after the other are one question.
TYPING = 0.25
# The server for ways takes one question a second from each user.
PAUSE = 1.1
KINDS = {
    "fuel": '["amenity"="fuel"]', "charging": '["amenity"="charging_station"]',
    "food": '["amenity"~"^(restaurant|cafe|fast_food|bar|pub|ice_cream|biergarten|food_court)$"]',
    "parking": '["amenity"="parking"]', "shop": '["shop"]["shop"!~"^(no|vacant)$"]',
    "cash": '["amenity"~"^(bank|atm|bureau_de_change)$"]', "pharmacy": '["amenity"="pharmacy"]',
    "toilet": '["amenity"="toilets"]'}


class Problem(Exception):
    """Something to tell the user."""


class Stopped(Exception):
    pass


def log(message):
    print(f"Tabula Compass: {message}", file=sys.stderr, flush=True)


def explain(error):
    if isinstance(error, urllib.error.HTTPError):
        return f"The map library answered {error.code}."
    if isinstance(error, (urllib.error.URLError, TimeoutError, ConnectionError)):
        return "There is no connection to the map library."
    return str(error)


def metered():
    """Whether the connection may cost money, such as mobile data."""
    try:
        from gi.repository import Gio
        return Gio.NetworkMonitor.get_default().get_network_metered()
    except (ImportError, AttributeError) as error:
        log(f"cannot tell whether the connection is metered: {error}")
        return False


def fetch(url, limit):
    with urllib.request.urlopen(urllib.request.Request(url, headers=AGENT), timeout=TIMEOUT) as answer:
        data = answer.read(limit + 1)
    if len(data) > limit:
        raise Problem("The answer of the map library is too long.")
    return data


def fold(text):
    letters = unicodedata.normalize("NFKD", text.casefold())
    return "".join(letter for letter in letters if not unicodedata.combining(letter))


def free_memory():
    for line in Path("/proc/meminfo").read_text().splitlines():
        if line.startswith("MemAvailable:"):
            return int(line.split()[1]) * 1024
    return 0


def write(path, value):
    part = path.with_name(path.name + ".new")
    part.write_text(json.dumps(value))
    part.replace(path)


def read(path):
    try:
        return json.loads(path.read_text())
    except FileNotFoundError:
        return {}
    except (OSError, ValueError) as error:
        log(f"{path.name} is unreadable: {error}")
        return {}


# Maps

class Maps:
    def __init__(self, folder, shell, emit):
        self.folder, self.shell, self.emit = folder, shell, emit
        self.lock = threading.Lock()
        self.wake = threading.Condition(self.lock)
        self.waiting, self.current, self.stop = [], None, threading.Event()
        known = read(folder / "maps.json")
        self.known = {name: entry for name, entry in known.items() if isinstance(entry, dict)}
        self.regions = None
        threading.Thread(target=self.run, daemon=True).start()

    def file(self, region, end):
        return self.folder / (region.replace("/", "--") + end)

    def tell(self):
        with self.lock:
            busy = [self.current, *self.waiting]
            known = {**self.known}
        maps = []
        for region in {*known, *filter(None, busy)}:
            entry = known.get(region, {})
            path, part = self.file(region, ".map"), self.file(region, ".osm.pbf.part")
            if not (path.exists() or part.exists() or region in busy):
                continue
            maps.append({
                "id": region, "name": entry.get("name", region), "file": path.name if path.exists() else None,
                "date": entry.get("date", "") if path.exists() else "",
                "size": path.stat().st_size if path.exists() else 0,
                "part": part.stat().st_size if part.exists() else 0, "waiting": region in busy,
            })
        maps.sort(key=lambda entry: fold(entry["name"]))
        self.emit({"event": "maps", "maps": maps})

    def library(self):
        """All regions by id. The list is asked for once a week, and the last one serves without a connection."""
        if self.regions is None:
            path = self.folder / "library.json"
            kept = read(path)
            if not 0 <= time.time() - kept.get("when", 0) < LIBRARY_AGE:
                try:
                    regions = {}
                    for feature in json.loads(fetch(LIBRARY, MAX_LIBRARY))["features"]:
                        region = feature["properties"]
                        url = region.get("urls", {}).get("pbf", "")
                        if REGION.fullmatch(region["id"]) and url.startswith(("https://", "http://")):
                            name = re.sub(r"<[^>]*>", " ", region["name"])
                            regions[region["id"]] = {
                                "name": " ".join(name.split()), "within": region.get("parent") or "", "url": url}
                    if not regions:
                        raise Problem("The map library is empty.")
                    kept = {"when": time.time(), "regions": regions}
                    write(path, kept)
                except (OSError, KeyError, TypeError, AttributeError, ValueError, Problem) as error:
                    if not kept.get("regions"):
                        raise error if isinstance(error, (OSError, Problem)) else Problem(
                            "The map library gave an answer that cannot be read.")
                    log(f"the old list of maps is used: {error}")
            self.regions = kept["regions"]
        return self.regions

    def browse(self, within, words):
        regions = self.library()
        name = lambda region: regions[region]["name"] if region in regions else ""
        parts = {}
        for entry in regions.values():
            parts[entry["within"]] = parts.get(entry["within"], 0) + 1
        typed = fold(words).split()
        if typed:
            found = [region for region in regions
                     if all(word in fold(f"{name(region)} {name(regions[region]['within'])}") for word in typed)]
            found.sort(key=lambda region: (not fold(name(region)).startswith(typed[0]), fold(name(region))))
        else:
            # What lies in a region that is not in the list is shown at the top.
            inside = lambda entry: entry["within"] if entry["within"] in regions else ""
            found = sorted((region for region in regions if inside(regions[region]) == within),
                           key=lambda region: fold(name(region)))
            if within:
                found.insert(0, within)
        self.emit({
            "event": "library", "within": within, "words": words,
            "above": regions.get(within, {}).get("within", ""),
            "regions": [{"id": region, "name": name(region), "within": name(regions[region]["within"]),
                         "parts": parts.get(region, 0)} for region in found[:None if not typed else RESULTS]]})

    def offer(self, region):
        regions = self.library()
        if region not in regions:
            raise Problem("The map library does not have this region any more.")
        entry = regions[region]
        request = urllib.request.Request(entry["url"], headers=AGENT, method="HEAD")
        with urllib.request.urlopen(request, timeout=TIMEOUT) as answer:
            size, changed = int(answer.headers.get("Content-Length") or 0), answer.headers.get("Last-Modified")
        try:
            date = parsedate_to_datetime(changed).strftime("%Y-%m-%d")
        except (TypeError, ValueError):
            date = datetime.now(timezone.utc).strftime("%Y-%m-%d")
        return {**entry, "size": size, "date": date, "changed": changed}

    def refusal(self, offer, there=0):
        if offer["size"] * MEMORY > free_memory() * 0.85:
            return (f"{offer['size'] / 1e9:.1f} GB of data is too much for this phone to make a map from at the moment. "
                    "Choose a smaller region, or close some apps first.")
        need = offer["size"] * 2 - there + RESERVE
        if shutil.disk_usage(self.folder).free < need:
            return f"There is not enough free space. This needs {need / 1e9:.1f} GB."
        return ""

    def look(self, region):
        offer = self.offer(region)
        self.emit({"event": "region", "id": region, "size": offer["size"], "date": offer["date"],
                   "refusal": self.refusal(offer)})

    def add(self, region):
        with self.lock:
            if region != self.current and region not in self.waiting:
                self.waiting.append(region)
            self.wake.notify()

    def pause(self, region):
        with self.lock:
            if region in self.waiting:
                self.waiting.remove(region)
            if region == self.current:
                self.stop.set()

    def delete(self, region):
        self.pause(region)
        while self.current == region:
            time.sleep(0.02)
        for end in ".map", ".map.part", ".osm.pbf.part":
            self.file(region, end).unlink(missing_ok=True)
        self.know(region, None)

    def know(self, region, entry):
        with self.lock:
            if entry is None:
                self.known.pop(region, None)
            else:
                self.known[region] = {**self.known.get(region, {}), **entry}
            write(self.folder / "maps.json", self.known)

    def run(self):
        while True:
            with self.lock:
                while not self.waiting:
                    self.wake.wait()
                region = self.current = self.waiting.pop(0)
                self.stop.clear()
            problem = name = None
            try:
                self.tell()
                name = self.make(region)
            except Stopped:
                pass
            except (OSError, ValueError, Problem) as error:
                log(f"{region}: {error}")
                problem = explain(error)
            with self.lock:
                self.current = None
            self.tell()
            if problem:
                self.emit({"event": "problem", "message": problem})
            elif name:
                self.emit({"event": "got", "id": region, "name": name})

    def make(self, region):
        offer = self.offer(region)
        data = self.file(region, ".osm.pbf.part")
        there = data.stat().st_size if data.exists() else 0
        refusal = self.refusal(offer, there)
        if refusal:
            raise Problem(refusal)
        # A part only fits the same edition: the library changes every day.
        if there and self.known.get(region, {}).get("loading") != offer["changed"]:
            data.unlink()
        self.know(region, {"name": offer["name"], "loading": offer["changed"]})
        self.tell()
        expected = re.match(r"\s*([0-9a-fA-F]{32})\b", fetch(offer["url"] + ".md5", 4096).decode("ascii", "replace"))
        if not expected:
            raise Problem("The map library gives no checksum for this region.")
        self.load(region, offer, data)
        self.emit({"event": "progress", "id": region, "stage": "check", "done": 0, "size": 0})
        digest = hashlib.md5(usedforsecurity=False)
        with data.open("rb") as file:
            while block := file.read(CHUNK * 4):
                if self.stop.is_set():
                    raise Stopped
                digest.update(block)
        if digest.hexdigest() != expected[1].lower():
            data.unlink()
            raise Problem("The download was damaged or changed on the way. Try again.")
        part, path = self.file(region, ".map.part"), self.file(region, ".map")
        self.build(region, data, part, offer["name"])
        # The old map stays until the new one is whole.
        part.replace(path)
        data.unlink()
        self.know(region, {"date": offer["date"], "loading": None})
        return offer["name"]

    def load(self, region, offer, data):
        done = data.stat().st_size if data.exists() else 0
        if offer["size"] and done == offer["size"]:
            return
        headers = dict(AGENT)
        if done:
            headers["Range"] = f"bytes={done}-"
            if offer["changed"]:
                headers["If-Range"] = offer["changed"]
        with urllib.request.urlopen(urllib.request.Request(offer["url"], headers=headers), timeout=TIMEOUT) as answer:
            if answer.status != 206:
                done = 0
            size = done + int(answer.headers.get("Content-Length") or 0)
            shown = 0
            with data.open("ab" if done else "wb") as file:
                while block := answer.read(CHUNK):
                    if self.stop.is_set():
                        raise Stopped
                    file.write(block)
                    done += len(block)
                    if offer["size"] and done > offer["size"]:
                        raise Problem("The map library sends more than it announced.")
                    if time.monotonic() - shown > 0.5:
                        shown = time.monotonic()
                        self.emit({"event": "progress", "id": region, "stage": "load", "done": done, "size": size})
                file.flush()
                os.fsync(file.fileno())
        if done < size:
            raise ConnectionError("the connection ended early")

    def build(self, region, data, part, name):
        builder = subprocess.Popen(
            [self.shell, "--build-map", data, part, name], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
            stderr=subprocess.PIPE, text=True)
        try:
            # The phone stays usable, and if memory runs out, this is what has to go.
            os.setpriority(os.PRIO_PROCESS, builder.pid, 15)
            Path(f"/proc/{builder.pid}/oom_score_adj").write_text("900")
        except OSError as error:
            log(f"the map is made at full speed: {error}")
        ended = threading.Event()

        def watch():
            while not ended.wait(0.2):
                if self.stop.is_set():
                    builder.kill()
                    return

        threading.Thread(target=watch, daemon=True).start()
        try:
            for line in builder.stdout:
                if line.strip().isdigit():
                    self.emit({"event": "progress", "id": region, "stage": "build", "done": int(line), "size": 100})
            reason = builder.stderr.read().strip()
            code = builder.wait()
        finally:
            ended.set()
            builder.kill()
            builder.wait()
            builder.stdout.close()
            builder.stderr.close()
        if code:
            part.unlink(missing_ok=True)
            if self.stop.is_set():
                raise Stopped
            log(f"{region}: the map was not made ({code}): {reason}")
            if code == -signal.SIGKILL:
                raise Problem("There was not enough memory to make the map. Close some apps, or choose a smaller region.")
            raise Problem("The map could not be made from this data.")


# The live map

class Tiles:
    """Fetches the tiles that the map lacks. Only the last list of them counts."""

    def __init__(self, folder, emit):
        self.folder, self.emit = folder, emit
        self.lock = threading.Lock()
        self.wake = threading.Condition(self.lock)
        self.wanted, self.busy = collections.deque(), set()
        self.came = threading.Event()
        self.pattern = None
        self.connected = None
        self.fetched = 0
        self.asking = threading.Lock()
        self.near = threading.local()
        for _ in range(LOADERS):
            threading.Thread(target=self.run, daemon=True).start()
        threading.Thread(target=self.tell, daemon=True).start()
        threading.Thread(target=self.tidy, daemon=True).start()

    def file(self, tile):
        level, x, y = tile
        return self.folder / str(level) / str(x) / f"{y}.mvt"

    def want(self, tiles):
        good = []
        for level, x, y in tiles:
            if not (isinstance(level, int) and 0 <= level <= 14 and 0 <= x < 1 << level and 0 <= y < 1 << level):
                raise ValueError("no such tile")
            good.append((level, x, y))
        with self.lock:
            self.wanted = collections.deque(tile for tile in good if tile not in self.busy)
            self.wake.notify_all()

    def reached(self, connected):
        with self.lock:
            changed, self.connected = self.connected != connected, connected
        if changed:
            self.emit({"event": "online", "is": connected})

    def run(self):
        while True:
            with self.lock:
                while not self.wanted:
                    self.wake.wait()
                tile = self.wanted.popleft()
                self.busy.add(tile)
            try:
                self.load(tile)
                self.came.set()
                self.reached(True)
            except (OSError, http.client.HTTPException) as error:
                # The address would show the place.
                log(f"a tile did not come: {type(error).__name__}")
                self.near.line = None
                if isinstance(error, http.client.HTTPException) or not isinstance(error, Refused):
                    with self.lock:
                        # The others would not come either. The shell asks again in a while.
                        self.wanted.clear()
                    self.reached(False)
            except (KeyError, TypeError, ValueError, Problem) as error:
                log(f"a tile did not come: {type(error).__name__}")
            finally:
                with self.lock:
                    self.busy.discard(tile)

    def load(self, tile):
        path = self.file(tile)
        with contextlib.suppress(FileNotFoundError):
            if time.time() - path.stat().st_mtime < TILE_AGE:
                return
        for again in False, True:
            address = self.address(again)
            for name, number in zip(("{z}", "{x}", "{y}"), tile):
                address = address.replace(name, str(number))
            status, data = self.get(address)
            # The address of the world changes every week, and old ones go.
            if status != 404 or again:
                break
        if status in (204, 404):
            data = gzip.compress(b"")
        elif status != 200:
            raise Refused(f"the server of the map answered {status}")
        elif not data.startswith(b"\x1f\x8b"):
            data = gzip.compress(data, 1)
        path.parent.mkdir(parents=True, exist_ok=True)
        part = path.with_name(f"{path.name}.{threading.get_ident()}")
        try:
            part.write_bytes(data)
            part.replace(path)
        finally:
            part.unlink(missing_ok=True)
        with self.lock:
            self.fetched += 1
            full = self.fetched % 300 == 0
        if full:
            self.tidy()

    def address(self, again):
        """Where the tiles of this week's world are."""
        path = self.folder / "planet.json"
        before = self.pattern
        with self.asking:
            # Another thread may have asked in the meantime.
            if again and self.pattern == before:
                self.pattern = None
                path.unlink(missing_ok=True)
            if not self.pattern:
                kept = read(path)
                if not 0 <= time.time() - kept.get("when", 0) < 24 * 60 * 60:
                    try:
                        pattern = json.loads(fetch(TILES, MAX_ANSWER))["tiles"][0]
                        if not pattern.startswith(("https://", "http://")):
                            raise ValueError(pattern)
                        kept = {"when": time.time(), "tiles": pattern}
                        self.folder.mkdir(parents=True, exist_ok=True)
                        write(path, kept)
                    except OSError:
                        if not kept.get("tiles"):
                            raise
                self.pattern = kept["tiles"]
            return self.pattern

    def get(self, address):
        """Asks over a connection that stays, as there are many tiles and each is small."""
        parts = urllib.parse.urlsplit(address)
        for again in False, True:
            line = getattr(self.near, "line", None)
            fresh = not line or line[0] != (parts.scheme, parts.netloc)
            if fresh:
                kind = http.client.HTTPSConnection if parts.scheme == "https" else http.client.HTTPConnection
                line = self.near.line = (parts.scheme, parts.netloc), kind(parts.netloc, timeout=15)
            try:
                line[1].request("GET", parts.path, headers={**AGENT, "Accept-Encoding": "gzip"})
                answer = line[1].getresponse()
                data = answer.read(MAX_TILE + 1)
                if len(data) > MAX_TILE:
                    raise Problem("A tile is too large.")
                return answer.status, data
            except (OSError, http.client.HTTPException):
                line[1].close()
                self.near.line = None
                # The server closes a line that nobody has used for a while.
                if fresh or again:
                    raise

    def tell(self):
        """Says that tiles have come, but not for each of them."""
        while True:
            self.came.wait()
            time.sleep(0.12)
            self.came.clear()
            self.emit({"event": "tiles"})

    def tidy(self):
        """Lets the oldest tiles go if there are too many."""
        files = []
        for path in self.folder.glob("*/*/*"):
            with contextlib.suppress(OSError):
                file = path.stat()
                files.append((file.st_mtime, file.st_size, path))
        room = sum(size for _, size, _ in files)
        if room <= TILE_ROOM:
            return
        for _, size, path in sorted(files):
            path.unlink(missing_ok=True)
            room -= size
            if room <= TILE_ROOM * 0.8:
                break

    def forget(self):
        with self.lock:
            self.wanted.clear()
        shutil.rmtree(self.folder, ignore_errors=True)


class Refused(OSError):
    """The server is there, but it does not give this."""


# What only a connection knows

def asked(url, body=None, agent=AGENT):
    """The JSON that a server answers with."""
    headers = {**agent, "Accept": "application/json"}
    data = None
    if body is not None:
        data, headers["Content-Type"] = json.dumps(body).encode(), "application/json"
    with urllib.request.urlopen(urllib.request.Request(url, data=data, headers=headers), timeout=TIMEOUT) as answer:
        text = answer.read(MAX_ANSWER + 1)
    if len(text) > MAX_ANSWER:
        raise Problem("The answer is too long.")
    return json.loads(text)


def metres(a, b):
    east = math.radians(b[1] - a[1]) * math.cos(math.radians((a[0] + b[0]) / 2))
    return math.hypot(east, math.radians(b[0] - a[0])) * 6_371_000


def thinned(points):
    """Not more points than are needed to know the way again."""
    kept = [points[0]]
    for point in points[1:-1]:
        if metres(kept[-1], point) >= 12:
            kept.append(point)
    step = math.ceil(len(kept) / MAX_POINTS)
    return [*kept[::step], points[-1]]


def clock(text):
    """An ISO time in seconds since 1970."""
    return datetime.fromisoformat(text.replace("Z", "+00:00")).timestamp() if text else None


def iso(seconds):
    return datetime.fromtimestamp(seconds, timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def price(way, key, time=None):
    """How long a way takes at the moment, and where it is slow, in metres from its beginning."""
    points = thinned(way)
    ends = ":".join(f"{lat:.6f},{lon:.6f}" for lat, lon in (points[0], points[-1]))
    query = {"key": key, "traffic": "true", "sectionType": "traffic", "travelMode": "car"}
    if time:
        query["departAt"] = iso(time)
    answer = asked(
        f"{TRAFFIC}/routing/1/calculateRoute/{ends}/json?{urllib.parse.urlencode(query)}",
        {"supportingPoints": [{"latitude": lat, "longitude": lon} for lat, lon in points]})
    route = answer["routes"][0]
    there = [(point["latitude"], point["longitude"]) for leg in route["legs"] for point in leg.get("points", [])]
    far = [0.0]
    for a, b in zip(there, there[1:]):
        far.append(far[-1] + metres(a, b))
    length = sum(metres(a, b) for a, b in zip(way, way[1:]))
    # Their road is drawn a little differently from ours.
    scale = length / far[-1] if far[-1] else 1
    sections = []
    for section in route.get("sections", []):
        if section.get("sectionType") != "TRAFFIC":
            continue
        first, last = (min(max(section[name], 0), len(far) - 1) for name in ("startPointIndex", "endPointIndex"))
        closed = section.get("simpleCategory") == "ROAD_CLOSURE"
        sections.append({
            "from": round(far[first] * scale), "to": round(far[last] * scale),
            "delay": section.get("delayInSeconds", 0), "why": section.get("simpleCategory", "OTHER"),
            "level": 3 if closed else 2 if section.get("magnitudeOfDelay") == 3 else 1})
    return {"seconds": route["summary"]["travelTimeInSeconds"],
            "delay": route["summary"].get("trafficDelayInSeconds", 0), "sections": sections}


def line_points(geometry):
    """Google's way to write a line in letters."""
    points, place, scale, last = [], 0, 10 ** geometry.get("precision", 6), [0, 0]
    text = geometry.get("points", "")
    while place < len(text):
        for axis in 0, 1:
            shift = number = 0
            while True:
                byte = ord(text[place]) - 63
                place += 1
                number |= (byte & 0x1f) << shift
                shift += 5
                if byte < 0x20:
                    break
            last[axis] += ~(number >> 1) if number & 1 else number >> 1
        points.append([round(last[0] / scale, 6), round(last[1] / scale, 6)])
    return points


def stop(place):
    # The names of start and end are made up by the server.
    name = "" if place["name"] in ("START", "END") else place["name"]
    return {"name": name, "lat": place["lat"], "lon": place["lon"], "track": place.get("track") or ""}


def ride(leg):
    notes = [alert.get("headerText", "") for alert in leg.get("alerts", [])]
    colour = leg.get("routeColor") or ""
    return {
        "mode": leg["mode"], "line": leg.get("displayName") or leg.get("routeShortName") or "",
        "towards": leg.get("headsign") or "", "agency": leg.get("agencyName") or "",
        "from": stop(leg["from"]), "to": stop(leg["to"]),
        "start": clock(leg["startTime"]), "end": clock(leg["endTime"]),
        "late": round((clock(leg["startTime"]) - clock(leg.get("scheduledStartTime") or leg["startTime"])) / 60),
        "live": bool(leg.get("realTime")), "cancelled": bool(leg.get("cancelled")),
        "metres": leg.get("distance") or 0, "stops": len(leg.get("intermediateStops") or []) + 1,
        "colour": colour if re.fullmatch("[0-9a-fA-F]{6}", colour) else "",
        "notes": list(dict.fromkeys(filter(None, notes)))[:3], "points": line_points(leg.get("legGeometry") or {}),
    }


def transit(path, query):
    """An answer of Transitous. The version in the address changes with its server."""
    for version in "v6", "v5":
        try:
            return asked(f"{TRANSIT}/api/{version}/{path}?{urllib.parse.urlencode(query)}", agent=CONTACT)
        except urllib.error.HTTPError as error:
            if error.code != 404 or version == "v5":
                raise
            error.close()


def journeys(start, end, time, arrive):
    query = {
        "fromPlace": f"{start[0]:.6f},{start[1]:.6f}", "toPlace": f"{end[0]:.6f},{end[1]:.6f}",
        "arriveBy": "true" if arrive else "false", "numItineraries": 5, "maxPreTransitTime": 1500,
        "maxPostTransitTime": 1500}
    if time:
        query["time"] = iso(time)
    found = transit("plan", query)["itineraries"]
    return [{"start": clock(one["startTime"]), "end": clock(one["endTime"]), "changes": one["transfers"],
             "legs": [ride(leg) for leg in one["legs"]]} for one in found[:12]]


def departures(place):
    answer = transit("stoptimes", {"center": f"{place[0]:.6f},{place[1]:.6f}", "radius": 250, "n": 30})
    result = []
    for one in answer["stopTimes"]:
        here = one["place"]
        when = clock(here.get("departure") or here.get("scheduledDeparture"))
        if when:
            planned = clock(here.get("scheduledDeparture")) or when
            result.append({
                "line": one.get("displayName") or one.get("routeShortName") or "", "mode": one["mode"],
                "towards": one.get("headsign") or "", "at": when, "late": round((when - planned) / 60),
                "live": bool(one.get("realTime")), "cancelled": bool(one.get("cancelled") or one.get("tripCancelled")),
                "track": here.get("track") or "", "stop": here["name"]})
    return result


# Places and ways

def degrees_of(place):
    lat, lon = (float(number) for number in place)
    if not (abs(lat) <= 90 and abs(lon) <= 180):
        raise ValueError("no place on earth")
    return lat, lon


def find(words, at):
    lat, lon = degrees_of(at)
    query = {"q": words, "lat": lat, "lon": lon, "zoom": 12, "location_bias_scale": 0.3, "limit": 20, "lang": "en"}
    return asked(f"{PLACES}/api/?{urllib.parse.urlencode(query)}")["features"]


def address_of(at):
    lat, lon = degrees_of(at)
    query = {"lat": lat, "lon": lon, "radius": 0.2, "limit": 1, "lang": "en"}
    return next(iter(asked(f"{PLACES}/reverse?{urllib.parse.urlencode(query)}")["features"]), None)


def tagged(question):
    """What OpenStreetMap itself says, from Overpass."""
    data = urllib.parse.urlencode({"data": f"[out:json][timeout:20];{question}"}).encode()
    with urllib.request.urlopen(urllib.request.Request(TAGS, data=data, headers=AGENT), timeout=TIMEOUT) as answer:
        text = answer.read(MAX_ANSWER + 1)
    if len(text) > MAX_ANSWER:
        raise Problem("The answer is too long.")
    return json.loads(text)["elements"]


def of_kind(kind, at, along):
    """Places of a kind, beside a line or around a spot: near first, and farther away if there are few."""
    tags = KINDS[kind]
    if along:
        line = ",".join(f"{lat:.5f},{lon:.5f}" for lat, lon in map(degrees_of, along))
        return tagged(f"nwr(around:600,{line}){tags};out center tags 300;")
    lat, lon = degrees_of(at)
    found = []
    for reach in 1500, 8000, 40000:
        found = tagged(f"nwr(around:{reach},{lat:.5f},{lon:.5f}){tags};out center tags 400;")
        if len(found) >= 8:
            break
    # Only the nearest are of use.
    where = lambda one: (one.get("center") or one)
    found = [one for one in found if "lat" in where(one)]
    found.sort(key=lambda one: metres((lat, lon), (where(one)["lat"], where(one)["lon"])))
    return found[:RESULTS]


def facts_of(name, at):
    lat, lon = degrees_of(at)
    word = name.replace("\\", "\\\\").replace('"', '\\"').replace("\n", " ")
    found = tagged(f'nwr(around:60,{lat:.5f},{lon:.5f})["name"="{word}"];out tags 5;')
    # The one that says the most, if a shop is there twice.
    return max((one.get("tags", {}) for one in found), key=len, default={})


def signs(part):
    """Speed signs along a part of a way: points of its line, and kilometres per hour from there."""
    first, line = part
    answer = asked(f"{WAYS}/trace_attributes", {
        "encoded_polyline": line, "costing": "auto", "shape_match": "walk_or_snap", "units": "kilometers",
        "filters": {"action": "include", "attributes": ["edge.speed_limit", "edge.begin_shape_index"]}})
    found = []
    for edge in answer["edges"]:
        speed = edge.get("speed_limit")
        speed = speed if isinstance(speed, (int, float)) and speed < 250 else 0
        if not found or found[-1][1] != speed:
            found.append([edge["begin_shape_index"], speed])
    return first, found


class Pace:
    """Keeps to the pace that a server wants, whoever asks it."""

    def __init__(self, pause):
        self.pause, self.next, self.lock = pause, 0.0, threading.Lock()

    def wait(self):
        with self.lock:
            now = time.monotonic()
            turn = max(now, self.next)
            self.next = turn + self.pause
        time.sleep(turn - now)


class Asker:
    """Asks one server for the shell. What was asked before the last question does not count any more."""

    def __init__(self, emit, reached, wait=0.0, pace=None):
        self.emit, self.reached = emit, reached
        self.wait, self.pace = wait, pace or Pace(0)
        self.questions = queue.Queue()
        threading.Thread(target=self.run, daemon=True).start()

    def run(self):
        while True:
            request = self.questions.get()
            if self.wait:
                # More letters may follow.
                with contextlib.suppress(queue.Empty):
                    while True:
                        request = self.questions.get(timeout=self.wait)
            while not self.questions.empty():
                request = self.questions.get()
            self.answer(request)

    def answer(self, request):
        word = {"event": "word", "do": request["do"], "id": request.get("id")}
        try:
            for part in self.handle(request):
                self.emit({**word, **part})
                if not self.questions.empty():
                    return
            self.reached(True)
            return
        except urllib.error.HTTPError as error:
            with error, contextlib.suppress(OSError):
                text = error.read(4000)
            code = None
            if request["do"] == "ways":
                with contextlib.suppress(ValueError, TypeError, AttributeError, UnboundLocalError):
                    code = json.loads(text).get("error_code")
            # The address would show what was asked.
            log(f"{request['do']}: the server answered {error.code}")
            self.reached(True)
            if code:
                word["code"] = code
            else:
                word["message"] = "The server is busy. Try again in a minute." if error.code in (429, 502, 503, 504) \
                    else f"The server answered {error.code}."
        except (OSError, http.client.HTTPException) as error:
            log(f"{request['do']}: {type(error).__name__}")
            word["message"] = "There is no connection."
            self.reached(False)
        except (KeyError, IndexError, TypeError, ValueError, AttributeError, Problem) as error:
            log(f"{request['do']}: the answer cannot be read: {type(error).__name__}")
            word["message"] = "The answer cannot be read."
        if request["do"] == "find":
            word["words"] = request["words"]
        self.emit(word)

    def handle(self, request):
        action = request["do"]
        self.pace.wait()
        if action == "find":
            words = str(request["words"])
            yield {"words": words, "places": find(words, request["at"])}
        elif action == "here":
            yield {"place": address_of(request["at"])}
        elif action == "kind":
            yield {"places": of_kind(request["kind"], request.get("at"), request.get("along"))}
        elif action == "facts":
            yield {"tags": facts_of(str(request["name"]), request["at"])}
        elif action == "ways":
            yield {"answer": asked(f"{WAYS}/route", request["question"])}
        else:
            for number, part in enumerate(request["parts"]):
                if number:
                    self.pace.wait()
                first, found = signs(part)
                yield {"first": first, "limits": found}


# The position

def sentences(text):
    """The fields of each whole NMEA sentence, without its talker: GGA, RMC and so on."""
    for line in text.replace("\r", "\n").split("\n"):
        match = re.fullmatch(r"\s*\$([^*$]*)\*([0-9A-Fa-f]{2})\s*", line)
        if match:
            check = 0
            for byte in match[1].encode("ascii", "replace"):
                check ^= byte
            if check == int(match[2], 16):
                fields = match[1].split(",")
                yield [fields[0][2:], *fields[1:]]


def degrees(value, side):
    """"5213.123", "N": 52 degrees and 13.123 minutes."""
    number = float(value)
    whole = math.floor(number / 100)
    result = whole + (number - whole * 100) / 60
    return -result if side in "SW" else result


def read_fix(text):
    """The newest position in some sentences, or None while there is none. `clock` tells it from an old one."""
    fix = {}
    for fields in sentences(text):
        try:
            if fields[0] in ("GGA", "RMC"):
                fix["clock"] = fields[1]
            if fields[0] == "GGA":
                if fields[6] in ("", "0"):
                    return None
                fix.update(lat=degrees(fields[2], fields[3]), lon=degrees(fields[4], fields[5]))
                # Good receivers are off by about five metres at best.
                fix["accuracy"] = round(max(float(fields[8] or 4) * 5, 4), 1)
            elif fields[0] == "RMC":
                if fields[2] != "A":
                    return None
                fix.update(lat=degrees(fields[3], fields[4]), lon=degrees(fields[5], fields[6]))
                fix["speed"] = round(float(fields[7] or 0) * 1852 / 3600, 2)
                fix["heading"] = float(fields[8]) if fields[8] and fix["speed"] > 0.7 else None
        except (ValueError, IndexError):
            continue
    if "lat" not in fix or not (abs(fix["lat"]) <= 90 and abs(fix["lon"]) <= 180):
        return None
    return fix


class Satellites:
    """The receiver in a Qualcomm modem, asked over the modem's message network (QRTR).

    ModemManager only offers this receiver if the modem's location service is there when it starts,
    and on the OnePlus 12 that service comes later. The numbers are those of libqmi.
    """
    error = OSError
    CONTROL, NEW_SERVER, DEL_SERVER, NEW_LOOKUP = 0xFFFFFFFE, 4, 5, 10
    SERVICE, EVENTS, START, STOP, POSITION, TIME, LOCK = 16, 0x21, 0x22, 0x23, 0x24, 0x38, 0x3A
    KNOWN_ORBITS, PLACE, ORBITS = 0x37, 0x39, 0xA7
    PART = 1024  # bytes of the orbits at once
    WIFI = 3
    # Who is shut out: the network, or everybody, as it is when nobody uses it.
    NETWORK, EVERYBODY = 3, 4
    FINE, GOING_ON = 0, 1
    SESSION = 1
    # A receiver that says nothing for so many seconds has lost the satellites.
    FRESH = 4

    def __init__(self, port=None):
        if MODEM not in sys.path:
            sys.path.append(MODEM)
        import qmi
        self.qmi = qmi
        self.port = port or socket.socket(socket.AF_QIPCRTR, socket.SOCK_DGRAM)
        self.address = self.last = None
        self.sent, self.answers, self.came, self.locked, self.results = 0, {}, 0, None, {}
        self.gone = False
        try:
            # The directory also tells later if the service goes, such as when the modem starts anew.
            self.port.sendto(struct.pack("<5I", self.NEW_LOOKUP, self.SERVICE, 0, 0, 0),
                             (self.port.getsockname()[0], self.CONTROL))
            self.wait(lambda: self.address, 3, "the modem offers no location service")
            # Newer modems only answer a client that says what it is: 1 is the phone's own system.
            self.ask(self.EVENTS, qmi.field(1, "Q", 1), qmi.field(0x11, "I", 1))
            # The first position comes sooner if the receiver knows the time.
            self.ask(self.TIME, qmi.field(1, "Q", int(time.time() * 1000)), qmi.field(2, "I", 1000), needed=False)
            self.ask(self.LOCK, qmi.field(1, "I", self.NETWORK))
            self.wait(lambda: self.locked is not None, 5, "the receiver stays locked")
            try:
                self.ask(self.START, qmi.field(1, "B", self.SESSION), qmi.field(0x10, "I", 1),
                         qmi.field(0x12, "I", 1), qmi.field(0x13, "I", 1000))
            except OSError:
                self.ask(self.LOCK, qmi.field(1, "I", self.EVERYBODY), needed=False)
                raise
        except BaseException:
            self.port.close()
            raise

    def ask(self, message, *fields, needed=True):
        self.sent += 1
        number = self.sent
        self.port.sendto(self.qmi.encode(self.qmi.REQUEST, number, message, *fields), self.address)
        answer = self.wait(lambda: self.answers.pop(number, None), 5, f"no answer to message {message:#x}")
        if needed and self.qmi.number(answer.get(2), 2):
            raise OSError(f"message {message:#x} was refused with error {self.qmi.number(answer[2][2:], 2)}")

    def wait(self, ready, seconds, problem):
        end = time.monotonic() + seconds
        while not (found := ready()):
            left = end - time.monotonic()
            if left <= 0:
                raise OSError(problem)
            self.receive(left)
        return found

    def receive(self, seconds):
        """Takes one message, if one comes in time."""
        if not select.select([self.port], [], [], seconds)[0]:
            return False
        data, sender = self.port.recvfrom(65536)
        if sender[1] == self.CONTROL:
            event, service, _, node, port = struct.unpack("<5I", data[:20].ljust(20, b"\0"))
            if event == self.NEW_SERVER and service == self.SERVICE and port and not self.address:
                self.address = node, port
            elif event == self.DEL_SERVER and (node, port) == self.address:
                self.gone = True
        elif tuple(sender) == self.address:
            try:
                kind, number, message, fields = self.qmi.decode(data)
                if kind == self.qmi.RESPONSE:
                    self.answers[number] = fields
                elif kind == self.qmi.INDICATION and message == self.LOCK:
                    self.locked = self.qmi.number(fields.get(1))
                elif kind == self.qmi.INDICATION and message in (self.KNOWN_ORBITS, self.ORBITS):
                    self.results[message] = fields
                elif kind == self.qmi.INDICATION and message == self.POSITION:
                    if fix := self.fix(fields):
                        self.came = time.monotonic()
                        self.last = {**fix, "clock": self.came}
            except (ValueError, struct.error):
                log("a message of the modem cannot be read")
        return True

    def fix(self, fields):
        number = lambda key, layout: struct.unpack("<" + layout, fields[key])[0] if key in fields else None
        lat, lon, accuracy = number(0x10, "d"), number(0x11, "d"), number(0x12, "f")
        status = number(1, "I")
        # While it still searches, a place may be a guess that is kilometres off.
        if None in (lat, lon, accuracy) or status not in (self.FINE, self.GOING_ON) or not (
                abs(lat) <= 90 and abs(lon) <= 180 and 0 <= accuracy <= (1000 if status == self.FINE else 100)):
            return None
        fix = {"lat": lat, "lon": lon, "accuracy": round(max(accuracy, 4), 1)}
        speed, heading = number(0x18, "f"), number(0x20, "f")
        if speed is not None:
            fix["speed"] = round(speed, 2)
            fix["heading"] = round(heading, 1) if heading is not None and speed > 0.7 else None
        return fix

    def result(self, message, *fields):
        """Asks for something that is answered when it is done."""
        self.results.pop(message, None)
        self.ask(message, *fields)
        return self.wait(lambda: self.results.pop(message, None), 5, f"message {message:#x} was not carried out")

    def learn_orbits(self, data):
        """Tells the receiver where the satellites will be, unless it knows them for the next days."""
        known = self.result(self.KNOWN_ORBITS).get(0x10, b"")
        if len(known) == 10:
            begin, hours = struct.unpack("<QH", known)
            if begin <= time.time() + 3600 and begin + hours * 3600 > time.time() + 5 * ORBITS_AGE:
                return
        parts = [data[start:start + self.PART] for start in range(0, len(data), self.PART)]
        for number, part in enumerate(parts, 1):
            done = self.result(self.ORBITS, self.qmi.field(1, "I", len(data)), self.qmi.field(2, "H", len(parts)),
                               self.qmi.field(3, "H", number), self.qmi.field(4, f"H{len(part)}s", len(part), part))
            if problem := self.qmi.number(done.get(1, bytes(4))):
                raise OSError(f"part {number} of the orbits was refused with error {problem}")

    def learn_place(self, place):
        """Tells the receiver roughly where it is, so that it listens for the right satellites."""
        field = self.qmi.field
        self.ask(self.PLACE, field(0x10, "d", place["lat"]), field(0x11, "d", place["lon"]),
                 field(0x12, "f", max(place["accuracy"], 100)), field(0x13, "B", 95),
                 field(0x1B, "Q", int(time.time() * 1000)), field(0x1D, "I", self.WIFI), needed=False)

    def read(self):
        while self.receive(0):
            pass
        if self.gone:
            raise OSError("the modem's location service has gone")
        return dict(self.last) if self.last and time.monotonic() - self.came < self.FRESH else None

    def close(self):
        with contextlib.closing(self.port):
            try:
                self.ask(self.STOP, self.qmi.field(1, "B", self.SESSION))
            finally:
                self.ask(self.LOCK, self.qmi.field(1, "I", self.EVERYBODY))


def receiver():
    """The satellite receiver that this phone has."""
    if RECEIVER:
        return Receiver()
    try:
        return Satellites()
    except (ImportError, AttributeError, OSError) as error:
        log(f"ModemManager is asked for the position: {error}")
        return Modem()


class Modem:
    """A receiver that ModemManager looks after."""
    NAME, PATH = "org.freedesktop.ModemManager1", "/org/freedesktop/ModemManager1"
    LOCATION = "org.freedesktop.ModemManager1.Modem.Location"
    RAW, NMEA = 2, 4

    def __init__(self):
        from gi.repository import Gio, GLib
        self.glib = GLib
        self.error = GLib.Error
        self.bus = Gio.bus_get_sync(Gio.BusType.SYSTEM, None)
        self.flags = Gio.DBusCallFlags.NONE
        objects = self.call(self.PATH, "org.freedesktop.DBus.ObjectManager", "GetManagedObjects")[0]
        self.path = before = None
        for path, interfaces in objects.items():
            location = interfaces.get(self.LOCATION)
            if location and location.get("Capabilities", 0) & (self.RAW | self.NMEA):
                self.path, before = path, location
        if self.path is None:
            raise Problem("No satellite receiver was found. Is the modem on?")
        self.before = (before.get("Enabled", 0), before.get("SignalsLocation", False))
        wanted = self.before[0] | before["Capabilities"] & (self.RAW | self.NMEA)
        # No signals: everybody on the system bus would see them.
        self.call(self.path, self.LOCATION, "Setup", GLib.Variant("(ub)", (wanted, False)))
        try:
            self.call(self.path, self.LOCATION, "SetGpsRefreshRate", GLib.Variant("(u)", (1,)))
        except GLib.Error as error:
            log(f"the receiver keeps its own pace: {error.message}")

    def call(self, path, interface, method, arguments=None):
        answer = self.bus.call_sync(self.NAME, path, interface, method, arguments, None, self.flags, 10_000, None)
        return answer.unpack() if answer else ()

    def read(self):
        location = self.call(self.path, self.LOCATION, "GetLocation")[0]
        fix = read_fix(location.get(self.NMEA) or "")
        raw = location.get(self.RAW)
        if fix is None and raw and "latitude" in raw and "longitude" in raw:
            fix = {"lat": raw["latitude"], "lon": raw["longitude"], "accuracy": 20.0, "clock": raw.get("utc-time")}
        return fix

    def close(self):
        enabled = self.before[0] & ~(self.RAW | self.NMEA)
        self.call(self.path, self.LOCATION, "Setup", self.glib.Variant("(ub)", (enabled, False)))


class Receiver:
    """Sentences from a file or a pipe."""
    error = OSError

    def __init__(self):
        self.handle = os.open(RECEIVER, os.O_RDONLY | os.O_NONBLOCK | os.O_CLOEXEC)
        self.text, self.last = "", None

    def read(self):
        try:
            while block := os.read(self.handle, 4096):
                self.text += block.decode("ascii", "replace")
        except BlockingIOError:
            pass
        whole, _, self.text = self.text.rpartition("\n")
        if whole:
            self.last = read_fix(whole)
        return self.last and dict(self.last)

    def close(self):
        os.close(self.handle)


class Facing:
    """Tells which way the phone points, while the position is wanted: from the sensor service of the phone."""

    def __init__(self, emit, wanted, place=SENSORS):
        self.emit, self.wanted, self.place = emit, wanted, place
        threading.Thread(target=self.run, daemon=True).start()

    def run(self):
        while True:
            self.wanted.wait()
            try:
                with socket.socket(socket.AF_UNIX) as link:
                    link.settimeout(0.5)
                    link.connect(self.place)
                    link.sendall(b"heading\n")
                    self.follow(link)
            except OSError:  # Other phones have no such service, and this one starts it after Home.
                pass
            if self.wanted.is_set():
                time.sleep(10)
            else:
                time.sleep(0.2)

    def follow(self, link):
        unread, told, at = b"", None, 0.0
        while self.wanted.is_set():
            try:
                news = link.recv(4096)
            except TimeoutError:
                continue
            if not news:
                return
            *lines, unread = (unread + news).split(b"\n")
            words = lines[-1].split() if lines else []
            if len(words) != 2 or words[0] != b"heading":
                continue
            heading, now = float(words[1]), time.monotonic()
            if now - at >= 0.1 and (told is None or abs((heading - told + 180) % 360 - 180) >= 3):
                told, at = heading, now
                self.emit({"event": "facing", "heading": heading})


class Orbits:
    """The file with the orbits of the satellites. It is the same for everybody."""

    def __init__(self, folder):
        self.file = folder / "orbits.bin"

    def age(self):
        try:
            return time.time() - self.file.stat().st_mtime
        except OSError:
            return math.inf

    def read(self):
        """The orbits, if they are still good."""
        with contextlib.suppress(OSError):
            if 0 <= self.age() < 5 * ORBITS_AGE:
                return self.file.read_bytes()
        return None

    def renew(self):
        """Gets today's file if there is none. Returns whether a new one came."""
        if 0 <= self.age() < ORBITS_AGE:
            return False
        data = fetch(ORBITS, MAX_ORBITS)
        if len(data) < 1000 or data[:1] != b"\1":
            raise ValueError("this is no file with orbits")
        part = self.file.with_suffix(".new")
        part.write_bytes(data)
        part.replace(self.file)
        return True


def networks():
    """The Wi-Fi networks around the phone that may be used to find it, as beaconDB wants them, the strongest first."""
    from gi.repository import Gio, GLib
    bus = Gio.bus_get_sync(Gio.BusType.SYSTEM, None)
    name, root = "org.freedesktop.NetworkManager", "/org/freedesktop/NetworkManager"

    def call(path, interface, method, arguments=None):
        answer = bus.call_sync(name, path, interface, method, arguments, None, Gio.DBusCallFlags.NO_AUTO_START, 10_000, None)
        return answer.unpack()

    def properties(path, interface):
        return call(path, "org.freedesktop.DBus.Properties", "GetAll", GLib.Variant("(s)", (interface,)))[0]
    found = []
    for device in properties(root, name)["Devices"]:
        if properties(device, f"{name}.Device")["DeviceType"] != 2:
            continue
        before = properties(device, f"{name}.Device.Wireless")["LastScan"]
        with contextlib.suppress(GLib.Error):  # It has just looked, or must not.
            call(device, f"{name}.Device.Wireless", "RequestScan", GLib.Variant("(a{sv})", ({},)))
            end = time.monotonic() + 8
            while time.monotonic() < end and properties(device, f"{name}.Device.Wireless")["LastScan"] == before:
                time.sleep(0.5)
        for point in call(device, f"{name}.Device.Wireless", "GetAllAccessPoints")[0]:
            with contextlib.suppress(GLib.Error):  # It is no longer heard.
                found.append(properties(point, f"{name}.AccessPoint"))
    return usable(found, time.clock_gettime(time.CLOCK_BOOTTIME))


def usable(points, now):
    """Leaves out networks that move about, are hidden, or whose owner does not want this."""
    found = {}
    for point in points:
        name, address = bytes(point["Ssid"]), point["HwAddress"].lower()
        if not name.strip(b"\0") or name.endswith(b"_nomap") or b"_optout" in name or now - point["LastSeen"] > 90:
            continue
        # Made up by a phone that shares its connection, or for everybody.
        if not re.fullmatch("[0-9a-f]{2}(:[0-9a-f]{2}){5}", address) or int(address[:2], 16) & 3:
            continue
        # NetworkManager counts -20 dBm as 100 and -90 as 30.
        found[address] = {"macAddress": address, "signalStrength": point["Strength"] - 120, "frequency": point["Frequency"]}
    return sorted(found.values(), key=lambda point: -point["signalStrength"])[:20]


class Nearby:
    """Where the Wi-Fi networks around the phone are."""

    def __init__(self):
        self.asked, self.place, self.since = set(), None, 0

    def find(self):
        """The place, or None if nobody knows it. Whoever stays where they are is not asked about again."""
        points = networks()
        if len(points) < 2:  # One alone could be used to follow its owner.
            return None
        now = {point["macAddress"] for point in points}
        if len(now & self.asked) * 2 > len(now | self.asked) and time.monotonic() - self.since < 1800:
            return self.place
        question = {"wifiAccessPoints": points, "considerIp": False, "fallbacks": {"ipf": False, "lacf": False}}
        try:
            answer = asked(NEARBY, question)
            place = {"lat": float(answer["location"]["lat"]), "lon": float(answer["location"]["lng"]),
                     "accuracy": round(max(float(answer["accuracy"]), 10), 1)}
            good = abs(place["lat"]) <= 90 and abs(place["lon"]) <= 180 and place["accuracy"] <= 5000
        except urllib.error.HTTPError as error:
            if error.code != 404:
                raise
            good = False  # Nobody has been here yet.
        self.asked, self.place, self.since = now, place if good else None, time.monotonic()
        return self.place


class Position:
    """Asks for the position once a second while it is wanted."""
    # Seconds without satellites until the networks are asked, and until those are looked at again.
    PATIENCE, LOOK = 5, 30

    def __init__(self, emit, folder):
        self.emit = emit
        self.orbits, self.nearby = Orbits(folder), Nearby()
        self.live = self.rough = False
        self.place, self.fixed = None, 0
        self.untaught, self.stirred = threading.Event(), threading.Event()
        self.wanted = threading.Event()
        threading.Thread(target=self.help, daemon=True).start()
        self.idle = threading.Event()
        self.idle.set()
        threading.Thread(target=self.run, daemon=True).start()

    def run(self):
        while True:
            self.wanted.wait()
            self.idle.clear()
            try:
                self.follow()
            finally:
                self.idle.set()

    def help(self):
        """Gets what the receiver needs, and where the phone is as long as the receiver cannot tell."""
        while True:
            self.wanted.wait()
            begun = time.monotonic()
            try:
                if self.live and self.orbits.renew():
                    self.untaught.set()
            except (OSError, Problem, ValueError, http.client.HTTPException) as error:
                log(f"no new orbits: {type(error).__name__}")
            while self.wanted.is_set() and time.monotonic() - begun < 3600:
                asks = self.rough and self.live and time.monotonic() - self.fixed > self.PATIENCE
                if asks:
                    try:
                        self.place = self.nearby.find()
                    except Exception as error:  # Whatever is missing, the satellites remain.
                        # Its words could name a network.
                        log(f"the networks nearby did not help: {type(error).__name__}")
                else:
                    self.place = None
                self.stirred.wait(self.LOOK if asks else 1)
                self.stirred.clear()
            self.place = None

    def teach(self, source, place):
        """Tells the receiver what makes it find the satellites sooner. Returns the place that it knows now."""
        try:
            if self.untaught.is_set():
                self.untaught.clear()
                if data := self.orbits.read():
                    source.learn_orbits(data)
            now = self.place
            if now and now != place:
                place = now
                source.learn_place(now)
        except (OSError, ValueError) as error:
            log(f"the receiver does not take help: {error}")
        return place

    def follow(self):
        source, told, last, taught, shown = None, None, None, None, 0
        while self.wanted.is_set():
            begun = time.monotonic()
            message = fix = None
            try:
                if source is None:
                    source = receiver()
                    taught = None
                    self.untaught.set()
                if hasattr(source, "learn_place"):
                    taught = self.teach(source, taught)
                fix = source.read()
                if fix is None:
                    message = "Waiting for the satellites. They are seen best outdoors."
                else:
                    self.fixed = time.monotonic()
                    told = None
                    if fix["clock"] != last:
                        last = fix.pop("clock")
                        self.emit({"event": "fix", **fix})
            except Problem as error:
                message = str(error)
            except ImportError as error:
                log(f"the modem cannot be asked: {error}")
                message = "The phone's satellite receiver cannot be asked."
            except Exception as error:
                # GLib's errors are only known once the modem has been reached for.
                kind = getattr(source, "error", OSError)
                if not isinstance(error, (kind, OSError)) and type(error).__name__ != "Error":
                    raise
                log(f"no position: {error}")
                source = None
                message = "The phone's satellite receiver does not answer."
            place = self.place
            if place and not fix:
                message = told = None
                if time.monotonic() - shown > 4:
                    shown = time.monotonic()
                    self.emit({"event": "fix", "rough": True, **place})
            if message and message != told:
                told = message
                self.emit({"event": "position", "message": message})
            pause = 1.0 if source else 5.0
            while self.wanted.is_set() and time.monotonic() - begun < pause:
                time.sleep(0.05)
        if source:
            try:
                source.close()
            except Exception as error:
                log(f"the receiver was not turned off: {error}")

    def set(self, on, live=False, rough=False):
        self.live, self.rough = live, rough
        if on:
            self.wanted.set()
        else:
            self.wanted.clear()
        self.stirred.set()

    def close(self):
        self.wanted.clear()
        self.idle.wait(5)


class Voice:
    """Speaks one sentence after the other, without a service on the network."""

    def __init__(self, emit):
        self.emit = emit
        self.words = queue.Queue()
        self.broken = False
        threading.Thread(target=self.run, daemon=True).start()

    def run(self):
        while True:
            words = self.words.get()
            while not self.words.empty():
                # Late directions are worse than none.
                words = self.words.get()
            try:
                # The words go in as input, so that none of them is an option.
                sound = subprocess.run(["espeak-ng", "-v", "en", "-s", "155", "--stdin", "--stdout"],
                                       input=words.encode(), capture_output=True, timeout=10, check=True).stdout
                subprocess.run(["paplay", "--property=media.role=navigation"], input=sound, capture_output=True,
                               timeout=30, check=True)
                self.broken = False
            except (OSError, subprocess.SubprocessError) as error:
                log(f"nothing was said: {error}")
                if not self.broken:
                    self.broken = True
                    self.emit({"event": "problem", "message": "Directions cannot be spoken at the moment. Watch the map."})


class Service:
    def __init__(self, folder, shell):
        folder.mkdir(parents=True, exist_ok=True)
        self.writing = threading.Lock()
        self.maps = Maps(folder, shell, self.emit)
        self.position = Position(self.emit, folder)
        Facing(self.emit, self.position.wanted)
        self.voice = Voice(self.emit)
        # The library can be slow, and nobody should wait for it to hear the next turn.
        self.errands = queue.Queue()
        threading.Thread(target=self.run_errands, daemon=True).start()
        self.tiles = Tiles(folder / "tiles", self.emit)
        reached = self.tiles.reached
        # Each server has its own line, so that a slow one does not hold up the others. Speed signs
        # must not push a question for a way aside, so they wait in another line.
        pace = Pace(PAUSE)
        self.askers = {
            "find": Asker(self.emit, reached, wait=TYPING), "here": Asker(self.emit, reached), "kind": Asker(self.emit, reached),
            "facts": Asker(self.emit, reached),
            "ways": Asker(self.emit, reached, pace=pace), "limits": Asker(self.emit, reached, pace=pace)}
        self.live = queue.Queue()
        threading.Thread(target=self.run_live, daemon=True).start()

    def emit(self, event):
        with self.writing:
            try:
                print(json.dumps(event), flush=True)
            except BrokenPipeError:
                # The shell has gone. The end of standard input stops the service.
                pass

    def run_errands(self):
        while True:
            request = self.errands.get()
            try:
                self.handle_errand(request)
            except (OSError, Problem) as error:
                log(str(error))
                self.emit({"event": "problem", "message": explain(error)})
            except (KeyError, TypeError, ValueError, AttributeError) as error:
                log(f"cannot handle {request['do']}: {error}")

    def run_live(self):
        """Traffic and public transport. What was asked before the last question does not count any more."""
        while True:
            request = self.live.get()
            while not self.live.empty():
                request = self.live.get()
            message = None
            try:
                self.handle_live(request)
            except urllib.error.HTTPError as error:
                with error, contextlib.suppress(OSError):
                    text = error.read(2000).decode("utf-8", "replace")
                # The address would show the key and the place.
                log(f"{request['do']}: the server answered {error.code}")
                if request["do"] != "price":
                    message = f"The public transport service answered {error.code}."
                elif error.code in (401, 403):
                    message = "TomTom does not accept this key."
                elif error.code == 429:
                    message = "TomTom's limit for this key is used up for now."
                elif "CANNOT_RESTORE" in text or error.code == 400:
                    message = "There is no live traffic for this way."
                else:
                    message = f"TomTom answered {error.code}."
            except (OSError, Problem) as error:
                log(f"{request['do']}: {type(error).__name__}")
                message = str(error) if isinstance(error, Problem) else "There is no connection."
            except (KeyError, IndexError, TypeError, ValueError, AttributeError) as error:
                log(f"{request['do']}: the answer cannot be read: {type(error).__name__}")
                message = "The answer cannot be read."
            if message:
                self.emit({"event": "silent", "do": request["do"], "id": request.get("id"), "message": message})

    def handle_live(self, request):
        action = request["do"]
        if action == "price":
            for number, way in enumerate(request["ways"]):
                found = price([tuple(point) for point in way], str(request["key"]), request.get("time"))
                self.emit({"event": "price", "id": request["id"], "way": number, **found})
                if not self.live.empty():
                    return
        elif action == "transit":
            found = journeys(request["from"], request["to"], request.get("time"), request.get("arrive") is True)
            self.emit({"event": "journeys", "id": request["id"], "journeys": found})
        else:
            self.emit({"event": "board", "id": request["id"], "departures": departures(request["at"])})

    def handle_errand(self, request):
        action = request["do"]
        if action == "library":
            self.maps.browse(str(request["within"]), str(request["words"]))
            return
        region = request["id"]
        if not REGION.fullmatch(region):
            raise ValueError(region)
        if action == "look":
            self.maps.look(region)
            return
        if action == "get":
            # The user has to agree before so much goes over mobile data.
            if not request.get("anyway") and metered():
                self.emit({"event": "metered", "request": request})
                return
            self.maps.add(region)
        elif action == "pause":
            self.maps.pause(region)
        else:
            self.maps.delete(region)
        self.maps.tell()

    def handle(self, request):
        action = request["do"]
        if action == "position":
            self.position.set(request["on"] is True, request.get("live") is True, request.get("rough") is True)
        elif action == "say":
            self.voice.words.put(str(request["words"]))
        elif action in ("library", "look", "get", "pause", "delete"):
            self.errands.put(request)
        elif action == "tiles":
            self.tiles.want(request["tiles"])
        elif action == "forget":
            self.tiles.forget()
        elif action in self.askers:
            self.askers[action].questions.put(request)
        elif action in ("price", "transit", "board"):
            self.live.put(request)
        else:
            raise ValueError(f"unknown request {action}")

    def run(self):
        self.maps.tell()
        try:
            for line in sys.stdin:
                try:
                    self.handle(json.loads(line))
                except (KeyError, TypeError, ValueError) as error:
                    log(f"cannot handle a request: {error}")
        finally:
            self.maps.stop.set()
            self.position.close()


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    Service(Path(sys.argv[1]), sys.argv[2]).run()
