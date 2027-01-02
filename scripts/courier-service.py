#!/usr/bin/python3
"""Calls, texts, email and contacts for Tabula Courier.

The shell starts this and talks to it in lines of JSON: requests on standard input,
events on standard output. Calls and texts go through ModemManager. Email uses the
accounts of GNOME Online Accounts, which also keeps their passwords and tokens.
Contacts are in the address books of Evolution Data Server.
"""
import base64
import contextlib
import email
import email.headerregistry
import email.message
import email.policy
import email.utils
import functools
import html.parser
import imaplib
import importlib.util
import json
import mimetypes
import os
from pathlib import Path
import queue
import re
import shutil
import smtplib
import socket
import sqlite3
import ssl
import subprocess
import sys
import threading
import time
from datetime import datetime, timezone
from urllib.parse import parse_qs, unquote, urlsplit

import gi
gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib

sys.path.insert(0, str(Path(__file__).resolve().parent))
import courier_pictures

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
RADIO_ON = 3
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
SENSORS = "/run/tabula-sensors/link"

LIST_LIMIT = 200
MAIL_LIMIT = 50
MAIL_SECONDS = 300
MAX_MAIL_BYTES = 10 * 1024 * 1024
MAX_HEADER = 2000
MAX_BODY = 50_000
# Stands in a text where a picture belongs. The sign means just that, and the number says which one.
PICTURE_MARK = "\ufffc{}\ufffc"
SMALL_PICTURE = 32
MAX_FILES = 100
MAX_ATTACHED_BYTES = 20 * 1024 * 1024
MAX_CARD_BYTES = 50 * 1024 * 1024
# Phones may call these without a working SIM card or their own network. ModemManager decides
# which of them it allows.
EMERGENCY = {"000", "08", "110", "112", "118", "119", "911", "999"}
NETWORK_SECONDS = 30
CONFIRM_SECONDS = 600  # A server may need this long to accept an email (RFC 5321, 4.5.3.2.6).
PIECE_BYTES = 64 * 1024
STORAGE_SECONDS = 60


def log(message):
    # The log may lie on a full storage, which must not end a call.
    with contextlib.suppress(OSError):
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


def ask_screen(what):
    """Asks native-init.c to wake the screen or let it rest: it owns the backlight."""
    try:
        runtime_file(f"tabula-{what}-call").touch(mode=0o600)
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


# An id must not be used again: the shell may still show an email that has left the inbox.
MAILS = """(
    id INTEGER PRIMARY KEY AUTOINCREMENT, account TEXT NOT NULL, uid INTEGER NOT NULL,
    name TEXT NOT NULL, address TEXT NOT NULL, subject TEXT NOT NULL,
    at REAL NOT NULL, seen INTEGER NOT NULL, body TEXT, reply TEXT,
    UNIQUE(account, uid))"""
DAMAGED = (sqlite3.SQLITE_CORRUPT, sqlite3.SQLITE_NOTADB)
UNWRITABLE = (sqlite3.SQLITE_FULL, sqlite3.SQLITE_IOERR, sqlite3.SQLITE_READONLY, sqlite3.SQLITE_CANTOPEN)


def is_error(error, codes):
    return getattr(error, "sqlite_errorcode", 0) & 0xFF in codes


def saving(change):
    """Has a change of the store go on in memory if it cannot be saved."""
    @functools.wraps(change)
    def changed(store, *values):
        try:
            return change(store, *values)
        except sqlite3.DatabaseError as error:
            if not store.leave_file(error):
                raise
        return change(store, *values)
    return changed


