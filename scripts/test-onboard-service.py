import contextlib
import io
from pathlib import Path
import re
import sys
import types
import unittest
from unittest.mock import Mock, patch

ROOT = Path(__file__).resolve().parents[1]
SOURCE = (ROOT / "src/onboard.rs").read_text()
SCRIPT = re.search(r'r#"(import dbus, sys, time\n.*?)\n"#,', SOURCE, re.S).group(1)


class DBusError(Exception):
    def __init__(self, name):
        self.name = name

    def get_dbus_name(self):
        return self.name


class KeyboardServiceTests(unittest.TestCase):
    def lookup(self, names, owners, properties, registered=None):
        bus = Mock()
        bus.list_names.side_effect = names
        bus.get_name_owner.return_value = registered
        bus.get_object.side_effect = lambda name, path, **kwargs: name
        registry = Mock()
        registry.GetConnectionUnixProcessID.side_effect = lambda name: owners[name]
        keyboard = Mock()
        current = []

        def interface(name, kind):
            if kind == "org.freedesktop.DBus":
                return registry
            current[:] = [name]
            return keyboard

        def get_property(*args, **kwargs):
            result = properties[current[0]]
            if isinstance(result, Exception):
                raise result
            return result

        keyboard.Get.side_effect = get_property
        dbus = types.SimpleNamespace(
            SessionBus=lambda: bus, Interface=interface,
            exceptions=types.SimpleNamespace(DBusException=DBusError),
        )
        output = io.StringIO()
        with patch.dict(sys.modules, dbus=dbus), patch.object(sys, "argv", ["lookup", "42"]), \
                patch("time.sleep"), contextlib.redirect_stdout(output):
            with self.assertRaises(SystemExit) as exited:
                exec(compile(SCRIPT, "onboard-service", "exec"), {})
            self.assertEqual(exited.exception.code, 0)
        return output.getvalue().strip()

    def test_selects_exported_keyboard_not_first_connection_with_same_pid(self):
        self.assertEqual(self.lookup(
            [["org.onboard.Onboard", ":1.1", ":1.2", ":1.3"]],
            {":1.1": 7, ":1.2": 42, ":1.3": 42},
            {":1.2": DBusError("org.freedesktop.DBus.Error.UnknownMethod"), ":1.3": False},
        ), ":1.3")

    def test_registered_owner_precedes_unresponsive_gtk_connection(self):
        self.assertEqual(self.lookup(
            [[":1.2", ":1.3"]], {":1.2": 42, ":1.3": 42},
            {":1.2": AssertionError("Unexpected GTK query"), ":1.3": False},
            registered=":1.3"), ":1.3")

    def test_unresponsive_connection_does_not_hide_second_instance(self):
        self.assertEqual(self.lookup(
            [[":1.1", ":1.2", ":1.3"]], {":1.1": 7, ":1.2": 42, ":1.3": 42},
            {":1.2": DBusError("org.freedesktop.DBus.Error.NoReply"), ":1.3": True},
            registered=":1.1"), ":1.3")

    def test_retries_until_the_keyboard_connection_is_registered(self):
        self.assertEqual(self.lookup(
            [[":1.1"], [":1.1", ":1.2"]], {":1.1": 7, ":1.2": 42},
            {":1.2": True},
        ), ":1.2")

    def test_ignores_a_connection_that_disappears(self):
        self.assertEqual(self.lookup(
            [[":1.1", ":1.2"]], {":1.1": 42, ":1.2": 42},
            {":1.1": DBusError("org.freedesktop.DBus.Error.NameHasNoOwner"), ":1.2": False},
        ), ":1.2")

    def test_permission_errors_are_not_silently_skipped(self):
        with self.assertRaises(DBusError):
            self.lookup(
                [[":1.1"]], {":1.1": 42},
                {":1.1": DBusError("org.freedesktop.DBus.Error.AccessDenied")},
            )


if __name__ == "__main__":
    unittest.main()
