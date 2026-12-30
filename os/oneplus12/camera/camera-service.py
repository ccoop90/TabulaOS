#!/usr/bin/env python3
"""Tabula's camera service for the OnePlus 12. The session starts it as root, and it runs while the phone is on.

Only Android's driver and Android's camera service know this phone's cameras. This service brings them up
when Vision asks for a camera (scripts/vision-service.py, which runs as the phone's user): the first time after
a start of the phone it loads the camera drivers, and each time it runs Android's camera service in a sealed
corner beside our own camera program, whose frames go to Vision through a pipe. The steps themselves are in
camera-steps.sh. Until somebody asks, nothing is loaded and nothing runs but this.

A client connects to the socket in /run/tabula-camera and sends one request, a JSON object in one packet:

    {"do": "cameras"}             The answer is {"cameras": [{"name": ..., "front": ...}, ...]}.
    {"do": "open", "place": 0}    The answers are any number of {"event": "wait", "message": ...}, and then
                                  {"event": "stream", "width": ..., "height": ..., "rate": ..., "turn": ...},
                                  which comes with the reading end of the pipe, or
                                  {"event": "failed", "message": ...}.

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
# Seconds: for the corner to open the pipe, for a camera that was just closed to switch off, for the corner
# to end once the reader of its frames has left (it needs about five), and from one look for a call to the
# next while a camera is on.
STARTS_WITHIN, FREE_WITHIN, ENDS_WITHIN, CALL_LOOK = 40, 45, 20, 2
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


class Cameras:
    def __init__(self):
        self.one_at_a_time = threading.Lock()
        # The drivers are loaded and Android's files are checked, for this start of the phone.
        self.ready = False
        # Why no camera can be used until the phone restarts.
        self.broken = None
        self.corner = None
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
            except (OSError, ValueError, KeyError, TypeError) as error:
                log(f"a request was not understood: {error!r}")

    def open(self, connection, camera):
        # A camera that was just closed needs a few seconds to switch off.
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
                    # Android stays attached only while a camera is on.
                    step("release")
                    if result == 3:
                        self.broken = PROBLEMS[3]
                    return PROBLEMS.get(result, NOT_STARTED)
            self.ready = True
            if gone(connection):
                step("release")
                return None
        try:
            folder = pipe_folder()
        except OSError as error:
            log(f"the folder for the pipe: {error}")
            step("release")
            return NOT_STARTED
        try:
            return self.stream(connection, camera, folder)
        finally:
            with contextlib.suppress(OSError):
                os.unlink(PIPE, dir_fd=folder)
            os.close(folder)
            # Android stays attached only while a camera is on.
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
        problem = None
        # In a session of its own, so that all of it can be ended if it does not end by itself.
        self.corner = corner = subprocess.Popen(
            [str(STEPS), "stream", camera["id"], f"{WIDTH}x{HEIGHT}", str(DATA.joinpath(*PIPE_FOLDERS, PIPE))],
            stdin=subprocess.DEVNULL, start_new_session=True)
        try:
            reading = reading_end(folder, lambda: corner.poll() is not None or gone(connection), STARTS_WITHIN)
            if reading is None:
                if not gone(connection):
                    problem = PROBLEMS.get(corner.poll(), NOT_STARTED)
                # The corner waits for a reader of its frames, and none will come now.
                corner.terminate()
                return problem
            with contextlib.suppress(OSError):
                fcntl.fcntl(reading, F_SETPIPE_SZ, 1 << 20)   # fewer and larger reads
            tell(connection, {"event": "stream", "width": WIDTH, "height": HEIGHT, "rate": RATE,
                              "turn": camera["turn"]}, [reading])
            os.close(reading)
            log(f"{camera['name']}: on")
            look = time.monotonic() + CALL_LOOK
            while corner.poll() is None and not gone(connection, 0.25):
                if time.monotonic() < look:
                    continue
                if in_call():
                    log(f"{camera['name']}: a call began")
                    # camera-steps then asks our program to close the camera.
                    corner.terminate()
                    tell(connection, {"event": "ended", "message": A_CALL_BEGAN})
                    return None
                look = time.monotonic() + CALL_LOOK
            if not gone(connection):
                # It stopped by itself. The client sees that its pipe has ended and may ask why.
                tell(connection, {"event": "ended", "message": PROBLEMS.get(corner.returncode, "")})
            return None
        finally:
            result = self.end(corner)
            self.corner = None
            log(f"{camera['name']}: off ({result})")
            if result == 3:
                self.broken = PROBLEMS[3]

    @staticmethod
    def end(corner):
        """Lets the corner end, which it does by itself when the reader of its frames has left, and makes it if not."""
        for way in ("asked to end", "ended by force"):
            try:
                return corner.wait(ENDS_WITHIN)
            except subprocess.TimeoutExpired:
                log(f"the corner has not ended after {ENDS_WITHIN} seconds: {way}")
                if way == "asked to end":
                    # camera-steps ends the corner then, and still says what happened.
                    corner.terminate()
                else:
                    with contextlib.suppress(ProcessLookupError):
                        os.killpg(corner.pid, signal.SIGKILL)
        return corner.wait()

    def stop(self):
        corner = self.corner
        if corner:
            corner.terminate()
            with contextlib.suppress(subprocess.TimeoutExpired):
                corner.wait(15)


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
