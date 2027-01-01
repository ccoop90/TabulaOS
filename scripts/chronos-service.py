#!/usr/bin/python3
"""What Tabula Chronos needs besides its pages: the calendars, the cities of the world clocks, and a
way to the alarms and timers, which `clock-service.py` keeps.

The calendars are those of Evolution Data Server, which also holds what online accounts synchronize.
Requests and events are one JSON object per line. Times of events are written in the phone's own
time, as "2026-12-31T09:00".
"""
import datetime
import hashlib
import importlib.util
import json
import os
import re
import sys
import threading
import time
import unicodedata
import zoneinfo
from pathlib import Path

import gi

gi.require_version("GLib", "2.0")
from gi.repository import Gio, GLib, GObject  # noqa: E402

MAX_FILE_BYTES = 10 * 1024 * 1024
MAX_EVENTS = 2000  # in one month on screen
HOME_DAYS = 60  # How far ahead Home looks for the next event.
REMIND_DAYS = 8
SETTLE_MILLISECONDS = 400  # Calendars that synchronize change many events at once.
AGAIN_SECONDS = 3600  # What is to come is worked out again after this.
SHOWN_FOUND = 50
MOST_CLOCKS = 50
ZONES = Path("/usr/share/zoneinfo")
MINUTE = "%Y-%m-%dT%H:%M"

spec = importlib.util.spec_from_file_location("clock_service", Path(__file__).with_name("clock-service.py"))
clock = importlib.util.module_from_spec(spec)
spec.loader.exec_module(clock)


def log(message):
    print(f"chronos: {message}", file=sys.stderr, flush=True)


def one_line(value):
    return " ".join(str(value or "").split())


def explain(error):
    if isinstance(error, GLib.Error):
        Gio.DBusError.strip_remote_error(error)
        return error.message.strip() or "Something went wrong."
    text = str(error) or type(error).__name__
    return text[0].upper() + text[1:] + ("" if text[-1] in ".!?" else ".")


