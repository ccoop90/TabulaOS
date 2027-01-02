#!/usr/bin/env python3
"""Tests scripts/compass-service.py against a pretended map library and a pretended modem."""
from email.utils import formatdate
import gzip
import hashlib
import http.server
import importlib.util
import json
import os
from pathlib import Path
import queue
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest.mock import patch
import urllib.parse

SERVICE = Path(__file__).with_name("compass-service.py")
spec = importlib.util.spec_from_file_location("compass", SERVICE)
compass = importlib.util.module_from_spec(spec)
spec.loader.exec_module(compass)
sys.path.append(str(SERVICE.parent.parent / "os/oneplus12/modem"))
import qmi  # noqa: E402
WAIT = 15

# Makes a "map" of its data, slowly if the data says so, and fails at bad data.
BUILDER = """#!/bin/sh
[ "$1" = --build-map ] || exit 2
echo 10
grep -q slow "$2" && exec sleep 20
grep -q bad "$2" && { echo damaged >&2; exit 1; }
{ printf 'map of %s: ' "$4"; head -c 20 "$2"; } > "$3"
echo 100
"""


def sentence(text):
    check = 0
    for byte in text.encode():
        check ^= byte
    return f"${text}*{check:02X}\r\n"


class Geofabrik(http.server.BaseHTTPRequestHandler):
    """What the service needs of download.geofabrik.de."""

    def log_message(self, *_):
        pass

    def do_HEAD(self):
        self.do_GET()

    def do_GET(self):
        server = self.server
        server.asked.append((self.command, self.path, self.headers.get("Range")))
        if server.broken:
            self.send_error(503)
            return
        name, start, changed = self.path[1:], 0, server.changed
        if name == "index.json":
            body = json.dumps(server.index()).encode()
        elif name.endswith(".md5"):
            file = name.removesuffix(".md5")
            body = f"{server.sums.get(file) or hashlib.md5(server.files[file]).hexdigest()}  {file}\n".encode()
        else:
            body = server.files[name]
            if self.headers.get("If-Range") == changed:
                start = int((self.headers.get("Range") or "bytes=0-")[6:-1])
        self.send_response(206 if start else 200)
        self.send_header("Content-Length", str(len(body) - start))
        self.send_header("Last-Modified", changed)
        self.end_headers()
        if self.command == "HEAD":
            return
        for place in range(start, len(body), 4096):
            if server.cut and place - start >= server.cut:
                server.cut = 0
                self.wfile.flush()
                self.connection.close()
                return
            try:
                self.wfile.write(body[place:place + 4096])
            except OSError:
                return
            time.sleep(server.pause)


class Live(http.server.BaseHTTPRequestHandler):
    """What the service needs of api.tomtom.com and api.transitous.org."""

    def log_message(self, *_):
        pass

    def answer(self, value, code=200):
        body = json.dumps(value).encode()
        self.send_response(code)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        parts = urllib.parse.urlsplit(self.path)
        query = dict(urllib.parse.parse_qsl(parts.query))
        self.server.asked.append((parts.path, query, body, self.headers["User-Agent"]))
        if query["key"] != "good":
            return self.answer({}, 403)
        points = body["supportingPoints"]
        if len(points) < 3:
            return self.answer({"detailedError": {"code": "CANNOT_RESTORE_BASEROUTE"}}, 400)
        self.answer({"routes": [{
            "summary": {"lengthInMeters": 1000, "travelTimeInSeconds": 500, "trafficDelayInSeconds": 158},
            "legs": [{"points": points}],
            "sections": [
                {"startPointIndex": 0, "endPointIndex": len(points) - 1, "sectionType": "TRAVEL_MODE"},
                {"startPointIndex": 1, "endPointIndex": 2, "sectionType": "TRAFFIC", "simpleCategory": "JAM",
                 "effectiveSpeedInKmh": 9, "delayInSeconds": 158, "magnitudeOfDelay": 3},
                {"startPointIndex": 2, "endPointIndex": 3, "sectionType": "TRAFFIC", "simpleCategory": "ROAD_CLOSURE",
                 "magnitudeOfDelay": 4}]}]})

    def do_GET(self):
        parts = urllib.parse.urlsplit(self.path)
        query = dict(urllib.parse.parse_qsl(parts.query))
        self.server.asked.append((parts.path, query, None, self.headers["User-Agent"]))
        if "/v6/" in parts.path and self.server.old:
            return self.answer({}, 404)
        place = lambda name, lat, **more: {"name": name, "lat": lat, "lon": 5.1, "level": 0, **more}
        if parts.path.endswith("/stoptimes"):
            return self.answer({"stopTimes": [{
                "place": place("Square", 52.0, departure="2026-12-31T17:05:00Z", scheduledDeparture="2026-12-31T17:01:00Z", track="2"),
                "mode": "TRAM", "realTime": True, "headsign": "Harbour", "displayName": "4", "cancelled": False}]})
        times = {"startTime": "2026-12-31T17:00:00Z", "endTime": "2026-12-31T17:10:00Z",
                 "scheduledStartTime": "2026-12-31T16:57:00Z", "scheduledEndTime": "2026-12-31T17:07:00Z"}
        line = {"points": "_p~iF~ps|U_ulLnnqC_mqNvxq`@", "precision": 5, "length": 3}
        self.answer({"itineraries": [{
            "duration": 600, **times, "transfers": 0, "id": "x", "legs": [
                {"mode": "WALK", "from": place("START", 52.0), "to": place("Square", 52.01), **times, "realTime": False,
                 "distance": 420.5, "duration": 300, "legGeometry": line},
                {"mode": "TRAM", "from": place("Square", 52.01, track="2"), "to": place("END", 52.1), **times,
                 "realTime": True, "headsign": "Harbour", "routeShortName": "4", "routeColor": "0055AA", "duration": 300,
                 "intermediateStops": [{}, {}], "legGeometry": line,
                 "alerts": [{"headerText": "Lift broken", "descriptionText": "x"}, {"headerText": "Lift broken"}]}]}]})


