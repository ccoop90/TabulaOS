#!/usr/bin/python3
"""Starts the Bluetooth part of the phone's WCN7850 and gives it to Linux: bluetooth-chip.py FIRMWARE ADDRESS_FILE

The kernel's own driver for Qualcomm's chips does not know this one yet. So this program switches it on through
the phone maker's power driver, loads Qualcomm's firmware over the serial line, and then passes packets between
that line and the kernel's plain HCI transport, which sits at the end of a pseudo terminal. It stays between them
because the chip sleeps: each side has to wake the other, with single bytes that the plain transport does not know.
It has to run for as long as Bluetooth is wanted, and switches the chip off when it ends.
"""
import fcntl
import os
import pty
import re
import select
import signal
import struct
import sys
import termios
import time
import tty

POWER, LINE = "/dev/btpower", "/dev/ttyHS0"
BT_CMD_PWR_CTRL = 0xBFAD
# Keep the clock of the serial port running, which its driver stops otherwise.
CLOCK_ON, CLOCK_OFF = 0x54ED, 0x54EE
TCGETS2, TCSETS2, BOTHER = 0x802C542A, 0x402C542B, 0o010000
TIOCSETD, HCIUARTSETPROTO, N_HCI, H4 = 0x5423, 0x400455C8, 15, 0
SPEED, SPEED_CODE = 3_000_000, 14
EDL = 0xFC00
VERSION, SEGMENT, BUILD, BOARD = 0x19, 0x1E, 0x20, 0x23
ADDRESS_TAG, LINE_TAG = 2, 17
# What the two sides of the line tell each other between packets.
AWAKE, WAKE, SLEEP = b"\xfc", b"\xfd", b"\xfe"
IDLE, AGAIN = 2.0, 0.1
# Where a packet of each kind has its length, and in how many bytes.
LENGTHS = {1: (3, 1), 2: (3, 2), 3: (3, 1), 4: (2, 1), 5: (3, 2)}


class Problem(Exception):
    pass


def say(text):
    print(f"bluetooth: {text}", flush=True)


class Line:
    """The serial line to the chip, in HCI packets."""

    def __init__(self, path):
        self.file = os.open(path, os.O_RDWR | os.O_NOCTTY | os.O_NONBLOCK)
        self.waiting = b""
        self.set_speed(115_200)
        termios.tcflush(self.file, termios.TCIOFLUSH)

    def set_speed(self, speed):
        """Raw bytes, with both sides telling the other when to wait."""
        flags = termios.CS8 | termios.CREAD | termios.CLOCAL | termios.CRTSCTS | BOTHER
        fcntl.ioctl(self.file, TCSETS2, struct.pack("4IB19s2I", 0, 0, flags, 0, 0, bytes(19), speed, speed))

    def write(self, packet, seconds=2):
        end = time.monotonic() + seconds
        while packet:
            if not select.select([], [self.file], [], max(0, end - time.monotonic()))[1]:
                raise Problem("the chip takes nothing")
            packet = packet[os.write(self.file, packet):]

    def event(self, seconds):
        """The next event of the chip, as its number and contents."""
        end = time.monotonic() + seconds
        while True:
            # Single bytes of the chip's sleep protocol can stand between packets.
            self.waiting = self.waiting.lstrip(b"\xfc\xfd\xfe\x00")
            if len(self.waiting) >= 5 and self.waiting[0] == 2:  # its log, sent as if it were data
                size = 5 + struct.unpack_from("<H", self.waiting, 3)[0]
                if len(self.waiting) >= size:
                    self.waiting = self.waiting[size:]
                    continue
            elif self.waiting and self.waiting[0] not in (2, 4):
                raise Problem(f"the chip sends what is no event: {self.waiting[:8].hex()}")
            elif len(self.waiting) >= 3 and self.waiting[0] == 4 and len(self.waiting) >= 3 + self.waiting[2]:
                size = 3 + self.waiting[2]
                packet, self.waiting = self.waiting[:size], self.waiting[size:]
                return packet[1], packet[3:]
            if not select.select([self.file], [], [], max(0, end - time.monotonic()))[0]:
                raise Problem("the chip does not answer")
            self.waiting += os.read(self.file, 4096)

    def send(self, opcode, contents=b""):
        self.write(struct.pack("<BHB", 1, opcode, len(contents)) + contents)

    def ask(self, opcode, contents=b"", seconds=2):
        """Sends a command and returns what it is completed with."""
        self.send(opcode, contents)
        while True:
            number, answer = self.event(seconds)
            if number == 0x0E and struct.unpack("<H", answer[1:3])[0] == opcode:
                return answer[3:]


