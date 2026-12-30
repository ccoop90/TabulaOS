"""Tests the program that moves internet packets between the modem and the phone."""
import contextlib
import os
from pathlib import Path
import random
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import unittest

SOURCE = Path(__file__).resolve().parents[1] / "os/oneplus12/modem/data-path.c"
CONNECTION, FIRST_PORT = 16, 32768
TCP, UDP, ICMP, ICMP6 = 6, 17, 1, 58
SYN, ACK, RST, FIN = 2, 16, 4, 1


def tcp(flags, size=20):
    return struct.pack(">HHIIBBHHH", 443, 40000, 1, 2, 0x50, flags, 100, 0, 0).ljust(size, b"d")


def udp(port, size=30):
    return struct.pack(">HHHH", 53, port, size, 0).ljust(size, b"d")


def ipv4(protocol, data, options=b"", fragment=0):
    return struct.pack(">BBHHHBBH4s4s", 0x45 + len(options) // 4, 0, 20 + len(options) + len(data), 1,
                       fragment, 60, protocol, 0, bytes(4), bytes(4)) + options + data


def ipv6(protocol, data, *extras):
    """Each extra header is its own number and its bytes from the second one on."""
    for number, rest in reversed(extras):
        protocol, data = number, bytes((protocol,)) + rest + data
    return struct.pack(">IHBB", 6 << 28, len(data), protocol, 60) + bytes(32) + data


def frame(packet, connection=CONNECTION, padding=None, flags=0x40, second=b"\4\x80\0\0"):
    """What the modem sends for one packet."""
    padding = -len(packet) % 4 if padding is None else padding
    return struct.pack(">BBH", flags | padding, connection, len(packet) + padding) + second \
        + packet + bytes(padding)


class DataPathTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        folder = tempfile.TemporaryDirectory()
        cls.addClassCleanup(folder.cleanup)
        cls.program = f"{folder.name}/data-path"
        subprocess.run(["cc", "-O2", "-Wall", "-Wextra", "-Werror", "-o", cls.program, SOURCE,
                        "-lpthread"], check=True)

    def setUp(self):
        self.start(self.program)

    def start(self, program):
        self.modem, theirs = socket.socketpair(socket.AF_UNIX, socket.SOCK_SEQPACKET)
        self.phone, tunnel = socket.socketpair(socket.AF_UNIX, socket.SOCK_SEQPACKET)
        for one in self.modem, self.phone, theirs, tunnel:
            self.addCleanup(one.close)
        for one in self.modem, self.phone:
            one.settimeout(5)
        files = theirs.fileno(), tunnel.fileno()
        self.process = subprocess.Popen(
            [program, *map(str, files), str(CONNECTION), str(FIRST_PORT)], pass_fds=files,
            stderr=subprocess.PIPE, text=True)
        self.addCleanup(self.process.stderr.close)
        self.addCleanup(self.process.wait)
        self.addCleanup(self.process.kill)
        theirs.close()
        tunnel.close()

    def arrives(self, *frames):
        """What the phone gets of these frames, which come as one group."""
        last = ipv4(ICMP, b"the last one")
        for group in b"".join(frames), frame(last):
            if group:  # An empty one would mean that the modem is gone.
                self.modem.send(group)
        found = []
        while (packet := self.phone.recv(65536)) != last:
            self.assertTrue(packet, "the program ended")
            found.append(packet)
        return found

    def test_packets_to_the_modem_have_a_header_and_full_words(self):
        for size in 20, 21, 22, 23, 1399, 1500, 9000:
            packet = ipv4(TCP, tcp(SYN, size - 20 if size > 40 else 20))[:size].ljust(size, b"p")
            self.phone.send(packet)
            data = self.modem.recv(65536)
            padding = -size % 4
            self.assertEqual(data[:4], struct.pack(">BBH", padding, CONNECTION, size + padding))
            self.assertEqual(data[4:], packet + bytes(padding))
        # Some modems send what lay in the memory before. This must not.
        self.phone.send(b"\x45" * 41)
        self.assertEqual(self.modem.recv(65536)[-3:], bytes(3))

    def test_packets_from_the_modem_come_out_one_by_one(self):
        packets = [ipv4(TCP, tcp(ACK, size)) for size in (20, 21, 22, 1380)] + [
            ipv6(TCP, tcp(ACK, 1360)), ipv4(UDP, udp(50000))]
        self.assertEqual(self.arrives(*map(frame, packets)), packets)
        self.assertEqual(self.arrives(frame(packets[0], padding=63)), packets[:1])
        many = [ipv4(TCP, tcp(ACK, 1000 + i)) for i in range(32)]
        self.assertEqual(self.arrives(*map(frame, many)), many)

    def test_only_this_connection(self):
        own, other = ipv4(TCP, tcp(ACK)), ipv4(TCP, tcp(ACK, 30))
        self.assertEqual(self.arrives(frame(other, 1), frame(own), frame(other, 17)), [own])

    def test_commands_are_not_packets(self):
        packet = ipv4(TCP, tcp(ACK))
        # They have no second header, so the next packet begins earlier.
        command = frame(b"\1\0\0\0" + bytes(8), flags=0x80, second=b"")
        self.assertEqual(self.arrives(command, frame(packet), command, frame(packet)), [packet] * 2)

    def test_merged_and_unknown_packets_are_left_out(self):
        packet = ipv4(TCP, tcp(ACK))
        for second in b"\2\0\0\0", b"\6\0\0\0", b"\5\0\0\0", bytes(4):
            self.assertEqual(self.arrives(frame(packet, second=second), frame(packet)), [packet])
        self.assertEqual(self.arrives(frame(packet, flags=0), frame(packet)), [packet])

    def test_damaged_groups_end_early(self):
        packet = ipv4(TCP, tcp(ACK))
        good = frame(packet)
        for damaged in (b"", good[:1], good[:4], good[:7], good[:8], good[:-1],
                        frame(b"") + good, b"\x40\x10\0\0" + good, b"\x40\x10\xff\xff" + good):
            self.assertEqual(self.arrives(good, damaged), [packet])
        self.assertEqual(self.arrives(frame(b"", padding=4), good), [packet])
        self.assertEqual(self.arrives(frame(b"ab", padding=2) + good), [packet])

    def test_nobody_outside_can_begin_a_conversation(self):
        hops, route, options = (0, b"\0" + bytes(6)), (43, b"\1" + bytes(14)), (60, bytes(7))
        first, later = (44, b"\0\0\1" + bytes(4)), (44, b"\0\0\x09" + bytes(4))
        odd = 44, b"\1\0\1" + bytes(4)  # Its size is fixed, whatever stands there.
        for name, packet, welcome in (
                ("answer to a call", ipv4(TCP, tcp(SYN | ACK)), True),
                ("data", ipv4(TCP, tcp(ACK)), True),
                ("the end", ipv4(TCP, tcp(FIN | ACK)), True),
                ("refusal", ipv4(TCP, tcp(RST)), True),
                ("call", ipv4(TCP, tcp(SYN)), False),
                ("call with odd flags", ipv4(TCP, tcp(SYN | 0xE8)), False),
                ("call behind options", ipv4(TCP, tcp(SYN), bytes(40)), False),
                ("data that looks like a call", ipv4(TCP, tcp(ACK), b"\2" * 40), True),
                ("call in pieces", ipv4(TCP, tcp(SYN), fragment=0x2000), False),
                ("the first bytes of a call", ipv4(TCP, tcp(SYN)[:13], fragment=0x2000), False),
                ("a later piece", ipv4(TCP, b"any data", fragment=0x2001), True),
                ("the last piece", ipv4(UDP, b"any data", fragment=0x0100), True),
                ("answer to a question", ipv4(UDP, udp(FIRST_PORT)), True),
                ("question", ipv4(UDP, udp(FIRST_PORT - 1)), False),
                ("question to a service", ipv4(UDP, udp(53)), False),
                ("half a port", ipv4(UDP, udp(50000)[:3]), False),
                ("an error", ipv4(ICMP, bytes(8)), True),
                ("another protocol", ipv4(47, bytes(30)), False),
                ("nothing inside", ipv4(ICMP, b""), False),
                ("a header that is too short", b"\x44" + ipv4(TCP, tcp(ACK))[1:], False),
                ("a header that is too long", b"\x4f" + ipv4(TCP, tcp(ACK))[1:], False),
                ("half a header", ipv4(TCP, tcp(ACK))[:19], False),
                ("no IP", b"\x55" + bytes(50), False),
                ("answer to an IPv6 call", ipv6(TCP, tcp(SYN | ACK)), True),
                ("IPv6 call", ipv6(TCP, tcp(SYN)), False),
                ("IPv6 answer", ipv6(UDP, udp(60000)), True),
                ("IPv6 question", ipv6(UDP, udp(5353)), False),
                ("IPv6 neighbour", ipv6(ICMP6, bytes(24)), True),
                ("hidden IPv6 call", ipv6(TCP, tcp(SYN), hops, route, options, first), False),
                ("hidden IPv6 answer", ipv6(TCP, tcp(ACK), hops, route, options, first), True),
                ("IPv6 call behind an odd header", ipv6(TCP, tcp(SYN, 60), odd), False),
                ("a later IPv6 piece", ipv6(TCP, tcp(SYN), hops, later), True),
                ("endless IPv6 header", ipv6(TCP, tcp(ACK), (0, b"\xff" + bytes(6))), False),
                ("cut IPv6 header", ipv6(TCP, b"", (60, bytes(3))), False),
                ("IPv6 header without the rest", ipv6(TCP, b""), False),
                ("half an IPv6 header", ipv6(TCP, tcp(ACK))[:39], False)):
            with self.subTest(name):
                self.assertEqual(self.arrives(frame(packet)), [packet] if welcome else [])

    def test_only_what_belongs_to_the_packet_counts(self):
        """The kernel ignores what comes behind the end that a packet's own header tells."""
        first = 44, b"\0\0\1" + bytes(4)
        for packet, piece in (
                (ipv4(TCP, tcp(ACK)), ipv4(TCP, tcp(SYN)[:8], fragment=0x2000)),
                (ipv6(TCP, tcp(ACK)), ipv6(TCP, tcp(SYN)[:8], first))):
            with self.subTest(packet[0] >> 4):
                self.assertEqual(self.arrives(frame(packet + b"more")), [packet])
                # The first piece of a call, and behind it what would belong to an answer
                self.assertEqual(self.arrives(frame(piece + tcp(ACK)[8:])), [])
                self.assertEqual(self.arrives(frame(packet[:-1])), [])

    def test_survives_any_data(self):
        chance = random.Random(770)
        good = frame(ipv6(TCP, tcp(ACK), (0, bytes(7)))) + frame(ipv4(UDP, udp(50000)))
        for _ in range(3000):
            data = bytearray(good * 2)
            for _ in range(chance.randrange(1, 6)):
                data[chance.randrange(len(data))] = chance.randrange(256)
            self.modem.send(data[:chance.randrange(1, len(data) + 1)])
            self.phone.setblocking(False)
            try:
                while self.phone.recv(65536):
                    pass
            except BlockingIOError:
                self.phone.settimeout(5)
        self.arrives()
        self.assertIsNone(self.process.poll())

    def test_a_busy_modem_loses_a_packet_and_nothing_else(self):
        """Here the first packet meets a full queue."""
        with tempfile.TemporaryDirectory() as folder:
            Path(folder, "busy.c").write_text(
                "#include <errno.h>\n#include <sys/socket.h>\n"
                "ssize_t send(int file, const void *data, size_t size, int flags) {\n"
                "    static int busy;\n"
                "    if (!busy++)\n        return errno = ENOBUFS, -1;\n"
                "    return sendto(file, data, size, flags, 0, 0);\n}\n")
            subprocess.run(["cc", "-o", f"{folder}/data-path", SOURCE, f"{folder}/busy.c", "-lpthread"],
                           check=True)
            self.start(f"{folder}/data-path")
        for size in 40, 44:
            self.phone.send(b"\x45" * size)
        self.assertEqual(len(self.modem.recv(100)), 4 + 44)

    def test_ends_with_the_modem(self):
        self.modem.close()
        self.assertEqual(self.process.wait(5), 1)
        self.assertIn("modem: closed", self.process.stderr.read())

    def test_ends_with_the_tunnel(self):
        self.phone.close()
        self.assertEqual(self.process.wait(5), 1)
        self.assertIn("tunnel: closed", self.process.stderr.read())

    def test_ends_with_the_program_that_started_it(self):
        left, right = socket.socketpair(socket.AF_UNIX, socket.SOCK_SEQPACKET)
        with left, right:
            parent = subprocess.Popen(
                [sys.executable, "-c", "import subprocess, sys, time\n"
                 "words = sys.argv[1:]\n"
                 "print(subprocess.Popen(words, pass_fds=(int(words[1]),), stdout=2).pid, flush=True)\n"
                 "time.sleep(60)", self.program, *[str(right.fileno())] * 2, "1", "1"],
                pass_fds=(right.fileno(),), stdout=subprocess.PIPE, text=True)
            right.close()
            child = os.pidfd_open(int(parent.stdout.readline()))
            self.addCleanup(os.close, child)

            def end():
                with contextlib.suppress(ProcessLookupError):
                    signal.pidfd_send_signal(child, signal.SIGKILL)
            self.addCleanup(end)
            left.settimeout(5)
            left.send(ipv4(ICMP, bytes(8)))
            left.recv(100)  # It works, so it had the time to say that it depends on the other.
            parent.send_signal(signal.SIGKILL)
            parent.communicate()
            self.assertEqual(left.recv(100), b"")

    def test_explains_its_use(self):
        done = subprocess.run([self.program, "1"], capture_output=True, text=True)
        self.assertEqual((done.returncode, done.stdout), (2, ""))
        self.assertIn("usage", done.stderr)


if __name__ == "__main__":
    unittest.main()