class Store:
    """What Courier keeps, in a file as long as that works. Full or broken storage must not stop
    calls and texts, so without the file it goes on in memory."""

    def __init__(self, folder, tell=log):
        self.folder, self.tell = folder, tell
        self.lasting = True
        self.copied = False  # Whether the memory began with all that the file holds.
        try:
            self.db = self.open()
        except (OSError, sqlite3.Error) as error:
            self.db = sqlite3.connect(":memory:")
            self.not_lasting(error)
        try:
            self.prepare()
        except sqlite3.DatabaseError as error:
            if not self.leave_file(error):
                raise
        self.renew_mails()
        # A text that was on its way when the phone stopped may or may not have arrived.
        self.run("UPDATE texts SET status = 'unknown', seen = 0 WHERE status = 'sending'")

    def open(self):
        """Opens the file, or a new one if it is damaged."""
        self.folder.mkdir(mode=0o700, parents=True, exist_ok=True)
        self.folder.chmod(0o700)
        path = self.folder / "courier.db"
        path.touch(mode=0o600)
        db = sqlite3.connect(path)
        try:
            if db.execute("PRAGMA quick_check(1)").fetchone()[0] == "ok":
                return db
        except sqlite3.DatabaseError as error:
            if not is_error(error, DAMAGED):
                raise
        db.close()
        kept = path.with_name(f"courier-damaged-{int(time.time())}.db")
        path.rename(kept)
        self.tell("Courier's list of calls, texts and emails was damaged, so it starts empty. "
                  f"The old one is kept as {kept.name}.")
        path.touch(mode=0o600)
        return sqlite3.connect(path)

    def prepare(self):
        self.db.row_factory = sqlite3.Row
        self.db.executescript(f"""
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
            CREATE TABLE IF NOT EXISTS mails{MAILS};
            CREATE TABLE IF NOT EXISTS mailboxes(account TEXT PRIMARY KEY, validity TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS files(
                mail INTEGER NOT NULL REFERENCES mails(id) ON DELETE CASCADE,
                place INTEGER NOT NULL, name TEXT NOT NULL, size INTEGER NOT NULL,
                PRIMARY KEY(mail, place));
            CREATE TABLE IF NOT EXISTS picture_senders(address TEXT PRIMARY KEY);
            CREATE TABLE IF NOT EXISTS drafts(id INTEGER PRIMARY KEY CHECK (id = 1), value TEXT NOT NULL);
        """)

    def renew_mails(self):
        """The table of older versions used ids again. This keeps everything that is in it."""
        table = self.db.execute("SELECT sql FROM sqlite_master WHERE name = 'mails'").fetchone()[0]
        if "AUTOINCREMENT" in table:
            return
        try:
            self.db.executescript(f"""
                PRAGMA foreign_keys = OFF;
                BEGIN;
                CREATE TABLE new_mails{MAILS};
                INSERT INTO new_mails SELECT * FROM mails;
                DROP TABLE mails;
                ALTER TABLE new_mails RENAME TO mails;
                COMMIT;
            """)
        except sqlite3.Error as error:  # The old table still works, and there may be room next time.
            log(f"emails keep their old table: {error}")
            self.db.rollback()
        self.db.execute("PRAGMA foreign_keys = ON")

    def leave_file(self, error):
        """Goes on in memory. Returns False if the file is not to blame."""
        if not self.lasting or not is_error(error, DAMAGED + UNWRITABLE):
            return False
        file, self.db = self.db, sqlite3.connect(":memory:")
        self.copied = not is_error(error, DAMAGED)
        if self.copied:
            try:
                file.backup(self.db)
            except sqlite3.Error as unreadable:
                self.copied = False
                log(f"the lists cannot be read: {unreadable}")
        file.close()
        self.prepare()
        self.not_lasting(error)
        return True

    def not_lasting(self, error):
        self.lasting = False
        log(f"cannot save: {error}")
        self.tell("The phone's storage is full or does not work. "
                  "New calls, texts and emails are listed only until the phone restarts.")

    def save_all(self):
        """Puts what is in memory into the file. Returns False if that is still not possible."""
        file = None
        try:
            file = self.open()
            if not self.copied and file.execute("PRAGMA page_count").fetchone()[0]:
                raise OSError("the file holds other lists")
            # To try in vain would write all of it every time.
            if shutil.disk_usage(self.folder).free < 2 * len(self.db.serialize()) + 2**20:
                raise OSError("there is still too little room")
            self.db.backup(file)
        except (OSError, sqlite3.Error) as error:
            log(f"cannot save yet: {error}")
            if file:
                file.close()
            return False
        self.db.close()
        self.db, self.lasting = file, True
        self.prepare()
        return True

    @saving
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
        """`unsent` counts own texts that failed, until their conversation has been on screen."""
        return self.rows("""
            SELECT t.number, t.key, t.body, t.at, t.incoming, t.status,
                (SELECT count(*) FROM texts u WHERE u.key = t.key AND NOT u.seen AND u.incoming) AS unread,
                (SELECT count(*) FROM texts u WHERE u.key = t.key AND NOT u.seen AND NOT u.incoming) AS unsent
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
            SELECT number, key, body, max(at) AS at, incoming, status, 0 AS unread, 0 AS unsent
            FROM texts WHERE body LIKE ? ESCAPE '\\' GROUP BY key ORDER BY at DESC LIMIT 50""", pattern)

    def calls(self):
        return self.rows("SELECT * FROM calls ORDER BY at DESC, id DESC LIMIT ?", LIST_LIMIT)

    def mails(self):
        return self.rows("""SELECT id, account, name, address, subject, at, seen FROM mails
                            ORDER BY at DESC LIMIT ?""", LIST_LIMIT)

    def mail(self, identifier):
        """An email with the numbering that its `uid` belongs to, or None."""
        found = self.rows("""SELECT mails.*, validity FROM mails LEFT JOIN mailboxes USING(account)
                             WHERE id = ?""", identifier)
        return found[0] if found else None

    def files(self, identifier):
        return self.rows("SELECT place, name, size FROM files WHERE mail = ? ORDER BY place", identifier)

    @saving
    def keep_mail(self, identifier, body, reply, files):
        with self.db:
            found = self.db.execute("UPDATE mails SET body = ?, reply = ?, seen = 1 WHERE id = ?",
                                    (body, reply, identifier))
            if found.rowcount:  # It may have left the inbox by now.
                self.db.execute("DELETE FROM files WHERE mail = ?", (identifier,))
                self.db.executemany("INSERT INTO files VALUES(?, ?, ?, ?)", [
                    (identifier, place, name, size) for place, (name, size) in enumerate(files)])

    @saving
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

    @saving
    def forget_mailboxes(self, accounts):
        """An account that was removed takes its mail with it."""
        marks = ",".join("?" * len(accounts))
        with self.db:
            for table in ("mails", "mailboxes"):
                self.db.execute(f"DELETE FROM {table} WHERE account NOT IN ({marks})", accounts)


