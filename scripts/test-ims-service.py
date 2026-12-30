import asyncio
import ctypes
import importlib.util
from pathlib import Path
import socket
import struct
import sys
import tempfile
import unittest
from unittest import mock

SCRIPT = Path(__file__).resolve().parents[1] / "os/oneplus12/modem/ims-service.py"
sys.path.insert(0, str(SCRIPT.parent))
SPEC = importlib.util.spec_from_file_location("ims_service", SCRIPT)
ims = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(ims)
field, number = ims.field, ims.number

PHONE, MODEM = 1, 0
CALLER = MODEM, 77  # the modem's calling system
ADDRESS = "2001:db8:1:2::9"
SERVICES = {ims.WDS: (0, 11), ims.WDA: (0, 12), ims.DPM: (0, 13),
            ims.IMS_SETTINGS: (0, 14), ims.IMS_STATUS: (0, 15), ims.VOICE: (0, 16)}
NAMES = {address: service for service, address in SERVICES.items()}


def profile_list(numbers):
    """How the modem names its profiles."""
    numbers = list(numbers)
    return field(1, f"B{3 * len(numbers)}s", len(numbers), b"".join(bytes((0, one, 0)) for one in numbers))


class FakePort:
    def __init__(self, network, receive):
        self.network, self.receive = network, receive
        self.address = PHONE, 100 + len(network.ports)
        self.used = set()  # the addresses it sent to
        self.closed = False
        network.ports.append(self)

    def send(self, data, address):
        assert not self.closed, "used after it was closed"
        self.used.add(tuple(address))
        self.network.deliver(self, data, tuple(address))

    def close(self):
        self.closed = True


class FakeModem:
    """The message network, the name directory and a modem that agrees to everything."""

    def __init__(self):
        self.ports, self.asked, self.inbox, self.steps = [], [], [], []
        self.published = None
        self.wanted = []
        self.running = True
        self.answers = {
            # The real modem repeats the first three, and always says 63 in the last.
            (ims.WDA, 0x20): lambda fields: [*(field(key, "I", number(fields[key]))
                                               for key in (0x12, 0x13, 0x15)),
                                             field(0x16, "I", 63)],
            (ims.WDS, 0x20): lambda fields: [field(1, "I", 0xCAFE)],
            (ims.WDS, 0x2D): lambda fields: [
                field(0x1E, "I", 0x0A010203),
                field(0x25, "16sB", ims.socket.inet_pton(ims.socket.AF_INET6, ADDRESS), 64)],
            (ims.IMS_STATUS, 0x20): lambda fields: [field(0x12, "I", 2)],
            (ims.IMS_STATUS, 0x21): lambda fields: [field(0x10, "I", 2), field(0x11, "I", 1)],
            (ims.IMS_SETTINGS, 0x90): lambda fields: [field(0x11, "B", 1), field(0x1B, "B", 0)],
        }

    def open(self, receive):
        return FakePort(self, receive)

    def later(self, port, data, sender):
        def arrive():
            if not port.closed:
                port.receive(data, sender)
        asyncio.get_running_loop().call_soon(arrive)

    def event(self, *values):
        packet = struct.pack("<5I", *values, *[0] * (5 - len(values)))
        self.later(self.ports[0], packet, (PHONE, ims.CONTROL))

    def deliver(self, port, data, address):
        if address[1] == ims.CONTROL:
            command, *rest = struct.unpack("<5I", data)
            if command == ims.NEW_SERVER:
                self.published = rest
            elif command == ims.NEW_LOOKUP:
                self.wanted.append(rest[0])
                if self.running:
                    self.event(ims.NEW_SERVER, rest[0], 1, *SERVICES[rest[0]])
            return
        if not self.running:
            raise ConnectionResetError("the modem is gone")
        kind, transaction, message, fields = ims.decode(data)
        if address not in NAMES:
            self.inbox.append((kind, transaction, message, fields))
            return
        service = NAMES[address]
        self.asked.append((service, message, fields))
        self.steps.append((service, message))
        answer = self.answers.get((service, message), lambda fields: [])(fields)
        if answer is None:
            return  # The modem stays silent.
        # A refusal is a tuple: its error number, then any fields.
        error, *answer = answer if isinstance(answer, tuple) else (0, *answer)
        answer = field(2, "HH", bool(error), error), *answer
        self.later(port, ims.encode(ims.RESPONSE, transaction, message, *answer), address)

    def ask(self, message, *fields, sender=CALLER, transaction=5):
        self.later(self.ports[0], ims.encode(ims.REQUEST, transaction, message, *fields), sender)

    def start(self, name="ims", family=1, original=0x1234, sender=CALLER, subscription=0, kind=0):
        text = name.encode()
        wanted = field(1, f"B{len(text)}sIIIHH", len(text), text, kind, 2, family, 1, 0xFFFF)
        self.ask(0x20, wanted, field(0x10, "I", original), field(0x13, "I", subscription),
                 sender=sender)

    def tell(self, service, message, *fields):
        for port in self.ports[1:]:
            if not port.closed:
                self.later(port, ims.encode(ims.INDICATION, 0, message, *fields), SERVICES[service])

    def stop(self):
        self.running = False
        self.event(ims.BYE, MODEM)

    def restart(self):
        self.running = True
        for service in self.wanted:
            self.event(ims.NEW_SERVER, service, 1, *SERVICES[service])

    def count(self, service, message):
        return self.steps.count((service, message))


