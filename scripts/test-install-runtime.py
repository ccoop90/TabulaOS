import gzip
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
INSTALLER = "os/oneplus12/install-runtime.sh"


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
        legacy = "libasound2 libssl3"
        modern = "libasound2t64 libssl3t64"
        mixed = "libasound2t64 libssl3"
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

    def test_mobile_login_has_a_display_name_for_mail_account_setup(self):
        for name in ("os/oneplus12/build-rootfs.sh", "os/oneplus12/install-userspace.sh",
                     "os/virtual-phone/build-image.sh"):
            script = (ROOT / name).read_text()
            creation = next(line for line in script.splitlines() if "useradd " in line)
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
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.source = self.root / "source"
        resources = self.source / "makepad/widgets/resources"
        resources.mkdir(parents=True)
        (resources / "font.ttf").write_bytes(b"test-resource")
        for name in ("os", "scripts"):
            (self.source / name).symlink_to(ROOT / name)
        self.destination = self.root / "the target"

    def run_installer(self, *extra, **environment):
        return subprocess.run(
            ["sh", str(self.source / INSTALLER), str(self.destination), *extra],
            env=dict(os.environ, **environment), capture_output=True, text=True,
        )

    def installed(self):
        return {str(path.relative_to(self.destination)):
                (path.stat().st_mode & 0o777, path.read_bytes())
                for path in self.destination.rglob("*") if path.is_file()}

    def test_installs_what_the_shell_and_the_session_use(self):
        result = self.run_installer()
        self.assertEqual(result.returncode, 0, result.stderr)
        installed = self.installed()
        library = "usr/local/lib/mobile-os-shell"
        helpers = [path for path in (ROOT / "scripts").glob("*.py")
                   if not path.name.startswith("test-")]
        self.assertIn("courier-service.py", [path.name for path in helpers])
        for path in helpers:
            self.assertEqual(installed[f"{library}/runtime/{path.name}"],
                             (0o644, path.read_bytes()))
        for version in ("gtk-3.0", "gtk-4.0"):
            for name in ("gtk.css", "gtk-dark.css"):
                self.assertEqual(
                    installed[f"{library}/runtime/themes/Tabula/{version}/{name}"][1],
                    (ROOT / "os/themes/Tabula" / version / name).read_bytes())
        for name in ("mobile-os-session.sh", "set-display-mode.sh"):
            self.assertEqual(installed[f"{library}/{name}"][0], 0o755)
        for name in (f"{library}/runtime/keyboard/Gboard.theme",
                     f"{library}/runtime/keyboard/Gboard.colors",
                     f"{library}/openbox.xml", f"{library}/dunstrc",
                     f"{library}/assets/makepad_widgets/resources/font.ttf",
                     "etc/systemd/system/mobile-os-power-keys.service",
                     "etc/systemd/system/mobile-os-clock.service",
                     "etc/polkit-1/rules.d/50-mobile-os-power.rules",
                     "etc/polkit-1/rules.d/50-mobile-os-hardware.rules",
                     "etc/xdg/mobileos-mimeapps.list",
                     "etc/xdg/xdg-desktop-portal/mobileos-portals.conf",
                     "usr/share/applications/mobile-os-open.desktop"):
            self.assertIn(name, installed)
        for name, text in (
            ("usr/local/share/dbus-1/services/org.gnome.Settings.service",
             b"native-app-open.py --service org.gnome.Settings"),
            ("etc/sysctl.d/60-mobile-os-webkit-sandbox.conf",
             b"-kernel.apparmor_restrict_unprivileged_userns = 0"),
            ("usr/share/glib-2.0/schemas/60_mobile-os-apps.gschema.override",
             b"ask-for-default=false"),
        ):
            self.assertIn(text, installed[name][1])

    def test_an_update_brings_everything_that_a_new_system_gets(self):
        self.assertNotEqual(self.run_installer("--app-runtime-update").returncode, 0)
        self.assertFalse(self.destination.exists())
        self.assertEqual(self.run_installer().returncode, 0)
        new = self.installed()
        for number, name in enumerate(sorted(new)):  # each is either missing or an old one
            path = self.destination / name
            path.unlink()
            if number % 2:
                path.write_text("old")
        own = self.destination / "usr/local/lib/mobile-os-shell/runtime/own-file"
        own.write_text("unchanged")

        # The settings of the apps only count once they are compiled.
        (self.destination / "usr/share/glib-2.0/schemas/org.gnome.epiphany.gschema.xml").touch()
        programs = self.root / "bin"
        programs.mkdir()
        compiler = programs / "glib-compile-schemas"
        compiler.write_text('#!/bin/sh\necho "$@" > "$COMPILED"\n')
        compiler.chmod(0o755)
        compiled = self.root / "compiled"
        result = self.run_installer("--app-runtime-update", COMPILED=str(compiled),
                                    PATH=f"{programs}:{os.environ['PATH']}")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(compiled.read_text(),
                         f"--strict {self.destination}/usr/share/glib-2.0/schemas\n")
        installed = self.installed()
        self.assertEqual({name: installed.get(name) for name in new}, new)
        self.assertEqual(own.read_text(), "unchanged")

    def test_refuses_to_replace_a_system_without_being_asked(self):
        self.assertEqual(self.run_installer().returncode, 0)
        before = self.installed()
        (self.destination / "etc/xdg/mobileos-mimeapps.list").write_text("own choice")
        for options in ((), ("--unknown",)):
            self.assertNotEqual(self.run_installer(*options).returncode, 0)
        after = self.installed()
        self.assertEqual(after.pop("etc/xdg/mobileos-mimeapps.list")[1], b"own choice")
        before.pop("etc/xdg/mobileos-mimeapps.list")
        self.assertEqual(after, before)

    def test_every_installer_takes_the_one_package_list(self):
        result = self.run_installer("--packages")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(self.destination.exists())
        packages = result.stdout.split()
        self.assertEqual(sorted(packages), sorted(set(packages)))
        for name in packages:
            self.assertRegex(name, r"^[a-z0-9][a-z0-9.+-]+$")
        for name in ("oneplus12/install-userspace.sh", "oneplus12/build-rootfs.sh",
                     "virtual-phone/provision-build-root.sh", "virtual-phone/update-runtime.sh"):
            self.assertIn('install-runtime.sh" "" --packages)', (ROOT / "os" / name).read_text())

    def test_missing_assets_rejected_before_writing(self):
        (self.source / "scripts").unlink()
        result = self.run_installer()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("missing runtime asset", result.stderr)
        self.assertFalse(self.destination.exists())

    def test_preflight_does_not_modify_destination(self):
        result = self.run_installer("--check")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(self.destination.exists())


if __name__ == "__main__":
    unittest.main()
