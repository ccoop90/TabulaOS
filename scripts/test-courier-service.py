#!/usr/bin/env python3
import base64
import importlib.util
import io
import json
import os
from pathlib import Path
import resource
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest.mock import DEFAULT, Mock, patch
import zlib

import gi
gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib

SERVICE = Path(__file__).with_name("courier-service.py")
spec = importlib.util.spec_from_file_location("courier", SERVICE)
courier = importlib.util.module_from_spec(spec)
spec.loader.exec_module(courier)

try:
    gi.require_version("EBook", "1.2")
    HAS_ADDRESS_BOOK = any(Path("/usr/share/dbus-1/services").glob("org.gnome.evolution.dataserver.Sources*"))
except ValueError:
    HAS_ADDRESS_BOOK = False

MM = courier.MM
MODEM_PATH = "/org/freedesktop/ModemManager1/Modem/0"
NODE = """<node>
<interface name="org.freedesktop.DBus.ObjectManager">
  <method name="GetManagedObjects"><arg type="a{oa{sa{sv}}}" direction="out"/></method></interface>
<interface name="org.freedesktop.ModemManager1.Modem"><property name="State" type="i" access="read"/>
  <method name="SetPowerState"><arg type="u" direction="in"/></method></interface>
<interface name="org.freedesktop.ModemManager1.Modem.Messaging">
  <method name="List"><arg type="ao" direction="out"/></method>
  <method name="Create"><arg type="a{sv}" direction="in"/><arg type="o" direction="out"/></method>
  <method name="Delete"><arg type="o" direction="in"/></method></interface>
<interface name="org.freedesktop.ModemManager1.Modem.Voice">
  <method name="ListCalls"><arg type="ao" direction="out"/></method>
  <method name="CreateCall"><arg type="a{sv}" direction="in"/><arg type="o" direction="out"/></method>
  <method name="DeleteCall"><arg type="o" direction="in"/></method></interface>
<interface name="org.freedesktop.DBus.Properties">
  <method name="GetAll"><arg type="s" direction="in"/><arg type="a{sv}" direction="out"/></method></interface>
<interface name="org.freedesktop.ModemManager1.Sms"><method name="Send"/></interface>
<interface name="org.freedesktop.ModemManager1.Call">
  <method name="Start"/><method name="Accept"/><method name="Hangup"/>
  <method name="SendDtmf"><arg type="s" direction="in"/></method></interface>
</node>"""


class FakeModem:
    """Enough of ModemManager for one modem."""

    def __init__(self, bus, state=8):
        self.bus, self.state = bus, state
        self.objects, self.log, self.count = {}, [], 0
        self.fail_send = self.end_at_send = False
        self.complete_when_read = None
        self.refuse_delete = 0  # How often it refuses for each text.
        self.node = Gio.DBusNodeInfo.new_for_xml(NODE)
        self.register("/org/freedesktop/ModemManager1", "org.freedesktop.DBus.ObjectManager")
        self.register(MODEM_PATH, courier.MODEM, courier.MESSAGING, courier.VOICE)
        self.refuse_power = self.refuse_calls = False
        Gio.bus_own_name_on_connection(bus, MM, Gio.BusNameOwnerFlags.NONE, None, None)

    def register(self, path, *interfaces):
        for name in interfaces:
            self.bus.register_object(path, self.node.lookup_interface(name), self.called, None, None)

    def add(self, kind, interface, properties):
        self.count += 1
        path = f"/org/freedesktop/ModemManager1/{kind}/{self.count}"
        self.objects[path] = properties
        self.register(path, "org.freedesktop.DBus.Properties", interface)
        return path

    def signal(self, path, interface, member, arguments):
        self.bus.emit_signal(None, path, interface, member, arguments)

    def set_state(self, state, **others):
        self.state = state
        self.signal(MODEM_PATH, courier.PROPERTIES, "PropertiesChanged", GLib.Variant(
            "(sa{sv}as)", (courier.MODEM, {"State": GLib.Variant("i", state), **others}, [])))

    def set_call(self, path, state):
        old = self.objects[path]["State"].unpack()
        self.objects[path]["State"] = GLib.Variant("i", state)
        self.signal(path, courier.CALL, "StateChanged", GLib.Variant("(iiu)", (old, state, 0)))

    def incoming_call(self, number):
        path = self.add("Call", courier.CALL, {
            "Number": GLib.Variant("s", number), "Direction": GLib.Variant("i", 1),
            "State": GLib.Variant("i", 3)})
        self.signal(MODEM_PATH, courier.VOICE, "CallAdded", GLib.Variant("(o)", (path,)))
        return path

    def incoming_text(self, number, text, state=3, data=b"", at="2026-12-20T10:00:00+00"):
        path = self.add("SMS", courier.SMS, {
            "Number": GLib.Variant("s", number), "Text": GLib.Variant("s", text),
            "Data": GLib.Variant("ay", data), "State": GLib.Variant("u", state),
            "Timestamp": GLib.Variant("s", at)})
        self.signal(MODEM_PATH, courier.MESSAGING, "Added", GLib.Variant("(ob)", (path, True)))
        return path

    def called(self, _bus, _sender, path, _interface, method, arguments, invocation):
        values = arguments.unpack()
        if method != "GetAll":
            self.log.append((method, *values))
        if method == "GetManagedObjects":
            invocation.return_value(GLib.Variant("(a{oa{sa{sv}}})", ({MODEM_PATH: {
                courier.MODEM: {"State": GLib.Variant("i", self.state)},
                courier.MESSAGING: {}, courier.VOICE: {}}},)))
        elif method in ("List", "Delete") and self.state < 6:
            invocation.return_dbus_error(MM + ".Error.Core.WrongState", "modem in enabling state")
        elif method in ("List", "ListCalls"):
            kind = "/SMS/" if method == "List" else "/Call/"
            invocation.return_value(GLib.Variant("(ao)", ([one for one in self.objects if kind in one],)))
        elif method == "Delete" and self.log.count((method, *values)) <= self.refuse_delete:
            invocation.return_dbus_error(MM + ".Error.Core.Failed", "Couldn't delete 1 parts from this SMS")
        elif method in ("Delete", "DeleteCall"):
            self.objects.pop(values[0], None)
            invocation.return_value(None)
        elif method == "GetAll":
            invocation.return_value(GLib.Variant("(a{sv})", (self.objects[path],)))
            if self.complete_when_read:
                # The rest of a long text comes just after its state was looked at.
                self.objects[path].update(State=GLib.Variant("u", 3), Text=self.complete_when_read)
                self.complete_when_read = None
                self.signal(path, courier.PROPERTIES, "PropertiesChanged", GLib.Variant(
                    "(sa{sv}as)", (courier.SMS, {"State": GLib.Variant("u", 3)}, [])))
        elif method == "Create":
            invocation.return_value(GLib.Variant("(o)", (self.add("SMS", courier.SMS, {}),)))
        elif method == "SetPowerState" and self.refuse_power is None:
            pass  # It never answers.
        elif method == "SetPowerState" and self.refuse_power:
            invocation.return_dbus_error(MM + ".Error.Core.WrongState", "modem in locked state")
        elif method == "SetPowerState":
            GLib.timeout_add(100, lambda: self.log.append(("Powered",)) or invocation.return_value(None))
        elif method == "CreateCall" and self.refuse_calls:
            invocation.return_dbus_error(MM + ".Error.Core.Unauthorized", "only emergency calls allowed")
        elif method == "CreateCall":
            invocation.return_value(GLib.Variant("(o)", (self.add("Call", courier.CALL, {
                "Number": GLib.Variant("s", values[0]["number"]), "Direction": GLib.Variant("i", 2),
                "State": GLib.Variant("i", 0)}),)))
        elif method == "Send" and self.fail_send:
            invocation.return_dbus_error(MM + ".Error.Message.NetworkTimeout", "Network timeout")
        elif method == "Send" and self.end_at_send:
            GLib.timeout_add(50, lambda: self.bus.close_sync(None) and False)
        else:
            invocation.return_value(None)
            following = {"Start": 1, "Accept": 4, "Hangup": 7}.get(method)
            if following is not None:
                self.set_call(path, following)


class FakeSound(threading.Thread):
    """Stands in for the phone's sound program (os/oneplus12/audio/call.c)."""

    def __init__(self, folder):
        super().__init__(daemon=True)
        self.heard, self.refuse, self.slow = [], set(), 0
        self.path = Path(folder, "call")
        self.path.unlink(missing_ok=True)
        self.listener = socket.socket(socket.AF_UNIX, socket.SOCK_SEQPACKET)
        self.listener.bind(str(self.path))
        self.listener.listen()
        self.start()

    def run(self):
        while True:
            try:
                self.link, _ = self.listener.accept()
            except OSError:
                return
            self.heard.append("on")
            with self.link:
                while text := self.link.recv(64).decode():
                    self.heard.append(text)
                    time.sleep(self.slow)
                    self.link.send(b"failed" if text in self.refuse else b"ok")
            self.heard.append("off")

    def stop(self):
        for one in (self.listener, self.link):
            one.shutdown(socket.SHUT_RDWR)
        self.join()
        self.listener.close()


def private_environment(folder):
    """Services started here must not find the accounts or contacts of whoever runs the tests."""
    kept = {name: os.environ[name] for name in ("PATH", "LANG", "TZ", "GI_TYPELIB_PATH") if name in os.environ}
    return {**kept, "HOME": folder, "XDG_RUNTIME_DIR": folder, "XDG_DATA_HOME": f"{folder}/data",
            "XDG_CONFIG_HOME": f"{folder}/config", "XDG_CACHE_HOME": f"{folder}/cache",
            "GSETTINGS_BACKEND": "memory", "GIO_USE_VFS": "local", "GVFS_DISABLE_FUSE": "1",
            "MOBILE_OS_DATA_DIR": folder, "TABULA_CALL_SOUND": f"{folder}/call"}


