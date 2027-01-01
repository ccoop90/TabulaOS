import calendar
import datetime
import http.server
import importlib.util
import json
import os
import queue
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path
from unittest import mock

import gi
gi.require_version("GLib", "2.0")
from gi.repository import GLib

SERVICE = Path(__file__).with_name("chronos-service.py")
spec = importlib.util.spec_from_file_location("chronos", SERVICE)
chronos = importlib.util.module_from_spec(spec)
spec.loader.exec_module(chronos)

try:
    gi.require_version("ECal", "2.0")
    HAS_CALENDARS = any(Path("/usr/share/dbus-1/services").glob("org.gnome.evolution.dataserver.Calendar*"))
except ValueError:
    HAS_CALENDARS = False
try:
    gi.require_version("GWeather", "4.0")
    HAS_CITIES = True
except ValueError:
    HAS_CITIES = False


class ClockTests(unittest.TestCase):
    def test_a_zone_tells_when_its_offset_changes(self):
        winter = calendar.timegm((2026, 12, 31, 12, 0, 0))
        self.assertEqual(chronos.offsets("America/New_York", winter),
                         {"offset": -18000, "until": calendar.timegm((2027, 3, 14, 7, 0, 0)), "then": -14400})
        self.assertEqual(chronos.offsets("Asia/Kolkata", winter), {"offset": 19800, "until": None, "then": 19800})
        self.assertRaises(ValueError, chronos.offsets, "../../etc/passwd", winter)

    def test_cities_are_found_by_the_beginnings_of_their_words(self):
        cities = chronos.Cities()
        with mock.patch.object(chronos, "weather_cities", return_value=[
                ("San Francisco", "California, United States", "America/Los_Angeles"),
                ("Zürich", "Switzerland", "Europe/Zurich")]):
            self.assertEqual([one["zone"] for one in cities.find("fran cal")], ["America/Los_Angeles"])
            self.assertEqual([one["name"] for one in cities.find("ZURI")], ["Zürich"])
        self.assertEqual(cities.find("  "), [])
        # Those of the time zones are always known.
        self.assertEqual(cities.find("tokyo")[0], {"name": "Tokyo", "where": "Japan", "zone": "Asia/Tokyo"})
        self.assertEqual(cities.find("utc")[0]["zone"], "UTC")

    @unittest.skipUnless(HAS_CITIES, "needs gir1.2-gweather-4.0")
    def test_gnome_weather_knows_cities_without_a_zone_of_their_own(self):
        self.assertEqual(chronos.Cities().find("boston mass")[0]["zone"], "America/New_York")

    def test_alarms_of_gnome_clocks_are_read(self):
        saved = {"name": "Work", "id": "abc", "hour": 6, "minute": 5, "days": [1, 5, 7],
                 "ring_time": "2027-01-01T06:05:00Z", "snooze_minutes": 5, "ring_minutes": 5}
        self.assertEqual(chronos.gnome_alarm(saved), {
            "id": "gnome-abc", "time": "06:05", "days": [0, 4, 6], "label": "Work", "snooze": 5, "on": True})
        del saved["ring_time"]
        self.assertFalse(chronos.gnome_alarm(saved)["on"])

    def test_a_reminder_says_what_when_and_where(self):
        event = {"title": "Dentist", "place": "Main St 5", "all_day": False, "from": "2026-12-31T09:00"}

        def at(day, hour):
            return time.mktime((2026, 12, day, hour, 0, 0, 0, 0, -1))
        self.assertEqual(chronos.Calendars.reminder(event, at(31, 8)), "Dentist · 9:00 AM · Main St 5")
        self.assertEqual(chronos.Calendars.reminder(event, at(30, 9)), "Dentist · Tomorrow, 9:00 AM · Main St 5")
        event.update(title="", place="", all_day=True)
        self.assertEqual(chronos.Calendars.reminder(event, at(31, 0)), "Event · Today")
        self.assertEqual(chronos.Calendars.reminder(event, at(24, 9)), "Event · Thu Dec 31")


