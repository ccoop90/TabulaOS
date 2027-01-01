#!/usr/bin/env python3
"""The OnePlus 12's camera service, with stand-ins for the phone's side: a camera-steps that only notes what it
is asked for, a corner whose camera program writes numbered frames, and an mmcli with the calls that a test
wants."""
import importlib.util
import json
import os
from pathlib import Path
import select
import signal
import socket
import stat
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "os/oneplus12/camera/camera-service.py"
SPEC = importlib.util.spec_from_file_location("camera_service", SCRIPT)
camera = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(camera)

WAIT = 20
FRAME = camera.WIDTH * camera.HEIGHT * 3 // 2
FIRST_USE = {"event": "wait", "message": "The cameras are being started."}

# Notes each call in "steps". A file "NAME.result" holds what a step ends with, once.
STEPS = """#!/bin/sh
echo "$*" >> "$TEST/steps"
if [ "$1" = corner ]; then exec "$PYTHON" "$TEST/corner.py"; fi
[ ! -e "$TEST/$1.seconds" ] || sleep "$(cat "$TEST/$1.seconds")"
result=$(cat "$TEST/$1.result" 2>/dev/null || echo 0)
rm -f "$TEST/$1.result"
exit "$result"
"""

# The corner with our camera program in it, as the step runs it: it takes one request for a camera after the
# other from its input and notes each in "steps", writes frames into the pipe that was asked for until the
# reader leaves, and then says "off" with what the camera ended with. The first byte of each frame is its
# number. It ends when its input does, and when it is asked to, which it notes too.
#   corner.slow     seconds that Android's camera service takes to start, before any request is looked at
#   corner.frames   after how many frames a camera ends by itself
#   corner.off      what a camera ends with, if not 0
#   corner.deaf     a camera whose reader has left is never closed
#   corner.late     the next request is never looked at (the file goes with it: only that one)
#   corner.result   what the step ends with when its input has ended
CORNER = """import errno, os, signal, sys, time
test, data = os.environ["TEST"], os.environ["TABULA_CAMERA_DATA"]
def setting(name, otherwise=None):
    try:
        return open(f"{test}/corner.{name}").read().strip()
    except OSError:
        return otherwise
def note(text):
    open(f"{test}/steps", "a").write(f"corner: {text}\\n")
def leave(*_):
    note("asked to end")
    os._exit(143)
signal.signal(signal.SIGTERM, leave)
time.sleep(float(setting("slow", "0")))
print("ready", flush=True)
for line in sys.stdin:
    words = line.split()
    note(line.strip())
    if setting("late") is not None:
        os.remove(f"{test}/corner.late")
        time.sleep(600)
    assert words[0] == "stream" and words[3].startswith("/data/"), line
    pipe = None
    for _ in range(500):
        try:
            pipe = os.open(data + words[3][5:], os.O_WRONLY | os.O_NONBLOCK)
            break
        except OSError as error:
            # Without a reader yet, the kernel says that there is no such device.
            if error.errno != errno.ENXIO:
                break
            time.sleep(0.02)
    if pipe is None:
        note("no pipe with a reader")
        print("off 1", flush=True)
        continue
    os.set_blocking(pipe, True)
    frames, count = setting("frames"), 0
    try:
        while frames is None or count < int(frames):
            frame = bytes([count % 256]) * FRAME
            while frame:
                frame = frame[os.write(pipe, frame):]
            count += 1
            time.sleep(0.01)
    except BrokenPipeError:
        note(f"the reader left after {count} frames")
        while setting("deaf") is not None:
            time.sleep(0.05)
    os.close(pipe)
    print("off " + setting("off", "0"), flush=True)
note("ended")
sys.exit(int(setting("result", "0")))
""".replace("FRAME", str(FRAME))

# Lists the calls of "calls", one state in each line, and says each one's state.
MMCLI = """#!/bin/sh
[ -e "$TEST/calls" ] || { echo "error: couldn't find modem" >&2; exit 1; }
case "$*" in
*--voice-list-calls*)
    number=0
    while read -r state; do
        echo "modem.voice.call.value[$((number + 1))] : /org/freedesktop/ModemManager1/Call/$number"
        number=$((number + 1))
    done < "$TEST/calls"
    ;;
*)
    number=${2##*/}
    state=$(sed -n "$((number + 1))p" "$TEST/calls")
    [ "$state" != vanished ] || exit 1
    echo "call.properties.number       : 5550100"
    echo "call.properties.state        : $state"
    echo "call.properties.state-reason : unknown"
    ;;
esac
"""


