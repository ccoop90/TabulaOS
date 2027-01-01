#!/usr/bin/env python3
"""Tabula Almanac's service: searches the knowledge packs and keeps them up to date.

Usage: almanac-service.py FOLDER

The packs are ZIM files from the Kiwix project, kept in FOLDER as `<pack>_<version>.zim`.
The shell writes one JSON object per line to standard input and reads the same from
standard output. The shell reads the articles itself.
"""
import hashlib
import json
import os
from pathlib import Path
import queue
import re
import shutil
import struct
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
import xml.etree.ElementTree as ElementTree

import xapian

CATALOG = os.environ.get("TABULA_ALMANAC_CATALOG", "https://library.kiwix.org/catalog/v2/entries")
ATOM = "{http://www.w3.org/2005/Atom}"
ACQUISITION = "http://opds-spec.org/acquisition/open-access"
TIMEOUT = 30
CHUNK = 256 * 1024
# The phone needs some room for everything else. An update needs it for the old and the new pack
# for a moment.
RESERVE = 500_000_000
MAX_CATALOG = 4 * 1024 * 1024
RESULTS = 25
VERSION = re.compile(r"_(\d{4}-\d{2}[a-z]?)\.zim$")
FILE = re.compile(r"([a-z-]+)_(\d{4}-\d{2}[a-z]?)\.zim")

# `names` are the pack's names in Kiwix's catalog, the current one first. The sizes are only
# shown until the catalog has given the real ones.
PACKS = (
    {"id": "wikipedia", "title": "Wikipedia, Simple English", "essential": True, "size": 1_095_000_000,
     "names": ["wikipedia_en-simple_all", "wikipedia_en_simple_all"], "flavour": "nopic",
     "about": "Every article of the Wikipedia in plain English, without pictures."},
    {"id": "wikivoyage", "title": "Wikivoyage", "essential": True, "size": 273_000_000,
     "names": ["wikivoyage_en_all"], "flavour": "nopic",
     "about": "Travel guides to the whole world, without pictures."},
    # Kiwix has withdrawn its later ones: 347 MB, most of it translated by machines, and a start
    # page that leads nowhere. This is the last good one of its own, kept by the Internet Archive.
    {"id": "wikem", "title": "WikEM emergency medicine", "essential": True, "size": 17_082_941,
     "fixed": {"version": "2020-06", "size": 17_082_941,
               "url": "https://archive.org/download/wikem_en_all_nopic_2020-06.zim/wikem_en_all_nopic_2020-06.zim",
               "sha256": "28169dc7a528320c96c4b332b2ad06d8d4bcd8637ec74f2a0ce5561392a27cd1"},
     "about": "Notes that emergency physicians write for each other. They do not replace a doctor. "
              "In an emergency, call for help first. This edition is from June 2020, and newer advice may differ."},
    {"id": "wikipedia-short", "title": "Wikipedia, introductions only", "essential": False, "size": 530_000_000,
     "names": ["wikipedia_en-simple_all", "wikipedia_en_simple_all"], "flavour": "mini",
     "about": "The beginning of every article of the Wikipedia in Simple English. Takes half the room."},
    {"id": "appropedia", "title": "Appropedia", "essential": False, "size": 582_000_000,
     "names": ["appropedia_en_all"], "flavour": "maxi",
     "about": "How to build and repair: water, energy, food, shelter."},
    {"id": "factbook", "title": "The World Factbook", "essential": False, "size": 407_000_000,
     "names": ["theworldfactbook_en_all"], "flavour": None,
     "about": "Facts about every country, from the edition of February 2026."},
    {"id": "medicines", "title": "NHS medicines A to Z", "essential": False, "size": 16_000_000,
     "names": ["nhs.uk_en_medicines"], "flavour": None,
     "about": "What common medicines do and how they are taken, from the British health service."},
)


class PackError(Exception):
    """Something to tell the user."""


def log(message):
    print(f"Tabula Almanac: {message}", file=sys.stderr, flush=True)


def explain(error):
    if isinstance(error, urllib.error.HTTPError):
        return f"The server answered {error.code}."
    if isinstance(error, (urllib.error.URLError, TimeoutError, ConnectionError)):
        return "There is no connection to the Kiwix library."
    return str(error)


# Searching