class World(http.server.BaseHTTPRequestHandler):
    """What the service needs of the servers for the live map, places and ways."""
    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def setup(self):
        super().setup()
        self.server.lines += 1

    def answer(self, value, code=200):
        body = value if isinstance(value, bytes) else json.dumps(value).encode()
        self.send_response(code)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        server, parts = self.server, urllib.parse.urlsplit(self.path)
        query = dict(urllib.parse.parse_qsl(parts.query))
        server.asked.append((parts.path, query, None, self.headers["User-Agent"]))
        if server.broken:
            return self.answer({}, 503)
        if parts.path == "/planet":
            return self.answer({"tiles": [f"{server.base}/{server.week}/{{z}}/{{x}}/{{y}}.pbf"]})
        if parts.path.endswith(".pbf"):
            week, _, _, y = parts.path[1:].split("/")
            if week != server.week:
                return self.answer({}, 404)
            time.sleep(server.pause)
            return self.answer(b"plain" if y == "1.pbf" else gzip.compress(parts.path.encode()))
        place = {"properties": {"name": query.get("q", "House")}, "geometry": {"coordinates": [9.5, 47.0]}}
        self.answer({"features": [place]})

    def do_POST(self):
        body = self.rfile.read(int(self.headers["Content-Length"])).decode()
        server = self.server
        server.asked.append((self.path, {}, body, self.headers["User-Agent"]))
        if self.path == "/tags":
            question = dict(urllib.parse.parse_qsl(body))["data"]
            near = [{"type": "node", "lat": 47.0 + step / 1000, "lon": 9.5, "tags": {"name": f"{step}"}} for step in (3, 1, 2)]
            if '["name"=' in question:
                return self.answer({"elements": [{"tags": {"name": "x"}}, {"tags": {"name": "x", "phone": "+1"}}]})
            return self.answer({"elements": near * 4 if "around:8000" in question or ",47.1" in question else near[:1]})
        if self.path == "/trace_attributes":
            return self.answer({"edges": [{"begin_shape_index": 0, "speed_limit": 50}, {"begin_shape_index": 4, "speed_limit": 50},
                                          {"begin_shape_index": 9, "speed_limit": 255}, {"begin_shape_index": 11}]})
        if json.loads(body).get("costing") == "bicycle":
            return self.answer({"error_code": 442, "error": "No path could be found for input"}, 400)
        self.answer({"trip": {"legs": []}})


class Library(http.server.ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self):
        super().__init__(("127.0.0.1", 0), Geofabrik)
        self.files = {"alba.osm.pbf": b"alba" * 5000, "alba-north.osm.pbf": b"north" * 5000, "zed.osm.pbf": b"zed" * 999}
        self.sums, self.asked = {}, []
        self.cut, self.pause, self.broken = 0, 0, False
        self.changed = formatdate(1_790_000_000, usegmt=True)
        self.base = f"http://127.0.0.1:{self.server_port}"

    def handle_error(self, *_):
        pass

    def index(self):
        region = lambda name, title, within, file: {"properties": {
            "id": name, "name": title, **({"parent": within} if within else {}),
            "urls": {"pbf": f"{self.base}/{file}.osm.pbf"}}}
        return {"features": [
            region("alba", "Alba", None, "alba"), region("alba/north", "Northern Älba<br />", "alba", "alba-north"),
            region("zed", "Zed", "lost", "zed"), region("../evil", "Evil", None, "zed")]}


