#!/usr/bin/python3
"""Calls, texts, email and contacts for Tabula Courier.

The shell starts this and talks to it in lines of JSON: requests on standard input,
events on standard output. Calls and texts go through ModemManager. Email uses the
accounts of GNOME Online Accounts, which also keeps their passwords and tokens.
Contacts are in the address books of Evolution Data Server.
"""
import email
import email.message
import email.policy
import email.utils
import errno
import html.parser
import imaplib
import importlib.util
import json
import mimetypes
import os
from pathlib import Path
import queue
import re
import smtplib
import socket
import sqlite3
import ssl
import stat
import struct
import subprocess
import sys
import threading
import time
from datetime import datetime, timezone
from urllib.parse import parse_qs, unquote, urlsplit

import gi
gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib

spec = importlib.util.spec_from_file_location(
    "native_app_open", Path(__file__).with_name("native-app-open.py"))
app_open = importlib.util.module_from_spec(spec)
spec.loader.exec_module(app_open)

MM = "org.freedesktop.ModemManager1"
MODEM, VOICE, MESSAGING = MM + ".Modem", MM + ".Modem.Voice", MM + ".Modem.Messaging"
CALL, SMS = MM + ".Call", MM + ".Sms"
GOA = "org.gnome.OnlineAccounts"
PROPERTIES = "org.freedesktop.DBus.Properties"
SECRETS = "org.freedesktop.secrets"

MODEM_ON = 6  # This state and those above it.
CALL_STATES = {1: "dialing", 2: "ringing", 3: "incoming", 4: "active", 5: "held",
               6: "incoming", 7: "ended"}
SMS_RECEIVED = 3
# The start of a message that announces a picture message (MMS): a number, the kind "push", the
# length of its headers, and its type, which is written as a registered number or as a name.
PICTURE_NOTICE = re.compile(
    rb".\x06[\x80-\xff]*[\x00-\x7f](?:[\x00-\x1e]|\x1f[\x80-\xff]*[\x00-\x7f])?"
    rb"(?:\xbe|application/vnd\.wap\.mms-message\x00)", re.DOTALL)
RING_SOUND = "/usr/share/sounds/freedesktop/stereo/phone-incoming-call.oga"
CALL_SOUND = os.environ.get("TABULA_CALL_SOUND", "/run/tabula-audio/call")

LIST_LIMIT = 200
MAIL_LIMIT = 50
MAIL_SECONDS = 300
MAX_MAIL_BYTES = 10 * 1024 * 1024
MAX_BODY = 50_000
MAX_ATTACHED_BYTES = 20 * 1024 * 1024
MAX_CARD_BYTES = 50 * 1024 * 1024
# The networks route these even without a working SIM card, so they are always tried.
EMERGENCY = {"000", "08", "110", "112", "118", "119", "911", "999"}
NETWORK_SECONDS = 30


def log(message):
    print(f"Courier: {message}", file=sys.stderr, flush=True)


def reason(error):
    """What a system service said, without the name of the error it used."""
    return re.sub(r"^GDBus\.Error:[\w.]+: ", "", error.message)


def data_folder():
    root = Path(os.environ.get("MOBILE_OS_DATA_DIR") or
                Path(os.environ.get("XDG_DATA_HOME") or Path.home() / ".local/share") / "mobile-os-shell")
    return root / "courier"


def number_key(number):
    """The same person can be +1 555 010 0100 in one place and 5550100100 in another."""
    digits = re.sub(r"\D", "", number)
    if re.search(r"[A-Za-z]", number) or not digits:
        return number.strip().upper()
    return digits[-10:]


def readable(text, data):
    """What to show for a text, or None if it is meant for the phone's software."""
    if text or not data:
        return text or "[An empty text]"
    # Networks send others without words, for example to manage the phone, and may repeat them
    # every few minutes.
    return "[A picture message, which Courier cannot show]" if PICTURE_NOTICE.match(data) else None


def dialable(number):
    cleaned = re.sub(r"[\s().\-/]", "", number)
    if not re.fullmatch(r"\+?[0-9*#]{1,40}", cleaned):
        raise ValueError("Enter a phone number.")
    return cleaned


def runtime_file(name):
    return Path(os.environ.get("XDG_RUNTIME_DIR") or "/nonexistent") / name


def ask_screen(name):
    """Asks native-init.c for the screen: it owns the backlight and the power button."""
    try:
        runtime_file(name).touch(mode=0o600)
    except OSError as error:
        log(f"cannot ask for the screen: {error}")


def downloads_folder():
    folder = GLib.get_user_special_dir(GLib.UserDirectory.DIRECTORY_DOWNLOAD)
    return Path(folder) if folder else Path.home() / "Downloads"


def safe_name(name):
    """A file name from a stranger must stay in its folder and be visible there."""
    # These also turn the reading direction, which can disguise an extension.
    name = re.sub(r"[\x00-\x1f\x7f/\\\u200e\u200f\u202a-\u202e\u2066-\u2069\ud800-\udfff]", "_", name or "").strip().lstrip(".")
    stem, dot, extension = name.rpartition(".")
    if dot and len(extension) <= 10:
        name = f"{stem[:80]}.{extension}"
    name = name[:100]
    # File systems count bytes, and there must be room for a number behind the name.
    while len(name.encode(errors="replace")) > 240:
        middle = len(name) // 2
        name = name[:middle] + name[middle + 1:]
    return name or "attachment"


def save_new(folder, name, data):
    """Saves without ever replacing a file that is already there."""
    folder.mkdir(parents=True, exist_ok=True)
    path = Path(safe_name(name))
    for number in range(1, 1000):
        target = folder / (path.name if number == 1 else f"{path.stem} ({number}){path.suffix}")
        try:
            with open(target, "xb") as file:
                file.write(data)
            return target
        except FileExistsError:
            continue
    raise ValueError("There are too many files of this name in Downloads.")


def when(at, exact=False):
    """How long ago something was, as briefly as a list needs it."""
    then, now = datetime.fromtimestamp(at), datetime.now()
    clock = f"{then.hour % 12 or 12}:{then.minute:02} {'AM' if then.hour < 12 else 'PM'}"
    days = (now.date() - then.date()).days
    if days == 0:
        return clock
    if 0 < days < 7:
        day = then.strftime("%a")
    else:
        day = f"{then.strftime('%b')} {then.day}" + (f", {then.year}" if then.year != now.year else "")
    return f"{day} {clock}" if exact else day


def compose_from_uri(kind, uri):
    """What a tel:, sms: or mailto: link asks for. Courier only fills it in; the user sends."""
    parts = urlsplit(uri)
    fields = {name.lower(): values[0] for name, values in
              parse_qs(parts.query.replace("+", "%2B")).items()}
    to = unquote(parts.path)
    if kind == "email" and fields.get("to"):
        to = ", ".join(filter(None, (to, fields["to"])))
    return {"event": "open", "kind": kind, "to": to,
            "subject": fields.get("subject", ""), "body": fields.get("body", "")}