class Modem:
    """Follows the first modem that ModemManager offers."""

    RADIO_PATIENCE = 5  # seconds that an emergency call waits for the radio

    def __init__(self, courier, bus):
        self.courier, self.bus = courier, bus
        self.path = None
        self.properties = {}
        self.calls = {}
        self.receiving, self.saved = {}, set()
        self.signals = []
        self.dialing = False
        bus.signal_subscribe(MM, "org.freedesktop.DBus.ObjectManager", None, None, None,
                             Gio.DBusSignalFlags.NONE, lambda *_: self.look())
        Gio.bus_watch_name_on_connection(
            bus, MM, Gio.BusNameWatcherFlags.AUTO_START,
            lambda *_: self.look(), lambda *_: self.lost())

    def call(self, path, interface, method, arguments=None, done=None, failed=None, seconds=60,
             unanswered=None):
        def finished(bus, result):
            try:
                reply = bus.call_finish(result).unpack()
            except GLib.Error as error:
                message = Gio.DBusError.get_remote_error(error) or "timeout"
                Gio.DBusError.strip_remote_error(error)
                log(f"{interface}.{method}: {message}: {error.message}")
                if unanswered and message in ("timeout", "org.freedesktop.DBus.Error.NoReply"):
                    unanswered()
                elif failed:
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
            for signal in self.receiving.values():
                self.bus.signal_unsubscribe(signal)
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
                    # The parts of a long text arrive one by one, the last one perhaps just now.
                    self.watch_text(path)
                    self.read_text(path)
                return
            if path in self.receiving:
                self.bus.signal_unsubscribe(self.receiving.pop(path))
            if path not in self.saved:
                self.save_text(values)
                self.saved.add(path)
            # Only now, since a text that was not saved must stay on the modem.
            if self.courier.store.lasting:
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
                self.read_text(path)
        self.receiving[path] = self.bus.signal_subscribe(
            MM, PROPERTIES, "PropertiesChanged", path, None, Gio.DBusSignalFlags.NONE, changed)

    def send_text(self, number, body, finished):
        """`finished` gets the new status of the text, and what went wrong."""
        def failed(error):
            finished("failed", error)
        problem = self.problem(MESSAGING)
        if problem:
            failed(problem)
            return
        modem = self.path

        def created(path):
            def ended(*result):
                self.call(modem, MESSAGING, "Delete", GLib.Variant("(o)", (path,)))
                finished(*result)
            self.call(path, SMS, "Send", seconds=120, done=lambda: ended("sent"),
                      failed=lambda error: ended("failed", error), unanswered=lambda: ended("unknown"))
        self.call(modem, MESSAGING, "Create", GLib.Variant("(a{sv})", ({
            "number": GLib.Variant("s", number), "text": GLib.Variant("s", body)},)),
            created, failed)

    # Calls

    def tries_emergencies(self):
        return VOICE in self.properties.get("features", ())

    def dial(self, number):
        emergency = number in EMERGENCY and self.tries_emergencies()
        problem = self.problem(VOICE)
        if problem and not emergency:
            raise ValueError(problem)
        if self.dialing:
            raise ValueError("This call is just starting.")
        if self.calls:
            raise ValueError("End the current call first.")
        self.dialing, modem = True, self.path

        def failed(error):
            self.dialing = False
            self.courier.failed(error)

        def created(path):
            self.dialing = False
            self.add_call(path)
            self.call(path, CALL, "Start", failed=self.courier.failed)

        def create(*_):
            self.call(modem, VOICE, "CreateCall", GLib.Variant("(a{sv})", ({
                "number": GLib.Variant("s", number)},)), created, failed)
        if emergency and self.properties.get("PowerState", RADIO_ON) != RADIO_ON:
            self.courier.failed("Turning the cellular radio on for this call…")
            # ModemManager refuses this in some states, or is slow. The call is tried even so.
            self.call(modem, MODEM, "SetPowerState", GLib.Variant("(u)", (RADIO_ON,)), create, create,
                      seconds=self.RADIO_PATIENCE)
        else:
            create()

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


class Ear:
    """Keeps the phone's sensor service (os/oneplus12/sensors) watching for the ear: it darkens the screen,
    and keeps it from touches, while something is near it."""

    def __init__(self):
        self.link = None

    def follow(self, listening):
        if listening and not self.link:
            self.link = socket.socket(socket.AF_UNIX)
            self.link.settimeout(1)
            try:
                self.link.connect(SENSORS)
                self.link.sendall(b"ear\n")
            except OSError:  # Other phones have no such service.
                self.link.close()
                self.link = None
        elif not listening and self.link:
            self.link.close()
            self.link = None


class CallSound:
    """Has the phone's sound program (os/oneplus12/audio/call.c) carry the sound of calls. It does
    so for as long as this is connected, so the microphones never stay on without this service."""

    def __init__(self, courier):
        self.courier = courier
        self.needed = self.on = False
        self.link = self.watch = self.timer = None
        self.ear, self.held = Ear(), False
        self.forget()

    def forget(self):
        """Every call starts at the earpiece, with the microphones on."""
        self.state = self.wanted = {"muted": False, "speaker": False}
        self.asked, self.failures = None, 0

    def follow(self, calls):
        # Somebody who is being called holds the phone to the ear already.
        self.held = any(call["state"] in ("dialing", "ringing", "active") for call in calls)
        self.follow_ear()
        needed = any(call["state"] in ("dialing", "ringing", "active", "held") for call in calls)
        if needed != self.needed:
            self.needed = needed
            self.close()
            self.forget()
            if needed:
                self.open()

    def follow_ear(self):
        self.ear.follow(self.held and not self.wanted["speaker"])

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
        self.follow_ear()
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

    def __init__(self, pictures=None):
        super().__init__(convert_charrefs=True)
        self.parts, self.hidden, self.link = [], 0, None
        self.pictures = pictures  # a list that is to get the pictures whose places the text marks

    def handle_starttag(self, tag, attributes):
        if tag in self.HIDDEN:
            self.hidden += 1
        elif tag in self.BREAKS:
            self.parts.append("\n")
        elif tag == "a":
            self.link = (dict(attributes).get("href") or "", len(self.parts))
        elif tag == "img" and self.pictures is not None and not self.hidden:
            self.picture(dict(attributes))

    def picture(self, attributes):
        source = (attributes.get("src") or "").strip()
        style = attributes.get("style") or ""
        sizes = []
        for side in ("width", "height"):
            size = re.match(r"\s*(\d{1,5})(?:px)?\s*$", attributes.get(side) or "") or \
                re.search(rf"(?:^|[;\s]){side}\s*:\s*(\d{{1,5}})px", style)
            sizes.append(int(size[1]) if size else None)
        if any(size is not None and size < SMALL_PICTURE for size in sizes):
            # Signs between words, or something that only tells the sender that the email was read.
            self.parts.append(" ".join((attributes.get("alt") or "").split()))
        elif source.lower().startswith(("cid:", "https:", "http:", "data:image/")) and len(self.pictures) < courier_pictures.MOST:
            self.parts.append("\n" + PICTURE_MARK.format(len(self.pictures)) + "\n")
            self.pictures.append({"source": source, "width": sizes[0]})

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
            # Under a picture it would only be long.
            if address.startswith(("http://", "https://")) and re.sub(r"\ufffc\d+\ufffc", "", text).strip() and address not in text:
                self.parts.append(f" <{address[:200]}>")

    def handle_data(self, data):
        if not self.hidden:
            self.parts.append(re.sub(r"\s+", " ", data))

    def text(self):
        lines = (line.strip() for line in "".join(self.parts).splitlines())
        return re.sub(r"\n{3,}", "\n\n", "\n".join(lines)).strip()


