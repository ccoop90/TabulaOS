#!/usr/bin/python3
import concurrent.futures
import gzip
import http.server
import importlib.util
import io
import json
import pathlib
import threading
import unittest
import urllib.parse
from unittest import mock

PATH = pathlib.Path(__file__).with_name("cumulo-service.py")
spec = importlib.util.spec_from_file_location("cumulo_service", PATH)
cumulo = importlib.util.module_from_spec(spec)
spec.loader.exec_module(cumulo)

NEW_YEAR = 1798779600  # 2027-01-01 00:00 in New York
TOWN = {"lat": 40.71427, "lon": -74.00597, "country": "US"}


def forecast(zone="America/New_York", offset=-18000):
    hours = [NEW_YEAR + hour * 3600 for hour in range(48)]
    days = [NEW_YEAR, NEW_YEAR + 86400]
    return {
        "timezone": zone, "utc_offset_seconds": offset,
        "current": {"time": NEW_YEAR + 900, **{theirs: 1 for theirs in cumulo.NOW.values()}},
        "hourly": {"time": hours, **{theirs: [2.5] * 48 for theirs in cumulo.HOURS.values()}},
        "daily": {"time": days, **{theirs: [3] * 2 for theirs in cumulo.DAILY.values()},
                  "sunrise": [NEW_YEAR + 26400, None]},
    }


def warning(name="Flood Warning", **other):
    return {"id": f"urn:{name}", "properties": {
        "event": name, "severity": "Severe", "status": "Actual", "messageType": "Alert",
        "onset": "2027-01-01T20:00:00-05:00", "ends": None, "expires": "2027-01-02T01:30:00-05:00",
        "areaDesc": "Somewhere", "description": "Water.", "instruction": None, **other}}


class Servers:
    """Answers in place of all servers, and remembers what it was asked."""

    def __init__(self):
        self.answers, self.asked = {}, []
        servers = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                address = urllib.parse.urlsplit(self.path)
                servers.asked.append((address.path, dict(urllib.parse.parse_qsl(address.query)), dict(self.headers)))
                answer = servers.answers.get(address.path, 404)
                body = b"" if isinstance(answer, int) else gzip.compress(
                    answer if isinstance(answer, bytes) else json.dumps(answer).encode())
                self.send_response(answer if isinstance(answer, int) else 200)
                self.send_header("Content-Encoding", "gzip")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, *_):
                pass

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.base = f"http://127.0.0.1:{self.server.server_port}/"

    def close(self):
        self.server.shutdown()
        self.server.server_close()


