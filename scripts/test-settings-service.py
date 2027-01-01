#!/usr/bin/python3
"""Settings' helper against stand-ins for the phone's services, on a message bus of their own.

`test-settings-service.py stand-ins` runs the stand-ins for a simulated phone, on the bus that
DBUS_SYSTEM_BUS_ADDRESS names.
"""
import base64
import contextlib
import hashlib
import http.server
import importlib.util
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import unittest
import urllib.parse
from pathlib import Path
from unittest import mock

import gi
gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib  # noqa: E402

PATH = Path(__file__).with_name("settings-service.py")
spec = importlib.util.spec_from_file_location("settings_service", PATH)
settings = importlib.util.module_from_spec(spec)
spec.loader.exec_module(settings)
NM, BLUEZ, MM = settings.NM, settings.BLUEZ, settings.MM
DEVICE, ADAPTER = settings.NETWORK + "/Devices/1", "/org/bluez/hci0"
PASSWORD = "correct horse"


def typed(value):
    """The variant for a plain value."""
    if isinstance(value, GLib.Variant):
        return value
    kind = {bool: "b", int: "u", str: "s", bytes: "ay", list: "ao"}[type(value)]
    return GLib.Variant(kind, value)


class Service:
    """Objects on a bus whose properties are a dictionary, and whose calls are functions."""

    def __init__(self, address, name, root):
        self.objects, self.calls = {}, []
        self.bus = Gio.DBusConnection.new_for_address_sync(
            address, Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT | Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION, None, None)
        self.root = root
        self.bus.add_filter(self.hear)
        self.bus.call_sync("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "RequestName",
                           GLib.Variant("(su)", (name, 0)), None, Gio.DBusCallFlags.NONE, -1, None)

    def hear(self, _bus, message, incoming):
        if not incoming or message.get_message_type() != Gio.DBusMessageType.METHOD_CALL or message.get_interface() == "org.freedesktop.DBus.Peer":
            return message
        # Not here: this thread carries the messages, also those that an answer may wait for.
        body = message.get_body()
        threading.Thread(target=self.answer, args=(message, body.unpack() if body else ()), daemon=True).start()
        return None

    def answer(self, message, values):
        path, interface, method = message.get_path(), message.get_interface(), message.get_member()
        try:
            if method == "GetManagedObjects":
                result = GLib.Variant("(a{oa{sa{sv}}})", ({
                    one: {name: {key: typed(value) for key, value in properties.items()} for name, properties in interfaces.items()}
                    for one, interfaces in list(self.objects.items())},))
            elif method == "Set":
                self.calls.append(("Set", path, values[1], values[2]))
                self.changed(path, *values)
                result = None
            else:
                self.calls.append((method, path, values))
                result = getattr(self, method)(path, *values)
            reply = Gio.DBusMessage.new_method_reply(message)
            if result is not None:
                reply.set_body(result)
        except KeyError as error:
            reply = Gio.DBusMessage.new_method_error_literal(message, str(error.args[0]), "no")
        self.bus.send_message(reply, Gio.DBusSendMessageFlags.NONE)

    def changed(self, path, interface, name, value):
        self.objects[path][interface][name] = value


class Network(Service):
    """NetworkManager with one Wi-Fi device."""

    def __init__(self, address, pause=0.05):
        super().__init__(address, NM, "/org/freedesktop")
        self.pause, self.profiles, self.secrets, self.count = pause, {}, {}, 0
        self.objects = {
            settings.NETWORK: {NM: {"WirelessEnabled": True, "WirelessHardwareEnabled": True, "WwanEnabled": True}},
            DEVICE: {NM + ".Device": {"DeviceType": 2, "State": 30, "StateReason": GLib.Variant("(uu)", (30, 0)),
                                      "Ip4Config": GLib.Variant("o", settings.NETWORK + "/IP4Config/1")},
                     settings.WIRELESS: {"AccessPoints": [], "ActiveAccessPoint": GLib.Variant("o", "/")}},
            settings.NETWORK + "/IP4Config/1": {NM + ".IP4Config": {"AddressData": GLib.Variant("aa{sv}", [
                {"address": GLib.Variant("s", "192.0.2.7"), "prefix": GLib.Variant("u", 24)}])}},
        }
        for name, strength, flags, rsn in (
                ("Oak Street 4", 82, 1, settings.PSK), ("Oak Street 4", 40, 1, settings.PSK), ("Library", 55, 0, 0),
                ("New Router", 61, 1, settings.SAE), ("Office", 33, 1, 0x200), ("Attic", 21, 1, 0), ("", 70, 1, settings.PSK)):
            self.count += 1
            point = f"{settings.NETWORK}/AccessPoint/{self.count}"
            self.objects[point] = {settings.POINT: {"Ssid": name.encode(), "Strength": GLib.Variant("y", strength), "Flags": flags, "RsnFlags": rsn, "WpaFlags": 0}}
            self.objects[DEVICE][settings.WIRELESS]["AccessPoints"].append(point)

    def keep(self, sections):
        self.count += 1
        path = f"{settings.NETWORK}/Settings/{self.count}"
        secrets = sections.get("802-11-wireless-security", {})
        self.secrets[path] = secrets.pop("psk", None)
        self.profiles[path] = sections
        self.objects[path] = {settings.PROFILE: {"Unsaved": False}}
        return path

    def GetSettings(self, path):
        kinds = {"ssid": lambda value: GLib.Variant("ay", bytes(value))}
        return GLib.Variant("(a{sa{sv}})", ({section: {key: kinds.get(key, typed)(value) for key, value in values.items()}
                                             for section, values in self.profiles[path].items()},))

    def Update(self, path, sections):
        self.secrets[path] = sections.get("802-11-wireless-security", {}).pop("psk", None)
        self.profiles[path] = sections

    def Delete(self, path):
        del self.profiles[path], self.objects[path]

    def RequestScan(self, _path, _options):
        pass

    def Disconnect(self, _path):
        self.objects[DEVICE][NM + ".Device"]["State"] = 30
        self.objects[DEVICE][settings.WIRELESS]["ActiveAccessPoint"] = GLib.Variant("o", "/")

    def AddAndActivateConnection(self, _path, sections, device, point):
        profile = self.keep(sections)
        return GLib.Variant("(oo)", (profile, self.ActivateConnection(None, profile, device, point).unpack()[0]))

    def ActivateConnection(self, _path, profile, _device, point):
        self.count += 1
        active = f"{settings.NETWORK}/ActiveConnection/{self.count}"
        self.objects[active] = {NM + ".Connection.Active": {"State": 1}}
        self.objects[DEVICE][NM + ".Device"].update(State=50, StateReason=GLib.Variant("(uu)", (50, 0)))
        self.objects[DEVICE][settings.WIRELESS]["ActiveAccessPoint"] = GLib.Variant("o", point)

        def go():
            time.sleep(self.pause)
            about = self.objects[DEVICE][NM + ".Device"]
            if self.secrets.get(profile) in (None, PASSWORD):
                about["State"] = 100
                self.objects[active][NM + ".Connection.Active"]["State"] = 2
            else:
                about.update(State=120, StateReason=GLib.Variant("(uu)", (120, 7)))
                self.objects.pop(active)
        threading.Thread(target=go, daemon=True).start()
        return GLib.Variant("(o)", (active,))