class FakeLink:
    def __init__(self, steps):
        self.steps = steps

    async def up(self):
        self.steps.append("up")

    def pipes(self):
        return 17, 23

    def prepare(self, size, count):
        self.steps.append(("prepare", size, count))


class ImsServiceTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.modem = FakeModem()
        self.log = []
        self.service = ims.ImsData(self.modem.open, FakeLink(self.modem.steps), self.log.append)
        await self.settle()
        self.modem.steps.clear()

    async def settle(self):
        for _ in range(60):
            await asyncio.sleep(0)

    def messages(self):
        """What the modem's calling system received since the last look."""
        received, self.modem.inbox = self.modem.inbox, []
        return received

    def said(self, text):
        return any(text in line for line in self.log)

    def open_ports(self):
        return [port for port in self.modem.ports if not port.closed]

    async def test_is_published_as_service_770(self):
        self.assertEqual(self.modem.published, [770, 1, 0, 0])

    async def test_opens_the_connection_and_gives_the_modem_its_address(self):
        self.modem.start(subscription=1)
        await self.settle()
        answer, news = self.messages()
        self.assertEqual(answer, (ims.RESPONSE, 5, 0x20, {
            2: bytes(4), 0x10: b"\x01", 0x11: struct.pack("<I", 0x1234), 0x12: b"\1\0\0\0"}))
        self.assertEqual(news[::2], (ims.INDICATION, 0x20))
        self.assertEqual(news[3], {
            2: bytes(4), 1: b"\x01", 0x10: struct.pack("<I", 0x1234), 0x12: b"\1\0\0\0",
            0x11: struct.pack("<IB", 1, len(ADDRESS)) + ADDRESS.encode()})
        # The modem has to know the path before the driver opens it and before a call uses it.
        self.assertEqual(self.modem.steps, [
            "up", (ims.DPM, 0x20), (ims.WDA, 0x20), ("prepare", 16384, 32),
            (ims.WDS, 0xAF), (ims.WDS, 0x4D), (ims.WDS, 0xA2), (ims.WDS, 0x20), (ims.WDS, 0x2D)])
        asked = {(service, message): fields for service, message, fields in self.modem.asked}
        self.assertEqual(asked[ims.DPM, 0x20], {0x11: struct.pack("<B4I", 1, 4, 1, 17, 23)})
        self.assertEqual(asked[ims.WDS, 0xA2], {
            0x10: struct.pack("<II", 4, 1), 0x11: b"\1", 0x13: b"\1\0\0\0"})
        self.assertEqual(asked[ims.WDS, 0x20], {
            0x14: b"ims", 0x19: b"\6", 0x30: b"\1", 0x31: b"\1", 0x35: b"\1"})

    async def test_reads_an_ipv4_address(self):
        self.modem.start(family=0)
        await self.settle()
        news = self.messages()[1]
        self.assertEqual(news[3][0x11], struct.pack("<IB", 0, 8) + b"10.1.2.3")

    async def test_never_opens_the_internet(self):
        for name in ("internet", "admin", "broadband", ""):
            self.modem.start(name)
        self.modem.start(family=7)
        await self.settle()
        for _, _, message, fields in self.messages():
            self.assertEqual((message, fields), (0x20, {2: struct.pack("<HH", 1, 94)}))
        self.assertEqual(self.modem.steps, [])
        self.assertTrue(self.said("asks for internet"))

    async def test_programs_on_the_phone_cannot_use_it(self):
        self.modem.start(sender=(PHONE, 300))
        await self.settle()
        self.assertEqual(self.modem.steps, [])

    async def test_the_address_is_never_written_to_the_log(self):
        self.modem.start()
        self.modem.start(family=0)
        await self.settle()
        self.assertTrue(self.said("opened ims (IPv6)"))
        self.assertFalse(self.said("2001:") or self.said("10.1.2.3"))

    async def test_a_refused_connection_is_reported_and_can_be_tried_again(self):
        works = self.modem.answers[ims.WDS, 0x20]
        self.modem.answers[ims.WDS, 0x20] = lambda fields: (
            14, field(0x10, "H", 3), field(0x11, "Hh", 6, 33))
        self.modem.start()
        await self.settle()
        answer, news = self.messages()
        self.assertEqual(answer[3][2], bytes(4))
        self.assertEqual(news[3], {2: struct.pack("<HH", 0, 13), 1: b"\1",
                                   0x10: struct.pack("<I", 0x1234), 0x12: bytes(4)})
        self.assertTrue(self.said("error 14, call end reason 3, details 6/33"))
        self.assertEqual((self.service.calls, self.service.requests), ({}, {}))
        self.modem.answers[ims.WDS, 0x20] = works
        self.modem.start()
        await self.settle()
        self.assertIn(0x11, self.messages()[1][3])
        self.assertEqual(self.modem.steps.count("up"), 1)

    async def test_small_refusals_do_not_matter(self):
        for step in ((ims.DPM, 0x20), (ims.WDS, 0xAF), (ims.WDS, 0x4D)):
            self.modem.answers[step] = lambda fields: (26,)
        self.modem.start()
        await self.settle()
        self.assertIn(0x11, self.messages()[1][3])

    async def test_another_data_format_is_not_accepted(self):
        for change in ({0x13: 5}, {0x12: 9}, {0x15: 0}):
            with self.subTest(change=change):
                self.modem.answers[ims.WDA, 0x20] = lambda fields: [
                    field(key, "I", change.get(key, number(fields[key])))
                    for key in (0x12, 0x13, 0x15)]
                self.modem.start()
                await self.settle()
                self.assertEqual(self.messages()[1][3][2], struct.pack("<HH", 0, 13))
                self.assertNotIn((ims.WDS, 0x20), self.modem.steps)
                self.assertFalse([s for s in self.modem.steps if s[0] == "prepare"])
                self.assertFalse(self.service.held)

    async def test_fewer_packets_at_a_time_are_accepted(self):
        self.modem.answers[ims.WDA, 0x20] = lambda fields: [
            field(0x12, "I", 5), field(0x13, "I", 9), field(0x15, "I", 10), field(0x16, "I", 63)]
        self.modem.start()
        await self.settle()
        self.assertIn(("prepare", ims.PACKET_BYTES, 10), self.modem.steps)

    async def test_stop_ends_the_connection(self):
        self.modem.start()
        await self.settle()
        self.messages()
        before = len(self.open_ports())
        self.modem.ask(0x21, field(1, "B", 1), field(0x10, "I", 9))
        await self.settle()
        answer, news = self.messages()
        self.assertEqual(answer[2:], (0x21, {2: bytes(4), 0x10: b"\xfa", 0x11: b"\x09\0\0\0"}))
        self.assertEqual(news[3][2], struct.pack("<HH", 0, 13))
        self.assertNotIn(0x11, news[3])
        self.assertEqual(self.modem.asked[-1], (ims.WDS, 0x21, {1: struct.pack("<I", 0xCAFE)}))
        self.assertEqual(len(self.open_ports()), before - 1)

    async def test_stop_while_the_connection_is_being_opened(self):
        self.modem.answers[ims.WDS, 0x20] = lambda fields: None
        self.modem.start()
        await self.settle()
        self.modem.ask(0x21, field(1, "B", 1), field(0x10, "I", 9))
        await self.settle()
        self.assertEqual([m[2:][1].get(2) for m in self.messages()],
                         [bytes(4), bytes(4), struct.pack("<HH", 0, 13)])
        self.assertEqual((self.service.calls, self.service.requests), ({}, {}))

    async def test_an_unknown_connection_cannot_be_stopped(self):
        self.modem.ask(0x21, field(1, "B", 4), field(0x10, "I", 9))
        await self.settle()
        self.assertEqual(self.messages()[0][3], {2: struct.pack("<HH", 1, 9)})

    async def test_two_requests_share_one_connection(self):
        self.modem.start(original=1)
        self.modem.start(original=2)
        await self.settle()
        self.modem.start(original=3)
        await self.settle()
        told = [m[3] for m in self.messages() if m[0] == ims.INDICATION]
        self.assertEqual([number(news[0x10]) for news in told], [1, 2, 3])
        self.assertEqual([news[1] for news in told], [b"\1", b"\2", b"\3"])
        self.assertEqual(self.modem.count(ims.WDS, 0x20), 1)
        for identity in (1, 3):
            self.modem.ask(0x21, field(1, "B", identity), field(0x10, "I", 0))
        await self.settle()
        self.assertEqual(self.modem.count(ims.WDS, 0x21), 0)
        self.modem.ask(0x21, field(1, "B", 2), field(0x10, "I", 0))
        await self.settle()
        self.assertEqual(self.modem.count(ims.WDS, 0x21), 1)

    def emergency_profiles(self, **profiles):
        """Each has a name, whether it is for emergencies, and whether it is switched off."""
        found = {number: values for number, values in enumerate(profiles.items(), 1)}
        self.modem.answers |= {
            (ims.WDS, 0x2A): lambda fields: [profile_list(found)],
            (ims.WDS, 0x2B): lambda fields: [
                field(0x14, "3s", found[fields[1][1]][0].encode()),
                *(field(key, "B", value) for key, value in zip((0x36, 0x2F), found[fields[1][1]][1]))],
            (ims.WDS, 0x27): lambda fields: [field(1, "BB", 0, 9)]}

    def asked(self, message):
        return [fields for service, one, fields in self.modem.asked if (service, one) == (ims.WDS, message)]

    async def test_an_emergency_call_gets_the_profile_for_emergencies(self):
        for name, kind in ("sos", 2), ("SOS", 0), ("emergency", 0), ("any.name", 2), ("", 2):
            with self.subTest(name=name, kind=kind):
                self.emergency_profiles(one=(0,), two=(1, 1), sos=(1, 0), four=())
                self.modem.start(name, kind=kind)
                await self.settle()
                self.assertEqual(self.asked(0x20)[-1], {
                    0x14: (name or "sos").encode(), 0x31: b"\3", 0x19: b"\6", 0x30: b"\1", 0x35: b"\1"})
                self.assertEqual(self.asked(0x27), [])
                self.assertEqual(self.messages()[-1][3][0x11][5:], ADDRESS.encode())
                self.modem.ask(0x21, field(1, "B", 1), field(0x10, "I", 0))
                await self.settle()

    async def test_an_emergency_call_makes_its_profile_if_there_is_none(self):
        self.emergency_profiles(one=(0,), two=(1, 1))
        self.modem.start("sos", kind=2)
        await self.settle()
        self.assertEqual(self.asked(0x27), [{1: b"\0", 0x14: b"sos", 0x11: b"\3", 0x36: b"\1"}])
        self.assertEqual(self.asked(0x20)[-1][0x31], b"\x09")

    async def test_both_emergency_connections_share_one_new_profile(self):
        self.emergency_profiles()
        made = []
        self.modem.answers |= {
            (ims.WDS, 0x2A): lambda fields: [profile_list(made)],
            (ims.WDS, 0x2B): lambda fields: [field(0x36, "B", 1)],
            (ims.WDS, 0x27): lambda fields: made.append(9 + len(made)) or [field(1, "BB", 0, made[-1])]}
        for family in 0, 1:
            self.modem.start("sos", family=family, kind=2)
        await self.settle()
        await self.settle()
        self.assertEqual([(one[0x19], one[0x31]) for one in self.asked(0x20)], [(b"\4", b"\x09"), (b"\6", b"\x09")])
        self.assertEqual(len(made), 1)

    async def test_an_emergency_call_is_tried_without_such_a_profile(self):
        for message, answer in (0x27, (94,)), (0x27, []), (0x2A, (94,)), (0x2A, [field(1, "B", 3)]):
            with self.subTest(message=message, answer=answer):
                self.emergency_profiles()
                self.modem.answers[ims.WDS, message] = lambda fields: answer
                self.modem.start("sos", kind=2)
                await self.settle()
                self.assertEqual(self.asked(0x20)[-1][0x31], b"\1")  # the one that the modem named
                self.assertEqual(self.messages()[-1][3][0x11][5:], ADDRESS.encode())
                self.modem.ask(0x21, field(1, "B", 1), field(0x10, "I", 0))
                await self.settle()

    async def test_an_emergency_call_never_shares_another_connection(self):
        """That one was opened without telling the carrier about an emergency."""
        self.emergency_profiles(one=(0,), sos=(1, 0))
        self.modem.start(original=1)
        await self.settle()
        for original in 2, 3:  # These two belong together.
            self.modem.start(original=original, kind=2)
        await self.settle()
        self.assertEqual([one[0x31] for one in self.asked(0x20)], [b"\1", b"\2"])
        self.assertEqual([len(call.requests) for call in self.service.calls.values()], [1, 2])

    async def test_other_calls_do_not_look_for_profiles(self):
        self.modem.start()
        await self.settle()
        self.assertEqual(self.asked(0x2A) + self.asked(0x27), [])

    async def test_the_same_news_twice_changes_nothing(self):
        self.modem.restart()
        await self.settle()
        for service in ims.VOICE, ims.IMS_STATUS:
            self.assertEqual(sum(SERVICES[service] in port.used and not port.closed
                                 for port in self.modem.ports), 1)

    async def test_each_connection_has_its_own_number(self):
        for count in range(16):
            self.modem.start(f"ims{count}")
        await self.settle()
        used = [fields[0x11][0] for service, message, fields in self.modem.asked
                if (service, message) == (ims.WDS, 0xA2)]
        self.assertEqual(used, list(range(1, 16)))  # Mobile data has the next one.
        self.assertEqual(len(self.service.calls), 15)

    async def test_two_connections_prepare_the_path_once(self):
        self.modem.start(family=0)
        self.modem.start(family=1)
        self.modem.start("SOS")
        await self.settle()
        self.assertEqual(self.modem.steps.count("up"), 1)
        self.assertEqual(self.modem.count(ims.WDS, 0x20), 3)
        paths = {fields[0x11] for service, message, fields in self.modem.asked
                 if (service, message) == (ims.WDS, 0xA2)}
        self.assertEqual(paths, {b"\1", b"\2", b"\3"})

    async def test_the_carrier_ends_the_connection(self):
        for state in ((1, 0), (2, 1)):
            with self.subTest(state=state):
                self.modem.start()
                await self.settle()
                self.messages()
                self.modem.tell(ims.WDS, 0x22, field(1, "BB", 2, 0))
                await self.settle()
                self.assertEqual(self.messages(), [])
                self.modem.tell(ims.WDS, 0x22, field(1, "BB", *state))
                await self.settle()
                news, = self.messages()
                self.assertEqual(news[3][2], struct.pack("<HH", 0, 13))
                self.assertEqual(self.service.calls, {})

    async def test_works_again_after_the_modem_restarted(self):
        self.modem.start()
        await self.settle()
        self.messages()
        self.modem.stop()
        await self.settle()
        self.assertEqual((self.service.calls, self.service.requests), ({}, {}))
        self.modem.restart()
        self.modem.start()
        await self.settle()
        answer, news = self.messages()
        self.assertEqual(answer[3][0x10], b"\1")
        self.assertIn(0x11, news[3])
        self.assertEqual(self.modem.steps.count("up"), 2)
        self.assertEqual(self.modem.count(ims.WDA, 0x20), 2)

    async def test_a_lost_service_counts_as_a_restart(self):
        self.modem.start()
        await self.settle()
        self.modem.event(ims.DEL_SERVER, ims.WDS, 1, *SERVICES[ims.WDS])
        await self.settle()
        self.assertEqual((self.service.calls, self.service.path), ({}, None))

    async def test_the_modems_program_going_away_ends_its_requests(self):
        self.modem.start()
        self.modem.start(original=2, sender=(MODEM, 78))
        await self.settle()
        self.messages()
        self.modem.event(ims.DEL_CLIENT, *CALLER)
        await self.settle()
        self.assertEqual(list(self.service.requests), [2])
        self.assertEqual(self.messages(), [])

    async def test_unknown_and_damaged_requests_are_answered(self):
        self.modem.ask(0x55, field(1, "B", 1))
        self.modem.ask(0x20)
        self.modem.ask(0x20, field(1, "B2s", 9, b"im"))
        self.modem.later(self.modem.ports[0], b"\0\1", CALLER)
        await self.settle()
        self.assertEqual([m[3][2] for m in self.messages()],
                         [bytes(4), struct.pack("<HH", 1, 1), struct.pack("<HH", 1, 1)])

    async def test_a_failed_path_does_not_spoil_the_next_request(self):
        works = self.modem.answers[ims.WDA, 0x20]
        self.modem.answers[ims.WDA, 0x20] = lambda fields: None
        self.modem.start()
        await self.settle()
        self.modem.ask(0x21, field(1, "B", 1), field(0x10, "I", 0))
        await self.settle()
        # Nobody waits for the path now, so Python would complain about the lost error.
        asyncio.get_running_loop().set_exception_handler(lambda *_: None)
        next(iter(self.service.held[1].waiting.values())).set_exception(OSError("late"))
        await self.settle()
        self.assertEqual((self.service.path, self.service.held), (None, []))
        self.messages()
        self.modem.answers[ims.WDA, 0x20] = works
        self.modem.start()
        await self.settle()
        self.assertIn(0x11, self.messages()[1][3])

    async def test_closing_ends_every_connection(self):
        self.modem.start()
        self.modem.start(family=0)
        await self.settle()
        self.messages()
        self.service.close()
        await self.settle()
        self.assertEqual([m[3][2] for m in self.messages()], [struct.pack("<HH", 0, 13)] * 2)
        self.assertEqual(self.modem.count(ims.WDS, 0x21), 2)
        self.assertEqual(self.open_ports(), [])

    async def test_reports_whether_calls_and_texts_work(self):
        # Without choosing the SIM first, the modem answers with an error.
        order = [(service, message) for service, message, _ in self.modem.asked
                 if service != ims.VOICE]
        self.assertEqual(order, [(ims.IMS_SETTINGS, 0x98), (ims.IMS_SETTINGS, 0x90),
                                 (ims.IMS_STATUS, 0x33), (ims.IMS_STATUS, 0x22),
                                 (ims.IMS_STATUS, 0x20), (ims.IMS_STATUS, 0x21)])
        self.assertTrue(self.said("calls over LTE on, texts off"))
        self.assertTrue(self.said("calling system: registered"))
        self.assertTrue(self.said("texts over LTE: available; calls over LTE: limited"))
        self.modem.tell(ims.IMS_STATUS, 0x23, field(0x11, "I", 0), field(0x10, "H", 403))
        self.modem.tell(ims.IMS_STATUS, 0x24, field(0x10, "I", 0))
        await self.settle()
        self.assertTrue(self.said("not registered (error 403)"))
        self.assertTrue(self.said("texts over LTE: not available; calls over LTE: not available"))


