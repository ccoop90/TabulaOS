#!/usr/bin/env python3
"""The steps that bring up the OnePlus 12's cameras, with a folder in place of the phone and stand-ins for the
launcher of the Android corner, for the corner itself and for the commands that would change this computer.
At the end, the same with root's helper in front of the steps, as Vision's request sets them going."""
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import select
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
import unittest

STEPS = Path(__file__).resolve().parents[1] / "os/oneplus12/camera/camera-steps.sh"
SERVICE = STEPS.with_name("camera-service.py")
CONFIGURATION = "odm/etc/camera/CameraHWConfiguration.config"
# Made up, with what matters of the real one: the list of cameras in one section, and a later one that
# must stay as it is.
ANDROIDS_CONFIGURATION = """[First]
cameraid = 9;

[3rduseSWfd]
#3rd apk front use swfd
  cameraid = 1;

[Later]
cameraid = 4;
"""
MODULES = "/vendor_dlkm/lib/modules"
DEPENDENCIES = (f"{MODULES}/other.ko: {MODULES}/camera.ko\n"
                f"{MODULES}/camera.ko: {MODULES}/cam-needs.ko {MODULES}/synx-driver.ko {MODULES}/ipclite.ko "
                f"{MODULES}/smmu_proxy_dlkm.ko\n")
STABILIZER = ("[  780.452036] CAM_ERR: CAM-OIS: InitOISResource: 3768: create sem1217s ois download fw thread "
              "for sem1217\n"
              "[  780.489193] CAM_ERR: CAM-OIS: sem1217s_fw_download: 232: version is the same, no need to update\n")
STABILIZER_ENDED = ("[  780.489381] CAM_INFO: CAM-OIS: update_ois_firmware_1217s: 3627: "
                    "exit update_ois_firmware_1217s rc:0\n")
# What loading the drivers asks of the launcher, in this order.
LOADING = ["tabula-android firmware CAMERA_ICP.elf CAMERA_ICP.mbn", "tabula-android drivers ipclite",
           "tabula-android drivers synx-driver", "tabula-android drivers smmu_proxy_dlkm",
           "tabula-android drivers camera"]

# Stand-ins. $TEST is the test's folder and $PHONE the folder in place of the phone.
LAUNCHER = r'''#!/bin/sh
echo "tabula-android $*" >> "$TEST/calls"
M=$PHONE/run/tabula-android
case $1 in
mount)
    [ ! -e "$TEST/no-mount" ] || exit 1
    [ ! -e "$TEST/slow-mount" ] || /bin/sleep 0.5
    mkdir -p "$M/data"
    [ -e "$M/attached" ] || cp -a "$TEST/android/." "$M/"
    touch "$M/attached"
    ;;
release) rm -f "$M/attached" ;;
firmware) ;;
drivers)
    [ ! -e "$TEST/no-$2" ] || exit 1
    # Loading cannot be interrupted. "loading" says that it has begun.
    [ ! -e "$TEST/slow-$2" ] || (trap '' TERM; : > "$TEST/loading"; /bin/sleep "$(cat "$TEST/slow-$2")")
    mkdir -p "$PHONE/sys/module/$(echo "$2" | tr - _)"
    if [ "$2" = synx-driver ]; then touch "$PHONE/dev/synx_device"; fi
    if [ "$2" = camera ]; then
        [ -e "$TEST/no-devices" ] ||
            touch "$PHONE/dev/video0" "$PHONE/dev/video1" "$PHONE/dev/media0" "$PHONE/dev/v4l-subdev0"
        # Its control files in /proc, which the driver lets every program write.
        mkdir -p "$PHONE/proc/OIS"
        touch "$PHONE/proc/OIS/OISControl" "$PHONE/proc/OIS/OISControl_tele" "$PHONE/proc/cam_kern_fb"
        /bin/chmod 777 "$PHONE/proc/OIS/OISControl" "$PHONE/proc/OIS/OISControl_tele"
        /bin/chmod 755 "$PHONE/proc/OIS"
        /bin/chmod 664 "$PHONE/proc/cam_kern_fb"
        cat "$TEST/driver-says" >> "$PHONE/dev/kmsg"
    fi
    ;;
run)
    shift
    view=$M
    if [ "$1" = --instead ]; then view=$2; shift 2; echo "instead: /$CONFIGURATION"; fi
    shift
    case "$*" in
    */seal) cat "$TEST/seal"; grep -q -x "seal: holds" "$TEST/seal" ;;
    "/system/bin/sh -c "*)
        # What the corner sees of Android. It cannot write there.
        [ -e "$TEST/corner-can-write" ] || chmod a-w "$view/$CONFIGURATION"
        sh -c "$(printf '%s' "$3" | sed "s| /odm/| $view/odm/|g")"
        ;;
    *)
        # The corner. Ended from outside, everything in it ends at once, with no time to close a camera. A
        # program in the background gets the input only when it is told to.
        exec 5<&0
        "$PYTHON" "$TEST/corner.py" "$@" <&5 5<&- &
        inside=$!
        trap 'kill -KILL $inside 2>/dev/null; exit 143' TERM
        wait $inside
        ;;
    esac
    ;;
esac
'''
# The corner with our camera program in it: takes one request for a camera after the other from the input, writes
# frames into the pipe that each one names until its reader leaves, and answers in the open file 3. "corner.frames"
# holds after how many frames a camera ends by itself, "corner.result" what the corner ends with, and "corner.slow"
# how many seconds Android's services take before our program starts.
CORNER = r'''import os, sys, time
test, phone = os.environ["TEST"], os.environ["PHONE"]
def setting(name, otherwise=None):
    try:
        return open(f"{test}/corner.{name}").read().strip()
    except OSError:
        return otherwise
def answer(text):
    os.write(3, f"{text}\n".encode())
time.sleep(float(setting("slow", "0")))
if setting("gentle") is not None:
    # Found as our camera program, which closes the camera when it is asked to stop: at any moment from the one
    # at which it can be found, also in the middle of a line that it is writing.
    import signal
    def leave(*_):
        os.write(1, b"camera: closed\ntabula-camera: 0\n")
        os._exit(0)
    signal.signal(signal.SIGTERM, leave)
    os.makedirs(f"{phone}/proc/{os.getpid()}")
    open(f"{phone}/proc/{os.getpid()}/comm", "w").write(f"binder:{os.getpid()}_2\n")
    open(f"{phone}/proc/{os.getpid()}/cmdline", "w").write("/data/nativetest64/vendor/tabula-camera\0serve\0")
print("SM: servicemanager says a line", flush=True)
print("CP1: 12-30 12:00:00.000  E CamX: [ERROR] a complaint of the camera service", flush=True)
print("CP1: ro.boot.serialno=PRIVATE", flush=True)
print("our program: ro.boot.serialno PRIVATE", flush=True)
answer("ready")
for line in sys.stdin:
    word, name, size, out = line.split()
    assert word == "stream" and out.startswith("/data/"), line
    print(f"camera: opened {name} {size}", flush=True)
    if setting("says"):
        print(setting("says"), flush=True)
    if setting("kernel"):
        open(f"{phone}/dev/kmsg", "a").write(setting("kernel") + "\n")
    pipe = os.open(f"{phone}/run/tabula-android{out}", os.O_WRONLY)
    frames, count = setting("frames"), 0
    try:
        while frames is None or count < int(frames):
            os.write(pipe, bytes([count % 256]) * 4096)
            count += 1
            time.sleep(0.01)
    except BrokenPipeError:
        pass
    os.close(pipe)
    print("camera: closed", flush=True)
    answer("off 0")
print("tabula-camera: " + setting("result", "0"), flush=True)
sys.exit(int(setting("result", "0")))
'''
COMMANDS = {
    # With "slow-dmesg", it takes so many seconds.
    "dmesg": '[ ! -e "$TEST/slow-dmesg" ] || /bin/sleep "$(cat "$TEST/slow-dmesg")"; cat "$PHONE/dev/kmsg"',
    "timeout": 'shift 3; exec "$@"',
    # The note about the drivers stays for twenty seconds, and a corner that was asked to end has five times
    # two: here, a moment each ("settle" and "round" say how long, if not half a second and four tenths). A
    # second is no time at all here. With "modem-starts-for", the modem's own note goes after so many of them.
    "sleep": """case $1 in
20) /bin/sleep "$(cat "$TEST/settle" 2>/dev/null || echo 0.5)" ;;
2) exec /bin/sleep "$(cat "$TEST/round" 2>/dev/null || echo 0.4)" ;;
1) [ ! -e "$TEST/modem-starts-for" ] ||
       [ "$(grep -c -x 'sleep 1' "$TEST/calls")" -lt "$(cat "$TEST/modem-starts-for")" ] ||
       rm -f "$PHONE/var/lib/tabula-modem/starting" ;;
esac""",
    "chown": "", "sync": "", "udevadm": "",
    # With "proc-stays-open", the kernel does not take a change to who may use a file in /proc, and with
    # "dev-stays-open" none to who may use a device.
    "chmod": '''case "$*" in
*"$PHONE"/proc/*) [ ! -e "$TEST/proc-stays-open" ] || exit 0 ;;
*"$PHONE"/dev/*) [ ! -e "$TEST/dev-stays-open" ] || exit 0 ;;
esac
exec /bin/chmod "$@"''',
}
# The devices that the stand-in for the launcher makes when the drivers load.
DEVICES = ("video0", "video1", "media0", "v4l-subdev0", "synx_device")
# The camera driver's control files in /proc, and who may use each once the drivers are loaded: root alone.
CONTROL_FILES = {"OIS": 0o700, "OIS/OISControl": 0o700, "OIS/OISControl_tele": 0o700, "cam_kern_fb": 0o600}


