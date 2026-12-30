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
        process = subprocess.Popen(
            ["sh", SCRIPT, "radio", seconds, start, "/sys/module/driver"], start_new_session=True,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, env={
                **os.environ, "TABULA_AUTOSTART_SYSTEM": str(self.root), "TABULA_AUTOSTART_LIMIT": "1",
                "TABULA_PRIMARY": "0", **extra})
        # A test that fails must not leave anything running.
        self.addCleanup(self.kill, self.members(process))
        return process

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

    @staticmethod
    def members(process):
        """A function that lists the script and all it has started by then."""
        def find():
            found = []
            for path in Path("/proc").glob("[0-9]*"):
                try:
                    if os.getsid(int(path.name)) == process.pid:
                        found.append(int(path.name))
                except ProcessLookupError:
                    pass
            return found
        return find

    @staticmethod
    def kill(members, how=signal.SIGKILL):
        for member in members():
            try:
                os.kill(member, how)
            except ProcessLookupError:
                pass

    def end(self, process, how, hang_up=False):
        """Ends the script and all it started, as the phone's start program does at a restart.

        With hang_up, the script's own group is hung up on right after, as xinit does to the
        session when it is asked to end.
        """
        members = self.members(process)
        self.kill(members, how)
        if hang_up:
            os.killpg(process.pid, signal.SIGHUP)
        try:
            process.wait(timeout=10)
        finally:
            # Two seconds later the start program ends whatever is left.
            self.kill(members)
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

    def test_the_end_of_the_session_is_no_crash(self):
        # xinit hangs up on the session when it ends: just after the start program asked everything to end
        # (a restart with the power button), or before it (Restart in Settings, where the desktop ends first).
        for body, seconds in (("sleep 90", "0"), ("exit 0", "90")):
            for first in ("the request to end", "the hang-up"):
                with self.subTest(body=body, first=first):
                    for left in (self.started, self.note):
                        left.unlink(missing_ok=True)
                    process = self.begin_and_wait(body, seconds)
                    self.assertTrue(self.note.exists())
                    if first == "the hang-up":
                        os.killpg(process.pid, signal.SIGHUP)
                        time.sleep(0.3)
                        self.assertIsNone(process.poll(), "the hang-up ended the script")
                        self.end(process, signal.SIGTERM)
                    else:
                        self.end(process, signal.SIGTERM, hang_up=True)
                    self.assertFalse(self.note.exists())

    def test_a_part_that_cannot_be_ended_at_once_is_no_crash_either(self):
        # While the modem's processor starts, its program cannot be interrupted for seconds.
        process = self.begin_and_wait("trap '' TERM; sleep 90")
        self.end(process, signal.SIGTERM, hang_up=True)
        self.assertEqual(process.returncode, 143)
        self.assertFalse(self.note.exists())

    @unittest.skipIf(signal.getsignal(signal.SIGHUP) == signal.SIG_IGN, "this test itself cannot be hung up on")
    def test_the_part_itself_can_still_be_hung_up_on(self):
        ignored = self.root / "ignored"
        self.assertEqual(self.run_script(f"awk '/^SigIgn/ {{ print $2 }}' /proc/$$/status > \"{ignored}\""), 0)
        self.assertEqual(int(ignored.read_text(), 16) & 1, 0)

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
