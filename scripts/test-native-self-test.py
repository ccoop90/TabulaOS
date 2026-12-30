import importlib.util
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import DEFAULT, Mock, patch

PHONE = Path(__file__).resolve().parents[1] / "os/oneplus12"
spec = importlib.util.spec_from_file_location("native_self_test", PHONE / "native-self-test.py")
self_test = importlib.util.module_from_spec(spec)
with patch.dict(os.environ):
    spec.loader.exec_module(self_test)
NOTES = self_test.NOTES


class SelfTestTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.notes = Path(folder.name)
        self.reports = []
        fakes = patch.multiple(
            self_test, NOTES=self.notes, RESULTS=self.notes / "results", OPEN_SECONDS=0,
            report=self.reports.append, settle=Mock(return_value=(None, 0.0)), save=DEFAULT)
        fakes.start()
        self.addCleanup(fakes.stop)

    def test_an_app_is_open_when_the_shell_has_a_note_about_it(self):
        def tap(*place):
            (self.notes / "surface-7-maps.activity").write_text("GNOME Maps\nBack to Home")

        self_test.open_app(Mock(tap=tap), "maps", (0, 0))
        self_test.open_app(Mock(), "clock", (0, 0))
        self.assertRegex(self.reports[0], "^maps: window after")
        self.assertRegex(self.reports[1], "^clock: DID NOT OPEN")

    def test_the_notes_are_where_the_session_has_them(self):
        session = (PHONE / "native-session.sh").read_text()
        self.assertIn(f"\nruntime={NOTES}\n", session)
        self.assertIn('XDG_RUNTIME_DIR="$runtime"', session)

    def test_a_wrong_name_is_skipped_and_old_notes_are_removed(self):
        old = self.notes / "surface-1-clock.activity"
        old.write_text("GNOME Clocks\nBack to Home")
        opened = []
        with patch.multiple(self_test, Gdk=DEFAULT, Finger=DEFAULT, shell_window=DEFAULT,
                            check_processor=DEFAULT, check_panel=DEFAULT, check_network=DEFAULT,
                            go_home=DEFAULT, open_all_apps=Mock(return_value=0.0),
                            open_app=lambda _finger, app, _tap: opened.append((app, old.exists()))), \
                patch.dict(os.environ, TABULA_SELF_TEST="email,clock"):
            self_test.run()
        self.assertEqual(opened, [("clock", False)])
        self.assertTrue(any(line.startswith("email: SKIPPED") for line in self.reports))


if __name__ == "__main__":
    unittest.main()
