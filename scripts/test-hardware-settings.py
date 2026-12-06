import importlib.util
import io
import json
import subprocess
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
                ("cellular-connect", "apn; reboot", ""),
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

    def test_no_backlight_has_no_success_fallback(self):
        with patch.object(hardware.Path, "glob", return_value=[]):
            with self.assertRaisesRegex(RuntimeError, "No backlight driver"):
                hardware.execute("brightness", "50")

    def test_unknown_and_invalid_requests_are_rejected(self):
        with patch.object(hardware.sys, "stdin", io.StringIO(json.dumps({"action": 2}))), \
                patch.object(hardware.sys, "stderr", io.StringIO()) as errors:
            self.assertEqual(hardware.main(), 1)
            self.assertIn("Invalid", errors.getvalue())
        with self.assertRaises(ValueError):
            hardware.execute("unsupported")


if __name__ == "__main__":
    unittest.main()