class Store:
    def __init__(self, folder):
        folder.mkdir(mode=0o700, parents=True, exist_ok=True)
        folder.chmod(0o700)
        path = folder / "courier.db"
        path.touch(mode=0o600)
        self.db = sqlite3.connect(path)
        self.db.row_factory = sqlite3.Row
        self.db.executescript("""
            PRAGMA secure_delete = ON;
            PRAGMA foreign_keys = ON;
            CREATE TABLE IF NOT EXISTS calls(
                id INTEGER PRIMARY KEY, number TEXT NOT NULL, incoming INTEGER NOT NULL,
                at REAL NOT NULL, answered INTEGER NOT NULL, seconds INTEGER NOT NULL,
                seen INTEGER NOT NULL);
            CREATE TABLE IF NOT EXISTS texts(
                id INTEGER PRIMARY KEY, number TEXT NOT NULL, key TEXT NOT NULL,
                incoming INTEGER NOT NULL, body TEXT NOT NULL, at REAL NOT NULL,
                status TEXT NOT NULL, seen INTEGER NOT NULL);
            CREATE INDEX IF NOT EXISTS texts_by_key ON texts(key, at);
            CREATE TABLE IF NOT EXISTS mails(
                id INTEGER PRIMARY KEY, account TEXT NOT NULL, uid INTEGER NOT NULL,
                name TEXT NOT NULL, address TEXT NOT NULL, subject TEXT NOT NULL,
                at REAL NOT NULL, seen INTEGER NOT NULL, body TEXT, reply TEXT,
                UNIQUE(account, uid));
            CREATE TABLE IF NOT EXISTS mailboxes(account TEXT PRIMARY KEY, validity TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS files(
                mail INTEGER NOT NULL REFERENCES mails(id) ON DELETE CASCADE,
                place INTEGER NOT NULL, name TEXT NOT NULL, size INTEGER NOT NULL,
                PRIMARY KEY(mail, place));
            CREATE TABLE IF NOT EXISTS drafts(id INTEGER PRIMARY KEY CHECK (id = 1), value TEXT NOT NULL);
        """)
        # A text that was on its way when the phone stopped may or may not have arrived.
        self.run("UPDATE texts SET status = 'unknown' WHERE status = 'sending'")

    def run(self, statement, *values):
        with self.db:
            return self.db.execute(statement, values)

    def rows(self, statement, *values):
        return [dict(row) for row in self.db.execute(statement, values)]

    def has_text(self, number, body, at):
        return bool(self.rows("SELECT 1 FROM texts WHERE incoming AND number = ? AND body = ? AND at = ?",
                              number, body, at))

    def add_text(self, number, body, incoming, at, status, seen):
        return self.run(
            "INSERT INTO texts(number, key, incoming, body, at, status, seen) VALUES(?,?,?,?,?,?,?)",
            number, number_key(number), incoming, body, at, status, seen).lastrowid

    def threads(self):
        return self.rows("""
            SELECT t.number, t.key, t.body, t.at, t.incoming, t.status,
                (SELECT count(*) FROM texts u WHERE u.key = t.key AND NOT u.seen) AS unread
            FROM texts t WHERE t.id = (
                SELECT id FROM texts l WHERE l.key = t.key ORDER BY at DESC, id DESC LIMIT 1)
            ORDER BY t.at DESC LIMIT ?""", LIST_LIMIT)

    def thread(self, key):
        found = self.rows("""SELECT id, body, at, incoming, status FROM texts WHERE key = ?
                             ORDER BY at DESC, id DESC LIMIT ?""", key, LIST_LIMIT)
        return found[::-1]

    def search(self, words):
        """The newest text of each conversation that contains the words."""
        pattern = "%" + re.sub(r"([%_\\])", r"\\\1", words) + "%"
        return self.rows("""
            SELECT number, key, body, max(at) AS at, incoming, status, 0 AS unread
            FROM texts WHERE body LIKE ? ESCAPE '\\' GROUP BY key ORDER BY at DESC LIMIT 50""", pattern)

    def calls(self):
        return self.rows("SELECT * FROM calls ORDER BY at DESC, id DESC LIMIT ?", LIST_LIMIT)

    def mails(self):
        return self.rows("""SELECT id, account, name, address, subject, at, seen FROM mails
                            ORDER BY at DESC LIMIT ?""", LIST_LIMIT)

    def update_mailbox(self, account, validity, headers, uids):
        """Makes the stored inbox match the server's. Returns the mail that is new since last time."""
        known = self.rows("SELECT validity FROM mailboxes WHERE account = ?", account)
        with self.db:
            if known and known[0]["validity"] != validity:
                self.db.execute("DELETE FROM mails WHERE account = ?", (account,))
            before = {row[0] for row in self.db.execute(
                "SELECT uid FROM mails WHERE account = ?", (account,))}
            self.db.execute("INSERT OR REPLACE INTO mailboxes VALUES(?, ?)", (account, validity))
            for gone in before - set(uids):
                self.db.execute("DELETE FROM mails WHERE account = ? AND uid = ?", (account, gone))
            for mail in headers:
                self.db.execute("""
                    INSERT INTO mails(account, uid, name, address, subject, at, seen)
                    VALUES(?,?,?,?,?,?,?)
                    ON CONFLICT(account, uid) DO UPDATE SET seen = excluded.seen""",
                    (account, mail["uid"], mail["name"], mail["address"], mail["subject"],
                     mail["at"], mail["seen"]))
        if not known or known[0]["validity"] != validity:
            return []
        newest = max(before, default=0)
        return [mail for mail in headers if mail["uid"] > newest and not mail["seen"]]

    def forget_mailboxes(self, accounts):
        """An account that was removed takes its mail with it."""
        marks = ",".join("?" * len(accounts))
        with self.db:
            for table in ("mails", "mailboxes"):
                self.db.execute(f"DELETE FROM {table} WHERE account NOT IN ({marks})", accounts)


