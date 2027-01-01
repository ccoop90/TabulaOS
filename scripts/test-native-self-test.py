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

    def test_the_order_of_home_is_the_one_of_the_shell(self):
        shell = (PHONE.parents[1] / "src/main.rs").read_text()
        home = re.search(r"const HOME_APPS.*?= \[(.*?)\n\];", shell, re.S)[1]
        self.assertEqual(self_test.APPS, re.findall(r'^    \("([a-z]+)"', home, re.M))

    def test_a_wrong_name_is_skipped(self):
        opened = []
        with patch.multiple(self_test, Gdk=DEFAULT, Finger=DEFAULT, shell_window=DEFAULT,
                            check_processor=DEFAULT, check_panel=DEFAULT, check_network=DEFAULT,
                            go_home=DEFAULT, open_all_apps=Mock(return_value=0.0),
                            open_app=lambda _finger, app, _tap: opened.append(app)), \
                patch.dict(os.environ, TABULA_SELF_TEST="email,notes"):
            self_test.run()
        self.assertEqual(opened, ["notes"])
        self.assertTrue(any(line.startswith("email: SKIPPED") for line in self.reports))


if __name__ == "__main__":
    unittest.main()
