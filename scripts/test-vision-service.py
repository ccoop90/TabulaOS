#!/usr/bin/env python3
import importlib.util
import json
import os
from pathlib import Path
import queue
import select
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest import mock

from gi.repository import GObject

SERVICE = Path(__file__).with_name("vision-service.py")
spec = importlib.util.spec_from_file_location("vision", SERVICE)
vision = importlib.util.module_from_spec(spec)
spec.loader.exec_module(vision)
Gst = vision.Gst
vision.start_gstreamer()

CAMERA = "videotestsrc is-live=true pattern={} ! video/x-raw,width={},height={},framerate=30/1"
CAMERAS = f"{CAMERA.format('smpte', 640, 480)}|{CAMERA.format('ball', 320, 240)}"
WAIT = 20


class Microphone(Gst.Bin):
    """Like PulseAudio's, it tells which device it uses."""
    __gstmetadata__ = ("Microphone", "Source", "A microphone for these tests", "Tabula")
    __gsttemplates__ = Gst.PadTemplate.new("src", Gst.PadDirection.SRC, Gst.PadPresence.ALWAYS, Gst.Caps.new_any())
    current_device = GObject.Property(type=str, default="headset")

    def __init__(self):
        super().__init__()
        sound = Gst.ElementFactory.make("audiotestsrc")
        sound.set_property("is-live", True)
        self.add(sound)
        self.add_pad(Gst.GhostPad.new("src", sound.get_static_pad("src")))


Gst.Element.register(None, "testmicrophone", 0, Microphone)


def make(text):
    pipeline = Gst.parse_launch(text)
    pipeline.set_state(Gst.State.PLAYING)
    message = pipeline.get_bus().timed_pop_filtered(
        WAIT * Gst.SECOND, Gst.MessageType.EOS | Gst.MessageType.ERROR)
    pipeline.set_state(Gst.State.NULL)
    if not message or message.type == Gst.MessageType.ERROR:
        raise RuntimeError(message.parse_error() if message else "timeout")


def corner(path):
    """The first pixel of a picture: its red, green and blue."""
    pipeline = Gst.parse_launch(f"filesrc location={vision.quoted(path)} ! jpegdec ! videoconvert "
                                "! video/x-raw,format=RGB ! appsink name=out sync=false")
    pipeline.set_state(Gst.State.PLAYING)
    buffer = pipeline.get_by_name("out").emit("pull-sample").get_buffer()
    pipeline.set_state(Gst.State.NULL)
    return buffer.extract_dup(0, 3)


class Base(unittest.TestCase):
    def setUp(self):
        self.home = Path(self.enterContext(tempfile.TemporaryDirectory()))


