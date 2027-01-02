import importlib.util
import os
from pathlib import Path
import re
import tempfile
import unittest
from unittest.mock import DEFAULT, Mock, patch

PHONE = Path(__file__).resolve().parents[1] / "os/oneplus12"
spec = importlib.util.spec_from_file_location("native_self_test", PHONE / "native-self-test.py")
self_test = importlib.util.module_from_spec(spec)
with patch.dict(os.environ):
    spec.loader.exec_module(self_test)


class SelfTestTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.reports = []
        fakes = patch.multiple(
            self_test, RESULTS=Path(folder.name) / "results",
            report=self.reports.append, settle=Mock(return_value=(None, 0.0)), save=DEFAULT)
        fakes.start()
        self.addCleanup(fakes.stop)

    def test_every_app_is_tapped_and_reported(self):
        finger = Mock()
        self_test.open_app(finger, "files", (1, 2))
        finger.tap.assert_called_once_with(1, 2)
        self.assertRegex(self.reports[0], "^files: built in, finished drawing after")

    def test_every_slate_of_home_but_remus_is_known(self):
        shell = (PHONE.parents[1] / "src/main.rs").read_text()
        slates = set(re.findall(r'\(ids!\(slate_\w+\), "\w+", "(\w+)"\)', shell))
        self.assertEqual(set(self_test.HOME), slates | {"notes"})
        # What is further down in the shell is further down here.
        order = [name for name, _ in sorted(self_test.HOME.items(), key=lambda one: (one[1][0], one[1][2], one[1][1]))]
        self.assertEqual(order, list(self_test.HOME))

    def test_home_is_scrolled_from_its_beginning(self):
        finger = Mock()
        self.assertEqual(self_test.show_app(finger, "courier"), (300, 1250))
        self.assertEqual([call.args for call in finger.drag.call_args_list], [(720, 1100, 2900)] * 3)
        self.assertEqual(self_test.show_app(finger, "files"), (300, 2760))
        self.assertEqual(finger.drag.call_args.args, (720, 2900, 1100))

    def test_a_wrong_name_is_skipped(self):
        opened = []
        with patch.multiple(self_test, Gdk=DEFAULT, Finger=DEFAULT, shell_window=DEFAULT,
                            check_processor=DEFAULT, check_panel=DEFAULT, check_network=DEFAULT,
                            go_home=DEFAULT, show_app=DEFAULT,
                            open_app=lambda _finger, app, _tap: opened.append(app)), \
                patch.dict(os.environ, TABULA_SELF_TEST="email,notes"):
            self_test.run()
        self.assertEqual(opened, ["notes"])
        self.assertTrue(any(line.startswith("email: SKIPPED") for line in self.reports))


if __name__ == "__main__":
    unittest.main()