class RingingToneTests(unittest.IsolatedAsyncioTestCase):
    """The numbers in here come from the phone's own Android files."""

    DIALING, RINGING_THERE, TALKING = 1, 5, 3
    settle, said = ImsServiceTests.settle, ImsServiceTests.said

    async def asyncSetUp(self):
        self.path = f"{self.enterContext(tempfile.TemporaryDirectory())}/call"
        self.start_sound_program()
        self.enterContext(mock.patch.object(ims.RingingTone, "path", self.path))
        self.modem = FakeModem()
        self.log = []
        self.start_service()
        await self.settle()

    def start_service(self):
        self.service = ims.ImsData(self.modem.open, FakeLink(self.modem.steps), self.log.append)

    async def asyncTearDown(self):
        self.service.close()

    def start_sound_program(self):
        self.sound = socket.socket(socket.AF_UNIX, socket.SOCK_SEQPACKET)
        self.addCleanup(self.sound.close)
        self.sound.bind(self.path)
        self.sound.listen()
        self.sound.setblocking(False)

    def tone(self):
        """The connection that asks for the tone."""
        connection, _ = self.sound.accept()
        self.addCleanup(connection.close)
        connection.setblocking(False)
        self.assertEqual(connection.recv(32), b"ringing")
        return connection

    def assert_no_tone(self):
        self.assertRaises(BlockingIOError, self.sound.accept)

    def assert_plays(self, tone):
        self.assertRaises(BlockingIOError, tone.recv, 32)

    def assert_ended(self, tone):
        self.assertEqual(tone.recv(32), b"")

    async def calls(self, *states, tones=None):
        """Tells the state of each call, and who makes the ringing tone of some."""
        fields = [field(1, f"B{7 * len(states)}s", len(states), b"".join(
            bytes((call, state, 0, 1, 4, 0, 0)) for call, state in enumerate(states, 1)))]
        if tones is not None:
            fields.append(field(0x12, f"B{2 * len(tones)}s", len(tones), b"".join(
                map(bytes, tones.items()))))
        self.modem.tell(ims.VOICE, 0x2E, *fields)
        await self.settle()

    async def test_asks_for_news_about_calls(self):
        asked = [fields for service, message, fields in self.modem.asked
                 if (service, message) == (ims.VOICE, 0x03)]
        self.assertEqual(asked, [{0x13: b"\1"}])
        self.assert_no_tone()

    async def test_plays_from_the_first_ring_to_the_answer(self):
        await self.calls(self.DIALING, tones={})
        self.assert_no_tone()
        await self.calls(self.RINGING_THERE, tones={1: 1})
        tone = self.tone()
        await self.calls(self.RINGING_THERE, tones={1: 1})
        self.assert_no_tone()  # The first one goes on.
        self.assert_plays(tone)
        await self.calls(self.TALKING, tones={1: 1})
        self.assert_ended(tone)
        await self.calls(self.RINGING_THERE, tones={1: 1})
        self.assert_plays(self.tone())

    async def test_leaves_the_tone_to_the_network(self):
        for tones in None, {}, {1: 0}, {2: 1}:
            with self.subTest(tones=tones):
                await self.calls(self.RINGING_THERE, tones=tones)
                self.assert_no_tone()

    async def test_the_network_can_take_over(self):
        await self.calls(self.RINGING_THERE, tones={1: 1})
        tone = self.tone()
        await self.calls(self.RINGING_THERE, tones={1: 0})
        self.assert_ended(tone)

    async def test_only_the_ringing_call_counts(self):
        await self.calls(self.TALKING, self.RINGING_THERE, tones={1: 1, 2: 0})
        self.assert_no_tone()
        await self.calls(self.TALKING, self.RINGING_THERE, tones={1: 0, 2: 1})
        tone = self.tone()
        await self.calls(self.TALKING)
        self.assert_ended(tone)

    async def test_other_and_damaged_news_do_no_harm(self):
        await self.calls(self.RINGING_THERE, tones={1: 1})
        tone = self.tone()
        self.modem.tell(ims.VOICE, 0x33, field(1, "B", 1))
        await self.settle()
        self.assert_plays(tone)
        for fields in ([], [field(1, "0s", b"")], [field(1, "BB", 1, 1), field(0x12, "B", 1)],
                       [field(1, "B2s", 9, b"\1\5"), field(0x12, "B1s", 9, b"\1")]):
            self.modem.tell(ims.VOICE, 0x2E, *fields)
            await self.settle()
            self.assertIsNone(self.service.tone.connection)

    async def test_the_tone_ends_with_the_modem(self):
        await self.calls(self.RINGING_THERE, tones={1: 1})
        tone = self.tone()
        self.modem.stop()
        await self.settle()
        self.assert_ended(tone)
        self.modem.restart()
        await self.settle()
        self.assertEqual(self.modem.count(ims.VOICE, 0x03), 2)
        await self.calls(self.RINGING_THERE, tones={1: 1})
        self.assert_plays(self.tone())

    async def test_the_tone_ends_with_this_program(self):
        await self.calls(self.RINGING_THERE, tones={1: 1})
        tone = self.tone()
        self.service.close()
        await self.settle()
        self.assert_ended(tone)

    async def test_calls_go_on_without_the_sound_program(self):
        self.sound.close()
        await self.calls(self.RINGING_THERE, tones={1: 1})
        self.assertTrue(self.said("could not ask for the ringing tone"))
        Path(self.path).unlink()
        self.start_sound_program()
        await self.calls(self.RINGING_THERE, tones={1: 1})
        self.assert_plays(self.tone())

    async def test_a_modem_that_was_too_busy_is_asked_again(self):
        self.modem.stop()

        def busy(fields):
            del self.modem.answers[ims.VOICE, 0x03]
            raise TimeoutError("no answer to message 0x3")
        self.modem.answers[ims.VOICE, 0x03] = busy
        with mock.patch.object(ims.ImsData, "PAUSE", 0.01):
            self.modem.restart()
            await self.settle()
            await asyncio.sleep(0.05)
            await self.settle()
        await self.calls(self.RINGING_THERE, tones={1: 1})
        self.assert_plays(self.tone())

    async def test_a_modem_without_this_news_is_no_problem(self):
        self.service.close()
        self.modem.answers[ims.VOICE, 0x03] = lambda fields: (94,)
        self.modem.ports.clear()
        self.start_service()
        await self.settle()
        self.assertTrue(self.said("could not follow the calls"))
        self.modem.start()
        await self.settle()
        self.assertTrue(self.said("opened ims (IPv6)"))