class DescribeTest(Base):
    def test_a_video_gives_its_length_size_and_a_still(self):
        video, still = self.home / 'a "b" \\c.mp4', self.home / "still.jpg"
        make("videotestsrc num-buffers=60 ! video/x-raw,width=320,height=180,framerate=30/1 "
             f"! x264enc ! h264parse ! mp4mux ! filesink location={vision.quoted(video)}")
        found = vision.describe(video, still, 64)
        self.assertAlmostEqual(found["seconds"], 2, delta=0.2)
        self.assertEqual((found["width"], found["height"], found["turn"]), (320, 180, 0))
        self.assertTrue(still.read_bytes().startswith(b"\xff\xd8"))
        self.assertEqual([path.name for path in self.home.glob("*.part")], [])

    def test_a_video_can_be_watched_when_its_still_cannot_be_kept(self):
        video = self.home / "a.webm"
        make("videotestsrc num-buffers=30 ! video/x-raw,width=320,height=180,framerate=30/1 "
             f"! vp8enc ! webmmux ! filesink location={video}")
        with mock.patch.object(Path, "write_bytes", side_effect=OSError(28, "No space left on device")):
            found = vision.describe(video, self.home / "still.jpg", 64)
        self.assertEqual((found["width"], found["height"]), (320, 180))
        self.assertIn("No space left", found["error"])
        self.assertEqual([path.name for path in self.home.iterdir()], ["a.webm"])

    def test_white_stays_white_and_black_black(self):
        for color in "white", "black":
            for size in (320, 180), (1280, 720):  # Small and large videos code their colours differently.
                with self.subTest(color=color, size=size):
                    video, still = self.home / "a.mp4", self.home / "still.jpg"
                    make(f"videotestsrc num-buffers=5 pattern={color} ! video/x-raw,format=I420,width={size[0]},"
                         f"height={size[1]} ! x264enc ! h264parse ! mp4mux ! filesink location={video}")
                    vision.describe(video, still, 64)
                    for value in corner(still):
                        self.assertAlmostEqual(value, 255 if color == "white" else 0, delta=3)

    def test_the_way_the_phone_was_held_is_read(self):
        video = self.home / "a.mp4"
        make("videotestsrc num-buffers=30 ! video/x-raw,width=320,height=180 ! x264enc ! h264parse "
             f"! mp4mux ! filesink location={video}")
        # Phones write a quarter turn into the track's matrix.
        data = bytearray(video.read_bytes())
        place = data.index(b"tkhd") + 44
        data[place:place + 36] = struct.pack(">9i", 0, 1 << 16, 0, -1 << 16, 0, 0, 180 << 16, 0, 1 << 30)
        video.write_bytes(data)
        self.assertEqual(vision.describe(video)["turn"], 1)

    def test_a_playlist_that_calls_itself_a_video_is_not_followed(self):
        with socket.create_server(("127.0.0.1", 0)) as server:
            address = f"http://127.0.0.1:{server.getsockname()[1]}"
            for name, text in {
                "hls": f"#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXTINF:4.0,\n{address}/a.ts\n#EXT-X-ENDLIST\n",
                "dash": '<?xml version="1.0"?>\n<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static" '
                        'mediaPresentationDuration="PT10S" minBufferTime="PT2S" '
                        f'profiles="urn:mpeg:dash:profile:isoff-on-demand:2011"><BaseURL>{address}/</BaseURL>'
                        '<Period><AdaptationSet mimeType="video/mp4"><Representation id="1" codecs="avc1.4d401f" '
                        'width="320" height="240" bandwidth="100000"><BaseURL>a.mp4</BaseURL>'
                        '<SegmentBase indexRange="0-100"><Initialization range="0-50"/></SegmentBase>'
                        '</Representation></AdaptationSet></Period></MPD>\n',
            }.items():
                with self.subTest(name):
                    video = self.home / f"{name}.mp4"
                    video.write_text(text)
                    with self.assertRaises(ValueError):
                        vision.describe(video)
                    server.settimeout(0.5)
                    with self.assertRaises(TimeoutError):
                        server.accept()

    def test_what_is_no_video_is_refused(self):
        for name, data in (("a.mp4", b"hello " * 100), ("b.mp4", b"")):
            (self.home / name).write_bytes(data)
            with self.assertRaises((ValueError, vision.GLib.Error)):
                vision.describe(self.home / name, self.home / "still.jpg")
        self.assertFalse((self.home / "still.jpg").exists())


class RecorderTest(Base):
    def test_only_a_microphone_that_delivers_is_used(self):
        for microphone, works in (
                ("testmicrophone", True),
                # What the speaker plays: PulseAudio offers it if there is no microphone.
                ("testmicrophone current-device=tabula_speaker.monitor", False),
                ("appsrc is-live=true", False), ("filesrc location=/nothing", False), ("nothing", False)):
            with self.subTest(microphone):
                self.assertEqual(vision.Recorder.microphone_works(microphone), works)

    def test_a_recording_takes_as_long_as_it_took(self):
        pipeline = Gst.parse_launch("videotestsrc num-buffers=1 ! video/x-raw,width=320,height=240 ! appsink name=out")
        pipeline.set_state(Gst.State.PLAYING)
        picture = pipeline.get_by_name("out").emit("pull-sample")
        pipeline.set_state(Gst.State.NULL)
        with (mock.patch.object(vision, "media_folder", return_value=self.home),
                mock.patch.dict(os.environ, TABULA_MICROPHONE_SOURCE="testmicrophone")):
            recorder = vision.Recorder(picture)
        self.assertTrue(recorder.sound)
        # PulseAudio's clock starts late and runs a little differently. The pictures must not follow it.
        self.assertTrue(recorder.pipeline.flags & int(Gst.PipelineFlags.FIXED_CLOCK))
        for _ in range(20):
            recorder.push(picture)
            time.sleep(0.05)
        self.assertAlmostEqual(vision.describe(recorder.finish())["seconds"], 1, delta=0.3)


