package org.tabula.remus;

import java.io.IOException;
import java.net.IDN;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.Proxy;
import java.net.Socket;

final class OrbotProxy {
    private static final int SOCKS_PORT = 9050;
    private static final int TIMEOUT_MS = 10000;

    static Socket socket() throws IOException {
        return socket(SOCKS_PORT);
    }

    static Socket socket(int proxyPort) throws IOException {
        if (proxyPort < 1 || proxyPort > 65535) throw new IOException("Invalid Orbot proxy port");
        InetAddress loopback = InetAddress.getByAddress(new byte[]{127, 0, 0, 1});
        return new Socket(new Proxy(Proxy.Type.SOCKS, new InetSocketAddress(loopback, proxyPort)));
    }

    static void connect(Socket socket, String host, int port) throws IOException {
        try {
            if (host == null || host.isEmpty() || port < 1 || port > 65535) {
                throw new IOException("Invalid relay address");
            }
            String ascii;
            try {
                ascii = IDN.toASCII(host, IDN.USE_STD3_ASCII_RULES);
            } catch (IllegalArgumentException error) {
                throw new IOException("Invalid relay address", error);
            }
            if (ascii.isEmpty() || ascii.length() > 255) throw new IOException("Invalid relay address");
            socket.setSoTimeout(TIMEOUT_MS);
            socket.connect(InetSocketAddress.createUnresolved(ascii, port), TIMEOUT_MS);
            socket.setSoTimeout(0);
        } catch (IOException | RuntimeException error) {
            try {
                socket.close();
            } catch (IOException closeError) {
                error.addSuppressed(closeError);
            }
            throw error;
        }
    }

    private OrbotProxy() {}
}
