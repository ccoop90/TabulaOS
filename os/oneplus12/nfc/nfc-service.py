#!/usr/bin/python3
"""Reads NFC tags that are held to the phone's back, when that is switched on.

The phone's chip (NXP SN220) speaks NCI, the NFC Forum's protocol, over /dev/nq-nci. Programs of the phone user
connect to the socket /run/tabula-nfc/link. They send "on" or "off", and each line they get is a JSON object:
{"on": true} now and whenever it changes, and {"tag": {"kind": "link" or "text" or "other", "content": "..."}} for
each tag. The chip searches only while the screen is lit. It is never told anything lasting: what Android has set
in it stays as it is, and its secure element is left alone.
"""
import fcntl
import json
import os
from pathlib import Path
import queue
import select
import signal
import socket
import sys
import threading
import time

DEVICE = "/dev/nq-nci"
FOLDER = Path(os.environ.get("TABULA_NFC_RUN", "/run/tabula-nfc"))
STATE = Path(os.environ.get("TABULA_NFC_STATE", "/var/lib/tabula-nfc"))
BACKLIGHT = Path(os.environ.get("TABULA_BACKLIGHT", "/sys/class/backlight/panel0-backlight/brightness"))
POWER = 0x4004E901
COMMAND, ANSWER, NEWS = 0x20, 0x40, 0x60
CORE, RF = 0, 1
ANSWER_TIME = 1.0
TYPE_2, ISO_DEP = 2, 4  # the protocols of tags that are read here: NTAG and alike, and smart card chips
MOST = 8192
PREFIXES = ("", "http://www.", "https://www.", "http://", "https://", "tel:", "mailto:", "ftp://anonymous:anonymous@",
            "ftp://ftp.", "ftps://", "sftp://", "smb://", "nfs://", "ftp://", "dav://", "news:", "telnet://", "imap:",
            "rtsp://", "urn:", "pop:", "sip:", "sips:", "tftp:", "btspp://", "btl2cap://", "btgoep://", "tcpobex://",
            "irdaobex://", "file://", "urn:epc:id:", "urn:epc:tag:", "urn:epc:pat:", "urn:epc:raw:", "urn:epc:",
            "urn:nfc:")


class Problem(Exception):
    pass


def say(text):
    print(f"[{time.monotonic():.1f}] nfc: {text}", flush=True)


def records(data):
    """The records of an NDEF message as (kind of name, type, contents)."""
    at, found = 0, []
    while at + 3 <= len(data) and len(found) < 20:
        head, type_size = data[at], data[at + 1]
        short, has_id = head & 0x10, head & 0x08
        size = data[at + 2] if short else int.from_bytes(data[at + 2:at + 6], "big")
        at += 3 if short else 6
        id_size = 0
        if has_id:
            id_size = data[at]
            at += 1
        end = at + type_size + id_size + size
        if end > len(data):
            break
        found.append((head & 7, data[at:at + type_size], data[end - size:end]))
        at = end
        if head & 0x40:
            break
    return found


def plain(text):
    """Without anything that could disguise it."""
    return "".join(one for one in text if one.isprintable() or one == "\n")[:2000].strip()


OPENED = ("http://", "https://", "tel:", "sms:", "mailto:", "geo:")


def meaning(data, inside=False):
    """What to tell about an NDEF message: its first record that says something."""
    for name, kind, contents in records(data):
        if name == 1 and kind == b"U" and contents:
            prefix = PREFIXES[contents[0]] if contents[0] < len(PREFIXES) else ""
            link = plain(prefix + contents[1:].decode("utf-8", "replace")).replace("\n", "")
            # A tag must not open what lies on the phone.
            return {"kind": "link" if link.lower().startswith(OPENED) else "text", "content": link}
        if name == 1 and kind == b"T" and contents:
            coding = "utf-16" if contents[0] & 0x80 else "utf-8"
            return {"kind": "text", "content": plain(contents[1 + (contents[0] & 0x3F):].decode(coding, "replace"))}
        if name == 1 and kind == b"Sp" and not inside:
            inner = meaning(contents, True)
            if inner["kind"] != "other":
                return inner
        if name == 2 and kind.startswith(b"text/"):
            return {"kind": "text", "content": plain(contents.decode("utf-8", "replace"))}
    return {"kind": "other", "content": ""}