def take_packet(data):
    """The first packet in DATA, or nothing if it is not complete."""
    if data[0] not in LENGTHS:
        raise Problem(f"what comes is no packet: {bytes(data[:8]).hex()}")
    place, size = LENGTHS[data[0]]
    if len(data) < place + size:
        return None
    length = place + size + (int.from_bytes(data[place:place + size], "little") & (0x3FFF if data[0] == 5 else 0xFFFF))
    return bytes(data[:length]) if len(data) >= length else None


class Relay:
    """Passes packets on, and keeps the chip awake only while there is something for it."""

    def __init__(self, waiting=b""):
        self.from_chip, self.from_linux = bytearray(waiting), bytearray()
        self.to_chip, self.to_linux = bytearray(), bytearray()
        self.awake, self.asked, self.used = False, None, 0.0

    def chip_says(self, data):
        self.from_chip += data
        while self.from_chip:
            first = bytes(self.from_chip[:1])
            if first in (AWAKE, WAKE, SLEEP):
                del self.from_chip[0]
                if first == WAKE:
                    self.to_chip += AWAKE
                elif first == AWAKE and self.asked is not None:
                    self.awake, self.asked = True, None
                continue
            packet = take_packet(self.from_chip)
            if packet is None:
                return
            del self.from_chip[:len(packet)]
            self.to_linux += packet

    def linux_says(self, data):
        self.from_linux += data

    def turn(self, now):
        """Brings everything forward, and returns when to look again at the latest."""
        if self.from_linux:
            if self.awake:
                while self.from_linux and (packet := take_packet(self.from_linux)):
                    del self.from_linux[:len(packet)]
                    self.to_chip += packet
                self.used = now
            elif self.asked is None or now - self.asked >= AGAIN:
                self.to_chip += WAKE
                self.asked = now
        if self.awake and not self.from_linux and now - self.used >= IDLE:
            self.to_chip += SLEEP
            self.awake = False
        if self.asked is not None:
            return self.asked + AGAIN
        return self.used + IDLE if self.awake else None


def pass_on(chip, linux, relay):
    os.set_blocking(linux, False)
    while True:
        until = relay.turn(time.monotonic())
        writers = [end for end, data in ((chip, relay.to_chip), (linux, relay.to_linux)) if data]
        ready, free, _ = select.select([chip, linux], writers, [], None if until is None else max(0, until - time.monotonic()))
        for end, data in ((chip, relay.to_chip), (linux, relay.to_linux)):
            if end in free:
                del data[:os.write(end, data)]
        if chip in ready:
            relay.chip_says(os.read(chip, 8192))
        if linux in ready:
            relay.linux_says(os.read(linux, 8192))


def firmware_names(version, board):
    """The program for the chip, and its settings: for this board, or for North America, where this model is sold."""
    if version >> 8 != 2:
        raise Problem(f"no firmware is known for version {version:#x}")
    return f"hmtbtfw{version >> 4 & 0xf0 | version & 0xf:02x}.tlv", [f"hmtnv20.b{board:x}", "hmtnv20_na.bin", "hmtnv20.bin"]


def adapt(settings, address):
    """The chip's settings with this phone's address and the speed of its line."""
    settings = bytearray(settings)
    begin = 4 if settings[0] == 4 else 0  # several sets in one file: the first counts
    kind = struct.unpack_from("<I", settings, begin)[0]
    if kind & 0xFF != 2 or begin + 4 + (kind >> 8) > len(settings):
        raise Problem("the settings of the chip cannot be read")
    place, end, found = begin + 4, begin + 4 + (kind >> 8), set()
    while place + 12 <= end:
        tag, size = struct.unpack_from("<HH", settings, place)
        data = place + 12
        if data + size > end:
            raise Problem("the settings of the chip are damaged")
        if tag == ADDRESS_TAG and size == 6:
            settings[data:data + 6] = address[::-1]
        elif tag == LINE_TAG and size >= 3:
            settings[data] |= 0x80  # both sides wake each other
            settings[data + 1] = SPEED_CODE
        else:
            tag = None
        found.add(tag)
        place = data + size
    if not {ADDRESS_TAG, LINE_TAG} <= found:
        raise Problem("the settings of the chip lack an address or a line")
    return bytes(settings)


