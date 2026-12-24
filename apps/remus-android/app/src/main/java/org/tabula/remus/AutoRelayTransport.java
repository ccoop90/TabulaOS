package org.tabula.remus;

import android.net.Network;

import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.net.InetSocketAddress;
import java.net.Socket;
import java.nio.charset.StandardCharsets;
import javax.net.ssl.SSLParameters;
import javax.net.ssl.SSLSocket;
import javax.net.ssl.SSLSocketFactory;

final class AutoRelayTransport {
    interface Connector {
        Connected connect(Network network, RemusConnection connection, String host, int port,
            byte[] peer, String turnAddress, int turnPort) throws IOException;
    }

    static final class Connected {
        final Socket socket;
        final TurnSettings turn;
        Connected(Socket socket, TurnSettings turn) {
            this.socket = socket;
            this.turn = turn;
        }
    }

    static Connected connect(Network network, RemusConnection connection, String host, int port,
            byte[] peer, String turnAddress, int turnPort) throws IOException {
        return connect(network, connection, host, port, peer, turnAddress, turnPort,
            (SSLSocketFactory) SSLSocketFactory.getDefault());
    }

    static Connected connect(Network network, RemusConnection connection, String host, int port,
            byte[] peer, String turnAddress, int turnPort, SSLSocketFactory factory) throws IOException {
        return connect(network, connection, host, port, peer, turnAddress, turnPort, factory, false);
    }

    static Connected connectViaOrbot(RemusConnection connection, String host, int port,
            byte[] peer, String turnAddress, int turnPort, SSLSocketFactory factory) throws IOException {
        return connect(null, connection, host, port, peer, turnAddress, turnPort, factory, true);
    }

    private static Connected connect(Network network, RemusConnection connection, String host, int port,
            byte[] peer, String turnAddress, int turnPort, SSLSocketFactory factory, boolean orbot) throws IOException {
        SSLSocket socket = orbot ? openViaOrbot(connection, host, port, true, factory)
            : open(network, connection, host, port, true, factory);
        try {
            authenticate(socket, connection, "TRLY3", peer);
            socket.setSoTimeout(130000);
            TurnSettings turn = readTurn(socket, turnAddress, turnPort);
            return new Connected(socket, turn);
        } catch (IOException | RuntimeException error) {
            socket.close();
            throw error;
        }
    }

    static TurnSettings refreshTurn(Network network, RemusConnection connection, String host,
            int port, String turnAddress, int turnPort) throws IOException {
        return refreshTurn(network, connection, host, port, turnAddress, turnPort,
            (SSLSocketFactory) SSLSocketFactory.getDefault());
    }

    static TurnSettings refreshTurn(Network network, RemusConnection connection, String host,
            int port, String turnAddress, int turnPort, SSLSocketFactory factory) throws IOException {
        try (SSLSocket socket = open(network, connection, host, port, false,
                factory)) {
            authenticate(socket, connection, "TAUT1", new byte[32]);
            return readTurn(socket, turnAddress, turnPort);
        }
    }

    static SSLSocket open(Network network, RemusConnection connection, String host, int port,
            boolean session, SSLSocketFactory factory) throws IOException {
        Socket raw = network.getSocketFactory().createSocket();
        return open(raw, connection, host, port, session, factory, false);
    }

    static SSLSocket openViaOrbot(RemusConnection connection, String host, int port,
            boolean session, SSLSocketFactory factory) throws IOException {
        Socket raw = OrbotProxy.socket();
        return open(raw, connection, host, port, session, factory, true);
    }

    private static SSLSocket open(Socket raw, RemusConnection connection, String host, int port,
            boolean session, SSLSocketFactory factory, boolean orbot) throws IOException {
        try {
            if (session) connection.setSocket(raw);
            if (orbot) OrbotProxy.connect(raw, host, port);
            else raw.connect(new InetSocketAddress(host, port), 10000);
            SSLSocket socket = (SSLSocket) factory.createSocket(raw, host, port, true);
            if (session) connection.setSocket(socket);
            SSLParameters parameters = socket.getSSLParameters();
            parameters.setEndpointIdentificationAlgorithm("HTTPS");
            socket.setSSLParameters(parameters);
            socket.setSoTimeout(10000);
            socket.startHandshake();
            return socket;
        } catch (IOException | RuntimeException error) {
            raw.close();
            throw error;
        }
    }

    static void authenticate(SSLSocket socket, RemusConnection connection, String magic,
            byte[] peer) throws IOException {
        if (peer.length != 32) throw new IOException("Invalid contact identity");
        byte[] own = connection.publicKey();
        DataOutputStream output = new DataOutputStream(socket.getOutputStream());
        output.write(magic.getBytes(StandardCharsets.US_ASCII));
        output.write(own);
        output.write(peer);
        output.flush();
        DataInputStream input = new DataInputStream(socket.getInputStream());
        byte[] ephemeral = new byte[32];
        byte[] nonce = new byte[32];
        input.readFully(ephemeral);
        input.readFully(nonce);
        try {
            output.write(connection.relayAuthProof(ephemeral, nonce, peer));
            output.flush();
        } catch (IllegalStateException error) {
            throw new IOException("Could not verify device identity", error);
        }
    }

    private static TurnSettings readTurn(SSLSocket socket, String address, int port) throws IOException {
        DataInputStream input = new DataInputStream(socket.getInputStream());
        if (input.readUnsignedByte() != 1) throw new IOException("Server rejected the connection");
        String username = input.readUTF();
        String password = input.readUTF();
        if (username.isEmpty() || username.length() > 256 || password.isEmpty() || password.length() > 256) {
            throw new IOException("Invalid calling credentials");
        }
        return new TurnSettings(address, port, username, password);
    }

    private AutoRelayTransport() {}
}
