#!/usr/bin/python3
"""What Tabula Settings shows and changes. It runs only while Settings is on screen.

Requests and events are one JSON object per line. The shell names the page on screen, and this tells the
parts of it: what they are now and whenever they change. Passwords come in a request, go to the service that
keeps them, and are never printed, logged or given to a program as an argument.
"""
import base64
import imaplib
import importlib.util
import json
import os
import re
import smtplib
import ssl
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
import xml.etree.ElementTree
import zoneinfo
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import gi
gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib  # noqa: E402

spec = importlib.util.spec_from_file_location("hardware", Path(__file__).with_name("hardware-settings.py"))
hardware = importlib.util.module_from_spec(spec)
spec.loader.exec_module(hardware)
NM, MM, BLUEZ = hardware.NM, hardware.MM, hardware.BLUEZ

NETWORK = "/org/freedesktop/NetworkManager"
WIRELESS, POINT = NM + ".Device.Wireless", NM + ".AccessPoint"
PROFILE = NM + ".Settings.Connection"
PROPERTIES = "org.freedesktop.DBus.Properties"
MANAGED = "org.freedesktop.DBus.ObjectManager"
GOA = "org.gnome.OnlineAccounts"
GOA_MANAGER = "/org/gnome/OnlineAccounts/Manager"
ADAPTER, GADGET = BLUEZ + ".Adapter1", BLUEZ + ".Device1"
AGENT = "/org/tabula/settings/agent"
# What an access point says about how to sign in.
PSK, COMPANY, SAE, OWE = 0x100, 0x200 | 0x2000, 0x400, 0x800
PATIENCE = 40  # seconds for joining a network
NETWORK_SECONDS = 20
SUPPLY = Path("/sys/class/power_supply")
# Which parts each page has, with the seconds until they are read again.
PAGES = {
    "main": {"wifi": 4, "bluetooth": 4, "mobile": 4, "sound": 4, "display": 4, "battery": 10, "accounts": 10, "storage": 60},
    "wifi": {"wifi": 2},
    "bluetooth": {"bluetooth": 2},
    "mobile": {"mobile": 2},
    "sound": {"sound": 1},
    "display": {"display": 2},
    "battery": {"battery": 3},
    "accounts": {"accounts": 3},
    "storage": {"storage": 30, "folders": 300},
    "about": {"about": 30},
}
SCAN_EVERY = 12
GOA_SWITCHES = {"Mail": "Email", "Calendar": "Calendar", "Contacts": "Contacts"}
AGENT_XML = """<node><interface name="org.bluez.Agent1">
<method name="Release"/><method name="Cancel"/>
<method name="RequestPinCode"><arg direction="in" type="o"/><arg direction="out" type="s"/></method>
<method name="DisplayPinCode"><arg direction="in" type="o"/><arg direction="in" type="s"/></method>
<method name="RequestPasskey"><arg direction="in" type="o"/><arg direction="out" type="u"/></method>
<method name="DisplayPasskey"><arg direction="in" type="o"/><arg direction="in" type="u"/><arg direction="in" type="q"/></method>
<method name="RequestConfirmation"><arg direction="in" type="o"/><arg direction="in" type="u"/></method>
<method name="RequestAuthorization"><arg direction="in" type="o"/></method>
<method name="AuthorizeService"><arg direction="in" type="o"/><arg direction="in" type="s"/></method>
</interface></node>"""


class Problem(Exception):
    """Something to tell the user."""


def log(message):
    print(f"mobile-os-shell: Settings: {message}", file=sys.stderr, flush=True)


def explain(error):
    if isinstance(error, GLib.Error):
        name = Gio.DBusError.get_remote_error(error) or ""
        known = {
            "org.freedesktop.DBus.Error.ServiceUnknown": "This phone does not have that service running.",
            "org.freedesktop.DBus.Error.AccessDenied": "This is not allowed.",
            "org.bluez.Error.AuthenticationFailed": "The code was wrong, or the other device refused.",
            "org.bluez.Error.AuthenticationCanceled": "Pairing was given up.",
            "org.bluez.Error.AuthenticationRejected": "The other device refused.",
            "org.bluez.Error.AuthenticationTimeout": "The other device did not answer in time.",
            "org.bluez.Error.ConnectionAttemptFailed": "The device cannot be reached. Is it on and near?",
            "org.bluez.Error.NotReady": "Bluetooth is not ready yet.",
        }
        if name in known:
            return known[name]
        Gio.DBusError.strip_remote_error(error)
        return f"{error.message.rstrip('.')}."
    if isinstance(error, (Problem, RuntimeError, ValueError)) and str(error) and not isinstance(error, ssl.SSLError):
        return str(error)
    if isinstance(error, (TimeoutError, subprocess.TimeoutExpired)):
        return "There was no answer in time."
    return f"{type(error).__name__}." if not str(error) else str(error)


class Bus:
    """The calls to a message bus that are needed here, in plain Python values."""

    def __init__(self, kind):
        self.bus = Gio.bus_get_sync(kind, None)

    def call(self, service, path, interface, method, arguments=None, seconds=25, start=True):
        flags = Gio.DBusCallFlags.NONE if start else Gio.DBusCallFlags.NO_AUTO_START
        return self.bus.call_sync(service, path, interface, method, arguments, None, flags, int(seconds * 1000), None).unpack()

    def set(self, service, path, interface, name, value):
        self.call(service, path, PROPERTIES, "Set", GLib.Variant("(ssv)", (interface, name, value)))

    def objects(self, service, root):
        """Everything that a service has. Nothing, if it does not run."""
        try:
            return self.call(service, root, MANAGED, "GetManagedObjects", seconds=10, start=False)[0]
        except GLib.Error:
            return {}