class Client:
    """What Vision's service does: one request, and then it listens."""

    def __init__(self, path, **request):
        self.connection = socket.socket(socket.AF_UNIX, socket.SOCK_SEQPACKET)
        self.connection.connect(path)
        self.connection.send(json.dumps(request).encode())
        self.pipe = None

    def answer(self, seconds=WAIT):
        """The next answer, or None when the service has closed the connection."""
        if not select.select([self.connection], [], [], seconds)[0]:
            raise AssertionError(f"no answer within {seconds} seconds")
        try:
            data, files, _, _ = socket.recv_fds(self.connection, 65536, 1)
        except ConnectionResetError:
            # Closed without a look at the request.
            return None
        if files:
            self.pipe = files[0]
        return json.loads(data) if data else None

    def answers_until(self, *last):
        """Every answer up to the first of the given kinds."""
        answers = []
        while not answers or answers[-1] is None or answers[-1].get("event") not in last:
            answers.append(self.answer())
            if answers[-1] is None:
                break
        return answers

    def frame(self):
        data = b""
        while len(data) < FRAME:
            part = os.read(self.pipe, FRAME - len(data))
            if not part:
                return None
            data += part
        return data

    def close(self):
        if self.pipe is not None:
            os.close(self.pipe)
            self.pipe = None
        self.connection.close()


class Base(unittest.TestCase):
    def setUp(self):
        self.test = Path(self.enterContext(tempfile.TemporaryDirectory()))
        (self.test / "bin").mkdir()
        for name, text in (("bin/camera-steps", STEPS), ("bin/mmcli", MMCLI), ("corner.py", CORNER)):
            (self.test / name).write_text(text)
            (self.test / name).chmod(0o755)
        (self.test / "steps").write_text("")
        self.environment = {
            "TEST": str(self.test), "PYTHON": sys.executable, "PATH": f"{self.test}/bin:{os.environ['PATH']}",
            "TABULA_CAMERA_LIBRARY": str(self.test), "TABULA_CAMERA_RUN": str(self.test / "run"),
            "TABULA_CAMERA_DATA": str(self.test / "data"),
        }
        self.path = str(self.test / "run/socket")
        self.pipe = self.test / "data/local/tmp/feed.nv12"
        self.clients = []

    def client(self, **request):
        client = Client(self.path, **request)
        self.clients.append(client)
        self.addCleanup(client.close)
        return client

    def steps(self):
        return (self.test / "steps").read_text().splitlines()

    def wait_for(self, done, what):
        deadline = time.monotonic() + WAIT
        while not done():
            self.assertLess(time.monotonic(), deadline, f"{what}; steps: {self.steps()}")
            time.sleep(0.02)

    def wait_for_step(self, step, count=1):
        self.wait_for(lambda: self.steps().count(step) >= count, f"no step '{step}'")

    def asked_for(self):
        """The cameras that our program in the corner was asked for, in their order."""
        return [step.split()[2] for step in self.steps() if step.startswith("corner: stream ")]

    def wait_until_closed(self, count=1):
        """Waits until our program has found so many of its cameras without a reader."""
        self.wait_for(lambda: len([step for step in self.steps() if step.startswith("corner: the reader left")])
                      >= count, "the corner did not see its reader leave")


