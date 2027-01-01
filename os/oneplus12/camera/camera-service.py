#!/usr/bin/env python3
"""Tabula's camera service for the OnePlus 12. The session starts it as root, and it runs while the phone is on.

Only Android's driver and Android's camera service know this phone's cameras. This service brings them up
when Vision asks for a camera (scripts/vision-service.py, which runs as the phone's user): the first time after
a start of the phone it loads the camera drivers, and then it runs Android's camera service in a sealed corner
beside our own camera program, whose frames go to Vision through a pipe. The steps themselves are in
camera-steps.sh. Until somebody asks, nothing is loaded and nothing runs but this.

Android's camera service needs some seconds to start. So the corner stays for five minutes when a camera is
closed: the other camera, or the same one again, then shows its picture in less than half a second. Vision can
also have it started ahead, for a camera that the user may want next. No camera is on meanwhile, a corner that
waits uses no processor time worth mentioning, and a call ends it.

A client connects to the socket in /run/tabula-camera and sends one request, a JSON object in one packet:

    {"do": "cameras"}             The answer is {"cameras": [{"name": ..., "front": ...}, ...]}.
    {"do": "open", "place": 0}    The answers are any number of {"event": "wait", "message": ...}, and then
                                  {"event": "stream", "width": ..., "height": ..., "rate": ..., "turn": ...},
                                  which comes with the reading end of the pipe, or
                                  {"event": "failed", "message": ...}.
    {"do": "prepare"}             Has no answer. The corner starts, if the drivers are loaded already: loading
                                  them is the one step that could restart the phone, and only somebody who asks
                                  for a camera gets there.

The frames are NV12, tightly packed, and "turn" says how far the picture must be turned right to stand
upright. The camera stays on until the client closes the connection. If it stops by itself,
{"event": "ended", "message": ...} says so. One camera is on at a time.
"""
import contextlib
import fcntl
import json
import os
from pathlib import Path
import pwd
import select
import signal
import socket
import stat
import struct
import subprocess
import sys
import threading
import time

LIBRARY = Path(os.environ.get("TABULA_CAMERA_LIBRARY", "/usr/local/lib/tabula-camera"))
RUN = Path(os.environ.get("TABULA_CAMERA_RUN", "/run/tabula-camera"))
# What the corner has as its /data. The pipe for the frames is made there, in these folders under this name.
DATA = Path(os.environ.get("TABULA_CAMERA_DATA", "/run/tabula-android/data"))
PIPE_FOLDERS, PIPE = ("local", "tmp"), "feed.nv12"
STEPS = LIBRARY / "bin/camera-steps"
USER = "mobile"

# The cameras that have been tried on this phone, by the names that Android's camera service gives them. Vision
# opens the first one first. The phone has four more, which nobody has opened yet: a wide and a tele camera,
# and two that combine several sensors.
CAMERAS = (
    {"name": "Back camera", "id": "device@1.1/vendor_qti/2", "turn": 90, "front": False},
    {"name": "Front camera", "id": "device@1.1/vendor_qti/1", "turn": 270, "front": True},
)
WIDTH, HEIGHT, RATE = 1280, 720, 30
# What camera-steps ends with, said for the user. Vision adds that a tap tries again.
PROBLEMS = {
    3: "The camera's driver reported a fault, so the camera stays off until the phone restarts.",
    4: "The phone restarted while the camera was starting last time, so it was left off now.",
    5: "The camera needs the phone's Android as it was when the camera was tried, and it has changed.",
    6: "The camera is still checking its stabilizers, which can take a minute. Do not restart the phone or "
       "switch it off meanwhile.",
    7: "The phone is still starting. The camera can be used in a minute.",
}
NOT_STARTED = "The camera did not start."
# A driver that fails could restart the phone, and what a camera does to a call has not been tried: so no
# camera is switched on during a call, and one that is on is switched off when a call begins.
IN_A_CALL = "The camera cannot be used during a call."
A_CALL_BEGAN = "A call began, and the camera cannot be used during a call."
# Seconds: for a corner that is still starting to open the pipe, and for one that waits for a request; for a
# camera that was just closed to switch off; for the corner to close a camera whose reader has left, and to end
# once it is asked to (it needs about three); from one look for a call to the next while the corner runs; and
# how long the corner stays without a camera.
STARTS_WITHIN, AGAIN_WITHIN, FREE_WITHIN, ENDS_WITHIN, CALL_LOOK, STAYS = 40, 10, 45, 20, 2, 300
F_SETPIPE_SZ = 1031


