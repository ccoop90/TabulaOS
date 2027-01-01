"""Asks the phone's sensors, which Qualcomm's sensor processor looks after.

It is reached over the kernel's message router (QRTR), with QMI messages that carry protobuf messages. Each
sensor has an id of sixteen bytes, which has to be asked for by the sensor's kind first.
"""
import select
import socket
import struct
import time

ROUTER, CONTROL = 42, 0xFFFFFFFE  # the kernel's AF_QIPCRTR, and its port for questions about services
NEW_SERVER, NEW_LOOKUP = 4, 10
SERVICE = 400
REQUEST, REPORT, BIG_REPORT = 0x20, 0x21, 0x22
DIRECTORY = (0xABABABABABABABAB, 0xABABABABABABABAB)
FIND, FOUND = 512, 768
STREAM, ON_CHANGE, STOP = 513, 514, 10
READING, NEARNESS = 1025, 769


class Problem(Exception):
    pass


def number(value):
    out = b""
    while True:
        value, low = value >> 7, value & 0x7F
        out += bytes([low | 0x80 if value else low])
        if not value:
            return out


def field(place, value):
    """One field of a protobuf message: a number, a float, or bytes."""
    if isinstance(value, float):
        return number(place << 3 | 5) + struct.pack("<f", value)
    if isinstance(value, int):
        return number(place << 3) + number(value)
    return number(place << 3 | 2) + number(len(value)) + value


def fields(data):
    """The fields of a protobuf message as (place, value), with the raw bytes of what has a fixed size."""
    at = 0

    def read():
        nonlocal at
        value = shift = 0
        while True:
            byte = data[at]
            at += 1
            value |= (byte & 0x7F) << shift
            shift += 7
            if not byte & 0x80:
                return value
            if shift > 63:
                raise ValueError("a number without an end")

    while at < len(data):
        key = read()
        kind = key & 7
        if kind == 0:
            yield key >> 3, read()
            continue
        size = {1: 8, 2: None, 5: 4}[kind]
        if size is None:
            size = read()
        if at + size > len(data):
            raise ValueError("a field without an end")
        yield key >> 3, data[at:at + size]
        at += size


def floats(data):
    return [value for value, in struct.iter_unpack("<f", data[:len(data) // 4 * 4])]


def sensor_id(pair):
    return field_fixed64(1, pair[0]) + field_fixed64(2, pair[1])


def field_fixed64(place, value):
    return number(place << 3 | 1) + struct.pack("<Q", value)


def request(sensor, message, contents=b"", batch_us=0):
    """A request to a sensor, packed for QMI."""
    inner = (field(1, field(1, batch_us)) if batch_us else b"") + field(2, contents)
    # The last part: this is the main processor, and news may wait until it is awake.
    return (field(1, sensor_id(sensor)) + number(2 << 3 | 5) + struct.pack("<I", message)
            + field(3, field(1, 1) + field(2, 0)) + field(4, inner))


def read_report(data):
    """The sensor that a report is about, and its events as (number, contents)."""
    sensor, events = None, []
    for place, value in fields(data):
        if place == 1:
            ids = dict(fields(value))
            sensor = tuple(struct.unpack("<Q", ids[key])[0] for key in (1, 2))
        elif place == 2:
            event = dict(fields(value))
            events.append((struct.unpack("<I", event[1])[0], event.get(3, b"")))
    return sensor, events


class Sensors:
    def __init__(self, seconds=5):
        self.link = socket.socket(ROUTER, socket.SOCK_DGRAM)
        self.link.setblocking(False)
        self.turn = 0
        self.ids = {}
        self.place = self.find_service(seconds)

    def fileno(self):
        return self.link.fileno()

    def close(self):
        self.link.close()

    def find_service(self, seconds):
        own_node = self.link.getsockname()[0]
        self.link.sendto(struct.pack("<5I", NEW_LOOKUP, SERVICE, 0, 0, 0), (own_node, CONTROL))
        end = time.monotonic() + seconds
        while select.select([self.link], [], [], max(0, end - time.monotonic()))[0]:
            data, sender = self.link.recvfrom(65536)
            if sender[1] == CONTROL and len(data) >= 20:
                kind, service, _, node, port = struct.unpack("<5I", data[:20])
                if kind == NEW_SERVER and service == SERVICE:
                    return node, port
        raise Problem("the phone's sensors do not run")

    def send(self, sensor, message, contents=b"", batch_us=0):
        self.turn = self.turn % 0xFFFF + 1
        packed = request(sensor, message, contents, batch_us)
        tlv = struct.pack("<BHH", 1, len(packed) + 2, len(packed)) + packed + struct.pack("<BHB", 0x10, 1, 1)
        self.link.sendto(struct.pack("<BHHH", 0, self.turn, REQUEST, len(tlv)) + tlv, self.place)

    def receive(self):
        """The events that have come: (sensor, number, contents)."""
        events = []
        while True:
            try:
                data, sender = self.link.recvfrom(65536)
            except BlockingIOError:
                return events
            if sender != self.place or len(data) < 7:
                continue
            kind, _, message, size = struct.unpack_from("<BHHH", data)
            if kind != 4 or message not in (REPORT, BIG_REPORT):
                continue
            at, end = 7, min(len(data), 7 + size)
            while at + 3 <= end:
                tag, length = struct.unpack_from("<BH", data, at)
                value = data[at + 3:at + 3 + length]
                if tag == 2 and length >= 2:
                    try:
                        sensor, found = read_report(value[2:2 + struct.unpack_from("<H", value)[0]])
                    except (ValueError, KeyError, IndexError, struct.error):
                        found = []
                    events += [(sensor, number_, contents) for number_, contents in found]
                at += 3 + length

    def find(self, kind, seconds=3):
        """The id of the phone's own sensor of this kind, or None."""
        self.send(DIRECTORY, FIND, field(1, kind.encode()) + field(3, 1))
        end = time.monotonic() + seconds
        while select.select([self.link], [], [], max(0, end - time.monotonic()))[0]:
            for sensor, message, contents in self.receive():
                if sensor == DIRECTORY and message == FOUND:
                    parts = list(fields(contents))
                    if (1, kind.encode()) not in parts:
                        continue
                    for place, value in parts:
                        if place == 2:
                            ids = dict(fields(value))
                            self.ids[kind] = tuple(struct.unpack("<Q", ids[key])[0] for key in (1, 2))
                            return self.ids[kind]
                    return None
        return None

    def stream(self, kind, rate):
        self.send(self.ids[kind], STREAM, field(1, float(rate)))

    def follow(self, kind):
        self.send(self.ids[kind], ON_CHANGE)

    def stop(self, kind):
        self.send(self.ids[kind], STOP)