class ServiceTest(Base):
    """The service inside this program, so that its waiting times can be shortened."""

    def setUp(self):
        super().setUp()
        self.enterContext(mock.patch.dict(os.environ, self.environment))
        for name, value in (("RUN", self.test / "run"), ("DATA", self.test / "data"),
                            ("STEPS", self.test / "bin/camera-steps"), ("log", lambda text: None)):
            self.enterContext(mock.patch.object(camera, name, value))
        self.cameras = camera.Cameras()
        self.listener = camera.listen()
        self.serving = []
        # After the clients have left: what the service still does for them belongs to this test.
        self.addCleanup(self.finish)
        threading.Thread(target=self.accept, daemon=True).start()

    def short(self, **seconds):
        """Other waiting times of the service, for this test."""
        for name, value in seconds.items():
            self.enterContext(mock.patch.object(camera, name, value))

    def accept(self):
        while True:
            try:
                connection, _ = self.listener.accept()
            except OSError:
                return
            self.serving.append(threading.Thread(target=self.cameras.serve, args=(connection,), daemon=True))
            self.serving[-1].start()

    def finish(self):
        self.listener.close()
        for thread in self.serving:
            thread.join(WAIT)
            self.assertFalse(thread.is_alive(), "the service still serves a client that has left")
        # A corner that stayed ends with the service, and nothing of it writes into the test's folder later.
        corner = self.cameras.corner
        self.cameras.stop()
        if corner:
            corner.steps.wait(WAIT)
            corner.steps.stdin.close()
            corner.steps.stdout.close()

    def open(self, place=0):
        """A client with an open camera, and the answers that came before its stream."""
        client = self.client(do="open", place=place)
        answers = client.answers_until("stream", "failed")
        self.assertEqual(answers[-1]["event"], "stream", answers)
        return client, answers

    def refused(self, place=0):
        answers = self.client(do="open", place=place).answers_until("stream", "failed")
        self.assertEqual(answers[-1]["event"], "failed", answers)
        return answers[-1]["message"]

    def test_the_cameras_are_listed_without_starting_anything(self):
        self.assertEqual(self.client(do="cameras").answer(), {"cameras": [
            {"name": "Back camera", "front": False}, {"name": "Front camera", "front": True}]})
        self.assertEqual(self.steps(), [])

    def test_the_first_use_checks_and_loads_and_the_corner_stays_for_the_next_camera(self):
        client, answers = self.open()
        self.assertEqual(answers[0], FIRST_USE)
        self.assertEqual(answers[-1], {"event": "stream", "width": 1280, "height": 720, "rate": 30, "turn": 90})
        self.assertEqual([client.frame()[0] for _ in range(3)], [0, 1, 2])
        # The pipe as the corner sees it.
        self.assertEqual(self.steps(), ["check", "drivers", "corner",
                                        "corner: stream device@1.1/vendor_qti/2 1280x720 /data/local/tmp/feed.nv12"])
        self.assertEqual(stat.S_IMODE(self.pipe.stat().st_mode), 0o600)
        client.close()
        self.wait_until_closed()
        self.wait_for(lambda: not self.pipe.exists(), "the pipe stayed")
        # The front camera: without the first two steps, in the corner that stayed, after a look at the devices
        # and the kernel's log.
        client, answers = self.open(1)
        self.assertNotIn(FIRST_USE, answers)
        self.assertEqual(answers[-1], {"event": "stream", "width": 1280, "height": 720, "rate": 30, "turn": 270})
        self.assertEqual(self.steps()[-2:], ["look", "corner: stream device@1.1/vendor_qti/1 1280x720 "
                                                     "/data/local/tmp/feed.nv12"])
        self.assertEqual(client.frame()[0], 0)
        client.close()
        self.wait_until_closed(2)
        for once in ("check", "drivers", "corner"):
            self.assertEqual(self.steps().count(once), 1)
        self.assertNotIn("release", self.steps())

    def test_the_corner_ends_when_no_camera_was_asked_for_in_a_while(self):
        self.short(STAYS=0.5, CALL_LOOK=0.1)
        client, _ = self.open()
        # However long a camera is on.
        time.sleep(1)
        self.assertEqual(self.steps()[-1], "corner: stream device@1.1/vendor_qti/2 1280x720 /data/local/tmp/feed.nv12")
        closed = time.monotonic()
        client.close()
        self.wait_for_step("release")
        self.assertGreaterEqual(time.monotonic() - closed, 0.5)
        # It ended because its input did, not because it was made to.
        self.assertEqual(self.steps()[-2:], ["corner: ended", "release"])
        self.assertIsNone(self.cameras.corner)
        # The next camera gets a new one.
        client, answers = self.open(1)
        self.assertNotIn(FIRST_USE, answers)
        self.assertEqual(self.steps().count("corner"), 2)
        self.assertEqual(self.steps()[-2], "corner")
        self.assertEqual(client.frame()[0], 0)

    def test_android_is_attached_only_while_the_corner_runs(self):
        self.short(STAYS=0.4, CALL_LOOK=0.1)
        client, _ = self.open()
        self.assertNotIn("release", self.steps())
        client.close()
        self.wait_until_closed()
        self.assertNotIn("release", self.steps())
        self.wait_for_step("release")
        self.assertEqual(self.steps()[-2], "corner: ended")

    def test_a_corner_that_ended_while_it_stayed_is_not_used_again(self):
        self.short(CALL_LOOK=600)
        client, _ = self.open()
        client.close()
        self.wait_until_closed()
        corner = self.cameras.corner
        corner.steps.kill()
        corner.steps.wait(WAIT)
        client, _ = self.open(1)
        self.assertEqual(client.frame()[0], 0)
        self.assertEqual(self.steps().count("corner"), 2)
        self.assertIsNot(self.cameras.corner, corner)
        # No look for a corner that is not there.
        self.assertNotIn("look", self.steps())

    def test_a_corner_that_stayed_and_does_not_answer_is_replaced(self):
        self.short(AGAIN_WITHIN=0.5)
        client, _ = self.open()
        client.close()
        self.wait_until_closed()
        (self.test / "corner.late").write_text("")
        client, answers = self.open(1)
        self.assertEqual(answers[-1]["turn"], 270)
        self.assertEqual(client.frame()[0], 0)
        self.assertEqual(self.asked_for(), ["device@1.1/vendor_qti/2", "device@1.1/vendor_qti/1",
                                            "device@1.1/vendor_qti/1"])
        steps = self.steps()
        # The one that did not answer was asked to end at once, and Android stayed attached for the new one.
        self.assertLess(steps.index("corner: asked to end"), len(steps) - 2)
        self.assertEqual(steps[-2], "corner")
        self.assertNotIn("release", steps)

    def test_devices_that_cannot_be_made_roots_alone_again_end_the_corner(self):
        client, _ = self.open()
        client.close()
        self.wait_until_closed()
        (self.test / "look.result").write_text("1")
        # The step that starts a corner looks at them too, and here it finds nothing wrong.
        client, _ = self.open(1)
        self.assertEqual(client.frame()[0], 0)
        steps = self.steps()
        self.assertEqual(steps[steps.index("look") + 1:][:2], ["corner: ended", "corner"])

    def test_a_fault_of_the_kernel_that_shows_between_two_cameras_keeps_them_off(self):
        client, _ = self.open()
        client.close()
        self.wait_until_closed()
        (self.test / "look.result").write_text("3")
        self.assertEqual(self.refused(1), camera.PROBLEMS[3])
        self.wait_for_step("release")
        self.assertEqual(self.steps()[-3:], ["look", "corner: ended", "release"])
        steps = self.steps()
        self.assertEqual(self.refused(), camera.PROBLEMS[3])
        self.assertEqual(self.steps(), steps)

    def test_a_fault_of_the_kernel_that_shows_when_the_corner_ends_keeps_the_cameras_off(self):
        self.short(STAYS=0.3, CALL_LOOK=0.1)
        (self.test / "corner.result").write_text("3")
        client, _ = self.open()
        client.close()
        self.wait_for_step("release")
        self.assertEqual(self.refused(1), camera.PROBLEMS[3])
        self.assertEqual(self.steps().count("corner"), 1)

    def used_once(self):
        """The drivers are loaded, and the corner of the first camera has ended again."""
        with mock.patch.object(camera, "STAYS", 0.1), mock.patch.object(camera, "CALL_LOOK", 0.05):
            client, _ = self.open()
            client.close()
            self.wait_for_step("release")
            # The step is over a moment before the service is free for the next request.
            with self.cameras.one_at_a_time:
                pass

    def prepare(self):
        self.assertIsNone(self.client(do="prepare").answer(), "there is no answer, only an end")

    def test_the_corner_can_be_started_ahead_and_switches_no_camera_on(self):
        self.used_once()
        self.prepare()
        self.wait_for(lambda: self.cameras.corner.waits(), "the corner did not start")
        self.assertEqual(self.steps()[-2:], ["release", "corner"])
        self.assertEqual(self.asked_for(), ["device@1.1/vendor_qti/2"])
        # Once more changes nothing, and a camera finds it there.
        self.prepare()
        client, answers = self.open(1)
        self.assertEqual(len(answers), 1)
        self.assertEqual(client.frame()[0], 0)
        self.assertEqual(self.steps()[-2:], ["look", "corner: stream device@1.1/vendor_qti/1 1280x720 "
                                                     "/data/local/tmp/feed.nv12"])
        self.assertEqual(self.steps().count("corner"), 2)
        # While a camera is on, there is nothing to start.
        self.prepare()
        self.assertEqual(client.frame()[0], 1)

    def test_a_corner_that_was_started_ahead_ends_by_itself_too(self):
        self.used_once()
        self.short(STAYS=0.6, CALL_LOOK=0.1)
        begun = time.monotonic()
        self.prepare()
        # Whoever says again that a camera may be wanted lets it stay longer.
        time.sleep(0.4)
        self.prepare()
        self.wait_for_step("release", 2)
        self.assertGreaterEqual(time.monotonic() - begun, 1)
        self.assertEqual(self.steps()[-3:], ["corner", "corner: ended", "release"])

    def test_a_camera_that_is_asked_for_while_the_corner_starts_waits_for_it(self):
        self.used_once()
        (self.test / "corner.slow").write_text("1")
        # Longer than a corner may take that has been waiting for a request.
        self.short(AGAIN_WITHIN=0.2)
        self.prepare()
        self.wait_for_step("corner", 2)
        client, _ = self.open(1)
        self.assertEqual(client.frame()[0], 0)
        self.assertEqual(self.steps().count("corner"), 2)
        # Its own step has only just looked at the devices.
        self.assertNotIn("look", self.steps())

    def test_nothing_is_started_ahead_before_the_first_camera_during_a_call_or_after_a_fault(self):
        self.prepare()
        self.assertEqual(self.steps(), [])
        self.used_once()
        steps = self.steps()
        (self.test / "calls").write_text("active\n")
        self.prepare()
        (self.test / "calls").write_text("")
        self.cameras.broken = camera.PROBLEMS[3]
        self.prepare()
        self.assertEqual(self.steps(), steps)
        self.assertIsNone(self.cameras.corner)

    def test_another_android_than_the_tried_one_is_refused_each_time(self):
        for _ in range(2):
            (self.test / "check.result").write_text("5")
            self.assertEqual(self.refused(), camera.PROBLEMS[5])
        self.assertEqual(self.steps(), ["check", "release"] * 2)

    def test_after_a_restart_while_the_drivers_loaded_one_try_is_left_out(self):
        (self.test / "drivers.result").write_text("4")
        self.assertIn("restarted while the camera was starting", self.refused())
        self.assertEqual(self.steps(), ["check", "drivers", "release"])
        self.open()
        self.assertEqual(self.steps()[3:5], ["check", "drivers"])

    def test_after_a_fault_of_the_kernel_the_cameras_stay_off(self):
        (self.test / "drivers.result").write_text("3")
        self.assertEqual(self.refused(), camera.PROBLEMS[3])
        steps = self.steps()
        self.assertEqual(self.refused(1), camera.PROBLEMS[3])
        self.assertEqual(self.steps(), steps)

    def test_a_step_that_fails_is_said_plainly_and_tried_again(self):
        (self.test / "check.result").write_text("1")
        self.assertEqual(self.refused(), "The camera did not start.")
        self.open()

    def test_a_stabilizer_check_that_has_not_ended_is_told_and_the_next_try_looks_again(self):
        (self.test / "drivers.result").write_text("6")
        message = self.refused()
        self.assertEqual(message, camera.PROBLEMS[6])
        self.assertIn("Do not restart the phone", message)
        self.assertEqual(self.steps(), ["check", "drivers", "release"])
        self.open()
        self.assertEqual(self.steps()[3:5], ["check", "drivers"])

    def test_a_phone_that_is_still_starting_is_told_and_the_next_try_looks_again(self):
        (self.test / "drivers.result").write_text("7")
        self.assertEqual(self.refused(), camera.PROBLEMS[7])
        self.assertEqual(self.steps(), ["check", "drivers", "release"])
        self.open()

    def test_a_link_that_the_corner_left_in_its_data_is_not_followed(self):
        """The corner's programs are root in their /data. A link there must not lead the service, which is root
        outside the corner, to other files."""
        elsewhere = self.test / "elsewhere"
        (elsewhere / "tmp").mkdir(parents=True)
        for kept in ("feed.nv12", "tmp/feed.nv12"):
            (elsewhere / kept).write_text("a file of Tabula")
        before = sorted(str(path.relative_to(elsewhere)) for path in elsewhere.rglob("*"))
        data = self.test / "data"
        for link, target in (("local", elsewhere), ("local/tmp", elsewhere)):
            with self.subTest(link):
                (data / link).parent.mkdir(parents=True, exist_ok=True)
                (data / link).symlink_to(target)
                self.assertEqual(self.refused(), "The camera did not start.")
                self.assertEqual(sorted(str(path.relative_to(elsewhere)) for path in elsewhere.rglob("*")), before)
                for kept in ("feed.nv12", "tmp/feed.nv12"):
                    self.assertEqual((elsewhere / kept).read_text(), "a file of Tabula")
                self.assertNotIn("corner", self.steps())
                # Android does not stay attached.
                self.assertEqual(self.steps()[-1], "release")
                (data / link).unlink()
        # Without the links the camera opens.
        self.open()

    def test_a_link_in_place_of_the_pipe_is_taken_away_and_not_followed(self):
        kept = self.test / "a file of Tabula"
        kept.write_text("as it was")
        self.pipe.parent.mkdir(parents=True)
        self.pipe.symlink_to(kept)
        client, _ = self.open()
        self.assertEqual(client.frame()[0], 0)
        self.assertTrue(stat.S_ISFIFO(self.pipe.lstat().st_mode))
        self.assertEqual(kept.read_text(), "as it was")
        client.close()
        self.wait_until_closed()
        self.wait_for(lambda: not os.path.lexists(self.pipe), "the pipe stayed")
        self.assertEqual(kept.read_text(), "as it was")

    def test_no_camera_during_a_call(self):
        for calls in ("active", "terminated\nringing-in", "dialing"):
            (self.test / "calls").write_text(calls + "\n")
            self.assertEqual(self.refused(), "The camera cannot be used during a call.")
        self.assertEqual(self.steps(), [])

    def test_a_call_that_begins_switches_the_camera_off(self):
        self.short(CALL_LOOK=0.1)
        (self.test / "calls").write_text("terminated\n")
        client, _ = self.open()
        self.assertEqual(client.frame()[0], 0)
        # Several looks that find no call: the camera stays on.
        time.sleep(0.8)
        self.assertEqual(client.frame()[0], 1)
        self.assertNotIn("corner: asked to end", self.steps())
        (self.test / "calls").write_text("terminated\nringing-in\n")
        began = time.monotonic()
        self.assertEqual(client.answer(), {"event": "ended",
                                           "message": "A call began, and the camera cannot be used during a call."})
        # The steps are asked to end the stream at once: not when its reader has left, and not only after the
        # time that a camera has for switching off.
        self.wait_for_step("corner: asked to end")
        self.wait_for_step("release")
        self.assertLess(time.monotonic() - began, camera.ENDS_WITHIN / 2)
        self.assertEqual(self.refused(), "The camera cannot be used during a call.")
        (self.test / "calls").write_text("terminated\nterminated\n")
        self.open(1)
        self.assertEqual(self.steps().count("corner"), 2)

    def test_a_call_that_begins_ends_a_corner_that_only_stayed(self):
        self.short(CALL_LOOK=0.1)
        (self.test / "calls").write_text("terminated\n")
        client, _ = self.open()
        client.close()
        self.wait_until_closed()
        time.sleep(0.5)
        self.assertNotIn("release", self.steps())
        (self.test / "calls").write_text("terminated\ndialing\n")
        self.wait_for_step("release")
        self.assertEqual(self.steps()[-2:], ["corner: asked to end", "release"])
        self.assertIsNone(self.cameras.corner)

    def test_calls_that_have_ended_or_gone_do_not_count(self):
        (self.test / "calls").write_text("terminated\nvanished\n")
        self.assertFalse(camera.in_call())
        self.open()

    def test_a_phone_without_a_modem_has_no_call(self):
        self.assertFalse(camera.in_call())
        with mock.patch.dict(os.environ, PATH="/nowhere"):
            self.assertFalse(camera.in_call())

    def test_a_camera_that_stops_by_itself_is_told(self):
        (self.test / "corner.frames").write_text("3")
        client, _ = self.open()
        self.assertEqual([client.frame()[0] for _ in range(3)], [0, 1, 2])
        self.assertIsNone(client.frame())
        self.assertEqual(client.answer(), {"event": "ended", "message": ""})
        # Without a problem of its own, the corner stays for the next camera.
        client, _ = self.open(1)
        self.assertEqual(self.steps().count("corner"), 1)

    def test_a_camera_that_stops_with_a_problem_is_told_and_the_next_one_gets_a_new_corner(self):
        (self.test / "corner.frames").write_text("2")
        (self.test / "corner.off").write_text("1")
        client, _ = self.open()
        self.assertEqual([client.frame()[0] for _ in range(2)], [0, 1])
        self.assertIsNone(client.frame())
        self.assertEqual(client.answer(), {"event": "ended", "message": ""})
        self.wait_for_step("release")
        # A look at the kernel's log, which had nothing, and the corner was let end.
        self.assertEqual(self.steps()[-3:], ["look", "corner: ended", "release"])
        (self.test / "corner.frames").unlink()
        client, _ = self.open(1)
        self.assertEqual(client.frame()[0], 0)
        self.assertEqual(self.steps().count("corner"), 2)

    def test_a_fault_of_the_kernel_while_a_camera_is_on_is_told_and_keeps_them_off(self):
        (self.test / "corner.frames").write_text("1")
        (self.test / "corner.off").write_text("1")
        (self.test / "look.result").write_text("3")
        client, _ = self.open()
        client.frame()
        self.assertEqual(client.answers_until("ended")[-1], {"event": "ended", "message": camera.PROBLEMS[3]})
        self.wait_for_step("release")
        self.assertEqual(self.refused(), camera.PROBLEMS[3])
        self.assertEqual(self.steps().count("corner"), 1)

    def test_a_corner_that_ends_while_a_camera_is_on_is_told(self):
        self.short(CALL_LOOK=600)
        client, _ = self.open()
        self.assertEqual(client.frame()[0], 0)
        self.cameras.corner.steps.kill()
        self.assertEqual(client.answers_until("ended")[-1], {"event": "ended", "message": ""})
        self.wait_for_step("release")
        self.assertIsNone(self.cameras.corner)
        client, _ = self.open(1)
        self.assertEqual(client.frame()[0], 0)

    def test_a_corner_that_does_not_start_is_ended_at_once(self):
        (self.test / "corner.late").write_text("")
        began = time.monotonic()
        self.short(STARTS_WITHIN=0.5)
        self.assertEqual(self.refused(), "The camera did not start.")
        # It is not left the time that a camera has for switching off: nobody will read its frames.
        self.assertLess(time.monotonic() - began, camera.ENDS_WITHIN / 2)
        self.assertEqual(self.steps()[-2:], ["corner: asked to end", "release"])
        # Only one try: a corner that has just started is not replaced.
        self.assertEqual(self.steps().count("corner"), 1)

    def test_a_camera_that_is_not_closed_ends_the_corner(self):
        (self.test / "corner.deaf").write_text("")
        client, _ = self.open()
        client.frame()
        self.short(ENDS_WITHIN=0.5)
        client.close()
        self.wait_for_step("release")
        self.assertEqual(self.steps()[-2], "corner: asked to end")
        self.assertIsNone(self.cameras.corner)

    def test_a_corner_that_does_not_end_is_made_to(self):
        """One that goes on when it is asked to end, as when its step cannot end it."""
        (self.test / "bin/camera-steps").write_text(STEPS.replace(
            'exec "$PYTHON" "$TEST/corner.py"', "trap '' TERM; cat > /dev/null; exec sleep 600"))
        self.short(STARTS_WITHIN=0.3, ENDS_WITHIN=0.3)
        began = time.monotonic()
        self.assertEqual(self.refused(), "The camera did not start.")
        self.assertLess(time.monotonic() - began, WAIT)
        self.assertEqual(self.steps()[-1], "release")
        self.assertIsNone(self.cameras.corner)

    def test_the_next_camera_waits_until_the_last_one_is_off(self):
        first, _ = self.open()
        second = self.client(do="open", place=1)
        self.assertEqual(second.answer(), {"event": "wait", "message": "The camera is being switched off first."})
        self.assertEqual(self.asked_for(), ["device@1.1/vendor_qti/2"])
        first.close()
        self.assertEqual(second.answers_until("stream")[-1]["turn"], 270)
        self.assertEqual(second.frame()[0], 0)
        # In the same corner, and only when our program had closed the first one.
        steps = self.steps()
        self.assertEqual(steps.count("corner"), 1)
        self.assertNotIn("release", steps)
        self.assertTrue(steps[-3].startswith("corner: the reader left after "), steps)
        self.assertEqual(steps[-2:], ["look", "corner: stream device@1.1/vendor_qti/1 1280x720 "
                                              "/data/local/tmp/feed.nv12"])

    def test_a_camera_that_stays_in_use_is_said_so(self):
        self.open()
        with mock.patch.object(camera, "FREE_WITHIN", 0.3):
            self.assertEqual(self.refused(1), "The camera is in use.")

    def test_who_leaves_while_the_cameras_start_gets_no_camera(self):
        (self.test / "drivers.seconds").write_text("1")
        client = self.client(do="open", place=0)
        self.assertEqual(client.answer()["event"], "wait")
        client.close()
        self.wait_for_step("release")
        # The drivers were loaded to their end all the same, and the next one does not wait for them.
        self.assertEqual(self.steps(), ["check", "drivers", "release"])
        _, answers = self.open()
        self.assertNotIn(FIRST_USE, answers)

    def test_who_leaves_while_the_corner_starts_leaves_it_for_the_next_one(self):
        (self.test / "corner.slow").write_text("1")
        client = self.client(do="open", place=0)
        self.wait_for_step("corner")
        client.close()
        # Our program finds no pipe when Android's camera service has started, and no camera is switched on.
        self.wait_for_step("corner: no pipe with a reader")
        self.assertFalse(os.path.lexists(self.pipe))
        client, _ = self.open(1)
        self.assertEqual(client.frame()[0], 0)
        self.assertEqual(self.steps().count("corner"), 1)
        self.assertNotIn("corner: asked to end", self.steps())
        self.assertNotIn("release", self.steps())

    def test_who_leaves_a_corner_that_never_answers_ends_it(self):
        (self.test / "corner.late").write_text("")
        self.short(ENDS_WITHIN=0.5)
        client = self.client(do="open", place=0)
        self.wait_for(lambda: self.asked_for(), "our program was not asked")
        began = time.monotonic()
        client.close()
        self.wait_for_step("release")
        self.assertLess(time.monotonic() - began, WAIT / 2)
        self.assertEqual(self.steps()[-2:], ["corner: asked to end", "release"])

    def test_only_the_cameras_that_were_tried_can_be_asked_for(self):
        for place in (2, -1, "0", None, True, 1.0):
            self.assertEqual(self.refused(place), "There is no such camera.")
        self.assertEqual(self.steps(), [])

    def test_what_is_no_request_is_dropped(self):
        for data in (b"", b"nonsense", b"[]", b'{"do": "restart"}', b'{"place": 0}'):
            connection = socket.socket(socket.AF_UNIX, socket.SOCK_SEQPACKET)
            self.addCleanup(connection.close)
            connection.connect(self.path)
            connection.send(data)
            self.assertTrue(select.select([connection], [], [], WAIT)[0])
            self.assertEqual(connection.recv(100), b"")
        self.assertEqual(self.steps(), [])
        self.open()

    def test_another_user_is_not_served(self):
        self.cameras.users = {os.getuid() + 1}
        self.assertIsNone(self.client(do="cameras").answer())

    def test_the_socket_is_not_open_to_everybody(self):
        self.assertEqual(stat.S_IMODE(os.stat(self.path).st_mode), 0o600)
        self.assertEqual(stat.S_IMODE((self.test / "run").stat().st_mode), 0o755)

    def test_the_phones_user_may_use_the_socket(self):
        self.listener.close()
        me = mock.Mock(pw_gid=os.getgid(), pw_uid=os.getuid())
        with mock.patch.object(camera.pwd, "getpwnam", return_value=me) as asked:
            listener = camera.listen()
        self.addCleanup(listener.close)
        asked.assert_called_with("mobile")
        self.assertEqual(stat.S_IMODE(os.stat(self.path).st_mode), 0o660)

    def test_the_socket_gets_its_name_only_when_it_is_ready(self):
        """Whoever finds the socket can connect: nobody meets one that does not listen yet, or one that is not
        yet the phone's user's."""
        run = self.test / "run-again"
        found = []

        class Watched(socket.socket):
            def listen(inner, *words):
                found.append({name: stat.S_IMODE(os.stat(run / name).st_mode) for name in os.listdir(run)})
                return super().listen(*words)

        me = mock.Mock(pw_gid=os.getgid(), pw_uid=os.getuid())
        with mock.patch.object(camera, "RUN", run), mock.patch.object(camera.socket, "socket", Watched), \
                mock.patch.object(camera.pwd, "getpwnam", return_value=me):
            listener = camera.listen()
        self.addCleanup(listener.close)
        self.assertEqual(found, [{"socket.new": 0o660}])
        self.assertEqual(os.listdir(run), ["socket"])
        client = socket.socket(socket.AF_UNIX, socket.SOCK_SEQPACKET)
        self.addCleanup(client.close)
        client.connect(str(run / "socket"))