class Modem:
    """Follows the first modem that ModemManager offers."""

    def __init__(self, courier, bus):
        self.courier, self.bus = courier, bus
        self.path = None
        self.properties = {}
        self.calls = {}
        self.receiving, self.saved = set(), set()
        self.signals = []
        bus.signal_subscribe(MM, "org.freedesktop.DBus.ObjectManager", None, None, None,
                             Gio.DBusSignalFlags.NONE, lambda *_: self.look())
        Gio.bus_watch_name_on_connection(
            bus, MM, Gio.BusNameWatcherFlags.AUTO_START,
            lambda *_: self.look(), lambda *_: self.lost())

    def call(self, path, interface, method, arguments=None, done=None, failed=None, seconds=60):
        def finished(bus, result):
            try:
                reply = bus.call_finish(result).unpack()
            except GLib.Error as error:
                message = Gio.DBusError.get_remote_error(error) or "timeout"
                Gio.DBusError.strip_remote_error(error)
                log(f"{interface}.{method}: {message}: {error.message}")
                if failed:
                    failed(reason(error))
                return
            if done:
                done(*reply)
        self.bus.call(MM, path, interface, method, arguments, None,
                      Gio.DBusCallFlags.NONE, seconds * 1000, None, finished)

    def lost(self):
        self.follow(None, {})

    def look(self):
        self.call("/org/freedesktop/ModemManager1", "org.freedesktop.DBus.ObjectManager",
                  "GetManagedObjects", done=self.found, failed=lambda _: self.lost())

    def found(self, objects):
        modems = sorted(path for path, interfaces in objects.items() if MODEM in interfaces)
        path = self.path if self.path in modems else next(iter(modems), None)
        self.follow(path, objects.get(path, {}))

    def follow(self, path, interfaces):
        changed = path != self.path
        self.properties = dict(interfaces.get(MODEM, {}))
        features = {name for name in (VOICE, MESSAGING) if name in interfaces}
        self.properties["features"] = features
        if changed:
            for signal in self.signals:
                self.bus.signal_unsubscribe(signal)
            self.signals = []
            self.path = path
            for call in list(self.calls):
                self.call_ended(call)
            self.receiving.clear()
            self.saved.clear()
            if path:
                for interface, member, handler in (
                        (PROPERTIES, "PropertiesChanged", self.modem_changed),
                        (VOICE, "CallAdded", lambda path: self.add_call(path)),
                        (MESSAGING, "Added", lambda path, received: received and self.read_text(path))):
                    self.signals.append(self.bus.signal_subscribe(
                        MM, interface, member, path, None, Gio.DBusSignalFlags.NONE,
                        lambda _b, _s, _p, _i, _m, values, handler=handler: handler(*values.unpack())))
        if path and changed:
            self.list_texts()
            if VOICE in features:
                self.call(path, VOICE, "ListCalls",
                          done=lambda paths: [self.add_call(path) for path in paths])
        self.courier.changed()

    def modem_changed(self, interface, values, _):
        if interface == MODEM:
            before = self.properties.get("State", 0)
            self.properties.update(values)
            if before < MODEM_ON:
                self.list_texts()
            self.courier.changed()

    def problem(self, feature=None):
        """Why calls or texts cannot work now, in the user's words."""
        if not self.path:
            return "No cellular modem was found."
        state = self.properties.get("State", 0)
        if state == -1:
            return "The cellular modem failed. Check the SIM card."
        if state == 2:
            return "The SIM card is locked."
        if state in (0, 1, 5):
            return "The cellular modem is starting."
        if state in (3, 4):
            return "The cellular radio is off. Turn it on in Settings."
        if state in (6, 7):
            return "Looking for a cellular network."
        if feature and feature not in self.properties["features"]:
            what = "calls" if feature == VOICE else "texts"
            return f"This modem does not offer {what} to Linux."
        return ""

    # Texts

    def list_texts(self):
        # ModemManager announces texts before the modem is on, but does not list or delete them.
        if MESSAGING in self.properties["features"] and self.properties.get("State", 0) >= MODEM_ON:
            self.call(self.path, MESSAGING, "List", done=self.read_texts)

    def read_texts(self, paths):
        for path in paths:
            self.read_text(path)

    def read_text(self, path):
        def read(values):
            if values.get("State") != SMS_RECEIVED:
                if values.get("State") == 2 and path not in self.receiving:
                    # The parts of a long text arrive one by one.
                    self.receiving.add(path)
                    self.watch_text(path)
                return
            self.receiving.discard(path)
            if path not in self.saved:
                self.save_text(values)
                self.saved.add(path)
            # Only now, since a text that was not saved must stay on the modem.
            self.delete_text(self.path, path)
        self.call(path, PROPERTIES, "GetAll", GLib.Variant("(s)", (SMS,)), read)

    def save_text(self, values):
        try:
            at = datetime.fromisoformat(values.get("Timestamp", "")).timestamp()
        except ValueError:
            at = time.time()
        body = readable(values.get("Text"), bytes(values.get("Data", ())))
        if body is not None:
            self.courier.text_received(values.get("Number") or "Unknown", body, at)

    def delete_text(self, modem, path):
        """ModemManager 1.23 fails at first if the text came over LTE: the modem never stored it."""
        arguments = MESSAGING, "Delete", GLib.Variant("(o)", (path,))
        self.call(modem, *arguments, failed=lambda _: self.call(modem, *arguments))

    def watch_text(self, path):
        def changed(_bus, _sender, _path, _interface, _member, values):
            if values.unpack()[1].get("State") == SMS_RECEIVED:
                self.bus.signal_unsubscribe(signal)
                self.read_text(path)
        signal = self.bus.signal_subscribe(MM, PROPERTIES, "PropertiesChanged", path, None,
                                           Gio.DBusSignalFlags.NONE, changed)

    def send_text(self, number, body, finished):
        problem = self.problem(MESSAGING)
        if problem:
            finished(problem)
            return
        modem = self.path

        def created(path):
            def ended(error):
                self.call(modem, MESSAGING, "Delete", GLib.Variant("(o)", (path,)))
                finished(error)
            self.call(path, SMS, "Send", done=lambda: ended(""), failed=ended, seconds=120)
        self.call(modem, MESSAGING, "Create", GLib.Variant("(a{sv})", ({
            "number": GLib.Variant("s", number), "text": GLib.Variant("s", body)},)),
            created, finished)

    # Calls

    def dial(self, number):
        problem = self.problem(VOICE)
        if problem and not (number in EMERGENCY and VOICE in self.properties.get("features", ())):
            raise ValueError(problem)
        if self.calls:
            raise ValueError("End the current call first.")

        def created(path):
            self.add_call(path)
            self.call(path, CALL, "Start", failed=self.courier.failed)
        self.call(self.path, VOICE, "CreateCall", GLib.Variant("(a{sv})", ({
            "number": GLib.Variant("s", number)},)), created, self.courier.failed)

    def add_call(self, path):
        if path in self.calls:
            return
        call = self.calls[path] = {"path": path, "number": "", "incoming": False,
                                   "state": "dialing", "at": time.time(), "answered": None,
                                   "signal": None}

        def changed(_bus, _sender, _path, _interface, _member, values):
            self.update_call(path, {"State": values.unpack()[1]})
        call["signal"] = self.bus.signal_subscribe(
            MM, CALL, "StateChanged", path, None, Gio.DBusSignalFlags.NONE, changed)
        self.call(path, PROPERTIES, "GetAll", GLib.Variant("(s)", (CALL,)),
                  lambda values: self.update_call(path, values),
                  lambda _: self.call_ended(path))

    def update_call(self, path, values):
        call = self.calls.get(path)
        if call is None:
            return
        if "Number" in values:
            call["number"] = values["Number"]
            call["incoming"] = values.get("Direction") == 1
        state = CALL_STATES.get(values.get("State"), call["state"])
        if state == "ended":
            self.call_ended(path)
            return
        if state == "active" and call["answered"] is None:
            call["answered"] = time.time()
        call["state"] = state
        self.courier.calls_changed()

    def call_ended(self, path):
        call = self.calls.pop(path, None)
        if call is None:
            return
        self.bus.signal_unsubscribe(call["signal"])
        self.courier.call_ended(call)
        if self.path:
            self.call(self.path, VOICE, "DeleteCall", GLib.Variant("(o)", (path,)))

    def shown_call(self):
        """A new caller is shown before the call in progress."""
        calls = sorted(self.calls.values(), key=lambda call: call["state"] != "incoming")
        return calls[0] if calls else None


class CallSound:
    """Has the phone's sound program (os/oneplus12/audio/call.c) carry the sound of calls. It does
    so for as long as this is connected, so the microphones never stay on without this service."""

    def __init__(self, courier):
        self.courier = courier
        self.needed = self.on = False
        self.link = self.watch = self.timer = None
        self.forget()

    def forget(self):
        """Every call starts at the earpiece, with the microphones on."""
        self.state = self.wanted = {"muted": False, "speaker": False}
        self.asked, self.failures = None, 0

    def follow(self, calls):
        needed = any(call["state"] in ("dialing", "ringing", "active", "held") for call in calls)
        if needed != self.needed:
            self.needed = needed
            self.close()
            self.forget()
            if needed:
                self.open()

    def open(self):
        self.timer = None
        self.link = socket.socket(socket.AF_UNIX, socket.SOCK_SEQPACKET)
        self.link.settimeout(1)
        try:
            self.link.connect(CALL_SOUND)
        except OSError as error:
            self.failed(error)
            return False
        self.watch = GLib.io_add_watch(self.link.fileno(), GLib.PRIORITY_DEFAULT,
                                       GLib.IOCondition.IN | GLib.IOCondition.HUP, self.answered)
        self.ask()
        return False

    def close(self):
        for source in filter(None, (self.watch, self.timer)):
            GLib.source_remove(source)
        if self.link:
            self.link.close()
        self.link = self.watch = self.timer = self.asked = None
        self.on = False

    def change(self, name, on):
        if not self.link:
            raise ValueError("This call has no sound.")
        self.wanted = {**self.wanted, name: on}
        if not self.asked:
            self.ask()

    def ask(self):
        self.asked = self.wanted
        words = "speaker" if self.asked["speaker"] else "earpiece"
        if self.asked["muted"]:
            words += " muted"
        try:
            self.link.send(words.encode())
        except OSError as error:
            self.failed(error)

    def answered(self, *_):
        try:
            answer = self.link.recv(64)
        except OSError:
            answer = b""
        if answer == b"ok":
            self.state, self.asked, self.on, self.failures = self.asked, None, True, 0
            self.courier.changed()
            if self.wanted != self.state:
                self.ask()
        elif answer and self.on:
            self.courier.failed("The phone's call audio could not be changed.")
            # The call may be silent now, so ask for what worked before.
            self.wanted, self.on = self.state, False
            self.ask()
        else:
            self.failed("it could not start" if answer else "the sound program ended")
        return self.link is not None

    def failed(self, problem):
        log(f"call sound: {problem}")
        self.close()
        self.failures += 1
        # The sound program needs a few seconds if it has to start again.
        if self.failures == 3:
            self.courier.failed("This call has no sound.")
        if self.failures < 5:
            self.timer = GLib.timeout_add(2000, self.open)


