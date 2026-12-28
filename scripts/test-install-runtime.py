import gzip
import os
from pathlib import Path
import shutil
import subprocess
import unittest
import uuid

ROOT = Path(__file__).resolve().parents[1]
ASSETS = (
    "scripts/native-app-host.py", "scripts/native-app-open.py", "scripts/power-key-monitor.py", "scripts/volume-key-monitor.py", "scripts/hardware-settings.py", "scripts/clock-service.py",
    "os/keyboard/Gboard.theme", "os/keyboard/Gboard.colors",
    "os/oneplus12/mobile-os-power-keys.service", "os/oneplus12/mobile-os-clock.service", "os/oneplus12/mobile-os-power.rules",
    "os/oneplus12/mobile-os-hardware.rules",
    "os/oneplus12/mobile-os-open.desktop", "os/oneplus12/mobileos-mimeapps.list",
    "os/oneplus12/mobileos-portals.conf",
    "os/oneplus12/org.gnome.Contacts.service", "os/oneplus12/60-mobile-os-webkit-sandbox.conf",
    "os/oneplus12/org.gnome.Settings.service",
    "os/oneplus12/60_mobile-os-apps.gschema.override",
    "os/virtual-phone/mobile-os-session.sh", "os/virtual-phone/set-display-mode.sh",
    "os/virtual-phone/openbox.xml", "os/virtual-phone/dunstrc",
    "os/themes/Tabula/gtk-3.0/gtk.css", "os/themes/Tabula/gtk-3.0/gtk-dark.css",
    "os/themes/Tabula/gtk-4.0/gtk.css", "os/themes/Tabula/gtk-4.0/gtk-dark.css",
)