class Bus:
    def __init__(self, environment):
        self.process = subprocess.Popen(
            ["dbus-daemon", "--session", "--print-address", "--nofork"], env=environment,
            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        self.address = self.process.stdout.readline().strip()

    def connect(self):
        return Gio.DBusConnection.new_for_address_sync(
            self.address, Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT |
            Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION, None, None)

    def close(self):
        self.process.kill()
        self.process.wait()
        self.process.stdout.close()


@unittest.skipUnless(shutil.which("dbus-daemon"), "needs dbus-daemon")
class ModemTests(unittest.TestCase):
    def setUp(self):
        self.folder = Path(tempfile.mkdtemp())
        # The services of the bus may still be writing when it is removed.
        self.addCleanup(shutil.rmtree, self.folder, ignore_errors=True)
        self.environment = private_environment(str(self.folder))
        self.system, self.session = Bus(self.environment), Bus(self.environment)
        connection = self.system.connect()
        connection.set_exit_on_close(False)
        self.modem = FakeModem(connection)
        self.start()

    def start(self, *command):
        environment = {
            **self.environment, "DBUS_SYSTEM_BUS_ADDRESS": self.system.address,
            "DBUS_SESSION_BUS_ADDRESS": self.session.address}
        self.process = subprocess.Popen([sys.executable, *command, str(SERVICE)], stdin=subprocess.PIPE,
                                        stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                        text=True, env=environment)
        self.events, self.seen = [], []
        self.reader = threading.Thread(target=self.read, args=(self.process,), daemon=True)
        self.reader.start()
        return self.wait(lambda e: e["event"] == "state" and not e["call_problem"])

    def read(self, process):
        for line in process.stdout:
            self.events.append(json.loads(line))
            self.seen.append(self.events[-1])

    def stop(self):
        self.process.stdin.close()
        self.process.wait(10)
        self.reader.join(10)
        self.process.stdout.close()

    def tearDown(self):
        self.stop()
        self.system.close()
        self.session.close()

    def ask(self, **request):
        self.process.stdin.write(json.dumps(request) + "\n")
        self.process.stdin.flush()

    def wait(self, wanted, what="event"):
        """Waits for an event, and forgets it and those before it."""
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            GLib.MainContext.default().iteration(False)
            for index, event in enumerate(list(self.events)):
                if wanted(event):
                    del self.events[:index + 1]
                    return event
            time.sleep(0.005)
        self.fail(f"no such {what}; last: {self.events[-3:]}")

    def settle(self):
        for _ in range(60):
            GLib.MainContext.default().iteration(False)
            time.sleep(0.005)

    def test_missed_answered_and_declined_calls_are_told_apart(self):
        path = self.modem.incoming_call("+15550100100")
        state = self.wait(lambda e: (e.get("call") or {}).get("state") == "incoming")
        self.assertEqual(state["call"]["number"], "+15550100100")
        self.modem.set_call(path, 7)
        ended = self.wait(lambda e: e["event"] == "state" and e["calls"] and not e["call"])
        self.assertEqual((ended["calls"][0]["answered"], ended["calls"][0]["seen"]), (0, 0))

        path = self.modem.incoming_call("+15550100101")
        self.wait(lambda e: (e.get("call") or {}).get("state") == "incoming")
        self.ask(do="answer", path=path)
        active = self.wait(lambda e: (e.get("call") or {}).get("state") == "active")
        self.assertIsNotNone(active["call"]["answered"])
        self.ask(do="tone", path=path, tone="5")
        self.ask(do="hang_up", path=path)
        ended = self.wait(lambda e: e["event"] == "state" and len(e["calls"]) == 2)
        self.assertEqual((ended["calls"][0]["answered"], ended["calls"][0]["seen"]), (1, 1))
        self.assertIn(("SendDtmf", "5"), self.modem.log)

        path = self.modem.incoming_call("+15550100102")
        self.wait(lambda e: (e.get("call") or {}).get("state") == "incoming")
        self.ask(do="hang_up", path=path)
        ended = self.wait(lambda e: e["event"] == "state" and len(e["calls"]) == 3)
        self.assertEqual((ended["calls"][0]["answered"], ended["calls"][0]["seen"]), (0, 1))
        self.settle()
        self.assertEqual(sum(entry[0] == "DeleteCall" for entry in self.modem.log), 3)

    def test_dialing_starts_one_call(self):
        self.ask(do="dial", number="+1 (555) 010-0100")
        state = self.wait(lambda e: (e.get("call") or {}).get("number"))
        self.assertEqual(state["call"]["number"], "+15550100100")
        self.ask(do="dial", number="911")
        self.wait(lambda e: e["event"] == "problem" and "current call" in e["message"])
        self.assertEqual(sum(entry[0] == "Start" for entry in self.modem.log), 1)

    def call_is(self, **wanted):
        def matches(event):
            call = event.get("call") or {}
            return all(call.get(name) == value for name, value in wanted.items())
        return self.wait(matches, f"call with {wanted}")

    def dial(self):
        self.ask(do="dial", number="5550100100")
        return self.call_is(state="dialing", number="5550100100")["call"]["path"]

    def hears(self, sound, *wanted):
        """Waits for what the sound program is told next."""
        deadline = time.monotonic() + 10
        while len(sound.heard) < len(wanted) and time.monotonic() < deadline:
            GLib.MainContext.default().iteration(False)
            time.sleep(0.005)
        self.settle()
        self.assertEqual(sound.heard, list(wanted))
        sound.heard.clear()

    def test_a_call_has_sound_from_dialing_to_its_end(self):
        sound = FakeSound(self.folder)
        path = self.dial()
        self.hears(sound, "on", "earpiece")
        for state in (2, 4, 5, 4):  # Ringing, talking, on hold, talking.
            self.modem.set_call(path, state)
        self.call_is(state="active", muted=False, speaker=False)
        self.hears(sound)
        self.ask(do="mute", on=True)
        self.call_is(muted=True, speaker=False)
        self.ask(do="speaker", on=True)
        self.call_is(muted=True, speaker=True)
        self.ask(do="mute", on=False)
        self.call_is(muted=False, speaker=True)
        self.hears(sound, "earpiece muted", "speaker muted", "speaker")
        self.ask(do="hang_up", path=path)
        self.hears(sound, "off")

    def test_the_microphones_are_off_until_a_call_is_answered(self):
        sound = FakeSound(self.folder)
        path = self.modem.incoming_call("+15550100100")
        self.call_is(state="incoming")
        self.hears(sound)
        self.ask(do="answer", path=path)
        self.hears(sound, "on", "earpiece")
        self.ask(do="mute", on=True)
        self.call_is(muted=True)
        self.modem.set_call(path, 7)
        self.hears(sound, "earpiece muted", "off")
        # Nothing is left of it in the next call.
        path = self.modem.incoming_call("+15550100101")
        self.call_is(state="incoming", muted=False)
        self.ask(do="answer", path=path)
        self.call_is(state="active", muted=False)
        self.hears(sound, "on", "earpiece")

    def test_quick_taps_during_a_call_are_all_followed(self):
        sound = FakeSound(self.folder)
        sound.slow = 0.2
        self.dial()
        self.ask(do="speaker", on=True)
        self.ask(do="mute", on=True)
        self.call_is(muted=True, speaker=True)
        self.hears(sound, "on", "earpiece", "speaker muted")

    def test_a_failed_change_brings_back_what_worked(self):
        sound = FakeSound(self.folder)
        sound.refuse = {"speaker muted"}
        self.dial()
        self.ask(do="mute", on=True)
        self.call_is(muted=True)
        self.ask(do="speaker", on=True)
        self.wait(lambda e: e["event"] == "problem" and "could not be changed" in e["message"])
        self.call_is(muted=True, speaker=False)
        self.hears(sound, "on", "earpiece", "earpiece muted", "speaker muted", "earpiece muted")

    def test_sound_returns_when_the_sound_program_starts_again(self):
        sound = FakeSound(self.folder)
        self.dial()
        self.ask(do="mute", on=True)
        self.call_is(muted=True)
        sound.stop()
        sound = FakeSound(self.folder)
        self.hears(sound, "on", "earpiece muted")
        self.call_is(muted=True)
        self.assertNotIn("problem", [event["event"] for event in self.seen])

    def call_without_sound(self):
        path = self.dial()
        self.wait(lambda e: e["event"] == "problem" and e["message"] == "This call has no sound.")
        self.ask(do="speaker", on=True)
        self.wait(lambda e: e["event"] == "problem" and e["message"] == "This call has no sound.")
        self.ask(do="hang_up", path=path)
        self.wait(lambda e: e["event"] == "state" and not e["call"])

    def test_a_call_without_a_sound_program_says_so(self):
        self.call_without_sound()

    def test_a_call_whose_sound_cannot_start_says_so(self):
        sound = FakeSound(self.folder)
        sound.refuse = {"earpiece"}
        self.call_without_sound()
        self.hears(sound, *["on", "earpiece", "off"] * 3)

    def test_texts_are_saved_before_they_leave_the_modem_and_survive_a_restart(self):
        path = self.modem.incoming_text("+15550100100", "Hello")
        thread = self.wait(lambda e: e["event"] == "thread")
        self.assertEqual(thread["texts"][0]["body"], "Hello")
        self.settle()
        self.assertIn(("Delete", path), self.modem.log)
        self.ask(do="text", number="555-010-0100", body="Hi back")
        self.wait(lambda e: e["event"] == "thread" and e["texts"][-1]["status"] == "sent")
        self.stop()
        self.start()
        self.ask(do="read_thread", number="+15550100100")
        thread = self.wait(lambda e: e["event"] == "thread")
        self.assertEqual([text["body"] for text in thread["texts"]], ["Hello", "Hi back"])
        state = self.wait(lambda e: e["event"] == "state")
        self.assertEqual((len(state["threads"]), state["threads"][0]["unread"]), (1, 0))

    def test_texts_that_came_while_courier_was_not_running_are_picked_up(self):
        self.stop()
        paths = [self.modem.incoming_text("+15550100100", body) for body in ("First", "Second")]
        self.start()
        state = self.wait(lambda e: e["event"] == "state" and e["threads"] and e["threads"][0]["unread"] == 2)
        self.assertEqual(state["threads"][0]["body"], "Second")
        self.settle()
        self.assertEqual([entry for entry in self.modem.log if entry[0] == "Delete"],
                         [("Delete", path) for path in paths])
        self.assertEqual(self.modem.objects, {})

    def test_a_text_that_came_over_lte_is_deleted_at_the_second_try(self):
        self.modem.refuse_delete = 1
        path = self.modem.incoming_text("+15550100100", "Hello")
        self.wait(lambda e: e["event"] == "thread")
        self.settle()
        self.assertEqual(self.modem.log.count(("Delete", path)), 2)
        self.assertEqual(self.modem.objects, {})

    def test_a_text_that_came_while_the_modem_was_starting_is_deleted_later(self):
        self.modem.set_state(5)
        self.wait(lambda e: e["event"] == "state" and "starting" in e["text_problem"])
        path = self.modem.incoming_text("+15550100100", "Hello")
        self.wait(lambda e: e["event"] == "thread")
        self.settle()
        self.assertIn(path, self.modem.objects)
        self.modem.set_state(8)
        self.wait(lambda e: e["event"] == "state" and not e["text_problem"])
        self.settle()
        self.assertEqual(self.modem.objects, {})
        self.ask(do="read_thread", number="+15550100100")
        thread = self.wait(lambda e: e["event"] == "thread")
        self.assertEqual([text["body"] for text in thread["texts"]], ["Hello"])

    def test_a_text_without_a_time_is_saved_once(self):
        self.modem.refuse_delete = 99
        self.modem.incoming_text("+15550100100", "Hello", at="")
        self.wait(lambda e: e["event"] == "thread")
        # Courier lists the texts again when the modem comes back on.
        for state in (5, 8):
            self.modem.set_state(state)
            self.settle()
        self.assertEqual(sum(entry[0] == "List" for entry in self.modem.log), 2)
        self.ask(do="read_thread", number="+15550100100")
        thread = self.wait(lambda e: e["event"] == "thread")
        self.assertEqual([text["body"] for text in thread["texts"]], ["Hello"])

    def test_texts_the_modem_keeps_are_not_saved_again(self):
        self.modem.refuse_delete = 99
        self.modem.incoming_text("+15550100100", "Same words")
        self.wait(lambda e: e["event"] == "thread")
        self.ask(do="read_thread", number="+15550100100")
        self.wait(lambda e: e["event"] == "state" and e["threads"] and not e["threads"][0]["unread"])
        self.stop()
        # This one came while Courier was not running, with the same words a second later.
        self.modem.incoming_text("+15550100100", "Same words", at="2026-12-20T10:00:01+00")
        self.start()
        self.wait(lambda e: e["event"] == "state" and e["threads"] and e["threads"][0]["unread"])
        self.settle()
        self.ask(do="read_thread", number="+15550100100")
        thread = self.wait(lambda e: e["event"] == "thread" and len(e["texts"]) != 1)
        self.assertEqual([text["body"] for text in thread["texts"]], ["Same words"] * 2)
        self.assertEqual(len(self.modem.objects), 2)

    def test_messages_for_the_phones_software_are_not_shown_but_picture_messages_are(self):
        # A network asks the phone to contact its device management, and nobody should see that.
        managing = self.modem.incoming_text("+15550100101", "", data=b"\x01\x06\x03\xc4\xaf\x87" + bytes(39))
        self.modem.incoming_text("+15550100100", "", data=b"\x02\x06\x07\xbe\xaf\x84\x8d\x01\x8c\x82")
        thread = self.wait(lambda e: e["event"] == "thread")
        self.assertEqual([text["body"] for text in thread["texts"]],
                         ["[A picture message, which Courier cannot show]"])
        self.settle()
        self.assertIn(("Delete", managing), self.modem.log)
        self.assertEqual(self.modem.objects, {})
        self.ask(do="read_thread", number="+15550100100")
        state = self.wait(lambda e: e["event"] == "state" and not e["threads"][0]["unread"])
        self.assertEqual([thread["number"] for thread in state["threads"]], ["+15550100100"])

    def test_long_text_is_read_once_it_is_complete(self):
        path = self.modem.incoming_text("+15550100100", "Part", state=2)
        self.settle()
        self.assertFalse(any(e["event"] == "thread" for e in self.events))
        self.modem.objects[path].update(State=GLib.Variant("u", 3), Text=GLib.Variant("s", "Part and rest"))
        self.modem.signal(path, courier.PROPERTIES, "PropertiesChanged", GLib.Variant(
            "(sa{sv}as)", (courier.SMS, {"State": GLib.Variant("u", 3)}, [])))
        thread = self.wait(lambda e: e["event"] == "thread")
        self.assertEqual([text["body"] for text in thread["texts"]], ["Part and rest"])

    def test_long_text_is_shown_if_its_last_part_comes_while_it_is_looked_at(self):
        self.modem.complete_when_read = GLib.Variant("s", "Part and rest")
        self.modem.incoming_text("+15550100100", "Part", state=2)
        thread = self.wait(lambda e: e["event"] == "thread")
        self.assertEqual([text["body"] for text in thread["texts"]], ["Part and rest"])
        self.settle()
        self.assertEqual(self.modem.objects, {})

    def test_text_that_the_modem_did_not_confirm_may_have_been_sent(self):
        self.modem.end_at_send = True
        self.ask(do="text", number="+15550100100", body="Hi")
        problem = self.wait(lambda e: e["event"] == "problem")
        self.assertIn("may have been sent", problem["message"])
        self.wait(lambda e: e["event"] == "thread" and e["texts"][0]["status"] == "unknown")
        self.wait(lambda e: e["event"] == "state" and e["threads"][0]["unsent"])

    def test_calls_and_texts_go_on_while_nothing_can_be_saved(self):
        def files_may_grow(size):
            resource.prlimit(self.process.pid, resource.RLIMIT_FSIZE, (size, resource.RLIM_INFINITY))
        self.stop()
        self.start("-c", "import importlib.util as i, sys; s = i.spec_from_file_location('c', sys.argv[1]); "
                         "c = i.module_from_spec(s); s.loader.exec_module(c); c.STORAGE_SECONDS = 1; c.main()")
        self.modem.incoming_text("+15550100100", "Before")
        self.wait(lambda e: e["event"] == "thread")
        self.settle()
        files_may_grow(0)
        path = self.modem.incoming_call("+15550100101")
        self.wait(lambda e: (e.get("call") or {}).get("state") == "incoming")
        self.modem.set_call(path, 7)
        self.wait(lambda e: e["event"] == "problem" and "storage" in e["message"])
        self.wait(lambda e: e["event"] == "state" and e["calls"] and not e["call"])
        text = self.modem.incoming_text("+15550100102", "Meanwhile", at="2026-12-20T10:05:00+00")
        self.wait(lambda e: e["event"] == "thread" and e["texts"][0]["body"] == "Meanwhile")
        self.ask(do="read_thread", number="+15550100102")
        self.wait(lambda e: e["event"] == "state" and e["threads"][0]["unread"] == 0)
        self.ask(do="text", number="+15550100103", body="Out")
        self.wait(lambda e: e["event"] == "thread" and e["texts"][0]["status"] == "sent")
        self.settle()
        self.assertIn(text, self.modem.objects)
        self.assertEqual(sum(e["event"] == "problem" for e in self.seen), 1)
        files_may_grow(resource.RLIM_INFINITY)
        deadline = time.monotonic() + 10
        while text in self.modem.objects and time.monotonic() < deadline:
            self.settle()
        self.assertNotIn(text, self.modem.objects)
        self.stop()
        state = self.start()
        self.assertEqual([one["body"] for one in state["threads"]], ["Out", "Meanwhile", "Before"])
        self.assertEqual([one["number"] for one in state["calls"]], ["+15550100101"])

    def test_calls_work_with_a_damaged_store(self):
        self.stop()
        (self.folder / "courier/courier.db").write_bytes(b"garbage" * 1000)
        self.start()
        told = [e["message"] for e in self.seen if e["event"] == "problem"]
        self.assertEqual((len(told), "damaged" in told[0]), (1, True))
        self.modem.incoming_call("+15550100100")
        self.wait(lambda e: (e.get("call") or {}).get("state") == "incoming")

    def test_text_that_fails_says_so_and_stays(self):
        self.modem.fail_send = True
        self.ask(do="text", number="+15550100100", body="Hi")
        problem = self.wait(lambda e: e["event"] == "problem" and "not sent" in e["message"])
        self.assertEqual(problem["message"], "The text to +15550100100 was not sent. Network timeout")
        self.wait(lambda e: e["event"] == "thread" and e["texts"][0]["status"] == "failed")
        # It is news until its conversation has been on screen.
        state = self.wait(lambda e: e["event"] == "state")
        self.assertEqual([(one["unsent"], one["unread"]) for one in state["threads"]], [(1, 0)])
        self.ask(do="read_thread", number="+15550100100")
        self.wait(lambda e: e["event"] == "state" and not e["threads"][0]["unsent"])

    def test_a_text_is_taken_once_it_is_saved(self):
        self.ask(do="text", number="+1 (555) 010-0100", body="Hi ")
        taken = self.wait(lambda e: e["event"] == "text_taken")
        self.assertEqual((taken["key"], taken["number"], taken["body"]), ("5550100100", "+15550100100", "Hi "))
        self.wait(lambda e: e["event"] == "thread" and e["texts"][0]["status"] == "sent")
        for number, body in (("Example Bank", "Hi"), ("+15550100100", " ")):
            self.ask(do="text", number=number, body=body)
            self.wait(lambda e: e["event"] == "problem")
        self.assertEqual(sum(e["event"] == "text_taken" for e in self.seen), 1)

    def test_a_text_that_was_on_its_way_at_the_end_is_news(self):
        self.stop()
        store = courier.Store(self.folder / "courier")
        store.add_text("+15550100100", "Hi", False, 1, "sending", True)
        store.db.close()
        thread, = self.start()["threads"]
        self.assertEqual((thread["status"], thread["unsent"], thread["unread"]), ("unknown", 1, 0))

    def test_failed_text_is_sent_once_when_retried_twice(self):
        self.modem.fail_send = True
        self.ask(do="text", number="+15550100100", body="Hi")
        thread = self.wait(lambda e: e["event"] == "thread" and e["texts"][0]["status"] == "failed")
        self.modem.fail_send = False
        for _ in range(2):
            self.ask(do="retry_text", id=thread["texts"][0]["id"])
        thread = self.wait(lambda e: e["event"] == "thread" and e["texts"][0]["status"] == "sent")
        self.assertEqual(len(thread["texts"]), 1)
        self.settle()
        self.assertEqual(sum(entry[0] == "Send" for entry in self.modem.log), 2)

    def test_conversations_are_found_and_deleted_whole(self):
        for number, body in (("+15550100100", "Trail at 9"), ("+15550100100", "Bring 50% more"),
                             ("+15550100101", "Trail closed")):
            self.modem.incoming_text(number, body)
            self.wait(lambda e: e["event"] == "thread")
        self.ask(do="search", words="trail")
        found = self.wait(lambda e: e["event"] == "found")
        self.assertEqual({t["body"] for t in found["threads"]}, {"Trail at 9", "Trail closed"})
        self.ask(do="search", words="0%")
        self.assertEqual(len(self.wait(lambda e: e["event"] == "found")["threads"]), 1)
        self.ask(do="delete_thread", number="5550100100")
        state = self.wait(lambda e: e["event"] == "state" and len(e["threads"]) == 1)
        self.assertEqual(state["threads"][0]["number"], "+15550100101")

    def test_a_call_asks_for_the_screen_and_gives_it_back_if_missed(self):
        wake, rest = (self.folder / name for name in ("tabula-wake-call", "tabula-rest-call"))
        path = self.modem.incoming_call("+15550100100")
        self.wait(lambda e: (e.get("call") or {}).get("state") == "incoming")
        self.assertTrue(wake.exists() and not rest.exists())
        self.modem.set_call(path, 7)
        self.wait(lambda e: e["event"] == "state" and e["calls"])
        self.assertTrue(rest.exists())

    def test_drafts_survive_a_restart(self):
        self.ask(do="keep_drafts", drafts={"texts": {"5550100100": "half a"}})
        self.stop()
        self.start()
        self.ask(do="see_calls")
        drafts = [e for e in self.seen if e["event"] == "drafts"]
        self.assertEqual(drafts[-1]["drafts"], {"texts": {"5550100100": "half a"}})

    def test_locked_sim_and_missing_modem_are_explained(self):
        self.modem.signal(MODEM_PATH, courier.PROPERTIES, "PropertiesChanged", GLib.Variant(
            "(sa{sv}as)", (courier.MODEM, {"State": GLib.Variant("i", 2)}, [])))
        self.wait(lambda e: e["event"] == "state" and "locked" in e["call_problem"])
        self.ask(do="dial", number="5550100100")
        self.wait(lambda e: e["event"] == "problem" and "locked" in e["message"])
        self.modem.bus.close_sync(None)
        state = self.wait(lambda e: e["event"] == "state" and "No cellular modem" in e["call_problem"])
        self.assertFalse(state["tries_emergencies"])

    def test_emergency_numbers_are_tried_without_a_working_sim(self):
        self.modem.signal(MODEM_PATH, courier.PROPERTIES, "PropertiesChanged", GLib.Variant(
            "(sa{sv}as)", (courier.MODEM, {"State": GLib.Variant("i", 2)}, [])))
        self.wait(lambda e: e["event"] == "state" and "locked" in e["call_problem"] and e["tries_emergencies"])
        self.ask(do="dial", number="112")
        self.wait(lambda e: (e.get("call") or {}).get("number") == "112")
        self.settle()
        self.assertEqual(sum(entry[0] == "Start" for entry in self.modem.log), 1)

    def test_an_emergency_number_switches_the_radio_on(self):
        # ModemManager does not allow it with a locked SIM card, or may be too slow.
        for refuse, answer in (False, ["Powered"]), (True, []), (None, []):
            with self.subTest(refuse=refuse):
                self.modem.refuse_power = refuse
                self.modem.set_state(3, PowerState=GLib.Variant("u", 2))
                self.wait(lambda e: e["event"] == "state" and "radio is off" in e["call_problem"])
                self.modem.log.clear()
                self.ask(do="dial", number="5550100100")
                self.wait(lambda e: e["event"] == "problem" and "radio is off" in e["message"])
                begun = time.monotonic()
                for _ in range(2):  # A second tap does not start another call.
                    self.ask(do="dial", number="911")
                self.wait(lambda e: e["event"] == "problem" and "Turning the cellular radio on" in e["message"])
                self.wait(lambda e: e["event"] == "problem" and "just starting" in e["message"])
                call = self.wait(lambda e: (e.get("call") or {}).get("number") == "911")["call"]
                self.assertLess(time.monotonic() - begun, 8)
                self.settle()
                self.assertEqual([entry[0] for entry in self.modem.log],
                                 ["SetPowerState", *answer, "CreateCall", "Start"])
                self.assertEqual(self.modem.log[0][1], 3)
                self.modem.set_call(call["path"], 7)
                self.wait(lambda e: e["event"] == "state" and not e["call"])

    def test_with_the_radio_on_an_emergency_number_is_called_at_once(self):
        self.modem.set_state(7, PowerState=GLib.Variant("u", 3))
        self.wait(lambda e: e["event"] == "state" and "Looking" in e["call_problem"])
        self.modem.log.clear()
        self.ask(do="dial", number="911")
        self.wait(lambda e: (e.get("call") or {}).get("number") == "911")
        self.settle()
        self.assertEqual([entry[0] for entry in self.modem.log], ["CreateCall", "Start"])

    def test_the_next_call_works_after_one_that_could_not_be_made(self):
        self.modem.refuse_calls = True
        self.ask(do="dial", number="5550100100")
        self.wait(lambda e: e["event"] == "problem" and "only emergency calls" in e["message"])
        self.modem.refuse_calls = False
        self.ask(do="dial", number="5550100100")
        self.wait(lambda e: (e.get("call") or {}).get("number") == "5550100100")

    def test_a_request_that_breaks_does_not_stop_the_service(self):
        self.ask(do="retry_text", id={"not": "a number"})
        self.wait(lambda e: e["event"] == "problem" and "went wrong" in e["message"])
        self.ask(do="search", words="x")
        self.wait(lambda e: e["event"] == "found")

    @unittest.skipUnless(HAS_ADDRESS_BOOK, "needs evolution-data-server and gir1.2-ebook-1.2")
    def test_contacts_are_added_changed_found_and_deleted(self):
        def people():
            return self.wait(lambda e: e["event"] == "people")["people"]

        def save(**changes):
            self.ask(**{"do": "save_person", "name": "", "phones": [], "emails": [], "note": "", **changes})
        self.assertEqual(people(), [])
        save(name=" ")
        self.wait(lambda e: e["event"] == "person_failed" and "Enter a name" in e["message"])
        save(name="Dana", phones=["dial me"])
        self.wait(lambda e: e["event"] == "person_failed" and "phone number" in e["message"])
        cards = self.folder / "people.vcf"
        # As Android 14 exports it.
        cards.write_text(
            "BEGIN:VCARD\r\nVERSION:2.1\r\n"
            "N;CHARSET=UTF-8;ENCODING=QUOTED-PRINTABLE:M=C3=BCller;J=C3=B6rg;;;\r\n"
            "FN;CHARSET=UTF-8;ENCODING=QUOTED-PRINTABLE:J=C3=B6rg M=C3=BCller\r\n"
            "TEL;CELL;PREF:+15550100100\r\nTEL;WORK:555-0101\r\nTEL;HOME:555-0102\r\n"
            "EMAIL;HOME:j@example.com\r\nNOTE:Met in May\r\nORG:Acme\r\nEND:VCARD\r\n"
            "BEGIN:VCARD\r\nVERSION:2.1\r\nN:;;;;\r\nTEL;CELL:555-0199\r\nEND:VCARD\r\n")
        self.ask(do="add_people", file=str(cards))
        found = people()
        self.assertEqual([one["name"] for one in found], ["555-0199", "J\u00f6rg M\u00fcller"])
        self.assertEqual(self.wait(lambda e: e["event"] == "people_added")["note"], "2 contacts added.")
        person = found[1]
        self.assertEqual([one["label"] for one in person["phones"]], ["Mobile", "Work", "Home"])
        self.assertEqual((person["note"], person["editable"]), ("Met in May", True))
        self.ask(do="add_people", file=str(cards))
        self.assertEqual(self.wait(lambda e: e["event"] == "people_added")["note"],
                         "0 contacts added. 2 were already there.")
        # The page shows two numbers; the third must survive.
        save(id=person["id"], name="Anna Berg", phones=["", "555-0111"], emails=["a@example.com", ""],
             note="Met in May")
        changed = next(one for one in people() if one["id"] == person["id"])
        self.assertEqual(changed["phones"], [{"value": "555-0111", "label": "Work"},
                                             {"value": "555-0102", "label": "Home"}])
        self.assertEqual((changed["name"], changed["note"]), ("Anna Berg", "Met in May"))
        self.assertEqual([one["value"] for one in changed["emails"]], ["a@example.com"])
        self.assertEqual(self.wait(lambda e: e["event"] == "person_saved")["id"], person["id"])
        self.modem.incoming_text("+15550100199", "Hello")
        self.ask(do="save_person", name="Lee", phones=["+1 555 010 0199"], emails=[], note="")
        self.wait(lambda e: e["event"] == "state" and e["threads"] and e["threads"][0]["name"] == "Lee")
        self.ask(do="delete_person", id=person["id"])
        self.wait(lambda e: e["event"] == "people" and len(e["people"]) == 2)
        self.wait(lambda e: e["event"] == "person_deleted")

    def test_links_fill_in_a_draft_and_nothing_is_sent(self):
        def link(request):
            with socket.socket(socket.AF_UNIX) as client:
                client.settimeout(5)
                client.connect(str(self.folder / "tabula-courier.sock"))
                client.sendall(json.dumps(request).encode() + b"\n")
                return json.loads(client.recv(4096))
        self.assertEqual(link({"uri": "sms:+15550100100?body=On%20my%20way"}), {"status": "accepted"})
        opened = self.wait(lambda e: e["event"] == "open")
        self.assertEqual((opened["to"], opened["body"]), ("+15550100100", "On my way"))
        self.assertIn("error", link({"uri": "https://example.com"}))
        self.assertIn("error", link([]))
        self.settle()
        self.assertFalse({"Create", "CreateCall"} & {entry[0] for entry in self.modem.log})


class FakeImap(threading.Thread):
    """One inbox, on a server that can neither move mail nor expunge a single one."""

    def __init__(self, mails, greeting=b"PREAUTH"):
        super().__init__(daemon=True)
        self.mails, self.trash = {uid: [raw, set()] for uid, raw in mails.items()}, []
        self.greeting, self.asked, self.sent = greeting, [], []
        self.server = socket.create_server(("127.0.0.1", 0))
        self.start()

    def run(self):
        while True:
            try:
                connection, _ = self.server.accept()
            except OSError:
                return
            with connection, connection.makefile("rwb") as stream:
                self.serve(stream)

    def serve(self, stream):
        def say(line):
            stream.write(line + b"\r\n")
            stream.flush()
        say(b"* " + self.greeting + b" ready")
        for line in stream:
            tag, command, *rest = line.split()
            self.asked.append(line.partition(b" ")[2].strip())
            by_uid = command == b"UID"
            if by_uid:
                command, *rest = rest
            if command == b"CAPABILITY":
                say(b"* CAPABILITY IMAP4rev1")
            elif command == b"AUTHENTICATE":
                say(b"+ ")
                self.asked.append(base64.b64decode(stream.readline()))
            elif command in (b"SELECT", b"EXAMINE"):
                say(b"* %d EXISTS" % len(self.mails))
                say(b"* OK [UIDVALIDITY 7] ok")
            elif command == b"LIST":
                say(b'* LIST (\\HasNoChildren \\Trash) "/" "Papierkorb 1"')
                say(b'* LIST (\\HasNoChildren \\Sent) "/" {9}\r\nMy "Sent"')
            elif command == b"SEARCH":
                shown = [uid for uid, (_, flags) in self.mails.items()
                         if rest[0] != b"UNDELETED" or b"\\Deleted" not in flags]
                say(b"* SEARCH " + b" ".join(b"%d" % uid for uid in shown))
            elif command == b"FETCH":
                wanted = [tuple(map(int, one.split(b":"))) for one in rest[0].split(b",")]
                for place, uid in enumerate(sorted(self.mails), 1):
                    number = uid if by_uid else place
                    if not any(one[0] <= number <= one[-1] for one in wanted):
                        continue
                    raw, flags = self.mails[uid]
                    about = b"* %d FETCH (UID %d FLAGS (%s)" % (place, uid, b" ".join(flags))
                    if b"SIZE" in line:
                        say(about + b" RFC822.SIZE %d)" % len(raw))
                    elif b"BODY" in line:
                        part = raw.split(b"\n\n")[0] + b"\n\n" if b"HEADER" in line else raw
                        say(about + b" BODY[] {%d}\r\n%s)" % (len(part), part))
                    else:
                        say(about + b")")
            elif command == b"APPEND":
                say(b"+ go")
                size = int(line.rpartition(b"{")[2].rstrip(b"}\r\n"))
                self.sent.append((line[line.index(b'"'):line.index(b" (")], stream.read(size + 2)[:size]))
            elif command == b"COPY":
                self.trash.append((int(rest[0]), b" ".join(rest[1:])))
            elif command == b"STORE":
                self.mails[int(rest[0])][1].add(rest[2].strip(b"()"))
            say(tag + b" OK done")
            if command == b"LOGOUT":
                return


class FakeSmtp(threading.Thread):
    """Takes one email, perhaps slowly, and gives its last answer late or not at all."""

    def __init__(self, answer=b"250 ok", late=0, rate=1e9):
        super().__init__(daemon=True)
        self.answer, self.late, self.rate = answer, late, rate
        self.mails, self.asked = [], []
        self.server = socket.create_server(("127.0.0.1", 0))
        self.server.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 8192)
        self.start()

    def run(self):
        connection, _ = self.server.accept()
        with connection, connection.makefile("rwb") as stream:
            def say(line):
                stream.write(line + b"\r\n")
                stream.flush()
            say(b"220 ready")
            for line in stream:
                self.asked.append(line.strip())
                command = line[:4].upper()
                if command == b"DATA":
                    say(b"354 go")
                    data = bytearray()
                    while not data.endswith(b"\r\n.\r\n"):
                        piece = stream.read1(65536)
                        if not piece:
                            return
                        data += piece
                        time.sleep(len(piece) / self.rate)
                    self.mails.append(bytes(data[:-3]))
                    time.sleep(self.late)
                    if not self.answer:
                        return
                    say(self.answer)
                else:
                    say({b"QUIT": b"221 bye", b"AUTH": b"235 in", b"EHLO": b"250-hi\r\n250 AUTH PLAIN"}.get(
                        command, b"250 ok"))