class PlainText(html.parser.HTMLParser):
    """Shows an HTML mail as text. Nothing in it is fetched, so senders learn nothing."""
    BREAKS = {"p", "div", "br", "tr", "li", "h1", "h2", "h3", "h4", "table", "blockquote"}
    # Not "head": its end may be left out, and it holds no other text than these.
    HIDDEN = {"style", "script", "title"}

    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.parts, self.hidden, self.link = [], 0, None

    def handle_starttag(self, tag, attributes):
        if tag in self.HIDDEN:
            self.hidden += 1
        elif tag in self.BREAKS:
            self.parts.append("\n")
        elif tag == "a":
            self.link = (dict(attributes).get("href") or "", len(self.parts))

    def handle_endtag(self, tag):
        if tag in self.HIDDEN:
            self.hidden = max(0, self.hidden - 1)
        elif tag in self.BREAKS:
            self.parts.append("\n")
        elif tag == "a" and self.link:
            address, start = self.link
            self.link = None
            text = "".join(self.parts[start:]).strip()
            # Where a link really goes is worth seeing.
            if address.startswith(("http://", "https://")) and text and address not in text:
                self.parts.append(f" <{address[:200]}>")

    def handle_data(self, data):
        if not self.hidden:
            self.parts.append(re.sub(r"\s+", " ", data))

    def text(self):
        lines = (line.strip() for line in "".join(self.parts).splitlines())
        return re.sub(r"\n{3,}", "\n\n", "\n".join(lines)).strip()


def mail_text(message):
    part = message.get_body(preferencelist=("plain", "html"))
    text = ""
    if part is not None:
        try:
            text = part.get_content()
        except (LookupError, UnicodeError):
            text = (part.get_payload(decode=True) or b"").decode("utf-8", errors="replace")
        if part.get_content_subtype() == "html":
            reader = PlainText()
            reader.feed(text)
            reader.close()
            text = reader.text()
    text = text.replace("\r\n", "\n").strip()
    if len(text) > MAX_BODY:
        text = text[:MAX_BODY] + "\n\n[The rest of this email is not shown]"
    return text or "[This email has no text]"


def attachments(message):
    """Name and contents of every attached file, in an order that does not change."""
    found = []
    try:
        parts = list(message.iter_attachments())
    except (AttributeError, KeyError, ValueError):  # a malformed multipart
        return found
    for part in parts:
        if part.get_content_type() == "message/rfc822":
            data = b"".join(inner.as_bytes() for inner in part.get_payload())
        else:
            data = part.get_payload(decode=True) or b""
        name = part.get_filename() or f"attachment{mimetypes.guess_extension(part.get_content_type()) or ''}"
        found.append((name, data))
    return found


def read_header(raw, uid, seen):
    message = email.message_from_bytes(raw, policy=email.policy.default)

    def header(name):
        try:
            return " ".join(str(message[name] or "").split())
        except (ValueError, IndexError, AttributeError):  # malformed headers
            return ""
    name, address = email.utils.parseaddr(header("From"))
    try:
        date = email.utils.parsedate_to_datetime(header("Date"))
        # A date without a time zone, or with -0000, is in UTC.
        at = (date if date.tzinfo else date.replace(tzinfo=timezone.utc)).timestamp()
    except (TypeError, ValueError, OverflowError):
        at = time.time()
    # A date in the future would hold a mail at the top for ever.
    return {"uid": uid, "name": name or address or "Unknown sender", "address": address,
            "subject": header("Subject") or "(no subject)", "at": min(at, time.time()), "seen": seen}


class Account:
    """One mail account of GNOME Online Accounts."""

    def __init__(self, bus, path, account, mail):
        self.bus, self.path = bus, path
        self.id = account["Id"]
        self.address = mail["EmailAddress"]
        self.name = mail.get("Name") or ""
        self.mail = mail

    def goa(self, interface, method, arguments=None):
        return self.bus.call_sync(GOA, self.path, f"{GOA}.{interface}", method, arguments, None,
                                  Gio.DBusCallFlags.NONE, NETWORK_SECONDS * 1000, None).unpack()

    def secret(self, kind):
        """Returns how to sign in, and with what."""
        self.goa("Account", "EnsureCredentials")
        try:
            return "token", self.goa("OAuth2Based", "GetAccessToken")[0]
        except GLib.Error:
            return "password", self.goa("PasswordBased", "GetPassword",
                                        GLib.Variant("(s)", (f"{kind}-password",)))[0]

    def server(self, kind, secure_port, plain_port):
        host, _, port = self.mail[f"{kind}Host"].partition(":")
        secure = self.mail.get(f"{kind}UseSsl")
        if not secure and not self.mail.get(f"{kind}UseTls"):
            raise ValueError(f"{self.address} is set up without encryption, which Courier does not use.")
        return host, int(port or (secure_port if secure else plain_port)), secure

    @staticmethod
    def token_login(user, token):
        return f"user={user}\x01auth=Bearer {token}\x01\x01"

    def imap(self):
        host, port, secure = self.server("Imap", 993, 143)
        context = ssl.create_default_context()
        if secure:
            server = imaplib.IMAP4_SSL(host, port, ssl_context=context, timeout=NETWORK_SECONDS)
        else:
            server = imaplib.IMAP4(host, port, timeout=NETWORK_SECONDS)
            server.starttls(context)
        user = self.mail.get("ImapUserName") or self.address
        how, secret = self.secret("imap")
        if how == "token":
            server.authenticate("XOAUTH2", lambda _: self.token_login(user, secret).encode())
        else:
            server.login(user, secret)
        # Servers offer more after signing in, and imaplib only asks before.
        server.capabilities = tuple(checked(server.capability())[-1].decode().upper().split())
        return server

    def smtp(self):
        host, port, secure = self.server("Smtp", 465, 587)
        context = ssl.create_default_context()
        if secure:
            server = smtplib.SMTP_SSL(host, port, context=context, timeout=NETWORK_SECONDS)
        else:
            server = smtplib.SMTP(host, port, timeout=NETWORK_SECONDS)
            server.starttls(context=context)
        if self.mail.get("SmtpUseAuth", True):
            user = self.mail.get("SmtpUserName") or self.address
            how, secret = self.secret("smtp")
            if how == "token":
                server.ehlo_or_helo_if_needed()
                server.auth("XOAUTH2", lambda challenge=None: self.token_login(user, secret)
                            if challenge is None else "")
            else:
                server.login(user, secret)
        return server


def checked(reply):
    status, data = reply
    if status != "OK":
        detail = data[0].decode(errors="replace") if data and data[0] else status
        raise ValueError(f"The mail server refused: {detail}")
    return data


def special_folder(server, use):
    """Finds the Sent or Trash folder, whatever its name in this language."""
    for line in checked(server.list()):
        match = re.fullmatch(rb'\(([^)]*)\) (?:"[^"]*"|NIL) (.+)', line or b"")
        if match and use.lower() in match[1].lower().split():
            return match[2].decode()
    return None


class Worker(threading.Thread):
    """Does what may have to wait, one job after another."""

    def __init__(self, courier, name):
        super().__init__(name=f"courier-{name}", daemon=True)
        self.courier = courier
        self.jobs = queue.Queue()

    def do(self, job, *arguments, failed=None):
        self.jobs.put((job, arguments, failed))

    def run(self):
        while True:
            job, arguments, failed = self.jobs.get()
            try:
                job(*arguments)
            except Exception as error:  # A bad mail, server or contact must not end the thread.
                message = self.explain(error)
                log(f"{self.name}: {type(error).__name__}: {message}")
                GLib.idle_add(failed or self.courier.failed, message)

    @staticmethod
    def explain(error):
        if isinstance(error, GLib.Error):
            Gio.DBusError.strip_remote_error(error)
            return reason(error)
        if isinstance(error, ssl.SSLCertVerificationError):
            return f"The mail server's certificate is not valid: {error.verify_message}"
        if isinstance(error, smtplib.SMTPAuthenticationError):
            return "The mail server refused the sign-in. Check the account in Online accounts."
        if isinstance(error, imaplib.IMAP4.error):
            return f"The mail server refused: {error}"
        if isinstance(error, (socket.gaierror, TimeoutError, ConnectionError)):
            return "The mail server cannot be reached."
        return str(error) or type(error).__name__


