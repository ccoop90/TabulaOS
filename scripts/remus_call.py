#!/usr/bin/python3
"""GStreamer WebRTC voice-call lifecycle for Remus."""

import hashlib
import re
import secrets
import ssl
from urllib.parse import quote

import gi
gi.require_version("Gst", "1.0")
gi.require_version("GstSdp", "1.0")
gi.require_version("GstWebRTC", "1.0")
from gi.repository import GLib, Gst, GstSdp, GstWebRTC

MAX_SDP_BYTES = 15_000


class CallFailure(Exception):
    pass


def restrict_sdp(sdp, address, local, relay=False):
    if (not isinstance(sdp, str) or len(sdp.encode("utf-8")) > MAX_SDP_BYTES
            or not isinstance(address, str) or not address):
        raise CallFailure("Invalid call description.")
    audio = fingerprints = candidates = ice_users = ice_passwords = rtcp_mux = 0
    result = []
    for line in sdp.replace("\r\n", "\n").split("\n"):
        if not line:
            continue
        if "\r" in line or "\0" in line:
            raise CallFailure("Malformed call description.")
        if line.startswith("m="):
            parts = line.split()
            if len(parts) < 4 or parts[0] != "m=audio" or parts[2] != "UDP/TLS/RTP/SAVPF":
                raise CallFailure("Only encrypted audio calls are supported.")
            audio += 1
        if line.startswith("a=fingerprint:"):
            if not re.fullmatch(r"a=fingerprint:sha-256 (?:[0-9A-Fa-f]{2}:){31}[0-9A-Fa-f]{2}", line):
                raise CallFailure("Unsupported call fingerprint.")
            fingerprints += 1
        if line.startswith("a=ice-ufrag:") and len(line) > 12:
            ice_users += 1
        if line.startswith("a=ice-pwd:") and len(line) > 10:
            ice_passwords += 1
        if line == "a=rtcp-mux":
            rtcp_mux += 1
        if line.startswith("a=crypto:") or line.startswith("a=remote-candidates:"):
            raise CallFailure("Unsupported call encryption or candidates.")
        if relay and line.startswith("o="):
            parts = line.split()
            if len(parts) != 6 or parts[3:5] != ["IN", "IP4"]:
                raise CallFailure("Unsupported call origin.")
            parts[5] = "0.0.0.0"
            line = " ".join(parts)
        if line.startswith("c=") and line not in ("c=IN IP4 0.0.0.0", f"c=IN IP4 {address}"):
            if not local:
                raise CallFailure("Call address is not on the selected connection.")
            line = "c=IN IP4 0.0.0.0"
        if line.startswith("a=rtcp:"):
            if not local and line != "a=rtcp:9 IN IP4 0.0.0.0":
                raise CallFailure("Unsupported call RTCP address.")
            if local:
                line = "a=rtcp:9 IN IP4 0.0.0.0"
        if line.startswith("a=candidate:"):
            parts = line.split()
            allowed = (len(parts) >= 8 and parts[1] == "1"
                       and parts[2].lower() == "udp" and parts[4] == address
                       and parts[5].isdigit() and 1 <= int(parts[5]) <= 65535
                       and parts[6] == "typ" and parts[7] == ("relay" if relay else "host"))
            if not allowed:
                if local:
                    continue
                raise CallFailure("Call candidate is not on the selected connection.")
            if relay:
                line = " ".join(parts[:8])
            candidates += 1
        result.append(line)
    if (audio != 1 or fingerprints != 1 or candidates == 0
            or ice_users != 1 or ice_passwords != 1 or rtcp_mux != 1):
        raise CallFailure("No supported encrypted audio path.")
    return "\r\n".join(result) + "\r\n"


