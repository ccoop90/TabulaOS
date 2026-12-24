package org.tabula.remus;

import java.io.IOException;

final class CallSdp {
    static String restrict(String sdp, String address, boolean local) throws IOException {
        return restrict(sdp, address, local, false);
    }

    static String restrictRelay(String sdp, String address, boolean local) throws IOException {
        return restrict(sdp, address, local, true);
    }

    private static String restrict(String sdp, String address, boolean local, boolean relay) throws IOException {
        if (sdp == null || sdp.length() > 15000 || address == null) throw new IOException("Invalid call description.");
        StringBuilder result = new StringBuilder();
        int audio = 0;
        int candidates = 0;
        int fingerprints = 0;
        int iceUsers = 0;
        int icePasswords = 0;
        int rtcpMux = 0;
        for (String line : sdp.split("\\r?\\n")) {
            if (line.isEmpty()) continue;
            if (line.indexOf('\r') >= 0 || line.indexOf('\0') >= 0) throw new IOException("Malformed call description.");
            if (line.startsWith("m=")) {
                String[] parts = line.split(" +");
                if (parts.length < 4 || !parts[0].equals("m=audio")
                        || !parts[2].equals("UDP/TLS/RTP/SAVPF")) {
                    throw new IOException("Only encrypted audio calls are supported.");
                }
                audio++;
            }
            if (line.startsWith("a=fingerprint:")) {
                if (!line.matches("a=fingerprint:sha-256 ([0-9A-Fa-f]{2}:){31}[0-9A-Fa-f]{2}")) {
                    throw new IOException("Unsupported call fingerprint.");
                }
                fingerprints++;
            }
            if (line.startsWith("a=ice-ufrag:") && line.length() > 12) iceUsers++;
            if (line.startsWith("a=ice-pwd:") && line.length() > 10) icePasswords++;
            if (line.equals("a=rtcp-mux")) rtcpMux++;
            if (line.startsWith("a=crypto:")) throw new IOException("Unsupported call encryption.");
            if (line.startsWith("a=remote-candidates:")) throw new IOException("Unsupported call candidates.");
            if (relay && line.startsWith("o=")) {
                String[] parts = line.split(" +");
                if (parts.length != 6 || !parts[3].equals("IN") || !parts[4].equals("IP4")) {
                    throw new IOException("Unsupported call origin.");
                }
                parts[5] = "0.0.0.0";
                line = String.join(" ", parts);
            }
            if (line.startsWith("c=") && !line.equals("c=IN IP4 0.0.0.0")
                    && !line.equals("c=IN IP4 " + address)) {
                if (!local) throw new IOException("Call address is not on the selected connection.");
                line = "c=IN IP4 0.0.0.0";
            }
            if (line.startsWith("a=rtcp:")) {
                if (!local && !line.equals("a=rtcp:9 IN IP4 0.0.0.0")) {
                    throw new IOException("Unsupported call RTCP address.");
                }
                if (local) line = "a=rtcp:9 IN IP4 0.0.0.0";
            }
            if (line.startsWith("a=candidate:")) {
                String[] parts = line.split(" +");
                boolean allowed = parts.length >= 8 && parts[1].equals("1")
                    && parts[2].equalsIgnoreCase("udp") && parts[4].equals(address)
                    && parts[5].matches("[0-9]{1,5}") && Integer.parseInt(parts[5]) > 0
                    && Integer.parseInt(parts[5]) <= 65535 && parts[6].equals("typ")
                    && parts[7].equals(relay ? "relay" : "host");
                if (!allowed) {
                    if (local) continue;
                    throw new IOException("Call candidate is not on the selected connection.");
                }
                if (relay) line = String.join(" ", java.util.Arrays.copyOf(parts, 8));
                candidates++;
            }
            result.append(line).append("\r\n");
        }
        if (audio != 1 || fingerprints != 1 || candidates == 0
                || iceUsers != 1 || icePasswords != 1 || rtcpMux != 1) {
            throw new IOException("No supported audio path (audio=" + audio
                + ", fingerprints=" + fingerprints + ", candidates=" + candidates + ").");
        }
        return result.toString();
    }

    private CallSdp() {}
}