class CapsTest(unittest.TestCase):
    def test_a_sharp_picture_that_moves_is_chosen(self):
        caps = Gst.Caps.from_string(
            "video/x-raw,width=3840,height=2160,framerate=5/1;video/x-raw,width=640,height=480,framerate=30/1;"
            "image/jpeg,width=1920,height=1080,framerate=30/1;video/x-bayer,width=4000,height=3000")
        self.assertIn("1920", vision.best_caps(caps).to_string())
        self.assertIsNone(vision.best_caps(Gst.Caps.from_string("video/x-bayer,width=4000,height=3000")))


    def test_a_range_is_not_used_at_its_smallest(self):
        size = "width=[32,4096],height=[32,3072]"
        for offer, chosen in (
                (f"{size},framerate=[0/1,120/1]", (1920, 1080, 30)), (f"{size}", (1920, 1080, 0)),
                ("width={640,1280,1920},height=720,framerate={5/1,30/1}", (1920, 720, 30)),
                ("width=800,height=600,framerate=[1/1,15/1]", (800, 600, 15))):
            with self.subTest(offer):
                shape = vision.best_caps(Gst.Caps.from_string(f"video/x-raw,format=NV12,{offer}")).get_structure(0)
                self.assertEqual((shape.get_int("width")[1], shape.get_int("height")[1],
                                  shape.get_fraction("framerate")[1]), chosen)


class Running(Base):
    """Vision's service as the shell runs it."""

    def start(self, **extra):
        environment = os.environ | {
            "HOME": str(self.home), "XDG_CONFIG_HOME": str(self.home / ".config"),
            "TABULA_CAMERA_SOURCE": CAMERAS, "TABULA_MICROPHONE_SOURCE": "audiotestsrc is-live=true",
        } | extra
        self.process = subprocess.Popen(
            [sys.executable, str(SERVICE)], stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=environment)
        self.events = queue.Queue()
        self.frames = []
        reader = threading.Thread(target=self.read, daemon=True)
        reader.start()

        def stop():
            if not self.process.stdin.closed:
                self.process.stdin.close()
            self.process.wait(WAIT)
            reader.join(WAIT)
            self.process.stdout.close()
        self.addCleanup(stop)

    def read(self):
        while line := self.process.stdout.readline():
            event = json.loads(line)
            if event["event"] == "frame":
                data = self.process.stdout.read(event["bytes"])
                self.frames.append((event["width"], event["height"], len(data)))
            else:
                self.events.put(event)

    def ask(self, **request):
        self.process.stdin.write(json.dumps(request).encode() + b"\n")
        self.process.stdin.flush()

    def wait(self, kind):
        event = self.events.get(timeout=WAIT)
        self.assertEqual(event["event"], kind, event)
        return event

    def wait_for_frames(self):
        deadline = time.monotonic() + WAIT
        self.frames.clear()
        while len(self.frames) < 3 and time.monotonic() < deadline:
            time.sleep(0.02)
        return self.frames[-1]