def own_address(text):
    """An address made from the one that the phone's Wi-Fi has, so that it stays the same and is no other phone's."""
    found = re.search(r"^Intf0MacAddress=([0-9A-Fa-f]{12})", text, re.M)
    if not found:
        raise Problem("the phone's own address is not known")
    address = bytearray.fromhex(found.group(1))
    address[0] ^= 2
    return bytes(address)


def load(line, contents, quiet):
    """Sends a file in pieces. QUIET says which of them the chip answers: none before the last, or each."""
    pieces = [contents[at:at + 243] for at in range(0, len(contents), 243)]
    for number, piece in enumerate(pieces):
        line.send(EDL, bytes([SEGMENT, len(piece)]) + piece)
        last = number == len(pieces) - 1
        if quiet and not last:
            continue
        kind, answer = line.event(5)
        # An event of its own, or a completed command: whether it went well, and sometimes how.
        result = answer[3:] if kind == 0x0E else answer
        if kind not in (0x0E, 0xFF) or not result or result[0] or len(result) > 2 and result[2]:
            raise Problem(f"the chip refuses its firmware at piece {number}: {answer.hex()}")


def start(line, folder, address):
    answer = line.ask(EDL, bytes([VERSION]))
    if len(answer) < 15 or answer[1] != VERSION:
        raise Problem(f"an unknown version: {answer.hex()}")
    product, _, version, chip = struct.unpack("<IHHI", answer[3:15])
    say(f"chip {chip:#x}, version {version:#x}, product {product:#x}")
    line.send(0xFC48, bytes([SPEED_CODE]))
    time.sleep(0.01)
    termios.tcdrain(line.file)
    line.set_speed(SPEED)
    time.sleep(0.05)
    try:
        while True:
            line.event(0.3)
    except Problem:
        line.waiting = b""
    answer = line.ask(EDL, bytes([BOARD]))
    board = int.from_bytes(answer[3:3 + answer[2]], "big") if len(answer) > 3 and answer[1] == BOARD else 0
    program, settings = firmware_names(version, board)
    settings = next(name for name in settings if os.path.exists(f"{folder}/{name}"))
    say(f"board {board:#x}: {program} and {settings}")
    with open(f"{folder}/{program}", "rb") as file:
        contents = file.read()
    load(line, contents, contents[:4] == b"\x7fELF" or contents[14] == 3)
    with open(f"{folder}/{settings}", "rb") as file:
        load(line, adapt(file.read(), address), False)
    line.ask(0xFC17, bytes([0x14, 0]))  # no log
    line.ask(0x0C03, seconds=5)  # HCI reset
    answer = line.ask(EDL, bytes([BUILD]))
    say(f"firmware {answer[3:3 + answer[2]].decode(errors='replace')}" if len(answer) > 3 else "firmware runs")


def main(folder, address_file, only_try=False):
    with open(address_file, encoding="ascii", errors="replace") as file:
        address = own_address(file.read())
    for number in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(number, lambda *_: sys.exit(0))
    power = os.open(POWER, os.O_RDWR)
    line = theirs = None
    try:
        fcntl.ioctl(power, BT_CMD_PWR_CTRL, 1)
        line = Line(LINE)
        fcntl.ioctl(line.file, CLOCK_ON)
        start(line, folder, address)
        if only_try:
            return
        ours, theirs = pty.openpty()
        tty.setraw(ours)
        tty.setraw(theirs)
        fcntl.ioctl(theirs, TIOCSETD, struct.pack("i", N_HCI))
        fcntl.ioctl(theirs, HCIUARTSETPROTO, H4)
        say("ready")
        pass_on(line.file, ours, Relay(line.waiting))
    finally:
        if theirs is not None:
            fcntl.ioctl(theirs, TIOCSETD, struct.pack("i", 0))  # Linux lets go of the chip before it goes dark
        if line:
            fcntl.ioctl(line.file, CLOCK_OFF)
            os.close(line.file)
        fcntl.ioctl(power, BT_CMD_PWR_CTRL, 0)
        os.close(power)


if __name__ == "__main__":
    try:
        main(*sys.argv[1:3], only_try=sys.argv[3:] == ["try"])
    except (Problem, OSError) as error:
        say(f"did not start: {error}")
        sys.exit(1)
