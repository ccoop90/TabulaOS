import importlib.util
import io
import json
import os
import select
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("hardware", Path(__file__).with_name("hardware-settings.py"))
hardware = importlib.util.module_from_spec(spec)
spec.loader.exec_module(hardware)


class HardwareTests(unittest.TestCase):
    def test_percent_bounds_and_injection(self):
        for value in ("0", "1", "100"):
            self.assertEqual(hardware.percent(value), int(value))
        for value in ("-1", "101", "5; reboot", "", "1.2"):
            with self.assertRaises(ValueError):
                hardware.percent(value)

    def test_network_and_bluetooth_actions_use_literal_arguments(self):
        with patch.object(hardware, "run", return_value="accepted") as run:
            self.assertEqual(hardware.execute("wifi-on"), "accepted")
            run.assert_called_once_with("nmcli", "radio", "wifi", "on")
        with patch.object(hardware, "run", return_value="accepted") as run:
            hardware.execute("bluetooth-connect", "AA:BB:CC:DD:EE:FF")
            run.assert_called_once_with("bluetoothctl", "connect", "AA:BB:CC:DD:EE:FF")
        with self.assertRaises(ValueError):
            hardware.execute("bluetooth-connect", "AA; reboot")

    def test_wifi_scan_without_hardware_is_explicit(self):
        with patch.object(hardware, "run", return_value="eth0:ethernet"):
            with self.assertRaisesRegex(RuntimeError, "No Wi-Fi adapter"):
                hardware.execute("wifi-scan")

    def test_secure_wifi_password_never_enters_command_arguments(self):
        calls = []
        password = "test-secret-only"

        def run(*args, **kwargs):
            calls.append(args)
            if args == ("nmcli", "-g", "UUID", "connection", "show"):
                return ""
            if "SECURITY" in ",".join(args):
                return "Home:WPA2"
            if "passwd-file" in args:
                content = Path(args[-1]).read_text()
                self.assertEqual(content, "802-11-wireless-security.psk:" + password + "\n")
            return "accepted"

        with patch.object(hardware, "run", side_effect=run):
            hardware.execute("wifi-connect", "Home", password)
        self.assertNotIn(password, str(calls))
        self.assertFalse(Path(calls[-1][-1]).exists())
        self.assertIn("wifi-sec.psk-flags", calls[-2])

    def test_wifi_reuses_saved_profile(self):
        responses = iter(["uuid-1", "802-11-wireless", "Home", "connected"])
        with patch.object(hardware, "run", side_effect=lambda *args: next(responses)) as run:
            self.assertEqual(hardware.execute("wifi-connect", "Home"), "connected")
            self.assertEqual(run.call_args.args, ("nmcli", "--wait", "30", "connection", "up", "uuid", "uuid-1"))

    def test_enterprise_does_not_downgrade_security(self):
        with patch.object(hardware, "run", side_effect=["", "Work:WPA2 802.1X"]):
            with self.assertRaisesRegex(RuntimeError, "enterprise"):
                hardware.execute("wifi-connect", "Work", "test-password")

    def test_invalid_inputs_cannot_change_hardware(self):
        with patch.object(hardware, "run") as run:
            for action, value, secret in [
                ("wifi-connect", "bad\nssid", ""),
                ("wifi-connect", "Home", "bad\npassword"),
                ("data-on", "apn; reboot", ""),
                ("volume", "200", ""),
            ]:
                with self.assertRaises(ValueError):
                    hardware.execute(action, value, secret)
            run.assert_not_called()

    def test_backend_surfaces_service_and_timeout_failures(self):
        with patch.object(hardware.shutil, "which", return_value="/usr/bin/nmcli"), \
                patch.object(hardware.subprocess, "run", return_value=subprocess.CompletedProcess([], 1, "", "Not authorized")):
            with self.assertRaisesRegex(RuntimeError, "Not authorized"):
                hardware.execute("wifi-on")

    def test_services_that_do_not_answer_do_not_add_up(self):
        everybody = threading.Barrier(7)

        def silent(*command, timeout):
            everybody.wait(5)  # Only gets past this when all of them are asked at once.
            raise hardware.subprocess.TimeoutExpired(command[0], timeout)

        with patch.object(hardware, "run", silent):
            report = hardware.status()
        self.assertEqual(report.count("Unavailable: "), 7)
        self.assertLess(report.index("Wi-Fi radio"), report.index("Microphone mute"))

    def test_brightness_is_written_where_that_is_allowed_and_asked_for_elsewhere(self):
        folder = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.enterContext(patch.object(hardware, "BACKLIGHTS", folder))
        run = self.enterContext(patch.object(hardware, "run", side_effect=lambda *words, **_:
                                             'o "/session/one"' if "GetSession" in words else "1"))
        with self.assertRaisesRegex(RuntimeError, "No backlight driver"):
            hardware.execute("brightness", "50")
        panel = folder / "panel0"
        panel.mkdir()
        (panel / "max_brightness").write_text("4000\n")
        level = panel / "brightness"
        level.write_text("7\n")
        for percent, expected in ("50", "2000"), ("0", "40"), ("100", "4000"):
            self.assertIn("Brightness set to", hardware.execute("brightness", percent))
            self.assertEqual(level.read_text(), expected)
        run.assert_not_called()
        with patch.object(hardware.os, "access", return_value=False):
            hardware.execute("brightness", "25")
        self.assertEqual(level.read_text(), "4000")
        self.assertEqual(run.call_args.args[4:], ("/session/one", "org.freedesktop.login1.Session",
                                                  "SetBrightness", "ssu", "backlight", "panel0", "1000"))

    def test_unknown_and_invalid_requests_are_rejected(self):
        with patch.object(hardware.sys, "stdin", io.StringIO(json.dumps({"action": 2}))), \
                patch.object(hardware.sys, "stderr", io.StringIO()) as errors:
            self.assertEqual(hardware.main(), 1)
            self.assertIn("Invalid", errors.getvalue())
        with self.assertRaises(ValueError):
            hardware.execute("unsupported")