class ServiceTest(unittest.TestCase):
    def setUp(self):
        self.folder = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.folder)
        self.library = Library()
        threading.Thread(target=self.library.serve_forever, daemon=True).start()
        self.addCleanup(self.library.server_close)
        self.addCleanup(self.library.shutdown)
        self.builder = self.folder / "shell"
        self.builder.write_text(BUILDER)
        self.builder.chmod(0o755)
        self.maps = self.folder / "maps"
        self.environment = {**os.environ, "TABULA_COMPASS_LIBRARY": f"{self.library.base}/index.json",
                            "GIO_USE_NETWORK_MONITOR": "base"}
        self.process = None

    def start(self, **environment):
        self.process = process = subprocess.Popen(
            [sys.executable, str(SERVICE), str(self.maps), str(self.builder)], stdin=subprocess.PIPE,
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env={**self.environment, **environment})
        self.events, self.errors = queue.Queue(), []
        threads = [
            threading.Thread(target=lambda: [self.events.put(json.loads(line)) for line in process.stdout]),
            threading.Thread(target=lambda: self.errors.extend(process.stderr))]
        for thread in threads:
            thread.start()

        def end():
            process.stdin.close()
            self.assertEqual(process.wait(WAIT), 0)
            for thread in threads:
                thread.join()
            process.stdout.close()
            process.stderr.close()

        self.end = end
        self.addCleanup(lambda: process.poll() is None and end())
        self.wait("maps")

    def ask(self, do, **request):
        self.process.stdin.write(json.dumps({"do": do, **request}) + "\n")
        self.process.stdin.flush()

    def wait(self, event, wanted=lambda _: True):
        limit = time.monotonic() + WAIT
        seen = []
        while (left := limit - time.monotonic()) > 0:
            try:
                got = self.events.get(timeout=left)
            except queue.Empty:
                break
            if got["event"] == event and wanted(got):
                return got
            seen.append(got)
        self.fail(f"no {event}, but {seen} and {self.errors}")

    def test_the_library_is_browsed_and_searched(self):
        self.start()
        self.ask("library", within="", words="")
        top = self.wait("library")
        # A region whose surroundings are not listed is not lost.
        self.assertEqual([region["id"] for region in top["regions"]], ["alba", "zed"])
        self.assertEqual(top["regions"][0]["parts"], 1)
        self.ask("library", within="alba", words="")
        inside = self.wait("library")
        self.assertEqual([region["name"] for region in inside["regions"]], ["Alba", "Northern Älba"])
        self.ask("library", within="", words="alba nor")
        self.assertEqual([region["id"] for region in self.wait("library")["regions"]], ["alba/north"])
        self.assertEqual(len(self.library.asked), 1)
        self.end()
        # The list is kept for when there is no connection.
        self.library.broken = True
        kept = json.loads((self.maps / "library.json").read_text())
        (self.maps / "library.json").write_text(json.dumps({**kept, "when": 5}))
        self.start()
        self.ask("library", within="", words="zed")
        self.assertEqual(len(self.wait("library")["regions"]), 1)

    def test_without_a_connection_it_says_so(self):
        self.library.broken = True
        self.start()
        self.ask("library", within="", words="")
        self.assertIn("503", self.wait("problem")["message"])

    def test_a_map_is_loaded_made_and_deleted(self):
        self.start()
        self.ask("look", id="alba/north")
        seen = self.wait("region")
        self.assertEqual((seen["size"], seen["date"], seen["refusal"]), (25000, "2026-09-21", ""))
        self.ask("get", id="alba/north")
        self.assertEqual(self.wait("got")["name"], "Northern Älba")
        self.assertEqual((self.maps / "alba--north.map").read_text(), "map of Northern Älba: northnorthnorthnorth")
        self.assertEqual({path.name for path in self.maps.iterdir()}, {"alba--north.map", "maps.json", "library.json"})
        self.end()
        self.start()
        self.ask("delete", id="alba/north")
        self.assertEqual(self.wait("maps")["maps"], [])
        self.assertFalse((self.maps / "alba--north.map").exists())

    def test_an_update_replaces_the_map_only_when_it_is_whole(self):
        self.start()
        self.ask("get", id="zed")
        self.wait("got")
        self.library.files["zed.osm.pbf"] = b"bad data" * 99
        self.library.changed = formatdate(1_790_100_000, usegmt=True)
        self.ask("get", id="zed")
        self.assertIn("could not be made", self.wait("problem")["message"])
        self.assertTrue((self.maps / "zed.map").read_text().startswith("map of Zed: zedzed"))
        self.assertFalse((self.maps / "zed.map.part").exists())
        self.library.files["zed.osm.pbf"] = b"new data" * 99
        self.library.changed = formatdate(1_790_200_000, usegmt=True)
        self.ask("get", id="zed")
        self.wait("got")
        self.assertIn("new data", (self.maps / "zed.map").read_text())
        self.assertEqual(json.loads((self.maps / "maps.json").read_text())["zed"]["date"], "2026-09-23")

    def test_a_download_goes_on_where_it_stopped_but_not_with_another_edition(self):
        self.library.cut = 8192
        self.start()
        self.ask("get", id="alba")
        self.assertIn("connection", self.wait("problem")["message"])
        self.ask("get", id="alba")
        self.wait("got")
        self.assertIn(("GET", "/alba.osm.pbf", "bytes=8192-"), self.library.asked)
        self.library.cut, self.library.changed = 8192, formatdate(1_790_100_000, usegmt=True)
        self.ask("get", id="alba")
        self.wait("problem")
        self.library.changed = formatdate(1_790_200_000, usegmt=True)
        self.library.files["alba.osm.pbf"] = b"ALBA" * 5000
        self.library.asked.clear()
        self.ask("get", id="alba")
        self.wait("got")
        self.assertIn(("GET", "/alba.osm.pbf", None), self.library.asked)
        self.assertIn("ALBA", (self.maps / "alba.map").read_text())

    def test_a_damaged_download_is_thrown_away(self):
        self.library.sums["zed.osm.pbf"] = "0" * 32
        self.start()
        self.ask("get", id="zed")
        self.assertIn("damaged", self.wait("problem")["message"])
        self.assertFalse((self.maps / "zed.osm.pbf.part").exists())

    def test_loading_and_making_can_be_paused(self):
        self.library.pause = 0.05
        self.start()
        self.ask("get", id="alba")
        self.wait("progress", lambda event: event["stage"] == "load")
        self.ask("pause", id="alba")
        paused = self.wait("maps", lambda event: event["maps"] and not event["maps"][0]["waiting"])["maps"][0]
        self.assertGreater(paused["part"], 0)
        self.assertIsNone(paused["file"])
        self.library.pause = 0
        self.library.files["zed.osm.pbf"] = b"slow"
        self.ask("get", id="zed")
        self.wait("progress", lambda event: event["stage"] == "build")
        begun = time.monotonic()
        self.ask("pause", id="zed")
        self.wait("maps", lambda event: not any(entry["waiting"] for entry in event["maps"]))
        self.assertLess(time.monotonic() - begun, 5)

    def test_an_id_cannot_leave_the_folder(self):
        self.start()
        self.ask("delete", id="../shell")
        self.ask("look", id="zed")
        self.wait("region")
        self.assertTrue(self.builder.exists())

    def test_the_sensors_tell_where_the_phone_points(self):
        told, wanted = queue.Queue(), threading.Event()
        with socket.socket(socket.AF_UNIX) as service:
            service.bind(str(self.folder / "sensors"))
            service.listen()
            service.settimeout(3)
            compass.Facing(told.put, wanted, str(self.folder / "sensors"))
            time.sleep(.2)
            wanted.set()
            link, _ = service.accept()
            with link:
                self.assertEqual(link.recv(100), b"heading\n")
                for news in (b"heading 359.0\nhead", b"ing 1.0\n", b"heading 20.0\n"):
                    link.sendall(news)
                    time.sleep(.15)
                self.assertEqual([told.get(timeout=1)["heading"] for _ in range(2)], [359, 20])
                self.assertTrue(told.empty())
                wanted.clear()
                link.settimeout(3)
                self.assertEqual(link.recv(100), b"")

    def test_positions_are_told_and_never_kept(self):
        receiver = self.folder / "receiver"
        os.mkfifo(receiver)
        handle = os.open(receiver, os.O_RDWR)
        self.addCleanup(os.close, handle)
        self.start(TABULA_COMPASS_NMEA=str(receiver))
        self.ask("position", on=True)
        self.assertIn("satellites", self.wait("position")["message"])
        os.write(handle, (
            sentence("GPGGA,120000.00,5205.4702,N,00507.3153,E,1,08,1.2,9.0,M,45.0,M,,")
            + sentence("GPRMC,120000.00,A,5205.4702,N,00507.3153,E,9.7,271.5,311226,,,A")).encode())
        fix = self.wait("fix")
        self.assertAlmostEqual(fix["lat"], 52.09117, 5)
        self.assertAlmostEqual(fix["lon"], 5.121922, 5)
        self.assertEqual((fix["accuracy"], fix["speed"], fix["heading"]), (6.0, 4.99, 271.5))
        # The same one again is no news.
        time.sleep(2.2)
        self.assertTrue(self.events.empty())
        self.ask("position", on=False)
        self.end()
        everything = b"".join(path.read_bytes() for path in self.maps.iterdir()) + "".join(self.errors).encode()
        self.assertNotIn(b"52.09", everything)
        self.assertNotIn(b"5205", everything)


