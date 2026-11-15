import os
from pathlib import Path
import shutil
import subprocess
import unittest
import uuid

ROOT = Path(__file__).resolve().parents[1]
ASSETS = (
    "scripts/native-app-host.py", "scripts/native-app-open.py", "scripts/power-key-monitor.py", "scripts/hardware-settings.py",
    "os/keyboard/Gboard.theme", "os/keyboard/Gboard.colors",
    "os/oneplus12/mobile-os-power-keys.service", "os/oneplus12/mobile-os-power.rules",
    "os/oneplus12/mobile-os-hardware.rules",
    "os/oneplus12/mobile-os-open.desktop", "os/oneplus12/mobileos-mimeapps.list",
    "os/oneplus12/mobileos-portals.conf",
    "os/oneplus12/org.gnome.Contacts.service", "os/oneplus12/60-mobile-os-webkit-sandbox.conf",
    "os/oneplus12/org.gnome.Settings.service",
    "os/oneplus12/60_mobile-os-apps.gschema.override",
    "os/virtual-phone/mobile-os-session.sh", "os/virtual-phone/openbox.xml",
)


@unittest.skipUnless(os.name == "posix", "runtime installer requires Linux/POSIX tools")
class RuntimeInstallTests(unittest.TestCase):
    def test_mobile_login_has_a_display_name_for_geary_account_setup(self):
        for name in ("os/oneplus12/build-rootfs.sh", "os/oneplus12/install-userspace.sh",
                     "os/virtual-phone/build-image.sh"):
            script = (ROOT / name).read_text()
            creation = next(line for line in script.splitlines() if "useradd --create-home" in line)
            self.assertIn('--comment "Mobile User"', creation, name)
        for name in ("os/oneplus12/install-userspace.sh", "os/virtual-phone/update-runtime.sh"):
            script = (ROOT / name).read_text()
            start = script.index('case "$(getent passwd mobile')
            migration = script[start:script.index("esac", start) + len("esac")]
            for existing in ("", "Unknown", ",,,", "Configured Name", "Configured Name,,,"):
                with self.subTest(script=name, display_name=existing):
                    environment = dict(os.environ, QA_NAME=existing)
                    result = subprocess.run(["sh", "-eu", "-c",
                        'getent() { printf "mobile:x:1000:1000:%s:/home/mobile:/bin/sh\\n" "$QA_NAME"; }\n'
                        'usermod() { printf "%s\\n" "$*"; }\n' + migration],
                        env=environment, capture_output=True, text=True)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    expected = "--comment Mobile User mobile\n" if existing in ("", "Unknown", ",,,") else ""
                    self.assertEqual(result.stdout, expected)

    def setUp(self):
        self.root = ROOT / (".runtime-test-" + uuid.uuid4().hex)
        self.root.mkdir()
        self.addCleanup(shutil.rmtree, self.root)
        self.source = self.root / "source"
        for name in (*ASSETS, "os/oneplus12/install-runtime.sh"):
            target = self.source / name
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / name, target)
        self.installer = self.source / "os/oneplus12/install-runtime.sh"
        resources = self.source / "makepad/widgets/resources"
        resources.mkdir(parents=True)
        (resources / "font.ttf").write_bytes(b"test-resource")
        self.destination = self.root / "target"

    def run_installer(self, *extra):
        return subprocess.run(
            ["sh", str(self.installer), str(self.destination), *extra],
            capture_output=True, text=True,
        )

    def test_installs_helpers_and_keyboard_without_cef(self):
        result = self.run_installer()
        self.assertEqual(result.returncode, 0, result.stderr)
        runtime = self.destination / "usr/local/lib/mobile-os-shell/runtime"
        for name in ("native-app-host.py", "native-app-open.py", "power-key-monitor.py", "hardware-settings.py", "keyboard/Gboard.theme", "keyboard/Gboard.colors"):
            self.assertTrue((runtime / name).is_file())
        self.assertTrue((self.destination / "etc/systemd/system/mobile-os-power-keys.service").is_file())
        self.assertTrue((self.destination / "etc/polkit-1/rules.d/50-mobile-os-power.rules").is_file())
        self.assertTrue((self.destination / "etc/polkit-1/rules.d/50-mobile-os-hardware.rules").is_file())
        self.assertFalse((runtime / "cef").exists())
        self.assertTrue((self.destination / "usr/share/applications/mobile-os-open.desktop").is_file())
        self.assertTrue((self.destination / "etc/xdg/mobileos-mimeapps.list").is_file())
        self.assertTrue((self.destination / "etc/xdg/xdg-desktop-portal/mobileos-portals.conf").is_file())
        service = self.destination / "usr/local/share/dbus-1/services/org.gnome.Contacts.service"
        self.assertIn("native-app-open.py --service org.gnome.Contacts", service.read_text())
        settings = self.destination / "usr/local/share/dbus-1/services/org.gnome.Settings.service"
        self.assertIn("native-app-open.py --service org.gnome.Settings", settings.read_text())
        sandbox = self.destination / "etc/sysctl.d/60-mobile-os-webkit-sandbox.conf"
        self.assertIn("-kernel.apparmor_restrict_unprivileged_userns = 0", sandbox.read_text())
        contacts = self.destination / "usr/share/glib-2.0/schemas/60_mobile-os-apps.gschema.override"
        self.assertIn("did-initial-setup=true", contacts.read_text())
        self.assertIn("ask-for-default=false", contacts.read_text())
        self.assertNotEqual(self.run_installer().returncode, 0)

    def test_missing_assets_rejected_before_writing(self):
        (self.source / "os/keyboard/Gboard.theme").unlink()
        self.assertNotEqual(self.run_installer().returncode, 0)
        self.assertFalse(self.destination.exists())

    def test_preflight_does_not_modify_destination(self):
        result = self.run_installer("--check")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(self.destination.exists())


if __name__ == "__main__":
    unittest.main()
