from pathlib import Path
import os
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
CAMERA = ROOT / "os/oneplus12/camera"
INSTALLER = CAMERA / "install-camera.sh"
ARM64 = b"\x7fELF\x02\x01\x01" + bytes(9) + b"\x03\x00\xb7\x00" + bytes(44)
X86 = ARM64.replace(b"\xb7\x00", b"\x3e\x00")
PROGRAMS = ("bin/tabula-android", "own/bin/tabula-camera", "own/bin/seal", "own/lib/libtabula-android.so")
RULE = "etc/udev/rules.d/86-tabula-camera.rules"
# Stands for udev's own file of this name, whose helper opens every new video device.
HELPER_OFF = "etc/udev/rules.d/60-persistent-v4l.rules"
# Where each file of this repository goes under the camera's own folder, and with which rights.
OURS = {
    "bin/camera-service": ("camera-service.py", 0o755),
    "bin/camera-steps": ("camera-steps.sh", 0o755),
    "own/start.sh": ("corner-start.sh", 0o644),
    "own/properties": ("properties", 0o644),
    "etc/android-files.sha256": ("android-files.sha256", 0o644),
}


class CameraInstallTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.bundle = Path(temporary.name, "bundle")
        self.target = Path(temporary.name, "root")
        self.camera = self.target / "usr/local/lib/tabula-camera"
        for name in PROGRAMS:
            path = self.bundle / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(ARM64)
        (self.bundle / "own/ld.config.txt").write_text("dir.vendor = /data/nativetest64/vendor\n")

    def install(self):
        return subprocess.run(["sh", INSTALLER, self.target, self.bundle], capture_output=True, text=True)

    def files(self):
        return {str(path.relative_to(self.target)): path.read_bytes()
                for path in self.target.rglob("*") if path.is_file()}

    def assert_refused(self, message):
        result = self.install()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(message, result.stderr)
        self.assertFalse(self.target.exists(), "a refused bundle must change nothing")

    def test_installs_everything_the_cameras_use(self):
        result = self.install()
        self.assertEqual(result.returncode, 0, result.stderr)
        for name in PROGRAMS:
            self.assertEqual((self.camera / name).read_bytes(), ARM64, name)
            mode = 0o644 if name.endswith(".so") else 0o755
            self.assertEqual((self.camera / name).stat().st_mode & 0o777, mode, name)
        self.assertEqual((self.camera / "own/ld.config.txt").read_text(), "dir.vendor = /data/nativetest64/vendor\n")
        for name, (source, mode) in OURS.items():
            self.assertEqual((self.camera / name).read_bytes(), (CAMERA / source).read_bytes(), name)
            self.assertEqual((self.camera / name).stat().st_mode & 0o777, mode, name)
        installed = [str(path.relative_to(self.camera)) for path in self.camera.rglob("*") if path.is_file()]
        self.assertEqual(sorted(installed), sorted([*PROGRAMS, "own/ld.config.txt", *OURS]))
        # And the rule that keeps the cameras' devices to root from the moment they appear.
        rule = self.target / RULE
        self.assertEqual(rule.read_bytes(), (CAMERA / "86-tabula-camera.rules").read_bytes())
        self.assertEqual(rule.stat().st_mode & 0o777, 0o644)
        self.assertEqual([line for line in rule.read_text().splitlines() if not line.startswith("#")],
                         ['SUBSYSTEM=="video4linux", OWNER="root", GROUP="root", MODE="0600"',
                          'SUBSYSTEM=="media", OWNER="root", GROUP="root", MODE="0600"'])
        # And the file that switches off udev's helper, which opened a camera device while its driver loaded.
        off = self.target / HELPER_OFF
        self.assertEqual(off.read_bytes(), (CAMERA / "60-persistent-v4l.rules").read_bytes())
        self.assertEqual(off.stat().st_mode & 0o777, 0o644)
        self.assertEqual([line for line in off.read_text().splitlines() if line and not line.startswith("#")], [])
        everything = [str(path.relative_to(self.target)) for path in self.target.rglob("*") if path.is_file()]
        self.assertEqual(sorted(everything),
                         sorted([RULE, HELPER_OFF, *(f"usr/local/lib/tabula-camera/{name}" for name in installed)]))

    def test_the_helper_is_off_before_the_camera_service_is_there(self):
        # The service's file makes the phone start it, and it loads the drivers when Vision asks: the file that
        # keeps udev's helper from their devices is in place by then.
        installer = INSTALLER.read_text()
        self.assertLess(installer.index('"$ROOT/etc/udev/rules.d/60-persistent-v4l.rules"'),
                        installer.index('"$CAMERA/bin/camera-service"\necho'))
        # The step that loads the drivers looks for the helper in udev's rules, under the name that is installed.
        steps = (CAMERA / "camera-steps.sh").read_text()
        self.assertIn("if grep -v -E '^[[:space:]]*#' \"$file\" | grep -q v4l_id; then echo \"$file\"; fi", steps)
        self.assertIn("for folder in etc run usr/local/lib usr/lib lib; do", steps)

    def test_udev_is_told_only_on_the_running_system(self):
        # Into a folder, as for an image or a package, nothing of this computer is touched.
        commands = Path(self.bundle.parent, "commands")
        commands.mkdir()
        told = Path(self.bundle.parent, "told")
        (commands / "udevadm").write_text(f'#!/bin/sh\necho "$*" >> "{told}"\n')
        (commands / "udevadm").chmod(0o755)
        result = subprocess.run(["sh", INSTALLER, self.target, self.bundle], capture_output=True, text=True,
                                env={**os.environ, "PATH": f"{commands}:{os.environ['PATH']}"})
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(told.exists())
        self.assertIn('if [ -z "$ROOT" ] && command -v udevadm >/dev/null 2>&1; then\n    udevadm control --reload',
                      INSTALLER.read_text())

    def test_the_files_are_where_the_scripts_look_for_them(self):
        self.install()
        installed = "/usr/local/lib/tabula-camera"
        session = (ROOT / "os/oneplus12/native-session.sh").read_text()
        self.assertIn(f"camera={installed}/bin/camera-service\n", session)
        steps = (CAMERA / "camera-steps.sh").read_text()
        self.assertIn(f"LIB=${{TABULA_CAMERA_LIBRARY:-{installed}}}\n", steps)
        self.assertIn("A=$LIB/bin/tabula-android\n", steps)
        self.assertIn("OWN=$LIB/own\n", steps)
        self.assertIn('"$LIB/etc/android-files.sha256"', steps)
        self.assertIn(" /system/bin/sh /own/start.sh ", steps)
        self.assertIn("/data/nativetest64/vendor/seal", steps)
        service = (CAMERA / "camera-service.py").read_text()
        self.assertIn(f'"TABULA_CAMERA_LIBRARY", "{installed}"', service)
        self.assertIn('STEPS = LIBRARY / "bin/camera-steps"\n', service)
        # The folders in memory, on which the launcher, the steps, root's helper and Vision's service must agree.
        launcher = (CAMERA / "tabula-android.c").read_text()
        self.assertIn('#define BASE "/run/tabula-android"\n', launcher)
        self.assertIn("M=$S/run/tabula-android\n", steps)
        self.assertIn('"TABULA_CAMERA_DATA", "/run/tabula-android/data"', service)
        self.assertIn("T=$S/run/tabula-camera\n", steps)
        self.assertIn('"TABULA_CAMERA_RUN", "/run/tabula-camera"', service)
        self.assertIn('RUN / "socket"', service)
        self.assertIn('PHONE_CAMERAS = "/run/tabula-camera/socket"\n', (ROOT / "scripts/vision-service.py").read_text())
        # The corner sees own/bin as /data/nativetest64/vendor and own/lib under /own.
        self.assertIn('"LD_PRELOAD=/own/lib/libtabula-android.so"', launcher)
        start = (CAMERA / "corner-start.sh").read_text()
        self.assertIn("/data/nativetest64/vendor/tabula-camera ", start)
        for name in ("bin/camera-service", "bin/camera-steps", "bin/tabula-android", "own/start.sh", "own/bin/seal",
                     "own/bin/tabula-camera", "own/lib/libtabula-android.so", "etc/android-files.sha256"):
            self.assertTrue((self.camera / name).is_file(), name)

    def test_the_stand_in_camera_service_never_goes_on_a_phone(self):
        # The emulated phone has a stand-in for Android's camera service. A bundle that holds one by mistake
        # leaves it where it is.
        (self.bundle / "own/bin/fake-camera").write_bytes(ARM64)
        self.assertEqual(self.install().returncode, 0)
        self.assertFalse(list(self.target.rglob("fake-camera")))

    def test_a_bundle_without_one_of_its_files_is_refused(self):
        for name in (*PROGRAMS, "own/ld.config.txt"):
            with self.subTest(name=name):
                kept = (self.bundle / name).read_bytes()
                (self.bundle / name).unlink()
                self.assert_refused(f"the camera bundle has no {name}")
                (self.bundle / name).write_bytes(b"")
                self.assert_refused(f"the camera bundle has no {name}")
                (self.bundle / name).write_bytes(kept)

    def test_a_program_for_another_processor_is_refused(self):
        for name in PROGRAMS:
            with self.subTest(name=name):
                (self.bundle / name).write_bytes(X86)
                self.assert_refused(f"{name} in the camera bundle is not an ARM64 file")
                (self.bundle / name).write_bytes(ARM64)

    def test_a_refused_bundle_leaves_an_installed_camera_as_it_is(self):
        self.assertEqual(self.install().returncode, 0)
        before = self.files()
        (self.bundle / "own/bin/seal").write_bytes(X86)
        self.assertNotEqual(self.install().returncode, 0)
        self.assertEqual(self.files(), before)

    def test_installing_again_brings_the_new_files(self):
        self.assertEqual(self.install().returncode, 0)
        newer = ARM64 + b"newer"
        (self.bundle / "own/bin/tabula-camera").write_bytes(newer)
        (self.camera / "bin/camera-steps").write_text("older")
        self.assertEqual(self.install().returncode, 0)
        self.assertEqual((self.camera / "own/bin/tabula-camera").read_bytes(), newer)
        self.assertEqual((self.camera / "bin/camera-steps").read_bytes(), (CAMERA / "camera-steps.sh").read_bytes())

    def test_an_interrupted_update_does_not_start_with_a_mix_of_files(self):
        # The session starts the camera service where it finds it: it is taken away first and comes back last.
        self.assertEqual(self.install().returncode, 0)
        folder = self.camera / "own/lib"
        (folder / "libtabula-android.so").unlink()
        folder.rmdir()
        folder.touch()
        self.assertNotEqual(self.install().returncode, 0)
        self.assertFalse((self.camera / "bin/camera-service").exists())

    def test_the_native_installer_installs_it_when_it_gets_the_bundle(self):
        compiler = Path(self.bundle.parent, "cc")
        compiler.write_text('#!/bin/sh\nwhile [ "$1" != -o ]; do shift; done\necho built > "$2"\n')
        compiler.chmod(0o755)

        def native(**more):
            return subprocess.run(["sh", ROOT / "os/oneplus12/install-native.sh", self.target], capture_output=True,
                                  text=True, env={**os.environ, "CC": str(compiler), **more})

        result = native()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("no camera files; set TABULA_CAMERA", result.stderr)
        self.assertFalse(self.camera.exists())
        result = native(TABULA_CAMERA=str(self.bundle))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("no camera files", result.stderr)
        self.assertTrue(os.access(self.camera / "bin/camera-service", os.X_OK))
        # Installed once, the camera stays without the bundle, and nothing is said about it.
        result = native()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("no camera files", result.stderr)
        self.assertTrue((self.camera / "own/bin/tabula-camera").is_file())


if __name__ == "__main__":
    unittest.main()