class LiveTest(ServiceTest):
    def setUp(self):
        super().setUp()
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Live)
        server.daemon_threads, server.asked, server.old = True, [], False
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        self.server = server
        address = f"http://127.0.0.1:{server.server_port}"
        self.environment |= {"TABULA_COMPASS_TRAFFIC": address, "TABULA_COMPASS_TRANSIT": address}

    WAY = [[52.0, 5.0], [52.001, 5.0], [52.002, 5.0], [52.00201, 5.0], [52.003, 5.0]]

    def test_a_way_has_its_price(self):
        self.start()
        self.ask("price", id=7, ways=[self.WAY], key="good")
        found = self.wait("price")
        self.assertEqual((found["id"], found["way"], found["seconds"], found["delay"]), (7, 0, 500, 158))
        jam, closed = found["sections"]
        self.assertEqual((jam["level"], jam["delay"], jam["why"], closed["level"]), (2, 158, "JAM", 3))
        # In metres along the way that was asked about.
        self.assertAlmostEqual(jam["from"], 111, delta=1)
        self.assertAlmostEqual(closed["to"], 333, delta=1)
        path, query, body, agent = self.server.asked[0]
        self.assertEqual(path, "/routing/1/calculateRoute/52.000000,5.000000:52.003000,5.000000/json")
        self.assertEqual((query["traffic"], query["sectionType"], len(body["supportingPoints"])), ("true", "traffic", 4))
        self.assertEqual(agent, "TabulaCompass/1.0")

    def test_traffic_that_is_refused_is_explained_without_the_place(self):
        self.start()
        self.ask("price", id=1, ways=[self.WAY], key="bad secret")
        self.assertIn("does not accept", self.wait("silent")["message"])
        self.ask("price", id=2, ways=[self.WAY[:2]], key="good")
        self.assertIn("no live traffic", self.wait("silent")["message"])
        self.server.shutdown()
        self.server.server_close()
        self.ask("transit", id=3, **{"from": [52.0, 5.0], "to": [52.1, 5.0]})
        self.assertIn("connection", self.wait("silent")["message"])
        self.end()
        self.assertFalse([line for line in self.errors if "52." in line or "secret" in line], self.errors)

    def test_journeys_and_departures_are_read(self):
        self.server.old = True
        self.start()
        self.ask("transit", id=4, arrive=True, time=1798736400, **{"from": [52.0, 5.0], "to": [52.1, 5.0]})
        journey, = self.wait("journeys")["journeys"]
        walk, tram = journey["legs"]
        self.assertEqual((journey["end"] - journey["start"], walk["from"]["name"], walk["metres"]), (600, "", 420.5))
        self.assertEqual((tram["line"], tram["towards"], tram["late"], tram["stops"]), ("4", "Harbour", 3, 3))
        self.assertEqual((tram["from"]["track"], tram["colour"], tram["notes"]), ("2", "0055AA", ["Lift broken"]))
        self.assertEqual(tram["points"][0], [38.5, -120.2])
        paths = [path for path, *_ in self.server.asked]
        self.assertEqual(paths, ["/api/v6/plan", "/api/v5/plan"])
        self.assertEqual(self.server.asked[0][1]["time"], "2026-12-31T17:00:00Z")
        self.assertEqual(self.server.asked[0][1]["arriveBy"], "true")
        self.assertIn("https://github.com/", self.server.asked[0][3])
        self.ask("board", id=5, at=[52.0, 5.0])
        one, = self.wait("board")["departures"]
        self.assertEqual((one["line"], one["late"], one["track"], one["live"]), ("4", 4, "2", True))