def data(state, **others):
    """What the program that has the modem says about mobile data."""
    return json.dumps({"on": state != "off", "apn": "", "state": state, "problem": "", **others}) + "\n"


class MobileDataTests(unittest.TestCase):
    """Switches mobile data, and plays the program that has the modem."""

    def setUp(self):
        folder = self.enterContext(tempfile.TemporaryDirectory())
        self.enterContext(patch.object(hardware, "MOBILE_DATA", f"{folder}/door"))

    def play(self, switch, before, *after):
        """Says one thing before the wish comes, and the others after it."""
        server = socket.socket(socket.AF_UNIX)
        server.bind(hardware.MOBILE_DATA)
        server.listen()

        def serve():
            with server.accept()[0] as link, link.makefile("rw") as lines:
                link.settimeout(10)
                lines.write(before)
                lines.flush()
                self.wish = json.loads(lines.readline())
                lines.write("".join(after))
                lines.flush()
                lines.readline()  # until the other side has gone
        thread = threading.Thread(target=serve)
        thread.start()
        try:
            return switch()
        finally:
            thread.join()
            server.close()
            os.unlink(hardware.MOBILE_DATA)

    def switch(self, action, value, *news):
        return self.play(lambda: hardware.execute(action, value), *news)

    def test_switches_it_on_and_waits_for_the_connection(self):
        # What it says about the time before the wish does not count.
        self.assertEqual(self.switch("data-on", "", data("off"), data("off"), data("connecting"),
                                     data("connected")), "Mobile data is on.")
        self.assertEqual(self.wish, {"on": True, "apn": ""})

    def test_switches_it_off(self):
        self.assertEqual(self.switch("data-off", "", data("connected", apn="a.b"), data("connected", apn="a.b"),
                                     data("off", apn="a.b")), "Mobile data is off.")
        self.assertEqual(self.wish, {"on": False, "apn": "a.b"})

    def test_the_apn_stays_until_another_one_is_entered(self):
        for value, old, new in (("", "", ""), ("", "a.b", "a.b"), ("c_d-1", "a.b", "c_d-1"),
                                ("auto", "a.b", ""), ("Auto", "", "")):
            with self.subTest(value=value, old=old):
                summary = self.switch("data-on", value, data("off", apn=old), data("connected", apn=new))
                self.assertEqual(self.wish, {"on": True, "apn": new})
                self.assertEqual(f"Its APN is {new}." in summary, bool(new))

    def test_says_why_it_waits(self):
        for state, text in (("wifi", "when there is no Wi-Fi"), ("roaming", "is roaming"),
                            ("no service", "waits for the mobile network")):
            with self.subTest(state=state):
                self.assertIn(text, self.switch("data-on", "", data("off"), data("connecting"), data(state)))

    def test_a_failure_is_an_error(self):
        with self.assertRaisesRegex(RuntimeError, "^Mobile data does not work: No address.$"):
            self.switch("data-on", "", data("failed", problem="Old."), data("connecting"),
                        data("failed", problem="No address."))

    def test_does_not_wait_for_ever(self):
        begun = time.monotonic()
        self.assertIn("still connecting", self.play(
            lambda: hardware.mobile_data(True, patience=0.1), data("off"), data("connecting")))
        self.assertLess(time.monotonic() - begun, 5)

    def test_there_may_be_no_modem(self):
        with self.assertRaisesRegex(RuntimeError, "modem is not running"):
            hardware.execute("data-on")


