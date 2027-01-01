#!/usr/bin/env python3
"""Request an app handoff inside the currently active Mobile OS surface."""
import contextlib
import errno
import json
import os
from pathlib import Path
import socket
import stat
import struct
import sys
from urllib.parse import unquote, urlsplit

MAX_REQUEST_BYTES = 16384
# These kinds are opened by apps that are part of the shell. Courier fills in what the link says,
# and the user sends or calls.
SHELL_APPS = {"browser": "beacon", "calls": "courier", "messages": "courier", "email": "courier", "maps": "compass",
              "vision": "vision", "folio": "folio", "calendar": "chronos",
              "files": "citadel", "archive": "citadel"}
# Files are sent here by their MIME type, as mobile-os-open.desktop and mobileos-mimeapps.list say.
FILE_KINDS = {extension: kind for kind, extensions in {
    "pdf": ".pdf",
    "folio": ".md .markdown .txt",
    "text": ".csv",
    "vision": ".png .jpg .jpeg .webp .gif .bmp .mp4 .m4v .mov .webm .mkv .avi .3gp",
    "media": ".mp3 .ogg .oga .opus",
    "calendar": ".ics",
    "archive": ".zip .tar .gz .tgz .bz2 .xz .tbz2 .txz",
    "office": ".doc .docx .odt .rtf .xls .xlsx .ods .ppt .pptx .odp",
}.items() for extension in extensions.split()}


def runtime_socket(name):
    runtime = os.environ.get("XDG_RUNTIME_DIR")
    if not runtime:
        raise RuntimeError("The local session has no XDG_RUNTIME_DIR.")
    return Path(runtime) / name


def socket_path():
    selected = os.environ.get("MOBILE_OS_APP_SOCKET")
    return Path(selected) if selected else runtime_socket("mobile-os-app-open.sock")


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
        # Without a recipient, the user chooses one in Courier.
        if not parsed.path and not parsed.query.startswith("body="):
            raise ValueError("SMS links must include a recipient.")
        return {"kind": "messages", "uri": uri}
    if parsed.scheme in ("webcal", "webcals"):
        if not parsed.hostname:
            raise ValueError("Calendar links must include a hostname.")
        return {"kind": "calendar", "uri": uri}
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
        kind = FILE_KINDS.get(path.suffix.lower())
        if not kind:
            raise ValueError("No app is configured for this attachment type.")
        return {"kind": kind, "file": str(path)}
    raise ValueError("No contained app is configured for this URI scheme.")


# D-Bus services whose activation must start inside the active contained surface.
SERVICE_APPS = {"org.gnome.Settings": "online-accounts"}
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
    app = SHELL_APPS.get(value["kind"])
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as connection:
        connection.settimeout(5)
        connection.connect(str(runtime_socket(f"tabula-{app}.sock") if app else socket_path()))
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


def listen(path):
    """Opens a socket for requests from this user's programs."""
    server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    try:
        try:
            server.bind(str(path))
        except OSError as error:
            if error.errno != errno.EADDRINUSE or not is_abandoned(path):
                raise
            # A program that crashed or was killed cannot unlink its socket.
            path.unlink()
            server.bind(str(path))
        try:
            path.chmod(0o600)
            server.listen(4)
            server.setblocking(False)
        except OSError:
            path.unlink()
            raise
    except OSError:
        server.close()
        raise
    return server


def is_abandoned(path):
    if not stat.S_ISSOCK(path.lstat().st_mode):
        return False
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as probe:
        try:
            probe.connect(str(path))
        except ConnectionRefusedError:
            return True
    return False


def complain(error):
    # The log may lie on a full storage, and the next request must be answered all the same.
    with contextlib.suppress(OSError):
        print(f"Mobile OS app handoff: {error}", file=sys.stderr, flush=True)


def answer(server, accept):
    """Answers one waiting request, if there is one. `accept` raises what is wrong with it."""
    try:
        connection, _ = server.accept()
    except BlockingIOError:
        return
    with connection:
        connection.settimeout(1)
        try:
            _, uid, _ = struct.unpack("3i", connection.getsockopt(
                socket.SOL_SOCKET, socket.SO_PEERCRED, struct.calcsize("3i")))
            if uid != os.getuid():
                raise ValueError("App handoff belongs to a different user.")
            data = bytearray()
            while not data.endswith(b"\n"):
                chunk = connection.recv(4096)
                if not chunk or len(data) + len(chunk) > MAX_REQUEST_BYTES:
                    raise ValueError("Invalid app handoff request.")
                data.extend(chunk)
            request = json.loads(data)
            if not isinstance(request, dict):
                raise ValueError("App handoff must be an object.")
            accept(request)
            response = {"status": "accepted"}
        except (OSError, ValueError, RuntimeError) as error:
            complain(error)
            response = {"error": str(error)}
        try:
            connection.sendall(json.dumps(response).encode() + b"\n")
        except OSError as error:
            # Whoever asked did not wait for the answer.
            complain(error)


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
    if len(sys.argv) == 3 and sys.argv[1] in ("--service", "--client"):
        try:
            if sys.argv[1] == "--service":
                start_service(sys.argv[2])
            else:
                # The shell wants to see an app that a link has started inside another one.
                send_request({"kind": sys.argv[2]})
            return 0
        except (OSError, ValueError, RuntimeError) as error:
            complain(error)
            return 1
    try:
        if len(sys.argv) != 2:
            raise ValueError("Expected one app URI.")
        value = request_for(sys.argv[1])
        send_request(value)
        return 0
    except (OSError, ValueError, RuntimeError) as error:
        complain(error)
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