class LinkTests(unittest.IsolatedAsyncioTestCase):
    """The exact bytes for the driver, checked against its header, msm_rmnet.h."""

    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.link = ims.Link()
        self.link.system = f"{self.root}/"
        for path in ("sys/class/net/rmnet_ipa0", "proc/sys/net/ipv6/conf/rmnet_ipa0"):
            (self.root / path).mkdir(parents=True)
        self.ipv6 = self.root / "proc/sys/net/ipv6/conf/rmnet_ipa0/disable_ipv6"
        self.flags = 0x1080
        self.status = 0
        self.refuse = None
        self.sent, self.set_flags = [], []
        self.enterContext(mock.patch.object(ims.fcntl, "ioctl", self.ioctl))

    def ioctl(self, device, request, data):
        name, content = data[:16].rstrip(b"\0"), data[16:]
        self.assertEqual((name, len(data)), (b"rmnet_ipa0", 40))
        if request == 0x8913:
            return data[:16] + struct.pack("H22x", self.flags)
        if request == 0x8914:
            self.assertEqual(self.ipv6.read_text(), "1", "IPv6 must be off first")
            self.flags = struct.unpack_from("H", content)[0]
            self.set_flags.append(self.flags)
            return data
        pointer, = struct.unpack_from("Q", content)
        if request == 0x89FD:
            self.assertEqual(struct.unpack("I", ctypes.string_at(pointer, 4)), (0x10,))
            ctypes.memmove(pointer + 4, struct.pack("II", 17, 23), 8)
            return data
        self.assertEqual(request, 0x89FE)
        pointer, size, direction = struct.unpack("QII", ctypes.string_at(pointer, 16))
        self.assertEqual(size, 16)
        entries, size, count = struct.unpack("QII", ctypes.string_at(pointer, 16))
        self.assertEqual(count, 1)
        self.sent.append((direction, struct.unpack(f"{size // 4}I", ctypes.string_at(entries, size))))
        if direction == self.refuse:
            raise PermissionError("already set up")
        ctypes.memmove(entries + 4, struct.pack("I", self.status), 4)
        return data

    async def test_the_interface_is_brought_up_once_and_never_down(self):
        await self.link.up()
        await self.link.up()
        self.assertEqual(self.set_flags, [0x1081])

    async def test_a_missing_driver_is_named(self):
        (self.root / "sys/class/net/rmnet_ipa0").rmdir()
        with mock.patch.object(ims.asyncio, "sleep", mock.AsyncMock()):
            with self.assertRaisesRegex(OSError, "ipanetm"):
                await self.link.up()

    def test_reads_the_pipe_numbers(self):
        self.assertEqual(self.link.pipes(), (17, 23))

    def test_sets_up_both_directions_with_the_new_command(self):
        self.link.prepare(16384, 32)
        self.assertEqual(self.sent, [
            (1, (1, 1, 1, 32768, 16384, 500, 32, 16, 20, 0)), (0, (0, 1, 0, 1, 0, 0, 16, 20))])

    def test_a_path_from_an_earlier_run_is_kept(self):
        self.refuse, self.status = 1, 2
        self.link.prepare(16384, 32)
        self.assertEqual([direction for direction, _ in self.sent], [1, 0])

    def test_a_pipe_that_failed_quietly_is_noticed(self):
        self.status = 1
        with self.assertRaisesRegex(OSError, "could not set up pipe 1"):
            self.link.prepare(16384, 32)
        self.assertEqual(len(self.sent), 1)


class PortTests(unittest.IsolatedAsyncioTestCase):
    async def test_the_socket_receives_answers_and_closes(self):
        # Opening a real modem socket would load a driver, so this uses a local one.
        with mock.patch.object(socket, "AF_QIPCRTR", socket.AF_INET):
            arrived = asyncio.Queue()
            first, second = (ims.Port(lambda *news: arrived.put_nowait(news)) for _ in range(2))
        for port in first, second:
            port.socket.bind(("127.0.0.1", 0))
        for text in b"one", b"two":
            second.send(text, first.socket.getsockname())
        async with asyncio.timeout(5):
            news = [await arrived.get(), await arrived.get()]
        address = second.socket.getsockname()
        self.assertEqual(news, [(b"one", address), (b"two", address)])
        first.read()  # Nothing is there. This must not wait.
        first.close()
        second.close()


if __name__ == "__main__":
    unittest.main()
