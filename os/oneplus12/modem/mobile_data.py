"""The internet over the SIM card of the OnePlus 12.

It can cost money. So it is off until somebody switches it on, it stays closed while
there is Wi-Fi, and it is never used while roaming.

ims-service.py runs this, because one program has to own the data path to the modem.
data-path moves the packets between the modem and a tunnel. NetworkManager treats that
tunnel like any other network, so apps know when they are online.

The Settings page switches it over a socket that only the phone's user may use. Each
side sends lines of JSON: what is wanted, and after that and every change, how it goes.
    {"on": true, "apn": ""}
    {"on": true, "apn": "", "state": "connected", "problem": ""}
The states are off, no service, roaming, wifi, connecting, connected and failed. An
empty APN leaves the choice to the modem.
"""
import asyncio
import contextlib
import fcntl
import json
import os
import pwd
import re
import socket
import struct

import qmi
from qmi import CONNECTION_NEWS, NAS, WDS, Refused, address, field, number

NAME = "mobile0"  # tabula-network.conf lets NetworkManager use it.
PROFILE = "Mobile data"
SERVING_NETWORK = 0x24
# Networks of a carrier that do not lead to the internet
RESERVED = re.compile(r"ims|sos|emerg|admin|mms|supl|xcap", re.IGNORECASE)
FOR_INTERNET = 1  # the purposes of a profile are bits


async def nmcli(*words):
    process = await asyncio.create_subprocess_exec(
        "nmcli", *words, env={**os.environ, "LC_ALL": "C"}, stdin=asyncio.subprocess.DEVNULL,
        stdout=asyncio.subprocess.DEVNULL, stderr=asyncio.subprocess.PIPE)
    try:
        async with asyncio.timeout(30):
            _, problem = await process.communicate()
    finally:
        if process.returncode is None:
            process.kill()
    if process.returncode:
        raise OSError(problem.decode(errors="replace").strip() or "nmcli failed")


class OtherNetworks:
    """Notices whether Wi-Fi, or anything else but the SIM, leads to the internet."""

    system = "/"
    IPV4_ROUTES, IPV6_ROUTES = 0x40, 0x400

    def __init__(self, changed):
        self.changed = changed
        self.loop = asyncio.get_running_loop()
        self.news = socket.socket(socket.AF_NETLINK, socket.SOCK_RAW, socket.NETLINK_ROUTE)
        self.news.bind((0, self.IPV4_ROUTES | self.IPV6_ROUTES))
        self.loop.add_reader(self.news, self.read)

    def read(self):
        # An error means that there was too much news. Looking again helps then too.
        with contextlib.suppress(OSError):
            self.news.recv(65536, socket.MSG_DONTWAIT)
        self.changed()

    def routes(self, name):
        with contextlib.suppress(FileNotFoundError), open(f"{self.system}proc/net/{name}") as file:
            return [line.split() for line in file]
        return []  # The kernel has no IPv6.

    def lead_out(self):
        return any(route[1] == route[7] == 8 * "0" and route[0] != NAME
                   for route in self.routes("route")) or any(
            route[0] == 32 * "0" and route[1] == "00" and route[9] not in ("lo", NAME)
            for route in self.routes("ipv6_route"))

    def close(self):
        self.loop.remove_reader(self.news)
        self.news.close()