def log(text):
    # The log may lie on a full storage, which must not keep a camera from being switched off.
    with contextlib.suppress(OSError):
        print(f"[{time.strftime('%H:%M:%S')}] camera: {text}", flush=True)


def tell(connection, message, files=()):
    """One packet for the client. Whether the client is still there shows later."""
    with contextlib.suppress(OSError):
        socket.send_fds(connection, [json.dumps(message).encode()], list(files))


def gone(connection, seconds=0):
    """Whether the client has left: it closed its end, or said something more, which is not expected."""
    try:
        return bool(select.select([connection], [], [], seconds)[0])
    except (OSError, ValueError):
        return True


def step(*words):
    """One step of camera-steps, to its end. What it says goes to this service's log."""
    try:
        return subprocess.run([str(STEPS), *words], stdin=subprocess.DEVNULL).returncode
    except OSError as error:
        log(f"{STEPS}: {error}")
        return 1


def in_call():
    """Whether a call is under way, as ModemManager knows. Only the state of each call is read here."""
    def answer(*words):
        return subprocess.run(["mmcli", *words, "-K"], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                              stderr=subprocess.DEVNULL, text=True, timeout=5).stdout.splitlines()

    try:
        for line in answer("-m", "any", "--voice-list-calls"):
            call = line.partition(":")[2].strip()
            if "/Call/" not in call:
                continue
            states = [line.partition(":")[2].strip() for line in answer("-o", call)
                      if line.startswith("call.properties.state ")]
            # A call that has ended stays in the list until somebody takes it out.
            if states and states != ["terminated"]:
                return True
    except (OSError, subprocess.SubprocessError):
        # Without ModemManager there is no call to disturb.
        pass
    return False


def pipe_folder():
    """The folder under the corner's /data that holds the pipe, opened, and made first where it is missing.

    The corner's programs are root in their /data and may have left anything there. A link of theirs would
    lead this service, which is root outside the corner, to any file of Tabula. So no path is followed here:
    each folder is opened from the one above it, and only if it is a folder itself. Everything about the pipe
    is then done in the folder that was opened, wherever its name may lead meanwhile.
    """
    DATA.mkdir(parents=True, exist_ok=True)
    folder = os.open(DATA, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC)
    try:
        for name in PIPE_FOLDERS:
            with contextlib.suppress(FileExistsError):
                os.mkdir(name, 0o755, dir_fd=folder)
            below = os.open(name, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC, dir_fd=folder)
            os.close(folder)
            folder = below
    except OSError:
        os.close(folder)
        raise
    return folder


def reading_end(folder, give_up, seconds):
    """Opens the pipe for reading, which waits until the corner opens it for writing. None if that does not happen."""
    found = {}

    def work():
        try:
            pipe = os.open(PIPE, os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC, dir_fd=folder)
            if stat.S_ISFIFO(os.fstat(pipe).st_mode):
                found["pipe"] = pipe
            else:
                os.close(pipe)
                found["error"] = "not a pipe"
        except OSError as error:
            found["error"] = error

    aside = threading.Thread(target=work, daemon=True)
    aside.start()
    deadline = time.monotonic() + seconds
    while aside.is_alive() and time.monotonic() < deadline and not give_up():
        aside.join(0.1)
    if aside.is_alive():
        # A writer of our own, for a moment, lets the waiting open return.
        with contextlib.suppress(OSError):
            os.close(os.open(PIPE, os.O_WRONLY | os.O_NONBLOCK | os.O_NOFOLLOW, dir_fd=folder))
        aside.join(5)
        if "pipe" in found:
            os.close(found["pipe"])
        return None
    if "error" in found:
        log(f"the pipe for the frames: {found['error']}")
    return found.get("pipe")


class Ended(Exception):
    """The corner has ended."""


