"""Runs native-storage.sh with a folder in place of the phone's files. Mounting and the file system's tools are pretended."""
from pathlib import Path
import re
import subprocess
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / "os/oneplus12/native-storage.sh"


class StorageTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.phone = Path(temporary.name)
        self.calls = self.phone / "calls"
        self.calls.write_text("")
        self.disk = self.phone / "disk"  # what is on the partition
        (self.disk / "lost+found").mkdir(parents=True)
        self.put("home/mobile/notes/one", "1")
        self.put("home/mobile/.hidden", "2")
        (self.phone / "home/mobile/link").symlink_to("notes/one")
        (self.phone / "run").mkdir()
        self.put("sys/class/block/sda13/uevent", "MAJOR=8\nPARTNAME=super\n")
        self.put("sys/class/block/sda15/uevent", "MAJOR=8\nPARTNAME=tabula_home\n")
        self.label = self.put("label", "TABULA_NEW")
        self.program("blkid", f'cat "{self.label}"')
        self.program("e2label", f'echo "$2" > "{self.label}"')
        self.program("e2fsck")
        # The place of a mounted partition is a link to what is on it.
        self.program("mount", 'for last; do :; done; rmdir "$last" 2>/dev/null || mv "$last" "$last.under"; '
                              f'ln -s "{self.disk}" "$last"')
        self.program("umount", 'rm "$1"; mkdir "$1"')

    def put(self, name, text):
        path = self.phone / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        return path

    def program(self, name, body="exit 0"):
        self.put(f"bin/{name}", f'#!/bin/sh\necho "{name} $*" >> "{self.calls}"\n{body}\n').chmod(0o755)

    def start(self):
        self.calls.write_text("")
        text = re.sub(r"(?<![\w/.}])/(run|sys|home)\b", rf"{self.phone}/\1", SCRIPT.read_text())
        # find does not go into a link, which a mounted folder is not.
        text = text.replace('find "$new"', 'find "$new/"')
        result = subprocess.run(["sh", self.put("script", text)], capture_output=True, text=True, timeout=30,
                                env={"PATH": f"{self.phone}/bin:/usr/bin:/bin"})
        self.called = self.calls.read_text()
        return result

    def told(self):
        return (self.phone / "run/tabula-home-missing").exists()

    def test_nothing_happens_without_the_partition(self):
        self.put("sys/class/block/sda15/uevent", "PARTNAME=userdata\n")
        result = self.start()
        self.assertEqual((result.returncode, result.stdout, self.called, self.told()), (0, "", "", False))

    def test_the_new_partition_gets_everything_once(self):
        # Left by an earlier try.
        (self.disk / "mobile").mkdir()
        (self.disk / "mobile/stale-journal").write_text("x")
        result = self.start()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.label.read_text(), "TABULA_HOME\n")
        self.assertEqual(sorted(str(path.relative_to(self.disk)) for path in self.disk.rglob("*")),
                         ["lost+found", "mobile", "mobile/.hidden", "mobile/link", "mobile/notes", "mobile/notes/one"])
        # The old files stay, and the small storage remembers.
        self.assertTrue((self.phone / "home.under/.moved").exists())
        self.assertTrue((self.phone / "home.under/mobile/notes/one").exists())
        self.assertIn("nosuid,nodev", self.called)

    def test_what_is_in_use_is_only_attached(self):
        self.label.write_text("TABULA_HOME\n")
        (self.disk / "mobile").mkdir()
        self.assertEqual(self.start().returncode, 0)
        self.assertEqual(list((self.disk / "mobile").iterdir()), [])
        self.assertEqual(self.called.count("\nmount "), 1)
        self.assertNotIn("e2label", self.called)

    def test_an_incomplete_copy_is_not_used(self):
        for broken in ("exit 1", f'/bin/cp "$@"; rm "{self.disk}/mobile/.hidden"'):
            self.program("cp", broken)
            self.assertNotEqual(self.start().returncode, 0)
            self.assertEqual(self.label.read_text(), "TABULA_NEW")
            self.assertTrue((self.phone / "home/mobile/.hidden").exists())
            self.assertFalse((self.phone / "home/.moved").exists() or self.told())

    def test_the_user_is_told_only_if_files_are_missing(self):
        self.program("e2fsck", "exit 4")
        self.assertNotEqual(self.start().returncode, 0)
        self.assertFalse(self.told())
        self.assertNotIn("mount", self.called)
        self.put("home/.moved", "")
        self.start()
        self.assertTrue(self.told())
        (self.phone / "run/tabula-home-missing").unlink()
        self.put("sys/class/block/sda15/uevent", "PARTNAME=userdata\n")
        self.assertNotEqual(self.start().returncode, 0)
        self.assertTrue(self.told())

    def test_a_repaired_partition_is_used_and_a_strange_one_is_not(self):
        self.label.write_text("TABULA_HOME\n")
        self.program("e2fsck", "exit 1")
        self.assertEqual(self.start().returncode, 0)
        self.label.write_text("android\n")
        self.assertNotEqual(self.start().returncode, 0)
        self.assertNotIn("e2fsck", self.called)


if __name__ == "__main__":
    unittest.main()
