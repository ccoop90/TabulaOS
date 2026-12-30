#!/usr/bin/env python3
"""Opens the connections the OnePlus 12 modem needs for calls and texts over LTE.

The modem runs the calling system (IMS) itself, but leaves it to the phone to open
the connection to the carrier. It looks for "service 770" on the phone, asks it for
a network such as "ims", and waits for that connection's address. On Android,
ims-dataservice-daemon answers. The calls and texts themselves stay inside the
modem and never pass through this program.

For an emergency call the modem can ask for a special network. Nobody can test this
without calling for help, so it follows Android's own programs closely.

While a called phone rings, some networks leave the ringing tone to this phone. The
modem says so, and then this program asks the sound program for the tone.

Only one program can own the data path to the modem, so mobile_data.py runs in here
too.

The messages of service 770 were worked out by Richard Acayan for 81voltd. The
other message numbers come from libqmi and ModemManager, and the ringing tone's
from the phone's own Android files.
"""
import asyncio
import contextlib
import ctypes
import fcntl
import functools
import os
import re
import signal
import socket
import struct
import time

from mobile_data import MobileData
from qmi import (CONNECTION_NEWS, DPM, FOR_EMERGENCIES, IMS_SETTINGS, IMS_STATUS, INDICATION,
                 NAME, REQUEST, RESPONSE, SWITCHED_OFF, VOICE, WDA, WDS, Client, Port, Refused,
                 decode, encode, field, number, own_address, read_profiles)

# The directory of services on the modem's message network (QRTR).
CONTROL = 0xFFFFFFFE
BYE, NEW_SERVER, DEL_SERVER, DEL_CLIENT, NEW_LOOKUP = 3, 4, 5, 6, 10
# The service here, and its messages.
IMS_DATA = 770
START, STOP, CHANGED = 0x20, 0x21, 0x20
NETWORK_ENDED, INTERNAL, UNKNOWN_ID, NOT_SUPPORTED = 13, 1, 9, 94

ENDPOINT = 4, 1  # the data path inside the chip (IPA), first interface
RAW_IP, QMAP, QMAP_V5 = 2, 5, 9
PACKET_BYTES, PACKET_COUNT = 16384, 32
# What the modem may ask for: calls, texts and emergency calls, but never the internet.
ALLOWED = re.compile(r"ims|volte", re.IGNORECASE)
EMERGENCY, EMERGENCY_NAMES = 2, re.compile(r"sos|emerg", re.IGNORECASE)  # the kind says it too
BOTH_FAMILIES = 3

CALL_NEWS, ALL_CALLS = 0x03, 0x2E
RINGS_THERE, TONE_FROM_PHONE = 5, 1  # a call's state, and who makes its ringing tone


class Link:
    """The phone's end of the data path to the modem.

    Its driver crashes the phone if the interface is taken down and brought up
    again, so nothing here ever takes it down. The older set-up command (0x89FD
    with 6 and 7) leaves the size of the receive buffers at zero on this phone.
    """

    name = "rmnet_ipa0"
    system = "/"
    GET_FLAGS, SET_FLAGS, UP = 0x8913, 0x8914, 1
    EXTENDED, GET_PIPES = 0x89FD, 0x10
    EXTENDED_V2, OUTGOING, INCOMING = 0x89FE, 0, 1
    READY = 0, 2  # set up now, or set up before

    def command(self, number, data):
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as device:
            return fcntl.ioctl(device, number, struct.pack("16s24s", self.name.encode(), data))

    async def up(self):
        for _ in range(100):
            if os.path.exists(f"{self.system}sys/class/net/{self.name}"):
                break
            await asyncio.sleep(0.1)
        else:
            raise OSError(f"{self.name} did not appear; is the ipanetm driver loaded?")
        # The modem has its own addresses. The phone must not send anything here.
        with open(f"{self.system}proc/sys/net/ipv6/conf/{self.name}/disable_ipv6", "w") as file:
            file.write("1")
        flags, = struct.unpack_from("H", self.command(self.GET_FLAGS, b""), 16)
        if not flags & self.UP:
            self.command(self.SET_FLAGS, struct.pack("H", flags | self.UP))

    def pipes(self):
        """The numbers of the pipes to and from the modem."""
        request = ctypes.create_string_buffer(struct.pack("I", self.GET_PIPES), 64)
        self.command(self.EXTENDED, struct.pack("Q", ctypes.addressof(request)))
        return struct.unpack_from("II", request, 4)

    def set_up(self, direction, *settings):
        layout = f"{len(settings)}I"
        entry = ctypes.create_string_buffer(struct.pack(layout, *settings))
        size = struct.calcsize(layout)
        entries = ctypes.create_string_buffer(struct.pack("QII", ctypes.addressof(entry), size, 1))
        request = ctypes.create_string_buffer(
            struct.pack("QII", ctypes.addressof(entries), 16, direction))
        self.command(self.EXTENDED_V2, struct.pack("Q", ctypes.addressof(request)))
        # The driver can report success although the pipe failed.
        status = struct.unpack_from(layout, entry)[1]
        if status not in self.READY:
            raise OSError(f"the driver could not set up pipe {direction} (status {status})")

    def prepare(self, packet_bytes, packet_count):
        try:
            # Type, status, checksums, buffer, limits (bytes, time, packets),
            # interrupts (time, count), padding. The numbers are Android's.
            self.set_up(self.INCOMING, 1, 1, 1, 32768, packet_bytes, 500, packet_count, 16, 20, 0)
        except PermissionError:
            pass  # An earlier run of this program did it.
        # Type, status, checksums, grouping, segmentation, IP numbers, interrupts.
        self.set_up(self.OUTGOING, 0, 1, 0, 1, 0, 0, 16, 20)