class WorldTest(ServiceTest):
    def setUp(self):
        super().setUp()
        self.world = http.server.ThreadingHTTPServer(("127.0.0.1", 0), World)
        self.world.daemon_threads = True
        self.world.asked, self.world.broken, self.world.week, self.world.pause, self.world.lines = [], False, "week1", 0, 0
        self.world.base = base = f"http://127.0.0.1:{self.world.server_port}"
        threading.Thread(target=self.world.serve_forever, daemon=True).start()
        self.addCleanup(self.world.server_close)
        self.addCleanup(self.world.shutdown)
        self.servers = {"TABULA_COMPASS_TILES": base + "/planet", "TABULA_COMPASS_PLACES": base,
                        "TABULA_COMPASS_TAGS": base + "/tags", "TABULA_COMPASS_WAYS": base}

    def word(self, action, **more):
        self.ask(action, **more)
        word = self.wait("word")
        self.assertEqual((word["do"], word["id"]), (action, more["id"]))
        return word

    def tile(self, *place):
        level, x, y = place
        return self.maps / "tiles" / str(level) / str(x) / f"{y}.mvt"

    def until(self, ready):
        end = time.monotonic() + WAIT
        while not ready():
            self.assertLess(time.monotonic(), end)
            time.sleep(0.01)

    def test_tiles_are_fetched_once_and_kept(self):
        self.start(**self.servers)
        tiles = [[3, x, y] for x in range(5) for y in range(5)]
        self.ask("tiles", tiles=tiles)
        self.assertTrue(self.wait("online")["is"])
        self.wait("tiles")
        self.until(lambda: all(self.tile(*tile).exists() for tile in tiles))
        self.assertEqual(gzip.decompress(self.tile(3, 2, 3).read_bytes()), b"/week1/3/2/3.pbf")
        self.assertEqual(gzip.decompress(self.tile(3, 2, 1).read_bytes()), b"plain")
        self.assertLessEqual(self.world.lines, 7)
        self.assertEqual({agent for *_, agent in self.world.asked}, {"TabulaCompass/1.0"})
        before = len(self.world.asked)
        self.assertEqual(before, 26)
        # What is there is not asked for, unless it is old. Nonsense is not asked for at all.
        os.utime(self.tile(3, 0, 0), (1, 1))
        self.ask("tiles", tiles=[[3, 9, 0]])
        self.ask("tiles", tiles=tiles)
        self.until(lambda: self.tile(3, 0, 0).stat().st_mtime > 1)
        self.assertEqual(len(self.world.asked), before + 1)
        # A new week's world has a new address.
        self.world.week = "week2"
        self.ask("tiles", tiles=[[4, 1, 2]])
        self.until(self.tile(4, 1, 2).exists)
        self.assertIn(b"week2", gzip.decompress(self.tile(4, 1, 2).read_bytes()))
        self.ask("forget")
        self.until(lambda: not (self.maps / "tiles").exists())

    def test_only_the_last_list_counts_and_a_lost_connection_is_told(self):
        self.world.pause = 0.05
        self.start(**self.servers)
        self.ask("tiles", tiles=[[9, x, 7] for x in range(300)])
        self.wait("tiles")
        self.ask("tiles", tiles=[[10, 5, 5]])
        self.until(self.tile(10, 5, 5).exists)
        self.assertLess(len(self.world.asked), 60)
        self.world.shutdown()
        self.world.server_close()
        self.ask("find", id=1, words="castle", at=[47.0, 9.5])
        self.assertFalse(self.wait("online", lambda event: not event["is"])["is"])
        self.assertEqual(self.wait("word")["message"], "There is no connection.")

    def test_the_oldest_tiles_go(self):
        self.start(TABULA_COMPASS_TILE_ROOM="300", **self.servers)
        old = self.tile(1, 0, 0)
        old.parent.mkdir(parents=True)
        for number in range(6):
            file = old.with_name(f"{number}.mvt")
            file.write_bytes(b"x" * 100)
            os.utime(file, (number + 1, number + 1))
        compass.TILE_ROOM, room = 300, compass.TILE_ROOM
        self.addCleanup(setattr, compass, "TILE_ROOM", room)
        tiles = compass.Tiles.__new__(compass.Tiles)
        tiles.folder = self.maps / "tiles"
        tiles.tidy()
        self.assertEqual(sorted(file.name for file in old.parent.iterdir()), ["4.mvt", "5.mvt"])

    def test_places_are_found(self):
        self.start(**self.servers)
        # Only the last of several quick questions is asked.
        for number, words in enumerate(["ca", "cas", "castle"]):
            self.ask("find", id=number, words=words, at=[47.02, 9.51])
        word = self.wait("word")
        self.assertEqual((word["id"], word["words"], word["places"][0]["properties"]["name"]), (2, "castle", "castle"))
        query = [query for path, query, *_ in self.world.asked if path == "/api/"]
        self.assertEqual([(one["q"], one["lat"]) for one in query], [("castle", "47.02")])
        self.assertEqual(self.word("here", id=5, at=[47.0, 9.5])["place"]["properties"]["name"], "House")
        # Around a spot it looks farther away if there is too little, and the nearest come first.
        found = self.word("kind", id=6, kind="fuel", at=[47.0, 9.5])["places"]
        self.assertEqual([one["tags"]["name"] for one in found], ["1"] * 4 + ["2"] * 4 + ["3"] * 4)
        self.assertEqual(len(self.word("kind", id=7, kind="food", along=[[47.0, 9.5], [47.1, 9.5]])["places"]), 12)
        self.assertEqual(self.word("facts", id=8, name='The "Inn"', at=[47.0, 9.5])["tags"]["phone"], "+1")
        question = urllib.parse.parse_qs(self.world.asked[-1][2])["data"][0]
        self.assertIn('["name"="The \\"Inn\\""]', question)
        self.assertIn("message", self.word("kind", id=9, kind="nothing", at=[47.0, 9.5]))

    def test_ways_and_signs_are_asked_at_the_servers_pace(self):
        self.start(**self.servers)
        begun = time.monotonic()
        self.assertEqual(self.word("ways", id=1, question={"costing": "auto"})["answer"], {"trip": {"legs": []}})
        self.assertEqual(self.word("ways", id=2, question={"costing": "bicycle"})["code"], 442)
        limits = self.word("limits", id=3, parts=[[7, "abc"]])
        self.assertGreater(time.monotonic() - begun, 2 * compass.PAUSE - 0.1)
        self.assertEqual((limits["first"], limits["limits"]), (7, [[0, 50], [9, 0]]))
        self.world.broken = True
        self.assertIn("busy", self.word("find", id=4, words="x", at=[47.0, 9.5])["message"])


