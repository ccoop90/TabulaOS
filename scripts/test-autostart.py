import os
from pathlib import Path
import signal
import subprocess
import tempfile
import time
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / "os/oneplus12/autostart.sh"


class AutostartTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.note = self.root / "var/lib/tabula-radio/starting"
        self.started = self.root / "started"
        self.driver = self.root / "sys/module/driver"
        for path in (self.root / "run/udev", self.driver):
            path.mkdir(parents=True)
        (self.root / "run/udev/control").touch()

    def begin(self, body="exit 0", seconds="0", **extra):
        start = self.root / "start"
        # Fails unless the note is on disk while the drivers load.
        start.write_text(f'#!/bin/sh\necho x >> "{self.started}"\n[ -e "{self.note}" ] || exit 9\n{body}\n')
        start.chmod(0o755)
        return subprocess.Popen(
            ["sh", SCRIPT, "radio", seconds, start, "/sys/module/driver"], start_new_session=True,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, env={
                **os.environ, "TABULA_AUTOSTART_SYSTEM": str(self.root), "TABULA_AUTOSTART_LIMIT": "1",
                "TABULA_PRIMARY": "0", **extra})

    def run_script(self, *arguments, **extra):
        process = self.begin(*arguments, **extra)
        self.output, _ = process.communicate(timeout=60)
        return process.returncode

    def begin_and_wait(self, *arguments):
        """The script writes everything to disk before a start, which can take a while."""
        process = self.begin(*arguments, TABULA_AUTOSTART_LIMIT="90")
        for _ in range(3000):
            if self.started.exists():
                time.sleep(0.3)
                return process
            time.sleep(0.02)
        self.fail("it did not start")

    def starts(self):
        return len(self.started.read_text().split()) if self.started.exists() else 0

    def end(self, process, how):
        """Ends the script and all it started, as the end of the phone's session does."""
        for path in Path("/proc").glob("[0-9]*"):
            try:
                if os.getsid(int(path.name)) == process.pid:
                    os.kill(int(path.name), how)
            except ProcessLookupError:
                pass
        process.communicate(timeout=60)

    def test_good_start_leaves_no_note(self):
        self.assertEqual(self.run_script(), 0)
        self.assertEqual(self.starts(), 1)
        self.assertFalse(self.note.exists())

    def test_crash_skips_one_start_then_tries_again(self):
        self.end(self.begin_and_wait("sleep 90"), signal.SIGKILL)
        self.assertTrue(self.note.exists())
        self.assertEqual(self.run_script(), 0)
        self.assertIn("left out of this start", self.output)
        self.assertEqual(self.starts(), 1)
        self.assertEqual(self.run_script(), 0)
        self.assertEqual(self.starts(), 2)

    def test_crash_soon_after_the_start_counts_too(self):
        self.end(self.begin_and_wait("exit 0", "90"), signal.SIGKILL)
        self.assertTrue(self.note.exists())

    def test_switching_off_the_phone_is_no_crash(self):
        for body, seconds in (("sleep 90", "0"), ("exit 0", "90")):
            with self.subTest(body=body):
                self.started.unlink(missing_ok=True)
                process = self.begin_and_wait(body, seconds)
                self.assertTrue(self.note.exists())
                self.end(process, signal.SIGTERM)
                self.assertFalse(self.note.exists())

    def test_kernel_fault_skips_the_next_start_but_a_plain_error_does_not(self):
        self.assertEqual(self.run_script("exit 1"), 1)
        self.assertFalse(self.note.exists())
        self.assertEqual(self.run_script("exit 3"), 3)
        self.assertTrue(self.note.exists())

    def test_a_start_that_hangs_is_given_up(self):
        # Otherwise the next part of the phone would never get its turn.
        self.assertEqual(self.run_script("exec sleep 90"), 124)
        self.assertFalse(self.note.exists())

    def test_waits_until_the_start_counts_as_good(self):
        self.assertEqual(self.run_script(TABULA_PRIMARY="1"), 1)
        self.assertEqual(self.starts(), 0)
        self.assertFalse(self.note.exists())
        (self.root / "run/tabula-boot-ok").touch()
        self.assertEqual(self.run_script(TABULA_PRIMARY="1"), 0)
        self.assertEqual(self.starts(), 1)

    def test_waits_for_what_the_part_needs(self):
        udev = self.root / "run/udev/control"
        udev.unlink()
        self.assertEqual(self.run_script(), 1)
        udev.touch()
        self.driver.rmdir()
        self.assertEqual(self.run_script(), 1)
        self.assertIn("not ready after 1 seconds", self.output)
        self.assertEqual(self.starts(), 0)
        process = self.begin(TABULA_AUTOSTART_LIMIT="60")
        time.sleep(0.3)
        self.assertEqual(self.starts(), 0)
        self.driver.mkdir()
        process.communicate(timeout=60)
        self.assertEqual((process.returncode, self.starts()), (0, 1))


if __name__ == "__main__":
    unittest.main()
