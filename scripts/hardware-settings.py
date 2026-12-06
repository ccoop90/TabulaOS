"""Unprivileged hardware settings: system services enforce authorization."""
import json
import getpass
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path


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


def text(value, label, limit=128):
    if not value or len(value.encode()) > limit or any(c in value for c in "\r\n\0"):
        raise ValueError(f"Invalid {label}.")
    return value


def wifi_connect(ssid, password):
    text(ssid, "network name", 32)
    if password:
        text(password, "Wi-Fi password", 64)
        if not (8 <= len(password) <= 63 or re.fullmatch(r"[0-9a-fA-F]{64}", password)):
            raise ValueError("WPA password needs 8-63 characters or 64 hexadecimal digits.")
    # An existing profile preserves WPA3/enterprise settings and saved credentials.
    profiles = run("nmcli", "-g", "UUID", "connection", "show").splitlines()
    for uuid in profiles:
        if run("nmcli", "-g", "connection.type", "connection", "show", uuid) != "802-11-wireless":
            continue
        if run("nmcli", "-g", "802-11-wireless.ssid", "connection", "show", uuid) == ssid:
            break
    else:
        if not password:
            return run("nmcli", "--wait", "30", "device", "wifi", "connect", ssid)
        security = run("nmcli", "-g", "SSID,SECURITY", "-e", "no",
                       "device", "wifi", "list", "--rescan", "yes")
        rows = [row[len(ssid) + 1:] for row in security.splitlines()
                if row.startswith(ssid + ":")]
        if not rows:
            raise RuntimeError("Network not found. Scan again or use a saved profile.")
        if not all(row in ("WPA2", "WPA1 WPA2", "WPA2 WPA3") for row in rows):
            raise RuntimeError("This network requires WPA3-only or enterprise setup; "
                               "use a provisioned NetworkManager profile.")
        import uuid as uuid_module
        uuid = str(uuid_module.uuid4())
        run("nmcli", "connection", "add", "type", "wifi", "ifname", "*",
            "con-name", "Mobile OS " + ssid, "connection.uuid", uuid,
            "ssid", ssid, "wifi-sec.key-mgmt", "wpa-psk", "wifi-sec.psk-flags", "2",
            "connection.permissions", "user:" + getpass.getuser(),
            "connection.autoconnect", "no")
    if not password:
        return run("nmcli", "--wait", "30", "connection", "up", "uuid", uuid)
    # The secret is neither a command-line argument nor saved in the shell's state.
    with tempfile.TemporaryDirectory(prefix="mobile-os-wifi-") as directory:
        path = Path(directory) / "secrets"
        descriptor = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        with os.fdopen(descriptor, "w", encoding="utf-8") as secrets:
            secrets.write("802-11-wireless-security.psk:" + password + "\n")
        return run("nmcli", "--wait", "30", "connection", "up", "uuid", uuid,
                   "passwd-file", str(path))