class Index:
    """One of the Xapian databases inside a ZIM file, read where it stands."""

    def __init__(self, handle, start):
        os.lseek(handle, start, os.SEEK_SET)
        # Xapian owns the handle from here on.
        self.database = xapian.Database(handle)
        values = dict(
            pair.rsplit(":", 1) for pair in self.database.get_metadata("valuesmap").decode().split(";") if ":" in pair)
        self.title = int(values.get("title", 0))
        self.target = int(values["targetPath"]) if "targetPath" in values else None
        # Early packs have no language here, and are searched word by word.
        language = self.database.get_metadata("language").decode()[:2]
        try:
            self.stemmer = xapian.Stem(language)
        except xapian.InvalidArgumentError:
            self.stemmer = xapian.Stem("none")

    def search(self, words, unfinished, limit):
        parser = xapian.QueryParser()
        parser.set_database(self.database)
        parser.set_stemmer(self.stemmer)
        titles = self.target is not None
        parser.set_stemming_strategy(parser.STEM_SOME if titles else parser.STEM_ALL)
        parser.set_default_op(xapian.Query.OP_AND)
        flags = parser.FLAG_CJK_NGRAM
        if unfinished:
            flags |= parser.FLAG_PARTIAL
        enquire = xapian.Enquire(self.database)
        enquire.set_query(parser.parse_query(words, flags))
        for match in enquire.get_mset(0, limit):
            document = match.document
            # "C/Water": the letter is the namespace. The page that a redirect leads to has none.
            path = document.get_data().decode("utf-8", "replace").split("/", 1)[-1]
            if self.target is not None and document.get_value(self.target):
                path = document.get_value(self.target).decode("utf-8", "replace")
            yield path, document.get_value(self.title).decode("utf-8", "replace")


class Pack:
    """A ZIM file, as far as searching needs it."""

    def __init__(self, path):
        self.handle = os.open(path, os.O_RDONLY | os.O_CLOEXEC)
        self.indexes = {}
        magic, _, _, _, self.entries, self.clusters, self.paths, _, self.cluster_list = self.read("<IHH16sIIQQQ", 0)
        if magic != 0x44D495A:
            raise ValueError("not a ZIM file")

    def __del__(self):
        if hasattr(self, "handle"):
            os.close(self.handle)

    def read(self, form, place):
        data = os.pread(self.handle, struct.calcsize(form), place)
        if len(data) != struct.calcsize(form):
            raise ValueError("the file ends too early")
        return struct.unpack(form, data)

    def find(self, wanted):
        """An entry's kind, target and title. `wanted` is its namespace and path."""
        low, high = 0, self.entries
        while low < high:
            middle = (low + high) // 2
            place, = self.read("<Q", self.paths + 8 * middle)
            entry = os.pread(self.handle, 4096, place)
            kind, _, space = struct.unpack_from("<HBc", entry)
            path, title, _ = entry[12 if kind == 0xffff else 16:].split(b"\0", 2)
            if space + path < wanted:
                low = middle + 1
            elif space + path > wanted:
                high = middle
            else:
                target = struct.unpack_from("<I" if kind == 0xffff else "<II", entry, 8)
                return kind, target, (title or path).decode("utf-8", "replace")
        return None

    def title(self, path):
        for space in b"C", b"A":
            entry = self.find(space + path.encode())
            if entry:
                return entry[2]
        return ""

    def index(self, name):
        """The named database, or None if the pack has none."""
        if name not in self.indexes:
            # Not tried again if it is damaged.
            self.indexes[name] = None
            self.indexes[name] = self.open_index(name)
        return self.indexes[name]

    def open_index(self, name):
        entry = self.find(b"X" + name.encode())
        if entry is None or entry[0] == 0xffff:
            return None
        cluster, blob = entry[1]
        if cluster >= self.clusters:
            raise ValueError("the index is outside the file")
        start, = self.read("<Q", self.cluster_list + 8 * cluster)
        info, = self.read("<B", start)
        if info & 0x0f not in (0, 1):
            # A compressed index cannot be searched in place.
            return None
        form = "<Q" if info & 0x10 else "<I"
        offset, = self.read(form, start + 1 + blob * struct.calcsize(form))
        # The database moves its handle, so it gets one of its own.
        handle = os.open(f"/proc/self/fd/{self.handle}", os.O_RDONLY | os.O_CLOEXEC)
        return Index(handle, start + 1 + offset)