class Blue(Service):
    """BlueZ with a headset that wants its number compared, and a keyboard that is paired already."""

    def __init__(self, address, pause=0.0):
        super().__init__(address, BLUEZ, "/")
        self.pause, self.agent = pause, None
        self.objects = {ADAPTER: {settings.ADAPTER: {"Powered": True, "Alias": "Tabula", "Discovering": False}}}
        for address, name, more in (("00:11:22:33:44:55", "Horn", {"RSSI": GLib.Variant("n", -50), "Icon": "audio-headset"}),
                                    ("00:11:22:33:44:66", "Keys", {"Paired": True, "Trusted": True}), ("00:11:22:33:44:77", "", {"RSSI": GLib.Variant("n", -90)})):
            self.objects[f"{ADAPTER}/dev_{address.replace(':', '_')}"] = {settings.GADGET: {
                "Address": address, "Alias": name or address, "Paired": False, "Connected": False, "Trusted": False, **({"Name": name} if name else {}), **more}}
        self.objects[f"{ADAPTER}/dev_00_11_22_33_44_66"][BLUEZ + ".Battery1"] = {"Percentage": GLib.Variant("y", 64)}

    def RegisterAgent(self, _path, agent, _able):
        self.agent = agent

    def RequestDefaultAgent(self, _path, _agent):
        pass

    def StartDiscovery(self, _path):
        self.objects[ADAPTER][settings.ADAPTER]["Discovering"] = True

    def StopDiscovery(self, _path):
        self.objects[ADAPTER][settings.ADAPTER]["Discovering"] = False

    def Pair(self, path):
        owner = self.caller
        try:
            self.bus.call_sync(owner, self.agent, BLUEZ + ".Agent1", "RequestConfirmation", GLib.Variant("(ou)", (path, 4711)), None,
                               Gio.DBusCallFlags.NONE, 60_000, None)
        except GLib.Error:
            raise KeyError("org.bluez.Error.AuthenticationRejected") from None
        self.objects[path][settings.GADGET]["Paired"] = True

    def answer(self, message, values):
        self.caller = message.get_sender()
        super().answer(message, values)

    def Connect(self, path):
        time.sleep(self.pause)
        self.objects[path][settings.GADGET]["Connected"] = True

    def Disconnect(self, path):
        self.objects[path][settings.GADGET]["Connected"] = False

    def RemoveDevice(self, _path, gadget):
        del self.objects[gadget]


class Modem(Service):
    def __init__(self, address):
        super().__init__(address, MM, "/org/freedesktop/ModemManager1")
        self.objects = {"/org/freedesktop/ModemManager1/Modem/0": {
            MM + ".Modem": {"State": GLib.Variant("i", 8), "AccessTechnologies": 1 << 14, "SignalQuality": GLib.Variant("(ub)", (71, True))},
            MM + ".Modem.Modem3gpp": {"OperatorName": "Example Mobile", "RegistrationState": 1}}}


