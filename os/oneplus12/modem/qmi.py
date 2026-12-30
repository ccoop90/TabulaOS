"""Talks to the services inside a Qualcomm modem, over its message network (QRTR).

Each message is a list of numbered fields (QMI). The numbers come from libqmi.
"""
import asyncio
import contextlib
import socket
import struct

REQUEST, RESPONSE, INDICATION = 0, 2, 4
# The services used here, by their numbers in the modem's directory.
WDS, NAS, VOICE, IMS_SETTINGS, WDA, IMS_STATUS, DPM = 1, 3, 9, 18, 26, 33, 47
START_NETWORK, STOP_NETWORK, CONNECTION_NEWS = 0x20, 0x21, 0x22
# Fields of a profile
NAME, PURPOSES, SWITCHED_OFF, FOR_EMERGENCIES = 0x14, 0xDD, 0x2F, 0x36


def field(number, layout, *values):
    data = struct.pack("<" + layout, *values)
    return struct.pack("<BH", number, len(data)) + data


def encode(kind, transaction, message, *fields):
    body = b"".join(fields)
    return struct.pack("<BHHH", kind, transaction, message, len(body)) + body


def decode(packet):
    kind, transaction, message, length = struct.unpack_from("<BHHH", packet)
    if len(packet) != 7 + length:
        raise ValueError("damaged message")
    fields, start = {}, 7
    while start < len(packet):
        key, size = struct.unpack_from("<BH", packet, start)
        start += 3 + size
        if start > len(packet):
            raise ValueError("damaged message")
        fields[key] = packet[start - size:start]
    return kind, transaction, message, fields


def number(data, size=4):
    if data is None or len(data) < size:
        raise ValueError("a number is missing")
    return int.from_bytes(data[:size], "little")


def address(data):
    """IPv4 addresses are numbers here, so backwards. IPv6 addresses are as everywhere."""
    if len(data) < 16:
        return socket.inet_ntop(socket.AF_INET, data[3::-1])
    return socket.inet_ntop(socket.AF_INET6, data[:16])


class Refused(Exception):
    """The modem said no."""

    def __init__(self, message, fields):
        reason = f"message {message:#x} was refused with error {number(fields[2][2:], 2)}"
        if 0x10 in fields and message == START_NETWORK:
            reason += f", call end reason {number(fields[0x10], 2)}"
        if 0x11 in fields and message == START_NETWORK:
            reason += ", details %d/%d" % struct.unpack_from("<Hh", fields[0x11])
        super().__init__(reason)


async def read_profiles(client):
    """The modem has a profile for each network of a carrier. Returns their settings by number."""
    listed = (await client.ask(0x2A, field(0x10, "B", 0))).get(1, b"\0")
    profiles, at = {}, 1
    for _ in range(listed[0]):
        _, profile, length = listed[at:at + 3]
        at += 3 + length
        with contextlib.suppress(Refused):
            profiles[profile] = await client.ask(0x2B, field(1, "BB", 0, profile))
    return profiles


async def own_address(client, family, details):
    """The phone's address in a connection, and the details that were asked for with it."""
    key, size = (0x1E, 4) if family == 4 else (0x25, 16)
    for _ in range(10):
        found = await client.ask(0x2D, field(0x10, "I", details))
        own = found.get(key, b"")[:size]
        if any(own):
            return address(own), found
        await asyncio.sleep(1)
    raise OSError(f"no IPv{family} address came")


class Port:
    """A socket on the modem's message network."""

    def __init__(self, receive):
        self.receive = receive
        self.socket = socket.socket(socket.AF_QIPCRTR, socket.SOCK_DGRAM)
        self.address = self.socket.getsockname()
        self.loop = asyncio.get_running_loop()
        self.loop.add_reader(self.socket, self.read)

    def read(self):
        try:
            data, sender = self.socket.recvfrom(65536, socket.MSG_DONTWAIT)
        except OSError:
            return
        self.receive(data, sender)

    def send(self, data, address):
        self.socket.sendto(data, address)

    def close(self):
        self.loop.remove_reader(self.socket)
        self.socket.close()


class Client:
    """A conversation with one of the modem's services."""

    def __init__(self, open_port, address, told=None):
        self.address = address
        self.told = told
        self.waiting = {}
        self.last = 0
        self.handle = None
        self.port = open_port(self.receive)

    def receive(self, data, sender):
        if tuple(sender) != self.address:
            return
        try:
            kind, transaction, message, fields = decode(data)
        except (ValueError, struct.error):
            return
        if kind == INDICATION and self.told:
            self.told(message, fields)
        elif kind == RESPONSE:
            answer = self.waiting.get(transaction)
            if answer and not answer.done():
                answer.set_result(fields)

    def send(self, message, *fields):
        self.last = self.last % 0xFFFF + 1
        self.port.send(encode(REQUEST, self.last, message, *fields), self.address)
        return self.last

    async def ask(self, message, *fields, seconds=15):
        transaction = self.send(message, *fields)
        answer = self.waiting[transaction] = asyncio.get_running_loop().create_future()
        try:
            async with asyncio.timeout(seconds):
                fields = await answer
        except TimeoutError:
            raise TimeoutError(f"no answer to message {message:#x}") from None
        finally:
            self.waiting.pop(transaction, None)
        if number(fields.get(2), 2):
            raise Refused(message, fields)
        return fields

    async def suggest(self, message, *fields):
        """Asks for something that is allowed to be refused."""
        try:
            await self.ask(message, *fields)
            return True
        except Refused:
            return False

    async def connect(self, family, *network):
        """Opens a connection to the carrier. It lasts until this client is closed."""
        started = await self.ask(START_NETWORK, *network, field(0x19, "B", family),
                                 field(0x30, "B", 1), field(0x35, "B", 1), seconds=60)
        self.handle = number(started.get(1))

    def close(self):
        if self.handle is not None:
            with contextlib.suppress(OSError):  # The modem is gone, and the connection with it.
                self.send(STOP_NETWORK, field(1, "I", self.handle))
        self.port.close()
        for answer in self.waiting.values():
            answer.cancel()