class Mail(Worker):
    """Talks to the mail servers."""

    def __init__(self, courier, bus):
        super().__init__(courier, "mail")
        self.bus = bus

    def accounts(self):
        reply = self.bus.call_sync(
            GOA, "/org/gnome/OnlineAccounts", "org.freedesktop.DBus.ObjectManager",
            "GetManagedObjects", None, None, Gio.DBusCallFlags.NONE, NETWORK_SECONDS * 1000, None)
        found = []
        for path, interfaces in sorted(reply.unpack()[0].items()):
            account, mail = interfaces.get(f"{GOA}.Account"), interfaces.get(f"{GOA}.Mail")
            if account and mail and not account.get("MailDisabled") and mail.get("ImapSupported", True):
                found.append(Account(self.bus, path, account, mail))
        return found

    def account(self, identifier):
        for account in self.accounts():
            if account.id == identifier:
                return account
        raise ValueError("This email account is no longer set up.")

    def keyring_locked(self):
        """Signing in with a locked keyring opens a prompt that takes over the whole screen."""
        try:
            return self.bus.call_sync(
                SECRETS, "/org/freedesktop/secrets/aliases/default", PROPERTIES, "Get",
                GLib.Variant("(ss)", ("org.freedesktop.Secret.Collection", "Locked")), None,
                Gio.DBusCallFlags.NONE, 10_000, None).unpack()[0]
        except GLib.Error:
            return False  # There is no keyring, or nothing in it yet.

    def sync(self, asked=False):
        accounts = self.accounts()
        GLib.idle_add(self.courier.accounts_found, [
            {"id": account.id, "address": account.address} for account in accounts])
        locked = bool(accounts) and not asked and self.keyring_locked()
        GLib.idle_add(self.courier.keyring_seen, locked)
        if locked:
            return
        problems = []
        for account in accounts:
            try:
                GLib.idle_add(self.courier.mail_found, account.id, *self.inbox(account))
            except Exception as error:  # The other accounts still work.
                message = self.explain(error)
                log(f"{account.id}: {type(error).__name__}: {message}")
                problems.append(f"{account.address}: {message}")
        GLib.idle_add(self.courier.mail_synced, "\n".join(problems))

    def inbox(self, account):
        server = account.imap()
        try:
            checked(server.select("INBOX", readonly=True))
            validity = (server.response("UIDVALIDITY")[1] or [b"0"])[0].decode()
            uids = [int(uid) for uid in (checked(server.uid("SEARCH", "UNDELETED"))[0] or b"").split()]
            uids = sorted(uids)[-MAIL_LIMIT:]
            headers = []
            if uids:
                data = checked(server.uid(
                    "FETCH", ",".join(map(str, uids)),
                    "(UID FLAGS BODY.PEEK[HEADER.FIELDS (FROM SUBJECT DATE)])"))
                for index, item in enumerate(data):
                    if not isinstance(item, tuple):
                        continue
                    after = data[index + 1] if index + 1 < len(data) else b""
                    # Servers may put the UID and flags behind the header.
                    about = item[0] + (after if isinstance(after, bytes) else b"")
                    uid = re.search(rb"\bUID (\d+)", about)
                    if uid:
                        headers.append(read_header(item[1], int(uid[1]), b"\\Seen" in about))
            return validity, headers, uids
        finally:
            self.leave(server)

    @staticmethod
    def leave(server):
        try:
            server.logout()
        except (OSError, imaplib.IMAP4.error):
            pass

    @staticmethod
    def fetch(server, mail):
        uid = str(mail["uid"])
        size = re.search(rb"RFC822\.SIZE (\d+)", (checked(
            server.uid("FETCH", uid, "(RFC822.SIZE)"))[0] or b""))
        if not size:
            raise ValueError("This email is no longer in the inbox.")
        if int(size[1]) > MAX_MAIL_BYTES:
            raise ValueError("This email is too large to open here.")
        data = checked(server.uid("FETCH", uid, "(BODY.PEEK[])"))
        raw = next(item[1] for item in data if isinstance(item, tuple))
        return email.message_from_bytes(raw, policy=email.policy.default)

    def open(self, mail):
        server = self.account(mail["account"]).imap()
        try:
            checked(server.select("INBOX"))
            message = self.fetch(server, mail)
            body = mail_text(message)
            files = [(name, len(data)) for name, data in attachments(message)]
            answer = email.utils.parseaddr(str(message["Reply-To"] or message["From"] or ""))[1]
            identifier = str(message["Message-ID"] or "").strip()
            reply = {"to": answer or mail["address"], "id": identifier,
                     "references": " ".join(f"{message['References'] or ''} {identifier}".split())}
            GLib.idle_add(self.courier.mail_opened, mail["id"], body, json.dumps(reply), files)
            checked(server.uid("STORE", str(mail["uid"]), "+FLAGS", r"(\Seen)"))
        finally:
            self.leave(server)

    def save_file(self, mail, place):
        server = self.account(mail["account"]).imap()
        try:
            checked(server.select("INBOX", readonly=True))
            files = attachments(self.fetch(server, mail))
        finally:
            self.leave(server)
        if not 0 <= place < len(files):
            raise ValueError("This attachment is no longer there.")
        path = save_new(downloads_folder(), *files[place])
        GLib.idle_add(self.courier.file_saved, path)

    def delete(self, mail):
        server = self.account(mail["account"]).imap()
        try:
            trash = special_folder(server, rb"\Trash")
            if not trash:
                raise ValueError("This account has no Trash folder, so nothing was deleted.")
            checked(server.select("INBOX"))
            uid = str(mail["uid"])
            if "MOVE" in server.capabilities:
                checked(server.uid("MOVE", uid, trash))
            else:
                checked(server.uid("COPY", uid, trash))
                checked(server.uid("STORE", uid, "+FLAGS", r"(\Deleted)"))
                if "UIDPLUS" in server.capabilities:
                    checked(server.uid("EXPUNGE", uid))
            GLib.idle_add(self.courier.mail_deleted, mail["id"])
        finally:
            self.leave(server)

    def send(self, request, reply):
        account = self.account(request["account"])
        message = email.message.EmailMessage(
            policy=email.policy.SMTP.clone(cte_type="7bit"))
        recipients = [address for _, address in email.utils.getaddresses([request["to"]]) if address]
        if not recipients or not all(re.fullmatch(r"[^@\s]+@[^@\s]+", address) for address in recipients):
            raise ValueError("Enter an email address to send to.")
        message["From"] = email.utils.formataddr((account.name, account.address))
        message["To"] = ", ".join(recipients)
        message["Subject"] = " ".join(request["subject"].split())
        message["Date"] = email.utils.localtime()
        message["Message-ID"] = email.utils.make_msgid(domain=account.address.rpartition("@")[2])
        if reply.get("id"):
            message["In-Reply-To"] = reply["id"]
            message["References"] = reply["references"]
        message.set_content(request["body"])
        total = 0
        for name in request.get("files", []):
            path = Path(name)
            data = path.read_bytes()
            total += len(data)
            if total > MAX_ATTACHED_BYTES:
                raise ValueError("The attachments are larger than 20 MB together.")
            kind, encoding = mimetypes.guess_type(path.name)
            kind = kind if kind and not encoding else "application/octet-stream"
            message.add_attachment(data, *kind.split("/", 1), filename=path.name)
        server = account.smtp()
        try:
            refused = server.send_message(message, account.address, recipients)
        finally:
            try:
                server.quit()
            except (OSError, smtplib.SMTPException):
                pass
        note = f"Not delivered to {', '.join(refused)}." if refused else ""
        # It has left. Whatever goes wrong now must not look as if it had to be sent again.
        try:
            self.keep_sent(account, message)
        except Exception as error:
            log(f"sent mail: {self.explain(error)}")
            note = f"{note} It was sent, but could not be saved in the Sent folder.".strip()
        GLib.idle_add(self.courier.mail_sent, note)

    @staticmethod
    def keep_sent(account, message):
        if account.mail["ImapHost"].partition(":")[0] in ("imap.gmail.com", "imap.googlemail.com"):
            return  # Gmail does this itself.
        server = account.imap()
        try:
            folder = special_folder(server, rb"\Sent")
            if not folder:
                raise ValueError("there is no Sent folder")
            checked(server.append(folder, r"(\Seen)", None, message.as_bytes()))
        finally:
            Mail.leave(server)