@unittest.skipUnless(shutil.which("dbus-daemon"), "needs dbus-daemon")
class ServiceTest(unittest.TestCase):
    """Wi-Fi and Bluetooth."""

    def setUp(self):
        daemon = subprocess.Popen(["dbus-daemon", "--session", "--print-address", "--nofork"], stdout=subprocess.PIPE, text=True,
                                  env={**os.environ, "XDG_DATA_DIRS": "/nowhere", "XDG_DATA_HOME": "/nowhere"})
        self.addCleanup(daemon.stdout.close)
        self.addCleanup(daemon.wait)
        self.addCleanup(daemon.kill)
        self.address = daemon.stdout.readline().strip()
        self.bus = settings.Bus.__new__(settings.Bus)
        self.bus.bus = Gio.DBusConnection.new_for_address_sync(
            self.address, Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT | Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION, None, None)
        self.bus.bus.set_exit_on_close(False)
        self.network = Network(self.address)
        self.network.bus.set_exit_on_close(False)
        self.wifi = settings.Wifi(self.bus)

    def rows(self):
        return {row["name"]: row for row in self.wifi.read()["networks"]}

    def test_networks_are_listed_once_and_with_what_they_need(self):
        rows = self.rows()
        self.assertEqual({name: row["lock"] for name, row in rows.items()},
                         {"Oak Street 4": "password", "Library": "open", "New Router": "password", "Office": "company", "Attic": "old"})
        self.assertEqual(rows["Oak Street 4"]["quality"], "Strong")
        self.assertEqual(next(iter(rows)), "Oak Street 4")

    def test_a_network_is_joined_and_kept(self):
        self.wifi.join(b"Oak Street 4", PASSWORD)
        (path, kept), = self.network.profiles.items()
        self.assertEqual(kept["802-11-wireless-security"], {"key-mgmt": "wpa-psk", "psk-flags": 0})
        self.assertTrue(kept["connection"]["autoconnect"])
        self.assertEqual(self.network.secrets[path], PASSWORD)
        status = self.wifi.read()
        self.assertEqual((status["state"], status["address"]), ("connected", "192.0.2.7"))
        self.assertEqual((status["networks"][0]["state"], status["networks"][0]["saved"]), ("connected", True))
        # From now on it needs no password.
        self.wifi.leave()
        self.assertEqual(self.wifi.read()["state"], "none")
        self.wifi.join(b"Oak Street 4")
        self.assertEqual(len(self.network.profiles), 1)
        self.wifi.forget(b"Oak Street 4")
        self.assertEqual(self.network.profiles, {})

    def test_a_wrong_password_leaves_nothing_behind(self):
        with self.assertRaisesRegex(settings.Problem, "password does not fit"):
            self.wifi.join(b"Oak Street 4", "wrong horse")
        self.assertEqual(self.network.profiles, {})

    def test_a_changed_password_keeps_the_rest_of_the_network(self):
        self.wifi.join(b"Oak Street 4", PASSWORD)
        path, = self.network.profiles
        self.network.profiles[path]["connection"]["id"] = "Mine"
        self.network.secrets[path] = "old one"
        with self.assertRaises(settings.Problem):
            self.wifi.join(b"Oak Street 4")
        self.assertEqual(list(self.network.profiles), [path])
        self.wifi.join(b"Oak Street 4", PASSWORD)
        self.assertEqual(self.network.profiles[path]["connection"]["id"], "Mine")
        self.assertEqual(bytes(self.network.profiles[path]["802-11-wireless"]["ssid"]), b"Oak Street 4")

    def test_each_protection_gets_what_it_needs(self):
        self.wifi.join(b"New Router", PASSWORD)
        self.wifi.join(b"Library")
        kinds = [kept.get("802-11-wireless-security", {}).get("key-mgmt") for kept in self.network.profiles.values()]
        self.assertEqual(kinds, ["sae", None])
        for name, password in ((b"Office", PASSWORD), (b"Attic", PASSWORD), (b"Oak Street 4", ""), (b"Oak Street 4", "short"), (b"", ""), (b"x" * 33, "")):
            with self.assertRaises(settings.Problem):
                self.wifi.join(name, password)
        self.assertEqual(len(self.network.profiles), 2)

    def test_a_hidden_network_is_looked_for_by_name(self):
        self.wifi.join(b"Cellar", PASSWORD, hidden=True)
        kept, = self.network.profiles.values()
        self.assertTrue(kept["802-11-wireless"]["hidden"])
        row = self.rows()["Cellar"]
        self.assertEqual((row["near"], row["saved"]), (False, True))

    def test_without_wifi(self):
        self.wifi.switch(False)
        self.assertFalse(self.network.objects[settings.NETWORK][NM]["WirelessEnabled"])
        status = self.wifi.read()
        self.assertEqual((status["there"], status["on"], status["networks"]), (True, False, []))
        del self.network.objects[DEVICE]
        self.assertFalse(self.wifi.read()["there"])

    def blue(self):
        service = Blue(self.address)
        service.bus.set_exit_on_close(False)
        asked = []
        loop = GLib.MainLoop()
        thread = threading.Thread(target=loop.run, daemon=True)
        thread.start()
        self.addCleanup(thread.join)
        self.addCleanup(loop.quit)
        bluetooth = settings.Bluetooth(self.bus, asked.append)
        return service, bluetooth, asked

    def test_pairing_compares_numbers(self):
        service, bluetooth, asked = self.blue()
        names = [one["name"] for one in bluetooth.read()["devices"]]
        self.assertEqual(names, ["Keys", "Horn"])
        for yes in (False, True):
            asked.clear()
            result = []

            def pair(result=result):
                try:
                    bluetooth.connect("00:11:22:33:44:55")
                    result.append("")
                except GLib.Error as error:
                    result.append(settings.explain(error))
            thread = threading.Thread(target=pair)
            thread.start()
            end = time.monotonic() + 10
            while not asked and time.monotonic() < end:
                time.sleep(0.01)
            self.assertEqual(asked[0], {"kind": "compare", "device": "Horn", "code": "004711"})
            bluetooth.answer(yes)
            thread.join(10)
            self.assertEqual(result, [""] if yes else ["The other device refused."])
        horn = bluetooth.read()["devices"][0]
        self.assertEqual((horn["name"], horn["paired"], horn["connected"]), ("Horn", True, True))
        self.assertTrue(service.objects[f"{ADAPTER}/dev_00_11_22_33_44_55"][settings.GADGET]["Trusted"])
        bluetooth.disconnect(horn["id"])
        bluetooth.forget(horn["id"])
        self.assertEqual([one["name"] for one in bluetooth.read()["devices"]], ["Keys"])

    def test_it_looks_for_devices_only_while_the_page_is_open(self):
        service, bluetooth, _ = self.blue()
        bluetooth.look(True)
        self.assertTrue(bluetooth.read()["looking"])
        bluetooth.look(False)
        self.assertFalse(bluetooth.read()["looking"])
        bluetooth.switch(False)
        bluetooth.look(True)
        self.assertEqual((bluetooth.looking, bluetooth.read()["devices"]), (False, []))
        self.assertEqual(service.agent, settings.AGENT)

    def test_a_phone_without_bluetooth(self):
        bluetooth = settings.Bluetooth(self.bus, None)
        self.assertFalse(bluetooth.read()["there"])
        with self.assertRaisesRegex(settings.Problem, "no Bluetooth"):
            bluetooth.switch(True)

    def test_the_mobile_network(self):
        modem = Modem(self.address)
        modem.bus.set_exit_on_close(False)
        with mock.patch.object(settings.hardware, "MOBILE_DATA", "/nowhere"):
            status = settings.read_mobile(self.bus)
        self.assertEqual((status["signal"], status["carrier"], status["roaming"], status["data_there"]), ("LTE 71%", "Example Mobile", False, False))


