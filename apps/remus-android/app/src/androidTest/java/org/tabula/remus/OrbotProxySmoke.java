package org.tabula.remus;

import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.ServerSocket;
import java.net.Socket;
import java.net.SocketTimeoutException;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.concurrent.TimeUnit;

import javax.net.ssl.SSLSocket;
import javax.net.ssl.SSLSocketFactory;

final class OrbotProxySmoke {
    static String run() {
        try {
            testUnresolvedDestination();
            testNoDirectFallback();
            OrbotRelaySmoke.validatePairFixtures();
            return "PASS: Android SOCKS proxy fails closed and pair test identities differ";
        } catch (Exception | AssertionError error) {
            return "FAIL: Android SOCKS proxy test: " + error;
        }
    }

    static String runLive(String host) {
        try (SSLSocket socket = AutoRelayTransport.openViaOrbot(null, host, 41415, false,
                (SSLSocketFactory) SSLSocketFactory.getDefault())) {
            if (!"HTTPS".equals(socket.getSSLParameters().getEndpointIdentificationAlgorithm())) {
                throw new IOException("TLS hostname verification was not enabled");
            }
            return "PASS: relay transport established verified TLS through Orbot";
        } catch (IOException | RuntimeException error) {
            return "FAIL: Orbot relay connectivity: " + error;
        }
    }

    private static void testUnresolvedDestination() throws Exception {
        try (ServerSocket proxy = loopbackServer()) {
            ExecutorService worker = Executors.newSingleThreadExecutor();
            try {
                Future<String> request = worker.submit(() -> {
                    try (Socket client = proxy.accept()) {
                        client.setSoTimeout(5000);
                        DataInputStream input = new DataInputStream(client.getInputStream());
                        DataOutputStream output = new DataOutputStream(client.getOutputStream());
                        if (input.readUnsignedByte() != 5) throw new IOException("Not SOCKS5");
                        byte[] methods = new byte[input.readUnsignedByte()];
                        input.readFully(methods);
                        output.write(new byte[]{5, 0});
                        output.flush();
                        if (input.readUnsignedByte() != 5 || input.readUnsignedByte() != 1
                                || input.readUnsignedByte() != 0 || input.readUnsignedByte() != 3) {
                            throw new IOException("Destination was not an unresolved hostname");
                        }
                        byte[] host = new byte[input.readUnsignedByte()];
                        input.readFully(host);
                        int port = input.readUnsignedShort();
                        output.write(new byte[]{5, 0, 0, 1, 0, 0, 0, 0, 0, 0});
                        output.flush();
                        if (input.readUnsignedByte() != 42) throw new IOException("Proxy payload mismatch");
                        output.writeByte(43);
                        output.flush();
                        return new String(host, StandardCharsets.US_ASCII) + ":" + port;
                    }
                });
                try (Socket socket = OrbotProxy.socket(proxy.getLocalPort())) {
                    OrbotProxy.connect(socket, "nonexistent.invalid", 41415);
                    socket.setSoTimeout(5000);
                    socket.getOutputStream().write(42);
                    if (socket.getInputStream().read() != 43) throw new IOException("Proxy response mismatch");
                }
                if (!"nonexistent.invalid:41415".equals(request.get(5, TimeUnit.SECONDS))) {
                    throw new IOException("Proxy destination mismatch");
                }
            } finally {
                worker.shutdownNow();
            }
        }
    }

    private static void testNoDirectFallback() throws Exception {
        try (ServerSocket destination = loopbackServer(); ServerSocket reserved = loopbackServer()) {
            int proxyPort = reserved.getLocalPort();
            reserved.close();
            destination.setSoTimeout(500);
            Socket socket = OrbotProxy.socket(proxyPort);
            try {
                OrbotProxy.connect(socket, "127.0.0.1", destination.getLocalPort());
                throw new IOException("Connection succeeded without a proxy");
            } catch (IOException expected) {
                if (!socket.isClosed()) throw new IOException("Failed proxy socket remained open", expected);
            }
            try (Socket unexpected = destination.accept()) {
                throw new IOException("A direct fallback connection was attempted");
            } catch (SocketTimeoutException expected) {
                // No direct connection reached the destination.
            }
        }
    }

    private static ServerSocket loopbackServer() throws IOException {
        ServerSocket server = new ServerSocket();
        server.bind(new InetSocketAddress(InetAddress.getByAddress(new byte[]{127, 0, 0, 1}), 0));
        return server;
    }

    private OrbotProxySmoke() {}
}