def card_texts(data):
    """The cards of a vCard file, which can hold any number of them."""
    text = data.decode("utf-8-sig", errors="replace")
    return re.findall(r"^BEGIN:VCARD\s*$.*?^END:VCARD\s*$", text, re.S | re.M | re.I)


class AddressBook(Worker):
    """The address books of Evolution Data Server, which GNOME's apps use too."""

    def __init__(self, courier):
        super().__init__(courier, "contacts")

    def load(self):
        for name in ("EDataServer", "EBook", "EBookContacts"):
            gi.require_version(name, "1.2")
        from gi.repository import EBook, EBookContacts, EDataServer
        self.book, self.kinds, self.data = EBook, EBookContacts, EDataServer
        self.fields = {"phones": (EBookContacts.ContactField.TEL, "TEL", "CELL"),
                       "emails": (EBookContacts.ContactField.EMAIL, "EMAIL", "HOME")}
        return EDataServer.SourceRegistry.new_sync(None)

    def open(self, source):
        # The largest number means not to wait for an account's server. What is stored is ready at once.
        return self.book.BookClient.connect_sync(source, 2**32 - 1, None)

    def find(self, identifier):
        """Returns the address book and contact that `read` gave this identifier."""
        book, _, uid = identifier.partition(" ")
        source = self.load().ref_source(book)
        if source is None:
            raise ValueError("This address book is no longer there.")
        client = self.open(source)
        if client.is_readonly():
            raise ValueError("This contact cannot be changed here. Its account keeps it.")
        return client, client.get_contact_sync(uid, None)[1]

    @staticmethod
    def every(client):
        return client.get_contacts_sync('(contains "x-evolution-any-field" "")', None)[1]

    def values(self, contact, kind):
        """The phone numbers or email addresses of a contact that say something."""
        return [one for one in contact.get_attributes(self.fields[kind][0]) if one.get_value()]

    def read(self):
        people, problems = [], []
        for source in self.load().list_enabled(self.data.SOURCE_EXTENSION_ADDRESS_BOOK):
            try:
                client = self.open(source)
                editable, found = not client.is_readonly(), self.every(client)
            except GLib.Error as error:  # The other books still work.
                problems.append(f"{source.get_display_name()}: {self.explain(error)}")
                log(problems[-1])
                continue
            for contact in found:
                person = self.describe(contact)
                if person["name"]:
                    people.append({**person, "editable": editable,
                                   "id": f"{source.get_uid()} {contact.get_property('id')}"})
        people.sort(key=lambda person: person["name"].casefold())
        GLib.idle_add(self.courier.people_found, people, "\n".join(problems))

    def describe(self, contact):
        person = {"name": "", "note": contact.get_property("note") or ""}
        for kind in self.fields:
            person[kind] = []
            for one in self.values(contact, kind):
                labels = [value for parameter in one.get_params() or []
                          if parameter.get_name().upper() == "TYPE"
                          for value in parameter.get_values() or []]
                person[kind].append({"value": one.get_value().removeprefix("tel:"),
                                     "label": self.label(labels)})
        values = [one["value"] for one in person["phones"] + person["emails"]]
        names = [contact.get_property(name) for name in ("full-name", "org", "file-as")]
        person["name"] = next((name.strip() for name in names + values if name and name.strip()), "")
        return person

    @staticmethod
    def label(types):
        names = {"CELL": "Mobile", "HOME": "Home", "WORK": "Work", "FAX": "Fax", "PAGER": "Pager"}
        return " ".join(names[one.upper()] for one in types if one.upper() in names)

    def save(self, request):
        """Changes what the page shows and leaves everything else about the person alone."""
        name = " ".join(request["name"].split())
        phones, emails = ([" ".join(value.split()) for value in request[kind]]
                          for kind in ("phones", "emails"))
        if not any((name, *phones, *emails)):
            raise ValueError("Enter a name, a number or an email address.")
        if request.get("id"):
            client, contact = self.find(request["id"])
        else:
            source = self.load().ref_default_address_book()
            client, contact = self.open(source), self.kinds.Contact()
        for value in self.change(contact, "phones", phones):
            dialable(value)
        for value in self.change(contact, "emails", emails):
            if not re.fullmatch(r"[^@\s]+@[^@\s]+", value):
                raise ValueError(f"{value} is not an email address.")
        name = name or next(value for value in phones + emails if value)
        if name != contact.get_property("full-name"):
            contact.set_property("full-name", name)
            contact.set_property("name", self.kinds.ContactName.from_string(name))
            contact.set_property("file-as", name)  # Otherwise it is still sorted under the old one.
        if request["note"].strip() != (contact.get_property("note") or "").strip():
            contact.set_property("note", request["note"].strip() or None)
        if request.get("id"):
            client.modify_contact_sync(contact, 0, None)
            identifier = request["id"]
        else:
            uid = client.add_contact_sync(contact, 0, None)[1]
            identifier = f"{source.get_uid()} {uid}"
        self.read()
        GLib.idle_add(self.courier.emit, {"event": "person_saved", "id": identifier})

    def change(self, contact, kind, values):
        """Puts `values` in the first places and returns those that are new."""
        field, name, label = self.fields[kind]
        kept, fresh = self.values(contact, kind), []
        for place, value in enumerate(values):
            one = kept[place] if place < len(kept) else None
            if one and value == " ".join(one.get_value().removeprefix("tel:").split()):
                continue
            if value:
                fresh.append(value)
            if one:
                one.remove_values()  # It stays a work number, say.
            elif value:
                one = self.kinds.VCardAttribute.new(None, name)
                parameter = self.kinds.VCardAttributeParam.new("TYPE")
                parameter.add_value(label)
                one.add_param(parameter)
                kept.append(one)
            if value:
                one.add_value(value)
        contact.set_attributes(field, [one for one in kept if one.get_value()])
        return fresh

    def delete(self, identifier):
        client, contact = self.find(identifier)
        client.remove_contact_sync(contact, 0, None)
        self.read()
        GLib.idle_add(self.courier.emit, {"event": "person_deleted", "id": identifier})

    def add_file(self, name):
        """Adds the people of a vCard file, such as Android and iPhones export."""
        path = Path(name)
        if path.stat().st_size > MAX_CARD_BYTES:
            raise ValueError("This file is too large.")
        cards = card_texts(path.read_bytes())
        client = self.open(self.load().ref_default_address_book())

        def same(contact):
            person = self.describe(contact)
            return (person["name"].casefold(), *(
                frozenset(number_key(one["value"]) for one in person[kind]) for kind in self.fields))
        known, fresh, skipped = {same(contact) for contact in self.every(client)}, [], 0
        for card in cards:
            contact = self.kinds.Contact.new_from_vcard(card)
            if not self.describe(contact)["name"]:
                continue
            if same(contact) in known:
                skipped += 1
                continue
            known.add(same(contact))
            contact.set_property("id", None)
            fresh.append(contact)
        if not fresh and not skipped:
            raise ValueError("No contacts were found in this file.")
        if fresh:
            client.add_contacts_sync(fresh, 0, None)
            self.read()
        note = f"{len(fresh)} contact{'' if len(fresh) == 1 else 's'} added."
        if skipped:
            note += f" {skipped} {'was' if skipped == 1 else 'were'} already there."
        GLib.idle_add(self.courier.emit, {"event": "people_added", "note": note})


