"""Tests the internet over the SIM card, with a simulated modem and no network."""
import asyncio
import getpass
import importlib.util
import json
import os
from pathlib import Path
import signal
import stat
import struct
import sys
import tempfile
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "os/oneplus12/modem"))


def load(name):
    spec = importlib.util.spec_from_file_location(name.replace("-", "_"), ROOT / f"scripts/{name}.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


fakes, settings_page = load("test-ims-service"), load("hardware-settings")
ims, field, number = fakes.ims, fakes.field, fakes.number

import mobile_data  # noqa: E402
from qmi import NAS, WDS  # noqa: E402

fakes.SERVICES[NAS] = 0, 17
fakes.NAMES[0, 17] = NAS

IPV4, IPV6 = "10.1.2.3", "2001:db8:1:2::9"
HEADER = "Iface Destination Gateway Flags RefCnt Use Metric Mask MTU Window IRTT\n"
WIFI = "wlan0 00000000 0101A8C0 0003 0 0 600 00000000 0 0 0\n"
MOBILE = "mobile0 00000000 00000000 0001 0 0 700 00000000 0 0 0\n"
NEARBY = "wlan0 0001A8C0 00000000 0001 0 0 600 00FFFFFF 0 0 0\n"


def ip(text):
    if ":" in text:
        return ims.socket.inet_pton(ims.socket.AF_INET6, text)
    return ims.socket.inet_aton(text)[::-1]  # as the modem has them


def serving(registered=1, packets=1, roaming=1):
    """0 means roaming."""
    fields = [field(1, "7B", registered, 1, packets, 2, 1, 8, 0)]
    return fields + ([] if roaming is None else [field(0x10, "B", roaming)])


class FakeTunnel:
    """Stands for the network device and the program behind it."""

    all = []

    def __init__(self):
        self.opened, self.closed, self.ended = None, False, asyncio.Event()
        self.all.append(self)

    async def open(self, *values):
        self.opened = values

    async def wait(self):
        await self.ended.wait()

    def close(self):
        self.closed = True


class MobileDataTests(unittest.IsolatedAsyncioTestCase):
    asked, said = fakes.ImsServiceTests.asked, fakes.ImsServiceTests.said

    async def asyncSetUp(self):
        self.folder = Path(self.enterContext(tempfile.TemporaryDirectory()))
        (self.folder / "proc/net").mkdir(parents=True)
        self.routes()
        self.nmcli = mock.AsyncMock()
        FakeTunnel.all = []
        for target, values in (
                (mobile_data.MobileData, {
                    "memory": f"{self.folder}/state/data.json", "door": f"{self.folder}/door",
                    "user": getpass.getuser(), "SETTLE": 0, "RETRIES": (0.01, 0.02)}),
                (mobile_data.OtherNetworks, {"system": f"{self.folder}/"}),
                (mobile_data, {"nmcli": self.nmcli})):
            self.enterContext(mock.patch.multiple(target, **values))
        self.log = []
        self.modem = fakes.FakeModem()
        self.profiles = {1: ("ims", 0, 0), 2: ("carrier", 0, 0)}
        self.modem.answers |= {
            (NAS, 0x24): lambda fields: serving(),
            (WDS, 0x49): lambda fields: [field(1, "B", 2)],
            (WDS, 0x2A): lambda fields: [fakes.profile_list(self.profiles)],
            (WDS, 0x2B): lambda fields: self.profile(*self.profiles[fields[1][1]]),
            (WDS, 0x20): lambda fields: [field(1, "I", 0x1000 + fields[0x19][0])],
            (WDS, 0x2D): self.settings,
        }
        self.link = fakes.FakeLink(self.modem.steps)
        self.link.name = "rmnet_ipa0"
        self.start()
        await self.settle()
        self.modem.steps.clear()

    def start(self):
        self.modem.ports.clear()  # The first one is the service's own.
        self.service = ims.ImsData(self.modem.open, self.link, self.log.append)
        self.data = mobile_data.MobileData(self.service, self.log.append, FakeTunnel)

    async def asyncTearDown(self):
        await self.data.close()
        self.service.close()

    @staticmethod
    def profile(name, purposes, disabled):
        if name is None:
            return 82,
        return [field(0x14, f"{len(name)}s", name.encode()), field(0x2F, "B", disabled),
                *([field(0xDD, "Q", purposes)] if purposes else [])]

    @staticmethod
    def settings(fields):
        return [field(0x1E, "4s", ip(IPV4)), field(0x15, "4s", ip("10.9.9.1")),
                field(0x16, "4s", ip("10.9.9.2")), field(0x25, "16sB", ip(IPV6), 64),
                field(0x27, "16s", ip("2001:db8::53")), field(0x28, "16s", bytes(16)),
                field(0x29, "I", 1430)]

    async def settle(self, seconds=0.0):
        for _ in range(100):
            await asyncio.sleep(0)
        await asyncio.sleep(seconds)

    async def until(self, state):
        async with asyncio.timeout(5):
            while self.data.state != state:
                await asyncio.sleep(0.001)
        await self.settle()

    def routes(self, *ipv4, ipv6=()):
        (self.folder / "proc/net/route").write_text(HEADER + "".join(ipv4))
        (self.folder / "proc/net/ipv6_route").write_text("".join(
            f"{target:0<32} {size:02x} {'0' * 32} 00 {'0' * 32} 00000400 1 0 00000001 {name}\n"
            for target, size, name in ipv6))
        if hasattr(self, "data"):
            self.data.others.changed()

    async def switch(self, on=True, apn="", state="connected"):
        self.data.switch({"on": on, "apn": apn})
        await self.until(state)

    def network(self, **values):
        self.modem.answers[NAS, 0x24] = lambda fields: serving(**values)
        self.modem.tell(NAS, 0x24, *serving(**values))

    def nmcli_words(self):
        return [call.args for call in self.nmcli.await_args_list]

    def assert_closed(self, families=2):
        """Everything that the last connection had is gone."""
        self.assertTrue(FakeTunnel.all[-1].closed)
        self.assertEqual(self.nmcli_words()[-1], ("connection", "delete", "Mobile data"))
        self.assertEqual(len(self.asked(0x21)), families)
        self.assertFalse(self.connected_ports())

    def connected_ports(self):
        """The conversations about connections that are still open."""
        return [port for port in self.modem.ports[1:] if not port.closed and any(
            address == fakes.SERVICES[WDS] for address in port.used)]

    async def test_is_off_until_somebody_switches_it_on(self):
        self.assertEqual((self.data.state, self.modem.steps), ("off", []))
        self.assertEqual(self.data.wish, {"on": False, "apn": ""})
        self.assertFalse(FakeTunnel.all or self.nmcli.await_args_list)

    async def test_opens_both_kinds_of_addresses(self):
        await self.switch()
        steps = [step for step in self.modem.steps if step not in ((WDS, 0x2A), (WDS, 0x2B), (WDS, 0x49))]
        opening = [(WDS, message) for message in (0xAF, 0x4D, 0xA2, 0x20, 0x2D)]
        self.assertEqual(steps, ["up", (ims.DPM, 0x20), (ims.WDA, 0x20), ("prepare", 16384, 32),
                                 *opening, *opening])
        self.assertEqual(self.asked(0x4D), [{1: b"\4"}, {1: b"\6"}])
        self.assertEqual([one[0x11] for one in self.asked(0xA2)], [b"\x10"] * 2)
        self.assertEqual(self.asked(0x20), [
            {0x31: b"\2", 0x19: bytes((family,)), 0x30: b"\1", 0x35: b"\1"} for family in (4, 6)])
        self.assertEqual(FakeTunnel.all[0].opened, ("rmnet_ipa0", 16, 1430))
        self.assertFalse(FakeTunnel.all[0].closed)
        old, new, up = self.nmcli_words()
        self.assertEqual(old, ("connection", "delete", "Mobile data"))
        self.assertEqual(new, (
            "connection", "add", "save", "no", "type", "tun", "mode", "tun", "ifname", "mobile0",
            "con-name", "Mobile data", "autoconnect", "no", "connection.metered", "yes",
            "ipv4.method", "manual", "ipv4.addresses", IPV4, "ipv4.routes", "0.0.0.0/0",
            "ipv4.dns", "10.9.9.1,10.9.9.2", "ipv4.route-metric", "700",
            "ipv6.method", "manual", "ipv6.addresses", IPV6, "ipv6.routes", "::/0",
            "ipv6.dns", "2001:db8::53", "ipv6.route-metric", "700"))
        self.assertEqual(up, ("connection", "up", "Mobile data", "ifname", "mobile0"))
        self.routes(MOBILE, ipv6=[("", 0, "mobile0"), ("", 0, "lo")])
        await self.settle(0.05)
        self.assertEqual(self.data.state, "connected")

    async def test_addresses_and_networks_are_not_in_the_log(self):
        await self.switch()
        await self.switch(apn="secret.net")
        self.assertTrue(self.said("IPv4 and IPv6, packets up to 1430 bytes"))
        for text in IPV4, IPV6, "10.9.9.1", "carrier", "secret":
            self.assertFalse(self.said(text), text)

    async def test_switching_off_closes_it(self):
        await self.switch()
        await self.switch(on=False, state="off")
        self.assert_closed()
        self.assertEqual([one[1] for one in self.asked(0x21)],
                         [struct.pack("<I", 0x1000 + family) for family in (4, 6)])

    async def test_wifi_comes_first(self):
        self.routes(NEARBY, WIFI)
        await self.switch(state="wifi")
        self.assertEqual(self.modem.count(WDS, 0x20), 0)
        self.routes(NEARBY)  # Wi-Fi without a way to the internet
        await self.until("connected")
        self.routes(ipv6=[("", 0, "wlan0")])
        await self.until("wifi")
        self.assert_closed()
        self.routes(ipv6=[("fe80", 64, "wlan0"), ("", 96, "wlan0"), ("", 0, "lo")])
        await self.until("connected")

    async def test_a_short_wifi_loss_does_not_count(self):
        self.routes(WIFI)
        await self.switch(state="wifi")
        with mock.patch.object(mobile_data.MobileData, "SETTLE", 30):
            self.routes()
            await self.until("connecting")
            await self.settle(0.02)
            self.routes(WIFI)
            await self.until("wifi")
            self.assertEqual(self.modem.count(WDS, 0x20), 0)
            # Without Wi-Fi before, there is nothing to wait for.
            await self.switch(on=False, state="off")
            self.routes()
            await self.switch()

    async def test_never_while_roaming(self):
        self.network(roaming=0)
        await self.settle()
        await self.switch(state="roaming")
        self.network(roaming=None)  # Unclear is as bad.
        await self.settle(0.05)
        self.assertEqual((self.data.state, self.modem.count(WDS, 0x20)), ("roaming", 0))
        self.network()
        await self.until("connected")
        self.network(roaming=0)
        await self.until("roaming")
        self.assert_closed()

    async def test_waits_for_the_network(self):
        for state in {"registered": 0}, {"registered": 2}, {"packets": 2}, {"packets": 0}:
            with self.subTest(state=state):
                self.network(**state)
                await self.settle()
                await self.switch(state="no service")
                self.assertEqual(self.modem.count(WDS, 0x20), 0)
        self.network()
        await self.until("connected")

    async def test_one_kind_of_address_is_enough(self):
        works = self.modem.answers[WDS, 0x20]
        self.modem.answers[WDS, 0x20] = lambda fields: (
            (14, field(0x10, "H", 1), field(0x11, "Hh", 6, 51)) if fields[0x19] == b"\4"
            else works(fields))
        await self.switch()
        words = self.nmcli_words()[1]
        self.assertEqual(words[words.index("ipv4.method"):][:3], ("ipv4.method", "disabled", "ipv6.method"))
        self.assertIn(IPV6, words)
        self.assertEqual(len(self.connected_ports()), 1)  # The refused one is given back.
        await self.switch(on=False, state="off")
        self.assert_closed(families=1)

    async def test_one_kind_works_while_the_other_never_comes(self):
        works = {message: self.modem.answers[WDS, message] for message in (0x20, 0x2D)}
        port = {}

        def start(fields, silent):
            port["family"] = fields[0x19]
            return None if silent and fields[0x19] == b"\6" else works[0x20](fields)

        def address(fields):
            return works[0x2D](fields) if port["family"] == b"\4" else []
        self.data.PATIENCE = 0.05
        for silent in False, True:  # It has no address, or does not even start.
            with self.subTest(silent=silent):
                self.modem.asked.clear()
                self.modem.answers |= {(WDS, 0x20): lambda fields: start(fields, silent), (WDS, 0x2D): address}
                await self.switch()
                words = self.nmcli_words()[-2]
                self.assertIn(IPV4, words)
                self.assertEqual(words[words.index("ipv6.method"):][:2], ("ipv6.method", "disabled"))
                # The other one is given back at once.
                self.assertEqual(len(self.connected_ports()), 1)
                self.assertEqual(self.asked(0x21), [] if silent else [{1: field(1, "I", 0x1006)[3:]}])
                await self.switch(on=False, state="off")
                self.assertFalse(self.connected_ports())

    async def test_a_refusal_is_explained_and_tried_again(self):
        works = self.modem.answers[WDS, 0x20]
        self.modem.answers[WDS, 0x20] = lambda fields: (
            14, field(0x10, "H", 1), field(0x11, "Hh", 6, 33))
        await self.switch(state="failed")
        self.assertRegex(self.data.problem, "The carrier gave no connection: .* details 6/33")
        self.assertFalse(self.connected_ports())
        await self.until("connecting")
        await self.until("failed")
        self.modem.answers[WDS, 0x20] = works
        await self.until("connected")
        self.assertEqual(self.data.problem, "")

    async def test_the_carrier_ends_it(self):
        for state in (1, 0), (2, 1):
            with self.subTest(state=state):
                await self.switch()
                self.modem.tell(WDS, 0x22, field(1, "BB", 2, 0))
                await self.settle(0.05)
                self.assertEqual(self.data.state, "connected")
                count = len(FakeTunnel.all)
                self.modem.tell(WDS, 0x22, field(1, "BB", *state))
                await self.until("failed")
                self.assertTrue(FakeTunnel.all[-1].closed)
                await self.until("connected")
                self.assertEqual(len(FakeTunnel.all), count + 1)

    async def test_the_tunnel_ends(self):
        await self.switch()
        FakeTunnel.all[0].ended.set()
        await self.until("failed")
        await self.until("connected")
        self.assertEqual([one.closed for one in FakeTunnel.all], [True, False])

    async def test_a_problem_with_the_network_manager(self):
        self.nmcli.side_effect = OSError("NetworkManager is not running.")
        await self.switch(state="failed")
        self.assertEqual(self.data.problem, "NetworkManager is not running.")
        self.assertTrue(FakeTunnel.all[0].closed)
        self.assertEqual(len(self.asked(0x21)), 2)
        self.nmcli.side_effect = None
        await self.until("connected")

    async def test_works_again_after_the_modem_restarted(self):
        await self.switch()
        self.modem.stop()
        await self.until("no service")
        self.assertTrue(FakeTunnel.all[-1].closed)
        self.assertEqual(self.connected_ports(), [])
        self.modem.restart()
        await self.until("connected")
        self.assertEqual(self.modem.steps.count("up"), 2)

    async def test_the_modem_stops_while_it_connects(self):
        self.modem.answers[ims.WDA, 0x20] = lambda fields: None
        self.data.switch({"on": True, "apn": ""})
        await self.settle(0.01)
        self.modem.stop()
        await self.until("no service")
        del self.modem.answers[ims.WDA, 0x20]
        self.modem.answers |= {(ims.WDA, 0x20): fakes.FakeModem().answers[ims.WDA, 0x20]}
        self.modem.restart()
        await self.until("connected")

    async def test_a_modem_without_news_about_the_network(self):
        self.modem.stop()
        self.modem.answers[NAS, 0x03] = lambda fields: (94,)
        self.modem.restart()
        await self.switch(state="no service")
        self.assertTrue(self.said("could not follow the mobile network"))

    async def test_a_modem_that_does_not_know_the_network_yet(self):
        for news in True, False:
            with self.subTest(news=news), mock.patch.object(
                    mobile_data.MobileData, "ASK_AGAIN", 60 if news else 0.01):
                self.modem.stop()
                self.modem.answers[NAS, 0x24] = lambda fields: (74,)
                self.modem.restart()
                await self.switch(state="no service")
                await self.settle(0.05)
                self.assertEqual(len([line for line in self.log if "cannot tell" in line]), 1)
                self.log.clear()
                if news:
                    self.network()
                else:
                    self.modem.answers[NAS, 0x24] = lambda fields: serving()
                await self.until("connected")
                await self.switch(on=False, state="off")

    async def test_a_modem_that_was_too_busy_to_tell_about_the_network(self):
        self.modem.stop()

        def busy(fields):
            self.modem.answers[NAS, 0x24] = lambda fields: serving()
            raise TimeoutError("no answer to message 0x24")
        self.modem.answers[NAS, 0x24] = busy
        with mock.patch.object(ims.ImsData, "PAUSE", 0.01):
            self.modem.restart()
            await self.switch()

    async def test_calls_and_data_do_not_disturb_each_other(self):
        self.modem.start(family=0)
        await self.switch()
        self.modem.start("sos")
        await self.settle()
        self.assertEqual({one[0x11] for one in self.asked(0xA2)}, {b"\1", b"\2", b"\x10"})
        self.assertEqual(self.modem.steps.count("up"), 1)
        await self.switch(on=False, state="off")
        self.assertEqual(len(self.service.calls), 2)
        self.assertEqual(len(self.connected_ports()), 2)

    async def test_finds_the_profile_for_the_internet(self):
        internet, for_calls = 1, 2
        for name, profiles, usual, choice in (
                ("the usual one", {1: ("a", 0, 0), 2: ("b", 0, 0)}, 2, 2),
                ("the usual one is for calls", {1: ("IMS", 0, 0), 3: ("b", 0, 0)}, 1, 3),
                ("the usual one is off", {1: ("a", 0, 1), 3: ("b", 0, 0)}, 1, 3),
                ("no usual one", {1: ("vzwadmin", 0, 0), 4: ("b", 0, 0)}, None, 4),
                ("one says it is", {1: ("a", 0, 0), 5: ("b", internet, 0)}, None, 5),
                ("one says it is not", {1: ("a", for_calls, 0), 5: ("b", 0, 0)}, 1, 5),
                ("several purposes", {1: ("a", internet | for_calls, 0)}, 1, 1),
                ("without a name", {1: ("", 0, 0), 2: ("b", 0, 0)}, None, 2),
                ("only without a name", {1: ("sos", 0, 0), 2: ("", 0, 0)}, None, 2),
                ("one cannot be read", {1: (None, 0, 0), 2: ("b", 0, 0)}, 1, 2)):
            with self.subTest(name):
                self.profiles = profiles
                self.modem.answers[WDS, 0x49] = lambda fields: [field(1, "B", usual)] if usual else (82,)
                await self.switch()
                self.assertEqual(self.asked(0x20)[-1][0x31], bytes((choice,)))
                await self.switch(on=False, state="off")

    async def test_no_profile_for_the_internet(self):
        for profiles in {}, {1: ("ims", 0, 0), 2: ("mms", 0, 0)}:
            self.profiles = profiles
            await self.switch(state="failed")
            self.assertIn("Enter its APN", self.data.problem)
            await self.switch(on=False, state="off")
        await self.switch(apn="my.apn-1")
        self.assertEqual(self.asked(0x20)[-1][0x14], b"my.apn-1")
        self.assertNotIn(0x31, self.asked(0x20)[-1])

    async def test_waits_for_an_address(self):
        works, calls = self.modem.answers[WDS, 0x2D], []
        self.modem.answers[WDS, 0x2D] = lambda fields: calls.append(1) or (
            [field(0x1E, "I", 0)] if len(calls) < 3 else works(fields))
        with mock.patch.object(mobile_data.asyncio, "sleep", mock.AsyncMock()):
            self.assertEqual(await self.data.read_settings(await self.service.client(WDS), 4),
                             (IPV4, ["10.9.9.1", "10.9.9.2"], 1430))
            self.modem.answers[WDS, 0x2D] = lambda fields: []
            with self.assertRaisesRegex(OSError, "no IPv6 address"):
                await self.data.read_settings(await self.service.client(WDS), 6)

    async def test_the_size_of_packets(self):
        for told, used in (None, 1400), (0, 1400), (9000, 1500), (500, 1280), (1358, 1358):
            self.modem.answers[WDS, 0x2D] = lambda fields: [field(0x25, "16sB", ip(IPV6), 64)] + (
                [] if told is None else [field(0x29, "I", told)])
            self.assertEqual(await self.data.read_settings(await self.service.client(WDS), 6),
                             (IPV6, [], used))

    async def test_the_wish_is_remembered(self):
        await self.switch(apn="a.b")
        await self.data.close()
        self.service.close()
        self.start()
        await self.until("connected")
        self.assertEqual(self.data.wish, {"on": True, "apn": "a.b"})
        await self.switch(on=False, state="off")
        self.assertEqual(json.loads(Path(self.data.memory).read_text()), {"on": False, "apn": ""})

    async def test_damaged_settings_mean_off(self):
        memory = Path(self.data.memory)
        memory.parent.mkdir()
        for text in "", "[]", "{", '{"on": 1, "apn": ""}', '{"on": true}', '{"on": true, "apn": "a b"}':
            with self.subTest(text):
                await self.data.close()
                self.service.close()
                memory.write_text(text)
                self.log.clear()
                self.start()
                await self.settle(0.02)
                self.assertEqual((self.data.state, self.data.wish["on"]), ("off", False))
                self.assertTrue(self.said("settings are damaged"))

    async def test_the_end_of_this_program_ends_everything(self):
        await self.switch()
        await self.data.close()
        self.assert_closed()
        self.assertTrue(self.data.others.news._closed)
        self.assertFalse(Path(self.data.door).exists())
        # Also when it was just connecting.
        self.start()
        self.modem.answers[WDS, 0x20] = lambda fields: None
        await self.settle(0.02)
        self.assertTrue(self.connected_ports())
        await self.data.close()
        self.assertFalse(self.connected_ports())

    async def test_calls_end_before_slow_mobile_data(self):
        """start-modem waits only a few seconds for this program to end."""
        await self.asyncTearDown()
        self.modem.ports.clear()
        test = self

        class Data(mobile_data.MobileData):
            def __init__(self, *values):
                super().__init__(*values, FakeTunnel)
                test.data = self

        with mock.patch.multiple(ims, Port=self.modem.open, Link=lambda: self.link, MobileData=Data,
                                 say=self.log.append):
            program = asyncio.create_task(ims.main())
            await self.settle()
            self.modem.start()
            await self.switch()
            self.assertEqual(len(self.connected_ports()), 3)
            answer = asyncio.Event()

            async def slow(*words):
                await answer.wait()

            self.nmcli.side_effect = slow
            os.kill(os.getpid(), signal.SIGTERM)
            await self.settle(0.02)
            self.assertTrue(self.said("closed ims (IPv6)"))
            self.assertFalse(program.done())
            answer.set()
            await asyncio.wait_for(program, 5)
        self.assert_closed(families=3)
        self.assertTrue(self.modem.ports[0].closed)

    # The door for the Settings page

    async def knock(self):
        reader, writer = await asyncio.open_unix_connection(self.data.door)

        async def close():
            writer.close()
        self.addAsyncCleanup(close)
        return reader, writer

    async def news(self, reader):
        async with asyncio.timeout(5):
            return json.loads(await reader.readline())

    async def test_only_the_phones_user_may_switch_it(self):
        found = os.stat(self.data.door)
        self.assertEqual((stat.S_IMODE(found.st_mode), found.st_uid), (0o600, os.getuid()))

    async def test_switches_and_tells_everybody(self):
        reader, writer = await self.knock()
        other, _ = await self.knock()
        off = {"on": False, "apn": "", "state": "off", "problem": ""}
        self.assertEqual([await self.news(one) for one in (reader, other)], [off, off])
        writer.write(b'{"on": true, "apn": "a.b"}\n')
        # The one that wished it also gets an answer.
        for one, states in (reader, "connecting connecting connected"), (other, "connecting connected"):
            for state in states.split():
                self.assertEqual(await self.news(one), {
                    "on": True, "apn": "a.b", "state": state, "problem": ""})
        writer.write(b'{"on": true, "apn": "a.b"}\n')
        self.assertEqual((await self.news(reader))["state"], "connected")
        writer.write(b'{"on": false, "apn": "a.b"}\n')
        self.assertEqual((await self.news(other))["state"], "off")

    async def test_works_with_the_settings_page(self):
        with mock.patch.object(settings_page, "MOBILE_DATA", self.data.door):
            async def ask(action, apn=""):
                try:
                    return await asyncio.to_thread(settings_page.mobile_data, action == "data-on", apn)
                except RuntimeError as error:
                    return str(error)
            self.assertEqual(await ask("data-on"), "Mobile data is on.")
            self.assertEqual(await ask("data-on"), "Mobile data is on.")
            self.assertIn("Its APN is a.b.", await ask("data-on", "a.b"))
            self.assertEqual(self.data.wish, {"on": True, "apn": "a.b"})
            self.assertEqual(await ask("data-off"), "Mobile data is off.")
            self.assertEqual(self.data.wish, {"on": False, "apn": "a.b"})
            self.routes(WIFI)
            self.assertIn("is ready", await ask("data-on", "auto"))
            self.assertEqual(self.data.wish, {"on": True, "apn": ""})
            self.network(roaming=0)
            await self.until("roaming")
            self.assertIn("is roaming", await ask("data-on"))
            self.network(registered=0)
            await self.until("no service")
            self.assertIn("waits for the mobile network", await ask("data-on"))
            self.routes()
            self.modem.answers[WDS, 0x20] = lambda fields: (14,)
            self.network()
            await self.until("failed")
            with mock.patch.object(mobile_data.MobileData, "RETRIES", (60,)):
                self.assertRegex(await ask("data-on"), "^Mobile data does not work: The carrier gave no")
            await self.data.close()
            self.assertIn("modem is not running", await ask("data-on"))

    async def test_nonsense_changes_nothing(self):
        for line in (b"\n", b"on\n", b"[true]\n", b'{"on": "yes", "apn": ""}\n', b'{"on": true}\n',
                     b'{"on": true, "apn": "a;b"}\n', b'{"on": true, "apn": 5}\n', b"\xff\n",
                     b'{"on": true, "apn": "' + b"a" * 101 + b'"}\n', b"x" * 100_000):
            with self.subTest(line[:40]):
                reader, writer = await self.knock()
                await self.news(reader)
                writer.write(line)
                async with asyncio.timeout(5):
                    self.assertEqual(await reader.readline(), b"")
                self.assertEqual(self.data.state, "off")
        self.assertFalse(Path(self.data.memory).exists())

    async def test_the_same_wish_changes_nothing(self):
        await self.switch()
        await self.switch()
        self.assertEqual(len(FakeTunnel.all), 1)
        await self.switch(apn="other")
        await self.settle(0.05)
        self.assertEqual([one.closed for one in FakeTunnel.all], [True, False])

    async def test_the_same_wish_does_not_wait_after_a_failure(self):
        works = self.modem.answers[WDS, 0x20]
        self.modem.answers[WDS, 0x20] = lambda fields: (14,)
        with mock.patch.object(mobile_data.MobileData, "RETRIES", (60,)):
            await self.switch(state="failed")
            self.modem.answers[WDS, 0x20] = works
            await self.switch()

    async def test_retries_take_longer_each_time(self):
        works, attempts = self.modem.answers[WDS, 0x20], []
        # The seventh one works, and then the carrier ends that connection.
        self.modem.answers[WDS, 0x20] = lambda fields: attempts.append(1) or (
            works(fields) if len(attempts) in (13, 14) else (14,))
        waits = []
        sleep = asyncio.sleep

        async def note(seconds):
            waits.append(seconds)
            await sleep(0.0001 if len(waits) < 10 else 60)
        with (mock.patch.object(mobile_data.MobileData, "RETRIES", (5, 15, 60, 300)),
              mock.patch.object(mobile_data.asyncio, "sleep", note)):
            self.data.switch({"on": True, "apn": ""})
            async with asyncio.timeout(5):
                while self.data.state != "connected":
                    await sleep(0.001)
                self.assertEqual(waits, [0, 5, 15, 60, 300, 300, 300])
                self.modem.tell(WDS, 0x22, field(1, "BB", 1, 0))
                while len(waits) < 10:
                    await sleep(0.001)
            await self.data.close()
        self.assertEqual(waits[7:9], [5, 15])

    async def test_a_door_that_cannot_open_does_no_harm(self):
        await self.data.close()
        with mock.patch.object(mobile_data.MobileData, "user", "nobody-of-this-name"):
            self.data = mobile_data.MobileData(self.service, self.log.append, FakeTunnel)
            await self.settle(0.02)
        self.assertTrue(self.said("cannot be used"))
        self.modem.start()
        await self.settle()
        self.assertTrue(self.said("opened ims (IPv6)"))


class NetworkManagerTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.folder = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.enterContext(mock.patch.dict(os.environ, {"PATH": f"{self.folder}:{os.environ['PATH']}"}))

    def program(self, text):
        path = self.folder / "nmcli"
        path.write_text(f"#!/bin/sh\n{text}\n")
        path.chmod(0o755)

    async def test_passes_each_word(self):
        self.program(f'printf "%s|" "$@" "$LC_ALL" > {self.folder}/words')
        await mobile_data.nmcli("connection", "up", "Mobile data")
        self.assertEqual((self.folder / "words").read_text(), "connection|up|Mobile data|C|")

    async def test_gives_the_reason_of_a_failure(self):
        self.program("echo 'Error: no.' >&2; exit 4")
        with self.assertRaisesRegex(OSError, "^Error: no.$"):
            await mobile_data.nmcli("general")
        self.program("exit 1")
        with self.assertRaisesRegex(OSError, "nmcli failed"):
            await mobile_data.nmcli("general")

    async def test_does_not_wait_for_ever(self):
        self.program(f"echo $$ > {self.folder}/pid; exec sleep 60")
        task = asyncio.create_task(mobile_data.nmcli("general"))
        async with asyncio.timeout(5):
            while not (self.folder / "pid").exists() or not (self.folder / "pid").read_text():
                await asyncio.sleep(0.01)
        task.cancel()
        await asyncio.wait({task})
        pid = int((self.folder / "pid").read_text())
        async with asyncio.timeout(5):
            while Path(f"/proc/{pid}").exists() and "Z" not in Path(f"/proc/{pid}/stat").read_text():
                await asyncio.sleep(0.01)


if __name__ == "__main__":
    unittest.main()
