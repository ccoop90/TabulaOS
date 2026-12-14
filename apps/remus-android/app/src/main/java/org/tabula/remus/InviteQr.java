package org.tabula.remus;

final class InviteQr {
    private static final String PREFIX = "tabula-remus:invite:v1:";
    final String key;
    final SetupQr setup;

    InviteQr(String key, SetupQr setup) {
        this.key = KeyQr.decode("tabula-remus:key:v1:" + key).key;
        if (setup == null) throw new IllegalArgumentException("Missing server setup");
        this.setup = setup;
    }

    String encode() {
        return PREFIX + key + ":" + setup.encode();
    }

    static boolean isInvite(String payload) {
        return payload != null && payload.startsWith(PREFIX);
    }

    static InviteQr decode(String payload) {
        if (!isInvite(payload)) throw new IllegalArgumentException("Invalid invitation");
        String contents = payload.substring(PREFIX.length());
        int separator = contents.indexOf(':');
        if (separator < 0) throw new IllegalArgumentException("Invalid invitation");
        return new InviteQr(contents.substring(0, separator), SetupQr.decode(contents.substring(separator + 1)));
    }
}
