import os
from pathlib import Path
import subprocess
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / "os/oneplus12/audio/autostart-audio.sh"


class AudioAutostartTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.state = self.root / "state"
        self.note = self.state / "starting"
        self.started = self.root / "started"
        for path in ("state", "sys/class/power_supply/battery", "sys/bus/gprbus", "run/udev"):
            (self.root / path).mkdir(parents=True)
        (self.root / "sys/class/power_supply/battery/capacity").touch()
        (self.root / "run/udev/control").touch()

    def run_script(self, body="exit 0", **extra):
        start = self.root / "start"
        # Fails unless the note is on disk while the drivers load.
        start.write_text(f'#!/bin/sh\necho x >> "{self.started}"\n[ -e "{self.note}" ] || exit 9\n{body}\n')
        start.chmod(0o755)
        return subprocess.run(["sh", SCRIPT], capture_output=True, text=True, timeout=20, env={
            **os.environ, "TABULA_AUDIO_STATE": str(self.state), "TABULA_AUDIO_START": str(start),
            "TABULA_AUDIO_SYSTEM": str(self.root), "TABULA_AUDIO_WAIT": "1",
            "TABULA_AUDIO_SETTLE": "0", "TABULA_PRIMARY": "0", **extra}).returncode

    def starts(self):
        return len(self.started.read_text().split()) if self.started.exists() else 0

    def test_good_start_leaves_no_note(self):
        self.assertEqual(self.run_script(), 0)
        self.assertEqual(self.starts(), 1)
        self.assertFalse(self.note.exists())

    def test_crash_skips_one_start_then_tries_again(self):
        self.run_script("kill -9 $PPID; sleep 0.2")
        self.assertTrue(self.note.exists())
        self.assertEqual(self.run_script(), 0)
        self.assertEqual(self.starts(), 1)
        self.assertEqual(self.run_script(), 0)
        self.assertEqual(self.starts(), 2)

    def test_kernel_fault_skips_the_next_start_but_a_plain_error_does_not(self):
        self.assertEqual(self.run_script("exit 1"), 1)
        self.assertFalse(self.note.exists())
        self.assertEqual(self.run_script("exit 3"), 3)
        self.assertTrue(self.note.exists())

    def test_waits_until_the_start_counts_as_good(self):
        self.assertEqual(self.run_script(TABULA_PRIMARY="1"), 1)
        self.assertEqual(self.starts(), 0)
        self.assertFalse(self.note.exists())
        (self.root / "run/tabula-boot-ok").touch()
        self.assertEqual(self.run_script(TABULA_PRIMARY="1"), 0)
        self.assertEqual(self.starts(), 1)


if __name__ == "__main__":
    unittest.main()