class Call:
    """A connection to the carrier. Several requests can share it."""

    def __init__(self, key, name, profile, path):
        self.key, self.name, self.profile, self.path = key, name, profile, path
        _, self.family, self.emergency = key
        self.requests = []
        self.address = self.client = self.task = None

    def __str__(self):
        return f"{self.name} (IPv{self.family})"


class Request:
    """What the modem asked for, with the numbers it wants to see again."""

    def __init__(self, identity, sender, original, subscription, call):
        self.identity, self.sender, self.call = identity, sender, call
        self.original, self.subscription = original, subscription


class RingingTone:
    """The sound program plays the tone for as long as it is connected."""

    path = "/run/tabula-audio/call"

    def __init__(self, say):
        self.say = say
        self.connection = None

    def play(self, wanted):
        if wanted == bool(self.connection):
            return
        if not wanted:
            self.connection.close()
            self.connection = None
            return
        connection = socket.socket(socket.AF_UNIX, socket.SOCK_SEQPACKET)
        connection.settimeout(1)
        try:
            connection.connect(self.path)
            connection.send(b"ringing")
        except OSError as error:
            self.say(f"could not ask for the ringing tone: {error}")
            connection.close()
            return
        self.say("the network leaves the ringing tone to this phone")
        self.connection = connection


