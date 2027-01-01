"""Runs native-hardware.sh with stand-ins for its programs, on files in a folder of its own."""
from pathlib import Path
import re
import subprocess
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / "os/oneplus12/native-hardware.sh"
CHIP = 5_000_000
OFFSET = 1_780_000_000


class NativeHardwareTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.phone = Path(temporary.name)
        self.saved = self.phone / "var/lib/tabula-clock"
        self.put("calls", "")
        self.put("sys/class/rtc/rtc0/since_epoch", f"{CHIP}\n")
        self.put("sys/module/firmware_class/parameters/path", ",\n")
        self.put("sys/class/power_supply/battery/capacity", "80\n")
        self.put("sys/class/remoteproc/remoteproc0/name", "adsp\n")
        for folder in ("var/lib", "var/log", "run", "vendor/firmware_mnt/image"):
            (self.phone / folder).mkdir(parents=True)
        for name in ("mount", "sleep", "udevadm", "install", "wpa_supplicant", "NetworkManager",
                     "pd-mapper", "../lib/systemd/systemd-udevd"):
            self.program(name)
        self.program("nmcli", "echo connected")
        self.set_time(CHIP + OFFSET)

    def put(self, name, text):
        path = self.phone / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        return path

    def program(self, name, body="exit 0"):
        self.put(f"usr/bin/{name}", f'#!/bin/sh\necho "{Path(name).name} $*" >> "{self.phone}/calls"'
                                    f"\n{body}\n").chmod(0o755)

    def set_time(self, seconds):
        self.program("date", f"echo {seconds}")

    def install_chrony(self):
        self.program("chronyd")
        # In step the first time it is asked, and gone the next day.
        self.program("chronyc", f'[ ! -e "{self.phone}/day" ] && touch "{self.phone}/day"')

    def start(self, more=""):
        folders = "usr|run|sys|var|vendor|odm|proc/bootconfig|dev/wlan"
        text = re.sub(rf"(?<![\w/.])/({folders})(?=/|\b)", rf"{self.phone}/\1", SCRIPT.read_text())
        # This also waits for the end of everything that the script left running.
        result = subprocess.run(["sh", self.put("script", text + more)], timeout=30, text=True,
                                capture_output=True, env={"PATH": f"{self.phone}/usr/bin:/usr/bin:/bin"})
        self.output = result.stdout + result.stderr
        return (self.phone / "calls").read_text().splitlines()

    def test_clock_is_kept_in_step_if_chrony_is_installed(self):
        self.start()
        self.assertNotIn("chrony", self.output)
        self.assertFalse(self.saved.exists())
        self.install_chrony()
        self.set_time(CHIP + OFFSET + 7)
        calls = self.start()
        self.assertEqual(calls.count("chronyd "), 1)
        self.assertGreater(calls.index("chronyd "), calls.index("NetworkManager --debug"))
        self.assertEqual(self.saved.read_text(), f"{OFFSET + 7}\n")
        self.assertEqual(sorted(path.name for path in self.saved.parent.iterdir()), [self.saved.name])

    def test_next_start_uses_the_kept_time(self):
        self.saved.write_text(f"{OFFSET + 90}\n")
        self.assertIn(f"date -s @{CHIP + OFFSET + 90}", self.start())

    def test_time_from_before_the_chip_was_reset_is_not_used(self):
        self.saved.write_text(f"{OFFSET - 86400}\n")
        self.assertFalse([call for call in self.start() if call.startswith("date -s")])

    def test_damaged_file_does_not_keep_the_network_from_starting(self):
        for text in ("", "?\n", "1 2\n", "$(\n"):
            with self.subTest(text):
                self.saved.write_text(text)
                calls = self.start()
                self.assertFalse([call for call in calls if call.startswith("date -s")])
                self.assertIn("NetworkManager --debug", calls)

    def test_programs_that_end_are_started_again_but_not_forever(self):
        self.program("NetworkManager", "exit 3")
        calls = self.start()
        self.assertEqual(calls.count("NetworkManager --debug"), 5)
        self.assertEqual(calls.count("pd-mapper "), 5)
        self.assertIn("pd-mapper ended with 0", self.output)
        log = (self.phone / "var/log/network-manager.log").read_text()
        self.assertIn("NetworkManager ended with 3", log)

    def test_sensors_start_at_once_and_the_usb_socket_takes_devices(self):
        switch = self.put("sys/devices/virtual/oplus_chg/usb/otg_switch", "0\n")
        self.program("../local/lib/tabula-sensors/bin/start-sensors")
        calls = self.start()
        self.assertLess(calls.index("start-sensors "), calls.index("NetworkManager --debug"))
        self.assertEqual(switch.read_text(), "1\n")

    def test_a_phone_can_add_its_own_line_at_the_end(self):
        calls = self.start('echo "added $slot" >> "$(dirname "$0")/calls"\n')
        self.assertGreater(calls.index("added _a"), calls.index("NetworkManager --debug"))


if __name__ == "__main__":
    unittest.main()