class SentenceTest(unittest.TestCase):
    def test_only_whole_sentences_with_a_fix_count(self):
        good = sentence("GNGGA,1,3351.0,S,15112.6,W,1,05,,1,M,1,M,,")
        fix = compass.read_fix("noise\r\n" + good)
        self.assertEqual((round(fix["lat"], 3), round(fix["lon"], 3), fix["accuracy"]), (-33.85, -151.21, 20.0))
        for bad in (good.replace("3351", "3352"), good[:20], sentence("GPGGA,1,,,,,0,00,,,M,,M,,"),
                    sentence("GPRMC,1,V,,,,,,,,,,N"), sentence("GPGGA,1,x,N,y,E,1,,,,M,,M,,"), ""):
            self.assertIsNone(compass.read_fix(bad), bad)
        # Nobody has a direction while standing.
        still = compass.read_fix(sentence("GPRMC,1,A,0100.0,N,00100.0,E,0.2,90.0,311226,,,A"))
        self.assertIsNone(still["heading"])


class Messages:
    """The modem's message network, as far as the location service needs it."""
    SERVICE = (0, 1637)

    def __init__(self, offered=True, refused=()):
        self.mine, self.theirs = socket.socketpair()
        self.offered, self.refused, self.queue, self.asked = offered, refused, [], []
        self.orbits, self.trouble = (315964800, 0), 0

    def fileno(self):
        return self.mine.fileno()

    def getsockname(self):
        return 1, 20

    def put(self, data, sender):
        self.queue.append((data, sender))
        self.theirs.send(b"x")

    def directory(self, event):
        self.put(struct.pack("<5I", event, 16, 2, *self.SERVICE), (1, compass.Satellites.CONTROL))

    def sendto(self, data, address):
        if address == (1, compass.Satellites.CONTROL):
            if self.offered:
                self.directory(compass.Satellites.NEW_SERVER)
            return
        assert address == self.SERVICE
        kind, number, message, fields = qmi.decode(data)
        self.asked.append((message, fields))
        refused = message in self.refused
        self.put(qmi.encode(qmi.RESPONSE, number, message, qmi.field(2, "HH", refused, 3 if refused else 0)), address)
        if message == 0x3A:
            self.put(qmi.encode(qmi.INDICATION, 0, message, qmi.field(1, "I", 0)), address)
        elif message == 0x37:
            self.put(qmi.encode(qmi.INDICATION, 0, message, qmi.field(1, "I", 0), qmi.field(0x10, "QH", *self.orbits)), address)
        elif message == 0xA7:
            self.put(qmi.encode(qmi.INDICATION, 0, message, qmi.field(1, "I", self.trouble)), address)

    def recvfrom(self, _):
        self.mine.recv(1)
        return self.queue.pop(0)

    def report(self, status, *fields):
        self.put(qmi.encode(qmi.INDICATION, 0, 0x24, qmi.field(1, "I", status), qmi.field(2, "B", 1), *fields), self.SERVICE)

    def place(self, accuracy, status=0, speed=9.0):
        self.report(status, qmi.field(0x10, "d", 52.5), qmi.field(0x11, "d", 5.25), qmi.field(0x12, "f", accuracy),
                    qmi.field(0x18, "f", speed), qmi.field(0x20, "f", 271.5))

    def close(self):
        self.mine.close()
        self.theirs.close()


