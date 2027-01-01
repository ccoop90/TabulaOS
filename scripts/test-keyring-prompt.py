import importlib.util
from pathlib import Path
import subprocess
import unittest
from unittest.mock import Mock, patch

PATH = Path(__file__).resolve().parents[1] / "os/oneplus12/native-keyring-prompt.py"
spec = importlib.util.spec_from_file_location("native_keyring_prompt", PATH)
prompt = importlib.util.module_from_spec(spec)
spec.loader.exec_module(prompt)
Touch = prompt.Gdk.EventType


class KeyringPromptTests(unittest.TestCase):
    def test_overlapping_fingers_each_type_once_when_they_land(self):
        typed = []
        a, b = Mock(), Mock()
        for button, kind in ((a, Touch.TOUCH_BEGIN), (b, Touch.TOUCH_BEGIN),
                             (a, Touch.TOUCH_UPDATE), (a, Touch.TOUCH_END),
                             (b, Touch.TOUCH_END)):
            # True keeps the button's own one-finger click handling out of it.
            self.assertTrue(prompt.on_touch(button, Mock(type=kind), typed.append))
        self.assertEqual(typed, [a, b])
        a.unset_state_flags.assert_called_once()

    def test_only_the_keyboard_itself_is_moved(self):
        names = {"11": "Tabula Keyboard\n", "12": "tabula keyboard\n"}

        def run(command, **_options):
            output = "11\n12\n" if command[1] == "search" else names[command[2]]
            return Mock(stdout=output)

        with patch.object(subprocess, "run", side_effect=run):
            self.assertEqual(prompt.keyboard_windows(), ["11"])

    def test_prompt_still_opens_without_a_keyboard_or_xdotool(self):
        with patch.object(subprocess, "run", side_effect=OSError("missing")), \
                patch("sys.stderr"):
            self.assertEqual(prompt.keyboard_windows(), [])


if __name__ == "__main__":
    unittest.main()