class Corner:
    """The corner while it runs: Android's camera service, and beside it our camera program, which takes one
    request for a camera after the other and says when it has closed each (camera-steps corner)."""

    def __init__(self):
        # In a session of its own, so that all of it can be ended if it does not end by itself.
        self.steps = subprocess.Popen([str(STEPS), "corner"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                      bufsize=0, start_new_session=True)
        self.heard = b""
        # Our program has said that Android's camera service is there.
        self.ready = False
        # When its last camera was closed, or when it was started.
        self.unused_since = time.monotonic()

    def ask(self, *words):
        """One request for our program. Whether it got there shows in the pipe that it then opens, or not."""
        with contextlib.suppress(OSError, ValueError):
            self.steps.stdin.write((" ".join(words) + "\n").encode())

    def ended(self):
        return self.steps.poll() is not None

    def closed(self, seconds=0):
        """What our program ended a camera with, once it says that it has closed one. None if it says nothing
        of the kind within so many seconds."""
        deadline = time.monotonic() + seconds
        while True:
            while b"\n" not in self.heard:
                try:
                    if not select.select([self.steps.stdout], [], [], max(0, deadline - time.monotonic()))[0]:
                        return None
                    more = os.read(self.steps.stdout.fileno(), 4096)
                except (OSError, ValueError):
                    more = b""
                if not more:
                    # Nothing in the corner is left to say anything.
                    raise Ended
                self.heard += more
            line, _, self.heard = self.heard.partition(b"\n")
            words = line.split()
            self.ready |= words == [b"ready"]
            if len(words) == 2 and words[0] == b"off" and words[1].isdigit():
                return int(words[1])

    def waits(self):
        """Whether it waits for a request, and is not still starting."""
        with contextlib.suppress(Ended):
            self.closed()
        return self.ready and not self.ended()

    def end(self, at_once=False):
        """Lets the corner end, which it does by itself when its input has ended, and makes it if it does not.
        At once: our program is asked to close its camera now. Returns what the step ended with."""
        with contextlib.suppress(OSError, ValueError):
            self.steps.stdin.close()
        try:
            if at_once:
                # camera-steps then asks our program to close the camera.
                self.steps.terminate()
            for way in ("asked to end", "ended by force"):
                try:
                    return self.steps.wait(ENDS_WITHIN)
                except subprocess.TimeoutExpired:
                    log(f"the corner has not ended after {ENDS_WITHIN} seconds: {way}")
                    if way == "asked to end":
                        # camera-steps ends the corner then, and still says what happened.
                        self.steps.terminate()
                    else:
                        with contextlib.suppress(ProcessLookupError):
                            os.killpg(self.steps.pid, signal.SIGKILL)
            return self.steps.wait()
        finally:
            self.steps.stdout.close()


class Cameras:
    def __init__(self):
        self.one_at_a_time = threading.Lock()
        # The drivers are loaded and Android's files are checked, for this start of the phone.
        self.ready = False
        # Why no camera can be used until the phone restarts.
        self.broken = None
        # The corner, while one runs. Only who holds the lock starts or ends it.
        self.corner = None
        # Set when the service ends.
        self.leaving = threading.Event()
        try:
            self.users = {0, os.getuid(), pwd.getpwnam(USER).pw_uid}
        except KeyError:
            self.users = {0, os.getuid()}

    def serve(self, connection):
        with connection:
            try:
                _, user, _ = struct.unpack("3i", connection.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))
                if user not in self.users:
                    return
                connection.settimeout(5)
                request = json.loads(connection.recv(4096))
                connection.settimeout(None)
                action = request["do"]
                if action == "cameras":
                    tell(connection, {"cameras": [{"name": camera["name"], "front": camera["front"]}
                                                  for camera in CAMERAS]})
                elif action == "open":
                    place = request.get("place", 0)
                    if not isinstance(place, int) or isinstance(place, bool) or not 0 <= place < len(CAMERAS):
                        tell(connection, {"event": "failed", "message": "There is no such camera."})
                    else:
                        self.open(connection, CAMERAS[place])
                elif action == "prepare":
                    self.prepare()
            except (OSError, ValueError, KeyError, TypeError) as error:
                log(f"a request was not understood: {error!r}")

    def prepare(self):
        """Starts the corner for a camera that may be asked for soon, or lets the one that runs stay longer."""
        # Who holds the lock has a corner.
        if not self.one_at_a_time.acquire(timeout=0):
            return
        try:
            if self.corner:
                self.corner.unused_since = time.monotonic()
            elif self.ready and not self.broken and not in_call():
                self.start_corner()
        finally:
            self.one_at_a_time.release()

    def open(self, connection, camera):
        # A camera that was just closed needs a moment to switch off.
        if not self.one_at_a_time.acquire(timeout=0):
            tell(connection, {"event": "wait", "message": "The camera is being switched off first."})
            if not self.one_at_a_time.acquire(timeout=FREE_WITHIN):
                tell(connection, {"event": "failed", "message": "The camera is in use."})
                return
        try:
            problem = None if gone(connection) else self.run(connection, camera)
            if problem:
                log(f"{camera['name']}: {problem}")
                tell(connection, {"event": "failed", "message": problem})
        finally:
            self.one_at_a_time.release()

    def run(self, connection, camera):
        """Keeps one camera on until the client leaves. Returns what to tell the client if it did not start."""
        if self.broken:
            return self.broken
        if in_call():
            return IN_A_CALL
        if not self.ready:
            log("first use since the phone started")
            tell(connection, {"event": "wait", "message": "The cameras are being started."})
            for name in ("check", "drivers"):
                result = step(name)
                if result:
                    # Android stays attached only while the corner runs.
                    step("release")
                    if result == 3:
                        self.broken = PROBLEMS[3]
                    return PROBLEMS.get(result, NOT_STARTED)
            self.ready = True
            if gone(connection):
                step("release")
                return None
        try:
            try:
                folder = pipe_folder()
            except OSError as error:
                log(f"the folder for the pipe: {error}")
                return NOT_STARTED
            try:
                return self.stream(connection, camera, folder)
            finally:
                with contextlib.suppress(OSError):
                    os.unlink(PIPE, dir_fd=folder)
                os.close(folder)
        finally:
            # Android stays attached only while the corner runs.
            if self.corner is None:
                step("release")

    def stream(self, connection, camera, folder):
        """One camera, on until the client leaves, with its frames in a new pipe in this folder."""
        try:
            with contextlib.suppress(FileNotFoundError):
                os.unlink(PIPE, dir_fd=folder)
            os.mkfifo(PIPE, 0o600, dir_fd=folder)
        except OSError as error:
            log(f"the pipe for the frames: {error}")
            return NOT_STARTED
        while True:
            corner = self.corner
            stayed = corner is not None
            if stayed:
                # Between two cameras: the devices once more, and whether the kernel has reported a fault. A
                # corner that is still starting has only just looked itself.
                result = step("look") if corner.waits() else 0
                if result or corner.ended():
                    if self.end_corner("it had ended" if not result else "it cannot be used again") == 3 or result == 3:
                        self.broken = PROBLEMS[3]
                        return self.broken
                    continue
            else:
                corner = self.start_corner()
                if corner is None:
                    return NOT_STARTED
            corner.ask("stream", camera["id"], f"{WIDTH}x{HEIGHT}", "/".join(("/data", *PIPE_FOLDERS, PIPE)))
            reading = reading_end(folder, lambda: corner.ended() or gone(connection),
                                  AGAIN_WITHIN if corner.ready else STARTS_WITHIN)
            if reading is not None:
                break
            if gone(connection):
                # Nobody will read the frames. Our program finds no pipe, says so, and waits for the next request.
                with contextlib.suppress(OSError):
                    os.unlink(PIPE, dir_fd=folder)
                self.let_close(corner, camera, "nobody waited for it")
                return None
            # Asked to end at once: it waits for a reader of its frames, and none will come now.
            result = self.end_corner("it did not open the pipe", at_once=True)
            if result == 3:
                return self.broken
            if not stayed:
                return PROBLEMS.get(result, NOT_STARTED)
            # A corner that stayed and has stopped answering: once more with a new one.
        with contextlib.suppress(OSError):
            fcntl.fcntl(reading, F_SETPIPE_SZ, 1 << 20)   # fewer and larger reads
        tell(connection, {"event": "stream", "width": WIDTH, "height": HEIGHT, "rate": RATE,
                          "turn": camera["turn"]}, [reading])
        os.close(reading)
        log(f"{camera['name']}: on")
        look = time.monotonic() + CALL_LOOK
        try:
            while not gone(connection, 0.25):
                result = corner.closed()
                if result is not None:
                    # It stopped by itself. The client sees that its pipe has ended and may ask why.
                    log(f"{camera['name']}: off ({result}), by itself")
                    # After a problem, a look whether the kernel reported a fault: that keeps the cameras off.
                    if result and step("look") == 3:
                        self.broken = PROBLEMS[3]
                    tell(connection, {"event": "ended", "message": self.broken or ""})
                    if result:
                        # The next camera gets a corner that has not seen the problem.
                        self.end_corner("a camera stopped by itself")
                    corner.unused_since = time.monotonic()
                    return None
                if time.monotonic() < look:
                    continue
                if in_call():
                    log(f"{camera['name']}: a call began")
                    tell(connection, {"event": "ended", "message": A_CALL_BEGAN})
                    self.end_corner("a call began", at_once=True)
                    return None
                look = time.monotonic() + CALL_LOOK
        except Ended:
            # The client sees that its pipe has ended and may ask why.
            result = self.end_corner("it ended by itself while a camera was on")
            if not gone(connection):
                tell(connection, {"event": "ended", "message": PROBLEMS.get(result, "")})
            return None
        self.let_close(corner, camera, "its reader has left")
        return None

    def start_corner(self):
        """A new corner, or None. Who calls this holds the lock."""
        try:
            corner = self.corner = Corner()
        except OSError as error:
            log(f"{STEPS}: {error}")
            return None
        log("the corner: started")
        threading.Thread(target=self.watch, args=(corner,), daemon=True).start()
        return corner

    def let_close(self, corner, camera, why):
        """Waits until our program has closed the camera whose reader has left, which it does by itself. The
        corner stays for the next camera, unless it does not get there."""
        try:
            result = corner.closed(ENDS_WITHIN)
        except Ended:
            self.end_corner("it ended by itself")
            return
        log(f"{camera['name']}: off ({result}), {why}")
        if result is None:
            self.end_corner(f"it has not closed the camera after {ENDS_WITHIN} seconds", at_once=True)
        corner.unused_since = time.monotonic()

    def end_corner(self, why, at_once=False):
        """Ends the corner. Returns what its step ended with, and after a fault of the kernel the cameras
        stay off. Who calls this holds the lock, and detaches Android when no new corner follows."""
        corner, self.corner = self.corner, None
        if corner is None:
            return None
        result = corner.end(at_once)
        log(f"the corner: ended ({result}), because {why}")
        if result == 3:
            self.broken = PROBLEMS[3]
        return result

    def watch(self, corner):
        """Beside a corner as long as it is the one: ends it when no camera has been asked for in a while,
        when a call begins, and when it has ended by itself."""
        while self.corner is corner and not self.leaving.wait(min(CALL_LOOK, STAYS)):
            # While a camera is on, or is just being opened or closed, the one who does that looks.
            if not self.one_at_a_time.acquire(timeout=0):
                continue
            try:
                if self.corner is not corner or self.leaving.is_set():
                    return
                if corner.ended():
                    why = "it ended by itself"
                elif time.monotonic() - corner.unused_since >= STAYS:
                    why = "no camera was asked for"
                elif in_call():
                    why = "a call began"
                else:
                    continue
                self.end_corner(why, at_once=why == "a call began")
                # Android stays attached only while the corner runs.
                step("release")
            finally:
                self.one_at_a_time.release()

    def stop(self):
        self.leaving.set()
        corner = self.corner
        if corner:
            corner.steps.terminate()
            with contextlib.suppress(subprocess.TimeoutExpired):
                corner.steps.wait(15)


