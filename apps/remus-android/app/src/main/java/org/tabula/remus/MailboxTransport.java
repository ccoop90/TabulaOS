package org.tabula.remus;

import android.net.Network;

import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.util.ArrayList;
import java.util.List;
import javax.net.ssl.SSLSocket;
import javax.net.ssl.SSLSocketFactory;

final class MailboxTransport {
    private static final String MAGIC = "TMBX1";
    private static final int MIN_CIPHERTEXT = 96;
    private static final int MAX_CIPHERTEXT = 16_384 + 96;
    private static final int MAX_BATCH = 32;

    static final class Entry {
        final byte[] sender;
        final byte[] id;
        final long created;
        final byte[] ciphertext;

        Entry(byte[] sender, byte[] id, long created, byte[] ciphertext) {
            this.sender = sender;
            this.id = id;
            this.created = created;
            this.ciphertext = ciphertext;
        }
    }

    static MailboxSynchronizer.Gateway gateway(Network network, RemusConnection identity, String host, int port) {
        return gateway(network, identity, host, port, (SSLSocketFactory) SSLSocketFactory.getDefault());
    }

    static MailboxSynchronizer.Gateway gateway(Network network, RemusConnection identity, String host,
            int port, SSLSocketFactory factory) {
        return new MailboxSynchronizer.Gateway() {
            @Override public void setContacts(List<byte[]> contacts) throws IOException {
                MailboxTransport.setContacts(network, identity, host, port, contacts, factory);
            }
            @Override public void put(byte[] recipient, byte[] id, byte[] ciphertext) throws IOException {
                MailboxTransport.put(network, identity, host, port, recipient, id, ciphertext, factory);
            }
            @Override public List<Entry> fetch(Entry after) throws IOException {
                return MailboxTransport.fetch(network, identity, host, port, factory, after);
            }
            @Override public void acknowledge(byte[] sender, byte[] id) throws IOException {
                MailboxTransport.acknowledge(network, identity, host, port, sender, id, factory);
            }
        };
    }

    private static void put(Network network, RemusConnection identity, String host, int port,
            byte[] recipient, byte[] id, byte[] ciphertext, SSLSocketFactory factory) throws IOException {
        checkLength(recipient, 32, "recipient");
        checkLength(id, 16, "message ID");
        if (ciphertext == null || ciphertext.length < MIN_CIPHERTEXT || ciphertext.length > MAX_CIPHERTEXT) {
            throw new IOException("Invalid mailbox ciphertext length");
        }
        try (SSLSocket socket = connect(network, identity, host, port, recipient, factory)) {
            DataOutputStream output = new DataOutputStream(socket.getOutputStream());
            output.writeByte(1);
            output.write(id);
            output.writeShort(ciphertext.length);
            output.write(ciphertext);
            output.flush();
            checkStatus(new DataInputStream(socket.getInputStream()));
        }
    }

    private static List<Entry> fetch(Network network, RemusConnection identity, String host, int port,
            SSLSocketFactory factory, Entry after)
            throws IOException {
        if (after != null) {
            checkLength(after.sender, 32, "cursor sender");
            checkLength(after.id, 16, "cursor message ID");
            if (after.created < 0) throw new IOException("Invalid mailbox cursor");
        }
        try (SSLSocket socket = connect(network, identity, host, port, new byte[32], factory)) {
            DataOutputStream output = new DataOutputStream(socket.getOutputStream());
            output.writeByte(after == null ? 2 : 5);
            if (after != null) {
                output.writeLong(after.created);
                output.write(after.sender);
                output.write(after.id);
            }
            output.flush();
            return readEntries(new DataInputStream(socket.getInputStream()));
        }
    }

    private static void acknowledge(Network network, RemusConnection identity, String host, int port,
            byte[] sender, byte[] id, SSLSocketFactory factory) throws IOException {
        checkLength(sender, 32, "sender");
        checkLength(id, 16, "message ID");
        try (SSLSocket socket = connect(network, identity, host, port, new byte[32], factory)) {
            DataOutputStream output = new DataOutputStream(socket.getOutputStream());
            output.writeByte(3);
            output.write(sender);
            output.write(id);
            output.flush();
            checkStatus(new DataInputStream(socket.getInputStream()));
        }
    }

    private static void setContacts(Network network, RemusConnection identity, String host, int port,
            List<byte[]> contacts, SSLSocketFactory factory) throws IOException {
        if (contacts == null || contacts.size() > 256) throw new IOException("Too many mailbox contacts");
        for (byte[] contact : contacts) checkLength(contact, 32, "contact");
        try (SSLSocket socket = connect(network, identity, host, port, new byte[32], factory)) {
            DataOutputStream output = new DataOutputStream(socket.getOutputStream());
            output.writeByte(4);
            output.writeShort(contacts.size());
            for (byte[] contact : contacts) output.write(contact);
            output.flush();
            checkStatus(new DataInputStream(socket.getInputStream()));
        }
    }

    private static SSLSocket connect(Network network, RemusConnection identity, String host,
            int port, byte[] target, SSLSocketFactory factory) throws IOException {
        SSLSocket socket = AutoRelayTransport.open(network, identity, host, port, false, factory);
        try {
            AutoRelayTransport.authenticate(socket, identity, MAGIC, target);
            return socket;
        } catch (IOException | RuntimeException error) {
            socket.close();
            throw error;
        }
    }

    static List<Entry> readEntries(DataInputStream input) throws IOException {
        checkStatus(input);
        int count = input.readUnsignedByte();
        if (count > MAX_BATCH) throw new IOException("Invalid mailbox batch size");
        List<Entry> entries = new ArrayList<>(count);
        for (int i = 0; i < count; i++) {
            byte[] sender = new byte[32];
            byte[] id = new byte[16];
            input.readFully(sender);
            input.readFully(id);
            long created = input.readLong();
            int length = input.readUnsignedShort();
            if (created < 0 || length < MIN_CIPHERTEXT || length > MAX_CIPHERTEXT) {
                throw new IOException("Invalid mailbox record");
            }
            byte[] ciphertext = new byte[length];
            input.readFully(ciphertext);
            entries.add(new Entry(sender, id, created, ciphertext));
        }
        return entries;
    }

    private static void checkStatus(DataInputStream input) throws IOException {
        switch (input.readUnsignedByte()) {
            case 1: return;
            case 2: throw new IOException("Recipient mailbox is full");
            case 3: throw new IOException("Message ID conflicts with an existing message");
            case 4: throw new IOException("Relay traffic limit reached");
            case 5: throw new IOException("Recipient has not authorized this sender yet");
            default: throw new IOException("Invalid mailbox server response");
        }
    }

    private static void checkLength(byte[] value, int expected, String field) throws IOException {
        if (value == null || value.length != expected) throw new IOException("Invalid " + field);
    }

    private MailboxTransport() {}
}