AUTOCONFIG = """<clientConfig><emailProvider id="example.org">
<incomingServer type="pop3"><hostname>pop.example.org</hostname><port>995</port><socketType>SSL</socketType></incomingServer>
<incomingServer type="imap"><hostname>plain.example.org</hostname><port>143</port><socketType>plain</socketType></incomingServer>
<incomingServer type="imap"><hostname>start.example.org</hostname><port>143</port><socketType>STARTTLS</socketType><username>%EMAILLOCALPART%</username></incomingServer>
{}
<outgoingServer type="smtp"><hostname>smtp.example.org</hostname><port>587</port><socketType>STARTTLS</socketType><username>%EMAILADDRESS%</username></outgoingServer>
</emailProvider></clientConfig>"""


class AccountTest(unittest.TestCase):
    def setUp(self):
        self.added = []
        self.accounts = settings.Accounts(None)
        self.accounts.read = lambda: [{"id": "old", "path": "/old", "type": "imap_smtp", "name": "old@example.org"}]
        self.accounts.bus = mock.Mock(call=lambda *arguments, **_: self.added.append(arguments[-1].unpack()))

    def test_servers_are_read_only_if_they_use_encryption(self):
        ssl = '<incomingServer type="imap"><hostname>imap.example.org</hostname><port>993</port><socketType>SSL</socketType></incomingServer>'
        found = settings.read_autoconfig(AUTOCONFIG.format(ssl), "anna@example.org")
        self.assertEqual(found["imap"], {"host": "imap.example.org", "port": 993, "ssl": True, "user": "anna@example.org"})
        self.assertEqual(found["smtp"], {"host": "smtp.example.org", "port": 587, "ssl": False, "user": "anna@example.org"})
        self.assertEqual(settings.read_autoconfig(AUTOCONFIG.format(""), "anna@example.org")["imap"]["user"], "anna")
        self.assertIsNone(settings.read_autoconfig("<clientConfig/>", "anna@example.org"))

    def test_only_the_domain_is_told_to_others(self):
        asked = []

        def fetch(url):
            asked.append(url)
            raise OSError
        with mock.patch.object(settings, "fetch", fetch):
            self.assertIsNone(settings.find_servers("anna.secret@example.org"))
        self.assertEqual(len(asked), 2)
        self.assertFalse(any("anna" in url for url in asked))

    def test_an_account_is_kept_only_after_both_servers_took_the_password(self):
        servers = settings.read_autoconfig(AUTOCONFIG.format(""), "anna@example.org")
        tried = []
        with mock.patch.object(settings, "find_servers", lambda _: servers), \
                mock.patch.object(settings, "sign_in", lambda server, kind, password: tried.append((kind, password))):
            self.assertTrue(self.accounts.add_email(" anna@example.org ", "s3cret", "Anna"))
        self.assertEqual(tried, [("imap", "s3cret"), ("smtp", "s3cret")])
        (provider, identity, _, secrets, details), = self.added
        self.assertEqual((provider, identity, secrets), ("imap_smtp", "anna@example.org", {"imap-password": "s3cret", "smtp-password": "s3cret"}))
        self.assertEqual((details["ImapHost"], details["ImapUseSsl"], details["ImapUseTls"], details["SmtpHost"]), ("start.example.org", "false", "true", "smtp.example.org"))
        self.assertNotIn("s3cret", json.dumps(details))

        def refuse(*_):
            raise settings.Problem("no")
        with mock.patch.object(settings, "find_servers", lambda _: servers), mock.patch.object(settings, "sign_in", refuse), \
                self.assertRaises(settings.Problem):
            self.accounts.add_email("bea@example.org", "x")
        self.assertEqual(len(self.added), 1)

    def test_typed_servers(self):
        self.assertEqual(settings.typed_server("mail.example.org", "imap", "a@b.c"), {"host": "mail.example.org", "port": 993, "ssl": True, "user": "a@b.c"})
        self.assertEqual(settings.typed_server("mail.example.org:587", "smtp", "a@b.c")["ssl"], False)
        for text in ("", "a b", "host:port", "http://x"):
            with self.assertRaises(settings.Problem):
                settings.typed_server(text, "imap", "a@b.c")
        with mock.patch.object(settings, "find_servers", lambda _: None):
            self.assertFalse(self.accounts.add_email("anna@example.org", "x"))

    def test_what_cannot_be_added(self):
        for address in ("anna", "anna@example", "a b@example.org", "<a@example.org>"):
            with self.assertRaisesRegex(settings.Problem, "not an email address"):
                self.accounts.add_email(address, "x")
        with self.assertRaisesRegex(settings.Problem, "its own page"):
            self.accounts.add_email("anna@gmail.com", "x")
        with self.assertRaisesRegex(settings.Problem, "Microsoft does not"):
            self.accounts.add_email("anna@outlook.com", "x")
        for server in ("http://cloud.example.org", "https://a:b@cloud.example.org", ""):
            for add in (self.accounts.add_nextcloud, self.accounts.add_dav):
                with self.assertRaises(settings.Problem):
                    add(server, "anna", "x")
        with self.assertRaisesRegex(settings.Problem, "your name"):
            self.accounts.add_dav("dav.example.org", "an:na", "x")
        with self.assertRaisesRegex(settings.Problem, "already"):
            self.accounts.add("imap_smtp", "old@example.org", "old@example.org", {}, {})
        self.assertEqual(self.added, [])