def png(width, height, color):
    def part(name, data):
        return struct.pack(">I", len(data)) + name + data + struct.pack(">I", zlib.crc32(name + data))
    return b"\x89PNG\r\n\x1a\n" + part(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)) + part(
        b"IDAT", zlib.compress((b"\0" + bytes(color) * width) * height)) + part(b"IEND", b"")


PICTURE = png(40, 30, (1, 2, 3))


class MailTests(unittest.TestCase):
    def setUp(self):
        self.server = FakeImap({
            4: b"From: Dana <dana@example.com>\nSubject: Hike\nMessage-ID: <1@x>\n"
               b"Date: Sun, 20 Dec 2026 10:00:00 +0000\n\nSee you there.\n",
            9: b"From: lee@example.com\nSubject: =?utf-8?q?Caf=C3=A9?=\n\nHello\n"})
        self.addCleanup(self.server.server.close)
        self.told = []

        class Listener:
            def __getattr__(_, name):
                return lambda *values: self.told.append((name, *values))
        port = self.server.server.getsockname()[1]
        self.mail = courier.Mail(Listener(), None)
        # Real accounts are only ever used with encryption; see the test of that below.
        self.account = type("Account", (), {
            "id": "a", "imap": lambda _: courier.imaplib.IMAP4("127.0.0.1", port, timeout=5),
            "address": "me@example.com", "name": "Me", "mail": {"ImapHost": "example.com"}, "smtp": self.smtp})()
        self.mail.account = lambda _: self.account
        self.mail.accounts = lambda: [self.account]

    def smtp(self):
        port = self.outgoing.server.getsockname()[1]
        server = courier.smtplib.SMTP("127.0.0.1", port, timeout=courier.NETWORK_SECONDS)
        server.sock.setsockopt(socket.SOL_SOCKET, socket.SO_SNDBUF, 8192)
        return server

    def send(self, server, reply=(), **request):
        """What the server got, and what the shell is told."""
        self.outgoing = server
        self.addCleanup(server.server.close)
        self.told.clear()
        self.mail.do(self.mail.send, {"account": "a", "to": "dana@example.com", "subject": "Hi", "body": "Hello",
                                      **request}, dict(reply), failed=self.mail.courier.mail_failed)
        self.work()
        return (server.mails or [b""])[0], self.told

    def work(self):
        """Does the jobs that wait, as the thread of the mail would."""
        jobs = self.mail.jobs

        class Done(BaseException):
            pass

        def get():
            if jobs.empty():
                raise Done
            return courier.queue.Queue.get(jobs)
        with patch.object(jobs, "get", get), patch.object(courier, "log"), self.assertRaises(Done):
            self.mail.run()
        while GLib.MainContext.default().iteration(False):
            pass

    def heard(self, name):
        while GLib.MainContext.default().iteration(False):
            pass
        return next(values for told, *values in self.told if told == name)

    def headers_asked(self):
        """Whose headers the server was asked for since the last time."""
        asked = [line.split()[2] for line in self.server.asked if b"HEADER" in line]
        self.server.asked.clear()
        return asked

    def test_inbox_is_read_opened_and_marked_as_seen(self):
        validity, headers, uids = self.mail.inbox(self.account)
        self.assertEqual((validity, uids), ("7", [4, 9]))
        self.assertEqual([(one["name"], one["subject"], one["seen"]) for one in headers],
                         [("Dana", "Hike", False), ("lee@example.com", "Caf\u00e9", False)])
        self.mail.open({"id": 1, "account": "a", "uid": 4, "address": "dana@example.com"})
        identifier, body, reply, files = self.heard("mail_opened")
        self.assertEqual((identifier, body, files), (1, "See you there.", []))
        self.assertEqual(json.loads(reply), {"to": "dana@example.com", "id": "<1@x>", "references": "<1@x>",
                                             "pictures": False})
        self.assertTrue(self.mail.inbox(self.account)[1][0]["seen"])

    def test_pictures_come_with_their_places_in_the_text(self):
        self.server.mails[4][0] = (
            b"Content-Type: multipart/related; boundary=b\n\n--b\nContent-Type: text/html\n\n"
            b"<p>One</p><img src='cid:lamp' width=300><p>Two</p><img src='https://example.com/gone.png'>"
            b"\n--b\nContent-Type: image/png\nContent-ID: <lamp>\nContent-Transfer-Encoding: base64\n\n"
            + base64.b64encode(PICTURE) + b"\n--b--\n")
        with patch.object(courier.courier_pictures, "fetch", return_value={}) as fetch:
            self.mail.load_pictures({"id": 1, "account": "a", "uid": 4})
        fetch.assert_called_once_with(["https://example.com/gone.png"])
        identifier, text, sizes, missing, data = self.heard("pictures_loaded")
        self.assertEqual((identifier, text, missing), (1, "One\n\n\ufffc0\ufffc\n\nTwo\n\n\ufffc1\ufffc", 1))
        self.assertEqual(sizes, [{"width": 40, "height": 30, "natural": 40, "shown": 300}, None])
        self.assertEqual(data, bytes((3, 2, 1, 255)) * 1200)

    def test_deleted_mail_goes_to_trash_and_does_not_come_back(self):
        self.mail.delete({"id": 1, "account": "a", "uid": 4})
        self.assertEqual(self.heard("mail_deleted"), [1])
        self.assertEqual(self.server.trash, [(4, b'"Papierkorb 1"')])
        self.assertEqual(self.mail.inbox(self.account)[2], [9])

    def test_only_the_newest_mails_are_asked_for_and_each_header_once(self):
        self.mail.inbox(self.account)
        self.assertEqual(self.headers_asked(), [b"4,9"])
        for uid in range(10, 500):
            self.server.mails[uid] = [b"From: list@example.com\nSubject: %d\n\n" % uid, set()]
        _, headers, uids = self.mail.inbox(self.account)
        self.assertEqual((uids, headers[-1]["subject"]), (list(range(450, 500)), "499"))
        self.assertLess(len(b" ".join(self.server.asked)), 500)
        self.headers_asked()
        # Another program marks the newest ones as deleted, and one older email as read.
        for uid in range(440, 500):
            self.server.mails[uid][1].add(b"\\Deleted")
        self.server.mails[439][1].add(b"\\Seen")
        _, headers, uids = self.mail.inbox(self.account)
        self.assertEqual(uids, list(range(390, 440)))
        self.assertEqual([one["uid"] for one in headers if one["seen"]], [439])
        self.headers_asked()
        self.server.mails[500] = [b"From: lee@example.com\nSubject: New\n\n", set()]
        self.assertEqual(self.mail.inbox(self.account)[1][-1]["subject"], "New")
        self.assertEqual(self.headers_asked(), [b"500"])
        self.server.mails.clear()
        self.assertEqual(self.mail.inbox(self.account), ("7", [], []))

    def test_a_mail_with_a_malformed_header_hides_no_other(self):
        for uid, line in enumerate((b"From: " + b"(" * 1500, b"From:\r\n .NET Weekly <news@example.com>",
                                    b"Date: " + b"(" * 1500), 10):
            self.server.mails[uid] = [line + b"\nSubject: s\n\n", set()]
        _, headers, _ = self.mail.inbox(self.account)
        self.assertEqual([one["uid"] for one in headers], [4, 9, 10, 11, 12])
        self.assertEqual(headers[3]["name"], ".NET Weekly")

    def test_a_mail_opens_whatever_its_id(self):
        for identifier, kept in ((b"<>", ""), (b"<<1@x>>", "<1@x>"), (b"<@x>", "<@x>"), (b"<1@[x>", "<1@[x>"),
                                 (b"1@x", ""), (b"\xff", ""), (b"<1@x> (added)", "<1@x>")):
            self.server.mails[9][0] = (
                b"From: lee@example.com\nReply-To: <a@[x>\nMessage-ID: " + identifier + b"\n\nHello")
            self.told.clear()
            self.mail.open({"id": 1, "account": "a", "uid": 9, "address": "x"})
            _, body, reply, _ = self.heard("mail_opened")
            self.assertEqual((body, json.loads(reply)), (
                "Hello", {"to": "lee@example.com", "id": kept, "references": kept, "pictures": False}), identifier)

    def test_of_many_attachments_the_first_are_listed(self):
        self.server.mails[9][0] = b"Content-Type: multipart/mixed; boundary=B\n\n--B\n\nHello\n" + \
            b"--B\nContent-Type: a/b\n\nx\n" * 150 + b"--B--\n"
        self.mail.open({"id": 1, "account": "a", "uid": 9, "address": "x"})
        _, body, _, files = self.heard("mail_opened")
        self.assertEqual((body, len(files)), ("Hello\n\n[50 more files are not listed]", 100))

    def test_a_file_is_saved_by_its_name_and_size(self):
        self.server.mails[9][0] = b"Content-Type: multipart/mixed; boundary=B\n\n" + b"".join(
            b"--B\nContent-Type: a/b; name=%s\n\n%s\n" % one for one in (
                (b"a.txt", b"1"), (b"b.txt", b"22"), (b"b.txt", b"33"))) + b"--B--\n"
        with tempfile.TemporaryDirectory() as folder, \
                patch.object(courier, "downloads_folder", return_value=Path(folder)):
            for place, name, size, data in ((0, "a.txt", 1, b"1"), (2, "b.txt", 2, b"33"), (0, "b.txt", 2, b"22")):
                self.told.clear()
                self.mail.save_file({"id": 1, "account": "a", "uid": 9},
                                    {"place": place, "name": name, "size": size})
                identifier, path = self.heard("file_saved")
                self.assertEqual((identifier, path.read_bytes()), (1, data))
            self.assertRaisesRegex(ValueError, "no longer there", self.mail.save_file,
                                   {"account": "a", "uid": 9}, {"place": 0, "name": "a.txt", "size": 9})

    def test_an_id_from_before_the_server_numbered_its_mails_anew_is_not_used(self):
        old = {"id": 1, "account": "a", "uid": 4, "address": "x", "validity": "6"}
        for job in (self.mail.open, self.mail.delete, lambda mail: self.mail.save_file(mail, {})):
            self.assertRaisesRegex(ValueError, "no longer in the inbox", job, old)
        self.assertEqual((self.told, self.server.trash, self.server.mails[4][1]), ([], [], set()))
        self.mail.delete({**old, "validity": "7"})
        self.assertEqual(len(self.server.trash), 1)

    def test_an_answer_keeps_its_thread_and_a_copy_in_sent(self):
        ids = [f"<{'A' * 60}{number}@AM9PR08MB6737.eurprd08.prod.outlook.example>" for number in range(30)]
        self.server.mails[9][0] = f"From: lee@example.com\nMessage-ID: {ids[-1]}\nReferences: {' '.join(ids[:-1])}" \
            "\n\nHello".encode()
        self.mail.open({"id": 1, "account": "a", "uid": 9, "address": "x"})
        reply = json.loads(self.heard("mail_opened")[2])
        sent, told = self.send(FakeSmtp(), reply, subject="Gr\u00fc\u00dfe " * 40)
        self.assertEqual(told, [("mail_sent", "")])
        head = sent.partition(b"\r\n\r\n")[0].decode()
        self.assertIn(f"\r\nIn-Reply-To: {ids[-1]}\r\n", head)
        self.assertIn(f"\r\nReferences: " + "\r\n ".join([ids[0], *ids[10:]]) + "\r\n", head)
        self.assertLess(max(len(line) for line in head.split("\r\n") if "outlook" not in line), 79)
        self.assertEqual(self.server.sent, [(b'"My \\"Sent\\""', sent)])

    def test_an_id_from_an_older_version_is_cleaned_before_it_is_sent(self):
        sent, _ = self.send(FakeSmtp(), {"id": "<1@x> (added)", "references": "<0@x>, <1@x> (added)"})
        self.assertIn(b"\r\nIn-Reply-To: <1@x>\r\nReferences: <0@x>\r\n <1@x>\r\n", sent)
        sent, _ = self.send(FakeSmtp(), {"id": "<>", "references": "<>"})
        self.assertNotIn(b"Reply", sent)

    def test_a_large_mail_may_take_longer_than_one_answer(self):
        with tempfile.NamedTemporaryFile(suffix=".bin") as file, patch.object(courier, "NETWORK_SECONDS", 0.5):
            file.write(os.urandom(900_000))
            file.flush()
            # The server takes 1.2 seconds for all of it, and then thinks about it.
            sent, told = self.send(FakeSmtp(rate=1e6, late=0.8), files=[file.name])
        self.assertEqual(told, [("mail_sent", "")])
        self.assertGreater(len(sent), 1_200_000)

    def test_a_mail_without_a_last_answer_may_have_been_sent(self):
        sent, told = self.send(FakeSmtp(answer=None))
        self.assertTrue(sent)
        self.assertEqual([name for name, *_ in told], ["mail_unconfirmed"])
        self.assertIn("may have arrived", told[0][1])
        self.assertEqual(self.server.sent, [])

    def test_a_mail_that_the_server_refuses_was_not_sent(self):
        _, told = self.send(FakeSmtp(answer=b"554 no"))
        self.assertEqual([name for name, *_ in told], ["mail_failed"])

    def test_attached_files_arrive_as_they_are(self):
        with tempfile.TemporaryDirectory() as folder:
            files = {Path(folder, name): b"Subject: Hi\r\n\r\n\xc3\xbc\xff\n"
                     for name in ("Gr\u00f6\u00dfe.eml", "plain.txt", "all.tar.gz", "none")}
            for path, data in files.items():
                path.write_bytes(data)
            sent, _ = self.send(FakeSmtp(), files=[str(path) for path in files])
        mail = courier.email.message_from_bytes(sent, policy=courier.READING)
        self.assertEqual(courier.attachments(mail), [(path.name, data) for path, data in files.items()])

    def test_attachments_are_looked_at_before_they_are_read(self):
        with tempfile.TemporaryDirectory() as folder:
            large, pipe = Path(folder, "large"), Path(folder, "pipe")
            with open(large, "wb") as file:
                file.truncate(3 << 30)
            os.mkfifo(pipe)
            for path, message in ((large, "larger than 20 MB"), (pipe, "no longer there"),
                                  (Path(folder, "gone.pdf"), "gone.pdf is no longer there")):
                with patch.object(Path, "read_bytes", side_effect=AssertionError):
                    _, told = self.send(FakeSmtp(), files=[str(path)])
                self.assertEqual([name for name, *_ in told], ["mail_failed"])
                self.assertIn(message, told[0][1])