class ProgramTest(Base):
    """The service as the phone runs it."""

    def start(self):
        self.process = subprocess.Popen([sys.executable, str(SCRIPT)], env=os.environ | self.environment,
                                        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        self.addCleanup(self.process.stdout.close)
        self.addCleanup(self.process.wait, WAIT)
        self.addCleanup(self.process.kill)
        self.wait_for(lambda: os.path.exists(self.path), "no socket")

    def stop(self):
        self.process.send_signal(signal.SIGTERM)
        said = self.process.communicate(timeout=WAIT)[0]
        self.assertEqual(self.process.returncode, 0, said)
        return said

    def test_it_loads_nothing_until_somebody_asks(self):
        self.start()
        time.sleep(0.3)
        self.assertEqual(self.steps(), [])
        said = self.stop()
        self.assertIn("listening; 2 cameras, nothing loaded", said)
        self.assertFalse(os.path.exists(self.path))

    def test_asked_to_end_it_switches_the_camera_off(self):
        self.start()
        client = self.client(do="open", place=0)
        self.assertEqual(client.answers_until("stream")[-1]["event"], "stream")
        client.frame()
        said = self.stop()
        self.assertIn("Back camera: on", said)
        self.assertIn("corner: asked to end", self.steps())

    def test_asked_to_end_it_ends_a_corner_that_only_stayed(self):
        self.start()
        client = self.client(do="open", place=1)
        self.assertEqual(client.answers_until("stream")[-1]["event"], "stream")
        client.frame()
        client.close()
        self.wait_until_closed()
        self.wait_for(lambda: not os.path.lexists(self.pipe), "the pipe stayed")
        said = self.stop()
        self.assertIn("Front camera: off (0), its reader has left", said)
        self.assertEqual(self.steps()[-1], "corner: asked to end")

    def test_it_says_in_its_log_what_went_wrong(self):
        (self.test / "check.result").write_text("5")
        self.start()
        self.assertEqual(self.client(do="open", place=1).answers_until("failed")[-1]["message"], camera.PROBLEMS[5])
        self.assertIn(f"Front camera: {camera.PROBLEMS[5]}", self.stop())

    def test_vision_shows_takes_and_records_through_it(self):
        """Vision's own service on the other side, as on the phone."""
        self.start()
        home = self.test / "home"
        home.mkdir()
        vision = subprocess.Popen(
            [sys.executable, str(ROOT / "scripts/vision-service.py")], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            env=os.environ | {"HOME": str(home), "XDG_CONFIG_HOME": str(home / ".config"), "TABULA_CAMERA_SOURCE": "",
                              "TABULA_CAMERA_SERVICE": self.path,
                              "TABULA_MICROPHONE_SOURCE": "filesrc location=/nothing"})
        self.addCleanup(vision.stdout.close)
        self.addCleanup(vision.wait, WAIT)
        self.addCleanup(vision.stdin.close)
        frames = []

        def ask(**request):
            vision.stdin.write(json.dumps(request).encode() + b"\n")
            vision.stdin.flush()

        def wait(kind):
            while line := vision.stdout.readline():
                event = json.loads(line)
                if event["event"] == "frame":
                    frames.append((event["width"], event["height"]))
                    vision.stdout.read(event["bytes"])
                    continue
                self.assertEqual(event["event"], kind, event)
                return event
            self.fail(f"Vision's service ended before '{kind}'")

        ask(do="open_camera", place=0)
        self.assertEqual(wait("camera"), {"event": "camera", "place": 0, "count": 2, "front": False})
        ask(do="shoot")
        photo = Path(wait("shot")["path"])
        self.assertEqual(photo.parent, home / "Pictures/Camera")
        ask(do="record")
        self.assertEqual(wait("recording"), {"event": "recording", "sound": False})
        time.sleep(1)
        ask(do="stop_recording")
        video = Path(wait("recorded")["path"])
        self.assertEqual(video.parent, home / "Videos/Camera")
        ask(do="describe", path=str(video))
        described = wait("described")
        # The camera is turned right by a quarter, so the pictures stand upright.
        self.assertEqual((described["width"], described["height"]), (720, 1280))
        self.assertGreater(described["seconds"], 0.5)
        self.assertEqual(set(frames), {(720, 1280)})
        ask(do="open_camera", place=1)
        self.assertEqual(wait("camera"), {"event": "camera", "place": 1, "count": 2, "front": True})
        ask(do="close_camera")
        self.wait_until_closed(2)
        self.assertEqual(self.asked_for(), ["device@1.1/vendor_qti/2", "device@1.1/vendor_qti/1"])
        # Both in one corner.
        self.assertEqual(self.steps().count("corner"), 1)
        self.stop()


if __name__ == "__main__":
    unittest.main()
