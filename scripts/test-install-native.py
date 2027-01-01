import os
from pathlib import Path
import subprocess
import tempfile
import unittest

INSTALLER = Path(__file__).resolve().parents[1] / "os/oneplus12/install-native.sh"
LIBRARY = "usr/local/lib/mobile-os-shell"


class NativeInstallTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.folder = Path(temporary.name)
        self.root = self.folder / "root"
        self.temporary = self.folder / "temporary"
        self.temporary.mkdir()
        self.compiler = self.folder / "cc"

    def install(self, version, broken="nothing", **environment):
        """Installs with a compiler that writes the version, and cannot compile one file."""
        self.compiler.write_text(f'''#!/bin/sh
case "$*" in *{broken}*) exit 1 ;; esac
while [ "$1" != -o ]; do shift; done
echo "version {version}" > "$2"
''')
        self.compiler.chmod(0o755)
        return subprocess.run(["sh", INSTALLER, self.root], capture_output=True, text=True,
                              env={**os.environ, "CC": str(self.compiler),
                                   "TMPDIR": str(self.temporary), **environment})

    def files(self):
        return {path: (path.lstat().st_ino, path.lstat().st_mtime_ns)
                for path in self.root.rglob("*")}

    def test_installs_what_the_phone_uses(self):
        result = self.install(1)
        self.assertEqual(result.returncode, 0, result.stderr)
        for name, mode in {
            f"{LIBRARY}/native-session.sh": 0o755, f"{LIBRARY}/native-xserver.sh": 0o755,
            f"{LIBRARY}/native-hardware.sh": 0o755, f"{LIBRARY}/autostart.sh": 0o755,
            f"{LIBRARY}/native-storage.sh": 0o755,
            f"{LIBRARY}/wifi-address": 0o755, f"{LIBRARY}/xorg-oneplus12.so": 0o644,
            f"{LIBRARY}/llvm-oneplus12.so": 0o644, f"{LIBRARY}/shm-oneplus12.so": 0o644,
            f"{LIBRARY}/wpa-oneplus12.so": 0o644,
            f"{LIBRARY}/usb-drive": 0o755, "etc/udev/rules.d/87-tabula-drives.rules": 0o644,
            "etc/X11/xorg.conf.d/20-tabula-msm.conf": 0o644,
            "etc/NetworkManager/conf.d/90-tabula.conf": 0o644,
        }.items():
            self.assertEqual((self.root / name).stat().st_mode & 0o777, mode, name)
        self.assertFalse(list(self.temporary.iterdir()))

    def test_error_in_a_source_changes_nothing(self):
        self.install(1)
        before = self.files()
        self.assertNotEqual(self.install(2, broken="wpa-oneplus12.c").returncode, 0)
        self.assertEqual(self.files(), before)
        self.assertFalse(list(self.temporary.iterdir()))

    def test_running_programs_keep_their_files(self):
        self.install(1)
        names = ("xorg-oneplus12.so", "wifi-address", "native-session.sh")
        used = [(self.root / LIBRARY / name).open() for name in names]
        self.assertEqual(self.install(2).returncode, 0)
        for name, file in zip(names, used):
            with file:
                self.assertEqual(os.fstat(file.fileno()).st_nlink, 0, name)
        self.assertEqual((self.root / LIBRARY / "wifi-address").read_text(), "version 2\n")
        self.assertFalse(list(self.root.rglob("*.new")))

    def test_says_when_a_start_could_not_be_confirmed(self):
        self.assertIn("no qbootctl", self.install(1).stderr)
        program = self.folder / "qbootctl"
        program.write_text("x")
        self.assertNotIn("no qbootctl", self.install(1, QBOOTCTL=str(program)).stderr)
        self.assertEqual((self.root / "usr/local/sbin/qbootctl").stat().st_mode & 0o777, 0o755)
        self.assertNotIn("no qbootctl", self.install(1).stderr)


if __name__ == "__main__":
    unittest.main()
