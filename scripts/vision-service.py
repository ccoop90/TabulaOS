#!/usr/bin/env python3
"""Tabula Vision's service: looks into videos and runs the camera.

The shell starts it while Vision is open. Requests come from standard input and events go to
standard output, one JSON object per line. An event with "bytes" is followed by that many
bytes: a picture from the camera, four bytes per pixel, in BGRX order.
"""
import contextlib
import json
import os
from pathlib import Path
import queue
import select
import socket
import sys
import threading
import time

import gi

gi.require_version("Gst", "1.0")
gi.require_version("GstApp", "1.0")
from gi.repository import GLib, Gst, GstApp  # noqa: E402,F401  (GstApp adds the appsink methods)

SECOND = Gst.SECOND
# A broken file must not keep the other videos waiting.
OPEN_TIMEOUT = 10 * SECOND
FINISH_TIMEOUT = 15 * SECOND
# The longer side of the preview. Photos and videos have the camera's own size.
PREVIEW_SIZE = 1280
# Larger pictures than this are more than the preview and an encoder can follow.
MAX_PIXELS = 3840 * 2160
MIN_RATE = 24
# JPEG uses the whole range of each byte, and video does not. Without this, pictures are pale.
# videoconvert only heeds the difference if it starts from RGB.
FOR_JPEG = "video/x-raw,format=BGRx ! videoconvert ! video/x-raw,format=I420,colorimetry=1:4:7:1"
TURNS = {"rotate-0": 0, "rotate-90": 1, "rotate-180": 2, "rotate-270": 3}
# Where a phone's own camera service listens, if the phone has one (os/oneplus12/camera/camera-service.py).
PHONE_CAMERAS = "/run/tabula-camera/socket"
# The first of these that is installed records. The hardware's own encoder comes first.
ENCODERS = (
    ("v4l2h264enc", "v4l2h264enc ! video/x-h264,level=(string)4", "mp4"),
    ("openh264enc", "openh264enc bitrate={rate} complexity=low multi-thread=4", "mp4"),
    ("x264enc", "x264enc bitrate={kilorate} speed-preset=ultrafast tune=zerolatency", "mp4"),
    ("vp8enc", "vp8enc target-bitrate={rate} deadline=1 cpu-used=8 threads=4", "webm"),
)


class CameraError(Exception):
    """Something to tell the user."""


class Superseded(Exception):
    """The user has asked for something else before the camera was open."""


def start_gstreamer():
    Gst.init(None)
    # A playlist can call itself a video. Its addresses must not be visited just to make a still of it.
    for element in Gst.Registry.get().get_feature_list(Gst.ElementFactory):
        if "Adaptive" in (element.get_metadata("klass") or ""):
            element.set_rank(Gst.Rank.NONE)


def log(message):
    # The log may lie on a full storage, which must not end a recording.
    with contextlib.suppress(OSError):
        print(f"Tabula Vision: {message}", file=sys.stderr, flush=True)


def installed(element):
    return Gst.ElementFactory.find(element) is not None


def quoted(path):
    """A path as a value in a pipeline description."""
    return '"' + str(path).replace("\\", "\\\\").replace('"', '\\"') + '"'


def reason(error):
    return error.message if isinstance(error, GLib.Error) else str(error)


def why(bus):
    message = bus.pop_filtered(Gst.MessageType.ERROR)
    if not message:
        return None
    error, detail = message.parse_error()
    log(f"{error.message}: {detail}")
    return error.message


def finish(pipeline):
    """Lets a pipeline complete its file, and ends it. Returns what went wrong, if anything did."""
    message = pipeline.get_bus().timed_pop_filtered(
        FINISH_TIMEOUT, Gst.MessageType.EOS | Gst.MessageType.ERROR)
    pipeline.set_state(Gst.State.NULL)
    if not message:
        return "It took too long."
    return message.parse_error()[0].message if message.type == Gst.MessageType.ERROR else None


def size_of(shape):
    return shape.get_int("width")[1], shape.get_int("height")[1]