class Chip:
    def __init__(self, device=DEVICE):
        self.file = os.open(device, os.O_RDWR)
        self.packets = queue.Queue()
        self.news = []
        self.credit = threading.Semaphore(0)
        # What ends a wait of the service, when a packet has come.
        self.wake, self.woken = os.pipe()
        os.set_blocking(self.wake, False)
        threading.Thread(target=self.read_all, daemon=True).start()

    def read_all(self):
        while True:
            try:
                head = os.read(self.file, 3)
                if len(head) != 3:
                    continue
                packet = head + (os.read(self.file, head[2]) if head[2] else b"")
            except OSError:  # It is switched off, or asleep.
                time.sleep(.05)
                continue
            self.packets.put(packet)
            os.write(self.woken, b".")

    def power(self, on):
        fcntl.ioctl(self.file, POWER, 1 if on else 0)
        time.sleep(.05)

    def send(self, packet):
        for _ in range(10):
            try:
                os.write(self.file, packet)
                return
            except OSError:  # A chip that sleeps misses the first try, which wakes it.
                time.sleep(.01)
        raise Problem("the chip does not listen")

    def receive(self, seconds):
        try:
            packet = self.packets.get(timeout=max(0, seconds))
        except queue.Empty:
            return None
        return packet

    def command(self, group, number, contents=b""):
        self.send(bytes([COMMAND | group, number, len(contents)]) + contents)
        end = time.monotonic() + ANSWER_TIME
        while (packet := self.receive(end - time.monotonic())) is not None:
            if packet[:2] == bytes([ANSWER | group, number]):
                if group == RF and number == 6 or not packet[3:4] or packet[3] == 0:
                    return packet[3:]
                raise Problem(f"command {group}.{number} failed with {packet[3]:#x}")
            if packet[0] & 0xE0 == NEWS:
                self.news.append(packet)
        raise Problem(f"no answer to command {group}.{number}")

    def start(self):
        self.power(False)
        self.power(True)
        self.command(CORE, 0, b"\x01")  # reset, and keep the settings
        self.command(CORE, 1, b"\x00\x00")
        # Tags of type 2 are spoken to as they are, smart cards through ISO-DEP.
        self.command(RF, 0, bytes([2, TYPE_2, 1, 1, ISO_DEP, 1, 2]))

    def search(self):
        self.news.clear()
        self.command(RF, 3, b"\x02" + b"\x00\x01" + b"\x01\x01")  # the two common kinds of radio signal, A and B

    def rest(self):
        self.command(RF, 6, b"\x00")

    def exchange(self, data):
        """Sends data to the tag and returns its answer."""
        self.send(bytes([0, 0, len(data)]) + data)
        answer, end = b"", time.monotonic() + ANSWER_TIME
        while (packet := self.receive(end - time.monotonic())) is not None:
            if packet[0] & 0xE0 == 0:
                answer += packet[3:]
                if not packet[0] & 0x10:  # the last piece
                    return answer
            elif packet[:2] in (b"\x61\x06", b"\x60\x08"):
                raise Problem("the tag has gone")
        raise Problem("the tag does not answer")


def read_type_2(chip):
    def pages(first):
        data = chip.exchange(bytes([0x30, first]))
        if len(data) < 16:
            raise Problem("this tag cannot be read")
        return data[:16]

    head = pages(3)
    if head[0] != 0xE1:
        raise Problem("nothing is written on this tag")
    size = min(head[2] * 8, 4 * 250)
    data = head[4:]
    page = 7
    while len(data) < size:
        found = ndef_of(data)
        if found is not None:
            return found
        data += pages(page)
        page += 4
    return ndef_of(data[:size]) or b""


def ndef_of(data):
    """The NDEF message in a tag's memory, or None if more of it has to be read."""
    at = 0
    while at < len(data):
        kind = data[at]
        if kind == 0:
            at += 1
            continue
        if kind == 0xFE:
            return b""
        if at + 2 > len(data) or data[at + 1] == 0xFF and at + 4 > len(data):
            return None
        size, start = data[at + 1], at + 2
        if size == 0xFF:
            size, start = int.from_bytes(data[at + 2:at + 4], "big"), at + 4
        if kind == 3:
            return data[start:start + size] if start + size <= len(data) else None
        at = start + size
    return None