class ImsData:
    """Service 770."""

    PAUSE = 10

    def __init__(self, open_port, link, say):
        self.open_port, self.link, self.say = open_port, link, say
        self.services = {}
        self.calls = {}
        self.requests = {}
        self.path = None
        self.held = []
        self.choosing = asyncio.Lock()
        self.tone = RingingTone(say)
        self.watches, self.watchers = {}, {}
        self.indications = 0
        self.port = open_port(self.receive)
        self.control(NEW_SERVER, IMS_DATA, 1)  # The kernel knows the address.
        for service in WDS, WDA, DPM, IMS_SETTINGS:
            self.control(NEW_LOOKUP, service)
        self.follow(VOICE, self.watch_calls)
        self.follow(IMS_STATUS, self.watch_registration)

    def control(self, *values):
        self.port.send(struct.pack("<5I", *values, *[0] * (5 - len(values))),
                       (self.port.address[0], CONTROL))

    def send(self, data, address):
        try:
            self.port.send(data, address)
        except OSError as error:
            self.say(f"could not answer the modem: {error}")

    # The directory of services

    def receive(self, data, sender):
        if sender[1] == CONTROL:
            self.directory(*struct.unpack("<5I", data[:20].ljust(20, b"\0")))
        elif sender[0] != self.port.address[0]:  # only the modem, not programs on the phone
            self.answer(data, tuple(sender))

    def directory(self, event, first, second, node, port):
        if event == NEW_SERVER and port:
            self.services[first] = node, port
            if first == WDS:
                self.say("the modem is ready")  # start-modem.sh waits for this line.
            if first in self.watches:
                self.unfollow(first)
                self.watchers[first] = asyncio.create_task(self.keep_watching(self.watches[first]))
        elif event == DEL_SERVER and self.services.get(first) == (node, port):
            del self.services[first]
            self.unfollow(first)
            if first in (WDS, WDA, DPM):
                self.forget()
        elif event == BYE and first != self.port.address[0]:
            for service in self.services:
                self.unfollow(service)
            self.services.clear()
            self.forget()
        elif event == DEL_CLIENT:
            for request in list(self.requests.values()):
                if request.sender == (first, second):
                    self.release(request, tell=False)

    def follow(self, service, watch):
        """Runs watch for as long as the modem offers this service."""
        self.watches[service] = watch
        self.control(NEW_LOOKUP, service)

    async def keep_watching(self, watch):
        """The modem can be too busy to answer in time. Then this starts over."""
        while True:
            try:
                return await watch()
            except OSError as error:
                self.say(f"starts over in {self.PAUSE} seconds: {error}")
            await asyncio.sleep(self.PAUSE)

    def unfollow(self, service):
        if service in self.watchers:
            self.watchers.pop(service).cancel()

    async def client(self, service, told=None):
        for _ in range(100):
            if service in self.services:
                return Client(self.open_port, self.services[service], told)
            await asyncio.sleep(0.1)
        raise OSError(f"the modem does not offer service {service}")

    def forget(self):
        """The modem stopped, so everything it had open is gone."""
        if self.calls or self.path:
            self.say("the modem stopped; its connections are gone")
        for call in self.calls.values():
            self.close_call(call)
        self.calls.clear()
        self.requests.clear()
        if self.path:
            self.path.cancel()
            self.path = None
        self.let_go()

    # Requests from the modem

    def answer(self, data, sender):
        try:
            kind, transaction, message, fields = decode(data)
        except (ValueError, struct.error):
            return
        if kind != REQUEST:
            return
        reply = functools.partial(self.reply, sender, transaction, message)
        try:
            if message == START:
                self.start(sender, fields, reply)
            elif message == STOP:
                self.stop(fields, reply)
            else:
                self.say(f"the modem sent message {message:#x}, which needs no action here")
                reply(0)
        except (ValueError, IndexError, StopIteration, struct.error) as error:
            self.say(f"could not handle message {message:#x}: {error or type(error).__name__}")
            reply(INTERNAL)

    def reply(self, sender, transaction, message, error, *fields):
        result = field(2, "HH", bool(error), error)
        self.send(encode(RESPONSE, transaction, message, result, *fields), sender)

    def start(self, sender, fields, reply):
        wanted = fields.get(1, b"")
        end = 1 + wanted[0]
        name = wanted[1:end].decode("ascii")
        kind, choice, family, profile, _ = struct.unpack_from("<IIIHH", wanted, end)
        original = number(fields.get(0x10))
        subscription = number(fields.get(0x13, bytes(4)))
        family = {0: 4, 1: 6}.get(family)
        self.say(f"the modem asks for {name} (IPv{family}, profile {profile}, kind {kind}/{choice}, "
                 f"SIM {subscription})")
        emergency = kind == EMERGENCY or bool(EMERGENCY_NAMES.search(name))
        if not (emergency or ALLOWED.search(name)) or not family:
            self.say("refused: only connections for calls and texts are opened here")
            return reply(NOT_SUPPORTED)
        name = name or "sos"
        identity = next(free for free in range(1, 256) if free not in self.requests)
        key = name.lower(), family, emergency
        call = self.calls.get(key)
        if not call:
            used = {other.path for other in self.calls.values()}
            path = next(free for free in range(1, MobileData.PATH) if free not in used)
            call = self.calls[key] = Call(key, name, profile, path)
        request = self.requests[identity] = Request(identity, sender, original, subscription, call)
        call.requests.append(request)
        reply(0, field(0x10, "B", identity), field(0x11, "I", original),
              field(0x12, "I", subscription))
        if call.address:
            self.tell(request, call.address)
        elif not call.task:
            call.task = asyncio.create_task(self.connect(call))

    def stop(self, fields, reply):
        request = self.requests.get(number(fields.get(1), 1))
        if not request:
            return reply(UNKNOWN_ID)
        reply(0, field(0x10, "B", 0xFA), field(0x11, "I", number(fields.get(0x10, bytes(4)))))
        self.release(request)

    def tell(self, request, address):
        """Gives the modem the connection's address, or None when it has ended."""
        fields = [field(2, "HH", 0, 0 if address else NETWORK_ENDED),
                  field(1, "B", request.identity), field(0x10, "I", request.original)]
        if address:
            text = address.encode()
            fields.append(field(0x11, f"IB{len(text)}s", ":" in address, len(text), text))
        fields.append(field(0x12, "I", request.subscription))
        self.indications = self.indications % 0xFFFF + 1
        self.send(encode(INDICATION, self.indications, CHANGED, *fields), request.sender)

    def release(self, request, tell=True):
        """Ends one request, and its connection when no other request shares it."""
        if tell:
            self.tell(request, None)
        del self.requests[request.identity]
        call = request.call
        call.requests.remove(request)
        if not call.requests:
            del self.calls[call.key]
            self.close_call(call)
            self.say(f"closed {call}")

    # Connections to the carrier

    async def connect(self, call):
        try:
            await self.prepare_path()
            call.client = client = await self.client(WDS, functools.partial(self.call_news, call))
            await self.bind(client, call.path, call.family)
            wanted = [field(NAME, f"{len(call.name)}s", call.name.encode())]
            if call.emergency:
                # The modem asks for IPv4 and IPv6 at once, and both need the same profile.
                async with self.choosing:
                    call.profile = await self.emergency_profile(client, *wanted) or call.profile
            if 0 < call.profile < 256:
                wanted.append(field(0x31, "B", call.profile))
            await client.connect(call.family, *wanted)
            call.address, _ = await own_address(client, call.family, 0x8100)
        except Exception as error:
            self.say(f"could not open {call}: {error or type(error).__name__}")
            self.end(call)
            return
        self.say(f"opened {call}")
        for request in call.requests:
            self.tell(request, call.address)

    async def emergency_profile(self, client, name):
        """The modem tells the carrier about an emergency if the connection's profile says so.

        Like Android, this takes such a profile, or else makes one.
        """
        try:
            for profile, settings in (await read_profiles(client)).items():
                if any(settings.get(FOR_EMERGENCIES, b"")) and not any(settings.get(SWITCHED_OFF, b"")):
                    self.say(f"profile {profile} is for emergencies")
                    return profile
            made = await client.ask(0x27, field(1, "B", 0), name, field(0x11, "B", BOTH_FAMILIES),
                                    field(FOR_EMERGENCIES, "B", 1))
            self.say(f"made profile {made[1][1]} for emergencies")
            return made[1][1]
        except (Refused, OSError, ValueError, LookupError) as error:
            self.say(f"there is no profile for emergencies: {error or type(error).__name__}")

    async def prepare_path(self):
        if not self.path:
            self.path = asyncio.create_task(self.open_path())
        # One connection can end while another still waits for the path.
        await asyncio.shield(self.path)

    @staticmethod
    async def bind(client, path, family):
        """Ties a client to its number on the data path. It then opens one connection there."""
        await client.suggest(0xAF, field(1, "I", 1))  # the first SIM
        await client.suggest(0x4D, field(1, "B", family))
        await client.ask(0xA2, field(0x10, "II", *ENDPOINT), field(0x11, "B", path),
                         field(0x13, "I", 1))

    async def open_path(self):
        try:
            await self.agree_on_path()
        except Exception:
            self.path = None  # The next request tries again.
            self.let_go()
            raise
        self.say("the data path to the modem is ready")

    async def agree_on_path(self):
        """The modem refuses connections until it knows the path they will use."""
        await self.link.up()
        to_modem, from_modem = self.link.pipes()
        for service in DPM, WDA:
            self.held.append(await self.client(service))
        ports, packets = self.held
        if not await ports.suggest(0x20, field(0x11, "B4I", 1, *ENDPOINT, to_modem, from_modem)):
            self.say("the modem did not open the data port; it may still be open")
        agreed = await packets.ask(
            0x20, field(0x10, "B", 0), field(0x11, "I", RAW_IP), field(0x12, "I", QMAP),
            field(0x13, "I", QMAP_V5), field(0x15, "I", PACKET_COUNT),
            field(0x16, "I", PACKET_BYTES), field(0x17, "II", *ENDPOINT))
        up, down, count = (number(agreed.get(key)) for key in (0x12, 0x13, 0x15))
        if (up, down) != (QMAP, QMAP_V5) or not count:
            raise OSError(f"the modem wants another data format ({up}, {down}, {count})")
        # This modem always answers 63 for the size, whatever it is asked. It does not
        # matter: the phone's end of the path groups the packets, by the limits set here.
        self.link.prepare(PACKET_BYTES, min(count, PACKET_COUNT))

    def call_news(self, call, message, fields):
        if message == CONNECTION_NEWS and call.address and fields.get(1):
            state, changed = fields[1][0], any(fields[1][1:2])
            if state == 1 or changed:
                self.say(f"the carrier {'changed' if changed else 'ended'} {call}")
                self.end(call)

    def end(self, call):
        for request in list(call.requests):
            self.release(request)

    def close_call(self, call):
        if call.task and call.task is not asyncio.current_task():
            call.task.cancel()
        if call.client:
            call.client.close()

    def let_go(self):
        for client in self.held:
            client.close()
        self.held = []

    # News from the modem

    async def watch_calls(self):
        try:
            with contextlib.closing(await self.client(VOICE, self.voice_news)) as client:
                await client.ask(CALL_NEWS, field(0x13, "B", 1))
                await asyncio.Event().wait()  # Keep listening.
        except (Refused, ValueError) as error:
            self.say(f"could not follow the calls, so ringing tones may be missing: {error}")
        finally:
            self.tone.play(False)

    def voice_news(self, message, fields):
        if message == ALL_CALLS:
            self.tone.play(self.needs_tone(fields))

    @staticmethod
    def needs_tone(fields):
        # Each field starts with the number of its entries. An entry of the first is a
        # call's number, its state and five other facts; one of the second is a call's
        # number and who makes the tone.
        calls, tones = (fields.get(key, b"")[1:] for key in (1, 0x12))
        return any((call, TONE_FROM_PHONE) in zip(tones[::2], tones[1::2])
                   for call, state in zip(calls[::7], calls[1::7]) if state == RINGS_THERE)

    async def watch_registration(self):
        """Whether calls and texts work. This is only reported."""
        clients = []
        try:
            settings = await self.client(IMS_SETTINGS)
            clients.append(settings)
            await self.choose_sim(settings, 0x98, 1)
            allowed = await settings.ask(0x90)
            self.say("the modem's settings: calls over LTE "
                     f"{self.switch(allowed.get(0x11))}, texts {self.switch(allowed.get(0x1B))}")
        except (Refused, OSError, ValueError) as error:
            self.say(f"could not read the calling settings: {error}")
        try:
            status = await self.client(IMS_STATUS, self.status_news)
            clients.append(status)
            await self.choose_sim(status, 0x33, 0x10)
            await status.ask(0x22, field(0x10, "B", 1), field(0x11, "B", 1))
            registered = await status.ask(0x20)
            self.registration(registered.get(0x12), registered.get(0x11))
            self.available(await status.ask(0x21))
            await asyncio.Event().wait()  # Keep listening.
        except (Refused, ValueError) as error:
            self.say(f"could not read the calling status: {error}")
        finally:
            for client in clients:
                client.close()

    async def choose_sim(self, client, message, position):
        for sim in 0, 1:
            if await client.suggest(message, field(position, "I", sim)):
                return
        self.say("the modem did not accept a SIM for the calling status")

    @staticmethod
    def switch(value):
        return {None: "not given", b"\0": "off", b"\1": "on"}.get(value, "unclear")

    def status_news(self, message, fields):
        if message == 0x23:
            self.registration(fields.get(0x11), fields.get(0x10))
        elif message == 0x24:
            self.available(fields)

    def registration(self, state, error):
        states = "not registered", "registering", "registered", "registered with limits"
        state = int.from_bytes(state or b"\xff", "little")
        text = states[state] if state < len(states) else "not known"
        error = int.from_bytes(error or b"", "little")
        self.say(f"calling system: {text}" + (f" (error {error})" if error else ""))

    def available(self, fields):
        states = "not available", "limited", "available"
        texts, calls = (int.from_bytes(fields.get(key) or b"", "little") for key in (0x10, 0x11))
        self.say(f"texts over LTE: {states[min(texts, 2)]}; calls over LTE: {states[min(calls, 2)]}")

    def close(self):
        for watcher in self.watchers.values():
            watcher.cancel()
        for request in list(self.requests.values()):
            self.release(request)
        if self.path:
            self.path.cancel()
        self.let_go()
        self.port.close()


def say(text):
    print(f"[{time.clock_gettime(time.CLOCK_BOOTTIME):.1f}] ims: {text}", flush=True)


async def main():
    finished = asyncio.Event()
    for name in signal.SIGTERM, signal.SIGINT:
        asyncio.get_running_loop().add_signal_handler(name, finished.set)
    service = ImsData(Port, Link(), say)
    data = MobileData(service, lambda text: say(f"mobile data: {text}"))
    say("ready for the modem")
    await finished.wait()
    service.close()  # first, because start-modem waits only a few seconds
    await data.close()


if __name__ == "__main__":
    asyncio.run(main())
