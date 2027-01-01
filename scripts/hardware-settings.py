"""Follows the radios for Home: `hardware-settings.py watch`. Settings' helper borrows the rest."""
import json
import os
import re
import shutil
import socket
import subprocess
import sys
from pathlib import Path

NM, MM, BLUEZ = "org.freedesktop.NetworkManager", "org.freedesktop.ModemManager1", "org.bluez"
MODEM, CARRIER = MM + ".Modem", MM + ".Modem.Modem3gpp"
ADAPTER, PAIRED = BLUEZ + ".Adapter1", BLUEZ + ".Device1"
# Where each system service lists what it has, and the interfaces that matter to Home.
RADIO_SERVICES = {
    NM: ("/org/freedesktop", (NM, NM + ".Device")),
    MM: ("/org/freedesktop/ModemManager1", (MODEM, CARRIER)),
    BLUEZ: ("/", (ADAPTER, PAIRED)),
}

BACKLIGHTS = Path("/sys/class/backlight")
# The program that has the modem, os/oneplus12/modem/mobile_data.py, listens here.
MOBILE_DATA = "/run/tabula-data"
# So do the services of os/oneplus12/sensors and os/oneplus12/nfc.
SENSORS = "/run/tabula-sensors/link"
NFC = "/run/tabula-nfc/link"
MOBILE_DATA_PAUSE = 5000  # milliseconds until the next attempt to reach it
# Home's word for each state, and a sentence for Settings.
DATA_STATES = {
    "off": ("Off", "Mobile data is off."),
    "connecting": ("Connecting", "Mobile data is still connecting."),
    "connected": ("On", "Mobile data is on."),
    "wifi": ("Ready", "Mobile data is ready. The phone uses it when there is no Wi-Fi."),
    "roaming": ("Roaming", "Mobile data waits, because the phone is roaming."),
    "no service": ("No service", "Mobile data waits for the mobile network."),
    "failed": ("Failed", "Mobile data does not work: "),
}


def run(*args, input_text=None, timeout=40):
    if not shutil.which(args[0]):
        raise RuntimeError(f"{args[0]} is not installed.")
    result = subprocess.run(args, input=input_text, text=True, capture_output=True,
                            timeout=timeout, check=False, env={**os.environ, "LC_ALL": "C"})
    if result.returncode:
        raise RuntimeError(result.stderr.strip() or result.stdout.strip() or
                           f"{args[0]} failed ({result.returncode}).")
    return result.stdout.strip()


def percent(value):
    if not re.fullmatch(r"\d{1,3}", value) or not 0 <= int(value) <= 100:
        raise ValueError("Enter a percentage from 0 to 100.")
    return int(value)


def mobile_data(on, apn="", patience=20):
    """Switches the internet over the SIM card, and says how that went.

    Without an APN the last one stays. The word auto leaves the choice to the modem again.
    """
    if not re.fullmatch(r"[A-Za-z0-9._-]{0,100}", apn):
        raise ValueError("An APN has only letters, numbers, dots, hyphens and underscores.")
    with socket.socket(socket.AF_UNIX) as link, link.makefile("r") as lines:
        link.settimeout(patience)
        try:
            link.connect(MOBILE_DATA)
        except OSError:
            raise RuntimeError("Mobile data is not available, because the modem is not running.") from None
        apn = {"": json.loads(lines.readline())["apn"], "auto": ""}.get(apn.lower(), apn)
        wish = {"on": on, "apn": apn}
        link.sendall(json.dumps(wish).encode() + b"\n")
        news = {**wish, "state": "connecting"}
        try:
            for line in lines:
                news = json.loads(line)
                if news | wish == news and news["state"] != "connecting":
                    break
        except TimeoutError:
            pass
    summary = DATA_STATES[news["state"]][1]
    if news["state"] == "failed":
        raise RuntimeError(summary + news["problem"])
    return summary + (f" Its APN is {apn}." if on and apn else "")