NM, MM, BLUEZ = hardware.NM, hardware.MM, hardware.BLUEZ
LTE, NR = 1 << 14, 1 << 15


def phone(wifi=100, modem=None, network=1, bluetooth=None, headset=False, **switches):
    """What the system services list, by service. Without a state, a radio is not there."""
    found = {NM: {"/org/freedesktop/NetworkManager": {NM: {
        "WirelessEnabled": True, "WirelessHardwareEnabled": True, "WwanEnabled": True, **switches}},
        "/org/freedesktop/NetworkManager/Devices/1": {NM + ".Device": {"DeviceType": 1, "State": 100}}},
        MM: {}, BLUEZ: {}}
    if wifi is not None:
        found[NM]["/org/freedesktop/NetworkManager/Devices/2"] = {
            NM + ".Device": {"DeviceType": 2, "State": wifi}}
    if modem is not None:
        found[MM]["/org/freedesktop/ModemManager1/Modem/0"] = {
            hardware.MODEM: modem, hardware.CARRIER: {"RegistrationState": network}}
    if bluetooth is not None:
        found[BLUEZ]["/org/bluez/hci0"] = {hardware.ADAPTER: {"Powered": bluetooth}}
        found[BLUEZ]["/org/bluez/hci0/dev_1"] = {hardware.PAIRED: {"Connected": headset}}
    return found


def lte(state=8, quality=65, technology=LTE, **others):
    return {"State": state, "SignalQuality": (quality, True), "AccessTechnologies": technology, **others}


class RadioStatusTests(unittest.TestCase):
    def texts(self, nfc=False, mobile=None, **state):
        objects = {path: one for found in phone(**state).values() for path, one in found.items()}
        status = hardware.radio_status(objects, nfc, mobile)
        self.bright = {name for name, one in status.items() if one["on"]}
        return {name: one["text"] for name, one in status.items()}

    def test_phone_with_only_wifi(self):
        self.assertEqual(self.texts(), {
            "wifi": "Connected", "signal": "Modem off", "data": "Off", "roaming": "No",
            "bluetooth": "Unavailable", "nfc": "Unavailable", "airplane": "Off"})
        self.assertEqual(self.bright, {"wifi"})

    def test_everything_on(self):
        self.assertEqual(
            self.texts(modem=lte(11, 88, LTE | NR), network=5, bluetooth=True, headset=True, nfc=True), {
                "wifi": "Connected", "signal": "5G 88%", "data": "On", "roaming": "Yes",
                "bluetooth": "Connected", "nfc": "Available", "airplane": "Off"})
        self.assertEqual(self.bright, {"wifi", "signal", "data", "roaming", "bluetooth", "nfc"})

    def test_wifi(self):
        for state, switches, text in (
                (30, {}, "No network"), (50, {}, "Connecting"), (20, {"WirelessEnabled": False}, "Off"),
                (20, {"WirelessHardwareEnabled": False}, "Off"), (None, {}, "Unavailable")):
            with self.subTest(text=text):
                self.assertEqual(self.texts(wifi=state, **switches)["wifi"], text)
                self.assertNotIn("wifi", self.bright)

    def test_bluetooth(self):
        self.assertEqual(self.texts(bluetooth=True)["bluetooth"], "On")
        self.assertIn("bluetooth", self.bright)
        self.assertEqual(self.texts(bluetooth=False)["bluetooth"], "Off")
        self.assertNotIn("bluetooth", self.bright)

    def test_signal(self):
        for modem, text in (
                (lte(-1, StateFailedReason=2), "No SIM"), (lte(-1, StateFailedReason=1), "Modem error"),
                (lte(2), "SIM locked"), (lte(3), "Off"), (lte(1), "Starting"), (lte(5), "Starting"),
                (lte(7), "No service")):
            with self.subTest(text=text):
                self.assertEqual(self.texts(modem=modem, network=5)["signal"], text)
                self.assertEqual(self.bright, {"wifi"})  # so not roaming either
        for modem, text in (
                (lte(), "LTE 65%"), (lte(technology=1 << 5), "3G 65%"), (lte(technology=1 << 1), "2G 65%"),
                (lte(quality=0), "LTE"), (lte(technology=0), "65%"), (lte(quality=0, technology=0), "Connected")):
            with self.subTest(text=text):
                self.assertEqual(self.texts(modem=modem)["signal"], text)
                self.assertEqual(self.bright, {"wifi", "signal"})

    def test_mobile_data(self):
        for state, text, bright in (
                ("off", "Off", False), ("connecting", "Connecting", False), ("connected", "On", True),
                ("wifi", "Ready", True), ("roaming", "Roaming", False), ("no service", "No service", False),
                ("failed", "Failed", False)):
            with self.subTest(state=state):
                self.assertEqual(self.texts(modem=lte(), mobile={"state": state})["data"], text)
                self.assertEqual("data" in self.bright, bright)

    def test_airplane_mode_means_that_every_radio_is_off(self):
        off = {"wifi": 20, "WirelessEnabled": False, "bluetooth": False}
        for modem in None, lte(3), lte(4):
            self.assertEqual(self.texts(**off, modem=modem)["airplane"], "On")
        # A modem that failed may still send, unless the mobile radio is switched off.
        self.assertEqual(self.texts(**off, modem=lte(-1))["airplane"], "Off")
        self.assertEqual(self.texts(**off, modem=lte(-1), WwanEnabled=False)["airplane"], "On")
        for change in {"modem": lte(7)}, {"bluetooth": True}, {"wifi": 30, "WirelessEnabled": True}:
            self.assertEqual(self.texts(**{**off, **change})["airplane"], "Off")
        # A device without any radio, as in the emulator.
        self.assertEqual(self.texts(wifi=None)["airplane"], "Off")