def end_group(group):
    """Ends every process of a group that a test started, and waits until all of them have gone.

    A step leaves a helper behind that takes its note away twenty seconds later, and the stand-ins write down
    each call. Nothing of that may still write into the test's folder while the folder is removed.
    """
    try:
        os.killpg(group, signal.SIGKILL)
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            os.killpg(group, 0)
            time.sleep(0.005)
    except ProcessLookupError:
        pass


class Phone(unittest.TestCase):
    """The folder in place of the phone, and the stand-ins."""

    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.phone = self.root / "phone"
        self.android = self.phone / "run/tabula-android"
        self.ours = self.phone / "run/tabula-camera"
        self.note = self.phone / "var/lib/tabula-camera/starting"
        for folder in ("dev", "run", "sys/module/cam_needs", "sys/class/block/sda13", "sys/class/block/sda14"):
            (self.phone / folder).mkdir(parents=True)
        # Processes that are no corner: with a name that only begins like the launcher's, with its name in
        # their words, and a launcher that has ended and was not collected yet.
        for number, name, state in ((1, "init", "S"), (700, "tabula-android-", "S"), (701, "sh", "S"),
                                    (702, "tabula-android", "Z")):
            self.process(number, name, state)
        self.put("phone/proc/701/cmdline", "sh\0-c\0tabula-android run /own\0")
        self.put("phone/proc/self/comm", "tabula-android\n")
        (self.phone / "sys/class/block/sda13/uevent").write_text("MAJOR=8\nPARTNAME=super\n")
        (self.phone / "sys/class/block/sda14/uevent").write_text("MAJOR=8\nPARTNAME=userdata\n")
        for name in ("dev/sda13", "dev/kmsg", "dev/video-of-another-driver"):
            (self.phone / name).write_text("")
        self.files = {CONFIGURATION: ANDROIDS_CONFIGURATION, "vendor_dlkm/lib/modules/modules.dep": DEPENDENCIES,
                      "vendor_dlkm/lib/modules/camera.ko": "the driver", "vendor/bin/hw/camera-service": "the service",
                      "vendor/firmware/CAMERA_ICP.elf": "firmware", "vendor/firmware/CAMERA_ICP.mbn": "firmware",
                      "vendor/firmware/other.mbn": "not the cameras'"}
        for name, text in self.files.items():
            self.put(f"android/{name}", text)
        tried = ["vendor_dlkm/lib/modules/camera.ko", "vendor/bin/hw/camera-service", "vendor/firmware/CAMERA_ICP.elf"]
        self.put("files/etc/android-files.sha256", "".join(
            f"{hashlib.sha256(self.files[name].encode()).hexdigest()}  {name}\n" for name in tried))
        self.put("files/bin/tabula-android", LAUNCHER).chmod(0o755)
        self.put("corner.py", CORNER)
        self.put("seal", "seal: privileges: now 0x0\nseal: holds\n")
        self.put("driver-says", STABILIZER + STABILIZER_ENDED)
        for name, body in COMMANDS.items():
            self.put(f"commands/{name}", f'#!/bin/sh\necho "{name} $*" >> "$TEST/calls"\n{body}\n').chmod(0o755)
        self.environment = {
            **os.environ, "TEST": str(self.root), "PHONE": str(self.phone), "PYTHON": sys.executable,
            "CONFIGURATION": CONFIGURATION, "TABULA_CAMERA_SYSTEM": str(self.phone),
            "TABULA_CAMERA_LIBRARY": str(self.root / "files"), "TABULA_CAMERA_PATH": f"{self.root / 'commands'}:"}
        self.pipe = self.android / "data/local/tmp/feed.nv12"

    def process(self, number, name, state):
        self.put(f"phone/proc/{number}/comm", f"{name}\n")
        self.put(f"phone/proc/{number}/stat", f"{number} ({name}) {state} 1 {number} {number} 0 -1 4194560 0 0\n")

    def put(self, name, text):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        return path

    def step(self, *words):
        """One step to its end, in a group of its own: what it leaves behind ends with the test."""
        step = subprocess.Popen(["sh", STEPS, *words], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                stderr=subprocess.PIPE, text=True, env=self.environment, start_new_session=True)
        self.addCleanup(end_group, step.pid)
        try:
            said, complaints = step.communicate(timeout=30)
        except subprocess.TimeoutExpired:
            step.kill()
            step.communicate()
            raise
        if words[0] != "corner":
            self.assertEqual(complaints, "")
        return subprocess.CompletedProcess(step.args, step.returncode, said, complaints)

    def said(self, result):
        """What a step said. The output of the step "corner" is our program's, and it says its own aside."""
        return result.stderr if result.args[2] == "corner" else result.stdout

    def calls(self, start="tabula-android "):
        path = self.root / "calls"
        return [line for line in path.read_text().splitlines() if line.startswith(start)] if path.exists() else []

    def loaded(self):
        return sorted(path.name for path in (self.phone / "sys/module").iterdir())

    def control_files(self):
        return {name: (self.phone / "proc" / name).stat().st_mode & 0o777 for name in CONTROL_FILES}

    def devices(self):
        return {name: (self.phone / "dev" / name).stat().st_mode & 0o777 for name in DEVICES}