class NearbyTest(unittest.TestCase):
    """Where the phone is, from the Wi-Fi networks around it. The networks are made up."""

    def points(self, *names, seen=100):
        return [{"Ssid": list(name.encode()), "HwAddress": f"00:11:22:33:44:{number:02X}", "Strength": 60 - number,
                 "Frequency": 2412, "LastSeen": seen} for number, name in enumerate(names)]

    def setUp(self):
        self.places = []
        test = self

        class Server(http.server.BaseHTTPRequestHandler):
            def do_POST(self):
                test.places.append(json.loads(self.rfile.read(int(self.headers["Content-Length"]))))
                known = len(test.places) < 3
                answer = json.dumps({"location": {"lat": 52.5, "lng": 5.25}, "accuracy": 24.06} if known else {}).encode()
                self.send_response(200 if known else 404)
                self.send_header("Content-Length", str(len(answer)))
                self.end_headers()
                self.wfile.write(answer)

            def do_GET(self):
                test.places.append(self.path)
                self.send_response(200)
                self.end_headers()
                self.wfile.write(b"\1" * 5000)

            def log_message(self, *_):
                pass
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Server)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        self.base = f"http://127.0.0.1:{server.server_port}"
        for name, value in (("NEARBY", self.base), ("ORBITS", f"{self.base}/orbits")):
            change = patch.object(compass, name, value)
            change.start()
            self.addCleanup(change.stop)

    def test_only_networks_that_may_be_used_are_used(self):
        points = self.points("one", "two_nomap", "", "three", "four_optout_nomap")
        points[3]["HwAddress"] = "02:11:22:33:44:55"
        self.assertEqual(compass.usable(points, 150), [
            {"macAddress": "00:11:22:33:44:00", "signalStrength": -60, "frequency": 2412}])
        self.assertEqual(compass.usable(points, 300), [])

    def test_nobody_is_asked_twice_about_the_same_place(self):
        nearby = compass.Nearby()
        networks = self.points("a", "b", "c", "d", "e")
        with patch.object(compass, "networks", lambda: compass.usable(networks, 100)):
            place = {"lat": 52.5, "lon": 5.25, "accuracy": 24.1}
            self.assertEqual(nearby.find(), place)
            del networks[4]
            self.assertEqual(nearby.find(), place)
            self.assertEqual(len(self.places), 1)
            self.assertEqual(self.places[0]["fallbacks"], {"ipf": False, "lacf": False})
            self.assertEqual(len(self.places[0]["wifiAccessPoints"]), 5)
            self.assertNotIn("ssid", str(self.places[0]).lower())
            networks[2:] = []
            del networks[1]
            self.assertIsNone(nearby.find())
            self.assertEqual(len(self.places), 1)
            for number, found in ((1, place), (2, None), (2, None)):
                networks[:] = self.points("a", "b")
                for point in networks:
                    point["HwAddress"] = point["HwAddress"].replace("00:11", f"00:1{number}", 1).replace("22:", f"2{number}:")
                self.assertEqual(nearby.find(), found)
            self.assertEqual(len(self.places), 3)

    def follow(self, source, **how):
        """Runs the position with a receiver, and returns what the shell is told."""
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        told = queue.Queue()
        networks = patch.object(compass, "networks", lambda: compass.usable(self.points("a", "b"), 100))
        networks.start()
        self.addCleanup(networks.stop)
        change = patch.object(compass, "receiver", source)
        change.start()
        self.addCleanup(change.stop)
        position = compass.Position(told.put, Path(folder.name))
        self.addCleanup(position.close)
        position.set(True, **how)
        return position, told

    def test_the_networks_help_until_the_satellites_are_found(self):
        modem = Messages()
        position, told = self.follow(lambda: compass.Satellites(modem), live=True, rough=True)
        while (event := told.get(timeout=5))["event"] != "fix":
            pass
        self.assertEqual(event, {"event": "fix", "rough": True, "lat": 52.5, "lon": 5.25, "accuracy": 24.1})
        time.sleep(1.5)
        messages = [message for message, _ in modem.asked]
        self.assertEqual((messages.count(0x39), messages.count(0xA7)), (1, 5))
        modem.place(5.0)
        while "rough" in (event := told.get(timeout=5)):
            pass
        self.assertEqual(event["accuracy"], 5.0)
        position.close()

    def test_without_a_receiver_the_networks_remain(self):
        def missing():
            raise compass.Problem("No satellite receiver was found.")
        position, told = self.follow(missing, live=True, rough=True)
        while (event := told.get(timeout=8))["event"] != "fix":
            pass
        self.assertTrue(event["rough"])

    def test_nobody_is_asked_without_leave(self):
        for how in ({"live": False, "rough": True}, {"live": True, "rough": False}):
            modem = Messages()
            position, told = self.follow(lambda: compass.Satellites(modem), **how)
            self.assertEqual(told.get(timeout=3)["event"], "position")
            time.sleep(1.5)
            position.close()
            self.assertTrue(told.empty())
        self.assertEqual(self.places, ["/orbits"])


class SatellitesTest(unittest.TestCase):
    def setUp(self):
        self.modem = Messages()
        self.satellites = compass.Satellites(self.modem)

    def tearDown(self):
        self.modem.close()

    def test_the_receiver_runs_until_it_is_closed(self):
        self.assertEqual([message for message, _ in self.modem.asked], [0x21, 0x38, 0x3A, 0x22])
        self.assertEqual(self.modem.asked[0][1][0x11], bytes([1, 0, 0, 0]))
        start = self.modem.asked[3][1]
        self.assertEqual((start[1], qmi.number(start[0x10]), qmi.number(start[0x13])), (b"\1", 1, 1000))
        self.satellites.close()
        self.assertEqual(self.modem.asked[-2], (0x23, {1: b"\1"}))
        # Open for the phone only, and for nobody afterwards.
        self.assertEqual([fields[1][0] for message, fields in self.modem.asked if message == 0x3A], [3, 4])
        self.assertEqual(self.modem.fileno(), -1)

    def test_only_good_places_count(self):
        self.modem.report(1)
        self.modem.place(40_000, status=1)
        self.modem.place(3, status=3)
        self.assertIsNone(self.satellites.read())
        self.modem.place(2.0)
        first = self.satellites.read()
        clock = first.pop("clock")
        self.assertEqual(first, {"lat": 52.5, "lon": 5.25, "accuracy": 4, "speed": 9.0, "heading": 271.5})
        # Without news it is the same one, and a bad report in between does not hide it.
        self.modem.report(1)
        self.assertEqual(self.satellites.read()["clock"], clock)
        self.modem.place(25.0, status=1, speed=0.1)
        second = self.satellites.read()
        self.assertEqual((second["accuracy"], second["heading"], second["clock"] > clock), (25.0, None, True))
        self.satellites.came -= compass.Satellites.FRESH
        self.assertIsNone(self.satellites.read())

    def test_a_modem_that_starts_anew_is_noticed(self):
        self.modem.put(b"\4damaged", Messages.SERVICE)
        self.modem.place(5.0)
        self.assertTrue(self.satellites.read())
        self.modem.directory(compass.Satellites.DEL_SERVER)
        with self.assertRaises(OSError):
            self.satellites.read()

    def test_it_is_told_where_the_satellites_will_be(self):
        data = bytes(range(256)) * 10
        self.satellites.learn_orbits(data)
        parts = [fields for message, fields in self.modem.asked if message == 0xA7]
        self.assertEqual([struct.unpack("<IHH", part[1] + part[2] + part[3]) for part in parts],
                         [(2560, 3, 1), (2560, 3, 2), (2560, 3, 3)])
        self.assertEqual(b"".join(part[4][2:] for part in parts), data)
        self.assertEqual(qmi.number(parts[2][4], 2), 512)
        # It knows them now.
        self.modem.asked.clear()
        self.modem.orbits = int(time.time()) - 60, 168
        self.satellites.learn_orbits(data)
        self.assertEqual([message for message, _ in self.modem.asked], [0x37])
        self.modem.orbits, self.modem.trouble = (int(time.time()) - 3 * 86400, 168), 5
        with self.assertRaisesRegex(OSError, "part 1 of the orbits was refused with error 5"):
            self.satellites.learn_orbits(data)

    def test_it_is_told_roughly_where_it_is(self):
        self.satellites.learn_place({"lat": 52.5, "lon": 5.25, "accuracy": 30.0})
        message, fields = self.modem.asked[-1]
        self.assertEqual((message, *struct.unpack("<dd", fields[0x10] + fields[0x11]), *struct.unpack("<f", fields[0x12])),
                         (0x39, 52.5, 5.25, 100.0))

    def test_a_refusal_is_told_and_the_time_is_optional(self):
        compass.Satellites(Messages(refused=[0x38])).port.close()
        modem = Messages(refused=[0x22])
        with self.assertRaisesRegex(OSError, "0x22 was refused with error 3"):
            compass.Satellites(modem)
        self.assertEqual(modem.fileno(), -1)
        self.assertEqual(modem.asked[-1][1][1][0], compass.Satellites.EVERYBODY)