class Courier:
    def __init__(self, loop, output=sys.stdout):
        self.loop, self.output = loop, output
        self.store = Store(data_folder())
        self.accounts, self.names = None, {}
        self.mail_problem, self.pending = "", False
        self.ring = None
        self.keyring_locked = False
        self.sound = CallSound(self)
        self.modem = self.mail = self.people = self.session = None
        try:
            self.modem = Modem(self, Gio.bus_get_sync(Gio.BusType.SYSTEM, None))
        except GLib.Error as error:
            log(f"no system bus: {error.message}")
        try:
            self.session = Gio.bus_get_sync(Gio.BusType.SESSION, None)
            self.mail = Mail(self, self.session)
            self.mail.start()
            self.people = AddressBook(self)
            self.people.start()
            self.session.signal_subscribe(GOA, None, None, None, None, Gio.DBusSignalFlags.NONE,
                                          lambda *_: self.accounts_changed())
        except GLib.Error as error:
            log(f"no session bus: {error.message}")
        self.accounts_timer = None
        for draft in self.store.rows("SELECT value FROM drafts"):
            self.emit({"event": "drafts", "drafts": json.loads(draft["value"])})
        self.refresh()
        GLib.timeout_add_seconds(MAIL_SECONDS, self.refresh)
        self.changed()

    # Events

    def emit(self, event):
        print(json.dumps(event), file=self.output, flush=True)

    def failed(self, message):
        self.emit({"event": "problem", "message": message})

    def changed(self):
        if not self.pending:
            self.pending = True
            GLib.idle_add(self.send_state)

    def name(self, number):
        return self.names.get(number_key(number), "")

    def send_state(self):
        self.pending = False
        modem = self.modem
        call = modem.shown_call() if modem else None
        self.emit({
            "event": "state",
            "call_problem": modem.problem(VOICE) if modem else "Calls are unavailable in this session.",
            "text_problem": modem.problem(MESSAGING) if modem else "Texts are unavailable in this session.",
            "mail_problem": self.mail_problem,
            "keyring_locked": self.keyring_locked,
            "accounts": self.accounts,
            "call": call and {
                "path": call["path"], "number": call["number"], "name": self.name(call["number"]),
                "state": call["state"], "answered": call["answered"], **self.sound.state},
            "calls": [{**row, "name": self.name(row["number"]), "when": when(row["at"])}
                      for row in self.store.calls()],
            "threads": [{**row, "name": self.name(row["number"]), "when": when(row["at"])}
                        for row in self.store.threads()],
            "mails": [{**row, "when": when(row["at"])} for row in self.store.mails()],
        })
        return False

    def send_thread(self, number):
        key = number_key(number)
        self.emit({"event": "thread", "key": key, "number": number,
                   "name": self.name(number),
                   "texts": [{**text, "when": when(text["at"], exact=True)}
                             for text in self.store.thread(key)]})

    def notify(self, title, body):
        if not self.session:
            return
        body = GLib.markup_escape_text(body[:200])
        self.session.call(
            "org.freedesktop.Notifications", "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications", "Notify",
            GLib.Variant("(susssasa{sv}i)", ("Courier", 0, "", title, body, [], {}, -1)),
            None, Gio.DBusCallFlags.NONE, 5000, None, None)

    # Calls and texts

    def text_received(self, number, body, at):
        # A text that could not be deleted is still listed after a restart.
        if self.store.has_text(number, body, at):
            return
        self.store.add_text(number, body, True, at, "received", False)
        self.notify(self.name(number) or number, body)
        self.send_thread(number)
        self.changed()

    def calls_changed(self):
        self.ring_if_needed()
        self.sound.follow(self.modem.calls.values())
        self.changed()

    def call_ended(self, call):
        answered = call["answered"] is not None
        missed = call["incoming"] and not answered and not call.get("declined")
        self.store.run(
            "INSERT INTO calls(number, incoming, at, answered, seconds, seen) VALUES(?,?,?,?,?,?)",
            call["number"] or "Unknown", call["incoming"], call["at"], answered,
            int(time.time() - call["answered"]) if answered else 0, not missed)
        if not self.modem.calls and not answered:
            ask_screen("tabula-rest")
        if missed:
            self.notify("Missed call", self.name(call["number"]) or call["number"] or "Unknown number")
        self.calls_changed()

    def ring_if_needed(self):
        calls = self.modem.calls.values()
        # Someone who is already talking hears the waiting call on screen only.
        ringing = any(call["state"] == "incoming" for call in calls) and \
            not any(call["state"] == "active" for call in calls)
        if ringing and self.ring is None:
            ask_screen("tabula-wake")
            self.play_ring()
        elif not ringing and self.ring is not None:
            ring, self.ring = self.ring, None
            ring.terminate()

    def play_ring(self):
        try:
            self.ring = subprocess.Popen(["paplay", RING_SOUND], stdin=subprocess.DEVNULL,
                                         stdout=subprocess.DEVNULL)
        except OSError as error:
            log(f"cannot ring: {error}")
            return

        def ended(_pid, status, process):
            process.returncode = status
            if self.ring is process:
                self.ring = None
                # A sound that cannot play would otherwise be started again at once.
                GLib.timeout_add(300 if status == 0 else 2000, lambda: self.ring_if_needed())
        GLib.child_watch_add(GLib.PRIORITY_DEFAULT, self.ring.pid, ended, self.ring)

    # Mail

    def refresh(self, asked=False):
        if self.mail:
            self.mail.do(self.mail.sync, asked, failed=self.no_accounts)
            self.people.do(self.people.read, failed=lambda message: self.people_found(
                [], f"The address book is unavailable: {message}"))
        return True

    def accounts_changed(self):
        # Setting up one account sends many signals.
        if self.accounts_timer:
            GLib.source_remove(self.accounts_timer)

        def settled():
            self.accounts_timer = None
            self.mail.do(self.mail.sync, failed=self.no_accounts)
            return False
        self.accounts_timer = GLib.timeout_add_seconds(2, settled)

    def no_accounts(self, message):
        self.accounts = self.accounts or []
        self.mail_synced(f"Online accounts are unavailable: {message}")

    def accounts_found(self, accounts):
        self.accounts = accounts
        self.store.forget_mailboxes([account["id"] for account in accounts])
        self.changed()

    def mail_found(self, account, validity, headers, uids):
        fresh = self.store.update_mailbox(account, validity, headers, uids)
        if len(fresh) == 1:
            self.notify(fresh[0]["name"], fresh[0]["subject"])
        elif fresh:
            self.notify("Email", f"{len(fresh)} new messages")
        self.changed()

    def mail_synced(self, problem):
        self.mail_problem = problem
        self.changed()

    def keyring_seen(self, locked):
        self.keyring_locked = locked
        if locked:
            self.mail_problem = ""
        self.changed()

    def file_saved(self, path):
        try:
            kind = app_open.request_for(str(path))["kind"]
        except ValueError:
            kind = ""
        self.emit({"event": "file", "path": str(path), "name": path.name, "kind": kind})

    def mail_opened(self, identifier, body, reply, files):
        for place, (name, size) in enumerate(files):
            self.store.run("INSERT OR REPLACE INTO files VALUES(?, ?, ?, ?)",
                           identifier, place, safe_name(name), size)
        self.store.run("UPDATE mails SET body = ?, reply = ?, seen = 1 WHERE id = ?",
                       body, reply, identifier)
        self.send_mail(identifier)
        self.changed()

    def send_mail(self, identifier):
        for mail in self.store.rows("SELECT * FROM mails WHERE id = ?", identifier):
            reply = json.loads(mail["reply"] or "{}")
            self.emit({"event": "mail", "id": mail["id"], "body": mail["body"],
                       "reply_to": reply.get("to", mail["address"]),
                       "files": self.store.rows(
                           "SELECT name, size FROM files WHERE mail = ? ORDER BY place", identifier)})

    def mail_deleted(self, identifier):
        self.store.run("DELETE FROM mails WHERE id = ?", identifier)
        self.emit({"event": "mail_deleted", "id": identifier})
        self.changed()

    def mail_sent(self, note):
        self.emit({"event": "mail_sent", "note": note})

    def people_found(self, people, problem):
        self.names = {number_key(phone["value"]): person["name"]
                      for person in people for phone in person["phones"]}
        self.emit({"event": "people", "people": people, "problem": problem})
        self.changed()

    def stored_mail(self, identifier):
        found = self.store.rows("SELECT * FROM mails WHERE id = ?", identifier)
        if not found:
            raise ValueError("This email is no longer in the inbox.")
        return found[0]

    # Requests

    def handle(self, request):
        action = request["do"]
        if action == "refresh":
            self.refresh()
        elif action == "unlock":
            self.refresh(asked=True)
        elif action == "dial":
            self.need_modem().dial(dialable(request["number"]))
        elif action in ("answer", "hang_up", "tone"):
            self.control_call(action, request)
        elif action in ("mute", "speaker"):
            self.sound.change("muted" if action == "mute" else "speaker", bool(request["on"]))
        elif action == "text":
            self.send_text(dialable(request["number"]), request["body"])
        elif action == "retry_text":
            self.retry_text(request["id"])
        elif action == "delete_thread":
            self.store.run("DELETE FROM texts WHERE key = ?", number_key(request["number"]))
            self.changed()
        elif action == "clear_calls":
            self.store.run("DELETE FROM calls")
            self.changed()
        elif action == "search":
            found = self.store.search(request["words"]) if request["words"].strip() else []
            self.emit({"event": "found", "words": request["words"], "threads": [
                {**row, "name": self.name(row["number"]), "when": when(row["at"])} for row in found]})
        elif action == "keep_drafts":
            self.store.run("INSERT OR REPLACE INTO drafts VALUES(1, ?)", json.dumps(request["drafts"]))
        elif action == "open_file":
            self.need_mail().do(self.mail.save_file, self.stored_mail(request["id"]), request["place"])
        elif action == "read_thread":
            self.store.run("UPDATE texts SET seen = 1 WHERE key = ?", number_key(request["number"]))
            self.send_thread(request["number"])
            self.changed()
        elif action == "see_calls":
            self.store.run("UPDATE calls SET seen = 1 WHERE NOT seen")
            self.changed()
        elif action == "open_mail":
            mail = self.stored_mail(request["id"])
            if mail["body"] is None:
                self.need_mail().do(self.mail.open, mail)
            else:
                self.send_mail(mail["id"])
        elif action == "delete_mail":
            self.need_mail().do(self.mail.delete, self.stored_mail(request["id"]))
        elif action == "send_mail":
            reply = {}
            if request.get("reply"):
                reply = json.loads(self.stored_mail(request["reply"])["reply"] or "{}")
            self.need_mail().do(self.mail.send, request, reply, failed=lambda message: self.emit(
                {"event": "mail_failed", "message": message}))
        elif action in ("save_person", "delete_person", "add_people"):
            if not self.people:
                raise ValueError("Contacts are unavailable in this session.")
            job, value = {"save_person": (self.people.save, request),
                          "delete_person": (self.people.delete, request.get("id")),
                          "add_people": (self.people.add_file, request.get("file"))}[action]
            self.people.do(job, value, failed=lambda message: self.emit(
                {"event": "person_failed", "message": message}))
        else:
            raise ValueError(f"Unknown request: {action}")

    def need_mail(self):
        if not self.mail:
            raise ValueError("Email is unavailable in this session.")
        return self.mail

    def need_modem(self):
        if not self.modem:
            raise ValueError("The phone's modem is unavailable in this session.")
        return self.modem

    def control_call(self, action, request):
        modem = self.need_modem()
        call = modem.calls.get(request["path"])
        if call is None:
            return  # It ended while the finger was on its way.
        if action == "answer":
            others = [other for other in modem.calls.values() if other is not call]
            if others:
                raise ValueError("End the current call first.")
            modem.call(call["path"], CALL, "Accept", failed=self.failed)
        elif action == "hang_up":
            call["declined"] = True
            modem.call(call["path"], CALL, "Hangup", failed=self.failed)
        elif re.fullmatch(r"[0-9*#]", request["tone"]):
            modem.call(call["path"], CALL, "SendDtmf", GLib.Variant("(s)", (request["tone"],)),
                       failed=self.failed)

    def send_text(self, number, body):
        if not body.strip():
            raise ValueError("Write a text first.")
        identifier = self.store.add_text(number, body, False, time.time(), "sending", True)
        self.hand_over(identifier, number, body)

    def retry_text(self, identifier):
        found = self.store.rows("""SELECT number, body FROM texts WHERE id = ?
                                   AND status IN ('failed', 'unknown')""", identifier)
        if found:  # Two quick taps must not send it twice.
            self.store.run("UPDATE texts SET status = 'sending', at = ? WHERE id = ?",
                           time.time(), identifier)
            self.hand_over(identifier, found[0]["number"], found[0]["body"])

    def hand_over(self, identifier, number, body):
        def finished(error):
            self.store.run("UPDATE texts SET status = ? WHERE id = ?",
                           "failed" if error else "sent", identifier)
            if error:
                self.failed(f"The text was not sent. {error}")
            self.send_thread(number)
            self.changed()
        self.send_thread(number)
        self.changed()
        if self.modem:
            self.modem.send_text(number, body, finished)
        else:
            finished("Texts are unavailable in this session.")