def brightness(value):
    amount = percent(value)
    devices = sorted(Path("/sys/class/backlight").glob("*"))
    if not devices:
        raise RuntimeError("No backlight driver is exposed by this kernel.")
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
    for device in devices:
        maximum = int((device / "max_brightness").read_text())
        if maximum <= 0:
            raise RuntimeError("Backlight driver reported an invalid maximum brightness.")
        # Never blank the only display through the brightness control.
        level = max(1, maximum * max(1, amount) // 100)
        run("busctl", "--system", "call", "org.freedesktop.login1", match[1],
            "org.freedesktop.login1.Session", "SetBrightness", "ssu",
            "backlight", device.name, str(level))
    return f"Brightness set to {max(1, amount)}%."


def status():
    sections = []
    queries = [
        ("Wi-Fi / network", ("nmcli", "-f", "DEVICE,TYPE,STATE,CONNECTION", "device")),
        ("Wi-Fi radio", ("nmcli", "radio", "wifi")),
        ("Bluetooth", ("bluetoothctl", "show")),
        ("Cellular / SIM", ("mmcli", "-L")),
        ("Audio", ("pactl", "get-sink-volume", "@DEFAULT_SINK@")),
        ("Speaker mute", ("pactl", "get-sink-mute", "@DEFAULT_SINK@")),
        ("Microphone mute", ("pactl", "get-source-mute", "@DEFAULT_SOURCE@")),
    ]
    for title, command in queries:
        try:
            detail = run(*command, timeout=8)
        except (RuntimeError, subprocess.TimeoutExpired) as error:
            detail = f"Unavailable: {error}"
        sections.append(f"{title}\n{detail}")
    for directory, title in [
        ("/sys/class/power_supply", "Battery / charger"),
        ("/sys/class/backlight", "Display backlight"),
        ("/sys/class/video4linux", "Camera devices"),
        ("/sys/bus/iio/devices", "Sensors"),
        ("/sys/bus/nfc/devices", "NFC"),
    ]:
        devices = sorted(Path(directory).glob("*"))
        details = []
        for device in devices:
            parts = [device.name]
            for field in ("type", "status", "capacity", "brightness", "max_brightness", "name"):
                if (device / field).is_file():
                    parts.append(f"{field}={(device / field).read_text().strip()}")
            details.append(" - ".join(parts))
        sections.append(title + "\n" + ("\n".join(details) or "No device exposed by the kernel."))
    sections.append("Hardware presence does not prove OnePlus driver support.\n"
                    "NFC, camera and sensors require device bring-up; no fake toggles are provided.")
    return "\n\n".join(sections)


def execute(action, value="", secret=""):
    if action == "refresh":
        return status()
    if action == "wifi-scan":
        devices = run("nmcli", "-t", "-f", "DEVICE,TYPE", "device").splitlines()
        if not any(row.endswith(":wifi") for row in devices):
            raise RuntimeError("No Wi-Fi adapter is exposed by this kernel.")
        return run("nmcli", "-f", "IN-USE,SSID,SIGNAL,SECURITY",
                   "device", "wifi", "list", "--rescan", "yes") or "No networks found."
    if action in ("wifi-on", "wifi-off"):
        return run("nmcli", "radio", "wifi", action.removeprefix("wifi-")) or "Wi-Fi request accepted."
    if action == "wifi-connect":
        return wifi_connect(value, secret)
    if action == "wifi-disconnect":
        devices = run("nmcli", "-t", "-f", "DEVICE,TYPE", "device").splitlines()
        wireless = [line.rsplit(":", 1)[0] for line in devices if line.endswith(":wifi")]
        if not wireless:
            raise RuntimeError("No Wi-Fi interface is available.")
        return "\n".join(run("nmcli", "device", "disconnect", device) for device in wireless)
    if action in ("bluetooth-on", "bluetooth-off"):
        return run("bluetoothctl", "power", action.removeprefix("bluetooth-"))
    if action == "bluetooth-scan":
        run("bluetoothctl", "--timeout", "10", "scan", "on", timeout=15)
        return run("bluetoothctl", "devices")
    if action in ("bluetooth-connect", "bluetooth-disconnect"):
        if not re.fullmatch(r"(?:[0-9A-Fa-f]{2}:){5}[0-9A-Fa-f]{2}", value):
            raise ValueError("Enter a Bluetooth device address from Scan.")
        return run("bluetoothctl", action.removeprefix("bluetooth-"), value)
    if action in ("cellular-on", "cellular-off"):
        return run("nmcli", "radio", "wwan", action.removeprefix("cellular-")) or "Cellular radio request accepted."
    if action == "cellular-connect":
        apn = text(value, "APN", 100)
        if not re.fullmatch(r"[A-Za-z0-9.-]+", apn):
            raise ValueError("APN must contain only letters, numbers, dots and hyphens.")
        name = "Mobile OS cellular"
        profiles = run("nmcli", "-g", "NAME", "connection", "show").splitlines()
        if name in profiles:
            run("nmcli", "connection", "modify", name, "gsm.apn", apn)
        else:
            run("nmcli", "connection", "add", "type", "gsm", "ifname", "*",
                "con-name", name, "apn", apn, "connection.autoconnect", "no",
                "connection.permissions", "user:" + getpass.getuser())
        return run("nmcli", "--wait", "30", "connection", "up", name)
    if action == "brightness":
        return brightness(value)
    if action == "volume":
        return run("pactl", "set-sink-volume", "@DEFAULT_SINK@", f"{percent(value)}%") or "Volume updated."
    if action in ("speaker-mute", "mic-mute"):
        target = "sink" if action == "speaker-mute" else "source"
        return run("pactl", f"set-{target}-mute", f"@DEFAULT_{target.upper()}@", "toggle") or "Mute toggled."
    raise ValueError("Unknown hardware setting.")


def main():
    try:
        request = json.load(sys.stdin)
        if not isinstance(request, dict) or not all(
                isinstance(request.get(key, ""), str) for key in ("action", "value", "secret")):
            raise ValueError("Invalid hardware request.")
        print(json.dumps({"summary": execute(request.get("action", ""),
                                            request.get("value", ""), request.get("secret", ""))}))
    except (ValueError, OSError, RuntimeError, subprocess.TimeoutExpired) as error:
        print(f"Hardware settings: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
