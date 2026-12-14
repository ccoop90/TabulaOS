package org.tabula.remus;

import static org.junit.Assert.*;

import org.junit.Test;

import java.io.IOException;

public class CallProtocolTest {
    private static final String SDP = "v=0\r\n"
        + "a=fingerprint:sha-256 " + "AA:".repeat(31) + "AA\r\n"
        + "m=audio 9 UDP/TLS/RTP/SAVPF 111\r\n"
        + "c=IN IP4 0.0.0.0\r\n"
        + "a=ice-ufrag:test\r\n"
        + "a=ice-pwd:password\r\n"
        + "a=rtcp-mux\r\n"
        + "a=candidate:1 1 udp 123 192.168.1.10 12345 typ host\r\n"
        + "a=candidate:2 1 udp 123 10.1.1.1 12345 typ host\r\n";

    @Test
    public void restrictsCandidatesToSelectedWifiPeer() throws Exception {
        String sdp = CallSdp.restrict(SDP, "192.168.1.10", true);
        assertTrue(sdp.contains("192.168.1.10"));
        assertFalse(sdp.contains("10.1.1.1"));
        assertEquals(sdp, CallSdp.restrict(sdp, "192.168.1.10", false));
        try {
            CallSdp.restrict(SDP, "192.168.1.10", false);
            fail("Other network candidate accepted");
        } catch (IOException expected) {
            assertNotNull(expected.getMessage());
        }
        for (String invalid : new String[] {
                SDP.replace("m=audio", "m=video"),
                SDP.replace("sha-256", "sha-1"),
                SDP.replace("192.168.1.10", "192.168.1.11") }) {
            try {
                CallSdp.restrict(invalid, "192.168.1.10", true);
                fail("Unsafe call description accepted");
            } catch (IOException expected) {
                assertNotNull(expected.getMessage());
            }
        }
    }

    @Test
    public void validatesCallSignals() throws Exception {
        String id = CallSignal.newId();
        CallSignal decoded = CallSignal.decode(new CallSignal(id, "offer", SDP).encode());
        assertEquals(id, decoded.id);
        assertEquals("offer", decoded.type);
        assertEquals(SDP, decoded.payload);
        for (String type : new String[] {"bad", "hangup"}) {
            try {
                new CallSignal(id, type, SDP);
                fail("Invalid signal accepted");
            } catch (IOException expected) {
                assertNotNull(expected.getMessage());
            }
        }
    }

    @Test
    public void relayDescriptionsOnlyExposeConfiguredTurnCandidates() throws Exception {
        String sdp = SDP + "a=candidate:3 1 udp 123 203.0.113.1 50000 typ relay"
            + " raddr 192.168.1.10 rport 12345 generation 0\r\n";
        String restricted = CallSdp.restrictRelay(sdp, "203.0.113.1", true);
        assertTrue(restricted.contains("203.0.113.1 50000 typ relay\r\n"));
        assertFalse(restricted.contains("192.168.1.10"));
        assertFalse(restricted.contains("10.1.1.1"));
        assertFalse(restricted.contains("raddr"));
        assertEquals(restricted, CallSdp.restrictRelay(restricted, "203.0.113.1", false));
        for (String invalid : new String[] {
                sdp,
                restricted.replace("203.0.113.1", "203.0.113.2"),
                restricted.replace("typ relay", "typ host") }) {
            try {
                CallSdp.restrictRelay(invalid, "203.0.113.1", false);
                fail("Unsafe relay candidate accepted");
            } catch (IOException expected) {
                assertNotNull(expected.getMessage());
            }
        }
    }
}