@unittest.skipUnless(os.name == "posix", "runtime installer requires Linux/POSIX tools")
class RuntimeInstallTests(unittest.TestCase):
    @unittest.skipUnless(shutil.which("cpio") and shutil.which("lsinitramfs"),
                         "requires cpio and lsinitramfs")
    def test_virtual_image_rtc_check_handles_compressed_and_uncompressed_initramfs(self):
        script = (ROOT / "os/virtual-phone/build-image.sh").read_text()
        start = script.index("has_rtc_driver() {")
        end = script.index("\n}\n", start) + len("\n}")
        function = script[start:end]
        contents = self.root / "archive"
        driver = contents / "usr/lib/modules/test/rtc-pl031.ko.zst"
        driver.parent.mkdir(parents=True)
        driver.write_bytes(b"test driver")

        def archive(names):
            return subprocess.run(
                ["cpio", "-o", "--format=newc", "--quiet"],
                input="".join(f"{name}\n" for name in names).encode(),
                cwd=contents, capture_output=True, check=True,
            ).stdout

        with_driver = archive(["usr/lib/modules/test/rtc-pl031.ko.zst"])
        early = archive(["usr"])
        mock_dir = self.root / "no-fallback"
        mock_dir.mkdir()
        mock = mock_dir / "lsinitramfs"
        mock.write_text("#!/bin/sh\nexit 42\n")
        mock.chmod(0o755)
        for name, image, expected in (
            ("uncompressed", with_driver, True),
            ("compressed", gzip.compress(with_driver), True),
            ("concatenated", early + gzip.compress(with_driver), True),
            ("missing", early, False),
            ("truncated", with_driver[:200], False),
        ):
            with self.subTest(name=name):
                path = self.root / name
                path.write_bytes(image)
                env = dict(os.environ)
                if name == "uncompressed":
                    env["PATH"] = f"{mock_dir}:{env['PATH']}"
                result = subprocess.run(
                    ["bash", "-o", "pipefail", "-c",
                     function + '\nhas_rtc_driver "$1"', "test", str(path)],
                    env=env, capture_output=True, text=True,
                )
                self.assertEqual(result.returncode == 0, expected, result.stderr)

    def test_existing_system_installer_selects_available_abi_packages(self):
        script = (ROOT / "os/oneplus12/install-userspace.sh").read_text()
        start = script.index("select_abi_packages() {")
        end = script.index("\n}\n", start) + len("\n}")
        function = script[start:end]
        mock_dir = self.root / "mock-bin"
        mock_dir.mkdir()
        mock = mock_dir / "apt-cache"
        mock.write_text('''#!/bin/sh
    name=$2
    case " $AVAILABLE " in
        *" $name "*) printf '%s\\n' "$name:" "  Candidate: 1.0" ;;
        *) printf '%s\\n' "$name:" "  Candidate: (none)" ;;
    esac
''')
        mock.chmod(0o755)
        env = dict(os.environ, PATH=f"{mock_dir}:{os.environ['PATH']}")
        legacy = "libasound2 libatk1.0-0 libatk-bridge2.0-0 libcups2"
        modern = "libasound2t64 libatk1.0-0t64 libatk-bridge2.0-0t64 libcups2t64"
        mixed = "libasound2t64 libatk1.0-0 libatk-bridge2.0-0t64 libcups2"
        for available in (legacy, modern, mixed):
            with self.subTest(available=available):
                result = subprocess.run(
                    ["sh", "-eu", "-c", function +
                     '\nselect_abi_packages\nprintf "%s" "$ABI_PACKAGES"'],
                    env=dict(env, AVAILABLE=available), capture_output=True, text=True,
                )
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(result.stdout.strip(), available)
        result = subprocess.run(
            ["sh", "-eu", "-c", function + "\nselect_abi_packages"],
            env=dict(env, AVAILABLE=""), capture_output=True, text=True,
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("libasound2", result.stderr)

    def test_rootfs_remounts_pseudofilesystems_after_debootstrap(self):
        script = (ROOT / "os/oneplus12/build-rootfs.sh").read_text()
        start = script.index("mount_rootfs_pseudofs() {")
        end = script.index("\n}\n", start) + len("\n}")
        function = script[start:end]
        second_stage = script.index('chroot "$ROOTFS_DIR" /debootstrap/debootstrap --second-stage')
        self.assertIn("mount_rootfs_pseudofs", script[end:second_stage])
        next_commands = [line.strip() for line in script[second_stage:].splitlines()[1:]
                         if line.strip() and not line.lstrip().startswith("#")]
        self.assertEqual(next_commands[0], "mount_rootfs_pseudofs")
        state = self.root / "mount-state"
        state.mkdir()
        environment = dict(os.environ, ROOTFS_DIR=str(self.root / "root fs"),
                           TEST_MOUNTS=str(state), TEST_LOG=str(self.root / "mount.log"))
        mock = """
mountpoint() { test -f "$TEST_MOUNTS/$(basename "$2")"; }
mount() {
    for arg do target=$arg; done
    name=$(basename "$target")
    printf '%s\\n' "$name" >> "$TEST_LOG"
    if [ "${FAIL_TARGET:-}" = "$name" ]; then return 1; fi
    touch "$TEST_MOUNTS/$name"
}
"""
        result = subprocess.run(
            ["sh", "-eu", "-c", mock + function +
             '\nmount_rootfs_pseudofs\nrm "$TEST_MOUNTS/proc" "$TEST_MOUNTS/sys" '
             '"$TEST_MOUNTS/pts"\nmount_rootfs_pseudofs'],
            env=environment, capture_output=True, text=True,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual((self.root / "mount.log").read_text().splitlines(),
                         ["proc", "sys", "dev", "pts", "proc", "sys", "pts"])

        for marker in state.iterdir():
            marker.unlink()
        failed = subprocess.run(
            ["sh", "-eu", "-c", mock + function + "\nmount_rootfs_pseudofs"],
            env=dict(environment, FAIL_TARGET="sys"), capture_output=True, text=True,
        )
        self.assertNotEqual(failed.returncode, 0)

    def test_renderer_selection_keeps_virtual_default_and_allows_handset_auto(self):
        session = (ROOT / "os/virtual-phone/mobile-os-session.sh").read_text()
        start = session.index('case "${MOBILE_OS_RENDERER:-software}" in')
        end = session.index("\nesac", start) + len("\nesac")
        selection = session[start:end]
        handset_service = (ROOT / "os/oneplus12/mobile-os-shell.service").read_text()
        self.assertIn("Environment=MOBILE_OS_RENDERER=auto\n", handset_service)

        base_env = dict(os.environ)
        for key in ("MOBILE_OS_RENDERER", "LIBGL_ALWAYS_SOFTWARE", "GALLIUM_DRIVER"):
            base_env.pop(key, None)
        for renderer, expected in ((None, "1|llvmpipe"), ("auto", "unset|unset")):
            with self.subTest(renderer=renderer):
                environment = dict(base_env)
                if renderer is not None:
                    environment["MOBILE_OS_RENDERER"] = renderer
                result = subprocess.run(
                    ["sh", "-eu", "-c", selection + '\nprintf "%s|%s" '
                     '"${LIBGL_ALWAYS_SOFTWARE:-unset}" "${GALLIUM_DRIVER:-unset}"'],
                    env=environment, capture_output=True, text=True,
                )
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(result.stdout, expected)

        result = subprocess.run(
            ["sh", "-eu", "-c", selection],
            env=dict(base_env, MOBILE_OS_RENDERER="invalid"),
            capture_output=True, text=True,
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("MOBILE_OS_RENDERER", result.stderr)

    def test_virtual_display_mode_is_created_once_and_failures_are_reported(self):
        helper = ROOT / "os/virtual-phone/set-display-mode.sh"
        mock_dir = self.root / "bin"
        mock_dir.mkdir()
        mock = mock_dir / "xrandr"
        mock.write_text(
            '#!/bin/sh\n'
            'printf "%s\\n" "$*" >> "$XRANDR_LOG"\n'
            'if [ "$1" = "--query" ] && [ "${MODE_EXISTS:-0}" = 1 ]; then\n'
            '    printf "   448x1000_60.00 60.00\\n"\n'
            'fi\n'
            'if [ "$1" = "--newmode" ] && [ "${FAIL_MODE:-0}" = 1 ]; then exit 1; fi\n'
        )
        mock.chmod(0o755)
        log = self.root / "xrandr.log"
        env = dict(os.environ, PATH=f"{mock_dir}:{os.environ['PATH']}", XRANDR_LOG=str(log))
        result = subprocess.run(["sh", str(helper)], env=env, capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual([line.split()[0] for line in log.read_text().splitlines()],
                         ["--query", "--newmode", "--addmode", "--output"])

        log.unlink()
        result = subprocess.run(["sh", str(helper)], env=dict(env, MODE_EXISTS="1"),
                                capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual([line.split()[0] for line in log.read_text().splitlines()],
                         ["--query", "--output"])

        log.unlink()
        result = subprocess.run(["sh", str(helper)], env=dict(env, FAIL_MODE="1"),
                                capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertNotIn("--output", log.read_text())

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
        for name in ("native-app-host.py", "native-app-open.py", "power-key-monitor.py", "volume-key-monitor.py", "hardware-settings.py", "clock-service.py", "keyboard/Gboard.theme", "keyboard/Gboard.colors"):
            self.assertTrue((runtime / name).is_file())
        for version in ("gtk-3.0", "gtk-4.0"):
            for name in ("gtk.css", "gtk-dark.css"):
                installed = runtime / "themes" / "Tabula" / version / name
                self.assertEqual(installed.read_bytes(),
                                 (self.source / "os/themes/Tabula" / version / name).read_bytes())
        self.assertTrue((self.destination / "etc/systemd/system/mobile-os-power-keys.service").is_file())
        self.assertTrue((self.destination / "etc/systemd/system/mobile-os-clock.service").is_file())
        self.assertTrue((self.destination / "usr/local/lib/mobile-os-shell/dunstrc").is_file())
        self.assertTrue((self.destination / "usr/local/lib/mobile-os-shell/set-display-mode.sh").is_file())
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

    def test_app_update_refreshes_keyboard_and_browser_defaults(self):
        result = self.run_installer()
        self.assertEqual(result.returncode, 0, result.stderr)
        theme = self.destination / "usr/local/lib/mobile-os-shell/runtime/keyboard/Gboard.theme"
        defaults = self.destination / "usr/share/glib-2.0/schemas/60_mobile-os-apps.gschema.override"
        theme.write_text("old")
        defaults.unlink()
        result = self.run_installer("--app-runtime-update")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(theme.read_bytes(), (self.source / "os/keyboard/Gboard.theme").read_bytes())
        self.assertIn("[org.gnome.Epiphany.web]", defaults.read_text())

    def test_clock_update_preserves_existing_runtime(self):
        result = self.run_installer()
        self.assertEqual(result.returncode, 0, result.stderr)
        runtime = self.destination / "usr/local/lib/mobile-os-shell/runtime"
        marker = runtime / "keep"
        marker.write_text("unchanged")
        (runtime / "clock-service.py").unlink()
        notification_config = self.destination / "usr/local/lib/mobile-os-shell/dunstrc"
        notification_config.unlink()
        result = self.run_installer("--clock-update")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(marker.read_text(), "unchanged")
        self.assertTrue((runtime / "clock-service.py").is_file())
        self.assertEqual(notification_config.read_bytes(),
                         (self.source / "os/virtual-phone/dunstrc").read_bytes())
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
