package org.tabula.remus;

import static org.junit.Assert.*;

import org.junit.Test;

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

public class OrbotProxyTest {
    @Test
    public void proxyResolvesDestinationAndCarriesData() throws Exception {
        try (ServerSocket proxy = loopbackServer()) {
            ExecutorService worker = Executors.newSingleThreadExecutor();
            try {
                Future<String> request = worker.submit(() -> {
                    try (Socket client = proxy.accept()) {
                        client.setSoTimeout(3000);
                        DataInputStream input = new DataInputStream(client.getInputStream());
                        DataOutputStream output = new DataOutputStream(client.getOutputStream());
                        assertEquals(5, input.readUnsignedByte());
                        byte[] methods = new byte[input.readUnsignedByte()];
                        input.readFully(methods);
                        output.write(new byte[]{5, 0});
                        output.flush();
                        assertEquals(5, input.readUnsignedByte());
                        assertEquals(1, input.readUnsignedByte());
                        assertEquals(0, input.readUnsignedByte());
                        assertEquals(3, input.readUnsignedByte());
                        byte[] host = new byte[input.readUnsignedByte()];
                        input.readFully(host);
                        int port = input.readUnsignedShort();
                        output.write(new byte[]{5, 0, 0, 1, 0, 0, 0, 0, 0, 0});
                        output.flush();
                        assertEquals(42, input.readUnsignedByte());
                        output.writeByte(43);
                        output.flush();
                        return new String(host, StandardCharsets.US_ASCII) + ":" + port;
                    }
                });
                try (Socket socket = OrbotProxy.socket(proxy.getLocalPort())) {
                    OrbotProxy.connect(socket, "nonexistent.invalid", 41415);
                    socket.getOutputStream().write(42);
                    assertEquals(43, socket.getInputStream().read());
                }
                assertEquals("nonexistent.invalid:41415", request.get(5, TimeUnit.SECONDS));
            } finally {
                worker.shutdownNow();
            }
        }
    }

    @Test
    public void unavailableProxyNeverFallsBackToDestination() throws Exception {
        try (ServerSocket destination = loopbackServer(); ServerSocket reserved = loopbackServer()) {
            int proxyPort = reserved.getLocalPort();
            reserved.close();
            destination.setSoTimeout(500);
            Socket socket = OrbotProxy.socket(proxyPort);
            assertThrows(IOException.class,
                () -> OrbotProxy.connect(socket, "127.0.0.1", destination.getLocalPort()));
            assertTrue(socket.isClosed());
            assertThrows(SocketTimeoutException.class, destination::accept);
        }
    }

    @Test
    public void invalidDestinationClosesSocketWithoutConnecting() throws Exception {
        try (ServerSocket proxy = loopbackServer()) {
            proxy.setSoTimeout(500);
            Socket socket = OrbotProxy.socket(proxy.getLocalPort());
            assertThrows(IOException.class, () -> OrbotProxy.connect(socket, "bad host", 80));
            assertTrue(socket.isClosed());
            assertThrows(SocketTimeoutException.class, proxy::accept);
        }
    }

    private static ServerSocket loopbackServer() throws IOException {
        ServerSocket server = new ServerSocket();
        server.bind(new InetSocketAddress(InetAddress.getByAddress(new byte[]{127, 0, 0, 1}), 0));
        return server;
    }
}