class Site(http.server.ThreadingHTTPServer):
    """A provider on this computer. `answers` has a function for each method and path, which gets the
    request and returns a number, what it says, and headers."""

    def __init__(self, answers):
        site = self
        self.asked = []

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def answer(self):
                path = self.path.partition("?")[0]
                self.body = self.rfile.read(int(self.headers.get("Content-Length") or 0)).decode()
                site.asked.append(f"{self.command} {path}")
                code, text, headers = answers.get(f"{self.command} {path}", lambda _: (404, "", {}))(self)
                self.send_response(code)
                for name, value in {"Content-Length": str(len(text)), **headers}.items():
                    self.send_header(name, value)
                self.end_headers()
                self.wfile.write(text.encode())
            do_GET = do_POST = do_OPTIONS = answer
        super().__init__(("127.0.0.1", 0), Handler)
        self.address = f"http://127.0.0.1:{self.server_port}"
        threading.Thread(target=self.serve_forever, daemon=True).start()

    def close(self):
        self.shutdown()
        self.server_close()


class SignInPageTest(unittest.TestCase):
    """Signing in on a page of the provider, with a stand-in for it."""

    CODE, TOKEN, LASTING = "4/one-time-code", "access-token-1", "refresh-token-1"

    def setUp(self):
        self.granted = "https://mail.google.com/ https://www.googleapis.com/auth/calendar openid"
        self.email = "anna@example.org"
        self.challenge = None
        self.site = Site({"POST /token": self.token, "GET /me": self.me})
        self.addCleanup(self.site.close)
        facts = {"authorization_uri": "https://login.example.org/auth", "token_uri": self.site.address + "/token",
                 "redirect_uri": "org.example.app:/back", "client_id": "client", "client_secret": "known to all",
                 "scope": "https://mail.google.com/ https://www.googleapis.com/auth/calendar https://www.googleapis.com/auth/drive"}
        self.library = []
        self.enterContext(mock.patch.object(settings, "ask_library", lambda **request: self.library.append(request) or facts))
        self.enterContext(mock.patch.dict(settings.SIGN_IN_PAGES["google"], {"who": self.site.address + "/me"}))
        self.calls = []
        self.accounts = settings.Accounts(mock.Mock(call=lambda *arguments, **_: self.calls.append(arguments)))
        self.accounts.read = lambda: [{"id": "a", "path": "/a", "type": "google", "name": "bea@example.org"}]

    def token(self, request):
        form = {name: values[0] for name, values in urllib.parse.parse_qs(request.body).items()}
        proof = base64.urlsafe_b64encode(hashlib.sha256(form["code_verifier"].encode()).digest()).decode().rstrip("=")
        if (form["code"], proof, form["redirect_uri"], form["client_id"]) != (self.CODE, self.challenge, "org.example.app:/back", "client"):
            return 400, '{"error": "invalid_grant"}', {}
        return 200, json.dumps({"access_token": self.TOKEN, "refresh_token": self.LASTING, "expires_in": 3599, "scope": self.granted}), {}

    def me(self, request):
        return (200, json.dumps({"email": self.email}), {}) if request.headers["Authorization"] == f"Bearer {self.TOKEN}" else (401, "", {})

    def begin(self, *account):
        visit = self.accounts.begin("google", *account)
        self.fields = dict(urllib.parse.parse_qsl(urllib.parse.urlsplit(visit["uri"]).query))
        self.challenge = self.fields["code_challenge"]
        return visit

    def back(self, visit, **more):
        return f"{visit['back']}?{urllib.parse.urlencode({'state': visit['state'], 'code': self.CODE, **more})}"

    def test_a_new_account_gets_what_was_allowed(self):
        visit = self.begin()
        self.assertEqual((self.fields["state"], self.fields["code_challenge_method"]), (visit["state"], "S256"))
        self.assertNotIn("drive", self.fields["scope"])
        self.assertNotIn("login_hint", self.fields)
        self.accounts.finish(self.back(visit))
        provider, identity, shown, kept, details = self.calls[0][-1].unpack()
        self.assertEqual((provider, identity, shown), ("google", self.email, self.email))
        self.assertEqual((kept["authorization_code"], kept["access_token"], kept["refresh_token"]), (self.CODE, self.TOKEN, self.LASTING))
        self.assertAlmostEqual(kept["access_token_expires_at"] / 1e6, time.time() + 3599, delta=30)
        self.assertEqual(details, {"MailEnabled": "true", "CalendarEnabled": "true", "ContactsEnabled": "false", "FilesEnabled": "false"})

    def test_an_account_is_signed_in_to_again(self):
        self.email = "Bea@example.org"
        visit = self.begin("a")
        self.assertEqual(self.fields["login_hint"], "bea@example.org")
        self.accounts.finish(self.back(visit))
        kept = self.library[-1]
        self.assertEqual((kept["provider"], kept["id"]), ("google", "a"))
        self.assertEqual(GLib.Variant.parse(None, kept["secrets"], None, None).unpack()["refresh_token"], self.LASTING)
        self.assertEqual(self.calls[0][1:4], ("/a", settings.GOA + ".Account", "EnsureCredentials"))
        self.email = "anna@example.org"
        with self.assertRaisesRegex(settings.Problem, "has to be signed in again"):
            self.accounts.finish(self.back(self.begin("a")))

    def test_only_the_answer_to_this_sign_in_counts(self):
        for wrong, problem in (({"state": "other"}, "does not belong"), ({"code": "other"}, r"did not accept the sign-in \(400\)")):
            with self.assertRaisesRegex(settings.Problem, problem) as caught:
                self.accounts.finish(self.back(self.begin(), **wrong))
            self.assertNotIn(self.CODE, str(caught.exception))
        visit = self.begin()
        with self.assertRaisesRegex(settings.Problem, "given up"):
            self.accounts.finish(f"{visit['back']}?state={visit['state']}&error=access_denied")
        # Each sign-in counts once, and not for ever.
        with self.assertRaisesRegex(settings.Problem, "too long"):
            self.accounts.finish(self.back(visit))
        visit = self.begin()
        self.accounts.signing["since"] -= settings.SIGN_IN_MINUTES * 60 + 1
        with self.assertRaisesRegex(settings.Problem, "too long"):
            self.accounts.finish(self.back(visit))
        self.granted = "openid"
        with self.assertRaisesRegex(settings.Problem, "share nothing"):
            self.accounts.finish(self.back(self.begin()))
        self.assertEqual(self.calls, [])

    def test_an_account_is_not_set_up_twice(self):
        self.email = "bea@example.org"
        with self.assertRaisesRegex(settings.Problem, "already"):
            self.accounts.finish(self.back(self.begin()))

    def test_the_shell_gets_the_page_and_nobody_the_code(self):
        errors = io.StringIO()
        with mock.patch.object(settings, "Bus", side_effect=GLib.Error("none")), contextlib.redirect_stderr(errors):
            whole = settings.Settings(io.StringIO())
            self.addCleanup(whole.pool.shutdown)
            whole.accounts = self.accounts
            whole.carry_out({"do": "account-page", "provider": "google", "id": ""})
            visit, done = (json.loads(line) for line in whole.out.getvalue().splitlines())
            self.assertEqual((visit["event"], visit["back"], done["event"]), ("visit", "org.example.app:/back", "done"))
            self.challenge = "something else"
            whole.carry_out({"do": "account-back", "uri": self.back(visit)})
        self.assertEqual(json.loads(whole.out.getvalue().splitlines()[-1])["event"], "failed")
        self.assertNotIn("one-time", whole.out.getvalue() + errors.getvalue())