class CumuloTest(unittest.TestCase):
    def setUp(self):
        self.servers = Servers()
        self.addCleanup(self.servers.close)
        for name in ("FORECAST", "AIR", "PLACES", "WARNINGS", "HERE"):
            patch = mock.patch.object(cumulo, name, self.servers.base + name.lower())
            patch.start()
            self.addCleanup(patch.stop)
        self.servers.answers = {
            "/forecast": forecast(),
            "/air": {"current": {"us_aqi": 40, "european_aqi": 20, "pm2_5": 1, "pm10": 2, "ozone": 3}},
            "/warnings": {"features": [warning()]}}

    def ask(self, *requests):
        output = io.StringIO()
        with mock.patch.object(cumulo, "log"):
            cumulo.serve([json.dumps(request) for request in requests], output)
        return [json.loads(line) for line in output.getvalue().splitlines()]

    def weather(self, place=TOWN):
        event, = self.ask({"do": "weather", "id": "7", "place": place})
        self.assertEqual((event["event"], event["id"]), ("weather", "7"))
        return event["answer"]

    def test_a_forecast_has_the_times_that_clocks_show_there(self):
        answer = self.weather()
        midnight = 1798761600  # as if it were UTC
        self.assertEqual((answer["offset"], answer["measured"]), (-18000, NEW_YEAR + 900))
        self.assertEqual([hour["time"] for hour in answer["hours"][:2]], [midnight, midnight + 3600])
        self.assertEqual([day["time"] for day in answer["days"]], [midnight, midnight + 86400])
        self.assertEqual([day["rise"] for day in answer["days"]], [midnight + 26400, None])
        self.assertEqual((len(answer["hours"]), answer["missing"]), (48, []))

    def test_an_unknown_zone_falls_back_on_its_offset(self):
        self.servers.answers["/forecast"] = forecast("Nowhere/At all", -18000)
        self.assertEqual(self.weather()["offset"], -18000)

    def test_servers_learn_a_place_roughly_and_nobody_else(self):
        self.weather()
        for path, question, headers in self.servers.asked:
            where = question.get("point") or f"{question['latitude']},{question['longitude']}"
            self.assertEqual(where, "40.71,-74.01", path)
            self.assertEqual(headers["User-Agent"], "TabulaCumulo/1.0")

    def test_warnings_are_sorted_and_tests_are_left_out(self):
        self.servers.answers["/warnings"] = {"features": [
            warning("Frost", severity="Minor"), warning("A drill", status="Test"), warning("Over", messageType="Cancel"),
            warning("Tornado Warning", severity="Extreme", ends="2027-01-01T21:00:00-05:00"), warning("Odd", severity=None)]}
        found = self.weather()["warnings"]
        self.assertEqual([one["title"] for one in found], ["Tornado Warning", "Frost", "Odd"])
        evening = 1798761600 + 20 * 3600
        self.assertEqual([(one["from"] - evening, one["until"] - evening) for one in found[:2]], [(0, 3600), (0, 19800)])
        self.assertEqual((found[0]["advice"], found[2]["severity"]), ("", "Unknown"))

    def test_only_the_united_states_are_asked_for_warnings(self):
        answer = self.weather({**TOWN, "country": "LI"})
        self.assertEqual((answer["warnings"], answer["missing"]), (None, []))
        self.assertNotIn("/warnings", [path for path, _, _ in self.servers.asked])

    def test_what_is_missing_is_said_to_be(self):
        self.servers.answers.update({"/air": 503, "/warnings": b"<html>"})
        answer = self.weather()
        self.assertEqual((answer["air"], answer["warnings"]), (None, None))
        self.assertEqual(sorted(answer["missing"]), ["air", "warnings"])

    def test_without_a_forecast_there_is_a_reason(self):
        for answer, reason in ((503, "busy"), (404, "answered 404"), (b"<html>", "cannot be read"),
                               ({"current": {}}, "cannot be read")):
            self.servers.answers["/forecast"] = answer
            event, = self.ask({"do": "weather", "id": "7", "place": TOWN})
            self.assertEqual((event["event"], event["id"]), ("problem", "7"))
            self.assertIn(reason, event["message"])
        self.servers.close()
        with mock.patch.object(self.servers, "close"):
            event, = self.ask({"do": "weather", "id": "7", "place": TOWN})
        self.assertEqual(event["message"], "There is no connection.")
        self.servers = Servers()

    def test_towns_come_before_mountains(self):
        def found(name, kind, **other):
            return {"name": name, "latitude": 1.5, "longitude": 2.5, "country_code": "AT", "feature_code": kind,
                    "country": "Austria", "admin1": "Tyrol", **other}
        self.servers.answers["/places"] = {"results": [found("Peak", "MT"), found("Town", "PPL"), found("Tyrol", "PPLA")]}
        event, = self.ask({"do": "find", "words": "x"})
        self.assertEqual([place["name"] for place in event["places"]], ["Town", "Tyrol", "Peak"])
        self.assertEqual([place["about"] for place in event["places"][:2]], ["Tyrol, Austria", "Austria"])
        self.servers.answers["/places"] = {}
        event, = self.ask({"do": "zip", "zip": "00000"})
        self.assertIsNone(event["place"])
        self.assertEqual(self.servers.asked[-1][1]["countryCode"], "US")

    def test_where_the_connection_is(self):
        self.servers.answers["/here"] = {"success": True, "city": "Vaduz", "region": "", "country": "Liechtenstein",
                                         "country_code": "LI", "latitude": 47.1, "longitude": 9.5}
        event, = self.ask({"do": "here"})
        self.assertEqual(event["place"], {"name": "Vaduz", "about": "Liechtenstein", "country": "LI", "lat": 47.1, "lon": 9.5})
        self.servers.answers["/here"] = {"success": False}
        event, = self.ask({"do": "here"})
        self.assertEqual((event["event"], event["do"]), ("problem", "here"))

    def test_bad_requests_do_no_harm(self):
        output = io.StringIO()
        with mock.patch.object(cumulo, "log"):
            cumulo.serve(["nonsense\n", "[]\n", "{}\n", "{\"do\": \"dance\"}\n"], output)
        event, = [json.loads(line) for line in output.getvalue().splitlines()]
        self.assertEqual((event["event"], event["do"]), ("problem", "dance"))

    def test_the_log_never_names_a_place(self):
        self.servers.answers = {}
        with mock.patch.object(cumulo, "log") as log, concurrent.futures.ThreadPoolExecutor(1):
            cumulo.serve([json.dumps({"do": "weather", "id": "40.7", "place": TOWN})], io.StringIO())
        self.assertTrue(log.called)
        self.assertFalse([call for call in log.call_args_list if "40" in str(call)])

    def test_a_warning_is_shown_until_it_is_tapped(self):
        with mock.patch.object(cumulo.subprocess, "run") as run:
            self.assertEqual(self.ask({"do": "warn", "title": "--Flood", "text": "Until 5 PM"}), [])
        command = run.call_args.args[0]
        self.assertEqual(command[command.index("--") + 4:command.index("--") + 6], ["--Flood", "Until 5 PM"])
        self.assertIn("{'urgency': <byte 2>}", command)


if __name__ == "__main__":
    unittest.main()
