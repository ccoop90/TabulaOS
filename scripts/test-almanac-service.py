#!/usr/bin/env python3
"""Tests scripts/almanac-service.py against a pretended Kiwix library."""
import hashlib
import http.server
import importlib.util
import json
import os
from pathlib import Path
import queue
import struct
import subprocess
import sys
import tempfile
import threading
import time
import unittest

import xapian

SERVICE = Path(__file__).with_name("almanac-service.py")
spec = importlib.util.spec_from_file_location("almanac", SERVICE)
almanac = importlib.util.module_from_spec(spec)
spec.loader.exec_module(almanac)
WAIT = 15


def database(folder, kind, documents):
    """A Xapian database as libzim writes it into a pack."""
    path = str(folder / kind)
    writable = xapian.WritableDatabase(path + ".d", xapian.DB_CREATE_OR_OVERWRITE)
    generator = xapian.TermGenerator()
    generator.set_stemmer(xapian.Stem("en"))
    titles = kind == "title"
    generator.set_stemming_strategy(generator.STEM_SOME if titles else generator.STEM_ALL)
    writable.set_metadata("language", "eng")
    writable.set_metadata("valuesmap", "title:0;targetPath:1" if titles else "title:0;wordcount:1")
    for path_in_pack, title, text, target in documents:
        document = xapian.Document()
        document.set_data(f"C/{path_in_pack}")
        document.add_value(0, title)
        if titles and target:
            document.add_value(1, target)
        generator.set_document(document)
        generator.index_text(title if titles else text)
        writable.add_document(document)
    writable.commit()
    writable.compact(path, xapian.DBCOMPACT_SINGLE_FILE)
    writable.close()
    return Path(path).read_bytes()


def pack(documents):
    """The least of a ZIM file that can be searched."""
    with tempfile.TemporaryDirectory() as folder:
        blobs = [database(Path(folder), kind, documents) for kind in ("fulltext", "title")]
    names = [(b"C", path.encode(), title.encode(), 0) for path, title, _, _ in sorted(documents)]
    names += [(b"X", b"fulltext/xapian", b"", 0), (b"X", b"title/xapian", b"", 1)]
    entries = [
        struct.pack("<HBcIII", 0, 0, space, 0, 0, blob) + path + b"\0" + title + b"\0"
        for space, path, title, blob in names]
    paths = 80
    places, place = [], paths + 8 * len(entries) + 8
    cluster_list = paths + 8 * len(entries)
    for entry in entries:
        places.append(place)
        place += len(entry)
    offsets, offset = [], 4 * (len(blobs) + 1)
    for blob in blobs:
        offsets.append(offset)
        offset += len(blob)
    offsets.append(offset)
    header = struct.pack("<IHH16sIIQQQQIIQ", 0x44D495A, 6, 3, b"", len(entries), 1, paths, 0, cluster_list, 80, 0, 0, 0)
    return b"".join([
        header, *(struct.pack("<Q", value) for value in places), struct.pack("<Q", place), *entries,
        b"\x01", *(struct.pack("<I", value) for value in offsets), *blobs])


DOCUMENTS = [
    ("Water", "Water", "Boil water to purify it.", None),
    ("Water/Filter", "Water filter", "Charcoal removes dirt.", None),
    ("H2O", "H2O", "", "Water"),
    ("Strainer", "Strainer", "", "Water/Filter"),
    ("Boiling", "Boiling", "Liquid turns to gas when it boils.", None),
]