def whole(text):
    """Broken mail can hold halves of characters, which nothing can store or show."""
    try:
        data = text.encode("utf-8", "surrogateescape")  # Bytes that were never decoded become text.
    except UnicodeEncodeError:
        data = text.encode("utf-8", "replace")
    return data.decode("utf-8", "replace")


class Reading(email.policy.EmailPolicy):
    """Reads mail with malformed headers too. Python's parser fails at them in many ways."""

    def header_fetch_parse(self, name, value):
        value = re.sub(r"[\r\n]", "", whole(value[:MAX_HEADER])).strip()
        try:
            return super().header_fetch_parse(name, value)
        except Exception:
            return value


READING = Reading()
MESSAGE_ID = re.compile(r"<[!-;=?-~]{1,900}>")


def header(message, name):
    return " ".join(str(message[name] or "").split())


def address_in(message, name):
    """The name and address in a header, or two empty texts."""
    try:
        return email.utils.parseaddr(header(message, name))
    except Exception:  # For example hundreds of comments, one in the other.
        return "", ""


def message_ids(message, name):
    """The ids in a header, as they were written."""
    return MESSAGE_ID.findall(next((value for one, value in message.raw_items() if one.lower() == name), ""))


def file_name(part):
    try:
        return whole(part.get_filename() or "")
    except (LookupError, ValueError):  # Nobody knows its character set.
        return ""


def parts_of(part, depth=0, rich=False):
    """Which parts of a mail to show as text, and which to list as files. Text with a file name is both.

    `rich` prefers the form of a text that may have pictures in it."""
    kind = part.get_content_type()
    if kind.startswith("multipart/") and part.is_multipart() and depth < 20:
        found = [parts_of(one, depth + 1, rich) for one in part.get_payload()]
        files = [one for _, files in found for one in files]
        if kind != "multipart/alternative":
            return [one for texts, _ in found for one in texts], files
        # The same text in several forms, the richest one last. A form that Courier cannot show is no file.
        files = [one for one in files if one.get_content_maintype() != "text" or file_name(one) or
                 one.get_content_disposition() == "attachment" or one.get_content_subtype() == "calendar"]
        forms = [texts for texts, _ in found if texts]
        plain = [] if rich else [texts for texts in forms if texts[0].get_content_subtype() != "html"]
        return next((texts for texts in plain + forms[::-1] if any(map(part_text, texts))), []), files
    shown = part.get_content_disposition() != "attachment" and not part.is_multipart() and \
        kind.startswith(("text/plain", "text/html", "multipart/"))
    return [part] if shown else [], [] if shown and not file_name(part) else [part]


def part_text(part, pictures=None):
    data = part.get_payload(decode=True) or b""
    try:
        charset = part.get_content_charset("utf-8")
        # This one is for the names of servers. Python needs an hour for a large text in it.
        text = data.decode("utf-8" if "punycode" in charset else charset, "replace")
    except (LookupError, ValueError):  # Nobody knows this character set.
        text = data.decode("utf-8", "replace")
    if part.get_content_subtype() == "html":
        reader = PlainText(pictures)
        reader.feed(text)
        reader.close()
        text = reader.text()
    return whole(text).replace("\r\n", "\n").strip()


def mail_text(message, pictures=None):
    """The text of an email. With a list for its pictures, it has a mark wherever one belongs."""
    texts = parts_of(message, rich=pictures is not None)[0]
    text = "\n\n".join(filter(None, (part_text(part, pictures) for part in texts)))
    if len(text) > MAX_BODY:
        text = text[:MAX_BODY] + "\n\n[The rest of this email is not shown]"
    return text or "[This email has no text]"


def mail_pictures(message):
    """The text with marks, and what each mark stands for: what came with the email, or where to fetch it."""
    pictures, held, loose = [], {}, []
    text = mail_text(message, pictures)
    for part in message.walk():
        if part.get_content_maintype() == "image" and not part.is_multipart():
            one = {"data": part.get_payload(decode=True) or b"", "width": None}
            name = header(part, "Content-ID").strip("<> ")
            held[name] = one
            if part.get_content_disposition() != "attachment":
                loose.append(one)
    for one in pictures:
        kind, _, rest = one["source"].partition(":")
        if kind.lower() == "cid":
            known = held.get(unquote(rest))
            one["data"] = known["data"] if known else b""
            loose = [other for other in loose if other is not known]
        elif kind.lower() == "data":
            about, _, data = rest.partition(",")
            try:
                one["data"] = base64.b64decode(data + "==") if about.lower().endswith(";base64") else b""
            except ValueError:
                one["data"] = b""
    # Pictures between the texts that no text speaks of.
    for one in loose[:max(0, courier_pictures.MOST - len(pictures))]:
        text += "\n" + PICTURE_MARK.format(len(pictures))
        pictures.append(one)
    return text, pictures