class Links:
    """Takes tel:, sms: and mailto: links from other apps."""

    def __init__(self, courier):
        self.courier = courier
        self.path = app_open.courier_socket_path()
        self.server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        try:
            self.server.bind(str(self.path))
        except OSError as error:
            if error.errno != errno.EADDRINUSE or not self.stale():
                raise
            self.path.unlink()
            self.server.bind(str(self.path))
        self.path.chmod(0o600)
        self.server.listen(4)
        GLib.io_add_watch(self.server.fileno(), GLib.PRIORITY_DEFAULT, GLib.IOCondition.IN, self.accept)

    def stale(self):
        if not stat.S_ISSOCK(self.path.lstat().st_mode):
            return False
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as probe:
            try:
                probe.connect(str(self.path))
            except ConnectionRefusedError:
                return True
        return False

    def accept(self, *_):
        connection, _ = self.server.accept()
        with connection:
            connection.settimeout(1)
            try:
                _, uid, _ = struct.unpack("3i", connection.getsockopt(
                    socket.SOL_SOCKET, socket.SO_PEERCRED, struct.calcsize("3i")))
                if uid != os.getuid():
                    raise ValueError("This link belongs to a different user.")
                data = bytearray()
                while not data.endswith(b"\n"):
                    chunk = connection.recv(4096)
                    if not chunk or len(data) + len(chunk) > app_open.MAX_REQUEST_BYTES:
                        raise ValueError("Invalid link request.")
                    data.extend(chunk)
                request = app_open.request_for(json.loads(data)["uri"])
                if request["kind"] not in app_open.COURIER_KINDS:
                    raise ValueError("Courier does not open this kind of link.")
                self.courier.emit(compose_from_uri(request["kind"], request["uri"]))
                response = {"status": "accepted"}
            except (OSError, ValueError, KeyError, TypeError) as error:
                response = {"error": str(error)}
            try:
                connection.sendall(json.dumps(response).encode() + b"\n")
            except OSError as error:
                log(f"link: {error}")
        return True

    def close(self):
        self.server.close()
        self.path.unlink(missing_ok=True)


def main():
    loop = GLib.MainLoop()
    courier = Courier(loop)
    links = None
    try:
        links = Links(courier)
    except (OSError, RuntimeError) as error:
        log(f"links from other apps are unavailable: {error}")
    buffer = bytearray()

    def read(descriptor, _condition):
        data = os.read(descriptor, 65536)
        if not data:  # The shell has gone.
            loop.quit()
            return False
        buffer.extend(data)
        while b"\n" in buffer:
            line, _, rest = bytes(buffer).partition(b"\n")
            buffer[:] = rest
            try:
                courier.handle(json.loads(line))
            except ValueError as error:
                courier.failed(str(error))
            except Exception as error:  # Raising here would leave the shell unheard from then on.
                log(f"request: {type(error).__name__}: {error}")
                courier.failed("Something went wrong in Courier. Try again.")
        return True

    GLib.io_add_watch(sys.stdin.fileno(), GLib.PRIORITY_DEFAULT,
                      GLib.IOCondition.IN | GLib.IOCondition.HUP, read)
    try:
        loop.run()
    finally:
        if courier.ring:
            courier.ring.terminate()
        if links:
            links.close()


if __name__ == "__main__":
    main()