def listen():
    """The socket, for root and the phone's user only. It gets its name when it is ready, so that whoever
    finds it can connect."""
    RUN.mkdir(mode=0o755, parents=True, exist_ok=True)
    os.chmod(RUN, 0o755)
    path, unfinished = RUN / "socket", RUN / "socket.new"
    unfinished.unlink(missing_ok=True)
    listener = socket.socket(socket.AF_UNIX, socket.SOCK_SEQPACKET | socket.SOCK_CLOEXEC)
    before = os.umask(0o177)
    try:
        listener.bind(str(unfinished))
    finally:
        os.umask(before)
    with contextlib.suppress(KeyError):
        os.chown(unfinished, -1, pwd.getpwnam(USER).pw_gid)
        os.chmod(unfinished, 0o660)
    listener.listen(4)
    os.replace(unfinished, path)
    return listener


def main():
    cameras = Cameras()
    listener = listen()

    def leave(*_):
        raise SystemExit(0)

    signal.signal(signal.SIGTERM, leave)
    signal.signal(signal.SIGHUP, signal.SIG_IGN)
    log(f"listening; {len(CAMERAS)} cameras, nothing loaded")
    try:
        while True:
            connection, _ = listener.accept()
            threading.Thread(target=cameras.serve, args=(connection,), daemon=True).start()
    finally:
        cameras.stop()
        (RUN / "socket").unlink(missing_ok=True)


if __name__ == "__main__":
    sys.exit(main())