class CalendarServerTest(unittest.TestCase):
    def setUp(self):
        self.calendars = {"DAV": "1, 2, calendar-access"}
        self.answers = {"OPTIONS /": lambda _: (405, "", {}),
                        "OPTIONS /.well-known/caldav": lambda _: (301, "", {"Location": "/dav/calendars/"}),
                        "OPTIONS /dav/calendars/": self.guarded, "OPTIONS /.well-known/carddav": lambda _: (404, "", {})}
        self.site = Site(self.answers)
        self.addCleanup(self.site.close)
        self.added = []
        self.accounts = settings.Accounts(None)
        self.accounts.add = lambda *account: self.added.append(account)
        # The stand-in has no certificate.
        self.enterContext(mock.patch.object(settings, "https_server", lambda text: (text, urllib.parse.urlsplit(text))))

    def guarded(self, request):
        right = base64.b64encode(f"anna:{PASSWORD}".encode()).decode()
        return (200, "", self.calendars) if request.headers["Authorization"] == f"Basic {right}" else (401, "", {})

    def test_calendars_are_found_where_servers_say_that_they_are(self):
        self.accounts.add_dav(self.site.address, "anna", PASSWORD)
        (provider, identity, shown, kept, details), = self.added
        self.assertEqual((provider, identity, shown), ("webdav", "anna", "anna@" + self.site.address.removeprefix("http://")))
        self.assertEqual(kept, {"password": PASSWORD})
        self.assertEqual((details["CalDavUri"], details["CalendarEnabled"]), (self.site.address + "/dav/calendars/", "true"))
        self.assertEqual((details["CardDavUri"], details["ContactsEnabled"]), ("", "false"))

    def test_what_goes_wrong_is_told(self):
        with self.assertRaisesRegex(settings.Problem, "refuses the name"):
            self.accounts.add_dav(self.site.address, "anna", "wrong")
        self.calendars = {}
        with self.assertRaisesRegex(settings.Problem, "No calendars"):
            self.accounts.add_dav(self.site.address, "anna", PASSWORD)
        self.answers["OPTIONS /.well-known/caldav"] = lambda _: (302, "", {"Location": "http://elsewhere.example/"})
        with self.assertRaisesRegex(settings.Problem, "sends on to elsewhere.example"):
            self.accounts.add_dav(self.site.address, "anna", PASSWORD)
        with self.assertRaisesRegex(settings.Problem, "cannot be reached"):
            self.accounts.add_dav("http://127.0.0.1:9", "anna", PASSWORD)
        self.assertEqual(self.added, [])


GOA_DAEMON = Path("/usr/libexec/goa-daemon")


@unittest.skipUnless(GOA_DAEMON.is_file() and shutil.which("gnome-keyring-daemon") and shutil.which("bwrap"),
                     "needs GNOME Online Accounts, its keyring and bubblewrap")