class CameraTest(Running):
    def test_photos_are_whole_dated_and_never_overwritten(self):
        self.start()
        self.ask(do="open_camera")
        self.assertEqual(self.wait("camera") | {"event": 0}, {"event": 0, "place": 0, "count": 2, "front": False})
        width, height, size = self.wait_for_frames()
        self.assertEqual((width, height, size), (640, 480, 640 * 480 * 4))
        paths = set()
        for _ in range(3):
            self.ask(do="shoot")
            path = Path(self.wait("shot")["path"])
            paths.add(path)
            self.assertEqual(path.parent, self.home / "Pictures/Camera")
            data = path.read_bytes()
            self.assertTrue(data.startswith(b"\xff\xd8") and data.endswith(b"\xff\xd9"))
            self.assertIn(time.strftime("%Y:%m:%d").encode(), data[:1000])
        self.assertEqual(len(paths), 3)
        self.assertEqual(set((self.home / "Pictures/Camera").iterdir()), paths)

    def test_photos_keep_their_colours(self):
        white = "videotestsrc is-live=true pattern=white ! video/x-raw,format=NV12,width=320,height=240"
        self.start(TABULA_CAMERA_SOURCE=white)
        self.ask(do="open_camera")
        self.wait("camera")
        self.ask(do="shoot")
        for value in corner(self.wait("shot")["path"]):
            self.assertAlmostEqual(value, 255, delta=3)

    def test_the_other_camera_and_then_the_first_again(self):
        self.start()
        for place, width in ((0, 640), (1, 320), (2, 640)):
            self.ask(do="open_camera", place=place)
            self.assertEqual(self.wait("camera")["place"], place % 2)
            self.assertEqual(self.wait_for_frames()[0], width)

    def test_a_recording_has_picture_and_sound(self):
        self.start()
        self.ask(do="open_camera")
        self.wait("camera")
        self.ask(do="record")
        self.assertTrue(self.wait("recording")["sound"])
        time.sleep(2)
        self.ask(do="stop_recording")
        event = self.wait("recorded")
        self.assertIsNone(event["message"])
        path = Path(event["path"])
        self.assertEqual(path.parent, self.home / "Videos/Camera")
        found = vision.describe(path)
        self.assertEqual((found["width"], found["height"]), (640, 480))
        self.assertGreater(found["seconds"], 1.2)
        self.assertLess(found["seconds"], 4)
        make(f"filesrc location={path} ! decodebin name=d d. ! audio/x-raw ! fakesink d. ! video/x-raw ! fakesink")
        self.assertEqual(list(path.parent.iterdir()), [path])

    def test_a_recording_works_without_a_microphone(self):
        self.start(TABULA_MICROPHONE_SOURCE="filesrc location=/nothing")
        self.ask(do="open_camera")
        self.wait("camera")
        self.ask(do="record")
        self.assertFalse(self.wait("recording")["sound"])
        time.sleep(1)
        self.ask(do="stop_recording")
        self.assertTrue(Path(self.wait("recorded")["path"]).is_file())

    def test_leaving_completes_the_recording(self):
        self.start()
        self.ask(do="open_camera")
        self.wait("camera")
        self.ask(do="record")
        self.wait("recording")
        time.sleep(1)
        self.process.stdin.close()
        path = Path(self.wait("recorded")["path"])
        self.assertGreater(vision.describe(path)["seconds"], 0.4)
        self.assertEqual(self.process.wait(WAIT), 0)

    def test_the_camera_is_free_before_the_recording_is_complete(self):
        with mock.patch.dict(os.environ, TABULA_CAMERA_SOURCE=CAMERAS):
            camera = vision.Camera(vision.test_sources()[0], mock.Mock())
        states = []
        camera.recorder = mock.Mock(**{"failure.return_value": None})
        camera.recorder.finish = lambda: states.append(camera.pipeline.get_state(0).state)
        camera.close()
        self.assertEqual(states, [Gst.State.NULL])

    def test_no_camera_is_said_plainly(self):
        self.start(TABULA_CAMERA_SOURCE=" ")
        self.ask(do="open_camera")
        self.assertEqual(self.wait("camera_failed")["message"], "No camera was found.")
        self.ask(do="shoot")
        self.assertEqual(self.wait("camera_failed")["message"], "The camera is not open.")

    def test_videos_are_described_while_the_camera_runs(self):
        self.start()
        self.ask(do="open_camera")
        self.wait("camera")
        (self.home / "a.mp4").write_bytes(b"nothing")
        self.ask(do="describe", path=str(self.home / "a.mp4"), picture=str(self.home / "a.jpg"))
        event = self.wait("described")
        self.assertEqual(event["path"], str(self.home / "a.mp4"))
        self.assertTrue(event["error"])


