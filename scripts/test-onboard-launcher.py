import importlib.util
from pathlib import Path
import types
import unittest

PATH = Path(__file__).resolve().parents[1] / "os/keyboard/onboard-launcher.py"
spec = importlib.util.spec_from_file_location("onboard_launcher", PATH)
launcher = importlib.util.module_from_spec(spec)
spec.loader.exec_module(launcher)


class Sequence:
    def __init__(self, wrapper, touch):
        self.text = f"<Gdk.EventSequence object at {wrapper} (GdkEventSequence at {touch})>"

    def __str__(self):
        return self.text


class OnboardLauncherTests(unittest.TestCase):
    def test_release_matches_its_touch_when_the_python_object_moved(self):
        begin, end = Sequence("0x7f81766a50", "0x66"), Sequence("0x7f81766cf0", "0x66")
        self.assertNotEqual(str(begin), str(end))
        self.assertEqual(launcher.sequence_name(begin), launcher.sequence_name(end))
        self.assertNotEqual(launcher.sequence_name(begin),
                            launcher.sequence_name(Sequence("0x7f81766a50", "0x67")))

    def test_other_text_is_unchanged(self):
        self.assertEqual(launcher.sequence_name(12), "12")
        self.assertEqual(launcher.sequence_name("device"), "device")

    def test_fast_second_key_is_not_a_window_gesture(self):
        module = types.SimpleNamespace(TouchInput=type("TouchInput", (), {}))
        launcher.fix_touch_input(module)
        self.assertEqual(module.TouchInput.GESTURE_DETECTION_SPAN, 0)
        self.assertFalse(module.TouchInput.DELAY_SEQUENCE_BEGIN)
        self.assertIs(module.str, launcher.sequence_name)

    def test_a_press_that_slips_off_the_keys_ends_too(self):
        ended = []

        class KeyboardWidget:
            keyboard = types.SimpleNamespace(
                key_up=lambda key, view, sequence: ended.append((key, sequence.name)))

            def on_input_sequence_end(self, sequence):
                if sequence.active_key:
                    self.keyboard.key_up(sequence.active_key, self, sequence)

        launcher.fix_lost_release(types.SimpleNamespace(KeyboardWidget=KeyboardWidget))
        widget = KeyboardWidget()
        for name, key in (("on a key", "A"), ("beside the keys", None)):
            widget.on_input_sequence_end(types.SimpleNamespace(name=name, active_key=key))
        self.assertEqual(ended, [("A", "on a key"), (None, "beside the keys")])


if __name__ == "__main__":
    unittest.main()