class Kiwix(http.server.BaseHTTPRequestHandler):
    """What the service needs of library.kiwix.org and download.kiwix.org."""

    def log_message(self, *_):
        pass

    def do_GET(self):
        server = self.server
        server.asked.append((self.path, self.headers.get("Range")))
        if server.broken:
            self.send_error(503)
            return
        if self.path.startswith("/catalog"):
            name = self.path.split("name=")[1].split("&")[0]
            body = server.feed(name)
        elif self.path.endswith(".sha256"):
            file = self.path.split("/")[-1].removesuffix(".sha256")
            body = f"{server.sums.get(file) or hashlib.sha256(server.files[file]).hexdigest()}  {file}\n".encode()
        else:
            data = server.files[self.path.split("/")[-1]]
            start = int((self.headers.get("Range") or "bytes=0-")[6:-1])
            self.send_response(206 if start else 200)
            self.send_header("Content-Length", str(len(data) - start))
            self.end_headers()
            for place in range(start, len(data), 4096):
                if server.cut and place - start >= server.cut:
                    server.cut = 0
                    self.wfile.flush()
                    self.connection.close()
                    return
                try:
                    self.wfile.write(data[place:place + 4096])
                except OSError:
                    return
                time.sleep(server.pause)
            return
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


class Library(http.server.ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self):
        super().__init__(("127.0.0.1", 0), Kiwix)
        self.files, self.sums, self.asked = {}, {}, []
        self.cut, self.pause, self.broken = 0, 0, False
        self.base = f"http://127.0.0.1:{self.server_port}"

    def handle_error(self, *_):
        pass

    def feed(self, name):
        entries = "".join(
            f"""<entry><id>urn:uuid:1</id><title>T</title><name>{name}</name><flavour>{file.split('_')[-2]}</flavour>
            <link rel="http://opds-spec.org/image/thumbnail" href="/x" type="image/png"/>
            <link rel="http://opds-spec.org/acquisition/open-access" type="application/x-zim"
              href="{self.base}/zim/{file}.meta4" length="{len(data)}"/></entry>"""
            for file, data in self.files.items() if file.startswith(name + "_"))
        return f'<?xml version="1.0"?><feed xmlns="http://www.w3.org/2005/Atom">{entries}</feed>'.encode()


class ServiceTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.pack = pack(DOCUMENTS)

    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.folder = Path(temporary.name) / "almanac"
        self.library = Library()
        threading.Thread(target=self.library.serve_forever, daemon=True).start()
        self.addCleanup(self.library.server_close)
        self.addCleanup(self.library.shutdown)

    def start(self):
        self.process = subprocess.Popen(
            [sys.executable, str(SERVICE), str(self.folder)], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            text=True, stderr=subprocess.DEVNULL,
            env=os.environ | {"TABULA_ALMANAC_CATALOG": self.library.base + "/catalog/v2/entries", "no_proxy": "*"})
        self.events = queue.Queue()
        reader = threading.Thread(
            target=lambda: [self.events.put(json.loads(line)) for line in self.process.stdout], daemon=True)
        reader.start()

        def stop():
            self.process.stdin.close()
            self.process.wait(WAIT)
            reader.join(WAIT)
            self.process.stdout.close()
        self.addCleanup(stop)

    def ask(self, **request):
        self.process.stdin.write(json.dumps(request) + "\n")
        self.process.stdin.flush()

    def wait(self, kind, fits=lambda event: True):
        deadline = time.monotonic() + WAIT
        while time.monotonic() < deadline:
            event = self.events.get(timeout=WAIT)
            if event["event"] == kind and fits(event):
                return event
        self.fail(f"no {kind}")

    def names(self):
        return sorted(path.name for path in self.folder.iterdir() if path.name != "catalog.json")

    def offer(self, version, data=None, name="wikivoyage_en_all_nopic"):
        self.library.files[f"{name}_{version}.zim"] = data or self.pack

    def install(self, version="2026-06", name="wikivoyage", data=None):
        self.folder.mkdir(exist_ok=True)
        (self.folder / f"{name}_{version}.zim").write_bytes(data or self.pack)

    def test_a_pack_is_fetched_checked_and_searched(self):
        self.offer("2026-06")
        self.offer("2026-09")
        self.offer("2026-12", name="wikivoyage_en_all_maxi")
        self.start()
        first = self.wait("packs")
        self.assertEqual([pack["version"] for pack in first["packs"]], [None] * len(almanac.PACKS))
        self.ask(do="get", packs=["wikivoyage"], anyway=True)
        self.assertEqual(self.wait("got")["file"], "wikivoyage_2026-09.zim")
        self.wait("idle")
        self.assertEqual(self.names(), ["wikivoyage_2026-09.zim"])
        # Only this one is in the library. WikEM comes from elsewhere.
        essential = [pack["id"] for pack in first["packs"] if pack["essential"]]
        self.assertEqual(essential, ["wikipedia", "wikivoyage", "wikem"])
        self.ask(do="tell")
        now = self.wait("packs", lambda event: event["checked"])
        self.assertEqual([pack["id"] for pack in now["packs"] if pack["essential"]], ["wikivoyage", "wikem"])
        self.ask(do="search", words="water")
        titles = self.wait("found", lambda event: "titles" in event)["titles"]
        self.assertEqual([result["path"] for result in titles], ["Water", "Water/Filter"])
        self.assertEqual(titles[0]["file"], "wikivoyage_2026-09.zim")

    def test_searches_find_unfinished_words_other_names_and_texts(self):
        self.install()
        self.start()
        for words, kind, expected in (
                ("wat fil", "titles", None), ("filt", "titles", ["Water/Filter"]), ("h2o", "titles", ["Water"]),
                ("strainer", "titles", ["Water/Filter"]),
                ("purifying", "texts", ["Water"]), ("boiled", "texts", ["Boiling", "Water"]),
                ('"unclosed AND (', "texts", None), ("zebra", "texts", [])):
            self.ask(do="search", words=words)
            found = self.wait("found", lambda event: kind in event and event["words"] == words)[kind]
            if expected is not None:
                self.assertEqual(sorted(result["path"] for result in found), expected, words)
            if words == "h2o":
                self.assertEqual((found[0]["title"], found[0]["name"]), ("Water", "H2O"))

    def test_an_update_replaces_the_old_pack_only_when_it_is_whole(self):
        self.install("2026-06")
        self.offer("2026-09")
        self.library.sums["wikivoyage_en_all_nopic_2026-09.zim"] = "0" * 64
        self.start()
        self.ask(do="check")
        self.assertEqual(self.wait("checked")["updates"], 1)
        self.ask(do="update", anyway=True)
        self.assertIn("damaged", self.wait("problem")["message"])
        self.assertEqual(self.names(), ["wikivoyage_2026-06.zim"])
        self.library.sums.clear()
        self.ask(do="update", anyway=True)
        self.wait("got")
        self.wait("idle")
        self.assertEqual(self.names(), ["wikivoyage_2026-09.zim"])
        self.ask(do="check")
        self.assertEqual(self.wait("checked")["updates"], 0)

    def test_a_download_goes_on_where_it_stopped(self):
        self.offer("2026-09")
        self.library.cut = len(self.pack) // 2
        self.start()
        self.ask(do="get", packs=["wikivoyage"], anyway=True)
        self.assertIn("no connection", self.wait("problem")["message"])
        there = (self.folder / "wikivoyage_2026-09.zim.part").stat().st_size
        self.assertGreater(there, 0)
        self.ask(do="get", packs=["wikivoyage"], anyway=True)
        self.wait("got")
        self.assertIn(f"bytes={there}-", [part for _, part in self.library.asked])
        self.assertEqual((self.folder / "wikivoyage_2026-09.zim").read_bytes(), self.pack)

    def test_pausing_and_deleting(self):
        self.offer("2026-09")
        self.library.pause = 0.05
        self.start()
        self.ask(do="get", packs=["wikivoyage"], anyway=True)
        self.wait("progress")
        self.ask(do="pause", pack="wikivoyage")
        self.wait("idle")
        self.assertEqual(self.names(), ["wikivoyage_2026-09.zim.part"])
        self.ask(do="delete", pack="wikivoyage")
        self.wait("packs", lambda event: not event["packs"][1]["part"])
        self.assertEqual(self.names(), [])

    def test_deleting_one_pack_leaves_the_others_and_foreign_files(self):
        for name in ("wikipedia", "wikipedia-short"):
            self.install(name=name)
        (self.folder / "my own.zim").write_bytes(self.pack)
        self.start()
        self.assertEqual([pack["id"] for pack in self.wait("packs")["own"]], ["my own.zim"])
        self.ask(do="delete", pack="wikipedia")
        self.wait("packs", lambda event: not event["packs"][0]["version"])
        self.assertEqual(self.names(), ["my own.zim", "wikipedia-short_2026-06.zim"])
        self.ask(do="delete", pack="../almanac/wikipedia-short_2026-06.zim")
        self.ask(do="delete", pack="my own.zim")
        self.wait("packs", lambda event: not event["own"])
        self.assertEqual(self.names(), ["wikipedia-short_2026-06.zim"])

    def test_no_connection_is_said_plainly_and_a_sync_stays_quiet(self):
        self.library.broken = True
        self.start()
        self.ask(do="sync")
        self.wait("idle")
        self.ask(do="check")
        self.assertEqual(self.wait("problem")["message"], "The server answered 503.")

    def test_a_sync_updates_what_is_there_and_adds_nothing(self):
        self.install("2026-06")
        self.offer("2026-09")
        self.offer("2026-09", name="wikem_en_all_nopic")
        self.start()
        self.ask(do="sync")
        self.wait("got")
        self.wait("idle")
        self.assertEqual(self.names(), ["wikivoyage_2026-09.zim"])

    def test_a_check_can_leave_the_fetching_for_later(self):
        self.install("2026-06")
        self.offer("2026-09")
        self.start()
        self.ask(do="sync", fetch=False)
        self.wait("idle")
        self.assertEqual(self.names(), ["wikivoyage_2026-06.zim"])
        self.ask(do="fetch")
        self.wait("got")
        self.wait("idle")
        self.assertEqual(self.names(), ["wikivoyage_2026-09.zim"])

    def test_mobile_data_is_left_alone_and_the_shell_is_told(self):
        original, almanac.metered = almanac.metered, lambda: True
        self.addCleanup(setattr, almanac, "metered", original)
        service, events = almanac.Service(self.folder), []
        service.emit = events.append
        service.library.check = lambda: self.fail("used mobile data")
        for action in ("sync", "fetch"):
            events.clear()
            service.handle({"do": action})
            self.assertEqual(events[-1], {"event": "idle"})

    def test_a_pack_has_to_fit_and_some_room_has_to_stay(self):
        library = almanac.Service(self.folder).library
        free = almanac.shutil.disk_usage(self.folder).free
        # What is loaded already needs no room again.
        library.make_room(free, almanac.RESERVE * 2)
        with self.assertRaisesRegex(almanac.PackError, "not enough free space"):
            library.make_room(free, 0)

    def test_an_edition_with_a_fixed_address_does_not_depend_on_the_library(self):
        pack = next(pack for pack in almanac.PACKS if pack["id"] == "wikem")
        fixed = pack["fixed"] | {
            "url": self.library.base + "/wikem_old.zim", "size": len(self.pack),
            "sha256": hashlib.sha256(self.pack).hexdigest()}
        self.library.files["wikem_old.zim"] = self.pack
        self.addCleanup(pack.update, fixed=pack["fixed"])
        pack["fixed"] = fixed
        self.addCleanup(setattr, almanac, "CATALOG", almanac.CATALOG)
        almanac.CATALOG = self.library.base + "/catalog/v2/entries"
        service, events = almanac.Service(self.folder), queue.Queue()
        service.emit = events.put
        service.handle({"do": "get", "packs": ["wikem"], "anyway": True})
        while (event := events.get(timeout=WAIT))["event"] != "idle":
            self.assertNotEqual(event["event"], "problem", event)
        self.assertEqual(self.names(), ["wikem_2020-06.zim"])
        # It alone is no sign that the library still has the packs.
        self.library.files.clear()
        with self.assertRaises(almanac.PackError):
            service.library.check()

    def test_broken_packs_do_not_stop_a_search(self):
        self.install()
        self.install(name="wikem", data=b"nonsense" * 100)
        self.install(name="factbook", data=self.pack[:200])
        self.start()
        self.ask(do="search", words="water")
        self.assertEqual(len(self.wait("found", lambda event: "titles" in event)["titles"]), 2)


if __name__ == "__main__":
    unittest.main()