class ZoneTests(unittest.TestCase):
    def test_another_zone_is_told_at_once(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            (root / "chronos").mkdir()
            (root / "chronos/clocks.json").write_text('[{"name": "Tokyo", "where": "Japan", "zone": "Asia/Tokyo"}]')
            script = ("import importlib.util, io, json, sys\n"
                      "spec = importlib.util.spec_from_file_location('chronos', sys.argv[1])\n"
                      "chronos = importlib.util.module_from_spec(spec); spec.loader.exec_module(chronos)\n"
                      "class Still:\n"
                      "    def __init__(self, *_): self.reloads = 0\n"
                      "    def start(self): pass\n"
                      "    def begin(self): pass\n"
                      "    def reload(self): self.reloads += 1\n"
                      "    def do(self, work, *more): work(*more)\n"
                      "chronos.Calendars = Still\n"
                      "one = chronos.Chronos(None, io.StringIO())\n"
                      "before = one.zone, one.calendars.reloads\n"
                      "(one.root / 'time-zone').write_text('Asia/Kolkata')\n"
                      "one.tick(); one.tick()\n"
                      "told = [line for line in one.output.getvalue().splitlines() if json.loads(line)['event'] == 'clocks']\n"
                      "print(json.dumps([*before, one.zone, one.calendars.reloads, len(told)]))\n")
            done = subprocess.run([sys.executable, "-c", script, str(SERVICE)], capture_output=True, text=True, check=False,
                                  env={**os.environ, "MOBILE_OS_DATA_DIR": folder, "HOME": folder, "TZ": "Europe/Berlin", "GSETTINGS_BACKEND": "memory"})
            self.assertEqual(json.loads(done.stdout or "0"), ["Europe/Berlin", 0, "Asia/Kolkata", 1, 2], done.stderr)


class ServiceTestCase(unittest.TestCase):
    """The service as the shell starts it, with a bus, a home and a clock of its own."""

    def setUp(self):
        folder = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        self.data = self.folder / "data"
        (self.folder / "run").mkdir(mode=0o700)
        # No settings daemon, and so nothing of GNOME Clocks unless a test says so.
        self.environment = {**os.environ, "HOME": folder.name, "XDG_RUNTIME_DIR": str(self.folder / "run"),
                            "XDG_DATA_HOME": str(self.folder / "share"), "XDG_CONFIG_HOME": str(self.folder / "config"),
                            "XDG_CACHE_HOME": str(self.folder / "cache"), "MOBILE_OS_DATA_DIR": str(self.data),
                            "GSETTINGS_BACKEND": "keyfile", "TZ": "Europe/Berlin", "NO_AT_BRIDGE": "1"}
        bus = subprocess.Popen(["dbus-daemon", "--session", "--print-address", "--nofork"], env=self.environment,
                               stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        self.addCleanup(bus.stdout.close)
        self.addCleanup(bus.wait)
        self.addCleanup(bus.terminate)
        self.environment["DBUS_SESSION_BUS_ADDRESS"] = bus.stdout.readline().strip()
        self.today = datetime.date.today()

    def start(self):
        with (self.folder / "log").open("a") as log:
            self.process = subprocess.Popen([sys.executable, str(SERVICE)], env=self.environment, text=True,
                                            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=log)
        self.events = queue.Queue()
        output = self.process.stdout

        def read(events=self.events):
            for line in output:
                events.put(json.loads(line))
        threading.Thread(target=read, daemon=True).start()
        self.addCleanup(self.stop, self.process)

    def stop(self, process):
        if process.poll() is None:
            process.stdin.close()
            process.wait(timeout=10)
        process.stdout.close()

    def ask(self, do, **more):
        self.process.stdin.write(json.dumps({"do": do, **more}) + "\n")
        self.process.stdin.flush()

    def wait(self, kind, fits=lambda event: True):
        end, seen = time.monotonic() + 20, []
        while time.monotonic() < end:
            try:
                event = self.events.get(timeout=max(0.01, end - time.monotonic()))
            except queue.Empty:
                break
            seen.append(event)
            if event["event"] == kind and fits(event):
                return event
        self.fail(f"no {kind}; seen {seen}; log {(self.folder / 'log').read_text()}")

    def day(self, off, clock="00:00"):
        return f"{self.today + datetime.timedelta(days=off)}T{clock}"


@unittest.skipUnless(shutil.which("dbus-daemon"), "needs dbus-daemon")
class AlarmTests(ServiceTestCase):
    def test_alarms_and_timers_are_told_when_they_change(self):
        self.start()
        first = self.wait("clock")
        self.assertIn("scheduler", first["trouble"])
        self.ask("clock", action="set-alarm", argument={"id": "a", "time": "07:30", "days": [0], "label": "Work"})
        self.assertEqual(self.wait("clock")["alarms"][0]["label"], "Work")
        self.ask("clock", action="start-timer", argument={"id": "t", "seconds": 300})
        timer = self.wait("clock", lambda event: event["timers"])["timers"][0]
        uptime = time.clock_gettime(time.CLOCK_BOOTTIME)
        self.assertTrue(290 < timer["end"] - uptime <= 300)
        self.ask("clock", action="pause-timer", argument={"id": "t"})
        self.assertIn("left", self.wait("clock", lambda event: "left" in event["timers"][0])["timers"][0])
        self.ask("clock", action="set-alarm", argument={"time": "99:00"})
        self.assertIn("07:30", self.wait("problem")["message"])
        # A change that comes from elsewhere, such as the alert window, is noticed too.
        chronos.clock.command(self.data, "delete-alarm", {"id": "a"})
        self.assertEqual(self.wait("clock")["alarms"], [])

    def test_world_clocks_are_kept_in_their_order(self):
        self.start()
        for name, zone in (("Tokyo", "Asia/Tokyo"), ("New York", "America/New_York")):
            self.ask("add_clock", name=name, where="", zone=zone)
        self.wait("clocks", lambda event: len(event["clocks"]) == 2)
        self.ask("add_clock", name="Tokyo", where="", zone="Asia/Tokyo")
        self.assertEqual(self.wait("problem")["message"], "Tokyo is already there.")
        self.ask("add_clock", name="Nowhere", where="", zone="No/Where")
        self.wait("problem")
        self.ask("raise_clock", name="New York", zone="America/New_York")
        names = [one["name"] for one in self.wait("clocks")["clocks"]]
        self.assertEqual(names, ["New York", "Tokyo"])
        self.stop(self.process)
        self.start()
        names = [one["name"] for one in self.wait("clocks")["clocks"]]
        self.assertEqual(names, ["New York", "Tokyo"])
        self.ask("remove_clock", name="New York", zone="America/New_York")
        self.assertEqual(len(self.wait("clocks")["clocks"]), 1)


@unittest.skipUnless(shutil.which("dbus-daemon") and HAS_CALENDARS,
                     "needs dbus-daemon, evolution-data-server and gir1.2-ecal-2.0")
class CalendarTests(ServiceTestCase):
    def begin(self):
        self.start()
        self.wait("calendars")
        self.ask("days", **{"from": self.day(-7)[:10], "to": self.day(35)[:10]})
        return self.wait("days")["events"]

    def save(self, **more):
        wanted = {"calendar": "system-calendar", "title": "Dentist", "place": "", "note": "", "all_day": False,
                  "from": self.day(1, "09:00"), "to": self.day(1, "09:30"), "repeat": "", "remind": [], **more}
        self.ask("save_event", wanted=wanted)

    def days(self, fits=lambda events: True):
        return self.wait("days", lambda event: fits(event["events"]))["events"]

    def reminders(self, count):
        """What the scheduler has been given, once it is that many."""
        for _ in range(200):
            found = chronos.clock.command(self.data, "status")["reminders"]
            if len(found) == count:
                return found
            time.sleep(0.05)
        self.fail(f"{found}")

    def starts(self, title, events):
        return [event["from"] for event in events if event["title"] == title]

    def test_an_event_is_entered_changed_and_deleted(self):
        self.assertEqual(self.begin(), [])
        self.save(title=" The  dentist ", place="Main St", note="Bring\nthe card", remind=[10])
        event = self.days()[0]
        self.assertEqual((event["title"], event["place"], event["note"], event["from"], event["to"]),
                         ("The dentist", "Main St", "Bring\nthe card", self.day(1, "09:00"), self.day(1, "09:30")))
        self.assertEqual((event["remind"], event["series"], event["editable"]), ([10], False, True))
        ahead = self.wait("ahead", lambda event: event["events"])
        self.assertEqual(ahead["events"][0]["uid"], event["uid"])
        reminder = self.reminders(1)[0]
        self.assertEqual(reminder["text"], "The dentist · 9:00 AM · Main St")
        due = datetime.datetime.fromtimestamp(reminder["due"], chronos.zoneinfo.ZoneInfo("Europe/Berlin"))
        self.assertEqual(due.strftime("%Y-%m-%dT%H:%M"), self.day(1, "08:50"))
        # The reminder stays if the page does not say anything about it.
        self.save(uid=event["uid"], rid="", title="Dentist", all_day=True, remind=None,
                  **{"from": self.day(2), "to": self.day(4)})
        changed = self.days()
        self.assertEqual([(one["title"], one["all_day"], one["from"], one["to"], one["remind"], one["place"])
                          for one in changed], [("Dentist", True, self.day(2), self.day(4), [10], "")])
        for wrong in ({"title": " "}, {"to": self.day(1, "08:00")}, {"calendar": "nowhere"}):
            self.save(**wrong)
            self.wait("not_saved")
        self.ask("delete_event", calendar="system-calendar", uid=event["uid"], rid="", scope="all")
        self.assertEqual(self.days(), [])
        self.reminders(0)

    def test_one_day_the_rest_or_all_of_a_series_change(self):
        self.begin()
        self.save(title="Standup", repeat="FREQ=DAILY;COUNT=10")
        events = self.days()
        self.assertEqual(self.starts("Standup", events), [self.day(off, "09:00") for off in range(1, 11)])
        third, eighth = events[2], events[7]

        def changed(event, scope, title, off, clock, **more):
            self.save(uid=event["uid"], rid=event["rid"], scope=scope, title=title, repeat=None,
                      **{"from": self.day(off, clock), "to": self.day(off, "23:00")}, **more)
        changed(third, "one", "Late standup", 3, "11:00")
        events = self.days()
        self.assertEqual(self.starts("Late standup", events), [self.day(3, "11:00")])
        self.assertEqual(len(self.starts("Standup", events)), 9)
        changed(eighth, "later", "Short standup", 8, "08:00")
        events = self.days()
        self.assertEqual(self.starts("Short standup", events), [self.day(off, "08:00") for off in (8, 9, 10)])
        self.assertEqual(len(self.starts("Standup", events)), 6)
        # The whole series moves by as much as the day on the page.
        second = next(one for one in events if one["from"] == self.day(2, "09:00"))
        changed(second, "all", "Meeting", 3, "10:00")
        events = self.days()
        self.assertIn(self.day(2, "10:00"), self.starts("Meeting", events))
        self.assertEqual(min(self.starts("Meeting", events)), self.day(2, "10:00"))
        # The day that differs from the series moves with it, and still stands for the one it replaced.
        self.assertEqual(self.starts("Late standup", events), [self.day(4, "11:00")])
        self.assertNotIn(self.day(4, "10:00"), self.starts("Meeting", events))
        one = next(event for event in events if event["from"] == self.day(2, "10:00"))
        self.ask("delete_event", calendar="system-calendar", uid=one["uid"], rid=one["rid"], scope="one")
        events = self.days()
        self.assertNotIn(self.day(2, "10:00"), self.starts("Meeting", events))
        # What was left out stays out, whatever else happens to the series.
        one = next(event for event in events if event["from"] == self.day(6, "10:00"))
        self.ask("delete_event", calendar="system-calendar", uid=one["uid"], rid=one["rid"], scope="one")
        self.assertNotIn(self.day(6, "10:00"), self.starts("Meeting", self.days()))
        self.ask("add_calendar", name="Work")
        work = self.wait("calendar_added")["id"]
        one = next(event for event in events if event["from"] == self.day(5, "10:00"))
        self.save(calendar=work, was_in="system-calendar", uid=one["uid"], rid=one["rid"], title="Talk", repeat=None,
                  **{"from": self.day(5, "12:00"), "to": self.day(5, "13:00")})
        events = self.days(lambda events: self.starts("Talk", events) and not self.starts("Meeting", events))
        self.assertEqual(self.starts("Talk", events), [self.day(off, "12:00") for off in (3, 5, 7, 8)])
        self.assertEqual(self.starts("Late standup", events), [self.day(4, "11:00")])
        self.assertEqual({event["calendar"] for event in events if event["title"] != "Short standup"}, {work})
        one = next(event for event in events if event["title"] == "Talk")
        self.ask("delete_event", calendar=work, uid=one["uid"], rid=one["rid"], scope="all")
        self.assertEqual({event["title"] for event in self.days()}, {"Short standup"})

    def test_a_series_keeps_its_hour_when_the_clocks_change(self):
        self.begin()
        self.ask("days", **{"from": "2027-03-22", "to": "2027-04-05"})
        self.days()
        self.save(title="Run", repeat="FREQ=WEEKLY", **{"from": "2027-03-23T07:00", "to": "2027-03-23T08:00"})
        events = self.days()
        self.assertEqual(self.starts("Run", events), ["2027-03-23T07:00", "2027-03-30T07:00"])
        # The last day belongs to the series, also for an event late in the evening.
        self.save(title="Run", uid=events[0]["uid"], rid=events[0]["rid"], repeat="FREQ=DAILY;UNTIL=20270325",
                  **{"from": "2027-03-23T23:30", "to": "2027-03-23T23:45"})
        events = self.days()
        self.assertEqual(events[0]["repeat"], "FREQ=DAILY;UNTIL=20270325")
        self.assertEqual(self.starts("Run", events),
                         ["2027-03-23T23:30", "2027-03-24T23:30", "2027-03-25T23:30"])

    def test_calendars_are_added_hidden_and_removed(self):
        self.begin()
        self.ask("add_calendar", name="Work")
        work = self.wait("calendar_added")["id"]
        self.wait("calendars", lambda event: any(one["id"] == work for one in event["calendars"]))
        self.save(title="Report", calendar=work)
        self.assertEqual(self.starts("Report", self.days(bool)), [self.day(1, "09:00")])
        event = self.wait("ahead", lambda event: event["events"])["events"][0]
        # To another calendar.
        self.save(title="Report", calendar="system-calendar", was_in=work, uid=event["uid"], rid="")
        self.assertEqual([one["calendar"] for one in self.days(bool)], ["system-calendar"])
        self.ask("show_calendar", id="system-calendar", shown=False)
        self.assertEqual(self.days(), [])
        self.ask("show_calendar", id="system-calendar", shown=True)
        self.days(bool)
        self.ask("remove_calendar", id=work)
        self.wait("calendars", lambda event: all(one["id"] != work for one in event["calendars"]))
        self.ask("remove_calendar", id="system-calendar")
        self.assertIn("cannot be removed", self.wait("problem")["message"])

    def test_an_invitation_in_a_file_is_shown_before_it_is_added(self):
        self.begin()
        file = self.folder / "invite.ics"
        start = (self.today + datetime.timedelta(days=3)).strftime("%Y%m%d")
        file.write_text(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Example//EN\r\nMETHOD:REQUEST\r\n"
            "BEGIN:VTIMEZONE\r\nTZID:Plus Three\r\nBEGIN:STANDARD\r\nDTSTART:19700101T000000\r\n"
            "TZOFFSETFROM:+0300\r\nTZOFFSETTO:+0300\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n"
            f"BEGIN:VEVENT\r\nUID:meeting@example.com\r\nDTSTART;TZID=\"Plus Three\":{start}T120000\r\n"
            f"DTEND;TZID=\"Plus Three\":{start}T130000\r\nSUMMARY:Planning\\, part 2\r\n"
            "ATTENDEE:mailto:me@example.com\r\nEND:VEVENT\r\n"
            f"BEGIN:VEVENT\r\nDTSTART;VALUE=DATE:{start}\r\nSUMMARY:Nameless\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n")
        self.ask("read_file", file=str(file))
        found = self.wait("found")
        zone = datetime.datetime.fromisoformat(self.day(3, "09:00")).replace(tzinfo=datetime.timezone.utc)
        berlin = zone.astimezone(chronos.zoneinfo.ZoneInfo("Europe/Berlin")).strftime("%Y-%m-%dT%H:%M")
        self.assertEqual(found["events"][0]["from"], berlin)
        self.assertEqual((found["count"], [one["title"] for one in found["events"]]),
                         (2, ["Planning, part 2", "Nameless"]))
        for _ in range(2):  # The same file again changes nothing.
            self.ask("read_file", file=str(file))
            self.wait("found")
            self.ask("add_found", calendar="system-calendar")
            self.assertEqual(self.wait("added")["note"], "2 events added.")
        self.ask("days", **{"from": self.day(0)[:10], "to": self.day(20)[:10]})
        events = self.days(lambda events: len(events) >= 2)
        self.assertEqual([(one["title"], one["from"]) for one in events],
                         [("Nameless", self.day(3)), ("Planning, part 2", berlin)])
        # A day of a series in another zone is changed on the phone, and the zone stays.
        file.write_text(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Example//EN\r\nBEGIN:VEVENT\r\nUID:far\r\n"
            "DTSTART;TZID=Asia/Tokyo:20270310T180000\r\nDTEND;TZID=Asia/Tokyo:20270310T190000\r\n"
            "RRULE:FREQ=WEEKLY\r\nSUMMARY:Far call\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n")
        self.ask("read_file", file=str(file))
        self.wait("found")
        self.ask("add_found", calendar="system-calendar")
        self.ask("days", **{"from": "2027-03-01", "to": "2027-04-01"})
        events = self.days(lambda events: self.starts("Far call", events))
        # Tokyo does not change its clocks.
        self.assertEqual(self.starts("Far call", events),
                         ["2027-03-10T10:00", "2027-03-17T10:00", "2027-03-24T10:00", "2027-03-31T11:00"])
        self.assertEqual(events[0]["zone"], "Asia/Tokyo")
        self.save(title="Far call", uid="far", rid=events[1]["rid"], scope="all", repeat=None,
                  **{"from": "2027-03-17T11:00", "to": "2027-03-17T11:30"})
        events = self.days(lambda events: self.starts("Far call", events))
        self.assertEqual(self.starts("Far call", events),
                         ["2027-03-10T11:00", "2027-03-17T11:00", "2027-03-24T11:00", "2027-03-31T12:00"])
        file.write_text("Hello")
        self.ask("read_file", file=str(file))
        self.assertIn("calendar file", self.wait("problem")["message"])

    def test_events_of_old_calendar_move_in(self):
        old = self.data / "calendar"
        old.mkdir(parents=True)
        when = (self.today + datetime.timedelta(days=1)).strftime("%Y%m%dT180000")
        (old / "18c-0.ics").write_bytes((
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Mobile OS//Calendar//EN\r\nBEGIN:VEVENT\r\n"
            f"DTSTART:{when}\r\nSUMMARY:Dinner\\, late\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n").encode())
        (old / "broken.ics").write_text("nonsense")
        events = self.begin()
        self.assertEqual([(one["title"], one["from"]) for one in events], [("Dinner, late", self.day(1, "18:00"))])
        self.assertEqual(sorted(path.name for path in old.iterdir()), ["broken.ics", "moved"])
        self.assertTrue((old / "moved/18c-0.ics").is_file())

    def test_a_published_calendar_is_followed(self):
        day = (self.today + datetime.timedelta(days=2)).strftime("%Y%m%d")
        body = ("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Example//EN\r\nBEGIN:VEVENT\r\nUID:h1\r\n"
                f"DTSTART;VALUE=DATE:{day}\r\nSUMMARY:Holiday\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n").encode()

        class Web(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                self.send_response(200)
                self.send_header("Content-Type", "text/calendar")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, *_):
                pass
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Web)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        self.environment.update(http_proxy="", HTTP_PROXY="", no_proxy="127.0.0.1")
        self.begin()
        self.ask("subscribe", link="ftp://example.com/x.ics")
        self.assertIn("https://", self.wait("not_saved")["message"])
        self.ask("subscribe", link=f"http://127.0.0.1:{server.server_port}/holidays.ics")
        added = self.wait("calendar_added")["id"]
        events = self.days(bool)
        self.assertEqual([(one["title"], one["editable"], one["calendar"]) for one in events],
                         [("Holiday", False, added)])


if __name__ == "__main__":
    unittest.main()