def read_type_4(chip):
    def ask(command):
        answer = chip.exchange(command)
        if answer[-2:] != b"\x90\x00":
            raise Problem("nothing to read is on this card")
        return answer[:-2]

    ask(bytes.fromhex("00A4040007D276000085010100"))
    ask(bytes.fromhex("00A4000C02E103"))
    about = ask(bytes.fromhex("00B000000F"))
    if len(about) < 15 or about[7] != 4:
        raise Problem("this card is laid out in another way")
    piece = min(int.from_bytes(about[3:5], "big"), 240)
    ask(bytes.fromhex("00A4000C02") + about[9:11])
    size = min(int.from_bytes(ask(bytes.fromhex("00B0000002")), "big"), MOST)
    data = b""
    while len(data) < size:
        more = ask(b"\x00\xB0" + (2 + len(data)).to_bytes(2, "big") + bytes([min(piece, size - len(data))]))
        if not more:
            break
        data += more
    return data


class Service:
    def __init__(self, chip):
        self.chip = chip
        self.searching = False
        self.started = False
        self.seen, self.seen_at = None, 0
        self.clients = []
        FOLDER.mkdir(exist_ok=True)
        path = FOLDER / "link"
        path.unlink(missing_ok=True)
        self.door = socket.socket(socket.AF_UNIX)
        self.door.bind(str(path))
        if os.geteuid() == 0:
            import pwd
            os.chown(path, pwd.getpwnam(os.environ.get("TABULA_USER", "mobile")).pw_uid, -1)
        os.chmod(path, 0o600)
        self.door.listen(4)

    @property
    def on(self):
        return (STATE / "on").exists()

    def switch(self, on):
        STATE.mkdir(parents=True, exist_ok=True)
        (STATE / "on").touch() if on else (STATE / "on").unlink(missing_ok=True)
        self.tell({"on": self.on})

    def tell(self, news):
        for client in [*self.clients]:
            try:
                client.send(json.dumps(news).encode() + b"\n")
            except BlockingIOError:
                pass
            except OSError:
                self.leave(client)

    def leave(self, client):
        self.clients.remove(client)
        client.close()

    def arrange(self):
        """Searches if that is wanted now."""
        try:
            lit = int(BACKLIGHT.read_text()) > 0
        except (OSError, ValueError):
            lit = True
        wanted = self.on and lit
        if wanted == self.searching:
            return
        if wanted:
            if not self.started:
                self.chip.start()
                self.started = True
            self.chip.search()
            self.searching = True
        else:
            self.searching = False
            self.chip.rest()
            if not self.on:
                self.chip.power(False)
                self.started = False

    def packet(self, packet):
        """News of the chip: a tag is there when one of its interfaces starts."""
        if packet[:2] != b"\x61\x05" or len(packet) < 6:
            return
        protocol = packet[5]
        tag = None
        try:
            # Its kind and what tells it from others: where one tag lies, it is found again and again.
            mark = bytes(packet[6:])
            if mark != self.seen or time.monotonic() - self.seen_at > 3:
                if protocol == TYPE_2:
                    tag = meaning(read_type_2(self.chip))
                elif protocol == ISO_DEP:
                    tag = meaning(read_type_4(self.chip))
                else:
                    tag = {"kind": "other", "content": ""}
            self.seen = mark
        except Problem as problem:
            say(problem)
            # A tag that was pulled away too soon may come back.
            if "gone" not in str(problem) and "answer" not in str(problem):
                tag, self.seen = {"kind": "other", "content": ""}, mark
        self.seen_at = time.monotonic()
        if tag:
            self.tell({"tag": tag})
        self.chip.rest()
        time.sleep(.3)
        self.chip.search()

    def hear(self, client):
        try:
            words = client.recv(200).decode(errors="replace").split()
        except OSError:
            words = []
        if not words:
            return self.leave(client)
        if words[-1] in ("on", "off"):
            self.switch(words[-1] == "on")

    def turn(self):
        self.arrange()
        ready = select.select([self.door, self.chip.wake, *self.clients], [], [], 1)[0]
        if self.door in ready:
            client, _ = self.door.accept()
            client.setblocking(False)
            self.clients.append(client)
            client.send(json.dumps({"on": self.on}).encode() + b"\n")
        for client in [one for one in self.clients if one in ready]:
            self.hear(client)
        if self.chip.wake in ready:
            try:
                os.read(self.chip.wake, 4096)
            except BlockingIOError:
                pass
        news, self.chip.news = self.chip.news, []
        while (packet := self.chip.receive(0)) is not None:
            news.append(packet)
        for packet in news:
            self.packet(packet)


def main():
    chip = Chip()
    service = Service(chip)
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    say("ready")
    try:
        while True:
            try:
                service.turn()
            except Problem as problem:
                say(f"{problem}; starting the chip again")
                service.searching = service.started = False
                time.sleep(2)
    finally:
        chip.power(False)


if __name__ == "__main__":
    main()