class VoiceCall:
    def __init__(self, local_address, remote_address, turn=None, on_description=None,
                 on_connected=None, on_failure=None, test_audio=False):
        Gst.init(None)
        self.local_address = local_address
        self.remote_address = remote_address
        self.turn = turn
        self.on_description = on_description
        self.on_connected = on_connected
        self.on_failure = on_failure
        self.closed = False
        self.test_audio = test_audio
        self.local_set = False
        self.gathering_complete = False
        self.description_sent = False
        self.connected = False
        self.remote_fingerprint = None
        self.pipeline = Gst.Pipeline.new("remus-call")
        self.bus = self.pipeline.get_bus()
        self.bus.add_signal_watch()
        self.bus.connect("message::error", self._bus_error)
        self.webrtc = self._element("webrtcbin")
        self.pipeline.add(self.webrtc)
        self.webrtc.connect("notify::ice-gathering-state", self._gathering_changed)
        self.webrtc.connect("notify::connection-state", self._connection_changed)
        self.webrtc.connect("pad-added", self._incoming_pad)
        if turn is not None:
            username = quote(turn["username"], safe="")
            password = quote(turn["password"], safe="")
            self.webrtc.set_property(
                "turn-server", f"turn://{username}:{password}@{turn['address']}:{turn['port']}")
            self.webrtc.set_property("ice-transport-policy",
                                     GstWebRTC.WebRTCICETransportPolicy.RELAY)
        self.source = self._element("audiotestsrc" if test_audio else "pulsesrc")
        if test_audio:
            self.source.set_property("is-live", True)
        # The microphone stays closed until _connected() has verified the contact.
        self.source.set_locked_state(True)
        convert = self._element("audioconvert")
        resample = self._element("audioresample")
        encoder = self._element("opusenc")
        encoder.set_property("audio-type", 2049)
        self.volume = self._element("volume")
        payloader = self._element("rtpopuspay")
        queue = self._element("queue")
        self.codec = self._element("capsfilter")
        self._set_payload_type(96)
        elements = (self.source, self.volume, convert, resample, encoder, payloader, queue, self.codec)
        for element in elements:
            self.pipeline.add(element)
        for first, second in zip(elements, elements[1:]):
            if not first.link(second):
                raise CallFailure("Could not construct call audio pipeline.")
        sink = self.webrtc.request_pad_simple("sink_%u")
        if sink is None or self.codec.get_static_pad("src").link(sink) != Gst.PadLinkReturn.OK:
            raise CallFailure("Could not attach microphone to call.")
        self.pipeline.set_state(Gst.State.PLAYING)

    @staticmethod
    def _element(name):
        element = Gst.ElementFactory.make(name)
        if element is None:
            raise CallFailure(f"Required GStreamer element is unavailable: {name}")
        return element

    def _set_payload_type(self, number):
        # Complete, because the call is described before the source has started.
        self.codec.set_property("caps", Gst.Caps.from_string(
            "application/x-rtp,media=audio,encoding-name=OPUS,clock-rate=48000,encoding-params=(string)2,"
            f"payload={number},ssrc=(uint){secrets.randbits(32)}"))

    def offer(self):
        promise = Gst.Promise.new_with_change_func(self._offer_created)
        self.webrtc.emit("create-offer", None, promise)

    def answer(self, sdp):
        self._set_remote("offer", sdp, self._create_answer)

    def receive_answer(self, sdp):
        self._set_remote("answer", sdp)

    def set_muted(self, muted):
        self.volume.set_property("mute", muted)

    def _offer_created(self, promise):
        reply = promise.get_reply()
        if reply is None:
            return self._fail("Call offer could not be created.")
        description = reply.get_value("offer")
        self.webrtc.emit(
            "set-local-description", description,
            Gst.Promise.new_with_change_func(self._local_description_set))

    def _create_answer(self):
        self.webrtc.emit("create-answer", None,
                         Gst.Promise.new_with_change_func(self._answer_created))

    def _answer_created(self, promise):
        reply = promise.get_reply()
        if reply is None:
            return self._fail("Call answer could not be created.")
        description = reply.get_value("answer")
        self.webrtc.emit(
            "set-local-description", description,
            Gst.Promise.new_with_change_func(self._local_description_set))

    def _local_description_set(self, _promise):
        self.local_set = True
        self._maybe_send_description()

    def _set_remote(self, kind, sdp, after=None):
        try:
            checked = restrict_sdp(
                sdp, self.turn["address"] if self.turn else self.remote_address,
                False, self.turn is not None)
            self.remote_fingerprint = re.search(
                r"^a=fingerprint:sha-256 (\S+)", checked, re.MULTILINE).group(1)
            if kind == "offer":
                # Earlier Linux versions leave out the "/2".
                opus = re.search(r"^a=rtpmap:(\d{1,3}) opus/48000(?:/2)?\r", checked, re.MULTILINE | re.IGNORECASE)
                if opus is None:
                    raise CallFailure("The contact offers no supported call audio.")
                self._set_payload_type(opus.group(1))
            result, message = GstSdp.SDPMessage.new_from_text(checked)
            if result != GstSdp.SDPResult.OK:
                raise CallFailure("Call description could not be decoded.")
            description_type = (GstWebRTC.WebRTCSDPType.OFFER if kind == "offer"
                                else GstWebRTC.WebRTCSDPType.ANSWER)
            description = GstWebRTC.WebRTCSessionDescription.new(description_type, message)
            promise = Gst.Promise.new_with_change_func(
                lambda _promise: after() if after is not None else None)
            self.webrtc.emit("set-remote-description", description, promise)
        except (CallFailure, GLib.Error, TypeError, ValueError) as error:
            self._fail(str(error))

    def _gathering_changed(self, *_args):
        if self.webrtc.get_property("ice-gathering-state") == GstWebRTC.WebRTCICEGatheringState.COMPLETE:
            self.gathering_complete = True
            self._maybe_send_description()

    def _maybe_send_description(self):
        if self.closed or not self.local_set or not self.gathering_complete or self.description_sent:
            return
        try:
            description = self.webrtc.get_property("local-description")
            if description is None:
                raise CallFailure("Call description is unavailable.")
            local = description.sdp.as_text()
            checked = restrict_sdp(
                local, self.turn["address"] if self.turn else self.local_address,
                True, self.turn is not None)
            self.description_sent = True
            kind = ("offer" if description.type == GstWebRTC.WebRTCSDPType.OFFER
                    else "answer")
            self._on_main_thread(self.on_description, kind, checked)
        except (CallFailure, AttributeError) as error:
            self._fail(str(error))

    def _incoming_pad(self, _webrtc, pad):
        if pad.direction != Gst.PadDirection.SRC or pad.is_linked() or not self._verify_contact():
            return
        # Calls use Opus. Nothing else is decoded, whatever the contact sends.
        elements = [self._element(name) for name in (
            "rtpopusdepay", "opusdec", "audioconvert", "audioresample",
            "fakesink" if self.test_audio else "autoaudiosink")]
        for element in elements:
            self.pipeline.add(element)
        for first, second in zip(elements, elements[1:]):
            first.link(second)
        for element in reversed(elements):
            element.sync_state_with_parent()
        if pad.link(elements[0].get_static_pad("sink")) != Gst.PadLinkReturn.OK:
            self._fail("Could not receive call audio.")

    def _connection_changed(self, *_args):
        state = self.webrtc.get_property("connection-state")
        if state == GstWebRTC.WebRTCPeerConnectionState.CONNECTED:
            self._on_main_thread(self._connected)
        elif state in (GstWebRTC.WebRTCPeerConnectionState.FAILED,
                       GstWebRTC.WebRTCPeerConnectionState.DISCONNECTED):
            self._fail("Call connection was lost.")

    def _connected(self):
        if self.connected or not self._verify_contact():
            return
        self.connected = True
        self.source.set_locked_state(False)
        self.source.sync_state_with_parent()
        self.on_connected()

    def _verify_contact(self):
        """Compare the certificate in use with the description; webrtcbin accepts any."""
        transceiver = self.webrtc.emit("get-transceiver", 0)
        transport = transceiver.get_property("receiver").get_property("transport")
        certificate = transport.get_property("remote-certificate")
        if (certificate and hashlib.sha256(ssl.PEM_cert_to_DER_cert(certificate)).digest()
                == bytes.fromhex(self.remote_fingerprint.replace(":", ""))):
            return True
        self._fail("The other device is not your contact's. Your microphone stayed off.")
        return False

    def _bus_error(self, _bus, message):
        error, _debug = message.parse_error()
        self._fail(str(error))

    def _on_main_thread(self, action, *args):
        """GStreamer calls back on its own threads, which can neither close the pipeline nor touch Remus' state."""
        def run():
            if not self.closed:
                action(*args)
        GLib.idle_add(run)

    def _fail(self, message):
        self._on_main_thread(self._failed, message)

    def _failed(self, message):
        self.close()
        self.on_failure(message)

    def close(self):
        if self.closed:
            return
        self.closed = True
        self.pipeline.set_state(Gst.State.NULL)
        self.bus.remove_signal_watch()