class Finder:
    """Answers searches one after the other, leaving out those that are overtaken."""

    def __init__(self, service):
        self.service = service
        self.waiting = queue.Queue()
        self.packs = {}
        threading.Thread(target=self.run, daemon=True).start()

    def pack(self, path):
        if path not in self.packs:
            try:
                self.packs[path] = Pack(path)
            except (OSError, ValueError, struct.error) as error:
                log(f"{path.name}: {error}")
                self.packs[path] = None
        return self.packs[path]

    def run(self):
        while True:
            request = self.waiting.get()
            while not self.waiting.empty():
                request = self.waiting.get()
            files = self.service.files()
            self.packs = {path: pack for path, pack in self.packs.items() if path in files}
            self.service.emit({
                "event": "found", "words": request["words"],
                "titles": self.search(files, "title/xapian", request["words"], True),
            })
            if self.waiting.empty():
                self.service.emit({
                    "event": "found", "words": request["words"],
                    "texts": self.search(files, "fulltext/xapian", request["words"], False),
                })

    def search(self, files, name, words, unfinished):
        """The best results of every pack, in turn: scores of different packs do not compare."""
        lists = []
        for path in files:
            pack, results = self.pack(path), []
            try:
                index = pack and pack.index(name)
                seen = set()
                for where, match in index.search(words, unfinished, RESULTS) if index else ():
                    if where not in seen:
                        seen.add(where)
                        title = pack.title(where) or match
                        # Another name of the page, such as H2O for Water.
                        other = match if unfinished and match != title else ""
                        results.append({"file": path.name, "path": where, "title": title, "name": other})
            except (OSError, ValueError, struct.error, xapian.Error) as error:
                log(f"{path.name}: {name}: {error}")
            lists.append(results)
        if unfinished:
            # What the user typed in full stands above longer titles that contain it.
            for results in lists:
                for result in results:
                    names = [result["title"].casefold(), result["name"].casefold()]
                    typed = words.casefold()
                    result["rank"] = (typed not in names, not any(name.startswith(typed) for name in names))
                results.sort(key=lambda result: result.pop("rank"))
        return [results[place] for place in range(RESULTS) for results in lists if place < len(results)][:RESULTS * 2]


# Packs

def get(url, limit):
    request = urllib.request.Request(url, headers={"User-Agent": "TabulaAlmanac/1.0"})
    with urllib.request.urlopen(request, timeout=TIMEOUT) as answer:
        data = answer.read(limit + 1)
    if len(data) > limit:
        raise PackError("The answer of the Kiwix library is too long.")
    return data


def newest(feed, flavour):
    """The newest edition in a catalog feed: its version, size and address."""
    best = None
    for entry in ElementTree.fromstring(feed).iter(f"{ATOM}entry"):
        if flavour is not None and (entry.findtext(f"{ATOM}flavour") or "") != flavour:
            continue
        for link in entry.iter(f"{ATOM}link"):
            url = link.get("href", "").removesuffix(".meta4")
            version = VERSION.search(url)
            if link.get("rel") != ACQUISITION or not version or not url.startswith(("https://", "http://")):
                continue
            if best is None or version[1] > best["version"]:
                best = {"version": version[1], "size": int(link.get("length") or 0), "url": url}
    return best


def look_up(pack):
    if "fixed" in pack:
        return pack["fixed"]
    for name in pack["names"]:
        query = urllib.parse.urlencode({"name": name, "count": 50})
        found = newest(get(f"{CATALOG}?{query}", MAX_CATALOG), pack["flavour"])
        if found:
            return found
    return None


def checksum(offer):
    """The SHA-256 that the library publishes for a file. The file itself comes from a mirror."""
    if "sha256" in offer:
        return offer["sha256"]
    url = offer["url"]
    if url.startswith("http://") and not CATALOG.startswith("http://"):
        url = "https://" + url.removeprefix("http://")
    text = get(url + ".sha256", 4096).decode("ascii", "replace")
    found = re.match(r"\s*([0-9a-fA-F]{64})\b", text)
    if not found:
        raise PackError("The library gives no checksum for this pack.")
    return found[1].lower()


def metered():
    """Whether the connection may cost money, such as mobile data."""
    try:
        from gi.repository import Gio
        return Gio.NetworkMonitor.get_default().get_network_metered()
    except (ImportError, AttributeError) as error:
        log(f"cannot tell whether the connection is metered: {error}")
        return False


class Stopped(Exception):
    pass