class OnlineAccountsTest(unittest.TestCase):
    """The real GNOME Online Accounts with a keyring and a home of its own, and without a network."""

    def setUp(self):
        folder = Path(self.enterContext(tempfile.TemporaryDirectory(ignore_cleanup_errors=True)))
        for name in ("run", "home"):
            (folder / name).mkdir(mode=0o700)
        address = f"unix:path={folder}/bus"
        environment = {"PATH": os.environ["PATH"], "HOME": str(folder / "home"), "XDG_RUNTIME_DIR": str(folder / "run"),
                       "DBUS_SESSION_BUS_ADDRESS": address, "GSETTINGS_BACKEND": "memory", "LANG": "C.UTF-8"}
        self.enterContext(mock.patch.dict(os.environ, environment, clear=True))

        def start(*command, **options):
            process = subprocess.Popen(command, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, **options)
            self.addCleanup(process.wait)
            self.addCleanup(process.terminate)
            return process
        start("dbus-daemon", "--session", f"--address={address}", "--nofork", "--nopidfile",
              env={**environment, "XDG_DATA_DIRS": "/nowhere", "XDG_DATA_HOME": "/nowhere"})
        self.until(lambda: (folder / "bus").exists())
        ring = start("gnome-keyring-daemon", "--foreground", "--unlock", "--components=secrets", stdin=subprocess.PIPE)
        ring.stdin.write(b"test")
        ring.stdin.close()
        self.bus = object.__new__(settings.Bus)
        self.bus.bus = Gio.DBusConnection.new_for_address_sync(
            address, Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT | Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION, None, None)
        self.bus.bus.set_exit_on_close(False)
        self.until(lambda: self.owned("org.freedesktop.secrets"))
        start("bwrap", "--dev-bind", "/", "/", "--unshare-net", "--die-with-parent", str(GOA_DAEMON))
        self.until(lambda: self.owned(settings.GOA))
        self.accounts = settings.Accounts(self.bus)

    def until(self, ready):
        end = time.monotonic() + 20
        while not ready():
            self.assertLess(time.monotonic(), end, "too slow")
            time.sleep(0.05)

    def owned(self, name):
        return self.bus.call("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "NameHasOwner", GLib.Variant("(s)", (name,)))[0]

    def secret(self, account, interface, method, arguments=None):
        return self.bus.call(settings.GOA, account["path"], f"{settings.GOA}.{interface}", method, arguments)[0]

    def test_accounts_and_their_secrets_are_kept(self):
        kept = {"authorization_code": "code", "access_token": "first", "refresh_token": "lasting",
                "access_token_expires_at": int((time.time() + 3600) * 1e6)}
        self.accounts.add("google", "anna@example.org", "anna@example.org", kept,
                          {"MailEnabled": "true", "CalendarEnabled": "true", "ContactsEnabled": "false", "FilesEnabled": "false"})
        self.accounts.add("webdav", "anna", "anna@dav.example.org", {"password": PASSWORD}, {
            "Uri": "", "FilesEnabled": "false", "AcceptSslErrors": "false", "CalDavUri": "https://dav.example.org/c/", "CalendarEnabled": "true",
            "CardDavUri": "", "ContactsEnabled": "false"})
        google, dav = sorted(self.accounts.read(), key=lambda one: one["type"])
        self.assertEqual((google["name"], google["provider"], google["again"]), ("anna@example.org", "Google", "page"))
        self.assertEqual({one["name"]: one["on"] for one in google["uses"]}, {"Mail": True, "Calendar": True, "Contacts": False})
        self.assertEqual((dav["name"], dav["again"]), ("anna@dav.example.org", "password"))
        self.assertEqual(self.secret(google, "OAuth2Based", "GetAccessToken"), "first")
        password = lambda: self.secret(dav, "PasswordBased", "GetPassword", GLib.Variant("(s)", ("password",)))
        self.assertEqual(password(), PASSWORD)
        objects = self.bus.call(settings.GOA, "/org/gnome/OnlineAccounts", settings.MANAGED, "GetManagedObjects")[0]
        self.assertEqual(objects[dav["path"]][settings.GOA + ".Calendar"]["Uri"], "https://anna@dav.example.org/c/")
        self.assertEqual(objects[google["path"]][settings.GOA + ".Mail"]["ImapHost"], "imap.gmail.com")

        # Without a network, the trial afterwards fails. What is kept by then is the new sign-in.
        with self.assertRaises(GLib.Error):
            self.accounts.renew(google, {**kept, "access_token": "second"})
        self.assertEqual(self.secret(google, "OAuth2Based", "GetAccessToken"), "second")
        with self.assertRaises(GLib.Error):
            self.accounts.type_password(dav["id"], "ä 'new\" one")
        self.assertEqual(password(), "ä 'new\" one")

        self.accounts.use(google["id"], "Contacts", True)
        self.until(lambda: all(one["on"] for one in self.accounts.account(google["id"])["uses"]))
        self.accounts.remove(google["id"])
        self.until(lambda: len(self.accounts.read()) == 1)


class SmallPartsTest(unittest.TestCase):
    def setUp(self):
        self.folder = Path(self.enterContext(tempfile.TemporaryDirectory()))

    def test_the_battery(self):
        for device, files in {"usb": {"type": "USB"}, "battery": {
                "type": "Battery", "capacity": "81", "status": "Charging", "temp": "314", "charge_full": "4500", "charge_full_design": "5000",
                "voltage_now": "4200000", "current_now": "-1100000", "cycle_count": "12", "health": "Good"}}.items():
            (self.folder / device).mkdir()
            for name, text in files.items():
                (self.folder / device / name).write_text(text + "\n")
        battery = settings.read_battery(self.folder)
        self.assertEqual((battery["level"], battery["warm"], battery["capacity"], battery["cycles"], battery["watts"]), (81, 31.4, 90, 12, 4.5))
        self.assertEqual(settings.read_battery(self.folder / "usb"), {"there": False})

    def test_bluetooth_is_remembered_for_the_next_start(self):
        with tempfile.TemporaryDirectory() as folder, mock.patch.object(settings, "data_folder", lambda: Path(folder) / "new"):
            settings.keep_bluetooth(False)
            settings.keep_bluetooth(True)
            self.assertTrue((Path(folder) / "new/bluetooth-on").exists())
            settings.keep_bluetooth(False)
            self.assertFalse((Path(folder) / "new/bluetooth-on").exists())

    def test_the_zone_is_kept_for_the_next_start(self):
        with mock.patch.dict(os.environ, {"MOBILE_OS_DATA_DIR": str(self.folder)}):
            self.assertEqual(settings.kept_zone(), "")
            settings.keep_zone("Europe/Vaduz")
            self.assertEqual(settings.kept_zone(), "Europe/Vaduz")
            for zone in ("Nowhere/Land", "../../etc/passwd", ""):
                with self.assertRaises(settings.Problem):
                    settings.keep_zone(zone)
            self.assertEqual(settings.kept_zone(), "Europe/Vaduz")
        self.assertEqual([row["zone"] for row in settings.find_zones("new york")], ["America/New_York"])
        self.assertEqual(settings.find_zones("calcutta kolkata"), [])

    def test_the_session_uses_the_kept_zone(self):
        script = (PATH.parent.parent / "os/virtual-phone/mobile-os-session.sh").read_text()
        part = script[script.index("# The time zone that was chosen"):].split("\n\n")[0]
        for kept, zone in (("Europe/Vaduz\n", "Europe/Vaduz"), ("../etc/passwd\n", "UTC"), ("/etc/passwd\n", "UTC"), ("Nowhere/Land\n", "UTC"), ("", "UTC"), (None, "UTC"),
                           ("$(id)\n", "UTC"), ("Asia/Kolkata", "Asia/Kolkata")):
            (self.folder / "time-zone").unlink(missing_ok=True)
            if kept is not None:
                (self.folder / "time-zone").write_text(kept)
            told = subprocess.run(["sh", "-euc", part + '\necho "$TZ"'], capture_output=True, text=True,
                                  env={"MOBILE_OS_DATA_DIR": str(self.folder), "TZ": "UTC", "HOME": "/", "PATH": os.environ["PATH"]}, check=False)
            self.assertEqual((told.stdout.strip(), told.stderr), (zone, ""), kept)

    def test_folders_are_weighed_without_links(self):
        (self.folder / "a/b").mkdir(parents=True)
        (self.folder / "a/b/c").write_bytes(b"x" * 50_000)
        (self.folder / "a/loop").symlink_to(self.folder)
        whole = settings.weight(self.folder)
        self.assertGreaterEqual(whole, 50_000)
        self.assertLess(settings.weight(self.folder, {str(self.folder / "a/b")}), whole)

    def test_sound_is_read_and_never_set_beyond_its_ends(self):
        calls = []

        def run(*command, **_):
            calls.append(command)
            return {"get-sink-volume": "Volume: front-left: 98304 / 150% / 10 dB", "get-sink-mute": "Mute: yes"}.get(command[1], "")
        with mock.patch.object(settings.hardware, "run", run):
            self.assertEqual(settings.sound_part("sink"), (100, True))
            settings.set_sound("sink", level=400)
            settings.set_sound("source", muted=True)
        self.assertEqual(calls[-2:], [("pactl", "set-sink-volume", "@DEFAULT_SINK@", "100%"), ("pactl", "set-source-mute", "@DEFAULT_SOURCE@", "1")])

    def test_errors_are_told_in_words(self):
        error = Gio.DBusError.new_for_dbus_error("org.bluez.Error.AuthenticationRejected", "x")
        self.assertEqual(settings.explain(error), "The other device refused.")
        self.assertEqual(settings.explain(settings.Problem("This.")), "This.")
        self.assertEqual(settings.explain(subprocess.TimeoutExpired("x", 1)), "There was no answer in time.")


class ConversationTest(unittest.TestCase):
    """The whole helper, as the shell talks to it."""

    def setUp(self):
        with mock.patch.object(settings, "Bus", side_effect=GLib.Error("none")), mock.patch.object(settings, "log"):
            self.settings = settings.Settings(io.StringIO())
        self.addCleanup(self.settings.pool.shutdown)
        self.enterContext(contextlib.redirect_stderr(io.StringIO()))

    def events(self, amount):
        end = time.monotonic() + 10
        while time.monotonic() < end:
            lines = self.settings.out.getvalue().splitlines()
            if len(lines) >= amount:
                break
            time.sleep(0.01)
        return [json.loads(line) for line in lines]

    def test_only_what_is_on_screen_is_read_and_only_news_is_told(self):
        reads = []
        self.settings.readers = {name: lambda name=name: reads.append(name) or {"n": 1} for name in self.settings.readers}
        self.settings.show("battery")
        self.assertEqual(self.events(1), [{"event": "part", "name": "battery", "value": {"n": 1}}])
        self.settings.due.clear()
        self.settings.tick()
        end = time.monotonic() + 10
        while len(reads) < 2 and time.monotonic() < end:
            time.sleep(0.01)
        self.assertEqual(reads, ["battery", "battery"])
        self.assertEqual(len(self.events(1)), 1)

    def test_a_part_that_fails_is_told_as_unknown(self):
        self.settings.readers["about"] = lambda: 1 / 0
        self.settings.show("about")
        self.assertEqual(self.events(1)[0]["value"], None)

    def test_requests_are_answered_and_passwords_are_not_repeated(self):
        for request in ({"do": "nothing"}, {"do": "wifi-join", "id": "4f", "password": "correct horse"}, {"do": "wifi-switch", "value": True},
                        {"do": "account-email", "address": "a@example.org", "password": "correct horse", "imap": "x y", "smtp": ""}):
            self.settings.carry_out(request)
        events = self.events(4)
        self.assertEqual([(one["event"], one["do"]) for one in events],
                         [("failed", "nothing"), ("failed", "wifi-join"), ("failed", "wifi-switch"), ("failed", "account-email")])
        self.assertNotIn("horse", self.settings.out.getvalue() + sys.stderr.getvalue())

    def test_a_slider_ends_where_the_finger_did(self):
        levels = []
        with mock.patch.object(settings.hardware, "brightness", lambda value: levels.append(value) or time.sleep(0.01)):
            for level in range(1, 50):
                self.settings.take({"do": "brightness", "value": level})
            self.settings.pool.shutdown(wait=True)
        self.assertEqual(levels[-1], "49")
        self.assertLess(len(levels), 49)


def stand_ins():
    address = os.environ["DBUS_SYSTEM_BUS_ADDRESS"]
    network, _blue, _modem = Network(address, 2), Blue(address, 1), Modem(address)
    network.Update = None
    profile = network.keep({"connection": {"id": "Library", "type": "802-11-wireless"}, "802-11-wireless": {"ssid": b"Library"}})
    network.ActivateConnection(None, profile, DEVICE, f"{settings.NETWORK}/AccessPoint/3")
    print("ready", flush=True)
    GLib.MainLoop().run()


if __name__ == "__main__":
    stand_ins() if sys.argv[1:] == ["stand-ins"] else unittest.main()
