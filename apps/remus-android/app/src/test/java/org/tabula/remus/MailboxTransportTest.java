package org.tabula.remus;

import static org.junit.Assert.*;

import org.junit.Test;

import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.util.List;

public class MailboxTransportTest {
    @Test
    public void readsBoundedMailboxResponses() throws Exception {
        byte[] sender = new byte[32];
        byte[] id = new byte[16];
        byte[] ciphertext = new byte[120];
        sender[0] = 4;
        id[0] = 5;
        ciphertext[0] = 6;
        ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        DataOutputStream output = new DataOutputStream(bytes);
        output.writeByte(1);
        output.writeByte(1);
        output.write(sender);
        output.write(id);
        output.writeLong(123);
        output.writeShort(ciphertext.length);
        output.write(ciphertext);
        List<MailboxTransport.Entry> entries = read(bytes.toByteArray());
        assertEquals(1, entries.size());
        assertArrayEquals(sender, entries.get(0).sender);
        assertArrayEquals(id, entries.get(0).id);
        assertEquals(123, entries.get(0).created);
        assertArrayEquals(ciphertext, entries.get(0).ciphertext);
        byte[] truncated = java.util.Arrays.copyOf(bytes.toByteArray(), bytes.size() - 1);
        assertThrows(IOException.class, () -> read(truncated));
    }

    @Test
    public void rejectsQuotaErrorsAndMalformedRecords() throws Exception {
        assertThrows(IOException.class, () -> read(new byte[]{2}));
        assertThrows(IOException.class, () -> read(new byte[]{1, 33}));
        ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        DataOutputStream output = new DataOutputStream(bytes);
        output.writeByte(1);
        output.writeByte(1);
        output.write(new byte[32]);
        output.write(new byte[16]);
        output.writeLong(1);
        output.writeShort(95);
        assertThrows(IOException.class, () -> read(bytes.toByteArray()));
    }

    private static List<MailboxTransport.Entry> read(byte[] bytes) throws IOException {
        return MailboxTransport.readEntries(new DataInputStream(new ByteArrayInputStream(bytes)));
    }
}
