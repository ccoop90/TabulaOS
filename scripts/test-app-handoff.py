import contextlib
import importlib.util
import itertools
import json
import os
from pathlib import Path
import re
import socket
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest.mock import Mock, patch

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location(
    "host", Path(__file__).with_name("native-app-host.py")
)
host = importlib.util.module_from_spec(spec)
spec.loader.exec_module(host)


class AppHandoffTests(unittest.TestCase):
    def test_windowless_handoff_reports_at_the_exact_deadline_once(self):
        pending = {20: (float(host.APP_WINDOW_TIMEOUT), "Online accounts", frozenset())}
        notify = Mock()
        host.expire_handoffs(pending, host.APP_WINDOW_TIMEOUT - 0.001, notify)
        notify.assert_not_called()
        host.expire_handoffs(pending, host.APP_WINDOW_TIMEOUT, notify)
        notify.assert_called_once_with("Online accounts did not create a window within 180 seconds.")
        self.assertFalse(pending)
        host.expire_handoffs(pending, host.APP_WINDOW_TIMEOUT + 1, notify)
        self.assertEqual(notify.call_count, 1)

    def test_failed_auxiliary_launch_reports_once_without_aborting_caller(self):
        process = Mock(pid=20)
        process.poll.return_value = -5
        checked = set()
        notify = Mock()
        with tempfile.TemporaryFile("w+b", buffering=0) as output:
            output.write(b"WebKit helper is missing")
            host.report_handoff_exit(process, "Online accounts", output, checked, notify)
            notify.assert_called_once_with(
                "Online accounts handoff failed (-5): WebKit helper is missing")
            host.report_handoff_exit(process, "Online accounts", output, checked, notify)
        self.assertEqual(notify.call_count, 1)

    def test_running_and_successful_handoffs_do_not_report_errors(self):
        for status in (None, 0):
            process = Mock(pid=20)
            process.poll.return_value = status
            notify = Mock()
            host.report_handoff_exit(process, "Online accounts", None, set(), notify)
            notify.assert_not_called()

    def test_reused_single_window_client_is_brought_to_the_front(self):
        navigation = ["online-accounts", "pdf"]
        owners = {"online-accounts": 10, "pdf": 20}
        names = {10: "Online accounts", 20: "Document Reader"}
        self.assertTrue(host.resume_client(navigation, owners, names, "Online accounts"))
        self.assertEqual(navigation, ["pdf", "online-accounts"])
        self.assertFalse(host.resume_client(navigation, owners, names, "GNOME Calculator"))
        self.assertEqual(navigation, ["pdf", "online-accounts"])

    def test_a_file_is_an_argument_of_its_app(self):
        with tempfile.TemporaryDirectory() as directory:
            file = "/tmp/a file; $(touch bad).pdf"
            self.assertEqual(
                host.handoff_command_for({"kind": "pdf", "file": file}, Path(directory)), ["evince", file])

    def test_nested_handoffs_keep_the_callers_window_in_the_stack(self):
        names = {10: "Text Editor", 20: "Document Reader"}
        owners = {"text": 10, "pdf": 20, "event": 10}
        self.assertEqual(host.navigation_activity(["text"], owners, names),
                         "Text Editor\nBack to Home")
        self.assertEqual(host.navigation_activity(["text", "pdf"], owners, names),
                         "Document Reader\nBack to Text Editor")
        self.assertEqual(host.navigation_activity(["text", "pdf", "event"], owners, names),
                         "Text Editor\nBack to Document Reader")

    def test_web_and_mail_uris_keep_query_and_callback_bytes(self):
        for uri, kind in (
            ("https://example.com/auth?state=a%2Bb&redirect_uri=http%3A%2F%2F127.0.0.1%3A3210", "browser"),
            ("mailto:test@example.com?subject=Hello%20there", "email"),
            ("webcal://example.com/holidays.ics?lang=en", "calendar"),
            ("tel:+15550100", "calls"),
            ("sms:+15550100?body=Hello", "messages"),
            ("sms:?body=Meet%20me", "messages"),
            ("geo:51.5,-0.12", "maps"),
        ):
            self.assertEqual(host.app_open.request_for(uri), {"kind": kind, "uri": uri})

    def test_rejects_unknown_schemes_and_malformed_links(self):
        for uri in ("javascript:alert(1)", "https:", "sms:", "sms:?subject=x", "file://remote/etc/passwd",
                    "https://example.com\nx", ""):
            with self.subTest(uri=uri):
                self.assertRaises(ValueError, host.app_open.request_for, uri)

    def test_attachment_is_real_local_file_and_routes_without_shell(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "my notes; $(touch bad).pdf"
            path.touch()
            self.assertEqual(host.app_open.request_for(path.as_uri()),
                             {"kind": "pdf", "file": str(path)})
            self.assertEqual(host.app_open.request_for(str(path)),
                             {"kind": "pdf", "file": str(path)})
            self.assertEqual(host.app_open.request_for(Path(directory).as_uri()),
                             {"kind": "files", "file": str(Path(directory))})
            path.unlink()
            self.assertRaises(FileNotFoundError, host.app_open.request_for, path.as_uri())

    def test_notes_go_to_folio_and_tables_to_the_text_editor(self):
        with tempfile.TemporaryDirectory() as directory:
            for name, kind in (("a.md", "folio"), ("b.TXT", "folio"), ("c.markdown", "folio"), ("d.csv", "text")):
                path = Path(directory) / name
                path.touch()
                self.assertEqual(host.app_open.request_for(str(path)), {"kind": kind, "file": str(path)})
        self.assertEqual(host.app_open.SHELL_APPS["folio"], "folio")

    def test_folders_and_archives_go_to_citadel(self):
        with tempfile.TemporaryDirectory() as directory:
            for name in ("a.zip", "b.tar.gz", "c.TXZ", "d.bz2"):
                path = Path(directory) / name
                path.touch()
                self.assertEqual(host.app_open.request_for(str(path)), {"kind": "archive", "file": str(path)})
        self.assertEqual((host.app_open.SHELL_APPS["files"], host.app_open.SHELL_APPS["archive"]), ("citadel", "citadel"))

    def test_socket_accepts_request_and_reports_launch_errors(self):
        with tempfile.TemporaryDirectory() as directory, \
                patch.dict(os.environ, {"XDG_RUNTIME_DIR": directory}):
            document = Path(directory) / "a.pdf"
            document.touch()
            server = host.AppHandoff()
            try:
                self.assertEqual(server.path.stat().st_mode & 0o777, 0o600)
                for request, failure in (
                    ({"kind": "pdf", "file": str(document)}, False),
                    # Citadel, Compass and Beacon open these themselves.
                    ({"kind": "files", "file": directory}, True),
                    ({"kind": "maps", "uri": "geo:51.5,-0.12"}, True),
                    ({"kind": "browser", "uri": "https://example.com"}, True),
                    ({"kind": "email", "uri": "https://example.com"}, True),
                    ([], True),
                ):
                    with socket.socket(socket.AF_UNIX) as client:
                        client.connect(str(server.path))
                        client.sendall(json.dumps(request).encode() + b"\n")
                        accepted = []
                        server.poll(accepted.append)
                        response = json.loads(client.recv(4096))
                        self.assertEqual("error" in response, failure)
                        self.assertEqual(bool(accepted), not failure)
                with socket.socket(socket.AF_UNIX) as client:
                    client.connect(str(server.path))
                    client.sendall(json.dumps({"kind": "pdf", "file": str(document)}).encode() + b"\n")
                    def fail(request):
                        raise RuntimeError("Document Reader is not installed.")
                    server.poll(fail)
                    self.assertIn("not installed", json.loads(client.recv(4096))["error"])
            finally:
                server.close()
            self.assertFalse(server.path.exists())

    def test_calls_texts_and_email_are_left_to_courier(self):
        with tempfile.TemporaryDirectory() as directory, \
                patch.dict(os.environ, {"XDG_RUNTIME_DIR": directory}):
            server = host.AppHandoff()
            try:
                for uri in ("tel:+15550100", "sms:+15550100", "mailto:a@example.com"):
                    request = host.app_open.request_for(uri)
                    with socket.socket(socket.AF_UNIX) as client:
                        client.connect(str(server.path))
                        client.sendall(json.dumps(request).encode() + b"\n")
                        launched = []
                        server.poll(launched.append)
                        response = json.loads(client.recv(4096))
                        self.assertIn("Courier", response["error"])
                        self.assertEqual(launched, [])
            finally:
                server.close()

    def test_photos_and_videos_are_left_to_vision(self):
        with tempfile.TemporaryDirectory() as directory, \
                patch.dict(os.environ, {"XDG_RUNTIME_DIR": directory}):
            photo = Path(directory) / "a photo.JPG"
            photo.write_bytes(b"x")
            request = host.app_open.request_for(photo.as_uri())
            self.assertEqual(request, {"kind": "vision", "file": str(photo)})
            for suffix, kind in ((".mp4", "vision"), (".webm", "vision"), (".mp3", "media"),
                                 (".ics", "calendar")):
                path = photo.with_suffix(suffix)
                path.write_bytes(b"x")
                self.assertEqual(host.app_open.request_for(str(path))["kind"], kind)
            with socket.socket(socket.AF_UNIX) as vision:
                vision.bind(str(Path(directory) / "tabula-vision.sock"))
                vision.listen()
                vision.settimeout(5)
                received = []

                def accept():
                    client, _ = vision.accept()
                    with client:
                        received.append(json.loads(client.recv(4096)))
                        client.sendall(b'{"status":"accepted"}\n')
                thread = threading.Thread(target=accept)
                thread.start()
                host.app_open.send_request(request)
                thread.join(5)
                self.assertEqual(received, [request])

    def test_every_list_of_file_types_names_the_same_ones(self):
        folder = ROOT / "os/oneplus12"
        types = re.search(r"^MimeType=(.*);$", (folder / "mobile-os-open.desktop").read_text(), re.M)[1].split(";")
        defaults = re.findall(r"^(.+)=mobile-os-open\.desktop$",
                              (folder / "mobileos-mimeapps.list").read_text(), re.M)
        self.assertEqual(sorted(types), sorted(defaults))
        kinds = host.app_open.FILE_KINDS
        # Without the types that somebody has added for themselves.
        guess = "import sys; from gi.repository import Gio; " \
                "print(*(Gio.content_type_guess('file' + name, None)[0] for name in sys.argv[1:]), sep='\\n')"
        found = subprocess.run([sys.executable, "-c", guess, *kinds], capture_output=True, text=True, check=True,
                               env={**os.environ, "XDG_DATA_HOME": "/nonexistent"}).stdout.split()
        for extension, kind in zip(kinds, found, strict=True):
            with self.subTest(extension):
                self.assertIn(kind, types)
        library = re.search(r"fn kind_of.*?_ => None", (ROOT / "src/vision/library.rs").read_text(), re.S)[0]
        self.assertEqual({"." + name for name in re.findall(r'"(\w+)"', library)},
                         {extension for extension, kind in kinds.items() if kind == "vision"})

    def test_settings_service_activation_preserves_dbus_panel_arguments(self):
        request = {"kind": "online-accounts", "service": "org.gnome.Settings"}
        self.assertEqual(host.app_open.request_for_service("org.gnome.Settings"), request)
        self.assertEqual(host.handoff_command_for(request, Path("/tmp/profile")),
                         ["gnome-control-center", "--gapplication-service"])
        with patch.object(host.app_open, "send_request") as send:
            host.app_open.start_service("org.gnome.Settings", lambda _: True)
        send.assert_called_once_with(request)
        with tempfile.TemporaryDirectory() as directory, \
                patch.dict(os.environ, {"XDG_RUNTIME_DIR": directory}):
            server = host.AppHandoff()
            try:
                with socket.socket(socket.AF_UNIX) as client:
                    client.connect(str(server.path))
                    client.sendall(json.dumps(request).encode() + b"\n")
                    launched = []
                    server.poll(launched.append)
                    self.assertEqual(json.loads(client.recv(4096))["status"], "accepted")
                    self.assertEqual(launched, [request])
            finally:
                server.close()

    def test_settings_service_activation_is_contained_and_waits_for_the_bus_name(self):
        self.assertEqual(host.app_open.request_for_service("org.gnome.Settings"),
                         {"kind": "online-accounts", "service": "org.gnome.Settings"})
        self.assertRaises(ValueError, host.app_open.request_for_service, "org.gnome.Calls")
        self.assertEqual(
            host.handoff_command_for({"kind": "online-accounts", "service": "org.gnome.Settings"},
                                     Path("/tmp/profile")),
            ["gnome-control-center", "--gapplication-service"])
        self.assertEqual(host.client_command_for("online-accounts"),
                         ["gnome-control-center", "online-accounts"])
        with tempfile.TemporaryDirectory() as directory, \
                patch.dict(os.environ, {"XDG_RUNTIME_DIR": directory}):
            server = host.AppHandoff()
            try:
                for request, failure in (
                    ({"kind": "online-accounts", "service": "org.gnome.Settings"}, False),
                    ({"kind": "browser", "service": "org.gnome.Settings"}, True),
                    ({"kind": "online-accounts", "service": 5}, True),
                ):
                    with socket.socket(socket.AF_UNIX) as client:
                        client.connect(str(server.path))
                        client.sendall(json.dumps(request).encode() + b"\n")
                        launched = []
                        server.poll(launched.append)
                        self.assertEqual("error" in json.loads(client.recv(4096)), failure)
                        self.assertEqual(launched, [] if failure else [request])
            finally:
                server.close()
        owners = iter([False, False, True])
        times = itertools.count()
        with patch.object(host.app_open, "send_request") as send:
            host.app_open.start_service("org.gnome.Settings", lambda _: next(owners),
                                        lambda: next(times), lambda _: None)
        send.assert_called_once_with({"kind": "online-accounts", "service": "org.gnome.Settings"})
        times = iter([0.0, host.app_open.SERVICE_START_TIMEOUT])
        with patch.object(host.app_open, "send_request"):
            self.assertRaises(RuntimeError, host.app_open.start_service, "org.gnome.Settings",
                              lambda _: False, lambda: next(times), lambda _: None)

    def test_the_shell_can_ask_for_an_app_without_anything_to_open(self):
        self.assertEqual(host.handoff_command_for({"kind": "online-accounts"}, Path("/tmp/profile")),
                         ["gnome-control-center", "online-accounts"])
        with tempfile.TemporaryDirectory() as directory, \
                patch.dict(os.environ, {"XDG_RUNTIME_DIR": directory}):
            server = host.AppHandoff()
            try:
                for request, accepted in (({"kind": "online-accounts"}, True), ({"kind": "pdf"}, False),
                                          ({"kind": "email"}, False), ({"kind": "weather"}, False), ({"kind": []}, False),
                                          ({"kind": "online-accounts", "also": 1}, False), ({}, False)):
                    with socket.socket(socket.AF_UNIX) as client:
                        client.connect(str(server.path))
                        client.sendall(json.dumps(request).encode() + b"\n")
                        launched = []
                        server.poll(launched.append)
                        self.assertEqual("error" not in json.loads(client.recv(4096)), accepted)
                        self.assertEqual(launched, [request] if accepted else [])
            finally:
                server.close()
        with patch.object(host.app_open.sys, "argv", ["open", "--client", "online-accounts"]), \
                patch.object(host.app_open, "send_request") as send:
            self.assertEqual(host.app_open.main(), 0)
        send.assert_called_once_with({"kind": "online-accounts"})

    def test_existing_host_socket_is_not_overwritten(self):
        with tempfile.TemporaryDirectory() as directory, \
                patch.dict(os.environ, {"XDG_RUNTIME_DIR": directory}):
            server = host.AppHandoff()
            try:
                self.assertRaises(OSError, host.AppHandoff)
                self.assertTrue(server.path.exists())
            finally:
                server.close()

    def test_multiple_hosts_route_shared_handoff_to_foreground(self):
        with tempfile.TemporaryDirectory() as directory, \
                patch.dict(os.environ, {"XDG_RUNTIME_DIR": directory}):
            default = host.app_open.socket_path()
            first = host.AppHandoff(default.with_name("first.sock"))
            second = host.AppHandoff(default.with_name("second.sock"))
            try:
                first.activate()
                self.assertEqual(default.readlink(), first.path)
                second.activate()
                self.assertEqual(default.readlink(), second.path)
                first.close()
                self.assertEqual(default.readlink(), second.path)
                with patch.dict(os.environ, {"MOBILE_OS_APP_SOCKET": str(second.path)}):
                    self.assertEqual(host.app_open.socket_path(), second.path)
                with socket.socket(socket.AF_UNIX) as client:
                    client.connect(str(default))
            finally:
                if first.path.exists():
                    first.close()
                second.close()
            self.assertFalse(default.is_symlink())

    def test_socket_left_by_a_killed_host_is_replaced(self):
        with tempfile.TemporaryDirectory() as directory, \
                patch.dict(os.environ, {"XDG_RUNTIME_DIR": directory}):
            path = host.app_open.socket_path()
            abandoned = socket.socket(socket.AF_UNIX)
            abandoned.bind(str(path))
            abandoned.close()
            server = host.AppHandoff()
            try:
                with socket.socket(socket.AF_UNIX) as client:
                    client.connect(str(server.path))
            finally:
                server.close()
            path.write_text("not a socket")
            self.assertRaises(OSError, host.AppHandoff)
            self.assertEqual(path.read_text(), "not a socket")

    def test_nobody_waiting_for_the_answer_is_not_an_error(self):
        with tempfile.TemporaryDirectory() as directory, \
                patch.dict(os.environ, {"XDG_RUNTIME_DIR": directory}):
            document = Path(directory) / "a.pdf"
            document.touch()
            server = host.AppHandoff()
            try:
                with socket.socket(socket.AF_UNIX) as client:
                    client.connect(str(server.path))
                    client.sendall(json.dumps({"kind": "pdf", "file": str(document)}).encode() + b"\n")
                launched = []
                server.poll(launched.append)
                self.assertEqual(len(launched), 1)
            finally:
                server.close()

    def test_a_refused_request_is_answered_when_the_log_is_full(self):
        with tempfile.TemporaryDirectory() as directory, \
                patch.dict(os.environ, {"XDG_RUNTIME_DIR": directory}), \
                open("/dev/full", "w") as full, patch.object(host.app_open.sys, "stderr", full):
            server = host.AppHandoff()
            try:
                for hangs_up in False, True:
                    with socket.socket(socket.AF_UNIX) as client:
                        client.connect(str(server.path))
                        client.sendall(b'{"kind":"nothing"}\n')
                        if hangs_up:
                            client.close()
                        server.poll(self.fail)
                        if not hangs_up:
                            self.assertIn("error", json.loads(client.recv(4096)))
            finally:
                server.close()
                # What could not be written is tried again when the file is closed.
                with contextlib.suppress(OSError):
                    full.close()


class FakeScreen:
    """A program that is reading `pipe` has a window, which has the number of its process."""

    def __init__(self, pipe):
        self.pipe = str(pipe)
        self.mapped_windows = set()
        self.call = Mock(side_effect=self.called)
        self.watch_pointer = Mock()

    def windows(self, _x=None):
        children = " ".join(path.read_text() for path in Path("/proc/self/task").glob("*/children"))
        return [(hex(pid), pid) for pid in map(int, children.split()) if self.reads(pid)]

    def reads(self, pid):
        try:
            return any(os.readlink(one) == self.pipe for one in Path(f"/proc/{pid}/fd").iterdir())
        except OSError:  # It has ended, or is just doing something else.
            return False

    def called(self, name, *args):
        if name == "XMapWindow":
            self.mapped_windows.add(args[0])
        elif name == "XUnmapWindow":
            self.mapped_windows.discard(args[0])
        return 2 if name == "XCreateSimpleWindow" else 1

    def exists(self, window):
        return window < 3 or Path(f"/proc/{window}").exists()

    def mapped(self, window, include_unviewable=False):
        return window in self.mapped_windows and self.exists(window)

    def geometry(self, _window):
        return (0, 0, 480, 980)

    def transient_for(self, _window):
        return None

    def pointer_selections(self):
        return []


class RunningHostTests(unittest.TestCase):
    """The whole host, with pretend programs instead of apps and without a screen."""

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        self.stem = self.folder / "surface-1-app"
        self.file(".bounds").write_text("0,0,480,980")
        # An app runs until nobody holds the other end of this pipe any more.
        pipe = self.folder / "pipe"
        os.mkfifo(pipe)
        self.pipe = os.open(pipe, os.O_RDWR | os.O_CLOEXEC)
        self.app = ["cat", str(pipe)]
        self.screen = FakeScreen(pipe)
        self.text = self.folder / "list.csv"
        self.text.touch()
        self.document = self.folder / "book.pdf"
        self.document.touch()
        self.commands = {"online-accounts": self.app, "pdf": ["true"]}

        def contain(x, window, _container, _bounds):
            x.call("XMapWindow", int(window, 16))
            return int(window, 16)
        bus = Mock()
        bus.call_sync.return_value.unpack.return_value = ("unix:path=/nonexistent",)
        self.dialogs = Mock()
        for name, value in (
                ("XConnection", lambda: self.screen), ("window_list", self.screen.windows),
                ("parent_window", lambda: 1), ("contain_window", contain), ("Atspi", Mock()),
                ("activate_window", lambda *_: True), ("checked", Mock()), ("Gtk", self.dialogs),
                ("required_executables", lambda _: []), ("clear_ambient_capabilities", Mock()),
                ("client_command_for", lambda kind: list(self.commands[kind])),
                ("handoff_command_for", lambda request, _: list(self.commands[request["kind"]]))):
            self.replace(patch.object(host, name, value))
        self.replace(patch.object(host.Gio.DBusProxy, "new_for_bus_sync", return_value=bus))
        self.replace(patch.dict(os.environ, {"XDG_RUNTIME_DIR": str(self.folder)}))
        self.shared = self.folder / "mobile-os-app-open.sock"

    def replace(self, patcher):
        patcher.start()
        self.addCleanup(patcher.stop)

    def file(self, suffix):
        return self.stem.with_suffix(suffix)

    def start(self, kind="online-accounts"):
        self.replace(patch.object(host.sys, "argv", [
            "host", "--kind", kind, "--profile", str(self.folder / "profile"),
            "--geometry", str(self.file(".bounds"))]))
        self.thread = threading.Thread(target=host.main, daemon=True)
        self.thread.start()
        self.addCleanup(self.stop)
        self.until(self.screen.windows, "window")
        self.turns()

    def stop(self):
        os.close(self.pipe)
        self.thread.join(10)
        self.assertFalse(self.thread.is_alive())

    def until(self, wanted, what):
        deadline = time.monotonic() + 10
        while not wanted():
            self.assertTrue(self.thread.is_alive(), "the host ended")
            self.assertLess(time.monotonic(), deadline, f"no {what}")
            time.sleep(0.02)

    def title(self):
        activity = self.file(".activity")
        return activity.read_text() if activity.exists() else ""

    def turns(self, count=3):
        """Waits until the host has gone round a few times."""
        before = self.screen.call.call_args_list.count(unittest.mock.call("XFlush"))
        self.until(lambda: self.screen.call.call_args_list.count(
            unittest.mock.call("XFlush")) >= before + count, "progress")

    def link(self, uri=None):
        self.ask(host.app_open.request_for(uri or str(self.document)))

    def ask(self, request):
        with socket.socket(socket.AF_UNIX) as client:
            client.settimeout(5)
            client.connect(str(self.folder / "mobile-os-app-open-surface-1-app.sock"))
            client.sendall(json.dumps(request).encode() + b"\n")
            self.assertEqual(json.loads(client.recv(4096)), {"status": "accepted"})

    def test_a_link_for_an_app_that_is_open_elsewhere_is_left_to_the_shell(self):
        self.start()
        self.link()
        self.until(self.file(".show").exists, "request to the shell")
        self.assertEqual(self.file(".show").read_text(), "pdf")
        # The shell takes it once, and shows the document instead of this app.
        self.file(".show").unlink()
        with patch.object(host, "expire_handoffs") as expire:
            self.file(".hidden").touch()
            self.until(lambda: 2 not in self.screen.mapped_windows, "Home")
            self.turns()
            self.assertEqual(expire.call_args.args[0], {})
        self.assertFalse(self.file(".show").exists())
        self.dialogs.MessageDialog.assert_not_called()

    def test_a_link_that_opens_or_fails_here_is_not_for_the_shell(self):
        self.start()
        self.commands["pdf"] = self.app
        self.link()
        self.until(lambda: "Document Reader" in self.title(), "document")
        # This app now passes the next link to itself.
        self.commands["pdf"] = ["true"]
        self.link()
        self.turns()
        self.assertFalse(self.file(".show").exists())
        self.commands["text"] = ["false"]
        self.link(str(self.text))
        self.until(lambda: self.dialogs.MessageDialog.called, "error")
        self.assertFalse(self.file(".show").exists())

    def test_the_shell_finds_an_app_that_a_link_has_started_here(self):
        self.start()
        holds = self.file(".holds")
        self.until(holds.exists, "list of the apps")
        self.assertEqual(holds.read_text(), "")
        for kind, uri, name in (("pdf", str(self.document), "Document Reader"),
                                ("text", str(self.text), "Text Editor")):
            self.commands[kind] = self.app
            self.link(uri)
            self.until(lambda: name in self.title(), kind)
        self.assertEqual(holds.read_text(), "pdf\ntext")
        # The shell asks for the accounts, which are behind the text now. They are not started again.
        self.commands["online-accounts"] = ["false"]
        self.ask({"kind": "online-accounts"})
        self.until(lambda: self.title() == "Online accounts\nBack to Text Editor", "accounts in front")
        self.turns()
        self.dialogs.MessageDialog.assert_not_called()

    def test_an_app_can_start_hidden(self):
        self.file(".hidden").touch()
        self.start()
        self.assertNotIn(unittest.mock.call("XMapWindow", 2), self.screen.call.call_args_list)
        self.assertFalse(self.shared.is_symlink())  # Links still go to the app in front.
        self.file(".hidden").unlink()
        self.until(lambda: 2 in self.screen.mapped_windows, "app in front")
        self.assertTrue(self.shared.is_symlink())
        self.until(lambda: "Online accounts" in self.title(), "title")

    def test_a_full_storage_does_not_end_the_host(self):
        obstacles = [self.file(".activity.tmp"), self.file(".input.tmp")]
        for obstacle in obstacles:
            obstacle.mkdir()
        self.start()
        self.file(".hidden").touch()
        self.until(lambda: 2 not in self.screen.mapped_windows, "Home")
        self.file(".hidden").unlink()
        self.until(lambda: 2 in self.screen.mapped_windows, "app in front")
        for obstacle in obstacles:
            obstacle.rmdir()
        self.until(self.file(".activity").exists, "title")
        self.until(self.file(".input").exists, "keyboard state")


if __name__ == "__main__":
    unittest.main()