class Library:
    def __init__(self, folder, service):
        self.folder, self.service = folder, service
        self.lock = threading.Lock()
        self.waiting = []
        self.stop = threading.Event()
        self.current = None
        self.wake = threading.Condition(self.lock)
        self.catalog = {"when": 0, "packs": {}}
        try:
            catalog = json.loads((folder / "catalog.json").read_text())
            if isinstance(catalog["packs"], dict):
                self.catalog = {"when": float(catalog["when"]), "packs": catalog["packs"]}
        except FileNotFoundError:
            pass
        except (OSError, ValueError, KeyError, TypeError) as error:
            log(f"the kept catalog is unreadable: {error}")
        threading.Thread(target=self.run, daemon=True).start()

    def installed(self):
        """Pack ids with the files that are there, the newest version last."""
        found = {}
        for path in sorted(self.folder.glob("*.zim")):
            match = FILE.fullmatch(path.name)
            if match:
                found.setdefault(match[1], []).append((match[2], path))
        return found

    def tell(self):
        installed, busy = self.installed(), [self.current, *self.waiting]
        packs = []
        for pack in PACKS:
            offer = pack.get("fixed") or self.catalog["packs"].get(pack["id"])
            version, path = installed.get(pack["id"], [(None, None)])[-1]
            part = next(iter(self.folder.glob(f"{pack['id']}_*.part")), None)
            # The library takes packs out for a while. The others can be fetched together without them.
            missing = self.catalog["when"] and not offer
            packs.append({
                "id": pack["id"], "title": pack["title"], "about": pack["about"], "essential": pack["essential"] and not missing,
                "version": version, "file": path.name if path else None,
                "installed": path.stat().st_size if path else 0,
                "offer": offer["version"] if offer else None,
                "size": offer["size"] if offer and offer["size"] else pack["size"],
                "part": part.stat().st_size if part else 0,
                "waiting": pack["id"] in busy,
            })
        own = [
            {"id": path.name, "title": path.stem, "file": path.name, "installed": path.stat().st_size}
            for path in sorted(self.folder.glob("*.zim"))
            if not (match := FILE.fullmatch(path.name)) or match[1] not in {pack["id"] for pack in PACKS}]
        self.service.emit({
            "event": "packs", "packs": packs, "own": own, "checked": self.catalog["when"]})

    def check(self):
        packs = {}
        for pack in PACKS:
            found = look_up(pack)
            if found:
                packs[pack["id"]] = found
        if all("sha256" in offer for offer in packs.values()):
            raise PackError("The Kiwix library offers none of the packs.")
        self.catalog = {"when": time.time(), "packs": packs}
        part = self.folder / "catalog.part"
        part.write_text(json.dumps(self.catalog))
        part.replace(self.folder / "catalog.json")

    def outdated(self):
        installed = self.installed()
        return [
            name for name, offer in self.catalog["packs"].items()
            if name in installed and offer["version"] > installed[name][-1][0]]

    def add(self, names):
        with self.lock:
            for name in names:
                if name != self.current and name not in self.waiting and any(pack["id"] == name for pack in PACKS):
                    self.waiting.append(name)
            self.wake.notify()

    def pause(self, name):
        with self.lock:
            if name in self.waiting:
                self.waiting.remove(name)
            if name == self.current:
                self.stop.set()

    def busy(self):
        with self.lock:
            return bool(self.current or self.waiting)

    def delete(self, name):
        self.pause(name)
        while self.current == name:
            time.sleep(0.02)
        paths = [*self.folder.glob(f"{name}_*.zim"), *self.folder.glob(f"{name}_*.part")]
        if any(pack["id"] == name for pack in PACKS):
            paths = [path for path in paths if FILE.fullmatch(path.name.removesuffix(".part"))]
        else:
            paths = [path for path in self.folder.glob("*.zim") if path.name == name]
        for path in paths:
            path.unlink()

    def run(self):
        while True:
            with self.lock:
                while not self.waiting:
                    self.wake.wait()
                name = self.current = self.waiting.pop(0)
                self.stop.clear()
            self.tell()
            problem = None
            try:
                self.fetch(name)
            except Stopped:
                pass
            except (OSError, PackError, ElementTree.ParseError, ValueError) as error:
                log(f"{name}: {error}")
                problem = explain(error)
            with self.lock:
                self.current = None
            if problem:
                self.service.emit({"event": "problem", "pack": name, "message": problem})
            self.tell()
            if not self.busy():
                self.service.emit({"event": "idle"})

    def make_room(self, size, there):
        if shutil.disk_usage(self.folder).free < size - there + RESERVE:
            raise PackError(f"There is not enough free space. This needs {(size + RESERVE) / 1e9:.1f} GB.")

    def fetch(self, name):
        offer = next((pack.get("fixed") for pack in PACKS if pack["id"] == name), None)
        if not offer and name not in self.catalog["packs"]:
            self.check()
        offer = offer or self.catalog["packs"].get(name)
        if not offer:
            raise PackError("The Kiwix library does not offer this pack at the moment.")
        installed = self.installed().get(name, [])
        if installed and installed[-1][0] >= offer["version"]:
            return
        target = self.folder / f"{name}_{offer['version']}.zim"
        part = target.with_name(target.name + ".part")
        for old in self.folder.glob(f"{name}_*.part"):
            if old != part and FILE.fullmatch(old.name.removesuffix(".part")):
                old.unlink()
        expected = checksum(offer)
        self.make_room(offer["size"], part.stat().st_size if part.exists() else 0)
        self.load(name, offer, part)
        self.service.emit({"event": "progress", "pack": name, "checking": True})
        digest = hashlib.sha256()
        with part.open("rb") as file:
            while data := file.read(CHUNK * 4):
                if self.stop.is_set():
                    raise Stopped
                digest.update(data)
        if digest.hexdigest() != expected:
            part.unlink()
            raise PackError("The download was damaged and has been thrown away. Try again.")
        part.replace(target)
        # The new one is safe, so the old one can go.
        for _, path in installed:
            path.unlink()
        self.service.emit({"event": "got", "pack": name, "file": target.name})

    def load(self, name, offer, part):
        done = part.stat().st_size if part.exists() else 0
        if offer["size"] and done == offer["size"]:
            return
        headers = {"User-Agent": "TabulaAlmanac/1.0"}
        if done:
            headers["Range"] = f"bytes={done}-"
        try:
            answer = urllib.request.urlopen(urllib.request.Request(offer["url"], headers=headers), timeout=TIMEOUT)
        except urllib.error.HTTPError as error:
            if error.code != 416:
                raise
            # There is nothing left to load, or the part does not belong to this file.
            return
        with answer:
            if answer.status != 206:
                done = 0
            size = done + int(answer.headers.get("Content-Length") or 0)
            shown = 0
            with part.open("ab" if done else "wb") as file:
                while data := answer.read(CHUNK):
                    if self.stop.is_set():
                        raise Stopped
                    file.write(data)
                    done += len(data)
                    if offer["size"] and done > offer["size"]:
                        raise PackError("The library sends more than it announced.")
                    if time.monotonic() - shown > 0.5:
                        shown = time.monotonic()
                        self.service.emit({"event": "progress", "pack": name, "done": done, "size": size})
                file.flush()
                os.fsync(file.fileno())
        if done < size:
            raise ConnectionError("the connection ended early")