def ask_device(place, words):
    """Sends words to one of the phone's own services and returns the first line of its answer, or ""."""
    with socket.socket(socket.AF_UNIX) as link:
        link.settimeout(3)
        try:
            link.connect(place)
            link.sendall(words.encode() + b"\n")
            with link.makefile("r") as lines:
                return lines.readline().strip()
        except OSError:
            return ""


def automatic_brightness(on=None):
    """Whether the brightness follows the light, or None on a phone that cannot do that."""
    answer = ask_device(SENSORS, "automatic" if on is None else f"automatic {'on' if on else 'off'}")
    return answer == "automatic on" if answer else None


def nfc(on=None):
    """Whether the phone looks for NFC tags, or None if it cannot."""
    try:
        answer = ask_device(NFC, "state")
        if on is not None and answer:
            with socket.socket(socket.AF_UNIX) as link, link.makefile("r") as lines:
                link.settimeout(3)
                link.connect(NFC)
                lines.readline()
                link.sendall(b"on\n" if on else b"off\n")
                answer = lines.readline()
        return bool(json.loads(answer)["on"]) if answer else None
    except (OSError, ValueError, KeyError):
        return None


def display_session():
    """What the login manager calls the session on the screen."""
    session = run("loginctl", "show-user", str(os.getuid()),
                  "-p", "Display", "--value")
    if not session:
        raise RuntimeError("No active local display session; brightness is unavailable.")
    object_path = run("busctl", "--system", "call", "org.freedesktop.login1",
                      "/org/freedesktop/login1", "org.freedesktop.login1.Manager",
                      "GetSession", "s", session)
    match = re.fullmatch(r'o "([^"]+)"', object_path)
    if not match:
        raise RuntimeError("Cannot resolve the active display session.")
    return match[1]