@unittest.skipUnless(shutil.which("dbus-daemon"), "needs dbus-daemon")
class WatchTests(unittest.TestCase):
    """Runs the watch as the shell does, on a bus with services that only list what they have."""

    def setUp(self):
        import gi
        gi.require_version("Gio", "2.0")
        from gi.repository import Gio, GLib
        self.Gio, self.GLib = Gio, GLib
        self.folder = Path(self.enterContext(tempfile.TemporaryDirectory()))
        environment = {**os.environ, "XDG_DATA_DIRS": str(self.folder), "XDG_DATA_HOME": str(self.folder)}
        # The bus can start ModemManager by itself, as on the phone.
        self.started = self.folder / "started"
        activated = self.folder / "dbus-1/services/modem.service"
        activated.parent.mkdir(parents=True)
        activated.write_text(f"[D-BUS Service]\nName={MM}\nExec=/usr/bin/touch {self.started}\n")
        daemon = self.start(["dbus-daemon", "--session", "--print-address", "--nofork"], env=environment)
        self.address = daemon.stdout.readline().strip()
        self.environment = {**environment, "DBUS_SYSTEM_BUS_ADDRESS": self.address}

    def start_watch(self, *command):
        self.watch = self.start([sys.executable, *(command or (hardware.__file__, "watch"))],
                                stdin=subprocess.PIPE, env=self.environment)

    def start(self, command, **options):
        process = subprocess.Popen(command, stdout=subprocess.PIPE, text=True, bufsize=1, **options)

        def end():
            process.kill()
            process.wait()
            for stream in (process.stdin, process.stdout):
                if stream:
                    stream.close()
        self.addCleanup(end)
        return process

    def offer(self, service, objects):
        """Starts a service with these objects. Returns its connection, and what it lists."""
        def convert(value):
            kind = {bool: "b", int: "i", tuple: "(ub)"}[type(value)]
            return self.GLib.Variant(kind, value)

        def answer(_bus, _sender, _path, _interface, _method, _arguments, invocation):
            invocation.return_value(self.GLib.Variant("(a{oa{sa{sv}}})", ({
                path: {name: {key: convert(value) for key, value in values.items()}
                       for name, values in interfaces.items()} for path, interfaces in objects.items()},)))
        node = self.Gio.DBusNodeInfo.new_for_xml(
            '<node><interface name="org.freedesktop.DBus.ObjectManager"><method name="GetManagedObjects">'
            '<arg type="a{oa{sa{sv}}}" direction="out"/></method></interface></node>')
        bus = self.Gio.DBusConnection.new_for_address_sync(
            self.address, self.Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT |
            self.Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION, None, None)
        self.addCleanup(lambda: bus.is_closed() or bus.close_sync(None))
        bus.register_object(hardware.RADIO_SERVICES[service][0], node.interfaces[0], answer, None, None)
        bus.call_sync("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "RequestName",
                      self.GLib.Variant("(su)", (service, 0)), None, self.Gio.DBusCallFlags.NONE, -1, None)
        return bus

    def signal(self, bus, path, interface, signature, *values, member="PropertiesChanged",
               source="org.freedesktop.DBus.Properties"):
        bus.emit_signal(None, path, source, member, self.GLib.Variant(signature, values))

    def next(self, seconds=10):
        """The texts of the next report; None if there is none in that time."""
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            self.GLib.MainContext.default().iteration(False)
            if select.select([self.watch.stdout], [], [], 0.01)[0]:
                return {name: one["text"] for name, one in json.loads(self.watch.stdout.readline()).items()}
        return None

    def test_the_first_report_is_complete(self):
        self.offer(NM, phone()[NM])
        self.offer(MM, phone(modem=lte())[MM])
        self.start_watch()
        first = self.next()
        self.assertEqual((first["wifi"], first["signal"], first["bluetooth"]),
                         ("Connected", "LTE 65%", "Unavailable"))

    def test_changes_are_reported_as_they_happen(self):
        self.start_watch()
        self.assertEqual(self.next()["wifi"], "Unavailable")
        objects = phone(wifi=30)[NM]
        network = self.offer(NM, objects)
        self.assertEqual(self.next()["wifi"], "No network")
        device = "/org/freedesktop/NetworkManager/Devices/2"
        objects[device][NM + ".Device"]["State"] = 100
        self.signal(network, device, NM + ".Device", "(sa{sv}as)", NM + ".Device", {}, [])
        self.assertEqual(self.next()["wifi"], "Connected")
        # What changes nothing on the slate is not reported.
        self.signal(network, device, NM + ".Device", "(sa{sv}as)", NM + ".Device", {}, [])
        self.assertIsNone(self.next(0.6))

    def test_a_modem_comes_and_goes_and_is_never_started(self):
        self.start_watch()
        self.assertEqual(self.next()["signal"], "Modem off")
        modems = {}
        cellular = self.offer(MM, modems)
        self.assertIsNone(self.next(0.6))
        path = "/org/freedesktop/ModemManager1/Modem/0"
        news = {"source": "org.freedesktop.DBus.ObjectManager"}
        modems.update(phone(modem=lte())[MM])
        self.signal(cellular, hardware.RADIO_SERVICES[MM][0], None, "(oa{sa{sv}})", path,
                    {hardware.MODEM: {}}, member="InterfacesAdded", **news)
        self.assertEqual(self.next()["signal"], "LTE 65%")
        # The last signal of a service that ends must not bring it back.
        self.signal(cellular, hardware.RADIO_SERVICES[MM][0], None, "(oas)", path, [hardware.MODEM],
                    member="InterfacesRemoved", **news)
        cellular.close_sync(None)
        self.assertEqual(self.next()["signal"], "Modem off")
        self.assertIsNone(self.next(0.6))
        self.assertFalse(self.started.exists())

    def test_mobile_data_is_followed(self):
        door = str(self.folder / "door")
        self.start_watch("-c", "import importlib, sys; sys.path.insert(0, sys.argv[1]); "
                         "hardware = importlib.import_module('hardware-settings'); "
                         "hardware.MOBILE_DATA, hardware.MOBILE_DATA_PAUSE = sys.argv[2], 50; "
                         "hardware.watch_radios()", str(Path(hardware.__file__).parent), door)
        self.assertEqual(self.next()["data"], "Off")
        for _ in range(2):  # The program that has the modem can start later, and again.
            with socket.socket(socket.AF_UNIX) as server:
                server.bind(door)
                server.listen()
                server.settimeout(10)
                link, _ = server.accept()
                with link:
                    news = data("connecting").encode()
                    link.sendall(news[:20])
                    self.assertIsNone(self.next(0.3))
                    link.sendall(news[20:])
                    self.assertEqual(self.next()["data"], "Connecting")
                    link.sendall((data("connected") + data("wifi")).encode())
                    self.assertEqual(self.next()["data"], "Ready")
                    link.sendall(news[:20])
                    self.assertIsNone(self.next(0.3))
                os.unlink(door)
            self.assertEqual(self.next()["data"], "Off")

    def test_it_ends_with_the_shell(self):
        self.start_watch()
        self.next()
        self.watch.stdin.close()
        self.assertEqual(self.watch.wait(5), 0)


if __name__ == "__main__":
    unittest.main()