class PhoneCameras:
    """Stands in for a phone's camera service: answers on a socket, and its cameras write grey frames into a pipe."""
    WIDTH, HEIGHT = 320, 240

    def __init__(self, folder):
        self.path = str(Path(folder) / "socket")
        self.listener = socket.socket(socket.AF_UNIX, socket.SOCK_SEQPACKET)
        self.listener.bind(self.path)
        self.listener.listen(4)
        # What happened, in order.
        self.told = []
        # A message: no camera starts, and that is why.
        self.failure = None
        # Cleared: a camera that is asked for keeps starting.
        self.started = threading.Event()
        self.started.set()
        # Seconds from the start of a camera to its first picture.
        self.dark = 0
        # A number: the camera stops by itself after so many pictures, and says "reason".
        self.frames, self.reason = None, ""
        # One camera is on at a time, as on the phone: the next one waits until the last one is off.
        self.one_at_a_time = threading.Lock()
        self.on = []
        threading.Thread(target=self.accept, daemon=True).start()

    def close(self):
        self.listener.close()

    def accept(self):
        while True:
            try:
                connection, _ = self.listener.accept()
            except OSError:
                return
            threading.Thread(target=self.serve, args=(connection,), daemon=True).start()

    @staticmethod
    def tell(connection, message, files=()):
        try:
            socket.send_fds(connection, [json.dumps(message).encode()], list(files))
        except OSError:
            # The client has left. That shows where it is waited for.
            pass

    def serve(self, connection):
        with connection:
            request = json.loads(connection.recv(4096))
            if request["do"] == "cameras":
                self.tell(connection, {"cameras": [{"name": "Back camera", "front": False},
                                                   {"name": "Front camera", "front": True}]})
                return
            place = request["place"]
            # Vision closes one camera before it asks for the next.
            if any(not select.select([other], [], [], 0)[0] for other in self.on):
                self.told.append(f"asked {place} while another camera was wanted")
            with self.one_at_a_time:
                self.on.append(connection)
                try:
                    self.run(connection, place)
                finally:
                    self.on.remove(connection)

    def run(self, connection, place):
        self.told.append(f"asked {place}")
        self.tell(connection, {"event": "wait", "message": "The cameras are being started."})
        while not self.started.wait(0.02):
            if select.select([connection], [], [], 0)[0]:
                self.told.append(f"given up {place}")
                return
        if self.failure:
            self.tell(connection, {"event": "failed", "message": self.failure})
            return
        reading, writing = os.pipe()
        self.tell(connection, {"event": "stream", "width": self.WIDTH, "height": self.HEIGHT, "rate": 30,
                               "turn": 270 if place else 90}, [reading])
        os.close(reading)
        self.told.append(f"on {place}")
        # Grey: the same brightness everywhere, and no colour.
        frame = bytes([120]) * (self.WIDTH * self.HEIGHT) + bytes([128]) * (self.WIDTH * self.HEIGHT // 2)
        count = 0
        try:
            if select.select([connection], [], [], self.dark)[0]:
                raise BrokenPipeError
            while self.frames is None or count < self.frames:
                rest = frame
                while rest:
                    rest = rest[os.write(writing, rest):]
                count += 1
                time.sleep(1 / 30)
        except BrokenPipeError:
            pass
        os.close(writing)
        if self.frames is not None:
            self.tell(connection, {"event": "ended", "message": self.reason})
        # The camera is on until the client leaves.
        select.select([connection], [], [], WAIT)
        self.told.append(f"off {place}")


class PhoneCameraTest(Running):
    """A phone's own cameras, which its camera service switches on and gives through a pipe."""

    def setUp(self):
        super().setUp()
        self.phone = PhoneCameras(self.home)
        self.addCleanup(self.phone.close)

    def start(self, **extra):
        super().start(TABULA_CAMERA_SOURCE="", TABULA_CAMERA_SERVICE=self.phone.path, **extra)

    def wait_until_told(self, *told):
        deadline = time.monotonic() + WAIT
        while self.phone.told != list(told):
            self.assertLess(time.monotonic(), deadline, self.phone.told)
            time.sleep(0.02)

    def test_they_come_before_any_other_camera_and_stand_upright(self):
        self.start()
        self.ask(do="open_camera")
        self.assertEqual(self.wait("camera"), {"event": "camera", "place": 0, "count": 2, "front": False})
        self.assertEqual(self.wait_for_frames(), (240, 320, 240 * 320 * 4))
        self.ask(do="shoot")
        photo = Path(self.wait("shot")["path"])
        self.assertEqual(photo.parent, self.home / "Pictures" / "Camera")
        self.assertEqual(corner(photo), bytes([120, 120, 120]))
        self.ask(do="describe", path=str(photo))
        described = self.wait("described")
        self.assertEqual((described["width"], described["height"]), (240, 320))

    def test_one_is_switched_off_before_the_other_is_asked_for(self):
        self.start()
        self.ask(do="open_camera")
        self.wait("camera")
        self.ask(do="open_camera", place=1)
        self.assertEqual(self.wait("camera"), {"event": "camera", "place": 1, "count": 2, "front": True})
        self.wait_until_told("asked 0", "on 0", "off 0", "asked 1", "on 1")
        self.ask(do="close_camera")
        self.wait_until_told("asked 0", "on 0", "off 0", "asked 1", "on 1", "off 1")

    def test_leaving_vision_switches_the_camera_off(self):
        self.start()
        self.ask(do="open_camera")
        self.wait("camera")
        self.process.stdin.close()
        self.wait_until_told("asked 0", "on 0", "off 0")
        self.assertEqual(self.process.wait(WAIT), 0)

    def test_a_camera_is_open_when_it_shows_its_first_picture(self):
        self.phone.dark = 1
        self.start()
        self.ask(do="open_camera")
        self.wait_until_told("asked 0", "on 0")
        on = time.monotonic()
        self.wait("camera")
        self.assertGreater(time.monotonic() - on, 0.8)
        self.ask(do="shoot")
        self.wait("shot")

    def test_a_camera_that_does_not_start_says_why(self):
        self.phone.failure = "The camera cannot be used during a call."
        self.start()
        self.ask(do="open_camera")
        self.assertEqual(self.wait("camera_failed"), {
            "event": "camera_failed", "message": "The camera cannot be used during a call.", "for": "open_camera"})
        self.phone.failure = None
        self.ask(do="open_camera")
        self.wait("camera")

    def test_a_camera_that_stops_by_itself_says_so(self):
        self.phone.frames, self.phone.reason = 20, "The camera's driver reported a fault."
        self.start()
        self.ask(do="open_camera")
        self.wait("camera")
        self.assertEqual(self.wait("camera_failed")["message"],
                         "The camera stopped. The camera's driver reported a fault.")
        # The user taps to try again.
        self.phone.frames = None
        self.ask(do="open_camera")
        self.wait("camera")
        self.wait_until_told("asked 0", "on 0", "off 0", "asked 0", "on 0")

    def test_a_camera_that_stops_before_its_first_picture_is_not_open(self):
        self.phone.frames = 0
        self.start()
        self.ask(do="open_camera")
        self.assertEqual(self.wait("camera_failed")["message"], "The camera stopped.")
        self.wait_until_told("asked 0", "on 0", "off 0")
        self.ask(do="shoot")
        self.assertEqual(self.wait("camera_failed")["message"], "The camera is not open.")

    def test_who_goes_on_while_a_camera_starts_does_not_wait_for_it(self):
        self.phone.started.clear()
        self.start()
        self.ask(do="open_camera")
        self.wait_until_told("asked 0")
        self.ask(do="close_camera")
        self.wait_until_told("asked 0", "given up 0")
        # Nothing was said about the camera that was given up.
        self.phone.started.set()
        self.ask(do="open_camera", place=1)
        self.assertEqual(self.wait("camera")["place"], 1)

    def test_who_goes_on_before_the_first_picture_does_not_wait_for_it(self):
        self.phone.dark = WAIT
        self.start()
        self.ask(do="open_camera")
        self.wait_until_told("asked 0", "on 0")
        self.ask(do="close_camera")
        self.wait_until_told("asked 0", "on 0", "off 0")
        self.assertTrue(self.events.empty())

    def test_a_recording_is_kept_when_the_camera_stops(self):
        self.phone.frames = 45
        self.start(TABULA_MICROPHONE_SOURCE="filesrc location=/nothing")
        self.ask(do="open_camera")
        self.wait("camera")
        self.ask(do="record")
        self.wait("recording")
        self.wait("camera_failed")
        self.ask(do="open_camera")
        path = Path(self.wait("recorded")["path"])
        self.assertGreater(vision.describe(path)["seconds"], 0.3)

    def test_a_phone_without_the_service_has_no_such_cameras(self):
        self.phone.close()
        os.unlink(self.phone.path)
        self.assertEqual(vision.phone_cameras(lambda: False), [])
        with mock.patch.dict(os.environ, TABULA_CAMERA_SERVICE=self.phone.path):
            self.assertEqual(vision.phone_cameras(lambda: False), [])


if __name__ == "__main__":
    unittest.main()
