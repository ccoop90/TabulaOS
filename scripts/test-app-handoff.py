import importlib.util
import io
import itertools
import json
import os
from pathlib import Path
import socket
import tempfile
import unittest
from unittest.mock import Mock, patch

spec = importlib.util.spec_from_file_location(
    "host", Path(__file__).with_name("native-app-host.py")
)
host = importlib.util.module_from_spec(spec)
spec.loader.exec_module(host)


class AppHandoffTests(unittest.TestCase):
    def test_windowless_handoff_reports_at_the_exact_deadline_once(self):
        pending = {20: (float(host.APP_WINDOW_TIMEOUT), "GNOME Web", frozenset())}
        notify = Mock()
        host.expire_handoffs(pending, host.APP_WINDOW_TIMEOUT - 0.001, notify)
        notify.assert_not_called()
        host.expire_handoffs(pending, host.APP_WINDOW_TIMEOUT, notify)
        notify.assert_called_once_with("GNOME Web did not create a window within 180 seconds.")
        self.assertFalse(pending)
        host.expire_handoffs(pending, host.APP_WINDOW_TIMEOUT + 1, notify)
        self.assertEqual(notify.call_count, 1)

    def test_failed_auxiliary_launch_reports_once_without_aborting_caller(self):
        process = Mock(pid=20)
        process.poll.return_value = -5
        checked = set()
        notify = Mock()
        output = io.BytesIO(b"WebKit helper is missing")
        host.report_handoff_exit(process, "GNOME Web", output, checked, notify)
        notify.assert_called_once_with(
            "GNOME Web handoff failed (-5): WebKit helper is missing")
        host.report_handoff_exit(process, "GNOME Web", output, checked, notify)
        self.assertEqual(notify.call_count, 1)

    def test_running_and_successful_handoffs_do_not_report_errors(self):
        for status in (None, 0):
            process = Mock(pid=20)
            process.poll.return_value = status
            notify = Mock()
            host.report_handoff_exit(process, "GNOME Web", io.BytesIO(), set(), notify)
            notify.assert_not_called()

    def test_reused_single_window_client_is_brought_to_the_front(self):
        navigation = ["map", "browser"]
        owners = {"map": 10, "browser": 20}
        names = {10: "GNOME Maps", 20: "GNOME Web"}
        self.assertTrue(host.resume_client(navigation, owners, names, "GNOME Maps"))
        self.assertEqual(navigation, ["browser", "map"])
        self.assertFalse(host.resume_client(navigation, owners, names, "Chatty"))
        self.assertEqual(navigation, ["browser", "map"])

    def test_browser_handoff_opens_an_auxiliary_window_without_replacing_the_caller(self):
        uri = "https://example.com/?state=a%2Bb"
        self.assertEqual(
            host.handoff_command_for({"kind": "browser", "uri": uri}, Path("/tmp/profile")),
            ["epiphany", "--new-window", uri],
        )
        self.assertEqual(
            host.handoff_command_for({"kind": "email", "uri": "mailto:a@example.com"},
                                     Path("/tmp/profile")),
            ["geary", "mailto:a@example.com"],
        )

    def test_nested_handoffs_keep_the_callers_window_in_the_stack(self):
        names = {10: "Geary", 20: "GNOME Web"}
        owners = {"inbox": 10, "browser": 20, "composer": 10}
        self.assertEqual(host.navigation_activity(["inbox"], owners, names),
                         "Geary\nBack to Home")
        self.assertEqual(host.navigation_activity(["inbox", "browser"], owners, names),
                         "GNOME Web\nBack to Geary")
        self.assertEqual(host.navigation_activity(["inbox", "browser", "composer"], owners, names),
                         "Geary\nBack to GNOME Web")

    def test_web_and_mail_uris_keep_query_and_callback_bytes(self):
        for uri, kind in (
            ("https://example.com/auth?state=a%2Bb&redirect_uri=http%3A%2F%2F127.0.0.1%3A3210", "browser"),
            ("mailto:test@example.com?subject=Hello%20there", "email"),
            ("tel:+15550100", "calls"),
            ("sms:+15550100?body=Hello", "messages"),
            ("geo:51.5,-0.12", "maps"),
        ):
            self.assertEqual(host.app_open.request_for(uri), {"kind": kind, "uri": uri})

    def test_rejects_unknown_schemes_and_malformed_links(self):
        for uri in ("javascript:alert(1)", "https:", "file://remote/etc/passwd",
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

    def test_socket_accepts_request_and_reports_launch_errors(self):
        with tempfile.TemporaryDirectory() as directory, \
                patch.dict(os.environ, {"XDG_RUNTIME_DIR": directory}):
            server = host.AppHandoff()
            try:
                self.assertEqual(server.path.stat().st_mode & 0o777, 0o600)
                for request, failure in (
                    ({"kind": "browser", "uri": "https://example.com"}, False),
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
                    client.sendall(b'{"kind":"browser","uri":"https://example.com"}\n')
                    def fail(request):
                        raise RuntimeError("Browser is not installed.")
                    server.poll(fail)
                    self.assertIn("not installed", json.loads(client.recv(4096))["error"])
            finally:
                server.close()
            self.assertFalse(server.path.exists())

    def test_call_handoff_requires_confirmation(self):
        with tempfile.TemporaryDirectory() as directory, \
                patch.dict(os.environ, {"XDG_RUNTIME_DIR": directory}):
            server = host.AppHandoff()
            try:
                for confirmed in (False, True):
                    request = {"kind": "calls", "uri": "tel:+15550100"}
                    if confirmed:
                        request["confirmed"] = True
                    with socket.socket(socket.AF_UNIX) as client:
                        client.connect(str(server.path))
                        client.sendall(json.dumps(request).encode() + b"\n")
                        launched = []
                        server.poll(launched.append)
                        response = json.loads(client.recv(4096))
                        self.assertEqual(response.get("status") == "accepted", confirmed)
                        self.assertEqual(bool(launched), confirmed)
            finally:
                server.close()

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

    def test_contacts_service_activation_is_contained_and_waits_for_the_bus_name(self):
        self.assertEqual(host.app_open.request_for_service("org.gnome.Contacts"),
                         {"kind": "contacts", "service": "org.gnome.Contacts"})
        self.assertRaises(ValueError, host.app_open.request_for_service, "org.gnome.Calls")
        self.assertEqual(
            host.handoff_command_for({"kind": "contacts", "service": "org.gnome.Contacts"},
                                     Path("/tmp/profile")),
            ["gnome-contacts", "--gapplication-service"])
        self.assertEqual(host.client_command_for("contacts", Path("/tmp/profile")),
                         ["gnome-contacts"])
        with tempfile.TemporaryDirectory() as directory, \
                patch.dict(os.environ, {"XDG_RUNTIME_DIR": directory}):
            server = host.AppHandoff()
            try:
                for request, failure in (
                    ({"kind": "contacts", "service": "org.gnome.Contacts"}, False),
                    ({"kind": "browser", "service": "org.gnome.Contacts"}, True),
                    ({"kind": "contacts", "service": 5}, True),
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
            host.app_open.start_service("org.gnome.Contacts", lambda _: next(owners),
                                        lambda: next(times), lambda _: None)
        send.assert_called_once_with({"kind": "contacts", "service": "org.gnome.Contacts"})
        times = iter([0.0, host.app_open.SERVICE_START_TIMEOUT])
        with patch.object(host.app_open, "send_request"):
            self.assertRaises(RuntimeError, host.app_open.start_service, "org.gnome.Contacts",
                              lambda _: False, lambda: next(times), lambda _: None)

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


if __name__ == "__main__":
    unittest.main()
