package org.tabula.remus;

final class TurnSettings {
    final String address;
    final int port;
    final String username;
    final String password;

    TurnSettings(String address, int port, String username, String password) {
        this.address = address;
        this.port = port;
        this.username = username;
        this.password = password;
    }
}