class StepsTests(Phone):
    # --- check

    def test_check_attaches_android_and_finds_everything_in_order(self):
        result = self.step("check")
        self.assertEqual(result.returncode, 0, result.stdout)
        self.assertEqual(result.stdout.splitlines(), [
            "camera: all 3 files of Android are the tried ones", "camera: the corner is sealed",
            "camera: the corner has its own version of Android's camera configuration"])
        self.assertEqual(self.calls()[0], f"tabula-android mount {self.phone}/dev/sda13")
        self.assertEqual(self.loaded(), ["cam_needs"])

    def test_the_corner_gets_every_camera_in_the_list_and_android_keeps_its_own(self):
        self.step("check")
        own = (self.ours / "instead" / CONFIGURATION).read_text()
        self.assertEqual(own, ANDROIDS_CONFIGURATION.replace("  cameraid = 1;", "  cameraid = 0; 1; 2; 3; 4; 5;"))
        self.assertEqual((self.android / CONFIGURATION).read_text(), ANDROIDS_CONFIGURATION)
        self.assertIn(f"run --instead {self.ours}/instead {self.root}/files/own /system/bin/sh -c", self.calls()[-1])
        self.assertEqual((self.ours / "instead").stat().st_mode & 0o777, 0o700)
        self.assertEqual((self.ours / "log").stat().st_mode & 0o777, 0o700)

    def test_another_android_than_the_tried_one_is_refused(self):
        self.put("android/vendor/bin/hw/camera-service", "another service")
        result = self.step("check")
        self.assertEqual(result.returncode, 5)
        self.assertIn("files of this phone's Android are not the ones that the camera was tried with", result.stdout)
        self.assertIn("vendor/bin/hw/camera-service: FAILED", result.stdout)
        self.assertEqual(len(self.calls()), 1, "nothing of it may run")

    def test_a_file_of_android_that_is_missing_is_refused(self):
        (self.root / "android/vendor/firmware/CAMERA_ICP.elf").unlink()
        self.assertEqual(self.step("check").returncode, 5)

    def test_a_corner_that_is_not_sealed_is_refused(self):
        for said in ("seal: the restart call: NOT REFUSED\nseal: BROKEN\n", "tabula-android: unshare: no\n", ""):
            with self.subTest(said):
                self.put("seal", said)
                result = self.step("check")
                self.assertEqual(result.returncode, 1)
                self.assertEqual(result.stdout.splitlines()[-1], "camera: the corner is not sealed")

    def test_a_configuration_without_the_list_is_refused(self):
        for text in (ANDROIDS_CONFIGURATION.replace("[3rduseSWfd]", "[Renamed]"),
                     ANDROIDS_CONFIGURATION.replace("  cameraid = 1;", "")):
            with self.subTest(text):
                self.put(f"android/{CONFIGURATION}", text)
                result = self.step("check")
                self.assertEqual(result.returncode, 1)
                self.assertIn("Android's camera configuration is not as expected", result.stdout)

    def test_a_corner_that_can_write_its_configuration_is_refused(self):
        self.put("corner-can-write", "")
        result = self.step("check")
        self.assertEqual(result.returncode, 1)
        self.assertIn("the corner does not have its own version", result.stdout)

    def test_without_android_nothing_goes_on(self):
        self.put("no-mount", "")
        (self.phone / "dev/video0").write_text("")
        for word in ("check", "corner"):
            result = self.step(word)
            self.assertEqual((result.returncode, self.said(result).splitlines()[-1]),
                             (1, "camera: could not attach Android's partitions"))
        (self.phone / "sys/class/block/sda13/uevent").write_text("PARTNAME=other\n")
        self.assertEqual(self.step("check").stdout, "camera: no super partition\n")

    # --- drivers

    def drivers(self):
        self.assertEqual(self.step("check").returncode, 0)
        return self.step("drivers")

    def test_the_drivers_load_in_their_order_and_their_devices_are_roots_alone(self):
        another = (self.phone / "dev/video-of-another-driver").stat().st_mode
        result = self.drivers()
        self.assertEqual(result.returncode, 0, result.stdout)
        self.assertEqual(self.calls()[-5:], LOADING)
        self.assertIn("camera: the stabilizer check has ended", result.stdout)
        self.assertIn("version is the same, no need to update", result.stdout)
        self.assertIn("camera: the drivers are loaded: 5 new devices", result.stdout)
        # Each of them once: here nothing keeps a new device to root from the start, as the udev rule does.
        self.assertTrue(result.stdout.endswith("found open to other programs and closed: 5\n"), result.stdout)
        self.assertEqual(self.devices(), dict.fromkeys(DEVICES, 0o600))
        self.assertEqual({call.split()[-1] for call in self.calls("chown 0:0 ")},
                         {f"{self.phone}/dev/{name}" for name in DEVICES})
        self.assertEqual((self.phone / "dev/video-of-another-driver").stat().st_mode, another)
        # udev gives a new device to the group "video" a moment after it has appeared: it is waited for first.
        calls = self.calls("")
        after = calls[calls.index("tabula-android drivers camera") + 1:]
        self.assertEqual(after[:2], ["sleep 0.2", "udevadm settle --timeout=10"])
        self.assertTrue(after[2].startswith("chown 0:0 "), after[2])

    def test_devices_that_were_opened_to_others_again_are_closed_before_a_camera_is_used(self):
        self.assertEqual(self.drivers().returncode, 0)
        for step in ("drivers", "corner", "look"):
            with self.subTest(step):
                for name in DEVICES:
                    (self.phone / "dev" / name).chmod(0o660)
                again = "camera: devices found open to other programs again and closed: 5\n"
                if step == "drivers":
                    self.assertEqual(self.step("drivers").stdout, again + "camera: the drivers were loaded before\n")
                elif step == "corner":
                    result, said, _ = self.corner(loaded=True)
                    self.assertEqual(result, 0, said)
                    self.assertTrue(said.startswith(again), said)
                    calls = self.calls("")
                    corner = next(place for place, call in enumerate(calls) if "start.sh" in call)
                    self.assertTrue(all(place < corner for place, call in enumerate(calls)
                                        if call.startswith(("chmod 600 ", "chown 0:0 "))))
                else:
                    # Between two cameras of a corner that stays.
                    result = self.step("look")
                    self.assertEqual((result.returncode, result.stdout), (0, again))
                self.assertEqual(self.devices(), dict.fromkeys(DEVICES, 0o600))

    def test_devices_that_stay_open_to_others_are_no_cameras(self):
        self.assertEqual(self.drivers().returncode, 0)
        (self.phone / "dev/media0").chmod(0o660)
        self.put("dev-stays-open", "")
        expected = (1, f"camera: {self.phone}/dev/media0 is still open to other programs\n")
        self.put("phone/run/tabula-camera/log/mark", "tabula-camera corner-120000 1\n")
        for word in ("drivers", "corner", "look"):
            with self.subTest(word):
                result = self.step(word)
                self.assertEqual((result.returncode, self.said(result)), expected)
        self.assertFalse(any("start.sh" in call for call in self.calls()), "no corner may start")

    def test_fresh_drivers_whose_devices_stay_open_to_others_are_no_cameras(self):
        self.put("dev-stays-open", "")
        result = self.drivers()
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertEqual(result.stdout.splitlines()[-1],
                         f"camera: {self.phone}/dev/media0 is still open to other programs")
        self.assertNotIn("the drivers are loaded", result.stdout)
        self.assertFalse(self.note.exists())

    def test_the_drivers_control_files_become_roots_alone(self):
        self.assertEqual(self.drivers().returncode, 0)
        self.assertEqual(self.control_files(), CONTROL_FILES)
        # Also those of drivers that were loaded before, by whatever.
        for name in CONTROL_FILES:
            (self.phone / "proc" / name).chmod(0o777)
        result = self.step("drivers")
        self.assertEqual((result.returncode, result.stdout), (0, "camera: the drivers were loaded before\n"))
        self.assertEqual(self.control_files(), dict.fromkeys(CONTROL_FILES, 0o700))

    def test_control_files_that_stay_open_to_every_program_are_no_cameras(self):
        self.put("proc-stays-open", "")
        result = self.drivers()
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertEqual(result.stdout.splitlines()[-1],
                         f"camera: {self.phone}/proc/OIS is still open to every program")
        self.assertNotIn("the drivers are loaded", result.stdout)
        self.assertFalse(self.note.exists())
        # And not at the next try, when the drivers are loaded already.
        result = self.step("drivers")
        self.assertEqual((result.returncode, result.stdout),
                         (1, f"camera: {self.phone}/proc/OIS is still open to every program\n"))
        (self.root / "proc-stays-open").unlink()
        self.assertEqual(self.step("drivers").returncode, 0)
        self.assertEqual(self.control_files(), CONTROL_FILES)

    def test_a_note_stays_while_the_drivers_load_and_a_little_longer(self):
        self.put("driver-says", f'{STABILIZER}{STABILIZER_ENDED}note: $(ls "{self.note}")\n')
        (self.root / "files/bin/tabula-android").write_text(LAUNCHER.replace(
            'cat "$TEST/driver-says"', f'echo "note: $(ls {self.note})"'))
        self.assertEqual(self.drivers().returncode, 0)
        self.assertIn(f"note: {self.note}", (self.phone / "dev/kmsg").read_text())
        self.assertTrue(self.note.exists())
        deadline = time.monotonic() + 10
        while self.note.exists():
            self.assertLess(time.monotonic(), deadline)
            time.sleep(0.05)

    def test_after_a_restart_while_they_loaded_one_try_is_left_out(self):
        self.assertEqual(self.step("check").returncode, 0)
        self.note.parent.mkdir(parents=True)
        self.note.write_text("")
        result = self.step("drivers")
        self.assertEqual(result.returncode, 4)
        self.assertIn("left out this time, because the phone restarted while the drivers loaded last time",
                      result.stdout)
        self.assertEqual(self.loaded(), ["cam_needs"])
        self.assertFalse(self.note.exists())
        self.assertEqual(self.step("drivers").returncode, 0)
        self.assertIn("camera", self.loaded())

    # udev's own rules file for video devices, as Ubuntu has it, and Tabula's file of the same name.
    UDEVS_RULES = ('ACTION=="remove", GOTO="persistent_v4l_end"\nSUBSYSTEM!="video4linux", '
                   'GOTO="persistent_v4l_end"\n\nIMPORT{program}="v4l_id $devnode"\n\nLABEL="persistent_v4l_end"\n')
    TABULAS_RULES = STEPS.with_name("60-persistent-v4l.rules")

    def refused_for(self, *files):
        """That the step loads nothing and says why, naming these rules files."""
        result = self.drivers()
        self.assertEqual(result.returncode, 1, result.stdout)
        first, second = result.stdout.splitlines()
        self.assertEqual(first, "camera: udev would open the camera devices while their driver loads, which can "
                                "restart the phone: v4l_id in " + " ".join(str(self.phone / file) for file in files))
        self.assertIn("nothing is loaded", second)
        self.assertEqual(self.loaded(), ["cam_needs"])
        self.assertFalse(any(" drivers " in call or " firmware " in call for call in self.calls()))
        self.assertFalse(self.note.exists())

    def test_no_driver_loads_while_udev_would_open_the_new_devices(self):
        # The helper that udev runs on every new video device opens it, and the camera driver's device of
        # its image processor is there before it can be opened: the kernel stopped and the phone restarted.
        self.put("phone/usr/lib/udev/rules.d/60-persistent-v4l.rules", self.UDEVS_RULES)
        self.put("phone/usr/lib/udev/rules.d/50-udev-default.rules", 'SUBSYSTEM=="video4linux", GROUP="video"\n')
        self.refused_for("usr/lib/udev/rules.d/60-persistent-v4l.rules")
        # A try that was refused has not used up the one that is left out after a restart during the load.
        self.note.parent.mkdir(parents=True)
        self.note.write_text("")
        self.assertEqual(self.step("drivers").returncode, 1)
        self.assertTrue(self.note.exists())
        self.note.unlink()
        # With Tabula's file in /etc, udev's own is switched off, and the drivers load.
        self.put("phone/etc/udev/rules.d/60-persistent-v4l.rules", self.TABULAS_RULES.read_text())
        result = self.step("drivers")
        self.assertEqual(result.returncode, 0, result.stdout)
        self.assertEqual(self.calls()[-5:], LOADING)

    def test_tabulas_rules_file_runs_nothing(self):
        lines = [line for line in self.TABULAS_RULES.read_text().splitlines() if line.strip()]
        self.assertTrue(lines)
        self.assertTrue(all(line.startswith("#") for line in lines), "a rule in it would not switch udev's file off")
        # The name is the one of udev's own file, where this computer has it.
        udevs = Path("/usr/lib/udev/rules.d") / self.TABULAS_RULES.name
        if udevs.exists():
            self.assertIn("v4l_id", udevs.read_text())

    def test_a_file_stands_for_those_of_its_name_in_udevs_later_folders_only(self):
        self.put("phone/usr/lib/udev/rules.d/60-persistent-v4l.rules", self.UDEVS_RULES)
        # An empty file in the folder for the time until the next restart switches it off as well, and so does a
        # link to the null device, which is the usual way.
        for switch in ("file", "link"):
            with self.subTest(switch):
                masking = self.phone / "run/udev/rules.d/60-persistent-v4l.rules"
                masking.parent.mkdir(parents=True, exist_ok=True)
                masking.unlink(missing_ok=True)
                if switch == "file":
                    masking.write_text("")
                else:
                    masking.symlink_to("/dev/null")
                self.assertEqual(self.step("check").returncode, 0)
                self.assertEqual(self.helper_rules(), "")
        # Further up, udev's own file is back: /etc comes first.
        self.put("phone/etc/udev/rules.d/60-persistent-v4l.rules", self.UDEVS_RULES)
        self.assertEqual(self.helper_rules().split(), [f"{self.phone}/etc/udev/rules.d/60-persistent-v4l.rules"])

    def helper_rules(self):
        """What the step's own look at udev's rules names, without a step around it."""
        script = STEPS.read_text()
        function = script[script.index("helper_rules() {"):]
        function = function[:function.index("\n}\n") + 3]
        return subprocess.run(["sh", "-c", f'S="$PHONE"\n{function}helper_rules'], env=self.environment, text=True,
                              stdout=subprocess.PIPE, check=True).stdout.strip()

    def test_the_helper_under_another_name_and_what_only_looks_like_it(self):
        # A rule of another file that runs it counts, in whichever of udev's folders.
        for folder in ("etc", "run", "usr/local/lib", "usr/lib"):
            with self.subTest(folder):
                rules = self.put(f"phone/{folder}/udev/rules.d/61-more.rules",
                                 'SUBSYSTEM=="video4linux", IMPORT{program}="/usr/lib/udev/v4l_id $devnode"\n')
                self.assertEqual(self.helper_rules(), str(rules))
                rules.unlink()
        # A line that is switched off does not, nor a file that udev does not read.
        self.put("phone/etc/udev/rules.d/61-more.rules", '# IMPORT{program}="v4l_id $devnode"\n  #v4l_id\n')
        self.put("phone/etc/udev/rules.d/62-more.rules.dpkg-old", 'IMPORT{program}="v4l_id $devnode"\n')
        self.put("phone/etc/udev/v4l_id.rules", 'IMPORT{program}="v4l_id $devnode"\n')
        self.assertEqual(self.helper_rules(), "")
        # A rule counts whatever stands before the helper's name in its line.
        rules = self.put("phone/etc/udev/rules.d/64-more.rules", 'ENV{NOTE}=="a#b", IMPORT{program}="v4l_id $devnode"\n')
        self.assertEqual(self.helper_rules(), str(rules))
        rules.unlink()
        # A folder of the name, or a link that leads nowhere, is not taken to switch anything off (udev 255
        # lets them, but nothing says that it has to): the file below still counts.
        self.put("phone/usr/lib/udev/rules.d/65-more.rules", 'IMPORT{program}="v4l_id $devnode"\n')
        for kind in ("folder", "link"):
            with self.subTest(kind):
                above = self.phone / "etc/udev/rules.d/65-more.rules"
                if kind == "folder":
                    above.mkdir()
                else:
                    above.rmdir()
                    above.symlink_to("nowhere")
                self.assertEqual(self.helper_rules(), f"{self.phone}/usr/lib/udev/rules.d/65-more.rules")
        (self.phone / "etc/udev/rules.d/65-more.rules").unlink()
        (self.phone / "usr/lib/udev/rules.d/65-more.rules").unlink()
        # Two files that run it are both named.
        self.put("phone/etc/udev/rules.d/63-more.rules", 'RUN+="v4l_id $devnode"\n')
        self.put("phone/usr/lib/udev/rules.d/60-persistent-v4l.rules", self.UDEVS_RULES)
        self.refused_for("etc/udev/rules.d/63-more.rules", "usr/lib/udev/rules.d/60-persistent-v4l.rules")

    def test_drivers_that_are_loaded_are_used_whatever_udev_would_do(self):
        # The opening that matters comes while the driver loads: afterwards its devices can be opened.
        self.assertEqual(self.drivers().returncode, 0)
        self.put("phone/usr/lib/udev/rules.d/60-persistent-v4l.rules", self.UDEVS_RULES)
        result = self.step("drivers")
        self.assertEqual((result.returncode, result.stdout), (0, "camera: the drivers were loaded before\n"))

    def started(self, *words):
        """A step that runs in a group of its own, so that all it leaves behind can be asked to end, or ended."""
        step = subprocess.Popen(["sh", STEPS, *words], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
                                env=self.environment, start_new_session=True)

        def end():
            try:
                os.killpg(step.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            step.wait()
            step.stdout.close()
            end_group(step.pid)

        self.addCleanup(end)
        return step

    def test_switching_the_phone_off_while_the_drivers_load_is_no_crash(self):
        self.assertEqual(self.step("check").returncode, 0)
        self.put("slow-camera", "5")
        # The phone's start program asks every process to end, and two seconds later it ends what is left. The
        # note does not depend on what else was asked: the step alone is enough.
        loading = self.root / "loading"
        for asked in (os.killpg, os.kill):
            with self.subTest(asked=asked.__name__):
                step = self.started("drivers")
                # Not before the camera driver loads and can no longer be interrupted.
                deadline = time.monotonic() + 20
                while not loading.exists():
                    self.assertIsNone(step.poll(), "the step ended before the camera driver loaded")
                    self.assertLess(time.monotonic(), deadline, f"the camera driver never loaded: {self.calls()}")
                    time.sleep(0.005)
                loading.unlink()
                self.assertTrue(self.note.exists())
                begun = time.monotonic()
                asked(step.pid, signal.SIGTERM)
                self.assertEqual(step.wait(timeout=10), 143)
                self.assertLess(time.monotonic() - begun, 1.5, "the driver was still loading; the note cannot wait")
                self.assertFalse(self.note.exists())
                # What is still loading ends before the next try.
                end_group(step.pid)

    def test_switching_the_phone_off_soon_after_the_drivers_loaded_is_no_crash(self):
        self.assertEqual(self.step("check").returncode, 0)
        self.put("settle", "8")
        step = self.started("drivers")
        self.assertEqual(step.wait(timeout=20), 0, step.stdout.read())
        # Not before the helper that keeps the note has begun its twenty seconds.
        deadline = time.monotonic() + 5
        while "sleep 20" not in self.calls("sleep"):
            self.assertLess(time.monotonic(), deadline, "nothing keeps the note")
            time.sleep(0.005)
        self.assertTrue(self.note.exists())
        begun = time.monotonic()
        os.killpg(step.pid, signal.SIGTERM)
        while self.note.exists():
            self.assertLess(time.monotonic() - begun, 1.5, "the note stayed")
            time.sleep(0.02)

    def test_a_hang_up_does_not_end_the_loading(self):
        self.assertEqual(self.step("check").returncode, 0)
        self.put("slow-camera", "0.6")
        step = self.started("drivers")
        self.wait_for_call(step, "drivers camera")
        os.killpg(step.pid, signal.SIGHUP)
        self.assertEqual(step.wait(timeout=20), 0, step.stdout.read())
        self.assertIn("camera", self.loaded())

    def test_the_cameras_wait_while_another_part_of_the_phone_starts(self):
        self.assertEqual(self.step("check").returncode, 0)
        other = self.put("phone/var/lib/tabula-modem/starting", "")
        self.put("modem-starts-for", "7")
        result = self.step("drivers")
        self.assertEqual(result.returncode, 0, result.stdout)
        self.assertFalse(other.exists())
        calls = self.calls("")
        # Seven seconds with the modem's note, and one between the two looks without it.
        self.assertEqual(calls[:calls.index(LOADING[0])].count("sleep 1"), 7 + 1)
        self.assertIn("camera", self.loaded())

    def test_after_five_minutes_one_look_for_other_parts_is_enough(self):
        for uptime, seconds in (("299.98 1200.00\n", 1), ("300.00 1200.00\n", 0), ("86400.12 1.00\n", 0)):
            with self.subTest(uptime):
                self.put("phone/proc/uptime", uptime)
                result = self.drivers()
                self.assertEqual(result.returncode, 0, result.stdout)
                self.assertEqual(len(self.calls("sleep 1")), seconds)
                # As after another start of the phone.
                (self.root / "calls").unlink()
                (self.phone / "sys/module/camera").rmdir()
                self.note.unlink(missing_ok=True)

    def test_a_part_that_starts_later_is_waited_for_too(self):
        self.put("phone/proc/uptime", "4000.00 1200.00\n")
        self.assertEqual(self.step("check").returncode, 0)
        self.put("phone/var/lib/tabula-modem/starting", "")
        self.put("modem-starts-for", "3")
        self.assertEqual(self.step("drivers").returncode, 0)
        calls = self.calls("")
        self.assertEqual(calls[:calls.index(LOADING[0])].count("sleep 1"), 3)

    def test_a_part_that_never_finishes_starting_keeps_the_cameras_off(self):
        self.assertEqual(self.step("check").returncode, 0)
        other = self.put("phone/var/lib/tabula-audio/starting", "")
        result = self.step("drivers")
        self.assertEqual((result.returncode, result.stdout),
                         (7, f"camera: another part of the phone is still starting: {other}\n"))
        self.assertEqual(len(self.calls("sleep 1")), 150)
        self.assertEqual(self.loaded(), ["cam_needs"])
        self.assertFalse(self.note.exists())
        self.assertTrue(other.exists(), "the note of the other part is its own")

    def test_drivers_that_are_loaded_are_not_loaded_again(self):
        self.assertEqual(self.drivers().returncode, 0)
        calls = self.calls()
        self.note.write_text("")   # still there from a moment ago
        result = self.step("drivers")
        self.assertEqual((result.returncode, result.stdout), (0, "camera: the drivers were loaded before\n"))
        self.assertEqual(self.calls(), calls)

    def test_drivers_that_were_loaded_long_ago_count_without_a_line_of_the_kernel(self):
        self.assertEqual(self.drivers().returncode, 0)
        (self.phone / "dev/kmsg").write_text("")
        result = self.step("drivers")
        self.assertEqual((result.returncode, result.stdout), (0, "camera: the drivers were loaded before\n"))

    def test_a_driver_that_the_camera_driver_needs_must_be_there(self):
        (self.phone / "sys/module/cam_needs").rmdir()
        result = self.drivers()
        self.assertEqual((result.returncode, result.stdout), (1, "camera: drivers that are not loaded: cam_needs\n"))
        self.assertEqual(self.loaded(), [])
        self.assertFalse(self.note.exists())

    def test_a_driver_that_does_not_load_ends_it_and_the_next_try_goes_on(self):
        self.put("no-smmu_proxy_dlkm", "")
        result = self.drivers()
        self.assertEqual(result.returncode, 1)
        self.assertIn("camera: smmu_proxy_dlkm did not load", result.stdout)
        self.assertEqual(self.loaded(), ["cam_needs", "ipclite", "synx_driver"])
        self.assertFalse(self.note.exists())
        (self.root / "no-smmu_proxy_dlkm").unlink()
        self.assertEqual(self.step("drivers").returncode, 0)
        self.assertEqual(self.calls()[-2:], ["tabula-android drivers smmu_proxy_dlkm", "tabula-android drivers camera"])
        self.assertEqual((self.phone / "dev/synx_device").stat().st_mode & 0o777, 0o600)
        # The device that the first try left behind still counts as one of the camera drivers'.
        (self.phone / "dev/synx_device").chmod(0o660)
        self.assertEqual(self.step("drivers").stdout,
                         "camera: devices found open to other programs again and closed: 1\n"
                         "camera: the drivers were loaded before\n")
        self.assertEqual(self.devices(), dict.fromkeys(DEVICES, 0o600))

    def test_a_fault_of_the_kernel_ends_it_and_the_note_stays(self):
        self.put("driver-says",
                 "[  780.5] Unable to handle kernel paging request\n[  780.6] Call trace:\n[  780.7] wlan: x\n")
        result = self.drivers()
        self.assertEqual(result.returncode, 3)
        self.assertIn("camera: the kernel reported a fault after camera", result.stdout)
        self.assertIn("Unable to handle kernel paging request", result.stdout)
        self.assertNotIn("wlan", result.stdout)
        self.assertTrue(self.note.exists())

    def test_a_stabilizer_check_that_has_not_ended_is_waited_for_and_no_camera_is_used(self):
        self.put("driver-says", STABILIZER)
        result = self.drivers()
        self.assertEqual(result.returncode, 6)
        self.assertIn("THE STABILIZER CHECK HAS NOT ENDED", result.stdout)
        # A second between the two looks for other parts that start, and then forty.
        self.assertEqual(len(self.calls("sleep 1")), 1 + 40)
        # A phone that restarts now leaves the cameras out once at its next start.
        self.assertTrue(self.note.exists())
        # Also not at the next try, although the drivers are loaded.
        result = self.step("drivers")
        self.assertEqual(result.returncode, 6)
        self.assertIn("THE STABILIZER CHECK HAS NOT ENDED", result.stdout)
        self.assertEqual(len(self.calls("sleep 1")), 1 + 40 + 40)
        self.assertTrue(self.note.exists())
        with (self.phone / "dev/kmsg").open("a") as kernel:
            kernel.write(STABILIZER_ENDED)
        self.assertEqual(self.step("drivers").stdout, "camera: the drivers were loaded before\n")
        # Once it has ended, the note goes as after any start of the drivers: a little later.
        deadline = time.monotonic() + 10
        while self.note.exists():
            self.assertLess(time.monotonic(), deadline)
            time.sleep(0.05)

    def test_a_stabilizer_check_that_never_shows_is_waited_for_twenty_seconds(self):
        self.put("driver-says", "")
        result = self.drivers()
        self.assertEqual(result.returncode, 0, result.stdout)
        self.assertIn("camera: the stabilizer check did not start", result.stdout)
        self.assertEqual(len(self.calls("sleep 1")), 1 + 19)

    def test_drivers_without_devices_are_no_cameras(self):
        self.put("no-devices", "")
        result = self.drivers()
        self.assertEqual(result.returncode, 1)
        self.assertIn("the drivers loaded, but there are no camera devices", result.stdout)

    def test_the_drivers_need_android_attached(self):
        result = self.step("drivers")
        self.assertEqual((result.returncode, result.stdout), (1, "camera: Android's partitions are not attached\n"))
        self.assertEqual(self.calls(), [])

    # --- corner

    def start_corner(self, trace=None):
        """Starts a corner, with the pipe for its frames, which nobody reads yet. With a place for it, the shell
        writes there which commands it runs, beside what the step says."""
        self.pipe.parent.mkdir(parents=True, exist_ok=True)
        if not self.pipe.exists():
            os.mkfifo(self.pipe)
        step = subprocess.Popen(["sh", *(["-x"] if trace else []), STEPS, "corner"], stdin=subprocess.PIPE,
                                stdout=subprocess.PIPE, stderr=trace or subprocess.PIPE, bufsize=0,
                                env=self.environment, start_new_session=True)

        def end():
            step.kill()
            step.wait()
            for file in (step.stdin, step.stdout, step.stderr):
                if file:
                    file.close()
            end_group(step.pid)

        self.addCleanup(end)
        return step

    def ask(self, step, name="name", size="640x480"):
        """Asks for a camera. Returns a reader for its frames that does not wait for them: a camera that never
        comes on is a failure here, and not a wait without end."""
        pipe = os.open(self.pipe, os.O_RDONLY | os.O_NONBLOCK)
        self.addCleanup(self.leave, pipe)
        step.stdin.write(f"stream {name} {size} /data/local/tmp/feed.nv12\n".encode())
        return pipe

    @staticmethod
    def leave(pipe):
        """Closes a reader, once."""
        try:
            os.close(pipe)
        except OSError:
            pass

    def frames(self, step, pipe, count=4096):
        """So many bytes of the camera that was asked for."""
        data, deadline = b"", time.monotonic() + 20
        while len(data) < count:
            self.assertLess(time.monotonic(), deadline, "the camera did not come on")
            if select.select([pipe], [], [], 0.2)[0]:
                # Nothing at all: nobody writes yet, or nobody writes any more.
                part = os.read(pipe, count - len(data))
                self.assertTrue(part or not data, "the camera ended")
                data += part
                if not part:
                    self.assertIsNone(step.poll(), "the step ended before the camera came on")
                    time.sleep(0.01)
        return data

    def answer(self, step):
        """Our program's next line in the corner, or nothing once it has none left."""
        self.assertTrue(select.select([step.stdout], [], [], 20)[0], "our program does not answer")
        return step.stdout.readline().decode()

    def corner(self, *cameras, read=40960, loaded=False):
        """Runs a corner with one camera after the other, each of whose readers takes so many bytes and leaves,
        and then lets it end. Returns what the step ended with and said, and the bytes."""
        if not loaded:
            self.assertEqual(self.drivers().returncode, 0)
        step = self.start_corner()
        self.assertEqual(self.answer(step), "ready\n")
        taken = []
        for name in cameras or ("device@1.1/vendor_qti/2",):
            pipe = self.ask(step, name, "1280x720")
            taken.append(self.frames(step, pipe, read))
            self.leave(pipe)
            self.assertEqual(self.answer(step), "off 0\n")
        step.stdin.close()
        self.assertEqual(self.answer(step), "")
        return step.wait(20), step.stderr.read().decode(), taken

    def test_a_corner_shows_one_camera_after_the_other_until_its_input_ends(self):
        result, said, taken = self.corner("device@1.1/vendor_qti/2", "device@1.1/vendor_qti/1")
        self.assertEqual(result, 0, said)
        for data in taken:
            self.assertEqual((len(data), data[0], data[4096], data[-1]), (40960, 0, 1, 9))
        self.assertEqual(
            self.calls()[-1],
            f"tabula-android run --instead {self.ours}/instead {self.root}/files/own /system/bin/sh /own/start.sh "
            "CAMERA=1 TRIES=1 WAIT=1 CAMERA_WAIT=60 LIMIT=none serve")
        self.assertEqual(len([call for call in self.calls() if "start.sh" in call]), 1)
        said = said.splitlines()
        self.assertEqual(said[:-1], ["instead: /odm/etc/camera/CameraHWConfiguration.config",
                                     "camera: opened device@1.1/vendor_qti/2 1280x720", "camera: closed",
                                     "camera: opened device@1.1/vendor_qti/1 1280x720", "camera: closed",
                                     "tabula-camera: 0"])
        self.assertRegex(
            said[-1], r"^camera: the corner ended with 0; Android's camera service said 2 lines, 0 of a crash; "
            rf"the kernel 0 of the camera drivers; log: {self.ours}/log/corner-\d{{6}}\.log$")

    def test_the_output_is_our_programs_and_ends_with_it(self):
        # The camera service waits for an answer there, and must not wait for what the step still does.
        self.assertEqual(self.drivers().returncode, 0)
        self.put("slow-dmesg", "1.5")
        self.put("corner.result", "1")
        step = self.start_corner()
        self.assertEqual(self.answer(step), "ready\n")
        step.stdin.close()
        self.assertEqual(self.answer(step), "")
        self.assertIsNone(step.poll(), "the step still looks at the kernel's log")
        self.assertEqual(step.wait(20), 1)

    def test_the_log_on_disk_gets_no_line_of_androids_services_and_no_serial_number(self):
        _, said, _ = self.corner()
        self.assertNotIn("PRIVATE", said)
        self.assertNotIn("servicemanager", said)
        self.assertNotIn("a complaint", said)
        kept = next((self.ours / "log").glob("corner-*.log")).read_text()
        self.assertIn("CP1: 12-30 12:00:00.000  E CamX: [ERROR] a complaint of the camera service", kept)

    def test_a_crash_of_androids_camera_service_is_counted(self):
        self.put("corner.says", "CP1: 12-30 12:00:01.000  F libc: Fatal signal 6 (SIGABRT)\nCP1: CRASH: signal 6")
        self.put("corner.result", "1")
        result, said, _ = self.corner(read=1)
        self.assertEqual(result, 1)
        self.assertIn("the corner ended with 1; Android's camera service said 4 lines, 2 of a crash;", said)

    def test_a_fault_of_the_kernel_while_a_corner_runs_is_told(self):
        self.put("corner.kernel", "[  900.1] CAM_ERR: CAM-ISP: something\n[  900.2] BUG: scheduling while atomic")
        result, said, _ = self.corner()
        self.assertEqual(result, 3)
        self.assertIn("camera: the kernel reported a fault", said)
        self.assertIn("the kernel 2 of the camera drivers", said)
        self.assertIn("CAM-ISP: something", next((self.ours / "log").glob("corner-*.kernel")).read_text())

    def test_between_two_cameras_a_look_finds_a_fault_of_the_kernel_since_the_corner_started(self):
        kernel = self.phone / "dev/kmsg"
        kernel.write_text("[  100.1] BUG: something before the drivers\n")
        self.assertEqual(self.drivers().returncode, 0)
        with kernel.open("a") as log:
            log.write("[  800.1] BUG: something before the corner\n")
        step = self.start_corner()
        self.assertEqual(self.answer(step), "ready\n")
        for _ in range(2):
            result = self.step("look")
            self.assertEqual((result.returncode, result.stdout), (0, ""))
        with kernel.open("a") as log:
            log.write("[  900.1] CAM_ERR: CAM-ISP: something\n[  900.2] Unable to handle kernel paging request\n"
                      "[  900.3] wlan: x\n")
        result = self.step("look")
        self.assertEqual((result.returncode, result.stdout), (
            3, "camera: the kernel reported a fault\n[  900.2] Unable to handle kernel paging request\n"))
        self.assertIsNone(step.poll(), "a look changes nothing for the corner")
        step.stdin.close()
        self.assertEqual(step.wait(20), 3)

    def test_a_look_needs_the_drivers_and_a_corner(self):
        self.assertEqual(self.step("check").returncode, 0)
        result = self.step("look")
        self.assertEqual((result.returncode, result.stdout), (1, "camera: the camera drivers are not loaded\n"))
        self.assertEqual(self.step("drivers").returncode, 0)
        result = self.step("look")
        self.assertEqual((result.returncode, result.stdout), (1, "camera: no corner has run\n"))

    def wait_for_call(self, step, words, count=1):
        """Waits until the launcher has been called so many times with these words."""
        deadline = time.monotonic() + 20
        while len(self.calls(f"tabula-android {words}")) < count:
            self.assertIsNone(step.poll(), f"the step ended before '{words}'")
            self.assertLess(time.monotonic(), deadline, f"no '{words}': {self.calls()}")
            time.sleep(0.01)

    def asked_to_end(self, early=False):
        """Asks a corner to end, as the camera service does: one with a camera that is on, or early, one that
        has only just started. Its input stays open, so that it ends because it was asked to. Returns what the
        step ended with and said."""
        self.assertEqual(self.drivers().returncode, 0)
        # A process that only names our camera program in its words must not be asked to end. It is a process of
        # this test, because a step that got this wrong would end whatever has its number.
        bystander = subprocess.Popen(["sleep", "60"])
        self.addCleanup(bystander.wait)
        self.addCleanup(bystander.kill)
        self.put(f"phone/proc/{bystander.pid}/comm", "sh\n")
        self.put(f"phone/proc/{bystander.pid}/cmdline", "sh\0-c\0look for /data/nativetest64/vendor/tabula-camera\0")
        step = self.start_corner()
        pipe = self.ask(step)
        if early:
            # The second corner: the first one was for the check of Android's configuration.
            self.wait_for_call(step, "run --instead", 2)
        else:
            self.frames(step, pipe)
        step.send_signal(signal.SIGTERM)
        # Asked twice, as may happen when the phone is switched off: that changes nothing.
        step.send_signal(signal.SIGTERM)
        result = step.wait(20)
        self.assertIsNone(bystander.poll(), "a process that only names our camera program was ended")
        return result, step.stderr.read().decode()

    def test_asked_to_end_our_program_closes_the_camera_and_the_corner_ends_by_itself(self):
        self.put("corner.gentle", "")
        result, said = self.asked_to_end()
        self.assertEqual(result, 0)
        self.assertIn("camera: closed\n", said)
        self.assertIn("camera: the corner ended with 0 (asked to end);", said)

    def test_a_corner_that_does_not_end_when_asked_is_ended_and_it_still_says_what_happened(self):
        result, said = self.asked_to_end()
        self.assertEqual(result, 143)
        self.assertIn("camera: the corner ended with 143 (asked to end);", said)
        self.assertNotIn("camera: closed", said)

    def test_asked_while_the_corner_starts_our_program_is_asked_as_soon_as_it_is_there(self):
        self.put("corner.gentle", "")
        self.put("corner.slow", "0.6")
        result, said = self.asked_to_end(early=True)
        self.assertEqual(result, 0)
        self.assertIn("camera: closed\n", said)
        self.assertIn("camera: the corner ended with 0 (asked to end);", said)

    def asked_again(self, line):
        """Asks a corner to end, and once more while the step deals with that: just before it runs the command
        in this line of what it then does. Returns what the step ended with, and the trace with what it said.

        A second request at the wrong moment once kept the step from ending its corner: about once in ten
        thousand times, so that no test showed it. Here the moment is chosen. The step runs with the shell's
        trace, in a pipe that holds one piece of it at a time. The shell writes a command's line of the trace
        in pieces ("+ ", each word, the end of the line) before it runs the command, so it gets no further
        than the trace is read here: the second request is there before the command runs, and the shell
        deals with it when the command ends.
        """
        self.assertEqual(self.drivers().returncode, 0)
        self.put("round", "0.05")
        reading, writing = os.pipe2(os.O_DIRECT | os.O_CLOEXEC)
        self.addCleanup(os.close, reading)
        fcntl.fcntl(writing, fcntl.F_SETPIPE_SZ, 4096)
        step = self.start_corner(trace=writing)
        pipe = self.ask(step)
        os.close(writing)
        trace, began, waits, first, lines, second = "", False, False, False, 0, False
        deadline = time.monotonic() + 20
        while True:
            self.assertLess(time.monotonic(), deadline, f"the step did not end: {trace[-600:]}")
            ready = select.select([reading] if began else [reading, pipe], [], [], 0.2)[0]
            if pipe in ready:
                self.assertTrue(os.read(pipe, 4096))
                began = True
            if reading in ready:
                piece = os.read(reading, 4096).decode()
                if not piece:
                    # The step has ended, and all that it started.
                    break
                trace += piece
                # The step waits for its corner once the camera is on, and for nothing else before that.
                waits = waits or piece == "wait"
                if first and piece == "+ ":
                    lines += 1
                    if lines == line:
                        step.send_signal(signal.SIGTERM)
                        second = True
            if began and waits and not first:
                # From here on only the step itself writes to the trace, a line for each command.
                step.send_signal(signal.SIGTERM)
                first = True
        self.assertTrue(second, f"the step did not get as far as line {line}: {trace[-600:]}")
        return step.wait(5), trace

    def test_asked_before_the_corner_has_started_it_starts_none(self):
        self.assertEqual(self.drivers().returncode, 0)
        self.put("slow-mount", "")
        step = self.start_corner()
        # The second time that Android is attached: the first one was for the drivers.
        self.wait_for_call(step, "mount", 2)
        step.send_signal(signal.SIGTERM)
        self.assertEqual((step.wait(20), step.stderr.read().decode()),
                         (1, "camera: asked to end before the corner started\n"))
        self.assertFalse(any("start.sh" in call for call in self.calls()), self.calls())

    def test_only_the_last_logs_are_kept(self):
        self.assertEqual(self.drivers().returncode, 0)
        logs = self.ours / "log"
        for number in range(12):
            for ending in ("log", "kernel"):
                (logs / f"corner-0000{number:02}.{ending}").write_text("")
            os.utime(logs / f"corner-0000{number:02}.log", (number, number))
        (logs / "drivers.log").write_text("kept")
        # Its input has ended before it starts: a corner in which nobody asks for a camera.
        self.assertEqual(self.step("corner").returncode, 0)
        names = sorted(path.name for path in logs.glob("corner-*"))
        self.assertEqual(len(names), 2 * 8)
        self.assertEqual(names[:2], ["corner-000005.kernel", "corner-000005.log"])
        self.assertTrue((logs / "drivers.log").exists())

    def test_a_corner_needs_the_drivers_and_that_no_other_one_runs(self):
        self.assertEqual(self.step("check").returncode, 0)
        result = self.step("corner")
        self.assertEqual((result.returncode, result.stdout, result.stderr),
                         (1, "", "camera: the camera drivers are not loaded\n"))
        self.assertEqual(self.step("drivers").returncode, 0)
        self.process(4242, "tabula-android", "S")
        result = self.step("corner")
        self.assertEqual((result.returncode, result.stdout, result.stderr),
                         (1, "", "camera: a corner is running already\n"))
        # With words that belonged to it once.
        self.assertEqual(self.step("corner", "name", "640x480").returncode, 1)
        self.assertFalse(any(" run " in call and "start.sh" in call for call in self.calls()))

    # --- the rest

    def test_release_detaches_android(self):
        self.assertEqual(self.step("check").returncode, 0)
        self.assertTrue((self.android / "attached").exists())
        self.assertEqual(self.step("release").returncode, 0)
        self.assertEqual(self.calls()[-1], "tabula-android release")
        self.assertFalse((self.android / "attached").exists())

    def test_anything_else_is_refused(self):
        for words in ((), ("start",), ("stream", "name", "640x480", "pipe")):
            result = subprocess.run(["sh", STEPS, *words], capture_output=True, text=True, env=self.environment)
            self.assertEqual(result.returncode, 2)
            self.assertIn("usage: camera-steps check | drivers | corner | look | release", result.stderr)
        self.assertEqual(self.calls(), [])


MMCLI = """#!/bin/sh
[ -e "$TEST/a-call" ] || exit 0
case "$*" in
*--voice-list-calls*) echo "modem.voice.call.value[1] : /org/freedesktop/ModemManager1/Call/0" ;;
*) echo "call.properties.state        : ringing-in" ;;
esac
"""


def asked_again_before(line):
    def test(self):
        result, trace = self.asked_again(line)
        self.assertEqual(result, 143, trace[-600:])
        self.assertRegex(trace, r"(?m)^camera: the corner ended with 143 \(asked to end\);")
        # One helper asked our program five times and then ended the corner. A second one would have asked too.
        self.assertEqual(self.calls("sleep").count("sleep 2"), 5, trace[-600:])
    return test


# What the step does with a request to end takes it five commands, and after them it waits for its corner again.
for line in range(1, 8):
    setattr(StepsTests, f"test_asked_again_before_command_{line}_of_dealing_with_the_first_request_changes_nothing",
            asked_again_before(line))


# The service, with a corner that stays for so many seconds after its last camera.
SERVICE_FOR_A_TEST = """import importlib.util, sys
spec = importlib.util.spec_from_file_location("camera_service", sys.argv[1])
service = importlib.util.module_from_spec(spec)
spec.loader.exec_module(service)
service.STAYS = float(sys.argv[2])
sys.exit(service.main())
"""


class WithTheServiceTests(Phone):
    """The camera service (camera-service.py) in front of these steps: what a request of Vision sets going."""

    STAYS = 1.5

    def setUp(self):
        super().setUp()
        self.said = None
        # No call is under way until there is a file "a-call".
        self.put("commands/mmcli", MMCLI).chmod(0o755)
        self.files_installed = self.root / "files"
        self.files_installed.joinpath("bin/camera-steps").write_bytes(STEPS.read_bytes())
        self.files_installed.joinpath("bin/camera-steps").chmod(0o755)
        self.service = subprocess.Popen(
            [sys.executable, "-c", SERVICE_FOR_A_TEST, str(SERVICE), str(self.STAYS)],
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
            env={**self.environment, "TABULA_CAMERA_RUN": str(self.ours),
                 "TABULA_CAMERA_DATA": str(self.android / "data"),
                 "PATH": f"{self.root / 'commands'}:{os.environ['PATH']}"}, start_new_session=True)
        # The steps that the service runs are in its group, but for the corner, which has one of its own.
        self.addCleanup(end_group, self.service.pid)
        self.addCleanup(self.stop)
        deadline = time.monotonic() + 10
        while not (self.ours / "socket").exists():
            self.assertIsNone(self.service.poll(), "the service ended")
            self.assertLess(time.monotonic(), deadline, "the service does not listen")
            time.sleep(0.05)

    def stop(self):
        """Ends the service, which switches a camera off that is still on. Returns its log."""
        if self.said is None:
            if self.service.poll() is None:
                self.service.terminate()
            try:
                self.said, _ = self.service.communicate(timeout=30)
            except subprocess.TimeoutExpired:
                self.service.kill()
                self.said, _ = self.service.communicate()
        return self.said

    def open(self, place=0):
        """Asks for a camera as Vision does: gives the connection, the answers up to the deciding one, and the pipe."""
        connection = socket.socket(socket.AF_UNIX, socket.SOCK_SEQPACKET)
        self.addCleanup(connection.close)
        connection.settimeout(30)
        connection.connect(str(self.ours / "socket"))
        connection.send(json.dumps({"do": "open", "place": place}).encode())
        answers = []
        while True:
            data, files, _, _ = socket.recv_fds(connection, 4096, 1)
            self.assertTrue(data, f"the service left after {answers}")
            answers.append(json.loads(data))
            if answers[-1].get("event") in ("stream", "failed"):
                return connection, answers, (files[0] if files else None)

    def released(self, times=1):
        """Waits until the steps have detached Android so many times, which is the last thing after a camera."""
        deadline = time.monotonic() + 30
        while self.calls().count("tabula-android release") < times or self.calls()[-1] != "tabula-android release":
            self.assertLess(time.monotonic(), deadline, f"Android stays attached: {self.calls()}")
            time.sleep(0.05)

    def test_a_request_brings_a_camera_up_step_by_step_and_the_corner_stays_for_the_other_one(self):
        connection, answers, pipe = self.open()
        self.assertEqual(answers, [{"event": "wait", "message": "The cameras are being started."},
                                   {"event": "stream", "width": 1280, "height": 720, "rate": 30, "turn": 90}])
        with os.fdopen(pipe, "rb") as frames:
            data = frames.read(40960)
        self.assertEqual((len(data), data[0], data[4096], data[-1]), (40960, 0, 1, 9))
        connection.close()
        # The other camera, in the same corner.
        connection, answers, pipe = self.open(1)
        self.assertEqual(answers[-1], {"event": "stream", "width": 1280, "height": 720, "rate": 30, "turn": 270})
        with os.fdopen(pipe, "rb") as frames:
            self.assertEqual(frames.read(4096)[0], 0)
        connection.close()
        closed = time.monotonic()
        self.released()
        self.assertGreaterEqual(time.monotonic() - closed, self.STAYS - 0.5)
        own, instead = self.files_installed / "own", self.ours / "instead"
        calls = self.calls()
        self.assertTrue(calls[2].startswith(f"tabula-android run --instead {instead} {own} /system/bin/sh -c "),
                        calls[2])
        self.assertEqual(calls[:2] + calls[3:], [
            f"tabula-android mount {self.phone}/dev/sda13",
            f"tabula-android run {own} /data/nativetest64/vendor/seal",
            *LOADING,
            f"tabula-android mount {self.phone}/dev/sda13",
            f"tabula-android run --instead {instead} {own} /system/bin/sh /own/start.sh CAMERA=1 TRIES=1 WAIT=1 "
            "CAMERA_WAIT=60 LIMIT=none serve",
            "tabula-android release"])
        self.assertFalse(self.pipe.exists(), "the pipe stays only while a camera is on")

        # The next request finds the drivers loaded and Android checked: only a new corner is run.
        connection, answers, pipe = self.open(1)
        os.close(pipe)
        self.assertEqual(answers[-1], {"event": "stream", "width": 1280, "height": 720, "rate": 30, "turn": 270})
        self.assertNotIn({"event": "wait", "message": "The cameras are being started."}, answers)
        connection.close()
        self.released(2)
        self.assertEqual(self.calls()[len(calls):], [
            f"tabula-android mount {self.phone}/dev/sda13",
            f"tabula-android run --instead {instead} {own} /system/bin/sh /own/start.sh CAMERA=1 TRIES=1 WAIT=1 "
            "CAMERA_WAIT=60 LIMIT=none serve",
            "tabula-android release"])
        said = self.stop()
        self.assertIn("camera: the drivers are loaded: 5 new devices", said)
        self.assertEqual(re.findall(r"camera: (Back|Front) camera: (on|off \(\d+\))", said),
                         [("Back", "on"), ("Back", "off (0)"), ("Front", "on"), ("Front", "off (0)"),
                          ("Front", "on"), ("Front", "off (0)")])
        self.assertEqual(said.count("camera: the corner: ended (0), because no camera was asked for\n"), 2)

    def test_a_call_that_begins_makes_our_program_close_the_camera(self):
        self.put("corner.gentle", "")
        connection, _, pipe = self.open()
        with os.fdopen(pipe, "rb") as frames:
            self.assertEqual(len(frames.read(4096)), 4096)
            self.put("a-call", "")
            while frames.read(65536):
                pass
        self.assertEqual(json.loads(connection.recv(4096)), {
            "event": "ended", "message": "A call began, and the camera cannot be used during a call."})
        self.released()
        _, answers, pipe = self.open()
        self.assertIsNone(pipe)
        self.assertEqual(answers[-1], {"event": "failed", "message": "The camera cannot be used during a call."})
        said = self.stop()
        self.assertIn("camera: Back camera: a call began\n", said)
        self.assertIn("\ncamera: closed\n", said)
        self.assertIn("\ncamera: the corner ended with 0 (asked to end);", said)
        self.assertIn("camera: the corner: ended (0), because a call began\n", said)

    def test_another_android_than_the_tried_one_is_told_to_the_user(self):
        self.put("android/vendor/bin/hw/camera-service", "another service")
        _, answers, pipe = self.open()
        self.assertIsNone(pipe)
        self.assertEqual(answers[-1], {"event": "failed", "message": "The camera needs the phone's Android as it was "
                                       "when the camera was tried, and it has changed."})
        self.released()
        self.assertEqual(self.calls(), [f"tabula-android mount {self.phone}/dev/sda13", "tabula-android release"])
        self.assertEqual(self.loaded(), ["cam_needs"])

    def test_after_a_restart_while_the_drivers_loaded_one_request_is_refused_and_the_next_one_works(self):
        self.note.parent.mkdir(parents=True)
        self.note.write_text("")
        _, answers, pipe = self.open()
        self.assertIsNone(pipe)
        self.assertEqual(answers[-1], {"event": "failed", "message": "The phone restarted while the camera was "
                                       "starting last time, so it was left off now."})
        self.released()
        self.assertEqual(self.loaded(), ["cam_needs"])
        connection, answers, pipe = self.open()
        os.close(pipe)
        self.assertEqual(answers[-1]["event"], "stream")
        connection.close()
        self.released(2)
        self.assertEqual(self.loaded(), ["cam_needs", "camera", "ipclite", "smmu_proxy_dlkm", "synx_driver"])

    def test_after_a_fault_of_the_kernel_the_cameras_stay_off(self):
        self.put("driver-says", "[  780.5] Unable to handle kernel paging request\n[  780.6] Call trace:\n")
        fault = {"event": "failed",
                 "message": "The camera's driver reported a fault, so the camera stays off until the phone restarts."}
        _, answers, pipe = self.open()
        self.assertIsNone(pipe)
        self.assertEqual(answers[-1], fault)
        self.released()
        before = self.calls()
        _, answers, _ = self.open(1)
        self.assertEqual(answers[-1], fault)
        self.assertEqual(self.calls(), before, "nothing more is tried")
        self.assertIn("camera: the kernel reported a fault after camera", self.stop())


if __name__ == "__main__":
    unittest.main()
