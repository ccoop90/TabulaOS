import importlib.util
from pathlib import Path
import socket
import unittest

from gi.repository import GLib

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("voice_call", HERE / "voice_call.py")
voice = importlib.util.module_from_spec(spec)
spec.loader.exec_module(voice)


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

    def test_two_gstreamer_peers_connect_and_exchange_webrtc_audio(self):
        address = self.address()
        events = []
        calls = {}
        loop = GLib.MainLoop()

        def description(owner, kind, sdp):
            events.append((owner, kind))
            other = calls["b" if owner == "a" else "a"]
            if kind == "offer":
                other.answer(sdp)
            else:
                other.receive_answer(sdp)

        def connected(owner):
            events.append((owner, "connected"))
            if [event for event in events if event[1] == "connected"] == [
                    ("a", "connected"), ("b", "connected")]:
                loop.quit()

        common = {
            "local_address": address,
            "remote_address": address,
            "test_audio": True,
        }
        calls["a"] = voice.VoiceCall(
            **common, on_description=lambda *args: description("a", *args),
            on_connected=lambda: connected("a"),
            on_failure=lambda message: events.append(("a", "failed", message)))
        calls["b"] = voice.VoiceCall(
            **common, on_description=lambda *args: description("b", *args),
            on_connected=lambda: connected("b"),
            on_failure=lambda message: events.append(("b", "failed", message)))
        try:
            calls["a"].offer()
            GLib.timeout_add(15_000, loop.quit)
            loop.run()
            self.assertIn(("a", "offer"), events)
            self.assertIn(("b", "answer"), events)
            self.assertEqual(
                [event for event in events if event[1] == "connected"],
                [("a", "connected"), ("b", "connected")])
            calls["a"].set_muted(True)
            calls["a"].set_muted(False)
        finally:
            for call in calls.values():
                call.close()


if __name__ == "__main__":
    unittest.main()
