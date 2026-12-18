package org.tabula.remus;

import java.io.IOException;
import java.util.UUID;

final class CallSignal {
    private static final String PREFIX = "\u0000tabula-remus-call:1:";
    final String id;
    final String type;
    final String payload;

    CallSignal(String id, String type, String payload) throws IOException {
        if (id == null || !id.matches("[0-9a-f]{32}")) throw new IOException("Invalid call ID.");
        if (!type.equals("offer") && !type.equals("answer") && !type.equals("decline")
                && !type.equals("hangup")) throw new IOException("Invalid call signal.");
        if (payload == null || payload.indexOf('\0') >= 0
                || ((type.equals("offer") || type.equals("answer")) != !payload.isEmpty())) {
            throw new IOException("Invalid call signal payload.");
        }
        this.id = id;
        this.type = type;
        this.payload = payload;
    }

    static String newId() {
        return UUID.randomUUID().toString().replace("-", "");
    }

    static byte[] idBytes(String id) throws IOException {
        if (id == null || !id.matches("[0-9a-f]{32}")) throw new IOException("Invalid call ID.");
        byte[] bytes = new byte[16];
        for (int i = 0; i < bytes.length; i++) {
            bytes[i] = (byte) Integer.parseInt(id.substring(i * 2, i * 2 + 2), 16);
        }
        return bytes;
    }

    String encode() {
        return PREFIX + id + ":" + type + ":" + payload;
    }

    static boolean isSignal(String message) {
        return message.startsWith(PREFIX);
    }

    static CallSignal decode(String message) throws IOException {
        if (!isSignal(message)) throw new IOException("Not a call signal.");
        String[] parts = message.substring(PREFIX.length()).split(":", 3);
        if (parts.length != 3) throw new IOException("Malformed call signal.");
        return new CallSignal(parts[0], parts[1], parts[2]);
    }
}