def attachments(message):
    """Name and contents of every attached file, in an order that does not change."""
    found = []
    for part in parts_of(message)[1]:
        if part.is_multipart():  # Another email, whose headers must stay as they are.
            policy = part.policy.clone(refold_source="none", utf8=True)
            data = b"".join(one.as_bytes(policy=policy) for one in part.get_payload())
        else:
            data = part.get_payload(decode=True) or b""
        name = file_name(part) or f"attachment{mimetypes.guess_extension(part.get_content_type()) or ''}"
        found.append((name, data))
    return found


def read_header(raw, uid, seen):
    message = email.message_from_bytes(raw, policy=READING)
    name, address = address_in(message, "From")
    try:
        date = email.utils.parsedate_to_datetime(header(message, "Date"))
        # A date without a time zone, or with -0000, is in UTC.
        at = (date if date.tzinfo else date.replace(tzinfo=timezone.utc)).timestamp()
    except Exception:  # Python fails at malformed dates in many ways.
        at = time.time()
    # A date in the future would hold a mail at the top for ever.
    return {"uid": uid, "name": name or address or "Unknown sender", "address": address,
            "subject": header(message, "Subject") or "(no subject)", "at": min(at, time.time()), "seen": seen}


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

    @staticmethod
    def password_login(user, password):
        """For passwords that are not ASCII, which Python's own sign-in cannot send."""
        return f"\0{user}\0{password}".encode()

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
        elif secret.isascii():
            server.login(user, secret)
        else:
            server.authenticate("PLAIN", lambda _: self.password_login(user, secret))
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
            elif secret.isascii():
                server.login(user, secret)
            else:
                server.ehlo_or_helo_if_needed()
                code, answer = server.docmd("AUTH", "PLAIN " + base64.b64encode(
                    self.password_login(user, secret)).decode())
                if code != 235:
                    raise smtplib.SMTPAuthenticationError(code, answer)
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
        if isinstance(line, tuple):  # Servers may send unusual names apart from the line, unquoted.
            name = re.sub(rb'(["\\])', rb"\\\1", line[1])
            line = line[0].rpartition(b"{")[0] + b'"' + name + b'"'
        match = re.fullmatch(rb'\(([^)]*)\) (?:"[^"]*"|NIL) (.+)', line or b"")
        if match and use.lower() in match[1].lower().split():
            return match[2]
    return None


def in_pieces(send):
    """Python's time limit is for all of the data, too little for a large email on a slow connection.
    This way each piece of it may take as long."""
    def send_all(data):
        for start in range(0, len(data), PIECE_BYTES):
            send(data[start:start + PIECE_BYTES])
    return send_all


class Unconfirmed(Exception):
    """An email was sent as a whole, but the server did not say that it has taken it."""


def hand_in(server, message, sender, recipients):
    """Gives an email to the server. Returns who was refused."""
    # Phones often change networks. A connection that is dead now would be noticed only after the wait.
    server.sock.setsockopt(socket.SOL_SOCKET, socket.SO_KEEPALIVE, 1)
    for option, value in ((socket.TCP_KEEPIDLE, 30), (socket.TCP_KEEPINTVL, 10),
                          (socket.TCP_USER_TIMEOUT, 60_000)):
        server.sock.setsockopt(socket.IPPROTO_TCP, option, value)
    send, complete = in_pieces(server.send), False

    def follow(data):
        nonlocal complete
        if server.sock:
            server.sock.settimeout(NETWORK_SECONDS)
        send(data)
        if isinstance(data, bytes):  # This was the email. Commands are text.
            complete = True
            server.sock.settimeout(CONFIRM_SECONDS)
    server.send = follow
    try:
        return server.send_message(message, sender, recipients)
    except OSError as error:  # So are the errors of smtplib.
        if not complete or isinstance(error, smtplib.SMTPResponseException):
            raise
        log(f"unconfirmed: {type(error).__name__}: {error}")
        raise Unconfirmed("The mail server did not confirm this email. It may have arrived, "
                          "so ask before you send it again.") from error


class Ids(email.headerregistry.UnstructuredHeader):
    """The ids of other emails. Python would encode long ones, and nobody would know them any more."""

    def fold(self, *, policy):
        return f"{self.name}: {(policy.linesep + ' ').join(self.split())}{policy.linesep}"


