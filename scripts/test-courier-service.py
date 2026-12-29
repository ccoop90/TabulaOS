#!/usr/bin/env python3
import importlib.util
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest.mock import Mock, patch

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
<interface name="org.freedesktop.ModemManager1.Modem"><property name="State" type="i" access="read"/></interface>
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
        self.fail_send = False
        self.refuse_delete = 0  # How often it refuses for each text.
        self.node = Gio.DBusNodeInfo.new_for_xml(NODE)
        self.register("/org/freedesktop/ModemManager1", "org.freedesktop.DBus.ObjectManager")
        self.register(MODEM_PATH, courier.MESSAGING, courier.VOICE)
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

    def set_state(self, state):
        self.state = state
        self.signal(MODEM_PATH, courier.PROPERTIES, "PropertiesChanged", GLib.Variant(
            "(sa{sv}as)", (courier.MODEM, {"State": GLib.Variant("i", state)}, [])))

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
        elif method == "Create":
            invocation.return_value(GLib.Variant("(o)", (self.add("SMS", courier.SMS, {}),)))
        elif method == "CreateCall":
            invocation.return_value(GLib.Variant("(o)", (self.add("Call", courier.CALL, {
                "Number": GLib.Variant("s", values[0]["number"]), "Direction": GLib.Variant("i", 2),
                "State": GLib.Variant("i", 0)}),)))
        elif method == "Send" and self.fail_send:
            invocation.return_dbus_error(MM + ".Error.Message.NetworkTimeout", "Network timeout")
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

    def start(self):
        environment = {
            **self.environment, "DBUS_SYSTEM_BUS_ADDRESS": self.system.address,
            "DBUS_SESSION_BUS_ADDRESS": self.session.address}
        self.process = subprocess.Popen([sys.executable, str(SERVICE)], stdin=subprocess.PIPE,
                                        stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                        text=True, env=environment)
        self.events, self.seen = [], []
        self.reader = threading.Thread(target=self.read, args=(self.process,), daemon=True)
        self.reader.start()
        self.wait(lambda e: e["event"] == "state" and not e["call_problem"])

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

    def test_text_that_fails_says_so_and_stays(self):
        self.modem.fail_send = True
        self.ask(do="text", number="+15550100100", body="Hi")
        problem = self.wait(lambda e: e["event"] == "problem" and "not sent" in e["message"])
        self.assertEqual(problem["message"], "The text was not sent. Network timeout")
        self.wait(lambda e: e["event"] == "thread" and e["texts"][0]["status"] == "failed")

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
        wake, rest = (self.folder / name for name in ("tabula-wake", "tabula-rest"))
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
        self.wait(lambda e: e["event"] == "state" and "No cellular modem" in e["call_problem"])

    def test_emergency_numbers_are_tried_without_a_working_sim(self):
        self.modem.signal(MODEM_PATH, courier.PROPERTIES, "PropertiesChanged", GLib.Variant(
            "(sa{sv}as)", (courier.MODEM, {"State": GLib.Variant("i", 2)}, [])))
        self.wait(lambda e: e["event"] == "state" and "locked" in e["call_problem"])
        self.ask(do="dial", number="112")
        self.wait(lambda e: (e.get("call") or {}).get("number") == "112")
        self.settle()
        self.assertEqual(sum(entry[0] == "Start" for entry in self.modem.log), 1)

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

    def __init__(self, mails):
        super().__init__(daemon=True)
        self.mails, self.trash = {uid: [raw, set()] for uid, raw in mails.items()}, []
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
        say(b"* PREAUTH ready")
        for line in stream:
            tag, command, *rest = line.split()
            if command == b"UID":
                command, *rest = rest
            if command == b"CAPABILITY":
                say(b"* CAPABILITY IMAP4rev1")
            elif command in (b"SELECT", b"EXAMINE"):
                say(b"* %d EXISTS" % len(self.mails))
                say(b"* OK [UIDVALIDITY 7] ok")
            elif command == b"LIST":
                say(b'* LIST (\\HasNoChildren \\Trash) "/" "Papierkorb 1"')
            elif command == b"SEARCH":
                shown = [uid for uid, (_, flags) in self.mails.items()
                         if rest[0] != b"UNDELETED" or b"\\Deleted" not in flags]
                say(b"* SEARCH " + b" ".join(b"%d" % uid for uid in shown))
            elif command == b"FETCH":
                for uid in map(int, rest[0].split(b",")):
                    raw, flags = self.mails[uid]
                    if b"SIZE" in line:
                        say(b"* 1 FETCH (UID %d RFC822.SIZE %d)" % (uid, len(raw)))
                        continue
                    part = raw.split(b"\n\n")[0] + b"\n\n" if b"HEADER" in line else raw
                    say(b"* 1 FETCH (UID %d FLAGS (%s) BODY[] {%d}" % (uid, b" ".join(flags), len(part)))
                    say(part + b")")
            elif command == b"COPY":
                self.trash.append((int(rest[0]), b" ".join(rest[1:])))
            elif command == b"STORE":
                self.mails[int(rest[0])][1].add(rest[2].strip(b"()"))
            say(tag + b" OK done")
            if command == b"LOGOUT":
                return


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
            "id": "a", "imap": lambda _: courier.imaplib.IMAP4("127.0.0.1", port, timeout=5)})()
        self.mail.account = lambda _: self.account
        self.mail.accounts = lambda: [self.account]

    def heard(self, name):
        while GLib.MainContext.default().iteration(False):
            pass
        return next(values for told, *values in self.told if told == name)

    def test_inbox_is_read_opened_and_marked_as_seen(self):
        validity, headers, uids = self.mail.inbox(self.account)
        self.assertEqual((validity, uids), ("7", [4, 9]))
        self.assertEqual([(one["name"], one["subject"], one["seen"]) for one in headers],
                         [("Dana", "Hike", False), ("lee@example.com", "Caf\u00e9", False)])
        self.mail.open({"id": 1, "account": "a", "uid": 4, "address": "dana@example.com"})
        identifier, body, reply, files = self.heard("mail_opened")
        self.assertEqual((identifier, body, files), (1, "See you there.", []))
        self.assertEqual(json.loads(reply), {"to": "dana@example.com", "id": "<1@x>", "references": "<1@x>"})
        self.assertTrue(self.mail.inbox(self.account)[1][0]["seen"])

    def test_deleted_mail_goes_to_trash_and_does_not_come_back(self):
        self.mail.delete({"id": 1, "account": "a", "uid": 4})
        self.assertEqual(self.heard("mail_deleted"), [1])
        self.assertEqual(self.server.trash, [(4, b'"Papierkorb 1"')])
        self.assertEqual(self.mail.inbox(self.account)[2], [9])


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

    def test_html_mail_without_an_end_of_head_is_still_shown(self):
        message = courier.email.message_from_bytes(
            b"Content-Type: text/html\n\n<html><head><title>x</title><body>Hello", policy=courier.email.policy.default)
        self.assertEqual(courier.mail_text(message), "Hello")

    def test_broken_mail_does_not_raise(self):
        message = courier.email.message_from_bytes(
            b"Content-Type: text/plain; charset=nonsense\n\n\xff\xfe", policy=courier.email.policy.default)
        self.assertTrue(courier.mail_text(message))
        header = courier.read_header(b"From: \xff\xff <\nDate: soon\nSubject: =?bad?\n\n", 1, False)
        self.assertTrue(header["name"] and header["subject"])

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