def write_json(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = path.with_name(f"{path.name}.{os.getpid()}.tmp")
    try:
        temporary.write_text(json.dumps(value), encoding="utf-8")
        os.replace(temporary, path)
    finally:
        temporary.unlink(missing_ok=True)


def read_json(path, otherwise):
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except FileNotFoundError:
        return otherwise
    except (OSError, ValueError) as error:
        log(f"{path}: {error}")
        return otherwise


def day_of(text):
    return datetime.date.fromisoformat(text[:10])


def moment_of(text):
    return datetime.datetime.strptime(text, MINUTE)


def clock_time(moment):
    return f"{moment.hour % 12 or 12}:{moment.minute:02} {'AM' if moment.hour < 12 else 'PM'}"


def system_zone():
    """The name of the phone's time zone, such as Europe/Berlin."""
    name = os.environ.get("TZ", "").lstrip(":")
    if not name:
        try:
            name = str(Path("/etc/localtime").resolve(strict=True).relative_to(ZONES.resolve()))
        except (OSError, ValueError):
            name = "UTC"
    return name.removeprefix("posix/").removeprefix("right/")


# World clocks


def plain(text):
    """Letters without their accents, so that Zurich finds Zürich."""
    parts = unicodedata.normalize("NFKD", text.casefold())
    return "".join(letter for letter in parts if not unicodedata.combining(letter))


def weather_cities():
    """The cities that GNOME Weather knows, with their time zones."""
    gi.require_version("GWeather", "4.0")
    from gi.repository import GWeather
    found, level = [], GWeather.LocationLevel

    def walk(place, country, region):
        kind = place.get_level()
        if kind == level.COUNTRY:
            country = place.get_name()
        elif kind == level.ADM1:
            region = place.get_name()
        elif kind == level.CITY:
            zone = place.get_timezone()
            if zone:
                found.append((place.get_name(), ", ".join(filter(None, (region, country))),
                              zone.get_identifier()))
            return
        child = place.next_child(None)
        while child:
            walk(child, country, region)
            child = place.next_child(child)
    walk(GWeather.Location.get_world(), "", "")
    return found


def zone_cities():
    """The cities that time zones are named after."""
    countries = dict(line.split("\t")[:2] for line in (ZONES / "iso3166.tab").read_text(
        encoding="utf-8").splitlines() if line and line[0] != "#")
    found = []
    for line in (ZONES / "zone.tab").read_text(encoding="utf-8").splitlines():
        if line and line[0] != "#":
            code, _, zone = line.split("\t")[:3]
            found.append((zone.rsplit("/", 1)[-1].replace("_", " "), countries.get(code, code), zone))
    return found


class Cities:
    def __init__(self):
        self.lock, self.known = threading.Lock(), None

    def load(self):
        with self.lock:
            if self.known is None:
                try:
                    known = weather_cities()
                except (ImportError, ValueError, GLib.Error) as error:
                    log(f"only the cities of time zones can be found: {error}")
                    known = []
                names = {plain(name) for name, _, _ in known}
                known += [city for city in zone_cities() if plain(city[0]) not in names]
                known.append(("UTC", "Coordinated Universal Time", "UTC"))
                self.known = [(plain(f"{name} {where}"), name, where, zone) for name, where, zone in known]
        return self.known

    def find(self, words):
        wanted = plain(words).split()
        if not wanted:
            return []
        found = []
        for text, name, where, zone in self.load():
            parts = text.replace(",", " ").split()
            if all(any(part.startswith(word) for part in parts) for word in wanted):
                begins = text.startswith(" ".join(wanted))
                found.append((not begins, len(name) if begins else 0, name, where, zone))
        return [{"name": name, "where": where, "zone": zone} for _, _, name, where, zone in sorted(found)[:40]]


def offset_at(zone, moment):
    return int(datetime.datetime.fromtimestamp(moment, zone).utcoffset().total_seconds())


def offsets(name, now):
    """How far a zone is from UTC, until when, and how far after that."""
    zone = zoneinfo.ZoneInfo(name)
    first = offset_at(zone, now)
    early, late = now, now
    for _ in range(53):
        late += 7 * 86400
        if offset_at(zone, late) != first:
            break
        early = late
    else:
        return {"offset": first, "until": None, "then": first}
    early, late = int(early), int(late)
    while late - early > 1:
        middle = (early + late) // 2
        if offset_at(zone, middle) == first:
            early = middle
        else:
            late = middle
    return {"offset": first, "until": late, "then": offset_at(zone, late)}


# Calendars


class Calendars(threading.Thread):
    """Everything about the calendars happens on this thread, which also hears of their changes."""

    def __init__(self, chronos):
        super().__init__(name="chronos-calendars", daemon=True)
        self.chronos = chronos
        self.context = GLib.MainContext()
        self.registry = None
        self.clients, self.views = {}, {}
        self.window = None
        self.settling = None
        self.found = None
        self.problems, self.told = {}, {}

    def run(self):
        self.context.push_thread_default()
        GLib.MainLoop.new(self.context, False).run()

    def do(self, job, *arguments, event="problem"):
        def work(*_):
            try:
                job(*arguments)
            except Exception as error:  # A calendar that fails must not end the thread.
                log(f"{getattr(job, '__name__', job)}: {type(error).__name__}: {explain(error)}")
                self.chronos.emit({"event": event, "message": explain(error)})
            return GLib.SOURCE_REMOVE
        self.later(0, work)

    def later(self, milliseconds, work):
        source = GLib.timeout_source_new(milliseconds) if milliseconds else GLib.idle_source_new()
        source.set_priority(GLib.PRIORITY_DEFAULT)
        source.set_callback(work)
        source.attach(self.context)
        return source

    def begin(self):
        for name, version in (("EDataServer", "1.2"), ("ECal", "2.0"), ("ICalGLib", "3.0")):
            gi.require_version(name, version)
        from gi.repository import ECal, EDataServer, ICalGLib
        self.data, self.cal, self.ical = EDataServer, ECal, ICalGLib
        self.kind = EDataServer.SOURCE_EXTENSION_CALENDAR
        self.registry = EDataServer.SourceRegistry.new_sync(None)
        for signal in ("source-added", "source-removed", "source-changed", "source-enabled", "source-disabled"):
            self.registry.connect(signal, lambda _, source: source.has_extension(self.kind) and self.changed())
        self.take_old_events()
        self.reload()

    def ready(self):
        if self.registry is None:
            raise ValueError("The calendars are not available. They need evolution-data-server.")

    def zone(self):
        return self.ical.Timezone.get_builtin_timezone(system_zone()) or self.ical.Timezone.get_utc_timezone()

    def tell(self, event):
        """Passes an event on, unless it says what the last one of its kind has said."""
        if self.told.get(event["event"]) != event:
            self.told[event["event"]] = event
            self.chronos.emit(event)

    # The calendars themselves

    def sources(self):
        return [source for source in self.registry.list_enabled(self.kind)]

    def source(self, identifier):
        source = self.registry.ref_source(identifier)
        if source is None or not source.has_extension(self.kind):
            raise ValueError("This calendar is no longer there.")
        return source

    def client(self, source):
        identifier = source.get_uid()
        if identifier not in self.clients:
            # The largest number means not to wait for an account's server. What is stored is
            # ready at once, and the rest is heard of as a change.
            client = self.cal.Client.connect_sync(source, self.cal.ClientSourceType.EVENTS, 2**32 - 1, None)
            # The client's own `connect` is another one.
            GObject.Object.connect(client, "backend-died", lambda *_: self.lost(identifier))
            GObject.Object.connect(client, "notify::readonly", lambda *_: self.changed())
            _, view = client.get_view_sync("#t", None)
            for signal in ("objects-added", "objects-modified", "objects-removed"):
                view.connect(signal, lambda *_: self.changed())
            view.start()
            self.clients[identifier], self.views[identifier] = client, view
        client = self.clients[identifier]
        client.set_default_timezone(self.zone())
        return client

    def lost(self, identifier):
        self.clients.pop(identifier, None)
        self.views.pop(identifier, None)
        self.changed()

    def changed(self):
        """Tells anew what there is, once it has been quiet for a moment."""
        if self.settling:
            self.settling.destroy()

        def settle(*_):
            self.settling = None
            self.do(self.reload)
            return GLib.SOURCE_REMOVE
        self.settling = self.later(SETTLE_MILLISECONDS, settle)

    def account(self, source):
        """The account that a calendar comes from, or nothing for one that is only here."""
        parent = self.registry.ref_source(source.get_parent() or "")
        while parent is not None:
            if parent.has_extension(self.data.SOURCE_EXTENSION_COLLECTION):
                return parent.get_display_name()
            parent = self.registry.ref_source(parent.get_parent() or "")
        return ""

    def reload(self):
        self.ready()
        here = {source.get_uid() for source in self.sources()}
        for gone in set(self.clients) - here:
            del self.clients[gone], self.views[gone]
        self.problems = {name: text for name, text in self.problems.items() if name in here}
        calendars, default = [], self.registry.ref_default_calendar()
        for source in self.sources():
            extension, editable = source.get_extension(self.kind), False
            try:
                editable = not self.client(source).is_readonly()
                self.problems.pop(source.get_uid(), None)
            except GLib.Error as error:  # The others still work.
                self.trouble(source, error)
            calendars.append({
                "id": source.get_uid(), "name": source.get_display_name(),
                "account": self.account(source), "shown": extension.get_selected(), "editable": editable,
                "linked": extension.get_backend_name() == "webcal",
                "removable": source.get_removable() and not self.account(source),
                "default": default is not None and source.get_uid() == default.get_uid()})
        calendars.sort(key=lambda one: (not one["default"], one["account"], one["name"].casefold()))
        self.tell({"event": "calendars", "calendars": calendars})
        self.send_window()
        self.look_ahead()
        self.tell({"event": "calendar_trouble", "message": "\n".join(self.problems.values())})

    def trouble(self, source, error):
        text = f"{source.get_display_name()}: {explain(error)}"
        if self.problems.get(source.get_uid()) != text:
            log(text)
        self.problems[source.get_uid()] = text

    def show(self, identifier, shown):
        source = self.source(identifier)
        source.get_extension(self.kind).set_selected(bool(shown))
        source.write_sync(None)
        self.changed()

    def add_calendar(self, name):
        self.ready()
        name = one_line(name)
        if not name:
            raise ValueError("Enter a name for the calendar.")
        self.add_source(name, "local", "local-stub")

    def add_source(self, name, backend, parent):
        source = self.data.Source.new(None, None)
        source.set_display_name(name)
        source.set_parent(parent)
        extension = source.get_extension(self.kind)
        extension.set_backend_name(backend)
        extension.set_selected(True)
        return source if backend == "webcal" else self.commit(source)

    def commit(self, source):
        self.registry.commit_source_sync(source, None)
        self.chronos.emit({"event": "calendar_added", "id": source.get_uid()})
        self.changed()

    def subscribe(self, link):
        """Follows a calendar that somebody publishes on the web."""
        self.ready()
        link = link.strip()
        for start in ("webcal://", "webcals://"):
            if link.lower().startswith(start):
                link = "https://" + link[len(start):]
        try:
            address = GLib.Uri.parse(link, GLib.UriFlags.ENCODED)
        except GLib.Error:
            address = None
        if address is None or address.get_scheme() not in ("http", "https") or not address.get_host():
            raise ValueError("Enter a link that starts with https:// or webcal://.")
        name = Path(address.get_path()).stem or "calendar"
        source = self.add_source(f"{name} ({address.get_host()})", "webcal", "webcal-stub")
        web = source.get_extension(self.data.SOURCE_EXTENSION_WEBDAV_BACKEND)
        web.set_uri(address)
        login = source.get_extension(self.data.SOURCE_EXTENSION_AUTHENTICATION)
        login.set_host(address.get_host())
        login.set_method("none")
        source.get_extension(self.data.SOURCE_EXTENSION_SECURITY).set_secure(address.get_scheme() == "https")
        self.commit(source)

    def remove_calendar(self, identifier):
        source = self.source(identifier)
        if not source.get_removable() or self.account(source):
            raise ValueError("This calendar belongs to an account or to the phone and cannot be removed.")
        source.remove_sync(None)
        self.changed()

    def synchronize(self):
        self.ready()
        for source in self.sources():
            client = self.clients.get(source.get_uid())
            if client is not None and client.check_refresh_supported():
                try:
                    client.refresh_sync(None)
                except GLib.Error as error:
                    self.trouble(source, error)
        self.changed()

    # Events

    def civil(self, moment):
        """A moment in the phone's own time. Days and floating times have none to convert."""
        if not moment.is_date():
            zone = moment.get_timezone()
            if zone is not None:
                moment = moment.convert_to_zone(self.zone())
        text = moment.as_ical_string()
        when = datetime.datetime(int(text[:4]), int(text[4:6]), int(text[6:8]))
        return when if moment.is_date() else when.replace(hour=int(text[9:11]), minute=int(text[11:13]))

    def instances(self, first, last):
        """All events that touch the days from `first` up to but without `last`."""
        found = []
        begin, end = (int(time.mktime((day + datetime.timedelta(days=off)).timetuple()))
                      for day, off in ((first, -1), (last, 1)))
        for source in self.sources():
            if not source.get_extension(self.kind).get_selected():
                continue
            try:
                client = self.client(source)
                for event in self.occurrences(client, begin, end):
                    if (len(found) < MAX_EVENTS and moment_of(event["from"]).date() < last
                            and self.last_day(event) >= first):
                        found.append({**event, "calendar": source.get_uid(), "editable": not client.is_readonly()})
            except GLib.Error as error:
                self.trouble(source, error)
        found.sort(key=lambda one: (one["from"][:10], not one["all_day"], one["from"], one["title"].casefold()))
        return found

    def times(self, part, keeper):
        """When an event begins and ends, or nothing. Parts only name their time zones, which the
        keeper knows: the calendar or the file that they are from."""
        found = []
        for moment, kind in ((part.get_dtstart(), self.ical.PropertyKind.DTSTART_PROPERTY),
                             (part.get_dtend(), self.ical.PropertyKind.DTEND_PROPERTY)):
            if moment is None or moment.is_null_time():
                found.append(None)
                continue
            line = part.get_first_property(kind)
            name = line and line.get_first_parameter(self.ical.ParameterKind.TZID_PARAMETER)
            if name and not moment.is_date() and not moment.is_utc():
                moment.set_timezone(self.named_zone(name.get_tzid(), keeper))
            found.append(moment)
        return found

    def named_zone(self, name, keeper):
        try:
            if isinstance(keeper, self.cal.Client):
                known = keeper.get_timezone_sync(name, None)
                known = known[1] if isinstance(known, tuple) else known
            else:
                known = keeper.get_timezone(name)
        except (GLib.Error, TypeError):
            known = None
        builtin = self.ical.Timezone.get_builtin_timezone
        return known or self.ical.Timezone.get_builtin_timezone_from_tzid(name) or builtin(name) or self.zone()

    def occurrences(self, client, begin, end):
        """What happens between two moments. Each series is asked for on its own, because the call
        for all of them leaves out the days that differ from their series."""
        when = [time.strftime("%Y%m%dT%H%M%SZ", time.gmtime(moment)) for moment in (begin, end)]
        _, parts = client.get_object_list_sync(
            '(occur-in-time-range? (make-time "%s") (make-time "%s"))' % tuple(when), None)
        kinds, found, series = self.ical.PropertyKind, [], {}
        for part in parts:
            start, stop = self.times(part, client)
            special = any(part.get_first_property(kind) is not None for kind in (
                kinds.RRULE_PROPERTY, kinds.RDATE_PROPERTY, kinds.RECURRENCEID_PROPERTY))
            if special or stop is None:
                series[part.get_uid()] = part
            elif start is not None:
                found.append(self.describe(part, start, stop))

        def take(part, start, stop, *_):
            found.append(self.describe(part, start, stop))
            return len(found) < 2 * MAX_EVENTS
        for uid, part in series.items():
            try:
                part = self.part(client, uid, "")
            except ValueError:
                pass  # An invitation to a single day of a series.
            client.generate_instances_for_object_sync(part, begin, end, None, take, None)
        return found

    @staticmethod
    def last_day(event):
        start, end = moment_of(event["from"]), moment_of(event["to"])
        return max(start, end - datetime.timedelta(minutes=1)).date()

    def describe(self, part, start, stop):
        rule = part.get_first_property(self.ical.PropertyKind.RRULE_PROPERTY)
        recurrence = part.get_recurrenceid()
        rid = "" if recurrence is None or recurrence.is_null_time() else recurrence.as_ical_string()
        zone = start.get_timezone()
        where = zone.get_location() if zone is not None else None
        event = {
            "uid": part.get_uid(), "rid": rid, "title": one_line(part.get_summary()),
            "place": one_line(part.get_location()), "note": (part.get_description() or "").strip()[:5000],
            "from": self.civil(start).strftime(MINUTE), "to": self.civil(stop).strftime(MINUTE),
            "all_day": start.is_date(), "repeat": self.local_rule(rule.get_rrule().to_string()) if rule else "",
            "series": bool(rid), "remind": self.reminders(part),
            "zone": where if where and where != system_zone() and where != "UTC" else ""}
        return event

    def local_rule(self, rule):
        """A rule whose last day is the one on the phone."""
        last = re.search(r"UNTIL=(\d{8}T\d{6}Z)", rule)
        if not last:
            return rule
        end = self.ical.Time.new_from_string(last[1]).convert_to_zone(self.zone())
        return rule.replace(last[0], "UNTIL=" + end.as_ical_string()[:8])

    def alarms(self, part):
        alarm = part.get_first_component(self.ical.ComponentKind.VALARM_COMPONENT)
        while alarm is not None:
            yield alarm
            alarm = part.get_next_component(self.ical.ComponentKind.VALARM_COMPONENT)

    def reminders(self, part):
        """How many minutes before the event its reminders are due."""
        found = set()
        for alarm in self.alarms(part):
            trigger = alarm.get_first_property(self.ical.PropertyKind.TRIGGER_PROPERTY)
            related = trigger and trigger.get_first_parameter(self.ical.ParameterKind.RELATED_PARAMETER)
            if not trigger or related and related.get_related() == self.ical.ParameterRelated.END:
                continue
            if trigger.get_trigger().get_time().is_null_time():
                found.add(-trigger.get_trigger().get_duration().as_int() // 60)
        return sorted(found)

    def show_days(self, first, last):
        self.window = (day_of(first), day_of(last))
        if (self.window[1] - self.window[0]).days not in range(1, 100):
            self.window = None
            raise ValueError("That is not a span of days.")
        if self.registry is not None:
            self.send_window()

    def send_window(self):
        if self.window:
            first, last = self.window
            self.tell({"event": "days", "from": first.isoformat(), "to": last.isoformat(),
                       "events": self.instances(first, last)})

    def look_ahead(self, quiet=None):
        """Home's calendar zone and the reminders. `quiet` is an event that was entered just now:
        whoever did so needs no reminder whose time has passed already."""
        today = datetime.date.today()
        # This week, whichever day it begins on.
        begin = today - datetime.timedelta(days=6)
        ahead = self.instances(begin, today + datetime.timedelta(days=HOME_DAYS))
        self.tell({"event": "ahead", "from": begin.isoformat(), "events": ahead[:300]})
        now, wanted, late = time.time(), [], []
        limit = today + datetime.timedelta(days=REMIND_DAYS)
        for event in ahead:
            start = moment_of(event["from"])
            if start.date() > limit + datetime.timedelta(days=28):
                break
            # That of a whole day counts from its first midnight.
            begins = time.mktime(start.timetuple())
            ends = time.mktime(moment_of(event["to"]).timetuple())
            for minutes in event["remind"]:
                due = begins - 60 * minutes
                if max(ends, begins + 60) <= now or due > now + REMIND_DAYS * 86400:
                    continue
                name = hashlib.sha256(json.dumps(
                    [event["calendar"], event["uid"], event["rid"], int(due)]).encode()).hexdigest()[:16]
                wanted.append({"id": name, "due": due, "text": self.reminder(event, due)})
                if quiet == (event["calendar"], event["uid"]) and due <= now:
                    late.append(name)
        self.chronos.remind(wanted, late)

    @staticmethod
    def reminder(event, due):
        start = moment_of(event["from"])
        days = (start.date() - datetime.date.fromtimestamp(due)).days
        day = {0: "", 1: "Tomorrow"}.get(days, start.strftime("%a %b ") + str(start.day))
        when = ", ".join(filter(None, (day, "" if event["all_day"] else clock_time(start)))) or "Today"
        return " \u00b7 ".join(filter(None, (event["title"] or "Event", when, event["place"])))

    def moment(self, text, all_day, zone):
        """A time that was entered on the phone, in the zone that the event is kept in."""
        when = moment_of(text)
        if all_day:
            return self.ical.Time.new_from_string(when.strftime("%Y%m%d"))
        moment = self.ical.Time.new_from_string(when.strftime("%Y%m%dT%H%M00"))
        moment.set_timezone(self.zone())
        return moment if zone is None else moment.convert_to_zone(zone)

    def part(self, client, uid, rid):
        try:
            part = client.get_object_sync(uid, rid or None, None)
        except GLib.Error as error:
            raise ValueError(f"The event was not found: {explain(error)}") from error
        part = part[1] if isinstance(part, tuple) else part
        if part.isa() == self.ical.ComponentKind.VCALENDAR_COMPONENT:
            # The series together with the days that differ from it.
            part = part.get_first_component(self.ical.ComponentKind.VEVENT_COMPONENT)
        return part

    def one_day(self, client, uid, rid):
        """One day of a series, whether or not it already differs from the others."""
        try:
            return self.part(client, uid, rid)
        except ValueError:
            series = self.part(client, uid, "")
            zone, when = self.zone_of(series, client), self.ical.Time.new_from_string(rid)
            local = zone is not None and not when.is_date() and not rid.endswith("Z")
            if local:
                when.set_timezone(zone)
            day = self.cal.util_construct_instance(series, when)
            if day is None:
                raise
            # Without its zone, nobody would know which day of the series this is.
            self.drop(day, self.ical.PropertyKind.RECURRENCEID_PROPERTY)
            name = self.ical.Property.new_recurrenceid(when)
            if local:
                name.set_parameter(self.ical.Parameter.new_tzid(zone.get_tzid()))
            day.add_property(name)
            return day

    def drop(self, part, kind):
        one = part.get_first_property(kind)
        while one is not None:
            part.remove_property(one)
            one = part.get_first_property(kind)

    def fill(self, part, wanted, zone):
        """Changes what the page shows and leaves everything else about the event alone."""
        all_day = bool(wanted["all_day"])
        first, last = moment_of(wanted["from"]), moment_of(wanted["to"])
        if last < first or all_day and last == first:
            raise ValueError("The event ends before it begins.")
        kinds = self.ical.PropertyKind
        for kind in (kinds.DTSTART_PROPERTY, kinds.DTEND_PROPERTY, kinds.DURATION_PROPERTY):
            self.drop(part, kind)
        start, stop = (self.moment(wanted[name], all_day, zone) for name in ("from", "to"))
        part.set_dtstart(start)
        part.set_dtend(stop)
        for kind, text, new in ((kinds.SUMMARY_PROPERTY, one_line(wanted["title"]), self.ical.Property.new_summary),
                                (kinds.LOCATION_PROPERTY, one_line(wanted["place"]), self.ical.Property.new_location),
                                (kinds.DESCRIPTION_PROPERTY, wanted["note"].strip(), self.ical.Property.new_description)):
            self.drop(part, kind)
            if text:
                part.add_property(new(text))
        if wanted.get("remind") is not None:
            for alarm in list(self.alarms(part)):
                part.remove_component(alarm)
            for minutes in wanted["remind"]:
                part.add_component(self.ical.Component.new_from_string(
                    "BEGIN:VALARM\r\nACTION:DISPLAY\r\nDESCRIPTION:Reminder\r\n"
                    f"TRIGGER:-PT{int(minutes)}M\r\nEND:VALARM\r\n"))

    def repeat(self, part, rule, all_day):
        self.drop(part, self.ical.PropertyKind.RRULE_PROPERTY)
        if not rule:
            for kind in (self.ical.PropertyKind.EXDATE_PROPERTY, self.ical.PropertyKind.RDATE_PROPERTY):
                self.drop(part, kind)
            return
        last = re.search(r"UNTIL=(\d{8})(?!T)", rule)
        if last and not all_day:
            # Until the end of this day on the phone, which has to be told in the world's time.
            end = self.ical.Time.new_from_string(last[1] + "T235959")
            end.set_timezone(self.zone())
            end = end.convert_to_zone(self.ical.Timezone.get_utc_timezone())
            rule = rule.replace(last[0], "UNTIL=" + end.as_ical_string())
        try:
            parsed = self.ical.Recurrence.new_from_string(rule)
        except TypeError:
            parsed = None
        if parsed is None or parsed.get_freq() == self.ical.RecurrenceFrequency.NO_RECURRENCE:
            raise ValueError("This kind of repetition is not known.")
        part.add_property(self.ical.Property.new_rrule(parsed))

    def zone_of(self, part, client):
        start = self.times(part, client)[0]
        return None if start is None or start.is_date() else start.get_timezone()

    def save(self, wanted):
        self.ready()
        if not one_line(wanted["title"]):
            raise ValueError("Enter a title.")
        client = self.client(self.source(wanted["calendar"]))
        if client.is_readonly():
            raise ValueError("Events of this calendar cannot be changed here.")
        uid, rid, scope = wanted.get("uid"), wanted.get("rid") or "", wanted.get("scope") or "all"
        before = wanted.get("was_in")
        flags, kinds = self.cal.OperationFlags.NONE, self.cal.ObjModType
        if not uid:
            part, uid = self.ical.Component.new_vevent(), self.data.util_generate_uid()
            self.write_series(part, wanted, "", None)
            part.set_uid(uid)
            part.set_dtstamp(self.ical.Time.new_current_with_zone(self.ical.Timezone.get_utc_timezone()))
            client.create_object_sync(part, flags, None)
        elif rid and scope in ("one", "later"):
            if before and before != wanted["calendar"]:
                raise ValueError("Only a whole series can move to another calendar.")
            part = self.one_day(client, uid, rid)
            self.fill(part, wanted, self.zone_of(part, client))
            if scope == "one":
                self.drop(part, self.ical.PropertyKind.RRULE_PROPERTY)
            client.modify_object_sync(part, kinds.THIS if scope == "one" else kinds.THIS_AND_FUTURE, flags, None)
        else:
            self.save_series(self.client(self.source(before)) if before else client, client, uid, rid, wanted)
        self.chronos.emit({"event": "saved", "day": wanted["from"][:10]})
        self.send_window()
        self.look_ahead((wanted["calendar"], uid))

    def family(self, client, uid):
        """An event, and the days of its series that differ from it."""
        found = client.get_objects_for_uid_sync(uid, None)
        found = found[1] if isinstance(found, tuple) else found
        parts = sorted((one.get_icalcomponent().clone() for one in found), key=self.differs)
        if not parts:
            raise ValueError("The event is no longer there.")
        return parts[0], parts[1:]

    def save_series(self, old, new, uid, rid, wanted):
        """Changes a whole series and, if it is to, moves it to another calendar."""
        flags, modes, kinds = self.cal.OperationFlags.NONE, self.cal.ObjModType, self.ical.PropertyKind
        part, days = self.family(old, uid)
        names = [day.get_recurrenceid().as_ical_string() for day in days]
        before = self.times(part, old)[0]
        self.write_series(part, wanted, rid, old)
        after = part.get_dtstart()
        if part.get_first_property(kinds.RRULE_PROPERTY) is None and part.get_first_property(kinds.RDATE_PROPERTY) is None:
            days = []  # It does not repeat any more.
        moved = before is not None and before.as_ical_string() != after.as_ical_string()
        if moved:
            self.move_days(part, days, before, after, old)
        if old is not new:
            for one in [part, *days]:
                self.bring_zones(one, old, new)
            new.create_object_sync(part, flags, None)
        else:
            if moved or len(days) < len(names):
                # Under their old names nobody would know any more which days they replace.
                for name in names:
                    old.remove_object_sync(uid, name, modes.THIS, flags, None)
            else:
                days = []
            new.modify_object_sync(part, modes.ALL, flags, None)
        for day in days:
            new.modify_object_sync(day, modes.THIS, flags, None)
        if old is not new:
            old.remove_object_sync(uid, None, modes.ALL, flags, None)

    def move_days(self, part, days, before, after, keeper):
        """Lets the days that were left out of a series, or differ from it, follow when it moves."""
        kinds = self.ical.PropertyKind
        date = self.ical_day
        by = date(after) - date(before)
        zone = None if after.is_date() else after.get_timezone()

        def follow(moment):
            text = (date(moment) + by).strftime("%Y%m%d")
            new = self.ical.Time.new_from_string(text + after.as_ical_string()[8:])
            if zone is not None:
                new.set_timezone(zone)
            return new

        def named(line):
            if zone is not None and not after.is_utc():
                line.set_parameter(self.ical.Parameter.new_tzid(zone.get_tzid()))
            return line
        left_out, line = [], part.get_first_property(kinds.EXDATE_PROPERTY)
        while line is not None:
            left_out.append(line.get_exdate())
            line = part.get_next_property(kinds.EXDATE_PROPERTY)
        self.drop(part, kinds.EXDATE_PROPERTY)
        for moment in left_out:
            part.add_property(named(self.ical.Property.new_exdate(follow(moment))))
        for day in days:
            name = follow(day.get_recurrenceid())
            self.drop(day, kinds.RECURRENCEID_PROPERTY)
            day.add_property(named(self.ical.Property.new_recurrenceid(name)))
            if by:
                start, stop = self.times(day, keeper)
                for moment, put in ((start, day.set_dtstart), (stop, day.set_dtend)):
                    if moment is not None:
                        moment.adjust(by.days, 0, 0, 0)
                        put(moment)

    @staticmethod
    def ical_day(moment):
        text = moment.as_ical_string()
        return datetime.date(int(text[:4]), int(text[4:6]), int(text[6:8]))

    def bring_zones(self, part, old, new):
        """Makes the time zones of an event known in another calendar."""
        for moment in self.times(part, old):
            zone = moment.get_timezone() if moment is not None and not moment.is_date() else None
            if zone is not None and not moment.is_utc():
                new.add_timezone_sync(zone, None)

    def write_series(self, part, wanted, rid, keeper):
        """Writes an event, or a whole series of which one day was changed on the page."""
        begins = self.times(part, keeper)[0]
        zone = None if begins is None or begins.is_date() else begins.get_timezone()
        wanted = dict(wanted)
        if rid and begins is not None:
            # The series keeps its first day, moved by as much as the day on the page was.
            shown = self.ical.Time.new_from_string(rid)
            if not shown.is_date() and not rid.endswith("Z"):
                shown.set_timezone(zone)
            start, length = moment_of(wanted["from"]), moment_of(wanted["to"]) - moment_of(wanted["from"])
            moved = start.date() - self.civil(shown).date()
            first = datetime.datetime.combine(self.civil(begins).date() + moved, start.time())
            wanted["from"], wanted["to"] = first.strftime(MINUTE), (first + length).strftime(MINUTE)
        self.fill(part, wanted, zone)
        if wanted.get("repeat") is not None:
            self.repeat(part, wanted["repeat"], bool(wanted["all_day"]))

    def delete(self, calendar, uid, rid, scope):
        client, kinds = self.client(self.source(calendar)), self.cal.ObjModType
        kind = {"one": kinds.THIS, "later": kinds.THIS_AND_FUTURE}.get(scope, kinds.ALL) if rid else kinds.ALL
        client.remove_object_sync(uid, None if kind == kinds.ALL else rid, kind, self.cal.OperationFlags.NONE, None)
        self.chronos.emit({"event": "deleted"})
        self.send_window()
        self.look_ahead()

    # Files

    def read(self, text):
        """The calendar in a file, in which every event has a name of its own."""
        kinds = self.ical.ComponentKind
        try:
            whole = self.ical.Component.new_from_string(text)
        except TypeError:  # It is none.
            whole = None
        if whole is None or whole.isa() not in (kinds.VCALENDAR_COMPONENT, kinds.XROOT_COMPONENT, kinds.VEVENT_COMPONENT):
            raise ValueError("This is not a calendar file.")
        if whole.isa() == kinds.VEVENT_COMPONENT:
            around = self.ical.Component.new_vcalendar()
            around.take_component(whole)
            whole = around
        elif whole.isa() == kinds.XROOT_COMPONENT:
            around = self.ical.Component.new_vcalendar()
            part = whole.get_first_component(kinds.VCALENDAR_COMPONENT)
            while part is not None:
                around.merge_component(part.clone())
                part = whole.get_next_component(kinds.VCALENDAR_COMPONENT)
            whole = around
        return whole

    def events_in(self, whole):
        event = whole.get_first_component(self.ical.ComponentKind.VEVENT_COMPONENT)
        while event is not None:
            yield event
            event = whole.get_next_component(self.ical.ComponentKind.VEVENT_COMPONENT)

    def read_file(self, name):
        self.ready()
        path = Path(name)
        if path.stat().st_size > MAX_FILE_BYTES:
            raise ValueError("This file is too large.")
        whole = self.read(path.read_text(encoding="utf-8-sig", errors="replace"))
        shown, count = [], 0
        for event in self.events_in(whole):
            start, stop = self.times(event, whole)
            if start is None:
                continue
            count += 1
            if count <= SHOWN_FOUND:
                shown.append(self.describe(event, start, stop or start))
        if not count:
            raise ValueError("There are no events in this file.")
        self.found = whole
        self.chronos.emit({"event": "found", "name": path.name, "count": count, "events": shown})

    def add_found(self, calendar):
        self.ready()
        if self.found is None:
            raise ValueError("Open the file again.")
        count = self.put(self.client(self.source(calendar)), self.found)
        self.found = None
        events = "event" if count == 1 else "events"
        self.chronos.emit({"event": "added", "note": f"{count} {events} added."})
        self.changed()

    def put(self, client, whole):
        """Adds every event of a file. One that is there already is replaced."""
        kinds, count, done = self.ical.ComponentKind, 0, set()
        zone = whole.get_first_component(kinds.VTIMEZONE_COMPONENT)
        while zone is not None:
            known = self.ical.Timezone.new()
            if known.set_component(zone.clone()):
                client.add_timezone_sync(known, None)
            zone = whole.get_next_component(kinds.VTIMEZONE_COMPONENT)
        flags, modes = self.cal.OperationFlags.NONE, self.cal.ObjModType
        # The series first, then the days that differ from it.
        for event in sorted(self.events_in(whole), key=self.differs):
            start = event.get_dtstart()
            if start is None or start.is_null_time():
                continue
            part = event.clone()
            if not part.get_uid():
                part.set_uid("tabula-" + hashlib.sha256(part.as_ical_string().encode()).hexdigest()[:32])
            uid, differs = part.get_uid(), self.differs(part)
            known = uid in done
            if not known:
                try:
                    known = self.part(client, uid, "") is not None
                except ValueError:
                    known = False
            if known:
                client.modify_object_sync(part, modes.THIS if differs else modes.ALL, flags, None)
            else:
                client.create_object_sync(part, flags, None)
            done.add(uid)
            count += 1
        return count

    def differs(self, part):
        return part.get_first_property(self.ical.PropertyKind.RECURRENCEID_PROPERTY) is not None

    def take_old_events(self):
        """Old Calendar kept each event in a file. They join the phone's own calendar."""
        folder = clock.root_path() / "calendar"
        files = sorted(folder.glob("*.ics"))
        if not files:
            return
        client = self.client(self.source("system-calendar"))
        for path in files:
            try:
                whole = self.read(path.read_text(encoding="utf-8"))
                for event in self.events_in(whole):
                    if not event.get_uid():
                        event.set_uid(f"tabula-{path.stem}")
                self.put(client, whole)
                (folder / "moved").mkdir(exist_ok=True)
                path.rename(folder / "moved" / path.name)
            except (OSError, ValueError, GLib.Error) as error:
                log(f"{path.name} stays in Old Calendar's folder: {explain(error)}")


class Chronos:
    def __init__(self, loop, output=sys.stdout):
        self.loop, self.output, self.lock = loop, output, threading.Lock()
        self.root = clock.root_path()
        clock.follow_zone(self.root)
        self.folder = self.root / "chronos"
        self.told, self.zone, self.looked = None, system_zone(), time.monotonic()
        self.day = datetime.date.today()
        self.cities = Cities()
        self.clocks = read_json(self.folder / "clocks.json", [])
        self.clocks_until = None
        self.calendars = Calendars(self)
        self.calendars.start()
        self.take_gnome_clocks()
        self.send_clock()
        self.send_clocks()
        self.calendars.do(self.begin_calendars)
        GLib.timeout_add_seconds(1, self.tick)

    def begin_calendars(self):
        try:
            self.calendars.begin()
        except (ImportError, ValueError, GLib.Error) as error:
            self.emit({"event": "calendar_trouble", "message": f"The calendars are not available: {explain(error)}"})
            raise

    def emit(self, event):
        with self.lock:
            print(json.dumps(event), file=self.output, flush=True)

    def tick(self):
        try:
            self.send_clock()
            now = time.time()
            if self.clocks_until is not None and now >= self.clocks_until:
                self.send_clocks()
            zone, today = system_zone(), datetime.date.today()
            if (zone, today) != (self.zone, self.day) or time.monotonic() - self.looked > AGAIN_SECONDS:
                if zone != self.zone:
                    time.tzset()
                    self.send_clocks()
                self.zone, self.day, self.looked = zone, today, time.monotonic()
                self.calendars.do(self.calendars.reload)
        except Exception as error:  # The next second may go better.
            log(f"{type(error).__name__}: {explain(error)}")
        return True

    # Alarms and timers

    def send_clock(self):
        state = clock.command(self.root, "status")
        now, (boot, uptime) = time.time(), clock.boot_clock()
        timers = []
        for timer in state["timers"]:
            shown = {name: timer[name] for name in ("id", "label", "length")}
            if "left" in timer:
                shown["left"] = timer["left"]
            elif timer.get("boot") == boot:
                shown["end"] = timer["end"]
            else:
                # Tenths of a second that change from one look to the next are no news.
                shown["end"] = round(uptime + clock.left(timer, now, (boot, uptime)))
            timers.append(shown)
        told = {
            "event": "clock", "alarms": state["alarms"], "timers": timers,
            "snoozed": [{"id": one["id"], "text": one["alert"]["text"], "due": one["due"]} for one in state["snoozed"]],
            "trouble": self.clock_trouble(state, now)}
        if told != self.told:
            self.told = told
            self.emit(told)

    @staticmethod
    def clock_trouble(state, now):
        def well(role):
            return 0 <= now - state.get(f"{role}_seen", 0) <= 5
        found = []
        if not well("worker"):
            found.append("The scheduler does not run, so alarms and timers will not ring.")
        elif not well("presenter"):
            found.append("Alerts cannot be shown, so alarms and timers will not ring.")
        if state.get("audio_error"):
            found.append(f"The last alert had no sound: {state['audio_error']}")
        return "\n".join(found)

    def remind(self, wanted, quiet):
        clock.command(self.root, "set-reminders", {"reminders": wanted, "quiet": quiet})

    def take_gnome_clocks(self):
        """GNOME Clocks was the phone's clock before. Its alarms and cities are taken over once."""
        mark = self.folder / "taken.json"
        if mark.exists():
            return
        try:
            source = Gio.SettingsSchemaSource.get_default()
            if source is not None and source.lookup("org.gnome.clocks", True):
                settings = Gio.Settings.new("org.gnome.clocks")
                for one in settings.get_value("alarms").unpack():
                    clock.command(self.root, "set-alarm", gnome_alarm(one))
                places = settings.get_value("world-clocks")
                for index in range(places.n_children()):
                    place = gnome_place(places.get_child_value(index))
                    if place and place not in self.clocks:
                        self.clocks.append(place)
                write_json(self.folder / "clocks.json", self.clocks)
            write_json(mark, {"gnome-clocks": True})
        except (OSError, ValueError, KeyError, TypeError, ImportError, GLib.Error) as error:
            log(f"GNOME Clocks: {explain(error)}")

    # World clocks

    def send_clocks(self):
        now, shown, changes = time.time(), [], []
        for one in self.clocks:
            try:
                found = offsets(one["zone"], now)
            except (OSError, ValueError) as error:
                log(f"{one['zone']}: {error}")
                continue
            shown.append({**one, **found})
            changes += [found["until"]] if found["until"] else []
        self.clocks_until = min(changes, default=None)
        self.emit({"event": "clocks", "clocks": shown})

    def change_clocks(self, clocks):
        write_json(self.folder / "clocks.json", clocks)
        self.clocks = clocks
        self.send_clocks()

    def add_clock(self, name, where, zone):
        offsets(zone, time.time())
        one = {"name": one_line(name), "where": one_line(where), "zone": zone}
        if one in self.clocks:
            raise ValueError(f"{one['name']} is already there.")
        if len(self.clocks) >= MOST_CLOCKS:
            raise ValueError(f"There are {MOST_CLOCKS} clocks already.")
        self.change_clocks([*self.clocks, one])

    def place_of(self, name, zone):
        for place, one in enumerate(self.clocks):
            if (one["name"], one["zone"]) == (name, zone):
                return place
        raise ValueError("This clock is no longer there.")

    def remove_clock(self, name, zone):
        place = self.place_of(name, zone)
        self.change_clocks(self.clocks[:place] + self.clocks[place + 1:])

    def raise_clock(self, name, zone):
        place, clocks = self.place_of(name, zone), list(self.clocks)
        if place:
            clocks[place - 1:place + 1] = clocks[place], clocks[place - 1]
            self.change_clocks(clocks)

    def find_city(self, words):
        def search():
            try:
                self.emit({"event": "cities", "words": words, "cities": self.cities.find(words)})
            except Exception as error:
                log(f"cities: {error}")
                self.emit({"event": "problem", "message": explain(error)})
        threading.Thread(target=search, name="chronos-cities", daemon=True).start()

    # Requests

    def answer(self, line):
        try:
            self.handle(json.loads(line))
        except Exception as error:  # A request that fails must not stop the service.
            log(f"{type(error).__name__}: {explain(error)}")
            self.emit({"event": "problem", "message": explain(error)})
        return False

    def handle(self, request):
        what, calendars = request["do"], self.calendars
        if what == "clock":
            clock.command(self.root, request["action"], request["argument"])
            self.send_clock()
        elif what == "days":
            calendars.do(calendars.show_days, request["from"], request["to"])
        elif what == "save_event":
            calendars.do(calendars.save, request["wanted"], event="not_saved")
        elif what == "delete_event":
            calendars.do(calendars.delete, request["calendar"], request["uid"], request["rid"], request["scope"])
        elif what == "show_calendar":
            calendars.do(calendars.show, request["id"], request["shown"])
        elif what == "add_calendar":
            calendars.do(calendars.add_calendar, request["name"], event="not_saved")
        elif what == "subscribe":
            calendars.do(calendars.subscribe, request["link"], event="not_saved")
        elif what == "remove_calendar":
            calendars.do(calendars.remove_calendar, request["id"])
        elif what == "synchronize":
            calendars.do(calendars.synchronize)
        elif what == "read_file":
            calendars.do(calendars.read_file, request["file"])
        elif what == "add_found":
            calendars.do(calendars.add_found, request["calendar"])
        elif what == "find_city":
            self.find_city(request["words"])
        elif what == "add_clock":
            self.add_clock(request["name"], request["where"], request["zone"])
        elif what == "remove_clock":
            self.remove_clock(request["name"], request["zone"])
        elif what == "raise_clock":
            self.raise_clock(request["name"], request["zone"])
        else:
            raise ValueError(f"unknown request {what}")


def gnome_alarm(saved):
    return {"id": f"gnome-{saved['id']}"[:60], "time": f"{saved['hour']:02}:{saved['minute']:02}",
            "days": [day - 1 for day in saved.get("days") or [] if 1 <= day <= 7],
            "label": saved.get("name"), "snooze": min(60, max(1, saved.get("snooze_minutes", 10))),
            "on": "ring_time" in saved or saved.get("active") is True}


def gnome_place(saved):
    """A city of GNOME Clocks. It is stored in the way of the library that knows all of them."""
    gi.require_version("GWeather", "4.0")
    from gi.repository import GWeather
    place = GWeather.Location.get_world().deserialize(saved.lookup_value("location", None))
    zone = place.get_timezone() if place is not None else None
    if zone is None:
        return None
    return {"name": place.get_city_name() or place.get_name(), "where": place.get_country_name() or "",
            "zone": zone.get_identifier()}


def main():
    loop = GLib.MainLoop()
    chronos = Chronos(loop)

    def listen():
        for line in sys.stdin:
            if line.strip():
                GLib.idle_add(chronos.answer, line)
        GLib.idle_add(loop.quit)
    threading.Thread(target=listen, daemon=True).start()
    loop.run()


if __name__ == "__main__":
    main()
