package org.tabula.remus;

import android.net.Network;

import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.IOException;

import javax.net.ssl.SSLSocket;
import javax.net.ssl.SSLSocketFactory;

final class InvitationTransport {
    static byte[] publish(Network network, RemusConnection identity, String host, int port)
            throws IOException {
        return publish(network, identity, host, port, (SSLSocketFactory) SSLSocketFactory.getDefault());
    }

    static byte[] publish(Network network, RemusConnection identity, String host, int port,
            SSLSocketFactory factory) throws IOException {
        try (SSLSocket socket = connect(network, identity, host, port, factory)) {
            DataOutputStream output = new DataOutputStream(socket.getOutputStream());
            output.writeByte(1);
            output.flush();
            DataInputStream input = new DataInputStream(socket.getInputStream());
            checkStatus(input, "Invitation quota exceeded");
            byte[] token = new byte[32];
            input.readFully(token);
            return token;
        }
    }

    static byte[] redeem(Network network, RemusConnection identity, String host, int port,
            byte[] token) throws IOException {
        return redeem(network, identity, host, port, token, (SSLSocketFactory) SSLSocketFactory.getDefault());
    }

    static byte[] redeem(Network network, RemusConnection identity, String host, int port,
            byte[] token, SSLSocketFactory factory) throws IOException {
        if (token == null || token.length != 32) throw new IOException("Invalid invitation token");
        try (SSLSocket socket = connect(network, identity, host, port, factory)) {
            DataOutputStream output = new DataOutputStream(socket.getOutputStream());
            output.writeByte(2);
            output.write(token);
            output.flush();
            DataInputStream input = new DataInputStream(socket.getInputStream());
            checkStatus(input, "Invitation is unavailable");
            byte[] publisher = new byte[32];
            input.readFully(publisher);
            return publisher;
        }
    }

    private static SSLSocket connect(Network network, RemusConnection identity, String host, int port,
            SSLSocketFactory factory) throws IOException {
        SSLSocket socket = AutoRelayTransport.open(network, identity, host, port, false, factory);
        try {
            AutoRelayTransport.authenticate(socket, identity, "TINV1", new byte[32]);
            return socket;
        } catch (IOException | RuntimeException error) {
            try {
                socket.close();
            } catch (IOException closeError) {
                error.addSuppressed(closeError);
            }
            throw error;
        }
    }

    private static void checkStatus(DataInputStream input, String unavailable) throws IOException {
        int status = input.readUnsignedByte();
        if (status == 1) return;
        if (status == 2) throw new IOException(unavailable);
        if (status == 4) throw new IOException("Relay traffic limit reached");
        throw new IOException("Invalid invitation response");
    }

    private InvitationTransport() {}
}
