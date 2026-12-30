from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
INSTALLER = ROOT / "os/oneplus12/audio/install-audio.sh"
ARM64 = b"\x7fELF\x02\x01\x01" + bytes(9) + b"\x03\x00\xb7\x00" + bytes(44)
X86 = ARM64.replace(b"\xb7\x00", b"\x3e\x00")


class AudioInstallTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.bundle = Path(temporary.name, "bundle")
        self.target = Path(temporary.name, "root")
        self.audio = self.target / "usr/local/lib/tabula-audio"
        names = dict(re.findall(r'^(\w+)="([^"$]*)"', INSTALLER.read_text(), re.M))
        self.files = [f"{folder}/{name}" for folder, key in (
            ("bin", "PROGRAMS"), ("lib", "LIBRARIES"), ("dsp", "PLUGINS"), ("etc", "SETTINGS"),
        ) for name in names[key].split()] + ["modules/first.ko", "modules/second.ko"]
        for name in self.files:
            path = self.bundle / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(ARM64)
        self.order = self.bundle / "modules/order"
        self.order.write_text("first.ko\nsecond.ko\n")

    def install(self):
        return subprocess.run(["sh", INSTALLER, self.target, self.bundle],
                              capture_output=True, text=True)

    def assert_refused(self, message):
        result = self.install()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(message, result.stderr)
        self.assertFalse(self.target.exists(), "a refused bundle must change nothing")

    def test_installs_everything_the_phone_uses(self):
        result = self.install()
        self.assertEqual(result.returncode, 0, result.stderr)
        for name in self.files + ["modules/order"]:
            self.assertTrue((self.audio / name).is_file(), name)
        for name in ("start-audio", "tabula-speaker", "adsprpcd"):
            self.assertEqual((self.audio / "bin" / name).stat().st_mode & 0o777, 0o755)
        for name in ("etc/tabula-audio/card-defs.xml", "etc/tabula-audio/acdb/acdb_cal.acdb",
                     "etc/udev/rules.d/89-tabula-audio.rules",
                     "etc/pulse/default.pa.d/tabula-audio.pa"):
            self.assertTrue((self.target / name).is_file(), name)
        link = self.target / "usr/lib/tabula-audio"
        self.assertEqual(str(link.readlink()), "/usr/local/lib/tabula-audio")

    def test_installing_again_keeps_the_phones_own_state(self):
        self.install()
        state = self.target / "var/lib/tabula-audio/acdb_cal.acdbdelta"
        state.write_text("kept")
        self.assertEqual(self.install().returncode, 0)
        self.assertEqual(state.read_text(), "kept")
        self.assertFalse((self.audio / "tabula-audio").exists())

    def test_interrupted_update_does_not_start_with_a_mix_of_files(self):
        self.install()
        plugins = self.audio / "dsp"
        shutil.rmtree(plugins)
        plugins.touch()
        self.assertNotEqual(self.install().returncode, 0)
        self.assertFalse((self.audio / "bin/start-audio").exists())
        plugins.unlink()
        self.assertEqual(self.install().returncode, 0)
        self.assertTrue((self.audio / "bin/start-audio").exists())

    def test_refuses_missing_module(self):
        (self.bundle / "modules/second.ko").unlink()
        self.assert_refused("no modules/second.ko")

    def test_refuses_missing_calibration(self):
        (self.bundle / "etc/tfa98xx.cnt").unlink()
        self.assert_refused("no etc/tfa98xx.cnt")

    def test_refuses_program_for_another_processor(self):
        (self.bundle / "bin/tabula-speaker").write_bytes(X86)
        self.assert_refused("not an ARM64 file")

    def test_refuses_path_in_module_order(self):
        self.order.write_text("../first.ko\n")
        self.assert_refused("bad name in modules/order")


if __name__ == "__main__":
    unittest.main()
