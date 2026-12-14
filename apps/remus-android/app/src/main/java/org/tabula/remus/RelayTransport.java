package org.tabula.remus;

import android.net.Network;

import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.EOFException;
import java.io.IOException;
import java.net.InetSocketAddress;
import java.net.Socket;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import javax.crypto.Mac;
import javax.crypto.spec.SecretKeySpec;
import javax.net.ssl.SSLParameters;
import javax.net.ssl.SSLSocket;
import javax.net.ssl.SSLSocketFactory;

final class RelayTransport {
    static boolean initiatorFor(String ownKey, String peerKey) {
        int order = ownKey.compareToIgnoreCase(peerKey);
        if (order == 0) throw new IllegalArgumentException("Cannot connect to the same identity");
        return order < 0;
    }

    static Socket connect(Network network, RemusConnection connection, String host, int port,
            byte[] room, boolean initiator) throws IOException {
        return connect(network, connection, host, port, room, initiator,
            (SSLSocketFactory) SSLSocketFactory.getDefault());
    }

    static Socket connect(Network network, RemusConnection connection, String host, int port,
            byte[] room, boolean initiator, SSLSocketFactory factory) throws IOException {
        return connect(network, connection, host, port, room, null, initiator, factory);
    }

    static Socket connectContact(Network network, RemusConnection connection, String host, int port,
            byte[] room, byte[] ownKey, byte[] peerKey, boolean initiator) throws IOException {
        return connectContact(network, connection, host, port, room, ownKey, peerKey, initiator,
            (SSLSocketFactory) SSLSocketFactory.getDefault());
    }

    static Socket connectContact(Network network, RemusConnection connection, String host, int port,
            byte[] room, byte[] ownKey, byte[] peerKey, boolean initiator, SSLSocketFactory factory) throws IOException {
        byte[] route = routeFor(room, ownKey, peerKey);
        return connect(network, connection, host, port, room, route, initiator, factory);
    }

    static byte[] routeFor(byte[] room, byte[] first, byte[] second) throws IOException {
        if (room.length != 32 || first.length != 32 || second.length != 32) {
            throw new IOException("Invalid contact routing key");
        }
        int order = 0;
        for (int i = 0; i < first.length && order == 0; i++) {
            order = Integer.compare(first[i] & 0xff, second[i] & 0xff);
        }
        if (order == 0) throw new IOException("Cannot connect to the same identity");
        try {
            Mac mac = Mac.getInstance("HmacSHA256");
            mac.init(new SecretKeySpec(room, "HmacSHA256"));
            mac.update("tabula-remus-contact-route-v1".getBytes(StandardCharsets.US_ASCII));
            mac.update(order < 0 ? first : second);
            return mac.doFinal(order < 0 ? second : first);
        } catch (GeneralSecurityException error) {
            throw new IOException("Could not derive contact route", error);
        }
    }

    private static Socket connect(Network network, RemusConnection connection, String host, int port,
            byte[] room, byte[] route, boolean initiator, SSLSocketFactory factory) throws IOException {
        Socket raw = network.getSocketFactory().createSocket();
        connection.setSocket(raw);
        raw.connect(new InetSocketAddress(host, port), 10000);
        SSLSocket socket = (SSLSocket) factory.createSocket(raw, host, port, true);
        connection.setSocket(socket);
        SSLParameters parameters = socket.getSSLParameters();
        parameters.setEndpointIdentificationAlgorithm("HTTPS");
        socket.setSSLParameters(parameters);
        socket.setSoTimeout(130000);
        socket.startHandshake();
        DataOutputStream output = new DataOutputStream(socket.getOutputStream());
        output.write((route == null ? "TRLY1" : "TRLY2").getBytes(StandardCharsets.US_ASCII));
        output.write(room);
        if (route != null) output.write(route);
        output.writeByte(initiator ? 0 : 1);
        output.flush();
        try {
            if (new DataInputStream(socket.getInputStream()).readUnsignedByte() != 1) {
                throw new IOException("Relay rejected the connection.");
            }
        } catch (EOFException error) {
            throw new IOException("Relay rejected the room code or closed while waiting for the peer.", error);
        }
        return socket;
    }

    private RelayTransport() {}
}
