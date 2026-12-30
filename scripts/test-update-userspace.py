import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / "os/oneplus12/update-userspace.sh"
ARM64 = b"\x7fELF\x02\x01\x01" + bytes(9) + b"\x02\x00\xb7\x00\x01\x00\x00\x00" + bytes(28) \
    + b"\x40\x00\x38\x00\x00\x00\x40\x00\x00\x00\x00\x00"


@unittest.skipUnless(shutil.which("readelf") and shutil.which("flock"), "requires readelf and flock")
class UpdateTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.folder = Path(temporary.name)
        self.shell = self.folder / "usr/local/bin/mobile-os-shell"
        self.releases = self.folder / "usr/local/lib/mobile-os-shell/releases"
        self.shell.parent.mkdir(parents=True)
        (self.folder / "debian_version").touch()
        for name, body in (("id", "echo 0"), ("sync", "exit 0")):
            program = self.folder / name
            program.write_text(f"#!/bin/sh\n{body}\n")
            program.chmod(0o755)
        self.script = self.folder / "update"
        self.script.write_text(SCRIPT.read_text().replace("/usr/local", f"{self.folder}/usr/local")
                               .replace("/etc/debian_version", f"{self.folder}/debian_version"))

    def run_script(self, *arguments):
        return subprocess.run(["sh", self.script, *arguments], capture_output=True, text=True,
                              env={**os.environ, "PATH": f"{self.folder}:{os.environ['PATH']}"})

    def put_plain_file(self, version):
        """What the installers of the whole system do."""
        self.shell.unlink(missing_ok=True)
        self.shell.write_bytes(ARM64 + version)
        self.shell.chmod(0o755)

    def update(self, version):
        path = self.folder / "download"
        path.write_bytes(ARM64 + version)
        return self.run_script("install", path, hashlib.sha256(path.read_bytes()).hexdigest())

    def assert_runs(self, version, result):
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.shell.read_bytes(), ARM64 + version)
        self.assertTrue(os.access(self.shell, os.X_OK))

    def kept(self):
        return sorted((path / "mobile-os-shell").read_bytes()[len(ARM64):]
                      for path in self.releases.iterdir())

    def test_update_and_rollback(self):
        self.put_plain_file(b"1")
        self.assert_runs(b"2", self.update(b"2"))
        self.assert_runs(b"1", self.run_script("rollback"))
        self.assert_runs(b"2", self.run_script("rollback"))
        self.assertIn("already current", self.update(b"2").stderr)

    def test_rollback_after_the_whole_system_was_installed_again(self):
        self.put_plain_file(b"1")
        self.update(b"2")
        self.put_plain_file(b"3")
        self.assert_runs(b"4", self.update(b"4"))
        self.assert_runs(b"3", self.run_script("rollback"))
        self.put_plain_file(b"5")
        self.assert_runs(b"3", self.run_script("rollback"))
        self.assert_runs(b"5", self.run_script("rollback"))

    def test_same_version_as_a_plain_file_keeps_the_previous_one(self):
        self.put_plain_file(b"1")
        self.update(b"2")
        self.put_plain_file(b"2")
        self.assert_runs(b"1", self.run_script("rollback"))

    def test_keeps_only_two_releases(self):
        self.put_plain_file(b"1")
        for version in (b"2", b"3", b"4"):
            self.assert_runs(version, self.update(version))
        self.assertEqual(self.kept(), [b"3", b"4"])
        self.run_script("rollback")
        self.assertEqual(self.kept(), [b"3", b"4"])

    def test_rollback_from_a_release_that_is_gone(self):
        for name in ("program", "link"):
            with self.subTest(name):
                self.put_plain_file(b"1")
                self.update(b"2")
                (self.shell.resolve() if name == "program" else self.shell).unlink()
                self.assert_runs(b"1", self.run_script("rollback"))

    def test_rollback_without_an_update_changes_nothing(self):
        self.put_plain_file(b"1")
        self.assertIn("no previous release", self.run_script("rollback").stderr)
        self.assertFalse(self.shell.is_symlink())

    def test_does_not_go_back_to_a_damaged_release(self):
        self.put_plain_file(b"1")
        self.update(b"2")
        previous = self.releases.parent / "previous" / "mobile-os-shell"
        previous.write_bytes(ARM64 + b"?")
        self.assertIn("checksum mismatch", self.run_script("rollback").stderr)
        self.assertEqual(self.shell.read_bytes(), ARM64 + b"2")

    def test_refuses_a_damaged_or_foreign_program(self):
        self.put_plain_file(b"1")
        path = self.folder / "download"
        path.write_bytes(ARM64 + b"2")
        self.assertIn("SHA256 mismatch", self.run_script("install", path, "0" * 64).stderr)
        path.write_bytes(ARM64.replace(b"\xb7\x00", b"\x3e\x00"))
        result = self.run_script("install", path, hashlib.sha256(path.read_bytes()).hexdigest())
        self.assertIn("expected AArch64", result.stderr)
        self.assertEqual(self.shell.read_bytes(), ARM64 + b"1")


if __name__ == "__main__":
    unittest.main()