class Service:
    def __init__(self, folder):
        folder.mkdir(parents=True, exist_ok=True)
        self.folder = folder
        self.writing = threading.Lock()
        self.library = Library(folder, self)
        self.finder = Finder(self)

    def files(self):
        installed = self.library.installed()
        order = [pack["id"] for pack in PACKS]
        chosen = [installed[name][-1][1] for name in order if name in installed]
        rest = [path for path in sorted(self.folder.glob("*.zim"))
                if not (match := FILE.fullmatch(path.name)) or match[1] not in order]
        return chosen + rest

    def emit(self, event):
        with self.writing:
            try:
                print(json.dumps(event), flush=True)
            except BrokenPipeError:
                # The shell has gone. The end of standard input stops the service.
                pass

    def handle(self, request):
        action = request["do"]
        if action == "search":
            self.finder.waiting.put({"words": str(request["words"])})
        elif action in ("get", "update"):
            # The user has to agree before a gigabyte goes over mobile data.
            if not request.get("anyway") and metered():
                self.emit({"event": "metered", "request": request})
                return
            self.library.add(request["packs"] if action == "get" else self.library.outdated())
        elif action in ("sync", "fetch"):
            # These run unasked, so they neither complain nor use mobile data.
            try:
                if not metered():
                    if action == "sync":
                        self.library.check()
                    if request.get("fetch", True):
                        self.library.add(self.library.outdated())
            except (OSError, PackError, ElementTree.ParseError, ValueError) as error:
                log(f"no check for updates: {error}")
        elif action == "check":
            self.library.check()
            self.emit({"event": "checked", "updates": len(self.library.outdated())})
        elif action == "pause":
            self.library.pause(request["pack"])
        elif action == "delete":
            self.library.delete(request["pack"])
        elif action != "tell":
            raise ValueError(f"Unknown request: {action}")
        if action != "search":
            self.library.tell()
            if action in ("sync", "fetch") and not self.library.busy():
                self.emit({"event": "idle"})

    def run(self):
        self.library.tell()
        for line in sys.stdin:
            try:
                request = json.loads(line)
                self.handle(request)
            except (OSError, PackError, ElementTree.ParseError) as error:
                log(str(error))
                self.emit({"event": "problem", "pack": None, "message": explain(error)})
            except (KeyError, TypeError, ValueError) as error:
                log(f"cannot handle {line!r}: {error}")


if __name__ == "__main__":
    Service(Path(sys.argv[1])).run()