class PlainTests(unittest.TestCase):
    def test_a_call_gets_five_tries_for_its_sound(self):
        user, tries = Mock(), 1
        sound = courier.CallSound(user)
        with patch.object(courier, "CALL_SOUND", "/nonexistent"), \
                patch.object(courier.GLib, "timeout_add", return_value=0) as later, \
                patch.object(courier, "log"):
            sound.follow([{"state": "dialing"}])
            while later.call_count == tries and tries < 20:
                sound.open()
                tries += 1
        self.assertEqual(tries, 5)
        user.failed.assert_called_once_with("This call has no sound.")

    def test_the_ear_is_watched_while_the_phone_is_held_to_it(self):
        with tempfile.TemporaryDirectory() as folder, socket.socket(socket.AF_UNIX) as service, \
                patch.object(courier, "SENSORS", f"{folder}/link"), patch.object(courier.CallSound, "open"):
            service.bind(f"{folder}/link")
            service.listen()
            service.settimeout(2)
            sound = courier.CallSound(Mock())
            for state, speaker, watched in (("ringing-in", False, False), ("dialing", False, True), ("active", False, True),
                                            ("active", True, False), ("active", False, True), ("held", False, False)):
                sound.wanted = {"muted": False, "speaker": speaker}
                before = sound.ear.link
                sound.follow([{"state": state}])
                sound.wanted = {"muted": False, "speaker": speaker}
                sound.follow_ear()
                self.assertEqual(bool(sound.ear.link), watched, (state, speaker))
                if watched and not before:
                    with service.accept()[0] as phone:
                        self.assertEqual(phone.recv(100), b"ear\n")
            sound.ear.follow(False)
        sound.ear.follow(True)  # Other phones have no such service.
        self.assertIsNone(sound.ear.link)

    def test_numbers_match_with_and_without_country_code(self):
        self.assertEqual(courier.number_key("+1 (555) 010-0100"), courier.number_key("5550100100"))
        self.assertEqual(courier.number_key("MyBank"), "MYBANK")
        self.assertNotEqual(courier.number_key("12345"), courier.number_key("22345"))

    def test_picture_messages_are_told_from_other_data(self):
        shown = "[A picture message, which Courier cannot show]"
        name = b"application/vnd.wap.mms-message\x00"
        for start in (b"\x07\xbe", b"\x81\x07\xbe", b"\x07\x03\xbe\x83\x99", b"\x40" + name,
                      b"\x40\x1f\x20" + name):
            self.assertEqual(courier.readable("", b"\x0a\x06" + start + b"\xaf\x84"), shown, start)
        for data in (b"\x01\x06\x03\xc4\xaf\x87\xbe", b"\x01\x07\x07\xbe", b"\x01\x06\x07\xae\xbe",
                     b"\x01\x06", b"\x01", b"\xbe" * 45, b"BEGIN:VCARD"):
            self.assertIsNone(courier.readable("", data), data)
        self.assertEqual(courier.readable("Hi", b"\x01"), "Hi")
        self.assertEqual(courier.readable("", b""), "[An empty text]")

    def test_dialable_rejects_what_is_not_a_number(self):
        self.assertEqual(courier.dialable("+44 20 7946 0000"), "+442079460000")
        for bad in ("", "abc", "12;34", "+", "1" * 41):
            self.assertRaises(ValueError, courier.dialable, bad)

    def test_another_time_zone_counts_at_once(self):
        shell = Mock()
        self.addCleanup(time.tzset)
        with patch.dict(os.environ):
            for zone, clock in (("Asia/Tokyo", "Jan 1, 2020 9:00 AM"), ("UTC", "Jan 1, 2020 12:00 AM")):
                courier.Courier.handle(shell, {"do": "zone", "zone": zone})
                self.assertEqual(courier.when(1577836800, exact=True), clock)
        self.assertEqual(shell.changed.call_count, 2)

    def test_times_are_as_exact_as_their_age(self):
        now = courier.datetime.now()
        noon = now.replace(hour=12, minute=5).timestamp()
        day = 24 * 3600
        self.assertEqual(courier.when(noon), "12:05 PM")
        self.assertRegex(courier.when(noon - 2 * day), "^[A-Z][a-z]{2}$")
        self.assertRegex(courier.when(noon - 2 * day, exact=True), "^[A-Z][a-z]{2} 1[123]:05 [AP]M$")
        self.assertRegex(courier.when(noon - 800 * day), r"^[A-Z][a-z]{2} \d+, \d{4}$")

    def test_mailto_fields(self):
        opened = courier.compose_from_uri(
            "email", "mailto:a%40example.com?to=b@example.com&subject=1%2B1&body=x+y")
        self.assertEqual(opened["to"], "a@example.com, b@example.com")
        self.assertEqual((opened["subject"], opened["body"]), ("1+1", "x+y"))

    def test_html_mail_is_text_and_shows_where_links_go(self):
        message = courier.email.message_from_bytes(
            b"Content-Type: text/html; charset=utf-8\n\n<head><title>x</title><style>p{}</style></head>"
            b"<p>Caf&eacute;  <b>one</b></p><img src='http://t.example/p.gif'><script>no()</script>"
            b"<a href='http://evil.example/'>my bank</a>", policy=courier.email.policy.default)
        self.assertEqual(courier.mail_text(message), "Caf\u00e9 one\nmy bank <http://evil.example/>")

    def test_pictures_are_known_before_any_is_fetched(self):
        def found(html, kind="text/html"):
            message = courier.email.message_from_string(f"Content-Type: {kind}\n\n{html}", policy=courier.READING)
            text, pictures = courier.mail_pictures(message)
            return text, [one.get("data", one.get("source")) for one in pictures]
        mark = courier.PICTURE_MARK.format
        self.assertEqual(found("<a href='https://shop.example/x'><img src='http://a.example/b.png'></a>Hello"),
                         (f"{mark(0)}\nHello", ["http://a.example/b.png"]))
        # What counts readers, and signs between words.
        self.assertEqual(found("Hi<img src='https://a.example/t' width=1 height='1'>"), ("Hi", []))
        self.assertEqual(found("Hi <img src='https://a.example/s.png' style='width:16px' alt=':-)'>"), ("Hi :-)", []))
        self.assertEqual(found("<img src='data:image/gif;base64,R0lG'>"), (mark(0), [b"GIF"]))
        self.assertEqual(found("<img src='file:///etc/passwd'><img src='cid:none'><img>"), (mark(0), [b""]))
        self.assertEqual(found("<img src='https://a.example/x.png'>", "text/plain")[1], [])
        both = ("\n--b\nContent-Type: text/plain\n\nPlain\n--b\nContent-Type: text/html\n\n"
                "<img src='https://a.example/x.png'>Rich\n--b--\n")
        self.assertEqual(found(both, "multipart/alternative; boundary=b"), (f"{mark(0)}\nRich", ["https://a.example/x.png"]))
        loose = "\n--b\nContent-Type: text/plain\n\nLook\n--b\nContent-Type: image/png\n\nPNG\n--b--\n"
        self.assertEqual(found(loose, "multipart/mixed; boundary=b"), (f"Look\n{mark(0)}", [b"PNG"]))

    def test_pictures_are_read_apart_and_bad_ones_do_no_harm(self):
        found, data = courier.courier_pictures.points([b"no picture", PICTURE, None, png(1, 1, (0, 0, 0)), png(3000, 10, (9, 9, 9))])
        self.assertEqual(found, [None, {"width": 40, "height": 30, "natural": 40}, None, False,
                                 {"width": 1080, "height": 3, "natural": 3000}])
        self.assertEqual(len(data), 4 * (1200 + 1080 * 3))

    def test_an_email_cannot_reach_into_the_network_at_home(self):
        pictures = courier.courier_pictures
        for address in ("https://127.0.0.1/a", "https://localhost/a", "https://192.168.1.1/a", "https://[::1]/a",
                        "https://10.0.0.1:8080/a", "ftp://example.com/a", "https://me:secret@example.com/a", "https:///a"):
            with patch.object(pictures.socket, "socket", side_effect=AssertionError(address)):
                self.assertEqual(pictures.fetch([address]), {}, address)
        self.assertEqual(pictures.secure("http://example.com/a b?c=\u00e9"), "https://example.com/a%20b?c=%C3%A9")

    def test_html_mail_without_an_end_of_head_is_still_shown(self):
        message = courier.email.message_from_bytes(
            b"Content-Type: text/html\n\n<html><head><title>x</title><body>Hello", policy=courier.email.policy.default)
        self.assertEqual(courier.mail_text(message), "Hello")

    def test_text_and_files_are_found_wherever_a_mail_has_them(self):
        def part(kind, *parts, about=""):
            head = f"Content-Type: {kind}{about}\n"
            if not kind.startswith("multipart"):
                return f"{head}\n{''.join(parts)}\n"
            mark = f"B{len(''.join(parts))}"
            inside = "".join(f"--{mark}\n{one}\n" for one in parts)
            return f"{head[:-1]}; boundary={mark}\n\n{inside}--{mark}--\n"
        plain, html = part("text/plain", "Hello"), part("text/html", "<p>Hello</p>")
        pdf = part("application/pdf", "%PDF", about="; name=a.pdf")
        photo = part("image/png", "PNG", about="\nContent-Disposition: inline")
        for title, mail, text, files in (
                ("a scanner sends only the file", pdf, "[This email has no text]", ["a.pdf"]),
                ("Apple Mail", part("multipart/alternative", plain, part("multipart/mixed", html, pdf, html)),
                 "Hello", ["a.pdf"]),
                ("signed", part("multipart/signed", part("multipart/mixed", plain, pdf),
                                part("application/pgp-signature", "x", about="; name=s.asc")),
                 "Hello", ["a.pdf", "s.asc"]),
                ("with the footer of a list", part("multipart/mixed", part("multipart/mixed", plain, pdf),
                                                   part("text/plain", "Footer")), "Hello\n\nFooter", ["a.pdf"]),
                ("an empty plain text", part("multipart/alternative", part("text/plain", " "), html), "Hello", []),
                ("pictures of a page", part("multipart/related", html, photo), "Hello", ["attachment.png"]),
                ("forms that cannot be shown", part("multipart/alternative", plain, part("text/x-amp-html", "x"), html,
                                                    part("text/calendar", "x")), "Hello", ["attachment.ics"]),
                ("a text with a name", part("multipart/mixed", plain, part(
                    "text/plain", "Notes", about="; name=n.txt")), "Hello\n\nNotes", ["n.txt"]),
                ("an attached page", part("multipart/mixed", plain, part(
                    "text/html", "x", about="\nContent-Disposition: attachment")), "Hello", ["attachment.html"]),
                ("no parts at all", "Content-Type: multipart/mixed\n\nHello", "Hello", [])):
            message = courier.email.message_from_string(mail, policy=courier.READING)
            self.assertEqual((courier.mail_text(message), [name for name, _ in courier.attachments(message)]),
                             (text, files), title)

    def test_an_attached_mail_is_kept_as_it_is(self):
        inner = b"From: \xff <a@[x>\nSubject: " + b"word " * 40 + b"\n\nHello\n"
        message = courier.email.message_from_bytes(
            b"Content-Type: multipart/mixed; boundary=B\n\n--B\n"
            b"Content-Type: message/rfc822\n\n" + inner + b"\n--B--\n", policy=courier.READING)
        self.assertEqual(courier.attachments(message), [("attachment.eml", inner)])

    def test_broken_mail_does_not_raise(self):
        begun = time.monotonic()
        for raw, text in ((b"Content-Type: text/plain; charset=nonsense\n\n\xff\xfe", "\ufffd\ufffd"),
                          (b"Content-Type: text/plain; charset=utf-8\0\n\nHello \xff", "Hello \ufffd"),
                          (b"Content-Type: text/plain; charset=utf-7\n\n+2AA-", "?"),
                          (b"Content-Type: text/plain; charset=Punycode\n\n" + b"zz9a" * 400_000, "zz9a"),
                          (b"Content-Type: text/html\n\n<p>Hello<![x[>&#xd800;", "Hello\ufffd")):
            message = courier.email.message_from_bytes(raw, policy=courier.READING)
            self.assertEqual(courier.mail_text(message)[:len(text)], text)
            self.assertEqual(courier.attachments(message), [])
        for raw in (b"From: \xff\xff <\nDate: soon\nSubject: =?bad?\n\n", b"From: " + b"," * 32000 + b"\n\n",
                    b"From: a@[ <\nDate: Mon, 99 (\n\n", b"Subject: =?utf-7?q?+2AA-?=\nFrom:  . x@[\n\n"):
            header = courier.read_header(raw, 1, False)
            self.assertTrue(header["name"] and header["subject"])
            json.dumps(header, ensure_ascii=False).encode()
        self.assertLess(time.monotonic() - begun, 5)

    def test_mail_dates_without_a_zone_are_utc(self):
        for zone in ("-0000", "+0000", "GMT"):
            raw = f"Date: Sun, 20 Dec 2026 10:00:00 {zone}\n\n".encode()
            self.assertEqual(courier.read_header(raw, 1, False)["at"], 1797760800, zone)

    def test_attachment_names_stay_in_downloads_and_replace_nothing(self):
        for bad, good in (("../../.bashrc", "_.._.bashrc"), ("/etc/passwd", "_etc_passwd"), ("", "attachment"),
                          ("a\nb.pdf", "a_b.pdf"), ("x" * 300 + ".pdf", "x" * 80 + ".pdf"),
                          ("bill\u202efdp.exe", "bill_fdp.exe")):
            self.assertEqual(courier.safe_name(bad), good)
        self.assertLessEqual(len(courier.safe_name("\U0001f600" * 90 + ".pdf").encode()), 240)
        with tempfile.TemporaryDirectory() as folder:
            names = [courier.save_new(Path(folder), "a.pdf", data).name for data in (b"1", b"2")]
            self.assertEqual(names, ["a.pdf", "a (2).pdf"])
            self.assertEqual((Path(folder) / "a.pdf").read_bytes(), b"1")

    def test_attachments_of_every_kind_are_listed(self):
        message = courier.email.message.EmailMessage()
        message.set_content("Hi")
        message.add_attachment(b"%PDF", maintype="application", subtype="pdf", filename="plan.pdf")
        message.add_attachment(b"x", maintype="image", subtype="png")
        inner = courier.email.message.EmailMessage()
        inner["Subject"] = "Earlier"
        message.add_attachment(inner)
        parsed = courier.email.message_from_bytes(message.as_bytes(), policy=courier.email.policy.default)
        found = courier.attachments(parsed)
        self.assertEqual([name for name, _ in found], ["plan.pdf", "attachment.png", "attachment.eml"])
        self.assertEqual(found[0][1], b"%PDF")
        self.assertIn(b"Earlier", found[2][1])
        self.assertEqual(courier.mail_text(parsed), "Hi")

    def test_store_is_private_and_follows_the_server(self):
        with tempfile.TemporaryDirectory() as folder:
            store = courier.Store(Path(folder) / "courier")
            self.assertEqual((Path(folder) / "courier").stat().st_mode & 0o777, 0o700)
            self.assertEqual((Path(folder) / "courier/courier.db").stat().st_mode & 0o777, 0o600)

            def mail(uid, seen=False):
                return {"uid": uid, "name": "A", "address": "a@b", "subject": "S", "at": uid, "seen": seen}
            # The first look at an account is not news.
            self.assertEqual(store.update_mailbox("one", "1", [mail(1), mail(2)], [1, 2]), [])
            fresh = store.update_mailbox("one", "1", [mail(2, True), mail(3), mail(4, True)], [2, 3, 4])
            self.assertEqual([m["uid"] for m in fresh], [3])
            self.assertEqual([(m["at"], m["seen"]) for m in store.mails()], [(4, 1), (3, 0), (2, 1)])
            # The server renumbered its mail, so the old numbers mean nothing.
            self.assertEqual(store.update_mailbox("one", "2", [mail(1)], [1]), [])
            self.assertEqual(len(store.mails()), 1)
            store.forget_mailboxes([])
            self.assertEqual(store.mails(), [])
            store.db.close()

    def test_an_id_is_not_used_again_and_an_older_store_keeps_everything(self):
        def mail(uid):
            return {"uid": uid, "name": "A", "address": "a@b", "subject": "S", "at": uid, "seen": False}

        def everything(db):
            return {table: [tuple(row) for row in db.execute(f"SELECT * FROM {table}")]
                    for table in ("calls", "texts", "mails", "mailboxes", "files", "drafts")}
        with tempfile.TemporaryDirectory() as folder:
            older = courier.MAILS.replace(" AUTOINCREMENT", "")
            with patch.object(courier, "MAILS", older), patch.object(courier.Store, "renew_mails"):
                store = courier.Store(Path(folder))
            store.update_mailbox("one", "1", [mail(1), mail(2)], [1, 2])
            store.keep_mail(2, "Body", '{"to": "a@b"}', [("a.pdf", 5)])
            store.add_text("+15550100100", "Hello", True, 1, "received", False)
            store.run("INSERT INTO calls(number, incoming, at, answered, seconds, seen) VALUES('1',1,1,1,1,1)")
            store.run("INSERT INTO drafts VALUES(1, '{}')")
            before = everything(store.db)
            self.assertEqual([len(rows) for rows in before.values()], [1, 1, 2, 1, 1, 1])
            # Without room for a second table the first one stays.
            pages = store.db.execute("PRAGMA page_count").fetchone()[0]
            store.db.execute(f"PRAGMA max_page_count = {pages}")
            with patch.object(courier, "log"):
                store.renew_mails()
            self.assertEqual((everything(store.db), store.lasting), (before, True))
            store.db.close()
            store = courier.Store(Path(folder))
            self.assertEqual(everything(store.db), before)
            # The newest email leaves the inbox, with its files, and another one comes.
            store.update_mailbox("one", "1", [mail(1), mail(3)], [1, 3])
            newest, oldest = store.mails()
            self.assertEqual((newest["at"], oldest["id"]), (3, 1))
            self.assertGreater(newest["id"], 2)
            self.assertEqual((store.mail(2), store.files(2)), (None, []))
            store.db.close()

    def test_the_store_goes_on_in_memory_and_returns(self):
        with tempfile.TemporaryDirectory() as folder, patch.object(courier, "log"):
            told = []
            store = courier.Store(Path(folder), told.append)
            store.add_text("1", "Before", True, 1, "received", False)
            pages = store.db.execute("PRAGMA page_count").fetchone()[0]
            store.db.execute(f"PRAGMA max_page_count = {pages}")
            store.add_text("1", "x" * 9000, True, 2, "received", False)
            store.add_text("1", "Last", True, 3, "received", False)
            self.assertEqual((len(store.thread("1")), store.lasting, len(told)), (3, False, 1))
            with patch.object(courier.shutil, "disk_usage", return_value=Mock(free=2**20)):
                self.assertFalse(store.save_all())
            self.assertTrue(store.save_all())
            self.assertTrue(store.lasting)
            store.db.close()
            store = courier.Store(Path(folder), told.append)
            self.assertEqual([one["body"][:6] for one in store.thread("1")], ["Before", "xxxxxx", "Last"])
            store.db.close()
            # A file that could not be opened is not replaced: it holds what the memory does not.
            with patch.object(courier.Store, "open", side_effect=PermissionError):
                store = courier.Store(Path(folder), told.append)
            store.add_text("2", "New", True, 1, "received", False)
            self.assertFalse(store.save_all())
            store.db.close()
            store = courier.Store(Path(folder), told.append)
            self.assertEqual((len(store.thread("1")), len(told)), (3, 2))
            store.db.close()

    def test_a_damaged_store_is_kept_and_a_new_one_begins(self):
        with tempfile.TemporaryDirectory() as folder, patch.object(courier, "log"):
            told, path = [], Path(folder, "courier.db")
            store = courier.Store(Path(folder), told.append)
            store.add_text("1", "x" * 9000, True, 1, "received", False)
            store.db.close()
            damaged = bytearray(path.read_bytes())
            damaged[4096:] = os.urandom(len(damaged) - 4096)
            path.write_bytes(damaged)
            for lists in (0, 1):
                store = courier.Store(Path(folder), told.append)
                self.assertEqual((len(store.threads()), len(told), store.lasting), (lists, 1, True))
                store.add_text("1", "New", True, 1, "received", False)
                store.db.close()
            kept, = Path(folder).glob("courier-damaged-*.db")
            self.assertEqual(kept.read_bytes(), damaged)
            self.assertIn(kept.name, told[0])
            # It breaks while Courier is running.
            store = courier.Store(Path(folder), told.append)
            path.write_bytes(damaged)
            store.db.execute("PRAGMA schema_version")
            store.add_text("2", "Later", True, 1, "received", False)
            self.assertFalse(store.lasting)
            self.assertTrue(store.save_all())
            store.db.close()
            store = courier.Store(Path(folder), told.append)
            self.assertEqual([one["body"] for one in store.threads()], ["Later"])
            store.db.close()

    def requests(self, mail):
        """A Courier without buses, and what it tells the shell."""
        output, folder = io.StringIO(), tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        with patch.dict(os.environ, MOBILE_OS_DATA_DIR=folder.name), patch.object(courier, "log"), \
                patch.multiple(GLib, idle_add=DEFAULT, timeout_add_seconds=DEFAULT), \
                patch.object(courier.Gio, "bus_get_sync", side_effect=GLib.Error("no bus")):
            user = courier.Courier(None, output)
        self.addCleanup(user.store.db.close)
        user.mail = user.outbox = mail

        def ask(**request):
            output.seek(0)
            output.truncate()
            with patch.object(courier, "log"):
                user.handle(request)
            return [json.loads(line) for line in output.getvalue().splitlines()]
        return user, ask

    def test_every_mail_to_send_gets_one_answer(self):
        request = {"do": "send_mail", "account": "a", "to": "b@example.com", "subject": "", "body": ""}
        user, ask = self.requests(None)
        self.assertEqual(ask(**request), [
            {"event": "mail_failed", "message": "Email is unavailable in this session."}])
        user.outbox, user.mail = Mock(), Mock()
        for reply in (["no number"], 7):  # The second one has left the inbox.
            user.outbox.reset_mock()
            told = ask(**request, reply=reply)
            self.assertEqual([event["event"] for event in told], ["mail_failed"] if reply == ["no number"] else [])
        asked, options = user.outbox.do.call_args
        self.assertEqual((asked[1]["reply"], asked[2], options["failed"]), (7, {}, user.mail_failed))
        user.mail.do.assert_not_called()  # What it does must not have to wait for this.
        user.output.seek(0)
        user.output.truncate()
        user.mail_unconfirmed("Perhaps")
        self.assertEqual(json.loads(user.output.getvalue()),
                         {"event": "mail_failed", "message": "Perhaps", "unsure": True})

    def test_every_mail_to_open_gets_one_answer(self):
        user, ask = self.requests(None)

        def unopened(identifier, message):
            return [{"event": "mail_unopened", "id": identifier, "message": message}]
        self.assertEqual(ask(do="open_mail", id=7), unopened(7, "This email is no longer in the inbox."))
        user.store.update_mailbox("a", "1", [
            {"uid": 1, "name": "A", "address": "a@b", "subject": "S", "at": 1, "seen": True}], [1])
        one = user.store.mails()[0]["id"]
        self.assertEqual(ask(do="open_mail", id=one), unopened(one, "Email is unavailable in this session."))
        user.mail = Mock()
        self.assertEqual(ask(do="open_mail", id=one), [])
        user.mail.do.call_args.kwargs["failed"]("The mail server cannot be reached.")
        self.assertEqual([json.loads(user.output.getvalue())], unopened(one, "The mail server cannot be reached."))
        with patch.object(user.store, "mail", side_effect=KeyError):
            self.assertEqual(ask(do="open_mail", id=one), unopened(one, "Something went wrong in Courier."))
        user.store.keep_mail(one, "Hello", '{"to": "a@b"}', [])
        self.assertEqual([(told["event"], told["body"]) for told in ask(do="open_mail", id=one)], [("mail", "Hello")])
        # It leaves the inbox while it is fetched.
        user.store.update_mailbox("a", "1", [], [])
        with patch.object(user, "emit") as emit:
            user.mail_opened(one, "Hello", "{}", [])
        emit.assert_called_once_with(*unopened(one, "This email is no longer in the inbox."))

    def test_pictures_load_by_themselves_for_chosen_senders_only(self):
        user, ask = self.requests(None)
        user.mail, user.keyring_locked = Mock(), False
        user.store.update_mailbox("a", "1", [
            {"uid": 1, "name": "A", "address": "A@b", "subject": "S", "at": 1, "seen": True}], [1])
        one = user.store.mails()[0]["id"]
        user.store.keep_mail(one, "Hello", '{"to": "a@b", "pictures": true}', [])

        def opened():
            user.mail.do.reset_mock()
            told = ask(do="open_mail", id=one)[0]
            self.assertEqual(user.mail.do.called, told["loading"])
            return told["pictures"], told["always"], told["loading"]
        self.assertEqual(opened(), (True, False, False))
        ask(do="always_pictures", id=one, on=True)
        self.assertEqual(opened(), (True, True, True))
        user.keyring_locked = True
        self.assertEqual(opened(), (True, True, False))
        user.keyring_locked = False
        ask(do="always_pictures", id=one, on=False)
        self.assertEqual(opened(), (True, False, False))
        self.assertEqual(ask(do="load_pictures", id=one), [])
        user.mail.do.call_args.kwargs["failed"]("No.")
        self.assertEqual(json.loads(user.output.getvalue()), {"event": "mail_pictures", "id": one, "problem": "No.", "bytes": 0})

    def test_what_nobody_can_see_in_courier_is_told_by_a_notification(self):
        user, ask = self.requests(None)
        user.session = Mock()
        self.assertEqual(ask(do="notify", body="2 < 3 & more"), [])
        told = user.session.call.call_args.args[4].unpack()
        self.assertEqual((told[0], told[3], told[4]), ("Courier", "Courier", "2 &lt; 3 &amp; more"))

    def test_the_cards_of_a_file_are_told_apart(self):
        first = "BEGIN:VCARD\r\nFN:Dana\r\nNOTE:one\x85two\r\nEND:VCARD\r"
        cards = courier.card_texts(f"\ufeffnothing\n{first}\nEND:VCARD\nbegin:vcard \nFN:Lee\nend:vcard\n"
                                   "BEGIN:VCARD\nFN:cut off\n".encode())
        self.assertEqual(cards, [first, "begin:vcard \nFN:Lee\nend:vcard"])
        # Whoever wrote the file must not be able to keep Courier from ringing.
        start = time.process_time()
        self.assertEqual(courier.card_texts(b"BEGIN:VCARD" + b"\n" * 1_000_000), [])
        self.assertLess(time.process_time() - start, 5)

    def test_a_call_is_shown_even_if_the_lists_cannot_be_read(self):
        user, _ = self.requests(None)
        user.store.db.execute("DROP TABLE texts")
        user.output.truncate(0)
        with patch.object(courier, "log"):
            user.send_state()
        self.assertEqual(json.loads(user.output.getvalue().strip("\0"))["threads"], [])

    def test_passwords_may_have_any_letters(self):
        with patch.object(courier.ssl, "create_default_context"):
            for password in ("p\u00e4ss", "pass"):
                account = courier.Account(None, "/a", {"Id": "x"}, {
                    "EmailAddress": "a@b.example", "ImapHost": "b.example", "ImapUseSsl": True,
                    "SmtpHost": "b.example", "SmtpUseSsl": True})
                account.secret = lambda _: ("password", password)
                inbox, outgoing = FakeImap({}, greeting=b"OK"), FakeSmtp()
                self.addCleanup(inbox.server.close)
                self.addCleanup(outgoing.server.close)
                ports = [one.server.getsockname()[1] for one in (inbox, outgoing)]
                with patch.object(courier.imaplib, "IMAP4_SSL", lambda *_, **__: courier.imaplib.IMAP4(
                        "127.0.0.1", ports[0], timeout=5)):
                    account.imap().logout()
                with patch.object(courier.smtplib, "SMTP_SSL", lambda *_, **__: courier.smtplib.SMTP(
                        "127.0.0.1", ports[1], timeout=5)):
                    account.smtp().quit()
                wanted = f"\0a@b.example\0{password}".encode()
                self.assertIn(b"AUTH PLAIN " + base64.b64encode(wanted), outgoing.asked)
                self.assertIn(wanted if password == "p\u00e4ss" else b'LOGIN a@b.example "pass"', inbox.asked)

    def test_unencrypted_accounts_are_refused(self):
        account = courier.Account(None, "/a", {"Id": "x"}, {
            "EmailAddress": "a@b.example", "ImapHost": "b.example", "ImapUseSsl": False, "ImapUseTls": False})
        self.assertRaisesRegex(ValueError, "without encryption", account.server, "Imap", 993, 143)
        account.mail["ImapUseTls"] = True
        self.assertEqual(account.server("Imap", 993, 143), ("b.example", 143, False))
        account.mail.update(ImapHost="b.example:1993", ImapUseSsl=True)
        self.assertEqual(account.server("Imap", 993, 143), ("b.example", 1993, True))


if __name__ == "__main__":
    unittest.main()
