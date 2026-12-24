#!/usr/bin/env python3
"""Request an app handoff inside the currently active Mobile OS surface."""
import json
import os
from pathlib import Path
import socket
import sys
from urllib.parse import unquote, urlsplit

MAX_REQUEST_BYTES = 16384


def socket_path():
    selected = os.environ.get("MOBILE_OS_APP_SOCKET")
    if selected:
        return Path(selected)
    runtime = os.environ.get("XDG_RUNTIME_DIR")
    if not runtime:
        raise RuntimeError("The local session has no XDG_RUNTIME_DIR.")
    return Path(runtime) / "mobile-os-app-open.sock"


def request_for(uri):
    if not uri or any(ord(character) < 32 for character in uri):
        raise ValueError("Empty or invalid app URI.")
    if Path(uri).is_absolute():
        uri = Path(uri).as_uri()
    parsed = urlsplit(uri)
    if parsed.scheme in ("http", "https"):
        if not parsed.hostname:
            raise ValueError("Web links must include a hostname.")
        return {"kind": "browser", "uri": uri}
    if parsed.scheme == "mailto":
        return {"kind": "email", "uri": uri}
    if parsed.scheme == "tel":
        number = unquote(parsed.path)
        if not number or any(character not in "+0123456789*#(). -" for character in number):
            raise ValueError("Unsupported telephone number.")
        return {"kind": "calls", "uri": uri}
    if parsed.scheme == "sms":
        if not parsed.path:
            raise ValueError("SMS links must include a recipient.")
        return {"kind": "messages", "uri": uri}
    if parsed.scheme == "geo":
        if not parsed.path:
            raise ValueError("Map links must include a location.")
        return {"kind": "maps", "uri": uri}
    if parsed.scheme == "file" and parsed.netloc in ("", "localhost"):
        path = Path(unquote(parsed.path)).resolve(strict=True)
        if path.is_dir():
            return {"kind": "files", "file": str(path)}
        if not path.is_file():
            raise ValueError("The requested attachment is not a regular file.")
        kinds = {
            ".pdf": "pdf", ".txt": "text", ".md": "text", ".csv": "text",
            ".png": "image", ".jpg": "image", ".jpeg": "image", ".webp": "image",
            ".gif": "image", ".mp4": "media", ".mp3": "media", ".ogg": "media",
            ".zip": "archive", ".tar": "archive", ".gz": "archive",
            ".doc": "office", ".docx": "office", ".odt": "office", ".rtf": "office",
            ".xls": "office", ".xlsx": "office", ".ods": "office",
            ".ppt": "office", ".pptx": "office", ".odp": "office",
        }
        kind = kinds.get(path.suffix.lower())
        if not kind:
            raise ValueError("No contained app is configured for this attachment type.")
        return {"kind": kind, "file": str(path)}
    raise ValueError("No contained app is configured for this URI scheme.")


# D-Bus services whose activation must start inside the active contained surface.
SERVICE_APPS = {"org.gnome.Contacts": "contacts", "org.gnome.Settings": "online-accounts"}
SERVICE_START_TIMEOUT = 30


def request_for_service(name):
    kind = SERVICE_APPS.get(name)
    if not kind:
        raise ValueError("No contained app is configured for this D-Bus service.")
    return {"kind": kind, "service": name}


def send_request(value):
    request = json.dumps(value).encode() + b"\n"
    if len(request) > MAX_REQUEST_BYTES:
        raise ValueError("The app URI is too long.")
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as connection:
        connection.settimeout(5)
        connection.connect(str(socket_path()))
        connection.sendall(request)
        response = bytearray()
        while not response.endswith(b"\n"):
            chunk = connection.recv(4096)
            if not chunk or len(response) + len(chunk) > MAX_REQUEST_BYTES:
                raise RuntimeError("Invalid app handoff response.")
            response.extend(chunk)
        result = json.loads(response)
        if result.get("error"):
            raise RuntimeError(result["error"])
        if result.get("status") != "accepted":
            raise RuntimeError("The app handoff was not accepted.")


def start_service(name, has_owner=None, clock=None, sleep=None):
    import time
    clock = clock or time.monotonic
    sleep = sleep or time.sleep
    if has_owner is None:
        from gi.repository import Gio, GLib
        bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)

        def has_owner(service):
            reply = bus.call_sync(
                "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus",
                "NameHasOwner", GLib.Variant("(s)", (service,)), None,
                Gio.DBusCallFlags.NONE, 5000, None)
            return reply.unpack()[0]
    send_request(request_for_service(name))
    # The bus daemon treats an early helper exit as a failed activation.
    deadline = clock() + SERVICE_START_TIMEOUT
    while clock() < deadline:
        if has_owner(name):
            return
        sleep(0.1)
    raise RuntimeError(f"{name} did not start within {SERVICE_START_TIMEOUT} seconds.")


def main():
    if len(sys.argv) == 3 and sys.argv[1] == "--service":
        try:
            start_service(sys.argv[2])
            return 0
        except (OSError, ValueError, RuntimeError) as error:
            print(f"Mobile OS service handoff: {error}", file=sys.stderr)
            return 1
    try:
        if len(sys.argv) != 2:
            raise ValueError("Expected one app URI.")
        value = request_for(sys.argv[1])
        if value["kind"] == "calls":
            import gi
            gi.require_version("Gtk", "3.0")
            from gi.repository import Gtk
            dialog = Gtk.MessageDialog(
                message_type=Gtk.MessageType.QUESTION, buttons=Gtk.ButtonsType.YES_NO,
                text="Place this phone call?",
            )
            dialog.format_secondary_text(unquote(urlsplit(value["uri"]).path))
            dialog.set_default_response(Gtk.ResponseType.NO)
            confirmed = dialog.run() == Gtk.ResponseType.YES
            dialog.destroy()
            if not confirmed:
                return 0
            value["confirmed"] = True
        send_request(value)
        return 0
    except (OSError, ValueError, RuntimeError) as error:
        print(f"Mobile OS app handoff: {error}", file=sys.stderr)
        import gi
        gi.require_version("Gtk", "3.0")
        from gi.repository import Gtk
        dialog = Gtk.MessageDialog(
            message_type=Gtk.MessageType.ERROR, buttons=Gtk.ButtonsType.CLOSE,
            text="Cannot open the requested app",
        )
        dialog.format_secondary_text(str(error))
        dialog.run()
        dialog.destroy()
        return 1


if __name__ == "__main__":
    sys.exit(main())
