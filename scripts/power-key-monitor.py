#!/usr/bin/env python3
"""Publish a power-menu request after holding Power + Volume Up."""
import glob
import os
from pathlib import Path
import select
import struct
import time

EVENT = struct.Struct("@llHHi")
POWER, VOLUME_UP = 116, 115


class Combination:
    def __init__(self):
        self.started = None
        self.fired = False

    def update(self, down, now):
        if not {POWER, VOLUME_UP} <= down:
            self.started = None
            self.fired = False
            return False
        if self.started is None:
            self.started = now
        if not self.fired and now - self.started >= 2:
            self.fired = True
            return True
        return False


def main():
    devices = {}
    keys = {}
    combination = Combination()
    while True:
        for path in glob.glob("/dev/input/event*"):
            if path not in devices:
                try:
                    devices[path] = os.open(path, os.O_RDONLY | os.O_NONBLOCK)
                    keys[path] = set()
                except FileNotFoundError:
                    continue
        ready, _, _ = select.select(list(devices.values()), [], [], 0.1)
        for path, fd in list(devices.items()):
            if fd not in ready:
                continue
            try:
                data = os.read(fd, EVENT.size * 64)
            except OSError as error:
                print(f"Power monitor: disconnected {path}: {error}", flush=True)
                data = b""
            if not data:
                os.close(fd)
                del devices[path]
                del keys[path]
                continue
            for offset in range(0, len(data), EVENT.size):
                _, _, kind, code, value = EVENT.unpack_from(data, offset)
                if kind == 1:
                    if value:
                        keys[path].add(code)
                    else:
                        keys[path].discard(code)
                elif kind == 0 and code == 3:
                    raise RuntimeError("Input events were dropped; restart the monitor to resynchronize")
        down = set().union(*keys.values()) if keys else set()
        if combination.update(down, time.monotonic()):
            request = Path("/run/mobile-os-power/request")
            temporary = request.with_suffix(".tmp")
            temporary.write_text(str(time.time_ns()))
            temporary.chmod(0o644)
            temporary.replace(request)


if __name__ == "__main__":
    main()