def brightness(value):
    # Never blank the only display through the brightness control.
    amount = max(1, percent(value))
    devices = sorted(BACKLIGHTS.glob("*"))
    if not devices:
        raise RuntimeError("No backlight driver is exposed by this kernel.")
    for device in devices:
        maximum = int((device / "max_brightness").read_text())
        if maximum <= 0:
            raise RuntimeError("Backlight driver reported an invalid maximum brightness.")
        level = str(max(1, maximum * amount // 100))
        if os.access(device / "brightness", os.W_OK):
            # The phone has no login manager. native-session.sh lets its user write here.
            (device / "brightness").write_text(level)
        else:
            run("busctl", "--system", "call", "org.freedesktop.login1", display_session(),
                "org.freedesktop.login1.Session", "SetBrightness", "ssu",
                "backlight", device.name, level)
    return f"Brightness set to {amount}%."


def signal_text(modem):
    """What the phone's mobile network is like now, and whether there is one."""
    if not modem:
        return "Modem off", False
    state = modem.get("State", 0)
    if state == -1:
        return "No SIM" if modem.get("StateFailedReason") == 2 else "Modem error", False
    if state == 2:
        return "SIM locked", False
    if state in (3, 4):
        return "Off", False
    if state in (6, 7):
        return "No service", False
    if state < 8:
        return "Starting", False
    technology = modem.get("AccessTechnologies", 0)
    for name, kinds in ("5G", 1 << 15), ("LTE", 0x34000), ("3G", 0x3FE0), ("2G", 0x1E):
        if technology & kinds:
            break
    else:
        name = ""
    quality = modem.get("SignalQuality", (0,))[0]  # 0 until it has been measured
    return " ".join(filter(None, (name, quality and f"{quality}%"))) or "Connected", True


def radio_status(objects, nfc=None, mobile=None):
    """For Home's Settings slate: a word or two for each radio, and whether it is on."""
    def every(interface):
        return [objects[path][interface] for path in sorted(objects) if interface in objects[path]]

    manager = next(iter(every(NM)), {})
    wifi = [one.get("State", 0) for one in every(NM + ".Device") if one.get("DeviceType") == 2]
    wifi_on = bool(wifi and manager.get("WirelessEnabled") and manager.get("WirelessHardwareEnabled"))
    if not wifi:
        wifi_text = "Unavailable"
    elif not wifi_on:
        wifi_text = "Off"
    elif 100 in wifi:
        wifi_text = "Connected"
    else:
        wifi_text = "Connecting" if any(40 <= one < 100 for one in wifi) else "No network"

    adapters = every(ADAPTER)
    bluetooth_on = any(one.get("Powered") for one in adapters)
    if not adapters:
        bluetooth_text = "Unavailable"
    elif not bluetooth_on:
        bluetooth_text = "Off"
    else:
        bluetooth_text = "Connected" if any(one.get("Connected") for one in every(PAIRED)) else "On"

    modem = next(iter(every(MODEM)), None)
    signal, registered = signal_text(modem)
    mobile_on = bool(modem and manager.get("WwanEnabled", True) and modem.get("State") not in (3, 4))
    state = (mobile or {}).get("state", "off")
    if registered and modem["State"] == 11:
        state = "connected"  # by ModemManager, on other phones
    roaming = registered and next(iter(every(CARRIER)), {}).get("RegistrationState") in (5, 7, 10)

    # There is no switch for it. As in GNOME, it means that every radio is off.
    airplane = bool(wifi or adapters or modem) and not (wifi_on or bluetooth_on or mobile_on)
    return {name: {"text": text, "on": on} for name, text, on in (
        ("wifi", wifi_text, wifi_text == "Connected"),
        ("signal", signal, registered),
        ("data", DATA_STATES[state][0], state in ("connected", "wifi")),
        ("roaming", "Yes" if roaming else "No", roaming),
        ("bluetooth", bluetooth_text, bluetooth_on),
        ("nfc", {None: "Unavailable", True: "On"}.get(nfc, "Off"), bool(nfc)),
        ("airplane", "On" if airplane else "Off", airplane),
    )}


def watch_radios():
    """Prints the state of the radios now and whenever it changes, until the shell has gone."""
    import gi
    gi.require_version("Gio", "2.0")
    from gi.repository import Gio, GLib

    objects = {}  # by service
    mobile, tags = {}, {}
    waiting = set()
    shown = None

    def report():
        nonlocal shown
        if len(objects) < len(RADIO_SERVICES):
            return  # At the start, one that has not answered yet would seem to be missing.
        status = radio_status({path: one for found in objects.values() for path, one in found.items()},
                              tags.get("on"), mobile)
        if status != shown:
            shown = status
            print(json.dumps(status), flush=True)

    def answered(bus, result, service):
        try:
            objects[service], = bus.call_finish(result).unpack()
        except GLib.Error:
            objects[service] = {}
        report()

    def ask(service):
        waiting.discard(service)
        # Starting a service that is not there is not the business of a status display.
        bus.call(service, RADIO_SERVICES[service][0], "org.freedesktop.DBus.ObjectManager",
                 "GetManagedObjects", None, None, Gio.DBusCallFlags.NO_AUTO_START, 10_000, None,
                 answered, service)
        return False

    def changed(service):
        if service not in waiting:  # One change often comes as several signals.
            waiting.add(service)
            GLib.timeout_add(200, ask, service)

    def gone(service):
        objects[service] = {}
        report()

    def listed(service, values):
        """InterfacesAdded has the new object's interfaces as keys, InterfacesRemoved in a list."""
        if any(interface in values[1] for interface in RADIO_SERVICES[service][1]):
            changed(service)

    def follow(place, state):
        """Keeps the state that a service of the phone tells over its socket, a line of JSON for each change."""
        link = socket.socket(socket.AF_UNIX)
        link.setblocking(False)
        try:
            link.connect(place)
        except OSError:  # The modem and NFC start later than Home, and other phones have none.
            return lose(link, place, state)
        GLib.io_add_watch(link.fileno(), GLib.PRIORITY_DEFAULT,
                          GLib.IOCondition.IN | GLib.IOCondition.HUP, hear, link, bytearray(), place, state)
        return False

    def lose(link, place, state):
        link.close()
        state.clear()
        report()
        GLib.timeout_add(MOBILE_DATA_PAUSE, follow, place, state)
        return False

    def hear(_fileno, _condition, link, unread, place, state):
        try:
            news = link.recv(65536)
        except OSError:
            news = b""
        if not news:
            return lose(link, place, state)
        unread += news
        *lines, unread[:] = unread.split(b"\n")
        for line in map(json.loads, lines):
            if "tag" in line:
                show_tag(line["tag"])
            else:
                state.update(line)
        report()
        return True

    session = None
    links = {}  # by the number of the notification that offers them

    def show_tag(tag):
        """Tells what a tag says. A link is opened only if the user taps the notification."""
        nonlocal session
        kind, content = tag["kind"], tag["content"]
        title = {"link": "NFC tag with a link", "text": "NFC tag"}.get(kind, "NFC tag without anything to show")
        actions = ["default", "Open"] if kind == "link" else []
        try:
            if session is None:
                session = Gio.bus_get_sync(Gio.BusType.SESSION, None)
                session.signal_subscribe("org.freedesktop.Notifications", "org.freedesktop.Notifications",
                                         "ActionInvoked", None, None, Gio.DBusSignalFlags.NONE,
                                         lambda *news: open_link(news[5][0]))
            number, = session.call_sync(
                "org.freedesktop.Notifications", "/org/freedesktop/Notifications", "org.freedesktop.Notifications",
                "Notify", GLib.Variant("(susssasa{sv}i)", ("Tabula", 0, "", title, GLib.markup_escape_text(content[:300]),
                                                           actions, {}, 15_000)), None, 0, 3000, None).unpack()
        except GLib.Error as error:
            print(f"Hardware settings: cannot show a tag: {error.message}", file=sys.stderr)
            return
        if actions:
            links[number] = content

    def open_link(number):
        link = links.pop(number, None)
        if link:
            subprocess.Popen([sys.executable, str(Path(__file__).with_name("native-app-open.py")), link],
                             stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, start_new_session=True)

    loop = GLib.MainLoop()
    GLib.io_add_watch(sys.stdin.fileno(), GLib.PRIORITY_DEFAULT,
                      GLib.IOCondition.IN | GLib.IOCondition.HUP, lambda *_: loop.quit())
    follow(MOBILE_DATA, mobile)
    follow(NFC, tags)
    try:
        bus = Gio.bus_get_sync(Gio.BusType.SYSTEM, None)
    except GLib.Error as error:
        print(f"Hardware settings: no system bus: {error.message}", file=sys.stderr)
        for service in RADIO_SERVICES:
            gone(service)
        loop.run()
        return
    for service, (_, interfaces) in RADIO_SERVICES.items():
        for interface in interfaces:
            bus.signal_subscribe(service, "org.freedesktop.DBus.Properties", "PropertiesChanged",
                                 None, interface, Gio.DBusSignalFlags.NONE,
                                 lambda *_, service=service: changed(service))
        bus.signal_subscribe(service, "org.freedesktop.DBus.ObjectManager", None, None, None,
                             Gio.DBusSignalFlags.NONE,
                             lambda _b, _s, _p, _i, _m, values, service=service:
                                 listed(service, values.unpack()))
        Gio.bus_watch_name_on_connection(bus, service, Gio.BusNameWatcherFlags.NONE,
                                         lambda *_, service=service: changed(service),
                                         lambda *_, service=service: gone(service))
    loop.run()


if __name__ == "__main__":
    sys.exit(watch_radios() if sys.argv[1:] == ["watch"] else "usage: hardware-settings.py watch")
