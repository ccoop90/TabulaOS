package org.tabula.remus;

import java.io.UnsupportedEncodingException;
import java.net.URLDecoder;
import java.net.URLEncoder;

final class SetupQr {
    private static final String PREFIX = "tabula-remus:setup:v1:";
    final String host, room, address, user, password;
    final int relayPort, turnPort;

    SetupQr(String host, int relayPort, String room, String address, int turnPort,
            String user, String password) {
        if (host == null || !host.matches("[A-Za-z0-9.-]{1,253}")
                || relayPort < 1 || relayPort > 65535
                || room == null || !room.matches("[0-9a-f]{64}")
                || !validAddress(address) || turnPort < 1 || turnPort > 65535
                || user == null || user.trim().isEmpty() || user.length() > 256
                || password == null || password.isEmpty() || password.length() > 256) {
            throw new IllegalArgumentException("Invalid server configuration");
        }
        this.host = host;
        this.relayPort = relayPort;
        this.room = room;
        this.address = address;
        this.turnPort = turnPort;
        this.user = user;
        this.password = password;
    }

    static SetupQr decode(String text) {
        if (text == null || !text.startsWith(PREFIX)) throw new IllegalArgumentException("Invalid setup QR");
        String[] parts = text.substring(PREFIX.length()).split(":", -1);
        if (parts.length != 7) throw new IllegalArgumentException("Invalid setup QR");
        try {
            return new SetupQr(parts[0], Integer.parseInt(parts[1]), parts[2], parts[3],
                Integer.parseInt(parts[4]), URLDecoder.decode(parts[5], "UTF-8"),
                URLDecoder.decode(parts[6], "UTF-8"));
        } catch (NumberFormatException | UnsupportedEncodingException error) {
            throw new IllegalArgumentException("Invalid setup", error);
        }
    }

    String encode() {
        try {
            return PREFIX + host + ":" + relayPort + ":" + room + ":" + address + ":"
                + turnPort + ":" + URLEncoder.encode(user, "UTF-8") + ":" + URLEncoder.encode(password, "UTF-8");
        } catch (UnsupportedEncodingException error) {
            throw new IllegalStateException("UTF-8 is unavailable", error);
        }
    }

    private static boolean validAddress(String value) {
        if (value == null) return false;
        String[] parts = value.split("\\.", -1);
        if (parts.length != 4) return false;
        for (String part : parts) {
            if (!part.matches("[0-9]{1,3}") || Integer.parseInt(part) > 255) return false;
        }
        return true;
    }
}
