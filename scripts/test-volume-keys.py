import importlib.util
import os
from pathlib import Path
import tempfile
import unittest
from unittest import mock

spec = importlib.util.spec_from_file_location("volume_keys", Path(__file__).with_name("volume-key-monitor.py"))
host = importlib.util.module_from_spec(spec)
spec.loader.exec_module(host)
UP, DOWN, POWER = {host.VOLUME_UP}, {host.VOLUME_DOWN}, {host.POWER}


class VolumeKeyTests(unittest.TestCase):
    def test_press_steps_once_and_holding_repeats(self):
        keys = host.VolumeKeys()
        self.assertEqual(keys.update(UP, 0), host.STEP)
        self.assertEqual(keys.update(UP, 0.4), 0)
        self.assertEqual(keys.update(UP, 0.46), host.STEP)
        self.assertEqual(keys.update(UP, 0.5), 0)
        self.assertEqual(keys.update(UP, 0.59), host.STEP)
        self.assertEqual(keys.update(set(), 0.6), 0)
        self.assertEqual(keys.update(DOWN, 0.61), -host.STEP)
        self.assertAlmostEqual(keys.timeout(0.61), host.HOLD_DELAY)

    def test_power_combination_never_changes_the_volume(self):
        keys = host.VolumeKeys()
        self.assertEqual(keys.update(POWER, 0), 0)
        self.assertEqual(keys.update(POWER | UP, 1), 0)
        self.assertEqual(keys.update(UP, 5), 0)
        self.assertEqual(keys.update(set(), 6), 0)
        self.assertEqual(keys.update(UP, 7), host.STEP)

    def test_both_volume_keys_cancel(self):
        keys = host.VolumeKeys()
        self.assertEqual(keys.update(UP, 0), host.STEP)
        self.assertEqual(keys.update(UP | DOWN, 1), 0)
        self.assertEqual(keys.update(DOWN, 2), 0)

    def test_finds_only_devices_with_the_keys(self):
        self.assertEqual(host.device_keys("4000000000000 0\n"), DOWN)
        self.assertEqual(host.device_keys("8000000000000 0\n"), UP)
        self.assertEqual(host.device_keys("10000000000000 0\n"), POWER)
        self.assertEqual(host.device_keys("40 0 0 0 0 30 400000000 0 c000000000000 0\n"), UP | DOWN)
        self.assertEqual(host.device_keys("2000000000000000\n"), set())
        self.assertEqual(host.device_keys("0\n"), set())

    def test_volume_is_limited_and_up_unmutes(self):
        calls = []

        def pactl(*arguments):
            calls.append(arguments)
            return f"Volume: front-left: 1 / {level}% / -1 dB, front-right: 1 / {level}% / -1 dB"

        with mock.patch.object(host, "pactl", pactl):
            level = 98
            self.assertEqual(host.change_volume(5), 100)
            self.assertIn(("set-sink-mute", host.SINK, "0"), calls)
            calls.clear()
            level = 3
            self.assertEqual(host.change_volume(-5), 0)
            self.assertEqual(calls[-1], ("set-sink-volume", host.SINK, "0%"))

    def test_reads_presses_and_recovers_from_a_lost_device(self):
        with tempfile.TemporaryDirectory() as root:
            for name, bits in (("event0", "4000000000000 0"), ("event7", "400 0 0 0 0 0")):
                caps = Path(root, "sys", name, "device/capabilities")
                caps.mkdir(parents=True)
                (caps / "key").write_text(bits)
            dev = Path(root, "dev")
            dev.mkdir()
            os.mkfifo(dev / "event0")
            os.mkfifo(dev / "event7")
            devices = host.Devices(Path(root, "sys"), dev)
            devices.scan()
            self.assertEqual(list(devices.files), ["event0"])
            writer = os.open(dev / "event0", os.O_WRONLY)
            event = host.EVENT.pack
            os.write(writer, event(0, 0, 1, host.VOLUME_DOWN, 1) + event(0, 0, 0, 0, 0)
                     + event(0, 0, 1, host.VOLUME_DOWN, 0))
            self.assertEqual(list(devices.read(1)), [DOWN, set()])
            os.write(writer, event(0, 0, 1, host.VOLUME_DOWN, 1) + event(0, 0, 0, 3, 0))
            self.assertEqual(list(devices.read(1)), [DOWN, set()])
            os.write(writer, event(0, 0, 1, host.VOLUME_DOWN, 1))
            self.assertEqual(list(devices.read(1)), [DOWN])
            os.close(writer)
            self.assertEqual(list(devices.read(1)), [set()])
            self.assertEqual(devices.files, {})


if __name__ == "__main__":
    unittest.main()
