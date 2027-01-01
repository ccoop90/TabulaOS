"""Runs the two scripts of the desktop session, with a folder in place of the phone's files."""
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time
import unittest

ROOT = Path(__file__).resolve().parents[1]
BACKLIGHT = "sys/class/backlight/panel0-backlight"


class SessionTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.phone = Path(temporary.name)
        self.calls = self.phone / "calls"
        self.put(f"{BACKLIGHT}/max_brightness", "4000\n")
        self.put(f"{BACKLIGHT}/brightness", "0\n")
        self.put("usr/local/lib/mobile-os-shell/dunstrc", "[global]\n")
        self.put("proc/1/comm", "init\n")
        self.put("proc/uptime", "10.00 80.00\n")
        for folder in ("home/mobile", "run/user/1000", "etc", "var/log"):
            (self.phone / folder).mkdir(parents=True)
        self.put("var/log/direct-xinit.log", "")
        for name in ("xhost", "dbus-uuidgen", "dbus-daemon", "chgrp", "install", "xrandr",
                     "setpriv", "dbus-update-activation-environment", "pulseaudio", "xset",
                     "gnome-keyring-daemon", "openbox", "dunst", "wmctrl"):
            self.program(name)
        # Only what is shorter than a second is waited for.
        self.program("sleep", 'case $1 in 0.*) exec /bin/sleep "$1" ;; esac')
        self.program("xdotool", "echo 1")
        self.program("python3", "exec /bin/sleep 60")
        self.program("../local/lib/mobile-os-shell/set-display-mode.sh")
        self.program("../local/lib/mobile-os-shell/native-storage.sh")
        self.program("../local/bin/mobile-os-shell")

    def put(self, name, text):
        path = self.phone / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        return path

    def program(self, name, body="exit 0"):
        self.put(f"usr/bin/{name}", f'#!/bin/sh\necho "{Path(name).name} $*" >> "{self.calls}"\n'
                                    f"{body}\n").chmod(0o755)

    def start(self, script, log=subprocess.PIPE, **environment):
        self.calls.write_text("")
        text = re.sub(r"(?<![\w/.])/(usr|run|sys|var|etc|home|proc|dev/input)/", rf"{self.phone}/\1/",
                      (ROOT / script).read_text())
        # This also waits for the end of everything that the script left running.
        result = subprocess.run(
            ["sh", self.put("script", text)], stdout=subprocess.PIPE, stderr=log, text=True, timeout=30,
            env={"PATH": f"{self.phone}/usr/bin:/usr/bin:/bin", "DBUS_SESSION_BUS_ADDRESS": "x",
                 **environment})
        self.called = self.calls.read_text()
        return result

    def native_session(self, **options):
        return self.start("os/oneplus12/native-session.sh", **options)

    def desktop_session(self, **environment):
        return self.start("os/virtual-phone/mobile-os-session.sh", **environment)

    def test_brightness_is_set_and_open_to_the_phone_user(self):
        self.native_session()
        brightness = self.phone / BACKLIGHT / "brightness"
        self.assertEqual(brightness.read_text(), "1400\n")
        self.assertIn(f"chgrp video {brightness}", self.called)
        self.assertEqual(brightness.stat().st_mode & 0o777, 0o664)

    def test_the_phone_user_gets_the_volume_keys_and_the_vibration_motor_only(self):
        for number, (name, mode) in enumerate((("gpio-keys", 0o640), ("qcom-hv-haptics", 0o660), ("touchpanel", 0o600))):
            self.put(f"sys/class/input/event{number}/device/name", name + "\n")
            self.put(f"dev/input/event{number}", "").chmod(0o600)
            self.native_session()
            device = self.phone / f"dev/input/event{number}"
            self.assertEqual(device.stat().st_mode & 0o777, mode, name)
            self.assertEqual(f"chgrp input {device}\n" in self.called, mode != 0o600, name)

    def test_the_log_has_space_of_its_own(self):
        log = self.put("var/log/direct-xinit.log", "begun\n")
        self.assertNotIn("error: ", self.native_session().stderr)
        self.assertEqual(log.read_text(), "begun\n")
        self.assertGreaterEqual(log.stat().st_blocks * 512, 1 << 20)

    def test_desktop_starts_without_what_it_does_not_need(self):
        for broken in ("dbus-daemon", "chgrp", "max_brightness", "dunstrc", "fallocate",
                       "../local/lib/mobile-os-shell/native-storage.sh"):
            with self.subTest(broken):
                self.setUp()
                self.assertNotIn("error: ", self.native_session().stderr)
                if broken == "max_brightness":
                    self.put(f"{BACKLIGHT}/max_brightness", "?")
                elif broken == "dunstrc":
                    (self.phone / "usr/local/lib/mobile-os-shell/dunstrc").unlink()
                else:
                    self.program(broken, "exit 1")
                result = self.native_session()
                self.assertIn("setpriv --reuid=mobile", self.called, result.stderr)
                self.assertIn("error: ", result.stderr)

    def test_missing_files_are_told(self):
        self.program("gdbus")
        self.desktop_session()
        self.assertNotIn("gdbus", self.called)
        self.put("run/tabula-home-missing", "")
        self.desktop_session()
        self.assertIn("Notifications.Notify -- Tabula 0", self.called)

    def test_the_camera_service_starts_as_root_where_it_is_installed(self):
        self.native_session()
        self.assertNotIn("camera-service", self.called)
        self.assertFalse((self.phone / "var/log/tabula-camera.log").exists())
        self.put("usr/local/lib/tabula-camera/bin/camera-service",
                 f'#!/bin/sh\necho "camera-service $*" >> "{self.calls}"\necho listening\n').chmod(0o755)
        self.assertNotIn("error: ", self.native_session().stderr)
        # The service runs beside the session, so its line comes when it comes. That it was started at all
        # says that root started it: the session's last step is to become the phone's user, and here that
        # step is a stand-in that starts nothing.
        log = self.phone / "var/log/tabula-camera.log"
        deadline = time.monotonic() + 20
        while "camera-service \n" not in self.calls.read_text() or not log.exists() or not log.read_text():
            self.assertLess(time.monotonic(), deadline, self.calls.read_text())
            time.sleep(0.02)
        self.assertEqual(log.read_text(), "listening\n")
        self.assertIn("setpriv --reuid=mobile", self.called)

    def test_the_graphics_chip_draws_only_if_its_driver_loads(self):
        self.native_session()
        self.assertNotIn("TABULA_GRAPHICS", self.called)
        for works in (True, False):
            self.program("../local/lib/tabula-graphics/bin/start-graphics", "exit 0" if works else "exit 1")
            self.assertNotIn("error: ", self.native_session().stderr)
            self.assertEqual(f"TABULA_GRAPHICS={self.phone}/usr/local/lib/tabula-graphics " in self.called, works)
            self.assertEqual("start-graphics settled\n" in self.called, works)

    def test_bluetooth_and_nfc_start_after_the_modem(self):
        self.put("dev/btpower", "")
        for name in ("modem", "bluetooth", "nfc"):
            self.program(f"../local/lib/tabula-{name}/bin/start-{name}")
        self.program("../local/lib/mobile-os-shell/autostart.sh")
        self.native_session()
        started = [line.split()[1] for line in self.called.splitlines() if line.startswith("autostart.sh")]
        self.assertEqual(started, ["modem", "bluetooth", "nfc"])

    def test_desktop_does_not_start_without_the_screen(self):
        self.program("xhost", "exit 1")
        self.assertNotEqual(self.native_session().returncode, 0)
        self.assertNotIn("setpriv", self.called)

    def test_shell_starts_without_what_it_does_not_need(self):
        for name in ("dbus-update-activation-environment", "pulseaudio", "xset",
                     "../local/lib/mobile-os-shell/set-display-mode.sh"):
            with self.subTest(name):
                self.setUp()
                self.program(name, "exit 1")
                result = self.desktop_session(MOBILE_OS_VIRTUAL_PHONE="1")
                self.assertIn("\nmobile-os-shell", self.called, result.stderr)
                self.assertIn(f"{Path(name).name} failed", result.stderr)

    def test_first_process_learns_that_the_shell_did_not_crash(self):
        note = self.phone / "ended"
        for body, ended in (("exit 0", True), ("exit 101", False), ("kill -9 $$", False)):
            with self.subTest(body):
                note.unlink(missing_ok=True)
                self.program("../local/bin/mobile-os-shell", body)
                result = self.desktop_session(TABULA_SHELL_ENDED=str(note))
                self.assertEqual((note.exists(), result.returncode == 0), (ended, ended))
        self.program("../local/bin/mobile-os-shell")
        self.assertEqual(self.desktop_session().returncode, 0)

    def shell_waits_for(self, *programs, times=1):
        started = " && ".join(f'[ "$(grep -c "{name}" "{self.calls}")" -ge {times} ]' for name in programs)
        self.program("../local/bin/mobile-os-shell",
                     f"for i in $(seq 500); do {started} && break; /bin/sleep 0.02; done")

    def test_what_crashes_starts_again_and_all_ends_with_the_shell(self):
        parts = ("openbox --config-file", "dunst -conf", "clock-service.py present", "clock-service.py run",
                 "volume-key-monitor.py")
        # The first of each of them fails, and the second stays.
        for name in "openbox", "dunst", "python3":
            self.program(name, f'[ "$(grep -c "{name} $*" "{self.calls}")" = 1 ] && exit 1; exec /bin/sleep 60')
        self.shell_waits_for(*parts, times=2)
        result = self.desktop_session()
        for part in parts:
            self.assertEqual(self.called.count(part), 2, self.called)
        self.assertEqual(result.stderr.count("error: starting this again: "), len(parts))

    def test_a_log_that_takes_nothing_more_ends_nothing(self):
        for name in "dbus-daemon", "chgrp", "install", "xset":
            self.program(name, "exit 1")
        self.program("openbox", f'[ "$(grep -c openbox "{self.calls}")" -lt 3 ] && exit 1; exec /bin/sleep 60')
        self.shell_waits_for("openbox", times=3)
        with open("/dev/full", "w") as full:
            self.native_session(log=full)
            self.assertIn("setpriv --reuid=mobile", self.called)
            self.assertEqual(self.desktop_session(log=full).returncode, 0)
            self.assertEqual(self.called.count("openbox --config-file"), 3)

    def test_pause_before_a_new_start_is_short_again_after_a_long_run(self):
        self.program("openbox", f"""case $(grep -c openbox "{self.calls}") in
            1|2|3) exit 1 ;;
            4) echo "615.00 80.00" > "{self.phone}/proc/uptime"; exit 1 ;;
            5) exit 1 ;;
        esac
        exec /bin/sleep 60""")
        self.shell_waits_for("openbox", times=6)
        self.desktop_session()
        pauses = [line.split()[1] for line in self.called.splitlines() if line.startswith("sleep ")]
        self.assertEqual([pause for pause in pauses if pause != "0.1"], ["1", "2", "4", "1", "2"])

    def test_nothing_outlives_a_session_that_ends_at_once(self):
        text = (ROOT / "os/virtual-phone/mobile-os-session.sh").read_text()
        functions = text[text.index("complain() {"):text.index("\nparts=\n")]
        # The signal comes within the first two milliseconds. What is left over keeps the output open.
        subprocess.run(["sh", "-euc", functions + """
            for i in $(seq 100); do
                keep_running /bin/sleep 30 & part=$!
                n=0; while [ "$n" -lt $((i * 10)) ]; do n=$((n + 1)); done
                kill "$part"
            done"""], capture_output=True, check=True, timeout=15)

    def test_what_ends_by_itself_stays_away(self):
        self.shell_waits_for("dunst -conf", "clock-service.py run")
        self.assertNotIn("again", self.desktop_session().stderr)
        self.assertEqual(self.called.count("dunst -conf"), 1)

    def test_clock_rings_where_there_is_no_systemd(self):
        # NetworkManager's helper netplan creates this folder, also where there is no systemd.
        (self.phone / "run/systemd/system").mkdir(parents=True)
        self.shell_waits_for("clock-service.py present", "clock-service.py run", "volume-key-monitor.py")
        self.desktop_session()
        self.assertIn("clock-service.py present", self.called)
        self.assertIn("clock-service.py run\n", self.called)
        self.put("proc/1/comm", "systemd\n")
        self.shell_waits_for("clock-service.py present", "volume-key-monitor.py")
        self.desktop_session()
        self.assertIn("clock-service.py present", self.called)
        self.assertNotIn("clock-service.py run", self.called)


if __name__ == "__main__":
    unittest.main()