class Tunnel:
    """The phone's end of the connection, a network device that is there while this is open."""

    program = os.path.join(os.path.dirname(os.path.realpath(__file__)), "data-path")
    PACKETS_WITH_HEADERS = 0xF9
    ANY_BUFFER = 33  # SO_RCVBUFFORCE
    SET_NAME, SET_MTU = 0x400454CA, 0x8922
    PLAIN_IP = 0x1001  # IFF_TUN and IFF_NO_PI

    def __init__(self):
        self.process = None

    async def open(self, modem, connection, mtu):
        with open("/proc/sys/net/ipv4/ip_local_port_range") as file:
            first_port = file.read().split()[0]
        with (socket.socket(socket.AF_PACKET, socket.SOCK_RAW) as packets,
              open("/dev/net/tun", "r+b", buffering=0) as tunnel):
            # Each group of packets takes 32 kB, and a fast network sends many at once.
            packets.setsockopt(socket.SOL_SOCKET, self.ANY_BUFFER, 1 << 23)
            packets.bind((modem, self.PACKETS_WITH_HEADERS))
            fcntl.ioctl(tunnel, self.SET_NAME,
                        struct.pack("16sH22x", NAME.encode(), self.PLAIN_IP))
            fcntl.ioctl(packets, self.SET_MTU, struct.pack("16si20x", NAME.encode(), mtu))
            files = packets.fileno(), tunnel.fileno()
            # It reads what strangers send, so it gets no rights but these two files.
            nobody = pwd.getpwnam("nobody")
            self.process = await asyncio.create_subprocess_exec(
                self.program, *map(str, files), str(connection), first_port, pass_fds=files,
                user=nobody.pw_uid, group=nobody.pw_gid, extra_groups=[],
                stdin=asyncio.subprocess.DEVNULL)

    async def wait(self):
        await self.process.wait()

    def close(self):
        if self.process and self.process.returncode is None:
            self.process.kill()