def orientation(pad):
    """How often the picture must be turned right. A phone notes this instead of turning it."""
    place = 0
    while event := pad.get_sticky_event(Gst.EventType.TAG, place):
        found, value = event.parse_tag().get_string("image-orientation")
        if found:
            return TURNS.get(value, 0)
        place += 1
    return 0


def describe(path, picture=None, size=768):
    """A video's length, size and turn. Writes a still of it, the right way up, to `picture`.

    If only the still cannot be written, that is told as "error".
    """
    pipeline = Gst.parse_launch(
        f"filesrc location={quoted(path)} ! decodebin name=open "
        "open. ! videoconvert name=in ! videoflip video-direction=auto "
        f"! videoscale ! video/x-raw,width=[2,{size}],height=[2,{size}],pixel-aspect-ratio=1/1 "
        f"! videoconvert ! {FOR_JPEG} ! jpegenc quality=85 ! appsink name=out sync=false")
    bus = pipeline.get_bus()
    try:
        pipeline.set_state(Gst.State.PAUSED)
        result, _, _ = pipeline.get_state(OPEN_TIMEOUT)
        if result not in (Gst.StateChangeReturn.SUCCESS, Gst.StateChangeReturn.NO_PREROLL):
            raise ValueError(why(bus) or "This file has no video that can be shown.")
        pad = pipeline.get_by_name("in").get_static_pad("sink")
        width, height = size_of(pad.get_current_caps().get_structure(0))
        known, length = pipeline.query_duration(Gst.Format.TIME)
        found = {
            "seconds": length / SECOND if known else None,
            "width": width,
            "height": height,
            "turn": orientation(pad),
        }
        if picture:
            # The very first picture is often black.
            if known and length > SECOND and pipeline.seek_simple(
                    Gst.Format.TIME, Gst.SeekFlags.FLUSH | Gst.SeekFlags.KEY_UNIT,
                    min(length // 10, 3 * SECOND)):
                pipeline.get_state(OPEN_TIMEOUT)
            sample = pipeline.get_by_name("out").emit("try-pull-preroll", OPEN_TIMEOUT)
            if not sample:
                raise ValueError(why(bus) or "No picture could be read from this video.")
            buffer = sample.get_buffer()
            part = picture.with_suffix(".part")
            try:
                part.write_bytes(buffer.extract_dup(0, buffer.get_size()))
                part.replace(picture)
            except OSError as error:
                # On a full storage, videos can still be watched, and then deleted.
                part.unlink(missing_ok=True)
                found["error"] = str(error)
        return found
    finally:
        pipeline.set_state(Gst.State.NULL)


class Source:
    """A camera that can be opened."""

    # How many seconds to wait for the first picture before the camera counts as open. Most cameras need none.
    patience = 0

    def __init__(self, name, make, caps, front=False):
        self.name, self.make, self.caps, self.front = name, make, caps, front

    def close(self):
        """Gives back what make() took."""

    def ended(self):
        """Why the camera stopped by itself, if it tells."""
        return None


class PhoneSource(Source):
    """One of a phone's own cameras, which the phone's camera service switches on and off.

    The service runs as root and gives the pictures through a pipe: NV12, with a note of how far they must be
    turned. Closing the connection switches the camera off.
    """

    # The service first starts the part of the phone that knows the cameras.
    patience = 90

    def __init__(self, place, name, front, give_up):
        super().__init__(name, self.open, None, front)
        self.place, self.give_up = place, give_up
        self.connection = self.pipe = None

    def open(self):
        self.connection = ask_phone({"do": "open", "place": self.place})
        deadline = time.monotonic() + 300
        while True:
            if self.give_up():
                raise Superseded
            if not select.select([self.connection], [], [], 0.2)[0]:
                if time.monotonic() > deadline:
                    raise CameraError(f"{self.name} did not start.")
                continue
            data, files, _, _ = socket.recv_fds(self.connection, 65536, 1)
            answer = {}
            try:
                # Nothing at all: the service has gone.
                answer = json.loads(data) if data else {}
                event = answer.get("event")
                if event == "stream" and files:
                    width, height, turn = int(answer["width"]), int(answer["height"]), int(answer["turn"])
                    rate = int(answer.get("rate", 30))
                    self.pipe = files.pop()
                    break
            except (AttributeError, KeyError, TypeError, ValueError):
                answer, event = {}, None
            finally:
                for file in files:
                    os.close(file)
            if event != "wait":
                raise CameraError(str(answer.get("message") or f"{self.name} did not start."))
        # The frames use every value from 0 to 255 (BT.601). The tag turns the picture upright further on, as
        # that of any other camera would. The pipe is read as it is, open: a reader of files would open it,
        # close it and open it again when it starts, and a writer that writes in between has lost its reader.
        return Gst.parse_bin_from_description(
            f"fdsrc fd={self.pipe} blocksize={width * height * 3 // 2} "
            f"! rawvideoparse format=nv12 width={width} height={height} framerate={rate}/1 colorimetry=1:4:7:1 "
            f"! taginject tags=\"image-orientation=rotate-{turn}\"", True)

    def close(self):
        pipe, self.pipe = self.pipe, None
        connection, self.connection = self.connection, None
        if pipe is not None:
            os.close(pipe)
        if connection:
            connection.close()

    def ended(self):
        # The service says why a little after the pictures have ended: it first lets everything switch off.
        try:
            if select.select([self.connection], [], [], 4)[0]:
                return json.loads(self.connection.recv(65536)).get("message") or None
        except (AttributeError, OSError, TypeError, ValueError):
            pass
        return None


def ask_phone(request):
    connection = socket.socket(socket.AF_UNIX, socket.SOCK_SEQPACKET | socket.SOCK_CLOEXEC)
    try:
        connection.settimeout(5)
        connection.connect(os.environ.get("TABULA_CAMERA_SERVICE", PHONE_CAMERAS))
        connection.send(json.dumps(request).encode())
    except OSError:
        connection.close()
        raise
    return connection


def phone_cameras(give_up):
    """The phone's own cameras, where the phone has a camera service for them."""
    try:
        with ask_phone({"do": "cameras"}) as connection:
            listed = json.loads(connection.recv(65536))["cameras"]
        return [PhoneSource(place, str(camera.get("name") or f"Camera {place + 1}"), bool(camera.get("front")), give_up)
                for place, camera in enumerate(listed)]
    except (AttributeError, KeyError, OSError, TypeError, ValueError):
        return []


def test_sources():
    """Pretended cameras for a machine without one, as pipeline descriptions separated by |."""
    sources = []
    for place, text in enumerate(os.environ.get("TABULA_CAMERA_SOURCE", "").split("|")):
        if text.strip():
            sources.append(Source(
                f"Test camera {place + 1}",
                lambda text=text: Gst.parse_bin_from_description(f"{text} ! identity", True), None, place == 1))
    return sources


def best_caps(caps):
    """The sharpest picture that still moves, from what a camera offers."""
    best = None
    for place in range(caps.get_size()):
        shape = caps.get_structure(place).copy()
        kind = shape.get_name()
        if kind not in ("video/x-raw", "image/jpeg"):
            continue
        # Where a camera offers a whole range, fixate() alone would take the smallest.
        shape.fixate_field_nearest_int("width", 1920)
        shape.fixate_field_nearest_int("height", 1080)
        shape.fixate_field_nearest_fraction("framerate", 30, 1)
        offer = Gst.Caps.new_empty()
        offer.append_structure(shape)
        offer = offer.fixate()
        shape = offer.get_structure(0)
        has_width, width = shape.get_int("width")
        has_height, height = shape.get_int("height")
        if not has_width or not has_height or width * height > MAX_PIXELS:
            continue
        has_rate, above, below = shape.get_fraction("framerate")
        smooth = not has_rate or above == 0 or above / max(below, 1) >= MIN_RATE
        score = (smooth, width * height, kind == "video/x-raw")
        if best is None or score > best[0]:
            best = (score, offer)
    return best[1] if best else None


def cameras(give_up=lambda: False):
    """The cameras that can be opened. give_up() says whether the user still waits for the one that is opening."""
    found = test_sources() or phone_cameras(give_up)
    if found:
        return found
    monitor = Gst.DeviceMonitor.new()
    monitor.add_filter("Video/Source", None)
    if not monitor.start():
        return []
    try:
        devices = monitor.get_devices()
    finally:
        monitor.stop()
    by_provider = {}
    for device in devices:
        element = device.create_element(None)
        factory = element.get_factory().get_name() if element else ""
        by_provider.setdefault(factory, []).append(device)
    # A phone's V4L2 nodes are parts of a camera; where libcamera knows it, only that works.
    # The desktop's PipeWire repeats the same cameras.
    chosen = by_provider.get("libcamerasrc") or by_provider.get("v4l2src") or []
    sources = []
    for device in chosen:
        properties = device.get_properties()
        place = properties.get_string("api.libcamera.location") if properties else None
        caps = device.get_caps()
        sources.append(Source(
            device.get_display_name(), lambda device=device: device.create_element(None),
            best_caps(caps) if caps else None, place in ("front", "CameraLocationFront")))
    return sources


def media_folder(kind, name):
    folder = GLib.get_user_special_dir(kind)
    if not folder or Path(folder) == Path.home():
        folder = Path.home() / name
    return Path(folder) / "Camera"


def new_file(folder, prefix, extension):
    """A name that no file has, taken from the time."""
    folder.mkdir(parents=True, exist_ok=True)
    stem = time.strftime(f"{prefix}_%Y%m%d_%H%M%S")
    for number in range(1000):
        path = folder / f"{stem}{f'_{number}' if number else ''}.{extension}"
        if not path.exists():
            return path
    raise CameraError(f"There is no free file name in {folder}.")


class Recorder:
    """Writes what the camera sees, and what the microphone hears, to a file."""

    def __init__(self, sample):
        caps = sample.get_caps()
        width, height = size_of(caps.get_structure(0))
        for element, encoder, extension in ENCODERS:
            if installed(element):
                break
        else:
            raise CameraError("No video encoder is installed.")
        rate = max(2_000_000, width * height * 5)
        encoder = encoder.format(rate=rate, kilorate=rate // 1000)
        self.path = new_file(media_folder(GLib.UserDirectory.DIRECTORY_VIDEOS, "Videos"), "VID", extension)
        # The name ends in .part until the file is complete.
        self.part = self.path.with_name(f".{self.path.name}.part")
        if extension == "mp4":
            video = f"{encoder} ! h264parse"
            # What was recorded survives a crash, and the finished file is an ordinary one.
            mux = "mp4mux name=mux fragment-duration=1000 fragment-mode=first-moov-then-finalise"
            sound = "avenc_aac" if installed("avenc_aac") else None
        else:
            video, mux = encoder, "webmmux name=mux"
            sound = "opusenc" if installed("opusenc") else None
        text = (
            "appsrc name=pictures is-live=true do-timestamp=true format=time max-buffers=8 leaky-type=downstream "
            # A picture's sides must be even for these encoders.
            "! queue ! videoconvert ! videoscale "
            f"! video/x-raw,format=I420,width={width // 2 * 2},height={height // 2 * 2} ! {video} ! queue ! mux. "
            f"{mux} ! filesink location={quoted(self.part)}")
        microphone = os.environ.get("TABULA_MICROPHONE_SOURCE", "pulsesrc")
        self.sound = bool(sound) and self.microphone_works(microphone)
        if self.sound:
            text += (f" {microphone} name=microphone ! queue ! audioconvert "
                     f"! audioresample ! audio/x-raw,rate=48000 ! {sound} ! queue ! mux.")
        self.pipeline = Gst.parse_launch(text)
        # A microphone's own clock starts late and runs a little differently. The pictures would follow it.
        self.pipeline.use_clock(Gst.SystemClock.obtain())
        self.pictures = self.pipeline.get_by_name("pictures")
        self.pictures.set_caps(caps)
        if self.pipeline.set_state(Gst.State.PLAYING) == Gst.StateChangeReturn.FAILURE:
            problem = self.failure()
            self.discard()
            raise CameraError(f"The recording did not start. {problem or ''}".strip())

    @staticmethod
    def microphone_works(microphone):
        """Without this check, a missing microphone would stop the whole recording."""
        try:
            pipeline = Gst.parse_launch(f"{microphone} name=microphone ! appsink name=heard max-buffers=1 drop=true")
        except GLib.Error as error:
            log(error.message)
            return False
        try:
            if (pipeline.set_state(Gst.State.PLAYING) == Gst.StateChangeReturn.FAILURE
                    or not pipeline.get_by_name("heard").emit("try-pull-sample", 2 * SECOND)):
                return False
            source = pipeline.get_by_name("microphone")
            # Without a microphone, PulseAudio offers what the speaker plays.
            device = source.get_property("current-device") if source.find_property("current-device") else ""
            return not (device or "").endswith(".monitor")
        finally:
            pipeline.set_state(Gst.State.NULL)

    def push(self, sample):
        # Only the pictures are shared; their times belong to the camera.
        buffer = sample.get_buffer().copy()
        buffer.pts = buffer.dts = buffer.duration = Gst.CLOCK_TIME_NONE
        self.pictures.emit("push-buffer", buffer)

    def failure(self):
        return why(self.pipeline.get_bus())

    def discard(self):
        self.pipeline.set_state(Gst.State.NULL)
        self.part.unlink(missing_ok=True)

    def finish(self):
        """Completes the file. What there is of it is kept even if that fails."""
        self.pipeline.send_event(Gst.Event.new_eos())
        self.pictures.emit("end-of-stream")
        problem = finish(self.pipeline)
        if not self.part.exists() or not self.part.stat().st_size:
            self.part.unlink(missing_ok=True)
            raise CameraError("The recording is empty, so it was not kept.")
        self.part.rename(self.path)
        if problem:
            raise CameraError(f"The recording may be incomplete: {self.path.name}")
        return self.path


def write_photo(sample):
    path = new_file(media_folder(GLib.UserDirectory.DIRECTORY_PICTURES, "Pictures"), "IMG", "jpg")
    part = path.with_name(f".{path.name}.part")
    exif = "! jifmux name=tags" if installed("jifmux") else ""
    pipeline = Gst.parse_launch(
        f"appsrc name=in format=time ! videoconvert ! {FOR_JPEG} ! jpegenc quality=92 {exif} "
        f"! filesink location={quoted(part)}")
    try:
        if exif:
            tags = Gst.TagList.new_empty()
            tags.add_value(Gst.TagMergeMode.REPLACE, "datetime", Gst.DateTime.new_now_local_time())
            tags.add_value(Gst.TagMergeMode.REPLACE, "application-name", "Tabula Vision")
            pipeline.get_by_name("tags").merge_tags(tags, Gst.TagMergeMode.REPLACE)
        source = pipeline.get_by_name("in")
        source.set_caps(sample.get_caps())
        pipeline.set_state(Gst.State.PLAYING)
        buffer = sample.get_buffer().copy()
        buffer.pts = 0
        source.emit("push-buffer", buffer)
        source.emit("end-of-stream")
        problem = finish(pipeline)
        if problem:
            raise CameraError(f"The photo was not saved. {problem}")
        part.rename(path)
        return path
    finally:
        pipeline.set_state(Gst.State.NULL)
        part.unlink(missing_ok=True)


class Camera:
    """One open camera: its preview goes to the shell, its full pictures to files."""

    def __init__(self, source, service):
        self.source, self.service = source, service
        self.lock = threading.Lock()
        self.latest = None
        self.recorder = None
        self.closed = threading.Event()
        # It ended by itself, and the user has been told.
        self.stopped = False
        self.pipeline = Gst.Pipeline.new(None)
        try:
            self.start()
        except BaseException:
            self.pipeline.set_state(Gst.State.NULL)
            source.close()
            raise
        self.threads = [threading.Thread(target=work, daemon=True) for work in (self.follow_full, self.follow_preview)]
        for thread in self.threads:
            thread.start()

    def start(self):
        source = self.source
        camera = source.make()
        if camera is None:
            raise CameraError(f"{source.name} cannot be opened.")
        offer = source.caps
        jpeg = offer is not None and offer.get_structure(0).get_name() == "image/jpeg"
        rest = Gst.parse_bin_from_description(
            (f"capsfilter caps=\"{offer.to_string()}\" ! " if offer else "")
            + ("jpegdec ! " if jpeg else "")
            + "videoconvert ! videoflip video-direction=auto ! tee name=split "
            "split. ! queue leaky=downstream max-size-buffers=2 ! appsink name=full max-buffers=1 drop=true sync=false "
            "split. ! queue leaky=downstream max-size-buffers=1 ! videoscale ! videoconvert "
            f"! video/x-raw,format=BGRx,width=[2,{PREVIEW_SIZE}],height=[2,{PREVIEW_SIZE}],pixel-aspect-ratio=1/1 "
            "! appsink name=preview max-buffers=1 drop=true sync=false", True)
        self.pipeline.add(camera)
        self.pipeline.add(rest)
        if not camera.link(rest):
            raise CameraError(f"{source.name} gives no picture that can be used.")
        self.full, self.preview = rest.get_by_name("full"), rest.get_by_name("preview")
        if self.pipeline.set_state(Gst.State.PLAYING) == Gst.StateChangeReturn.FAILURE:
            problem = why(self.pipeline.get_bus())
            raise CameraError(f"{source.name} did not start. {problem or ''}".strip())

    def follow_full(self):
        while not self.closed.is_set():
            sample = self.full.emit("try-pull-sample", SECOND // 4)
            if sample:
                with self.lock:
                    self.latest = sample
                    if self.recorder:
                        self.recorder.push(sample)
            problem = self.ending()
            if problem is not None and not self.closed.is_set():
                self.stopped = True
                self.service.emit({"event": "camera_failed", "message": f"The camera stopped. {problem}".strip()})
                return
            recorder = self.recorder
            problem = recorder.failure() if recorder else None
            if problem:
                self.service.requests.put({"do": "stop_recording", "problem": problem})

    def ending(self):
        """Why the camera has stopped by itself, as far as it tells. None while it runs."""
        # One look for both kinds: a look for one of them throws the other away.
        message = self.pipeline.get_bus().pop_filtered(Gst.MessageType.ERROR | Gst.MessageType.EOS)
        if not message:
            return None
        if message.type == Gst.MessageType.ERROR:
            error, detail = message.parse_error()
            log(f"{error.message}: {detail}")
            return error.message
        # A camera whose pictures come through a pipe ends without an error when its other side has gone.
        return self.source.ended() or ""

    def follow_preview(self):
        while not self.closed.is_set():
            sample = self.preview.emit("try-pull-sample", SECOND // 4)
            if not sample:
                continue
            width, height = size_of(sample.get_caps().get_structure(0))
            buffer = sample.get_buffer()
            self.service.emit({"event": "frame", "width": width, "height": height},
                              buffer.extract_dup(0, buffer.get_size()))

    def shows_a_picture(self, seconds, give_up):
        """Waits for the first picture. False if the camera stopped, or the user went on, before it came."""
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            with self.lock:
                if self.latest:
                    return True
            if self.stopped or give_up():
                return False
            time.sleep(0.05)
        self.stopped = True
        self.service.emit({"event": "camera_failed", "message": f"{self.source.name} showed no picture."})
        return False

    def picture(self):
        deadline = time.monotonic() + 3
        while time.monotonic() < deadline:
            with self.lock:
                if self.latest:
                    return self.latest
            time.sleep(0.02)
        raise CameraError("The camera has not shown a picture yet.")

    def record(self):
        if self.recorder:
            return
        recorder = Recorder(self.picture())
        with self.lock:
            self.recorder = recorder
        self.service.emit({"event": "recording", "sound": recorder.sound})

    def stop_recording(self, problem=None):
        with self.lock:
            recorder, self.recorder = self.recorder, None
        if not recorder:
            return
        try:
            path = recorder.finish()
        except CameraError as error:
            self.service.emit({"event": "recorded", "path": None, "message": problem or str(error)})
        else:
            self.service.emit({"event": "recorded", "path": str(path), "message": problem})

    def close(self):
        self.closed.set()
        # Completing a recording takes a while, and by then somebody may want the camera again.
        self.pipeline.set_state(Gst.State.NULL)
        for thread in self.threads:
            thread.join(2)
        self.source.close()
        self.stop_recording()


class Service:
    def __init__(self):
        self.output = sys.stdout.buffer
        self.writing = threading.Lock()
        self.requests = queue.Queue()
        self.videos = queue.Queue()
        self.camera = None

    def emit(self, event, data=None):
        if data is not None:
            event["bytes"] = len(data)
        try:
            with self.writing:
                self.output.write(json.dumps(event).encode() + b"\n")
                if data is not None:
                    self.output.write(data)
                self.output.flush()
        except BrokenPipeError:
            # The shell has gone. The end of standard input stops the service.
            pass

    def look_into_videos(self):
        while request := self.videos.get():
            answer = {"event": "described", "path": request["path"]}
            try:
                picture = request.get("picture")
                answer |= describe(request["path"], Path(picture) if picture else None)
            except (GLib.Error, OSError, ValueError, AttributeError) as error:
                answer["error"] = reason(error)
            self.emit(answer)

    def close_camera(self):
        camera, self.camera = self.camera, None
        if camera:
            camera.close()

    def superseded(self):
        """Whether the user has meanwhile closed the camera, asked for another one, or left Vision."""
        with self.requests.mutex:
            return any(request is None
                       or (isinstance(request, dict) and request.get("do") in ("open_camera", "close_camera"))
                       for request in self.requests.queue)

    def open_camera(self, place):
        self.close_camera()
        found = cameras(self.superseded)
        if not found:
            raise CameraError("No camera was found.")
        place = place % len(found)
        source = found[place]
        try:
            self.camera = Camera(source, self)
        except Superseded:
            return
        # A camera that takes its time is open when it shows its first picture. Until then Vision says that
        # it is being opened.
        if source.patience and not self.camera.shows_a_picture(source.patience, self.superseded):
            self.close_camera()
            return
        self.emit({"event": "camera", "place": place, "count": len(found), "front": source.front})

    def handle(self, request):
        action = request["do"]
        if action == "describe":
            self.videos.put(request)
        elif action == "open_camera":
            self.open_camera(int(request.get("place", 0)))
        elif action == "close_camera":
            self.close_camera()
        elif action == "stop_recording":
            if self.camera:
                self.camera.stop_recording(request.get("problem"))
        elif action in ("shoot", "record"):
            if not self.camera:
                raise CameraError("The camera is not open.")
            if action == "record":
                self.camera.record()
            else:
                self.emit({"event": "shot", "path": str(write_photo(self.camera.picture()))})
        else:
            raise ValueError(f"Unknown request: {action}")

    def read_requests(self):
        for line in sys.stdin:
            try:
                self.requests.put(json.loads(line))
            except ValueError as error:
                log(f"bad request: {error}")
        self.requests.put(None)

    def run(self):
        for work in (self.read_requests, self.look_into_videos):
            threading.Thread(target=work, daemon=True).start()
        while (request := self.requests.get()) is not None:
            try:
                self.handle(request)
            except (CameraError, GLib.Error, OSError) as error:
                kind = "problem" if self.camera else "camera_failed"
                self.emit({"event": kind, "message": reason(error), "for": request["do"]})
            except (KeyError, TypeError, ValueError) as error:
                log(f"cannot handle {request}: {error}")
        # Vision was closed. A recording is completed first.
        self.close_camera()


if __name__ == "__main__":
    start_gstreamer()
    Service().run()
