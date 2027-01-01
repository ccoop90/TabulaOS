import array
import functools
import importlib.util
import os
from pathlib import Path
import re
import socket
import struct
import subprocess
import threading
import time
import unittest

from gi.repository import GLib

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("remus_call", HERE / "remus_call.py")
voice = importlib.util.module_from_spec(spec)
spec.loader.exec_module(voice)
Gst = voice.Gst
Gst.init(None)
needs_gstreamer = unittest.skipUnless(
    all(map(Gst.ElementFactory.find, (
        "webrtcbin", "nicesrc", "dtlsdec", "srtpdec", "opusenc", "opusdec", "rtpopuspay", "audiotestsrc"))),
    "GStreamer WebRTC elements are not installed")


class VoiceCallTest(unittest.TestCase):
    @staticmethod
    def address():
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as probe:
            probe.connect(("192.0.2.1", 9))
            return probe.getsockname()[0]

    def test_sdp_allows_only_selected_host_candidate(self):
        fingerprint = "AA:" * 31 + "AA"
        sdp = (
            "v=0\r\n"
            "o=- 1 0 IN IP4 0.0.0.0\r\n"
            "s=-\r\nt=0 0\r\n"
            "m=audio 9 UDP/TLS/RTP/SAVPF 96\r\n"
            "c=IN IP4 127.0.0.1\r\n"
            "a=ice-ufrag:12345678\r\n"
            "a=ice-pwd:123456789012\r\n"
            f"a=fingerprint:sha-256 {fingerprint}\r\n"
            "a=rtcp-mux\r\n"
            "a=candidate:1 1 udp 1 127.0.0.1 4000 typ host\r\n")
        self.assertIn("a=candidate:", voice.restrict_sdp(sdp, "127.0.0.1", False))
        with self.assertRaises(voice.CallFailure):
            voice.restrict_sdp(sdp.replace("typ host", "typ srflx"), "127.0.0.1", False)
        with self.assertRaises(voice.CallFailure):
            voice.restrict_sdp(sdp.replace("127.0.0.1", "10.0.0.1"), "127.0.0.1", False)
        with self.assertRaises(voice.CallFailure):
            voice.restrict_sdp(sdp.replace("a=rtcp-mux", ""), "127.0.0.1", False)

    def pair(self, change=lambda sdp: sdp):
        """Two calls that exchange their descriptions, and what they reported."""
        address = self.address()
        calls, events = {}, []

        def description(owner, kind, sdp):
            events.append((owner, kind))
            other = calls["b" if owner == "a" else "a"]
            (other.answer if kind == "offer" else other.receive_answer)(change(sdp))

        def main_thread_only(action):
            def report(*args):
                if threading.current_thread() is not threading.main_thread():
                    events.append("reported on a GStreamer thread")
                action(*args)
            return report

        for name in "ab":
            calls[name] = voice.VoiceCall(
                address, address, test_audio=True,
                on_description=main_thread_only(functools.partial(description, name)),
                on_connected=main_thread_only(lambda name=name: events.append((name, "connected"))),
                on_failure=main_thread_only(lambda text, name=name: events.append((name, "failed", text))))
            self.addCleanup(calls[name].close)
        return calls, events

    def wait(self, condition):
        deadline = time.monotonic() + 15
        while not condition() and time.monotonic() < deadline:
            if not GLib.MainContext.default().iteration(False):
                time.sleep(0.005)
        self.assertTrue(condition())

    @staticmethod
    def parts(call, name):
        return [element for element in call.pipeline.children if element.get_factory().get_name() == name]

    def loudness(self, call):
        """The peak of the audio that the call plays; None while it plays nothing."""
        for speaker in self.parts(call, "fakesink"):
            sample = speaker.get_property("last-sample")
            if sample is not None and speaker.get_property("stats").get_value("rendered") > 5:
                buffer = sample.get_buffer()
                return max(map(abs, array.array("h", buffer.extract_dup(0, buffer.get_size()))))
        return None

    @needs_gstreamer
    def test_two_gstreamer_peers_connect_and_exchange_webrtc_audio(self):
        calls, events = self.pair()
        calls["a"].offer()
        self.wait(lambda: all((self.loudness(call) or 0) > 1000 for call in calls.values()))
        self.assertEqual(sorted(events), [
            ("a", "connected"), ("a", "offer"), ("b", "answer"), ("b", "connected")])
        for muted, listener in (("a", "b"), ("b", "a")):
            calls[muted].set_muted(True)
            self.wait(lambda: self.loudness(calls[listener]) < 100)
            calls[muted].set_muted(False)
            self.wait(lambda: self.loudness(calls[listener]) > 1000)

    @needs_gstreamer
    def test_calls_from_other_clients_carry_audio_both_ways(self):
        for client, codec, caps in (
                ("Android", "111 OPUS/48000/2", "clock-rate=48000,encoding-params=(string)2,payload=111"),
                ("earlier Linux version", "96 OPUS/48000", "payload=96")):
            with self.subTest(client):
                offers = []
                calls, _events = self.pair(lambda sdp: offers.append(sdp) or sdp)
                self.parts(calls["a"], "capsfilter")[0].set_property("caps", Gst.Caps.from_string(
                    "application/x-rtp,media=audio,encoding-name=OPUS," + caps))
                calls["a"].offer()
                self.wait(lambda: all((self.loudness(call) or 0) > 1000 for call in calls.values()))
                self.assertIn(f"a=rtpmap:{codec}\r\n", offers[0])

    @needs_gstreamer
    @unittest.skipUnless(os.environ.get("REMUS_TEST_ANDROID_SERIAL"), "isolated Android emulator not selected")
    def test_calls_with_android_carry_audio_both_ways(self):
        """The emulator must be connected to its Wi-Fi: Android calls directly only over Wi-Fi."""
        serial = os.environ["REMUS_TEST_ANDROID_SERIAL"]
        self.assertRegex(serial, r"\Aemulator-[0-9]+\Z", "Only an isolated Android emulator may run this test")
        adb = ["adb", "-s", serial]
        for role in ("outgoing", "incoming"):
            with self.subTest(android=role), socket.create_server(("127.0.0.1", 0)) as server:
                server.settimeout(30)
                port = subprocess.run(adb + ["reverse", "tcp:0", f"tcp:{server.getsockname()[1]}"],
                                      capture_output=True, text=True, check=True, timeout=10).stdout.strip()
                android = subprocess.Popen(
                    adb + ["shell", "am", "instrument", "-w", "-e", "native_call_port", port, "-e", "role", role,
                           "org.tabula.remus.test/org.tabula.remus.CallSmokeRunner"],
                    stdout=subprocess.PIPE, text=True)
                try:
                    with server.accept()[0] as connection:
                        connection.settimeout(30)
                        self.call_android(android, connection.makefile("rwb"), role == "outgoing")
                    self.assertIn("result=PASS:", android.communicate(timeout=30)[0])
                finally:
                    android.kill()
                    android.communicate()
                    subprocess.run(adb + ["reverse", "--remove", f"tcp:{port}"], check=True, timeout=10)

    def call_android(self, android, stream, android_calls):
        def read():
            size = stream.read(2)
            if not size:
                self.fail(android.communicate(timeout=30)[0])
            return stream.read(struct.unpack(">H", size)[0]).decode()

        def write(text):
            stream.write(struct.pack(">H", len(text)) + text.encode())
            stream.flush()

        def describe(_kind, sdp):
            write(sdp)
            events.append("described")

        address, events = self.address(), []
        call = voice.VoiceCall(address, read(), test_audio=True, on_description=describe,
                               on_connected=lambda: events.append("connected"), on_failure=events.append)
        self.addCleanup(call.close)
        write(address)
        if android_calls:
            call.answer(read())
        else:
            call.offer()
        self.wait(lambda: events)
        if not android_calls:
            call.receive_answer(read())
        # The emulator's microphone may be silent, but its audio has to arrive.
        self.wait(lambda: self.loudness(call) is not None)
        self.assertEqual(events, ["described", "connected"])
        self.assertTrue(read().startswith("heard"))
        write("heard")
        call.close()

    @needs_gstreamer
    def test_foreign_certificate_ends_the_call_before_any_audio(self):
        calls, events = self.pair(
            lambda sdp: re.sub(r"(a=fingerprint:sha-256 )\S+", r"\1" + "AB:" * 31 + "AB", sdp))
        recorded = []
        for call in calls.values():
            self.parts(call, "audiotestsrc")[0].get_static_pad("src").add_probe(
                Gst.PadProbeType.BUFFER,
                lambda *_args: recorded.append(1) or Gst.PadProbeReturn.OK)
        calls["a"].offer()
        self.wait(lambda: any(event[1] == "failed" for event in events))
        message = "The other device is not your contact's. Your microphone stayed off."
        self.assertIn(events[-1], [("a", "failed", message), ("b", "failed", message)])
        self.assertNotIn("connected", [event[1] for event in events])
        self.assertEqual(recorded, [])
        self.assertFalse(any(self.parts(call, "fakesink") for call in calls.values()))

    @needs_gstreamer
    def test_failure_on_a_gstreamer_thread_closes_the_call(self):
        calls, events = self.pair()
        call = calls["a"]
        call.webrtc.emit("create-offer", None, Gst.Promise.new_with_change_func(
            lambda _promise: call._fail("No path.")))
        self.wait(lambda: events)
        self.assertEqual(events, [("a", "failed", "No path.")])
        self.assertEqual(call.pipeline.get_state(0).state, Gst.State.NULL)


if __name__ == "__main__":
    unittest.main()
