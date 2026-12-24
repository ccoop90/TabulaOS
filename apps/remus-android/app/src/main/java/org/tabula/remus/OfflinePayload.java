package org.tabula.remus;

import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.nio.ByteBuffer;
import java.nio.charset.CharacterCodingException;
import java.nio.charset.CodingErrorAction;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;

final class OfflinePayload {
    static final int MESSAGE = 1;
    static final int CALL = 2;
    static final int RECEIPT = 3;
    static final int CALL_CANCEL = 4;
    static final int READ = 5;
    static final int SOCIAL = 6;
    private static final int MAGIC = 0x524d5131;
    private static final int MAX_TEXT = 4096;
    private static final int HEADER = 31;
    final int type;
    final byte[] id;
    final long created;
    final String text;
    final byte[] reference;

    private OfflinePayload(int type, byte[] id, long created, String text, byte[] reference) {
        this.type = type;
        this.id = id.clone();
        this.created = created;
        this.text = text;
        this.reference = reference == null ? null : reference.clone();
    }

    static OfflinePayload message(byte[] id, long created, String text) throws IOException {
        byte[] bytes = encodeText(text);
        validate(id, created);
        if (bytes.length == 0 || bytes.length > MAX_TEXT || CallSignal.isSignal(text)) {
            throw new IOException("Invalid message");
        }
        return new OfflinePayload(MESSAGE, id, created, text, null);
    }

    static OfflinePayload social(byte[] id, long created, String text) throws IOException {
        byte[] bytes = encodeText(text);
        validate(id, created);
        if (bytes.length == 0 || bytes.length > MAX_TEXT) throw new IOException("Invalid social post");
        return new OfflinePayload(SOCIAL, id, created, text, null);
    }

    static OfflinePayload call(byte[] id, long created) throws IOException {
        validate(id, created);
        return new OfflinePayload(CALL, id, created, "", null);
    }

    static OfflinePayload receipt(byte[] id, long created, byte[] reference) throws IOException {
        validate(id, created);
        validate(reference, 0);
        return new OfflinePayload(RECEIPT, id, created, "", reference);
    }

    static OfflinePayload cancelCall(byte[] id, long created, byte[] reference) throws IOException {
        validate(id, created);
        validate(reference, 0);
        if (MessageDigest.isEqual(id, reference)) throw new IOException("Invalid call cancellation");
        return new OfflinePayload(CALL_CANCEL, id, created, "", reference);
    }

    static OfflinePayload read(byte[] id, long created, byte[] reference) throws IOException {
        validate(id, created);
        validate(reference, 0);
        return new OfflinePayload(READ, id, created, "", reference);
    }

    byte[] encode() throws IOException {
        byte[] bytes = type == RECEIPT || type == CALL_CANCEL || type == READ ? reference : encodeText(text);
        ByteArrayOutputStream buffer = new ByteArrayOutputStream(HEADER + bytes.length);
        DataOutputStream output = new DataOutputStream(buffer);
        output.writeInt(MAGIC);
        output.writeByte(type);
        output.write(id);
        output.writeLong(created);
        output.writeShort(bytes.length);
        output.write(bytes);
        output.flush();
        return buffer.toByteArray();
    }

    static OfflinePayload decode(byte[] plaintext, byte[] expectedId) throws IOException {
        if (plaintext == null || plaintext.length < HEADER || plaintext.length > HEADER + MAX_TEXT) {
            throw new IOException("Invalid offline payload length");
        }
        validate(expectedId, 0);
        DataInputStream input = new DataInputStream(new ByteArrayInputStream(plaintext));
        if (input.readInt() != MAGIC) throw new IOException("Invalid offline payload version");
        int type = input.readUnsignedByte();
        byte[] id = new byte[16];
        input.readFully(id);
        if (!MessageDigest.isEqual(id, expectedId)) throw new IOException("Offline message ID mismatch");
        long created = input.readLong();
        int length = input.readUnsignedShort();
        if (length > MAX_TEXT || length != input.available()) throw new IOException("Invalid offline payload length");
        byte[] bytes = new byte[length];
        input.readFully(bytes);
        if (type == RECEIPT && length == 16) return receipt(id, created, bytes);
        if (type == CALL_CANCEL && length == 16) return cancelCall(id, created, bytes);
        if (type == READ && length == 16) return read(id, created, bytes);
        String text = decodeText(bytes);
        if (type == MESSAGE) return message(id, created, text);
        if (type == SOCIAL) return social(id, created, text);
        if (type == CALL && length == 0) return call(id, created);
        throw new IOException("Invalid offline payload type");
    }

    private static void validate(byte[] id, long created) throws IOException {
        if (id == null || id.length != 16 || created < 0) throw new IOException("Invalid offline message metadata");
    }

    private static byte[] encodeText(String text) throws IOException {
        if (text == null) throw new IOException("Invalid message");
        try {
            ByteBuffer bytes = StandardCharsets.UTF_8.newEncoder()
                .onMalformedInput(CodingErrorAction.REPORT)
                .onUnmappableCharacter(CodingErrorAction.REPORT).encode(java.nio.CharBuffer.wrap(text));
            byte[] result = new byte[bytes.remaining()];
            bytes.get(result);
            return result;
        } catch (CharacterCodingException error) {
            throw new IOException("Invalid message text", error);
        }
    }

    private static String decodeText(byte[] bytes) throws IOException {
        try {
            return StandardCharsets.UTF_8.newDecoder()
                .onMalformedInput(CodingErrorAction.REPORT)
                .onUnmappableCharacter(CodingErrorAction.REPORT).decode(ByteBuffer.wrap(bytes)).toString();
        } catch (CharacterCodingException error) {
            throw new IOException("Invalid message text", error);
        }
    }
}