class MobileData:
    """Keeps the connection open whenever it is wanted and allowed."""

    memory = "/var/lib/tabula-modem/mobile-data.json"
    door = "/run/tabula-data"
    user = "mobile"
    PATH = 16  # its number on the data path. Calls and texts have those below.
    SETTLE = 3  # seconds after the loss of Wi-Fi, because it can come back at once
    PATIENCE = 15  # seconds for the second kind of address, once the first one works
    ASK_AGAIN = 10  # seconds after the modem could not tell about the network
    RETRIES = 5, 15, 60, 300

    def __init__(self, modem, say, tunnel=Tunnel):
        self.modem, self.say, self.tunnel = modem, say, tunnel
        self.wish = {"on": False, "apn": ""}
        self.registered = self.roaming = False
        self.state, self.problem = "off", ""
        self.attempt = None
        self.again = False
        self.news = asyncio.Event()
        self.listeners = set()
        self.others = OtherNetworks(self.news.set)
        self.task = asyncio.create_task(self.run())
        modem.follow(NAS, self.watch_network)

    async def run(self):
        server = None
        try:
            self.recall()
            owner = pwd.getpwnam(self.user)
            server = await asyncio.start_unix_server(self.talk, self.door)
            os.chmod(self.door, 0o600)
            os.chown(self.door, owner.pw_uid, owner.pw_gid)
            while True:
                self.news.clear()
                obstacle = self.obstacle()
                if obstacle or self.again:
                    self.again = False
                    await self.stop_trying()
                if obstacle:
                    self.show(obstacle)
                elif not self.attempt or self.attempt.done():
                    self.attempt = asyncio.create_task(self.keep_connected())
                await self.news.wait()
        except Exception as error:
            self.say(f"cannot be used: {error}")
        finally:
            if server:
                server.close()
                with contextlib.suppress(FileNotFoundError):
                    os.unlink(self.door)
            for writer in self.listeners:
                writer.close()
            self.others.close()
            await self.stop_trying()

    async def close(self):
        self.task.cancel()
        await asyncio.wait({self.task})

    def obstacle(self):
        """Why there should be no connection now, or None."""
        if not self.wish["on"]:
            return "off"
        if not self.registered:
            return "no service"
        if self.roaming:
            return "roaming"
        return "wifi" if self.others.lead_out() else None

    # The person's wish

    def recall(self):
        try:
            with open(self.memory) as file:
                self.wish = self.check(json.load(file))
        except FileNotFoundError:
            pass
        except (OSError, ValueError) as error:
            self.say(f"stays off, because its settings are damaged: {error}")

    @staticmethod
    def check(wish):
        if not isinstance(wish, dict) or not isinstance(wish.get("on"), bool) or not (
                isinstance(wish.get("apn"), str) and re.fullmatch(r"[\w.-]{0,100}", wish["apn"], re.ASCII)):
            raise ValueError("this is not a wish for mobile data")
        return {"on": wish["on"], "apn": wish["apn"]}

    def switch(self, wish):
        if wish == self.wish and self.state != "failed":
            return
        os.makedirs(os.path.dirname(self.memory), exist_ok=True)
        with open(f"{self.memory}.new", "w") as file:
            json.dump(wish, file)
        os.replace(f"{self.memory}.new", self.memory)
        self.wish = wish
        self.again = True
        self.show("connecting" if wish["on"] else "off")
        self.news.set()

    async def talk(self, reader, writer):
        self.listeners.add(writer)
        self.tell(writer)
        try:
            while line := await reader.readline():
                self.switch(self.check(json.loads(line)))
                self.tell(writer)
        except (OSError, ValueError) as error:
            self.say(f"could not follow a wish: {error}")
        finally:
            self.listeners.discard(writer)
            writer.close()

    def tell(self, writer):
        news = {**self.wish, "state": self.state, "problem": self.problem}
        writer.write(json.dumps(news).encode() + b"\n")

    def show(self, state, problem=""):
        if (state, problem) == (self.state, self.problem):
            return
        self.state, self.problem = state, problem
        self.say(state + (f": {problem}" if problem else ""))
        for writer in self.listeners:
            self.tell(writer)

    # The mobile network

    async def watch_network(self):
        changed = asyncio.Event()
        problem = None
        try:
            with contextlib.closing(
                    await self.modem.client(NAS, lambda message, fields: changed.set())) as client:
                await client.ask(0x03, field(0x13, "B", 1))
                while True:
                    changed.clear()
                    before, problem, fields = problem, None, {}
                    try:
                        fields = await client.ask(SERVING_NETWORK)
                    except Refused as error:
                        # Right after its start, the modem does not know the network yet.
                        problem = str(error)
                        if problem != before:
                            self.say(f"the modem cannot tell about the network yet: {problem}")
                    self.look_at_network(fields)
                    with contextlib.suppress(TimeoutError):
                        async with asyncio.timeout(self.ASK_AGAIN if problem else None):
                            await changed.wait()
        except (Refused, ValueError) as error:
            self.say(f"could not follow the mobile network: {error}")
        finally:
            self.registered = False
            self.news.set()

    def look_at_network(self, fields):
        """The phone has to be registered, and also for packets. Unclear means roaming."""
        registered, _, packets = fields.get(1, b"").ljust(3, b"\0")[:3]
        self.registered = registered == packets == 1
        self.roaming = fields.get(0x10) != b"\1"
        self.news.set()

    # The connection

    async def stop_trying(self):
        if self.attempt:
            self.attempt.cancel()
            await asyncio.wait({self.attempt})
            self.attempt = None

    async def keep_connected(self):
        failures = 0
        pause = self.SETTLE if self.state == "wifi" else 0
        self.show("connecting")
        await asyncio.sleep(pause)
        while True:
            problem = ""
            try:
                async with self.connection() as lost:
                    self.show("connected")
                    failures = 0
                    await lost.wait()
            except Exception as error:
                problem = str(error) or type(error).__name__
            self.show("failed", problem or "The connection ended.")
            await asyncio.sleep(self.RETRIES[min(failures, len(self.RETRIES) - 1)])
            failures += 1
            self.show("connecting")

    @contextlib.asynccontextmanager
    async def connection(self):
        """The internet, while this lasts. It gives an event for when it is lost."""
        lost = asyncio.Event()
        clients, settings, problems, network = [], {}, [], None
        tunnel = self.tunnel()
        guard = None

        def news(message, fields):
            state = fields.get(1, b"") if message == CONNECTION_NEWS else b""
            if state[:1] == b"\1" or any(state[1:2]):  # It ended, or has a new address.
                lost.set()

        async def watch_tunnel():
            await tunnel.wait()
            lost.set()

        try:
            await self.modem.prepare_path()
            for family in 4, 6:
                client = await self.modem.client(WDS)
                clients.append(client)
                await self.modem.bind(client, self.PATH, family)
                network = network or await self.choose_network(client)
                try:
                    # Many carriers offer only one of the two. Some never say so.
                    async with asyncio.timeout(self.PATIENCE if settings else None):
                        await client.connect(family, network)
                        client.told = news
                        settings[family] = await self.read_settings(client, family)
                except (Refused, OSError, ValueError) as error:
                    problems.append(str(error))
                    clients.remove(client)
                    client.close()
            if not settings:
                raise OSError("The carrier gave no connection: " + "; ".join(dict.fromkeys(problems)))
            mtu = min(mtu for _, _, mtu in settings.values())
            await tunnel.open(self.modem.link.name, self.PATH, mtu)
            guard = asyncio.create_task(watch_tunnel())
            await self.join(settings)
            self.say("IPv" + " and IPv".join(map(str, settings)) + f", packets up to {mtu} bytes")
            yield lost
        finally:
            tunnel.close()
            for client in clients:
                client.close()
            if guard:
                guard.cancel()
                await self.leave()  # last, because it takes time and can be interrupted

    async def choose_network(self, client):
        """The field that names the carrier's network for the internet.

        The modem has a profile for each network, but the order differs by carrier. Only
        some modems tell what a profile is for.
        """
        if self.wish["apn"]:
            return field(qmi.NAME, f"{len(self.wish['apn'])}s", self.wish["apn"].encode())
        usual = 0
        with contextlib.suppress(Refused, ValueError):
            usual = number((await client.ask(0x49, field(1, "BB", 0, 0))).get(1), 1)
        profiles, found = await qmi.read_profiles(client), []
        for profile, settings in profiles.items():
            name = settings.get(qmi.NAME, b"").decode(errors="replace")
            purposes = number(settings.get(qmi.PURPOSES, bytes(8)), 8)
            if not any(settings.get(qmi.SWITCHED_OFF, b"")) and not RESERVED.search(name) and (
                    not purposes or purposes & FOR_INTERNET):
                found.append((profile != usual, not purposes, not name, profile))
        if not found:
            raise OSError("The modem does not know the carrier's network for the internet. "
                          "Enter its APN in Settings.")
        profile = min(found)[-1]
        self.say(f"uses profile {profile} of {len(profiles)} (usual one: {usual})")
        return field(0x31, "B", profile)

    async def read_settings(self, client, family):
        own, found = await qmi.own_address(client, family, 0xA110)
        keys, size = ((0x15, 0x16), 4) if family == 4 else ((0x27, 0x28), 16)
        servers = [address(found[key][:size]) for key in keys if any(found.get(key, b"")[:size])]
        mtu = number(found.get(0x29, bytes(4)))
        return own, servers, max(1280, min(mtu or 1400, 1500))

    async def join(self, settings):
        words = []
        for family, everywhere in (4, "0.0.0.0/0"), (6, "::/0"):
            own, servers, _ = settings.get(family, (None, (), 0))
            values = {"method": "manual", "addresses": own, "routes": everywhere,
                      "dns": ",".join(servers), "route-metric": "700"}  # Wi-Fi has 600.
            for name, value in values.items() if own else [("method", "disabled")]:
                words += f"ipv{family}.{name}", value
        await self.leave()  # what an earlier run may have left
        await nmcli("connection", "add", "save", "no", "type", "tun", "mode", "tun",
                    "ifname", NAME, "con-name", PROFILE, "autoconnect", "no",
                    "connection.metered", "yes", *words)
        await nmcli("connection", "up", PROFILE, "ifname", NAME)

    async def leave(self):
        with contextlib.suppress(OSError):
            await nmcli("connection", "delete", PROFILE)