# A modem on a message bus of its own. It writes down how it is set up.
MODEM = '''
import sys
from gi.repository import Gio, GLib
NAME = "org.freedesktop.ModemManager1.Modem.Location"
XML = """<node><interface name="org.freedesktop.DBus.ObjectManager"><method name="GetManagedObjects">
<arg type="a{oa{sa{sv}}}" direction="out"/></method></interface><interface name="%s">
<method name="Setup"><arg type="u" direction="in"/><arg type="b" direction="in"/></method>
<method name="SetGpsRefreshRate"><arg type="u" direction="in"/></method>
<method name="GetLocation"><arg type="a{uv}" direction="out"/></method></interface></node>""" % NAME
def call(bus, sender, path, interface, method, arguments, answer):
    if method == "GetManagedObjects":
        modem = {NAME: {"Capabilities": GLib.Variant("u", 7), "Enabled": GLib.Variant("u", 1),
                        "SignalsLocation": GLib.Variant("b", False)}}
        answer.return_value(GLib.Variant("(a{oa{sa{sv}}})", ({"/modem/0": modem},)))
    elif method == "GetLocation":
        answer.return_value(GLib.Variant("(a{uv})", ({4: GLib.Variant("s", sys.argv[1])},)))
    else:
        print(method, *arguments.unpack(), flush=True)
        answer.return_value(None)
bus = Gio.bus_get_sync(Gio.BusType.SYSTEM, None)
one, two = Gio.DBusNodeInfo.new_for_xml(XML).interfaces
bus.register_object("/org/freedesktop/ModemManager1", one, call, None, None)
bus.register_object("/modem/0", two, call, None, None)
Gio.bus_own_name_on_connection(bus, "org.freedesktop.ModemManager1", 0, lambda *_: print("ready", flush=True), None)
GLib.MainLoop().run()
'''


@unittest.skipUnless(shutil.which("dbus-daemon"), "needs dbus-daemon")
class ModemTest(ServiceTest):
    def test_the_modem_is_asked_only_while_it_is_wanted(self):
        bus = subprocess.Popen(["dbus-daemon", "--session", "--nofork", "--print-address"], stdout=subprocess.PIPE, text=True)
        self.addCleanup(bus.stdout.close)
        self.addCleanup(bus.wait)
        self.addCleanup(bus.terminate)
        address = {"DBUS_SYSTEM_BUS_ADDRESS": bus.stdout.readline().strip()}
        text = sentence("GPGGA,120000.00,5205.4702,N,00507.3153,E,1,08,1.2,9.0,M,45.0,M,,")
        modem = subprocess.Popen([sys.executable, "-c", MODEM, text], stdout=subprocess.PIPE, text=True,
                                 env={**os.environ, **address})
        self.addCleanup(modem.stdout.close)
        self.addCleanup(modem.wait)
        self.addCleanup(modem.terminate)
        self.assertEqual(modem.stdout.readline(), "ready\n")
        self.start(**address)
        self.ask("position", on=True)
        self.assertAlmostEqual(self.wait("fix")["lat"], 52.09117, 5)
        # The cell tower's position was on before and stays on. No signals for other programs.
        self.assertEqual(modem.stdout.readline(), "Setup 7 False\n")
        self.assertEqual(modem.stdout.readline(), "SetGpsRefreshRate 1\n")
        # The end of the service turns the receiver off too.
        self.end()
        self.assertEqual(modem.stdout.readline(), "Setup 1 False\n")


# The inherited tests have run already.
for name in dir(ServiceTest):
    if name.startswith("test_"):
        setattr(ModemTest, name, None)
        setattr(LiveTest, name, None)
        setattr(WorldTest, name, None)

if __name__ == "__main__":
    unittest.main()