HEADERS = email.headerregistry.HeaderRegistry()
HEADERS.map_to_type("in-reply-to", Ids)
HEADERS.map_to_type("references", Ids)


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
            return "The mail server refused the sign-in. Check the account in Settings."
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
        self.known = {}  # The headers in each account's inbox, and the numbering of their ids.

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

    @staticmethod
    def enter(server, mail=None, readonly=False):
        """Opens the inbox. Returns how many emails it holds, and the numbering of their ids."""
        count = checked(server.select("INBOX", readonly=readonly))[-1]
        validity = (server.response("UIDVALIDITY")[1][0] or b"0").decode()
        if mail and (mail.get("validity") or validity) != validity:
            # The server has numbered its emails anew, so this id belongs to another one now.
            raise ValueError("This email is no longer in the inbox.")
        return int(count or 0), validity

    @staticmethod
    def newest(server, count):
        """The ids of the newest emails, and whether they have been read."""
        found, step = {}, MAIL_LIMIT
        while count > 0 and len(found) < MAIL_LIMIT:
            # Some programs only mark emails as deleted, so it may be necessary to look further back.
            for line in checked(server.fetch(f"{max(1, count - step + 1)}:{count}", "(UID FLAGS)")):
                uid = re.search(rb"\bUID (\d+)", line) if isinstance(line, bytes) else None
                if uid and b"\\deleted" not in line.lower():
                    found[int(uid[1])] = b"\\seen" in line.lower()
            count, step = count - step, step * 2
        return dict(sorted(found.items())[-MAIL_LIMIT:])

    def inbox(self, account):
        server = account.imap()
        try:
            count, validity = self.enter(server, readonly=True)
            seen = self.newest(server, count)
            numbering, headers = self.known.get(account.id, (None, {}))
            headers = {uid: one for uid, one in headers.items() if uid in seen and numbering == validity}
            if len(headers) < len(seen):
                data = checked(server.uid(
                    "FETCH", ",".join(str(uid) for uid in seen if uid not in headers),
                    "(UID BODY.PEEK[HEADER.FIELDS (FROM SUBJECT DATE)])"))
                for index, item in enumerate(data):
                    if not isinstance(item, tuple):
                        continue
                    after = data[index + 1] if index + 1 < len(data) else b""
                    # Servers may put the UID behind the header.
                    about = item[0] + (after if isinstance(after, bytes) else b"")
                    uid = re.search(rb"\bUID (\d+)", about)
                    if uid:
                        headers[int(uid[1])] = read_header(item[1], int(uid[1]), False)
            self.known[account.id] = validity, headers
            return validity, [{**headers[uid], "seen": seen[uid]} for uid in seen if uid in headers], list(seen)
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
        return email.message_from_bytes(raw, policy=READING)

    def open(self, mail):
        server = self.account(mail["account"]).imap()
        try:
            self.enter(server, mail)
            message = self.fetch(server, mail)
            body = mail_text(message)
            files = [(name, len(data)) for name, data in attachments(message)]
            if len(files) > MAX_FILES:
                body += f"\n\n[{len(files) - MAX_FILES} more files are not listed]"
            answer = address_in(message, "Reply-To")[1] or address_in(message, "From")[1]
            identifier = message_ids(message, "message-id")[:1]
            thread = message_ids(message, "references") + identifier
            reply = {"to": answer or mail["address"], "id": "".join(identifier), "pictures": bool(mail_pictures(message)[1]),
                     "references": " ".join(thread[:1] + thread[1:][-20:])}
            GLib.idle_add(self.courier.mail_opened, mail["id"], body, json.dumps(reply), files[:MAX_FILES])
            checked(server.uid("STORE", str(mail["uid"]), "+FLAGS", r"(\Seen)"))
        finally:
            self.leave(server)

    def load_pictures(self, mail):
        server = self.account(mail["account"]).imap()
        try:
            self.enter(server, mail, readonly=True)
            text, pictures = mail_pictures(self.fetch(server, mail))
        finally:
            self.leave(server)
        found = courier_pictures.fetch([one["source"] for one in pictures if "data" not in one])
        for one in pictures:
            one.setdefault("data", found.get(one.get("source")))
        sizes, data = courier_pictures.points([one["data"] for one in pictures]) if pictures else ([], b"")
        for one, size in zip(pictures, sizes):
            if size:
                size["shown"] = one["width"] or size.pop("natural")
        missing = sum(size is None for size in sizes)
        GLib.idle_add(self.courier.pictures_loaded, mail["id"], text, sizes, missing, data)

    def save_file(self, mail, file):
        server = self.account(mail["account"]).imap()
        try:
            self.enter(server, mail, readonly=True)
            files = attachments(self.fetch(server, mail))
        finally:
            self.leave(server)
        # Older versions numbered the files in another way.
        places = [place for place, (name, data) in enumerate(files)
                  if (safe_name(name), len(data)) == (file["name"], file["size"])]
        if not places:
            raise ValueError("This attachment is no longer there.")
        path = save_new(downloads_folder(), *files[file["place"] if file["place"] in places else places[0]])
        GLib.idle_add(self.courier.file_saved, mail["id"], path)

    def delete(self, mail):
        server = self.account(mail["account"]).imap()
        try:
            trash = special_folder(server, rb"\Trash")
            if not trash:
                raise ValueError("This account has no Trash folder, so nothing was deleted.")
            self.enter(server, mail)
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
            policy=email.policy.SMTP.clone(cte_type="7bit", header_factory=HEADERS))
        recipients = [address for _, address in email.utils.getaddresses([request["to"]]) if address]
        if not recipients or not all(re.fullmatch(r"[^@\s]+@[^@\s]+", address) for address in recipients):
            raise ValueError("Enter an email address to send to.")
        message["From"] = email.utils.formataddr((account.name, account.address))
        message["To"] = ", ".join(recipients)
        message["Subject"] = " ".join(request["subject"].split())
        message["Date"] = email.utils.localtime()
        message["Message-ID"] = email.utils.make_msgid(domain=account.address.rpartition("@")[2])
        if original := MESSAGE_ID.findall(reply.get("id", "")):
            message["In-Reply-To"] = original[0]
            message["References"] = " ".join(MESSAGE_ID.findall(reply["references"]))
        message.set_content(request["body"])
        files = [Path(name) for name in request.get("files", [])]
        for path in files:
            if not path.is_file():
                raise ValueError(f"{path.name} is no longer there.")
        if sum(path.stat().st_size for path in files) > MAX_ATTACHED_BYTES:
            raise ValueError("The attachments are larger than 20 MB together.")
        for path in files:
            kind, encoding = mimetypes.guess_type(path.name)
            # A saved email of type message/rfc822 must not be encoded, so many could not read it.
            if not kind or encoding or kind.startswith("message/"):
                kind = "application/octet-stream"
            message.add_attachment(path.read_bytes(), *kind.split("/", 1), filename=path.name)
        server = account.smtp()
        try:
            refused = hand_in(server, message, account.address, recipients)
        except Unconfirmed as error:
            GLib.idle_add(self.courier.mail_unconfirmed, str(error))
            return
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
            server.send = in_pieces(server.send)
            checked(server.append(folder, r"(\Seen)", None, message.as_bytes()))
        finally:
            Mail.leave(server)


