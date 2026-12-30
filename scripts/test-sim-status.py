"""Tests the question whether the modem took the SIM into use, with a simulated modem."""
import contextlib
import importlib.util
import io
from pathlib import Path
import struct
import sys
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "os/oneplus12/modem"))


def load(name, folder):
    spec = importlib.util.spec_from_file_location(name.replace("-", "_"), ROOT / folder / f"{name}.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


fakes, sim = load("test-ims-service", "scripts"), load("sim-status", "os/oneplus12/modem")
field = fakes.field
fakes.SERVICES[sim.SIM_SERVICE] = 0, 18
fakes.NAMES[0, 18] = sim.SIM_SERVICE

ABSENT, PRESENT, FAULTY = 0, 1, 2
DETECTED, PIN, CHECKING, READY = 1, 2, 4, 7
NONE = 0xFFFF
# The eSIM chip of the OnePlus 12 is a second card that holds nothing.
CHIP = PRESENT, ()
LEFT_OUT = sim.LEFT_OUT, "there, but the modem has not taken it into use"


def card_status(session, *cards):
    """The modem's answer, as libqmi describes it. A card is its state and its applications' states."""
    data = struct.pack("<4HB", session, NONE, NONE, NONE, len(cards))
    for state, applications in cards:
        data += struct.pack("<6B", state, 0, 3, 10, 0, len(applications))
        for position, application in enumerate(applications):
            name = bytes(range(16 - position))  # Names differ in length.
            data += struct.pack("<7B", 2 + 3 * position, application, 2, 11, 0, 0, len(name)) + name
            data += bytes((0, 3, 3, 10, 3, 3, 10))
    return [field(0x10, f"{len(data)}s", data)]


class Modem(fakes.FakeModem):
    def event(self, *values):
        """The directory answers the port that asked. Here that is always the newest one."""
        packet = struct.pack("<5I", *values, *[0] * (5 - len(values)))
        self.later(self.ports[-1], packet, (fakes.PHONE, sim.CONTROL))


class SimStatusTests(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        self.modem = Modem()
        self.answers = []
        self.modem.answers[sim.SIM_SERVICE, sim.CARD_STATUS] = lambda fields: (
            self.answers.pop(0) if len(self.answers) > 1 else self.answers[0])
        for name in ("LOOKUP", "ANSWER", "CARD"):
            patch = mock.patch.object(sim, name, 0.1)
            patch.start()
            self.addCleanup(patch.stop)

    async def status(self, *answers, seconds=0.3):
        self.answers[:] = answers
        found = await sim.sim_status(self.modem.open, seconds, pause=0.02)
        self.assertTrue(all(port.closed for port in self.modem.ports))
        return found

    def asked(self):
        return [(service, message, fields) for service, message, fields in self.modem.asked]

    async def test_a_sim_in_use_is_seen_at_once(self):
        found = await self.status(card_status(0, (PRESENT, (READY, READY)), CHIP))
        self.assertEqual(found, (sim.FINE, "in use (ready)"))
        # One question, without any field: nothing is chosen or changed.
        self.assertEqual(self.asked(), [(sim.SIM_SERVICE, sim.CARD_STATUS, {})])
        self.assertEqual(self.modem.wanted, [sim.SIM_SERVICE])

    async def test_a_sim_that_waits_for_its_pin_is_in_use(self):
        found = await self.status(card_status(0, (PRESENT, (PIN, DETECTED)), CHIP))
        self.assertEqual(found, (sim.FINE, "in use (asks for its PIN)"))

    async def test_the_session_can_be_on_another_card_and_application(self):
        cards = (PRESENT, (READY, PIN)), (PRESENT, (CHECKING, DETECTED, 33))
        # The card is the upper half of a session's number, the application the lower.
        for session, state in ((0x0001, "asks for its PIN"), (0x0100, "being checked"),
                               (0x0101, "detected"), (0x0102, "in a state not known here")):
            with self.subTest(session=session):
                self.assertEqual(await self.status(card_status(session, *cards)), (sim.FINE, f"in use ({state})"))

    async def test_a_sim_that_was_left_out_is_reported_after_the_wait(self):
        # What the phone showed on 2026-12-29: the card read, both applications found, no session.
        found = await self.status(card_status(NONE, (PRESENT, (DETECTED, DETECTED)), CHIP))
        self.assertEqual(found, LEFT_OUT)
        self.assertGreater(len(self.asked()), 5)

    async def test_a_sim_that_is_taken_into_use_meanwhile_is_fine(self):
        left_out = card_status(NONE, (PRESENT, (DETECTED, DETECTED)), CHIP)
        found = await self.status(left_out, left_out, card_status(0, (PRESENT, (DETECTED, DETECTED)), CHIP),
                                  seconds=5)
        self.assertEqual(found, (sim.FINE, "in use (detected)"))
        self.assertEqual(len(self.asked()), 3)

    async def test_without_waiting_it_asks_once(self):
        found = await self.status(card_status(NONE, (PRESENT, (DETECTED,))), seconds=0)
        self.assertEqual(found, LEFT_OUT)
        self.assertEqual(len(self.asked()), 1)

    async def test_no_card_is_nothing_to_start_the_modem_again_for(self):
        for cards in ((), ((ABSENT, ()),), ((ABSENT, ()), CHIP)):
            with self.subTest(cards=cards):
                self.assertEqual(await self.status(card_status(NONE, *cards), seconds=5),
                                 (sim.FINE, "none in the phone"))

    async def test_a_card_that_cannot_be_read_is_said_so(self):
        found = await self.status(card_status(NONE, (FAULTY, ()), CHIP), seconds=5)
        self.assertEqual(found, (sim.FINE, "the modem cannot read the card"))

    async def test_a_card_that_shows_itself_late_is_waited_for(self):
        found = await self.status(card_status(NONE, (ABSENT, ()), CHIP),
                                  card_status(NONE, (PRESENT, (DETECTED, DETECTED)), CHIP),
                                  card_status(0, (PRESENT, (CHECKING, DETECTED)), CHIP), seconds=5)
        self.assertEqual(found, (sim.FINE, "in use (being checked)"))

    def run_main(self, *arguments):
        output = io.StringIO()
        with mock.patch.object(sim, "Port", self.modem.open), contextlib.redirect_stdout(output):
            result = sim.main(list(arguments))
        self.assertTrue(all(port.closed for port in self.modem.ports))
        return result, output.getvalue()

    def test_the_program_prints_one_line_and_returns_the_result(self):
        self.answers[:] = [card_status(0, (PRESENT, (READY, READY)), CHIP)]
        self.assertEqual(self.run_main(), (sim.FINE, "in use (ready)\n"))
        self.answers[:] = [card_status(NONE, (PRESENT, (DETECTED, DETECTED)), CHIP)]
        self.assertEqual(self.run_main("0.2"), (2, LEFT_OUT[1] + "\n"))

    def test_whatever_goes_wrong_is_no_reason_to_start_the_modem_again(self):
        whole = card_status(NONE, (PRESENT, (DETECTED, DETECTED)), CHIP)[0]
        cases = {
            "refused": ((94,), "message 0x2f was refused with error 94"),
            "silent": (None, "no answer to message 0x2f"),
            "no status": ([field(0x11, "B", 1)], "its answer holds no card status"),
            "cut short": ([field(0x10, f"{len(whole) - 23}s", whole[3:-20])], "requires a buffer"),
            "damaged": ([whole[:-20]], "no answer to message 0x2f"),  # Such a message is dropped.
            "empty": ([field(0x10, "0s", b"")], "requires a buffer"),
        }
        for name, (answer, words) in cases.items():
            with self.subTest(name=name):
                self.answers[:] = [answer]
                result, said = self.run_main("0.2")
                self.assertEqual(result, sim.UNKNOWN)
                self.assertTrue(said.startswith("the modem did not say (") and said.endswith(")\n"), said)
                self.assertIn(words, said)
        self.modem.running = False  # The directory knows no such service.
        self.assertEqual(self.run_main("0.2"), (sim.UNKNOWN, "the modem did not say (it offers no SIM service)\n"))

    def test_a_computer_without_this_network_is_no_reason_either(self):
        def no_network(receive):
            raise OSError(97, "Address family not supported by protocol")

        with mock.patch.object(sim, "Port", no_network), contextlib.redirect_stdout(io.StringIO()) as output:
            self.assertEqual(sim.main([]), sim.UNKNOWN)
        self.assertIn("Address family not supported", output.getvalue())

    def test_the_results_are_what_start_modem_expects(self):
        self.assertEqual((sim.FINE, sim.UNKNOWN, sim.LEFT_OUT), (0, 1, 2))


if __name__ == "__main__":
    unittest.main()
