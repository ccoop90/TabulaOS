package org.tabula.remus;

import android.net.Network;

import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.security.SecureRandom;
import java.util.List;
import javax.net.ssl.SSLSocket;
import javax.net.ssl.SSLSocketFactory;

final class TransientCallTransport implements AutoCloseable {
    private static final SecureRandom RANDOM = new SecureRandom();
    private final Network network;
    private final RemusConnection identity;
    private final String host;
    private final int port;
    private final SSLSocketFactory factory;
    private SSLSocket active;
    private boolean closed;

    TransientCallTransport(Network network, RemusConnection identity, String host, int port) {
        this(network, identity, host, port, (SSLSocketFactory) SSLSocketFactory.getDefault());
    }

    TransientCallTransport(Network network, RemusConnection identity, String host, int port,
            SSLSocketFactory factory) {
        this.network = network;
        this.identity = identity;
        this.host = host;
        this.port = port;
        this.factory = factory;
    }

    MailboxTransport.Entry listen(List<byte[]> contacts) throws IOException {
        return listen(contacts, () -> {});
    }

    MailboxTransport.Entry listen(List<byte[]> contacts, Runnable registered) throws IOException {
        if (contacts == null || contacts.size() > 256) throw new IOException("Too many call contacts");
        SSLSocket socket = connect(new byte[32]);
        try (socket) {
            DataOutputStream output = new DataOutputStream(socket.getOutputStream());
            byte[] salt = new byte[32];
            RANDOM.nextBytes(salt);
            output.write(salt);
            output.writeShort(contacts.size());
            for (byte[] contact : contacts) {
                if (contact == null || contact.length != 32) throw new IOException("Invalid call contact");
                output.write(identity.callAlertToken(contact, salt, false));
            }
            output.flush();
            DataInputStream input = new DataInputStream(socket.getInputStream());
            if (input.readUnsignedByte() != 1) throw new IOException("Call listener was rejected");
            registered.run();
            socket.setSoTimeout(35_000);
            int status = input.readUnsignedByte();
            if (status == 0) return null;
            if (status != 1) throw new IOException("Invalid call listener response");
            byte[] sender = new byte[32];
            byte[] id = new byte[16];
            input.readFully(sender);
            input.readFully(id);
            int length = input.readUnsignedShort();
            if (length < 96 || length > 512) throw new IOException("Invalid call alert length");
            byte[] ciphertext = new byte[length];
            input.readFully(ciphertext);
            return new MailboxTransport.Entry(sender, id, System.currentTimeMillis(), ciphertext);
        } finally {
            clearActive(socket);
        }
    }

    boolean send(byte[] recipient, byte[] id, byte[] ciphertext) throws IOException {
        if (recipient == null || recipient.length != 32 || id == null || id.length != 16
                || ciphertext == null || ciphertext.length < 96 || ciphertext.length > 512) {
            throw new IOException("Invalid call alert");
        }
        SSLSocket socket = connect(recipient);
        try (socket) {
            DataInputStream input = new DataInputStream(socket.getInputStream());
            byte[] salt = new byte[32];
            input.readFully(salt);
            DataOutputStream output = new DataOutputStream(socket.getOutputStream());
            output.write(identity.callAlertToken(recipient, salt, true));
            output.write(id);
            output.writeShort(ciphertext.length);
            output.write(ciphertext);
            output.flush();
            int status = input.readUnsignedByte();
            if (status == 0) return false;
            if (status == 1) return true;
            throw new IOException("Invalid call alert response");
        } finally {
            clearActive(socket);
        }
    }

    private SSLSocket connect(byte[] target) throws IOException {
        SSLSocket socket = AutoRelayTransport.open(network, identity, host, port, false, factory);
        synchronized (this) {
            if (closed || active != null) {
                socket.close();
                throw new IOException("Call alert transport is unavailable");
            }
            active = socket;
        }
        try {
            AutoRelayTransport.authenticate(socket, identity, "TCAL1", target);
            return socket;
        } catch (IOException | RuntimeException error) {
            socket.close();
            clearActive(socket);
            throw error;
        }
    }

    private synchronized void clearActive(SSLSocket socket) {
        if (active == socket) active = null;
    }

    @Override public synchronized void close() throws IOException {
        closed = true;
        if (active != null) active.close();
    }
}