def card_texts(data):
    """The cards of a vCard file, which can hold any number of them."""
    cards, card = [], []
    for line in data.decode("utf-8-sig", errors="replace").split("\n"):
        words = line.rstrip().upper()
        if card or words == "BEGIN:VCARD":
            card.append(line)
        if card and words == "END:VCARD":
            cards.append("\n".join(card))
            card = []
    return cards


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
        self.accounts, self.names = None, {}
        self.mail_problem, self.pending = "", False
        self.ring = self.save_timer = None
        self.keyring_locked = False
        self.sound = CallSound(self)
        self.modem = self.mail = self.outbox = self.people = self.session = None
        try:
            self.modem = Modem(self, Gio.bus_get_sync(Gio.BusType.SYSTEM, None))
        except GLib.Error as error:
            log(f"no system bus: {error.message}")
        try:
            self.session = Gio.bus_get_sync(Gio.BusType.SESSION, None)
            # Others can be read while an email takes long to send.
            self.mail, self.outbox = (Mail(self, self.session) for _ in range(2))
            self.people = AddressBook(self)
            for worker in (self.mail, self.outbox, self.people):
                worker.start()
            self.session.signal_subscribe(GOA, None, None, None, None, Gio.DBusSignalFlags.NONE,
                                          lambda *_: self.accounts_changed())
        except GLib.Error as error:
            log(f"no session bus: {error.message}")
        self.accounts_timer = None
        self.store = Store(data_folder(), self.storage_trouble)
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

    def storage_trouble(self, message):
        self.failed(message)
        if not self.save_timer:
            self.save_timer = GLib.timeout_add_seconds(STORAGE_SECONDS, self.save_all)

    def save_all(self):
        if not self.store.lasting and not self.store.save_all():
            return True
        self.save_timer = None
        if self.modem:
            self.modem.list_texts()  # Those that it had to keep until now can go.
        return False

    def send_state(self):
        def listed(read):
            try:
                return read()
            except sqlite3.Error as error:  # A call must be shown even so.
                log(f"a list cannot be read: {error}")
                return []
        self.pending = False
        modem = self.modem
        call = modem.shown_call() if modem else None
        self.emit({
            "event": "state",
            "call_problem": modem.problem(VOICE) if modem else "Calls are unavailable in this session.",
            "tries_emergencies": bool(modem and modem.tries_emergencies()),
            "text_problem": modem.problem(MESSAGING) if modem else "Texts are unavailable in this session.",
            "mail_problem": self.mail_problem,
            "keyring_locked": self.keyring_locked,
            "accounts": self.accounts,
            "call": call and {
                "path": call["path"], "number": call["number"], "name": self.name(call["number"]),
                "state": call["state"], "answered": call["answered"], **self.sound.state},
            "calls": [{**row, "name": self.name(row["number"]), "when": when(row["at"])}
                      for row in listed(self.store.calls)],
            "threads": [{**row, "name": self.name(row["number"]), "when": when(row["at"])}
                        for row in listed(self.store.threads)],
            "mails": [{**row, "when": when(row["at"])} for row in listed(self.store.mails)],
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
            ask_screen("rest")
        if missed:
            self.notify("Missed call", self.name(call["number"]) or call["number"] or "Unknown number")
        self.calls_changed()

    def ring_if_needed(self):
        calls = self.modem.calls.values()
        # Someone who is already talking hears the waiting call on screen only.
        ringing = any(call["state"] == "incoming" for call in calls) and \
            not any(call["state"] == "active" for call in calls)
        if ringing and self.ring is None:
            ask_screen("wake")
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

    def file_saved(self, identifier, path):
        try:
            kind = app_open.request_for(str(path))["kind"]
        except ValueError:
            kind = ""
        self.emit({"event": "file", "mail": identifier, "path": str(path), "name": path.name, "kind": kind})

    def mail_opened(self, identifier, body, reply, files):
        self.store.keep_mail(identifier, body, reply, [(safe_name(name), size) for name, size in files])
        self.show_mail(identifier)
        self.changed()

    def open_mail(self, identifier):
        """Ends in a `mail` or a `mail_unopened`, whatever happens, because the shell waits for one."""
        failed = functools.partial(self.mail_unopened, identifier)
        try:
            mail = self.stored_mail(identifier)
            if mail["body"] is None:
                self.need_mail().do(self.mail.open, mail, failed=failed)
            else:
                self.show_mail(identifier)
        except ValueError as error:
            failed(str(error))
        except Exception as error:
            log(f"open_mail: {type(error).__name__}: {error}")
            failed("Something went wrong in Courier.")

    def mail_unopened(self, identifier, message):
        self.emit({"event": "mail_unopened", "id": identifier, "message": message})

    def show_mail(self, identifier):
        try:
            mail = self.stored_mail(identifier)
        except ValueError as error:  # It left the inbox while it was fetched.
            return self.mail_unopened(identifier, str(error))
        reply = json.loads(mail["reply"] or "{}")
        # Of an email that was opened with an earlier version, nobody knows.
        pictures = reply.get("pictures", True)
        always = bool(self.store.rows("SELECT 1 FROM picture_senders WHERE address = ?", mail["address"].lower()))
        loads = pictures and always and not self.keyring_locked and self.mail is not None
        if loads:
            self.load_pictures(mail)
        self.emit({"event": "mail", "id": mail["id"], "body": mail["body"],
                   "pictures": pictures, "always": always, "loading": loads,
                   "reply_to": reply.get("to", mail["address"]),
                   "files": [{"name": file["name"], "size": file["size"]}
                             for file in self.store.files(identifier)]})

    def load_pictures(self, mail):
        """Ends in one event `mail_pictures`, with the points of all the pictures after it."""
        self.need_mail().do(self.mail.load_pictures, mail, failed=lambda message: self.emit(
            {"event": "mail_pictures", "id": mail["id"], "problem": message, "bytes": 0}))

    def pictures_loaded(self, identifier, text, sizes, missing, data):
        self.emit({"event": "mail_pictures", "id": identifier, "body": text, "pictures": sizes, "missing": missing,
                   "bytes": len(data)})
        if data:
            self.output.buffer.write(data)
            self.output.flush()

    def mail_deleted(self, identifier):
        self.store.run("DELETE FROM mails WHERE id = ?", identifier)
        self.emit({"event": "mail_deleted", "id": identifier})
        self.changed()

    def send_mail(self, request):
        """Ends in one `mail_sent` or one `mail_failed`, whatever happens: the shell waits for it."""
        try:
            # The email that this answers may have left the inbox. Then its thread is lost, not the answer.
            original = self.store.mail(request["reply"]) if request.get("reply") else None
            reply = json.loads(original["reply"] or "{}") if original else {}
            self.need_mail()
            self.outbox.do(self.outbox.send, request, reply, failed=self.mail_failed)
        except ValueError as error:
            self.mail_failed(str(error))
        except Exception as error:
            log(f"send_mail: {type(error).__name__}: {error}")
            self.mail_failed("Something went wrong in Courier. Try again.")

    def mail_failed(self, message):
        self.emit({"event": "mail_failed", "message": message})

    def mail_unconfirmed(self, message):
        self.emit({"event": "mail_failed", "message": message, "unsure": True})

    def mail_sent(self, note):
        self.emit({"event": "mail_sent", "note": note})

    def people_found(self, people, problem):
        self.names = {number_key(phone["value"]): person["name"]
                      for person in people for phone in person["phones"]}
        self.emit({"event": "people", "people": people, "problem": problem})
        self.changed()

    def stored_mail(self, identifier):
        mail = self.store.mail(identifier)
        if not mail:
            raise ValueError("This email is no longer in the inbox.")
        return mail

    # Requests

    def handle(self, request):
        action = request["do"]
        if action == "refresh":
            self.refresh()
        elif action == "zone":
            os.environ["TZ"] = request["zone"]
            time.tzset()
            self.changed()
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
            mail = self.stored_mail(request["id"])
            files = self.store.files(mail["id"])
            if not 0 <= request["place"] < len(files):
                raise ValueError("This attachment is no longer there.")
            self.need_mail().do(self.mail.save_file, mail, files[request["place"]])
        elif action == "read_thread":
            self.store.run("UPDATE texts SET seen = 1 WHERE key = ?", number_key(request["number"]))
            self.send_thread(request["number"])
            self.changed()
        elif action == "notify":  # The shell knows whether anybody can see Courier.
            self.notify("Courier", request["body"])
        elif action == "see_calls":
            self.store.run("UPDATE calls SET seen = 1 WHERE NOT seen")
            self.changed()
        elif action == "open_mail":
            self.open_mail(request["id"])
        elif action == "load_pictures":
            self.load_pictures(self.stored_mail(request["id"]))
        elif action == "always_pictures":
            change = "INSERT OR IGNORE INTO picture_senders VALUES(?)" if request["on"] else "DELETE FROM picture_senders WHERE address = ?"
            self.store.run(change, self.stored_mail(request["id"])["address"].lower())
        elif action == "delete_mail":
            self.need_mail().do(self.mail.delete, self.stored_mail(request["id"]))
        elif action == "send_mail":
            self.send_mail(request)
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
        # Until now it was only where it had been typed.
        self.emit({"event": "text_taken", "key": number_key(number), "number": number,
                   "name": self.name(number), "body": body})
        self.hand_over(identifier, number, body)

    def retry_text(self, identifier):
        found = self.store.rows("""SELECT number, body FROM texts WHERE id = ?
                                   AND status IN ('failed', 'unknown')""", identifier)
        if found:  # Two quick taps must not send it twice.
            self.store.run("UPDATE texts SET status = 'sending', seen = 1, at = ? WHERE id = ?",
                           time.time(), identifier)
            self.hand_over(identifier, found[0]["number"], found[0]["body"])

    def hand_over(self, identifier, number, body):
        def finished(status, error=""):
            self.store.run("UPDATE texts SET status = ?, seen = ? WHERE id = ?",
                           status, status == "sent", identifier)
            who = self.name(number) or number
            if status == "failed":
                self.failed(f"The text to {who} was not sent. {error}")
            elif status == "unknown":
                self.failed(f"The modem did not answer. The text to {who} may have been sent.")
            self.send_thread(number)
            self.changed()
        self.send_thread(number)
        self.changed()
        if self.modem:
            self.modem.send_text(number, body, finished)
        else:
            finished("failed", "Texts are unavailable in this session.")


class Links:
    """Takes tel:, sms: and mailto: links from other apps."""

    def __init__(self, courier):
        self.courier = courier
        self.path = app_open.runtime_socket("tabula-courier.sock")
        self.server = app_open.listen(self.path)
        GLib.io_add_watch(self.server.fileno(), GLib.PRIORITY_DEFAULT, GLib.IOCondition.IN, self.asked)

    def asked(self, *_):
        app_open.answer(self.server, self.open)
        return True

    def open(self, request):
        uri = request.get("uri")
        request = app_open.request_for(uri if isinstance(uri, str) else "")
        if app_open.SHELL_APPS.get(request["kind"]) != "courier":
            raise ValueError("Courier does not open this kind of link.")
        self.courier.emit(compose_from_uri(request["kind"], request["uri"]))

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