# Wi-Fi

def security(point):
    """How to sign in at an access point: open, password, owe, company, or old."""
    offers = point.get("RsnFlags", 0) | point.get("WpaFlags", 0)
    if offers & (PSK | SAE):
        return "password"
    if offers & COMPANY:
        return "company"
    if offers & OWE:
        return "owe"
    return "old" if point.get("Flags", 0) & 1 else "open"


def quality(strength):
    return next(word for least, word in ((70, "Strong"), (45, "Good"), (25, "Weak"), (-1, "Very weak")) if strength > least)


class Wifi:
    def __init__(self, bus):
        self.bus = bus
        self.profiles = {}  # by path: the network's name in bytes, or None
        self.joining = None

    def objects(self):
        return self.bus.objects(NM, "/org/freedesktop")

    @staticmethod
    def device(objects):
        for path, one in sorted(objects.items()):
            if one.get(NM + ".Device", {}).get("DeviceType") == 2 and WIRELESS in one:
                return path, one
        raise Problem("This phone has no Wi-Fi right now.")

    def saved(self, objects):
        """The networks that are kept, by name."""
        paths = [path for path, one in objects.items() if PROFILE in one]
        self.profiles = {path: name for path, name in self.profiles.items() if path in paths}
        for path in paths:
            if path not in self.profiles:
                try:
                    settings = self.bus.call(NM, path, PROFILE, "GetSettings")[0]
                except GLib.Error:
                    continue
                wireless = settings.get("802-11-wireless", {})
                infrastructure = wireless.get("mode", "infrastructure") == "infrastructure"
                self.profiles[path] = bytes(wireless.get("ssid", [])) if infrastructure else None
        found = {}
        for path, name in self.profiles.items():
            if name:
                found.setdefault(name, []).append(path)
        return found

    def read(self):
        objects = self.objects()
        manager = objects.get(NETWORK, {}).get(NM, {})
        try:
            _, device = self.device(objects)
        except Problem:
            return {"there": False, "on": False, "networks": [], "state": ""}
        on = bool(manager.get("WirelessEnabled") and manager.get("WirelessHardwareEnabled", True))
        state = device[NM + ".Device"].get("State", 0)
        active = device[WIRELESS].get("ActiveAccessPoint", "/")
        kept = self.saved(objects)
        networks = {}
        for path in device[WIRELESS].get("AccessPoints", []) if on else []:
            point = objects.get(path, {}).get(POINT)
            name = bytes(point.get("Ssid", [])) if point else b""
            if not name.strip(b"\0"):
                continue
            one = networks.setdefault(name, {"strength": -1, "state": ""})
            if path == active:
                one["state"] = "connected" if state == 100 else "connecting"
            if point.get("Strength", 0) > one["strength"]:
                one.update(strength=point.get("Strength", 0), lock=security(point))
        for name in kept:
            networks.setdefault(name, {"strength": -1, "state": "", "lock": "password"})
        rows = [{"id": name.hex(), "name": name.decode(errors="replace"), "lock": one["lock"], "state": one["state"],
                 "near": one["strength"] >= 0, "saved": name in kept,
                 "quality": quality(one["strength"]) if one["strength"] >= 0 else ""} for name, one in networks.items()]
        order = {name.hex(): one["strength"] for name, one in networks.items()}
        rows.sort(key=lambda row: (row["state"] != "connected", not row["near"], not row["saved"],
                                   -(order[row["id"]] // 20), row["name"].lower()))
        words = "connected" if state == 100 else "connecting" if 40 <= state < 100 else "none"
        return {"there": True, "on": on, "state": words if on else "", "networks": rows, "address": self.address(objects, device) if on else ""}

    @staticmethod
    def address(objects, device):
        four = objects.get(device[NM + ".Device"].get("Ip4Config", "/"), {}).get(NM + ".IP4Config", {})
        return next((one["address"] for one in four.get("AddressData", [])), "")

    def scan(self):
        try:
            path, _ = self.device(self.objects())
            self.bus.call(NM, path, WIRELESS, "RequestScan", GLib.Variant("(a{sv})", ({},)))
        except (GLib.Error, Problem):
            pass  # It has just looked, or is off.

    def switch(self, on):
        self.bus.set(NM, NETWORK, NM, "WirelessEnabled", GLib.Variant("b", on))

    def leave(self):
        path, _ = self.device(self.objects())
        self.bus.call(NM, path, NM + ".Device", "Disconnect")

    def forget(self, name):
        for path in self.saved(self.objects()).get(name, []):
            self.bus.call(NM, path, PROFILE, "Delete")

    @staticmethod
    def check_password(password):
        if not (8 <= len(password.encode()) <= 63 or re.fullmatch(r"[0-9a-fA-F]{64}", password)):
            raise Problem("A Wi-Fi password has at least 8 letters.")

    def join(self, name, password="", hidden=False):
        """Joins a network and keeps it, so that the phone joins it by itself from then on."""
        if not name or len(name) > 32:
            raise Problem("This cannot be the name of a network.")
        objects = self.objects()
        device, about = self.device(objects)
        points = [(objects[path][POINT], path) for path in about[WIRELESS].get("AccessPoints", []) if path in objects and POINT in objects[path]]
        points = [(point, path) for point, path in points if bytes(point.get("Ssid", [])) == name]
        point, place = max(points, key=lambda one: one[0].get("Strength", 0), default=(None, "/"))
        lock = security(point) if point else "password" if password else "open"
        if lock == "company":
            raise Problem("This network asks for a user's name, as companies and schools do. Tabula cannot join it yet.")
        if lock == "old":
            raise Problem("This network uses a protection from before 2003 that anyone can break. Tabula does not join it.")
        known = self.saved(objects).get(name, [])
        if password:
            self.check_password(password)
        elif lock == "password" and not known:
            raise Problem("This network needs its password.")
        sign_in = None
        if lock == "password" and password:
            offers = point.get("RsnFlags", 0) | point.get("WpaFlags", 0) if point else PSK
            sign_in = {"key-mgmt": GLib.Variant("s", "wpa-psk" if offers & PSK else "sae"), "psk": GLib.Variant("s", password),
                       "psk-flags": GLib.Variant("u", 0)}
        elif lock == "owe":
            sign_in = {"key-mgmt": GLib.Variant("s", "owe")}
        if known:
            if sign_in:
                self.bus.call(NM, known[0], PROFILE, "Update", GLib.Variant("(a{sa{sv}})", (self.changed(known[0], sign_in),)))
            active = self.bus.call(NM, NETWORK, NM, "ActivateConnection", GLib.Variant("(ooo)", (known[0], device, place)))[0]
            new = None
        else:
            settings = {
                "connection": {"id": GLib.Variant("s", name.decode(errors="replace")), "type": GLib.Variant("s", "802-11-wireless"),
                               "autoconnect": GLib.Variant("b", True)},
                "802-11-wireless": {"ssid": GLib.Variant("ay", name), "mode": GLib.Variant("s", "infrastructure"),
                                    "hidden": GLib.Variant("b", hidden)},
                "ipv4": {"method": GLib.Variant("s", "auto")}, "ipv6": {"method": GLib.Variant("s", "auto")},
            }
            if sign_in:
                settings["802-11-wireless-security"] = sign_in
            new, active = self.bus.call(NM, NETWORK, NM, "AddAndActivateConnection",
                                        GLib.Variant("(a{sa{sv}}oo)", (settings, device, place)))
        problem = self.wait(device, active)
        if problem:
            if new:
                try:
                    self.bus.call(NM, new, PROFILE, "Delete")
                except GLib.Error as error:
                    log(f"a network that did not work is still kept: {error.message}")
            raise Problem(problem)

    def changed(self, path, sign_in):
        """The settings of a network with a new password."""
        reply = self.bus.bus.call_sync(NM, path, PROFILE, "GetSettings", None, None, Gio.DBusCallFlags.NONE, 10_000, None)
        sections = reply.get_child_value(0)
        settings = {}
        for index in range(sections.n_children()):
            section = sections.get_child_value(index)
            name, values = section.get_child_value(0).get_string(), section.get_child_value(1)
            settings[name] = {values.get_child_value(one).get_child_value(0).get_string():
                              values.get_child_value(one).get_child_value(1).get_variant() for one in range(values.n_children())}
        settings["802-11-wireless-security"] = sign_in
        return settings

    def wait(self, device, active):
        """Waits until the network is joined. Returns why it was not."""
        end = time.monotonic() + PATIENCE
        reason = 0
        while time.monotonic() < end:
            time.sleep(0.4)
            objects = self.objects()
            about = objects.get(device, {}).get(NM + ".Device", {})
            reason = (about.get("StateReason") or (0, 0))[1] or reason
            state = objects.get(active, {}).get(NM + ".Connection.Active", {}).get("State")
            if state == 2:
                return None
            if state in (None, 3, 4):
                if reason in (7, 8, 9, 10, 11):  # no secrets, or the one who asks for them gave up
                    return "The password does not fit."
                return "The network is out of reach." if reason == 53 else "The network could not be joined."
        return "The network does not answer."


# Bluetooth

class Bluetooth:
    def __init__(self, bus, ask):
        self.bus = bus
        self.ask = ask
        self.question = None
        self.agent = None
        self.looking = False

    def objects(self):
        return self.bus.objects(BLUEZ, "/")

    @staticmethod
    def adapter(objects):
        for path, one in sorted(objects.items()):
            if ADAPTER in one:
                return path, one[ADAPTER]
        raise Problem("This phone has no Bluetooth right now.")

    def read(self):
        objects = self.objects()
        try:
            _, adapter = self.adapter(objects)
        except Problem:
            return {"there": False, "on": False, "devices": []}
        devices = []
        for _, one in sorted(objects.items()):
            gadget = one.get(GADGET)
            if not gadget or not (gadget.get("Paired") or gadget.get("Name") and "RSSI" in gadget):
                continue
            battery = one.get(BLUEZ + ".Battery1", {}).get("Percentage")
            devices.append({"id": gadget["Address"], "name": gadget.get("Alias") or gadget["Address"], "kind": gadget.get("Icon", ""),
                            "paired": bool(gadget.get("Paired")), "connected": bool(gadget.get("Connected")),
                            "battery": battery})
        devices.sort(key=lambda one: (not one["connected"], not one["paired"], one["name"].lower()))
        return {"there": True, "on": bool(adapter.get("Powered")), "devices": devices if adapter.get("Powered") else [],
                "looking": bool(adapter.get("Discovering")), "name": adapter.get("Alias", "")}

    def switch(self, on):
        path, _ = self.adapter(self.objects())
        self.bus.set(BLUEZ, path, ADAPTER, "Powered", GLib.Variant("b", on))

    def look(self, on):
        """Looks for devices as long as the page is open."""
        try:
            path, adapter = self.adapter(self.objects())
            if on and adapter.get("Powered") and not self.looking:
                self.offer_agent()
                self.bus.call(BLUEZ, path, ADAPTER, "StartDiscovery")
                self.looking = True
            elif not on and self.looking:
                self.looking = False
                self.bus.call(BLUEZ, path, ADAPTER, "StopDiscovery")
        except (GLib.Error, Problem):
            self.looking = False

    def gadget(self, address):
        for path, one in self.objects().items():
            if one.get(GADGET, {}).get("Address") == address:
                return path, one[GADGET]
        raise Problem("This device is not near any more.")

    def connect(self, address):
        path, gadget = self.gadget(address)
        if not gadget.get("Paired"):
            self.offer_agent()
            self.bus.call(BLUEZ, path, GADGET, "Pair", seconds=90)
            self.bus.set(BLUEZ, path, GADGET, "Trusted", GLib.Variant("b", True))
        self.bus.call(BLUEZ, path, GADGET, "Connect", seconds=40)

    def disconnect(self, address):
        self.bus.call(BLUEZ, self.gadget(address)[0], GADGET, "Disconnect")

    def forget(self, address):
        path, _ = self.gadget(address)
        self.bus.call(BLUEZ, self.adapter(self.objects())[0], ADAPTER, "RemoveDevice", GLib.Variant("(o)", (path,)))

    def offer_agent(self):
        """Answers the questions of another device during pairing."""
        if self.agent is not None:
            return
        interface = Gio.DBusNodeInfo.new_for_xml(AGENT_XML).interfaces[0]
        self.agent = self.bus.bus.register_object(AGENT, interface, self.called, None, None)
        self.bus.call(BLUEZ, "/org/bluez", BLUEZ + ".AgentManager1", "RegisterAgent", GLib.Variant("(os)", (AGENT, "KeyboardDisplay")))
        self.bus.call(BLUEZ, "/org/bluez", BLUEZ + ".AgentManager1", "RequestDefaultAgent", GLib.Variant("(o)", (AGENT,)))

    def called(self, _bus, _sender, _path, _interface, method, arguments, invocation):
        arguments = arguments.unpack()
        if method in ("Cancel", "Release"):
            self.question = None
            self.ask(None)
            return invocation.return_value(None)
        name = self.objects().get(arguments[0], {}).get(GADGET, {}).get("Alias", "A device")
        code = f"{arguments[1]:06d}" if method in ("RequestConfirmation", "DisplayPasskey") else str(arguments[1]) if method == "DisplayPinCode" else ""
        kind = {"RequestPinCode": "enter", "RequestPasskey": "enter", "RequestConfirmation": "compare",
                "RequestAuthorization": "allow", "AuthorizeService": "allow"}.get(method, "show")
        if method == "AuthorizeService" and self.objects().get(arguments[0], {}).get(GADGET, {}).get("Trusted"):
            return invocation.return_value(None)
        self.ask({"kind": kind, "device": name, "code": code})
        if kind == "show":
            return invocation.return_value(None)
        self.question = (method, invocation)

    def answer(self, yes, code=""):
        question, self.question = self.question, None
        self.ask(None)
        if not question:
            return
        method, invocation = question
        if yes and method == "RequestPasskey" and not re.fullmatch(r"\d{1,6}", code):
            yes = False
        if not yes:
            return invocation.return_dbus_error("org.bluez.Error.Rejected", "Refused.")
        invocation.return_value({"RequestPinCode": GLib.Variant("(s)", (code[:16],)),
                                 "RequestPasskey": GLib.Variant("(u)", (int(code or 0),))}.get(method))


# The smaller parts

def read_mobile(bus):
    import socket
    objects = bus.objects(MM, "/org/freedesktop/ModemManager1")
    modem = next((one[MM + ".Modem"] for _, one in sorted(objects.items()) if MM + ".Modem" in one), None)
    carrier = next((one[MM + ".Modem.Modem3gpp"] for _, one in sorted(objects.items()) if MM + ".Modem.Modem3gpp" in one), {})
    signal, registered = hardware.signal_text(modem)
    data = {}
    with socket.socket(socket.AF_UNIX) as link:
        link.settimeout(3)
        try:
            link.connect(hardware.MOBILE_DATA)
            with link.makefile("r") as lines:
                data = json.loads(lines.readline())
        except (OSError, ValueError):
            pass
    manager = bus.objects(NM, "/org/freedesktop").get(NETWORK, {}).get(NM, {})
    state = data.get("state", "off")
    return {"there": modem is not None, "signal": signal, "registered": registered,
            "carrier": carrier.get("OperatorName", "") if registered else "",
            "roaming": registered and carrier.get("RegistrationState") in (5, 7, 10),
            "radio": bool(manager.get("WwanEnabled", True)),
            "data_there": bool(data), "data": bool(data.get("on")), "apn": data.get("apn", ""),
            "data_text": hardware.DATA_STATES.get(state, ("", ""))[1] + (data.get("problem", "") if state == "failed" else "")}


def sound_part(kind):
    level = re.search(r"(\d+)%", hardware.run("pactl", f"get-{kind}-volume", f"@DEFAULT_{kind.upper()}@", timeout=8))
    muted = hardware.run("pactl", f"get-{kind}-mute", f"@DEFAULT_{kind.upper()}@", timeout=8)
    return min(100, int(level[1])) if level else 0, muted.strip().endswith("yes")


def read_sound():
    parts = {}
    for name, kind in (("speaker", "sink"), ("microphone", "source")):
        try:
            level, muted = sound_part(kind)
            parts[name] = {"level": level, "muted": muted}
        except (RuntimeError, subprocess.TimeoutExpired):
            parts[name] = None
    return parts


def set_sound(kind, level=None, muted=None):
    target = f"@DEFAULT_{kind.upper()}@"
    if level is not None:
        hardware.run("pactl", f"set-{kind}-volume", target, f"{max(0, min(100, int(level)))}%", timeout=8)
    if muted is not None:
        hardware.run("pactl", f"set-{kind}-mute", target, "1" if muted else "0", timeout=8)


def read_display():
    for device in sorted(hardware.BACKLIGHTS.glob("*")):
        try:
            most = int((device / "max_brightness").read_text())
            return {"there": True, "level": max(1, round(int((device / "brightness").read_text()) * 100 / most))}
        except (OSError, ValueError, ZeroDivisionError):
            continue
    return {"there": False, "level": 0}


def read_battery(root=SUPPLY):
    for device in sorted(root.glob("*")):
        def value(name):
            try:
                return (device / name).read_text().strip()
            except OSError:
                return ""

        def number(name):
            return int(value(name)) if re.fullmatch(r"-?\d+", value(name)) else None

        if value("type") != "Battery" or value("scope") == "Device":
            continue
        full, design = number("charge_full"), number("charge_full_design")
        temperature, voltage, current = number("temp"), number("voltage_now"), number("current_now")
        return {
            "there": True, "level": number("capacity"), "status": value("status"), "health": value("health"),
            "warm": temperature / 10 if temperature is not None else None,
            "cycles": number("cycle_count"),
            "capacity": round(full * 100 / design) if full and design else None,
            # Small changes of what flows are no news.
            "watts": round(abs(voltage * current) / 1e12 * 2) / 2 if voltage and current is not None else None,
        }
    return {"there": False}


def read_storage():
    def room(path):
        about = os.statvfs(path)
        return {"free": about.f_bavail * about.f_frsize, "all": about.f_blocks * about.f_frsize}

    home = Path.home()
    parts = {"home": room(home), "system": room("/")}
    parts["one"] = home.stat().st_dev == os.stat("/").st_dev
    return parts


def weight(folder, other=()):
    """How much room a folder takes. Links are not followed, and other drives do not count."""
    total, drive = 0, os.stat(folder).st_dev
    for place, folders, files in os.walk(folder):
        folders[:] = [name for name in folders if os.path.join(place, name) not in other]
        for name in files:
            try:
                about = os.lstat(os.path.join(place, name))
            except OSError:
                continue
            if about.st_dev == drive:
                total += about.st_blocks * 512
    return total


def user_folders():
    found = {}
    for key, name in (("PICTURES", "Pictures"), ("VIDEOS", "Videos"), ("MUSIC", "Music"), ("DOCUMENTS", "Documents"), ("DOWNLOAD", "Downloads")):
        path = GLib.get_user_special_dir(getattr(GLib.UserDirectory, f"DIRECTORY_{key}")) or str(Path.home() / name)
        if os.path.isdir(path) and os.path.realpath(path) != os.path.realpath(Path.home()):
            found[name] = path
    return found


def read_folders():
    folders = user_folders()
    rows = [{"name": name, "bytes": weight(path)} for name, path in folders.items()]
    rows.append({"name": "Apps and the rest", "bytes": weight(Path.home(), set(folders.values()))})
    return rows


def read_about():
    def read(path):
        try:
            return Path(path).read_text(errors="replace").strip("\0\n ")
        except OSError:
            return ""

    base = re.search(r'^PRETTY_NAME="?([^"\n]+)', read("/etc/os-release"), re.M)
    memory = re.search(r"MemTotal:\s+(\d+)", read("/proc/meminfo"))
    model = read("/proc/device-tree/model") or read("/sys/class/dmi/id/product_name")
    return {"model": model, "system": base[1] if base else "", "kernel": os.uname().release, "processor": os.uname().machine,
            "cores": os.cpu_count(), "memory": int(memory[1]) * 1024 if memory else 0,
            "minutes": int(float(read("/proc/uptime").split()[0] or 0)) // 60}


# Accounts

def split_address(address):
    address = address.strip()
    if not re.fullmatch(r"[^\s@<>\"]+@[^\s@<>\"/]+\.[^\s@<>\"/.]+", address):
        raise Problem("This is not an email address.")
    name, _, domain = address.rpartition("@")
    return address, name, domain.lower()


def fetch(url, seconds=10):
    with urllib.request.urlopen(urllib.request.Request(url, headers={"User-Agent": "Tabula"}), timeout=seconds) as answer:
        return answer.read(200_000)


def read_autoconfig(text, address):
    """The servers in Mozilla's format, if they use encryption."""
    _, name, domain = split_address(address)
    found = {}
    root = xml.etree.ElementTree.fromstring(text)
    for tag, kind in (("incomingServer", "imap"), ("outgoingServer", "smtp")):
        servers = [one for one in root.iter(tag) if one.get("type") == kind and one.findtext("socketType") in ("SSL", "STARTTLS")]
        servers.sort(key=lambda one: one.findtext("socketType") != "SSL")
        if not servers:
            return None
        host, port = servers[0].findtext("hostname", ""), servers[0].findtext("port", "")
        if not re.fullmatch(r"[A-Za-z0-9.-]+", host) or not port.isdigit():
            return None
        user = servers[0].findtext("username") or "%EMAILADDRESS%"
        for sign, value in (("%EMAILADDRESS%", address), ("%EMAILLOCALPART%", name), ("%EMAILDOMAIN%", domain)):
            user = user.replace(sign, value)
        found[kind] = {"host": host, "port": int(port), "ssl": servers[0].findtext("socketType") == "SSL", "user": user}
    return found


def find_servers(address):
    """Where a provider's mail is. Only the part after the @ is told to anyone."""
    _, _, domain = split_address(address)
    quoted = urllib.parse.quote(domain)
    for url in (f"https://autoconfig.{quoted}/mail/config-v1.1.xml", f"https://autoconfig.thunderbird.net/v1.1/{quoted}"):
        try:
            found = read_autoconfig(fetch(url), address)
        except (OSError, ValueError, xml.etree.ElementTree.ParseError):
            continue
        if found:
            return found
    return None


def typed_server(text, kind, address):
    """A server that somebody has typed, as name or name:port."""
    host, _, port = text.strip().partition(":")
    if not re.fullmatch(r"[A-Za-z0-9.-]+", host) or port and not port.isdigit():
        raise Problem(f"“{text.strip()}” is not the name of a server.")
    secure = {"imap": 993, "smtp": 465}[kind]
    port = int(port or secure)
    return {"host": host, "port": port, "ssl": port == secure, "user": address}


def sign_in(server, kind, password):
    """Tries whether the password fits, before anything is kept."""
    context = ssl.create_default_context()
    host, port, user = server["host"], server["port"], server["user"]
    try:
        if kind == "imap":
            link = imaplib.IMAP4_SSL(host, port, ssl_context=context, timeout=NETWORK_SECONDS) if server["ssl"] else \
                imaplib.IMAP4(host, port, timeout=NETWORK_SECONDS)
            try:
                if not server["ssl"]:
                    link.starttls(context)
                if password.isascii():
                    link.login(user, password)
                else:
                    link.authenticate("PLAIN", lambda _: f"\0{user}\0{password}".encode())
            finally:
                link.shutdown()
        else:
            link = smtplib.SMTP_SSL(host, port, context=context, timeout=NETWORK_SECONDS) if server["ssl"] else \
                smtplib.SMTP(host, port, timeout=NETWORK_SECONDS)
            with link:
                if not server["ssl"]:
                    link.starttls(context=context)
                if password.isascii():
                    link.login(user, password)
                else:
                    link.ehlo_or_helo_if_needed()
                    code, text = link.docmd("AUTH", "PLAIN " + base64.b64encode(f"\0{user}\0{password}".encode()).decode())
                    if code != 235:
                        raise smtplib.SMTPAuthenticationError(code, text)
    except (imaplib.IMAP4.error, smtplib.SMTPAuthenticationError):
        raise Problem(f"{host} refuses the name or the password. Some providers want a password made for apps.") from None
    except ssl.SSLCertVerificationError:
        raise Problem(f"{host} cannot prove that it is the right server. Nothing was sent.") from None
    except (OSError, smtplib.SMTPException):
        raise Problem(f"{host} cannot be reached on port {port}.") from None


class Accounts:
    def __init__(self, bus):
        self.bus = bus

    def read(self):
        found = []
        objects = self.bus.call(GOA, "/org/gnome/OnlineAccounts", MANAGED, "GetManagedObjects")[0]
        for path, one in sorted(objects.items()):
            account = one.get(GOA + ".Account")
            if account:
                uses = [{"name": name, "label": label, "on": not account.get(name + "Disabled", True)}
                        for name, label in GOA_SWITCHES.items() if GOA + "." + name in one or account.get(name + "Disabled") is True]
                found.append({"id": account["Id"], "path": path, "provider": account.get("ProviderName", ""),
                              "name": account.get("PresentationIdentity", ""), "uses": uses,
                              "attention": bool(account.get("AttentionNeeded"))})
        return found

    def path(self, identifier):
        for account in self.read():
            if account["id"] == identifier:
                return account["path"]
        raise Problem("This account is not there any more.")

    def use(self, identifier, name, on):
        if name not in GOA_SWITCHES:
            raise Problem("There is no such switch.")
        self.bus.set(GOA, self.path(identifier), GOA + ".Account", name + "Disabled", GLib.Variant("b", not on))

    def remove(self, identifier):
        self.bus.call(GOA, self.path(identifier), GOA + ".Account", "Remove")

    def add(self, provider, identity, shown, secrets, details):
        if any(account["name"] == shown for account in self.read()):
            raise Problem("This account is set up already.")
        secrets = {name: GLib.Variant("s", value) for name, value in secrets.items()}
        self.bus.call(GOA, GOA_MANAGER, GOA + ".Manager", "AddAccount",
                      GLib.Variant("(sssa{sv}a{ss})", (provider, identity, shown, secrets, details)), seconds=120)

    def add_email(self, address, password, name="", imap="", smtp=""):
        """Returns False if nobody knows the servers, so that they have to be typed."""
        address, _, domain = split_address(address)
        if domain in ("gmail.com", "googlemail.com", "outlook.com", "hotmail.com", "live.com") and not imap:
            raise Problem("Google and Microsoft want to be signed in to on a page of their own. Go back and choose them there.")
        if not password:
            raise Problem("Type the password too.")
        if imap or smtp:
            servers = {"imap": typed_server(imap, "imap", address), "smtp": typed_server(smtp, "smtp", address)}
        else:
            servers = find_servers(address)
            if not servers:
                return False
        for kind, server in servers.items():
            sign_in(server, kind, password)

        def yes(value):
            return "true" if value else "false"

        details = {"Enabled": "true", "EmailAddress": address, "Name": name.strip()}
        for kind, normal in (("imap", (143, 993)), ("smtp", (587, 465))):
            server, title = servers[kind], kind.capitalize()
            host = server["host"] if server["port"] == normal[server["ssl"]] else f"{server['host']}:{server['port']}"
            details |= {title + "Host": host, title + "UserName": server["user"], title + "UseSsl": yes(server["ssl"]),
                        title + "UseTls": yes(not server["ssl"]), title + "AcceptSslErrors": "false"}
        details |= {"SmtpUseAuth": "true", "SmtpAuthLogin": "false", "SmtpAuthPlain": "true"}
        self.add("imap_smtp", address, address, {"imap-password": password, "smtp-password": password}, details)
        return True

    def add_nextcloud(self, server, user, password):
        server = server.strip().rstrip("/")
        server = server if "://" in server else "https://" + server
        parts = urllib.parse.urlsplit(server)
        if parts.scheme != "https" or not parts.hostname or parts.username:
            raise Problem("Type the address of the server, such as cloud.example.org. It has to offer https.")
        user = user.strip()
        if not user or not password or ":" in user:
            raise Problem("Type your name and the password too.")
        token = base64.b64encode(f"{user}:{password}".encode()).decode()
        request = urllib.request.Request(f"{server}/remote.php/webdav/", method="PROPFIND",
                                         headers={"Authorization": f"Basic {token}", "Depth": "0", "User-Agent": "Tabula"})
        try:
            with urllib.request.build_opener(Stay).open(request, timeout=NETWORK_SECONDS) as answer:
                if answer.status != 207:
                    raise Problem("This does not seem to be a Nextcloud server.")
        except urllib.error.HTTPError as error:
            raise Problem("The server refuses the name or the password." if error.code == 401
                          else "This does not seem to be a Nextcloud server.") from None
        except OSError:
            raise Problem(f"{parts.hostname} cannot be reached.") from None
        self.add("owncloud", user, f"{user}@{parts.netloc}", {"password": password},
                 {"Uri": server + "/", "CalendarEnabled": "true", "ContactsEnabled": "true", "FilesEnabled": "true",
                  "AcceptSslErrors": "false"})


class Stay(urllib.request.HTTPRedirectHandler):
    """A password is not carried on to another address."""

    def redirect_request(self, *_):
        return None


# The time zone

def data_folder():
    return Path(os.environ.get("MOBILE_OS_DATA_DIR") or
                Path(os.environ.get("XDG_DATA_HOME") or Path.home() / ".local/share") / "mobile-os-shell")


def find_zones(words):
    """Time zones with all of these words in their names."""
    words = words.lower().split()
    zones = [zone for zone in zoneinfo.available_timezones() if "/" in zone and not zone.startswith(("Etc/", "SystemV/", "US/", "Canada/", "Brazil/", "Mexico/", "Chile/"))]
    fitting = sorted(zone for zone in zones if all(word in zone.replace("_", " ").lower() for word in words))
    rows = []
    now = time.time()
    from datetime import datetime
    for zone in fitting[:200]:
        there = datetime.fromtimestamp(now, zoneinfo.ZoneInfo(zone))
        minutes = int(there.utcoffset().total_seconds()) // 60
        rows.append({"zone": zone, "minutes": minutes})
    return rows


def keep_zone(zone):
    """The next start uses it: os/virtual-phone/mobile-os-session.sh."""
    if zone not in zoneinfo.available_timezones():
        raise Problem("There is no such time zone.")
    folder = data_folder()
    new = folder / ".time-zone.new"
    new.write_text(zone + "\n")
    new.replace(folder / "time-zone")


def kept_zone():
    try:
        return (data_folder() / "time-zone").read_text().strip()
    except OSError:
        return ""


class Settings:
    def __init__(self, out=sys.stdout):
        self.out = out
        self.lock = threading.Lock()
        self.pool = ThreadPoolExecutor(8)
        self.page = None
        self.shown = {}
        self.due = {}
        self.reading = set()
        self.again = set()
        self.scanned = 0
        self.levels = {}  # the newest wish for each slider
        self.slider = threading.Lock()
        try:
            system = Bus(Gio.BusType.SYSTEM)
        except GLib.Error as error:
            log(f"no system bus: {error.message}")
            system = NoBus()
        try:
            session = Bus(Gio.BusType.SESSION)
        except GLib.Error as error:
            log(f"no session bus: {error.message}")
            session = NoBus()
        self.wifi = Wifi(system)
        self.bluetooth = Bluetooth(system, lambda question: self.emit(event="ask", ask=question))
        self.accounts = Accounts(session)
        self.readers = {"wifi": self.wifi.read, "bluetooth": self.bluetooth.read, "mobile": lambda: read_mobile(system),
                        "sound": read_sound, "display": read_display, "battery": read_battery, "storage": read_storage,
                        "folders": read_folders, "about": read_about, "accounts": self.accounts.read}

    def emit(self, **event):
        with self.lock:
            print(json.dumps(event), file=self.out, flush=True)

    def read(self, part):
        """Reads a part in a thread of its own, and tells it if it is news."""
        with self.lock:
            if part in self.reading:
                self.again.add(part)
                return
            self.reading.add(part)
        self.pool.submit(self.read_now, part)

    def read_now(self, part):
        while True:
            try:
                news = self.readers[part]()
            except Exception as error:  # Whatever fails, the other parts go on.
                log(f"{part}: {type(error).__name__}")
                news = None
            with self.lock:
                more = part in self.again
                self.again.discard(part)
                if not more:
                    self.reading.discard(part)
            if news != self.shown.get(part, self):
                self.shown[part] = news
                self.emit(event="part", name=part, value=news)
            if not more:
                return

    def tick(self):
        now = time.monotonic()
        for part, seconds in PAGES.get(self.page, {}).items():
            if now >= self.due.get(part, 0):
                self.due[part] = now + seconds
                self.read(part)
        if self.page == "wifi" and now - self.scanned > SCAN_EVERY:
            self.scanned = now
            self.pool.submit(self.wifi.scan)
        if self.page == "bluetooth" and not self.bluetooth.looking:
            self.pool.submit(self.bluetooth.look, True)
        return True

    def show(self, page):
        if page != self.page:
            if self.page == "bluetooth":
                self.pool.submit(self.bluetooth.look, False)
            self.page = page
            self.due = {}
        self.tick()

    def perform(self, request):
        """What takes time. Returns a sentence for the user, or nothing."""
        do, value = request["do"], request.get("value")
        name = bytes.fromhex(request["id"]) if do.startswith("wifi-") and "id" in request else b""
        if do == "wifi-switch":
            self.wifi.switch(bool(value))
        elif do == "wifi-join":
            self.wifi.join(name or request.get("name", "").strip().encode(), request.get("password", ""), not name)
        elif do == "wifi-leave":
            self.wifi.leave()
        elif do == "wifi-forget":
            self.wifi.forget(name)
        elif do == "bluetooth-switch":
            self.bluetooth.switch(bool(value))
        elif do == "bluetooth-connect":
            self.bluetooth.connect(request["id"])
        elif do == "bluetooth-disconnect":
            self.bluetooth.disconnect(request["id"])
        elif do == "bluetooth-forget":
            self.bluetooth.forget(request["id"])
        elif do == "radio":
            hardware.run("nmcli", "radio", "wwan", "on" if value else "off")
        elif do == "data":
            return hardware.mobile_data(bool(value), request.get("apn", ""))
        elif do in ("speaker-mute", "microphone-mute"):
            set_sound("sink" if do == "speaker-mute" else "source", muted=bool(value))
        elif do == "account-email":
            if not self.accounts.add_email(request["address"], request["password"], request.get("name", ""), request.get("imap", ""),
                                           request.get("smtp", "")):
                self.emit(event="servers")
                raise Problem("The servers of this provider are not known. Type them: the provider's help pages name them.")
        elif do == "account-nextcloud":
            self.accounts.add_nextcloud(request["server"], request["user"], request["password"])
        elif do == "account-use":
            self.accounts.use(request["id"], request["name"], bool(value))
        elif do == "account-remove":
            self.accounts.remove(request["id"])
        elif do == "zones":
            self.emit(event="zones", zones=find_zones(request.get("words", "")), kept=kept_zone())
        elif do == "zone":
            keep_zone(request["zone"])
            self.emit(event="zones", zones=find_zones(request.get("words", "")), kept=kept_zone())
        else:
            raise Problem("Settings does not know this.")

    def carry_out(self, request):
        do = request.get("do", "")
        try:
            self.emit(event="done", do=do, note=self.perform(request) or "")
        except Exception as error:
            problem = explain(error)
            log(f"{do}: {type(error).__name__}")
            self.emit(event="failed", do=do, note=problem)
        for part in PAGES.get(self.page, {}):
            if part not in ("folders", "storage", "about"):
                self.read(part)

    def level(self, do):
        """Follows a finger on a slider: only the newest wish counts."""
        with self.slider:
            value = self.levels.pop(do, None)
            if value is not None:
                self.set_level(do, value)

    def set_level(self, do, value):
        try:
            if do == "brightness":
                hardware.brightness(str(int(value)))
            else:
                set_sound("sink" if do == "speaker" else "source", level=value)
        except Exception as error:
            self.emit(event="failed", do=do, note=explain(error))

    def take(self, request):
        do = request.get("do")
        if do == "page":
            self.show(request.get("name"))
        elif do == "answer":
            self.bluetooth.answer(bool(request.get("yes")), str(request.get("code", "")))
        elif do in ("brightness", "speaker", "microphone"):
            self.levels[do] = request.get("value", 0)
            self.pool.submit(self.level, do)
        else:
            self.pool.submit(self.carry_out, request)
        return False

    def run(self):
        loop = GLib.MainLoop()

        def listen():
            for line in sys.stdin:
                try:
                    request = json.loads(line)
                except ValueError:
                    continue
                GLib.idle_add(self.take, request)
            GLib.idle_add(loop.quit)

        threading.Thread(target=listen, daemon=True).start()
        GLib.timeout_add(500, self.tick)
        loop.run()
        self.bluetooth.look(False)
        self.pool.shutdown(wait=False, cancel_futures=True)


class NoBus:
    bus = None

    def call(self, *_arguments, **_options):
        raise Problem("This phone does not have that service running.")

    set = call

    def objects(self, *_):
        return {}


if __name__ == "__main__":
    Settings().run()
