package org.tabula.remus;

import android.content.ContentValues;
import android.content.Context;
import android.database.Cursor;
import android.database.sqlite.SQLiteDatabase;
import android.database.sqlite.SQLiteOpenHelper;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;

import java.io.IOException;
import java.nio.ByteBuffer;
import java.nio.charset.CharacterCodingException;
import java.nio.charset.CodingErrorAction;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.security.KeyStore;
import java.security.MessageDigest;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.Locale;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;

final class ConversationStore extends SQLiteOpenHelper {
    static final ExecutorService HISTORY_WORKER = Executors.newSingleThreadExecutor();
    private static final String DATABASE = "conversations.v1.db";
    private static final String ALIAS = "org.tabula.remus.conversations.v1";
    private static final byte VERSION = 1;
    private static final int PAGE_SIZE = 50;
    private static final int MAX_OFFLINE_CIPHERTEXT = 16_384 + 96;
    private static final byte[] OUTBOX_CONTEXT = "tabula-remus-outbox-v1".getBytes(StandardCharsets.US_ASCII);
    private static final byte[] CALL_CONTEXT = "tabula-remus-call-alert-v1".getBytes(StandardCharsets.US_ASCII);
    private static final Object STORE_LOCK = new Object();
    private final Context context;
    private final String database;
    private final String alias;

    static final class Entry {
        final long id;
        final boolean own;
        final String text;

        Entry(long id, boolean own, String text) {
            this.id = id;
            this.own = own;
            this.text = text;
        }
    }

    static final class Page {
        final List<Entry> entries;
        final long oldest;
        final boolean hasOlder;

        Page(List<Entry> entries, long oldest, boolean hasOlder) {
            this.entries = entries;
            this.oldest = oldest;
            this.hasOlder = hasOlder;
        }
    }

    static final class Outgoing {
        final byte[] id;
        final String recipient;
        final long created;
        final int type;
        final byte[] ciphertext;

        Outgoing(byte[] id, String recipient, long created, int type, byte[] ciphertext) {
            this.id = id;
            this.recipient = recipient;
            this.created = created;
            this.type = type;
            this.ciphertext = ciphertext;
        }
    }

    static final class CallAlert {
        static final int RING = 1;
        static final int SHOWN = 2;
        static final int END = 3;
        static final int FINISHED = 4;
        static final int CLAIMED = 5;
        final byte[] id;
        final long expires;
        final int state;

        CallAlert(byte[] id, long expires, int state) {
            this.id = id.clone();
            this.expires = expires;
            this.state = state;
        }
    }

    ConversationStore(Context context) {
        this(context, DATABASE, ALIAS);
    }

    ConversationStore(Context context, String database, String alias) {
        super(context, database, null, 4);
        this.context = context.getApplicationContext();
        this.database = database;
        this.alias = alias;
    }

    @Override public void onCreate(SQLiteDatabase db) {
        db.execSQL("CREATE TABLE messages (id INTEGER PRIMARY KEY AUTOINCREMENT, contact TEXT NOT NULL, data BLOB NOT NULL)");
        db.execSQL("CREATE INDEX messages_contact_id ON messages(contact, id)");
        createMailboxTables(db);
        createNotificationTable(db);
        createCallTable(db);
    }

    @Override public void onUpgrade(SQLiteDatabase db, int oldVersion, int newVersion) {
        if (newVersion != 4 || oldVersion < 1 || oldVersion > 3) {
            throw new IllegalStateException("Unsupported conversation database version");
        }
        if (oldVersion == 1) createMailboxTables(db);
        if (oldVersion < 3) createNotificationTable(db);
        createCallTable(db);
    }

    private static void createMailboxTables(SQLiteDatabase db) {
        db.execSQL("CREATE TABLE outbox (id TEXT PRIMARY KEY NOT NULL, data BLOB NOT NULL)");
        db.execSQL("CREATE TABLE received (token TEXT PRIMARY KEY NOT NULL)");
    }

    private static void createNotificationTable(SQLiteDatabase db) {
        db.execSQL("CREATE TABLE pending_notifications (message_id INTEGER PRIMARY KEY NOT NULL)");
    }

    private static void createCallTable(SQLiteDatabase db) {
        db.execSQL("CREATE TABLE call_alerts (token TEXT PRIMARY KEY NOT NULL, contact TEXT NOT NULL, data BLOB NOT NULL)");
        db.execSQL("CREATE INDEX call_alerts_contact ON call_alerts(contact)");
    }

    void acceptCall(String peer, byte[] eventId, byte[] callId, long expires, boolean cancel, long now)
            throws IOException, GeneralSecurityException {
        synchronized (STORE_LOCK) {
            byte[] contact = contact(peer);
            validateMessageId(eventId);
            validateMessageId(callId);
            if (expires < 0 || now < 0) throw new IOException("Invalid call time");
            String eventToken = callToken(contact, eventId);
            String token = callToken(contact, callId);
            SecretKey secret = key(true);
            SQLiteDatabase db = getWritableDatabase();
            db.beginTransaction();
            try {
                ContentValues replay = new ContentValues();
                replay.put("token", eventToken);
                if (db.insertWithOnConflict("received", null, replay, SQLiteDatabase.CONFLICT_IGNORE) != -1) {
                    CallAlert current = readCall(db, secret, contact, token);
                    if (cancel && (current == null || current.state == CallAlert.RING
                            || current.state == CallAlert.SHOWN || current.state == CallAlert.CLAIMED)) {
                        writeCall(db, secret, contact, token,
                            new CallAlert(callId, current == null ? expires : current.expires, CallAlert.END));
                    } else if (!cancel && current == null) {
                        writeCall(db, secret, contact, token,
                            new CallAlert(callId, expires, expires <= now ? CallAlert.FINISHED : CallAlert.RING));
                    }
                }
                db.setTransactionSuccessful();
            } finally {
                db.endTransaction();
            }
        }
    }

    CallAlert nextCallAlert(String peer, long now, boolean allowRing) throws IOException, GeneralSecurityException {
        synchronized (STORE_LOCK) {
            if (now < 0) throw new IOException("Invalid call time");
            byte[] contact = contact(peer);
            if (!context.getDatabasePath(database).exists()) {
                if (existingKey() != null) throw new GeneralSecurityException("Conversation history file is missing");
                return null;
            }
            SecretKey secret = key(false);
            SQLiteDatabase db = getWritableDatabase();
            try (Cursor cursor = db.query("call_alerts", new String[]{"token", "data"}, "contact = ?",
                    new String[]{hex(contact)}, null, null, "rowid ASC")) {
                while (cursor.moveToNext()) {
                    String token = cursor.getString(0);
                    CallAlert call = decryptCall(secret, contact, token, cursor.getBlob(1));
                    if (call.expires <= now && (call.state == CallAlert.RING || call.state == CallAlert.SHOWN
                            || call.state == CallAlert.CLAIMED)) {
                        call = new CallAlert(call.id, call.expires, CallAlert.END);
                        writeCall(db, secret, contact, token, call);
                    }
                    if (call.state == CallAlert.END || (allowRing && call.state == CallAlert.RING)) return call;
                }
            }
            return null;
        }
    }

    CallAlert activeCall(String peer, byte[] id, long now) throws IOException, GeneralSecurityException {
        synchronized (STORE_LOCK) {
            if (now < 0) throw new IOException("Invalid call time");
            validateMessageId(id);
            byte[] contact = contact(peer);
            if (!context.getDatabasePath(database).exists()) {
                if (existingKey() != null) throw new GeneralSecurityException("Conversation history file is missing");
                return null;
            }
            CallAlert call = readCall(getReadableDatabase(), key(false), contact, callToken(contact, id));
            if (call == null || call.expires <= now
                    || (call.state != CallAlert.RING && call.state != CallAlert.SHOWN)) return null;
            return call;
        }
    }

    CallAlert claimCall(String peer, byte[] id, long now) throws IOException, GeneralSecurityException {
        synchronized (STORE_LOCK) {
            CallAlert call = activeCall(peer, id, now);
            if (call == null) return null;
            byte[] contact = contact(peer);
            writeCall(getWritableDatabase(), key(false), contact, callToken(contact, id),
                new CallAlert(call.id, call.expires, CallAlert.CLAIMED));
            return call;
        }
    }

    void callAlertHandled(String peer, CallAlert expected) throws IOException, GeneralSecurityException {
        synchronized (STORE_LOCK) {
            if (expected.state != CallAlert.RING && expected.state != CallAlert.END) {
                throw new IOException("Invalid call alert");
            }
            byte[] contact = contact(peer);
            String token = callToken(contact, expected.id);
            SecretKey secret = key(false);
            SQLiteDatabase db = getWritableDatabase();
            CallAlert current = readCall(db, secret, contact, token);
            if (current != null && current.state == expected.state) {
                writeCall(db, secret, contact, token, new CallAlert(current.id, current.expires,
                    current.state == CallAlert.RING ? CallAlert.SHOWN : CallAlert.FINISHED));
            }
        }
    }

    private static String callToken(byte[] contact, byte[] id) throws GeneralSecurityException {
        MessageDigest digest = MessageDigest.getInstance("SHA-256");
        digest.update(contact);
        return hex(digest.digest(id));
    }

    private static CallAlert readCall(SQLiteDatabase db, SecretKey secret, byte[] contact, String token)
            throws GeneralSecurityException, IOException {
        try (Cursor cursor = db.query("call_alerts", new String[]{"data"}, "token = ? AND contact = ?",
                new String[]{token, hex(contact)}, null, null, null)) {
            return cursor.moveToFirst() ? decryptCall(secret, contact, token, cursor.getBlob(0)) : null;
        }
    }

    private static void writeCall(SQLiteDatabase db, SecretKey secret, byte[] contact, String token, CallAlert call)
            throws GeneralSecurityException {
        byte[] plaintext = ByteBuffer.allocate(25).put(call.id).putLong(call.expires).put((byte) call.state).array();
        try {
            Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
            cipher.init(Cipher.ENCRYPT_MODE, secret);
            cipher.updateAAD(CALL_CONTEXT);
            cipher.updateAAD(contact);
            cipher.updateAAD(token.getBytes(StandardCharsets.US_ASCII));
            byte[] nonce = cipher.getIV();
            if (nonce.length != 12) throw new GeneralSecurityException("Unexpected call nonce");
            byte[] ciphertext = cipher.doFinal(plaintext);
            byte[] data = new byte[1 + nonce.length + ciphertext.length];
            data[0] = VERSION;
            System.arraycopy(nonce, 0, data, 1, nonce.length);
            System.arraycopy(ciphertext, 0, data, 13, ciphertext.length);
            ContentValues values = new ContentValues();
            values.put("token", token);
            values.put("contact", hex(contact));
            values.put("data", data);
            db.replaceOrThrow("call_alerts", null, values);
        } finally {
            Arrays.fill(plaintext, (byte) 0);
        }
    }

    private static CallAlert decryptCall(SecretKey secret, byte[] contact, String token, byte[] data)
            throws GeneralSecurityException, IOException {
        if (data == null || data.length != 54 || data[0] != VERSION) {
            throw new GeneralSecurityException("Invalid call alert");
        }
        Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
        cipher.init(Cipher.DECRYPT_MODE, secret, new GCMParameterSpec(128, data, 1, 12));
        cipher.updateAAD(CALL_CONTEXT);
        cipher.updateAAD(contact);
        cipher.updateAAD(token.getBytes(StandardCharsets.US_ASCII));
        byte[] plaintext = cipher.doFinal(data, 13, data.length - 13);
        try {
            ByteBuffer buffer = ByteBuffer.wrap(plaintext);
            byte[] id = new byte[16];
            buffer.get(id);
            long expires = buffer.getLong();
            int state = buffer.get() & 0xff;
            if (expires < 0 || state < CallAlert.RING || state > CallAlert.CLAIMED
                    || !callToken(contact, id).equals(token)) {
                throw new GeneralSecurityException("Invalid call alert");
            }
            return new CallAlert(id, expires, state);
        } finally {
            Arrays.fill(plaintext, (byte) 0);
        }
    }

    void append(String peer, boolean own, String text) throws IOException, GeneralSecurityException {
        synchronized (STORE_LOCK) {
            appendLocked(peer, own, text);
        }
    }

    private long appendLocked(String peer, boolean own, String text) throws IOException, GeneralSecurityException {
        byte[] contact = contact(peer);
        byte[] message = text.getBytes(StandardCharsets.UTF_8);
        if (message.length == 0 || message.length > 4096) throw new IOException("Invalid message length");
        byte[] plaintext = new byte[message.length + 1];
        plaintext[0] = (byte) (own ? 1 : 0);
        System.arraycopy(message, 0, plaintext, 1, message.length);
        try {
            Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
            cipher.init(Cipher.ENCRYPT_MODE, key(true));
            cipher.updateAAD(contact);
            byte[] nonce = cipher.getIV();
            if (nonce.length != 12) throw new GeneralSecurityException("Unexpected conversation nonce");
            byte[] ciphertext = cipher.doFinal(plaintext);
            byte[] envelope = new byte[1 + nonce.length + ciphertext.length];
            envelope[0] = VERSION;
            System.arraycopy(nonce, 0, envelope, 1, nonce.length);
            System.arraycopy(ciphertext, 0, envelope, 1 + nonce.length, ciphertext.length);
            ContentValues values = new ContentValues();
            values.put("contact", hex(contact));
            values.put("data", envelope);
            return getWritableDatabase().insertOrThrow("messages", null, values);
        } finally {
            Arrays.fill(message, (byte) 0);
            Arrays.fill(plaintext, (byte) 0);
        }
    }

    void queueMessage(String peer, byte[] id, long created, byte[] ciphertext, String text)
            throws IOException, GeneralSecurityException {
        synchronized (STORE_LOCK) {
            byte[] recipient = peerBytes(peer);
            validateMessageId(id);
            SecretKey secret = key(true);
            SQLiteDatabase db = getWritableDatabase();
            db.beginTransaction();
            try {
                appendLocked(peer, true, text);
                insertOutbox(db, secret, recipient, id, created, OfflinePayload.MESSAGE, ciphertext);
                db.setTransactionSuccessful();
            } finally {
                db.endTransaction();
            }
        }
    }

    void queueCallCancellation(String peer, byte[] id, long created, byte[] ciphertext)
            throws IOException, GeneralSecurityException {
        synchronized (STORE_LOCK) {
            byte[] recipient = peerBytes(peer);
            validateMessageId(id);
            SecretKey secret = key(true);
            insertOutbox(getWritableDatabase(), secret, recipient, id, created, OfflinePayload.CALL_CANCEL, ciphertext);
        }
    }

    boolean acceptMessage(String peer, byte[] id, String text, byte[] receiptId, long created,
            byte[] receiptCiphertext) throws IOException, GeneralSecurityException {
        synchronized (STORE_LOCK) {
            byte[] contact = contact(peer);
            validateMessageId(id);
            byte[] recipient = peerBytes(peer);
            validateMessageId(receiptId);
            MessageDigest digest = MessageDigest.getInstance("SHA-256");
            digest.update(contact);
            String token = hex(digest.digest(id));
            SecretKey secret = key(true);
            SQLiteDatabase db = getWritableDatabase();
            db.beginTransaction();
            try {
                ContentValues values = new ContentValues();
                values.put("token", token);
                if (db.insertWithOnConflict("received", null, values, SQLiteDatabase.CONFLICT_IGNORE) == -1) {
                    db.setTransactionSuccessful();
                    return false;
                }
                long messageId = appendLocked(peer, false, text);
                ContentValues notification = new ContentValues();
                notification.put("message_id", messageId);
                db.insertOrThrow("pending_notifications", null, notification);
                insertOutbox(db, secret, recipient, receiptId, created, OfflinePayload.RECEIPT, receiptCiphertext);
                db.setTransactionSuccessful();
                return true;
            } finally {
                db.endTransaction();
            }
        }
    }

    Entry nextNotification(String peer) throws IOException, GeneralSecurityException {
        synchronized (STORE_LOCK) {
            byte[] contact = contact(peer);
            if (!context.getDatabasePath(database).exists()) {
                if (existingKey() != null) throw new GeneralSecurityException("Conversation history file is missing");
                return null;
            }
            SecretKey secret = key(false);
            try (Cursor cursor = getReadableDatabase().rawQuery(
                    "SELECT messages.id, messages.data FROM pending_notifications "
                    + "JOIN messages ON messages.id = pending_notifications.message_id "
                    + "WHERE messages.contact = ? ORDER BY messages.id LIMIT 1",
                    new String[]{hex(contact)})) {
                if (!cursor.moveToFirst()) return null;
                Entry entry = decrypt(secret, contact, cursor.getLong(0), cursor.getBlob(1));
                if (entry.own) throw new GeneralSecurityException("Invalid pending notification");
                return entry;
            }
        }
    }

    void notificationDisplayed(long messageId) throws IOException {
        synchronized (STORE_LOCK) {
            if (messageId <= 0) throw new IOException("Invalid notification message ID");
            getWritableDatabase().delete("pending_notifications", "message_id = ?",
                new String[]{Long.toString(messageId)});
        }
    }

    private static void insertOutbox(SQLiteDatabase db, SecretKey secret, byte[] recipient,
            byte[] id, long created, int type, byte[] ciphertext) throws IOException, GeneralSecurityException {
        if (created < 0 || ciphertext == null || ciphertext.length < 96
                || ciphertext.length > MAX_OFFLINE_CIPHERTEXT) throw new IOException("Invalid outgoing message");
        byte[] plaintext = ByteBuffer.allocate(41 + ciphertext.length)
            .put(recipient).putLong(created).put((byte) type).put(ciphertext).array();
        try {
            Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
            cipher.init(Cipher.ENCRYPT_MODE, secret);
            cipher.updateAAD(OUTBOX_CONTEXT);
            cipher.updateAAD(id);
            byte[] nonce = cipher.getIV();
            if (nonce.length != 12) throw new GeneralSecurityException("Unexpected outbox nonce");
            byte[] data = cipher.doFinal(plaintext);
            byte[] encrypted = new byte[1 + nonce.length + data.length];
            encrypted[0] = VERSION;
            System.arraycopy(nonce, 0, encrypted, 1, nonce.length);
            System.arraycopy(data, 0, encrypted, 13, data.length);
            ContentValues values = new ContentValues();
            values.put("id", hex(id));
            values.put("data", encrypted);
            db.insertOrThrow("outbox", null, values);
        } finally {
            Arrays.fill(plaintext, (byte) 0);
        }
    }

    List<Outgoing> pendingOutbox() throws IOException, GeneralSecurityException {
        synchronized (STORE_LOCK) {
            if (!context.getDatabasePath(database).exists()) {
                if (existingKey() != null) throw new GeneralSecurityException("Conversation history file is missing");
                return Collections.emptyList();
            }
            SecretKey secret = key(false);
            List<Outgoing> pending = new ArrayList<>();
            try (Cursor cursor = getReadableDatabase().query("outbox", new String[]{"id", "data"},
                    null, null, null, null, "rowid ASC")) {
                while (cursor.moveToNext()) {
                    byte[] id = parseHex(cursor.getString(0), 16);
                    byte[] data = cursor.getBlob(1);
                    if (data == null || data.length < 1 + 12 + 16 + 41 + 96
                            || data.length > 1 + 12 + 16 + 41 + MAX_OFFLINE_CIPHERTEXT || data[0] != VERSION) {
                        throw new GeneralSecurityException("Invalid outbox entry");
                    }
                    Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
                    cipher.init(Cipher.DECRYPT_MODE, secret, new GCMParameterSpec(128, data, 1, 12));
                    cipher.updateAAD(OUTBOX_CONTEXT);
                    cipher.updateAAD(id);
                    byte[] plaintext = cipher.doFinal(data, 13, data.length - 13);
                    try {
                        ByteBuffer buffer = ByteBuffer.wrap(plaintext);
                        byte[] recipient = new byte[32];
                        buffer.get(recipient);
                        long created = buffer.getLong();
                        int type = buffer.get() & 0xff;
                        if (created < 0 || (type != OfflinePayload.MESSAGE && type != OfflinePayload.RECEIPT
                                && type != OfflinePayload.CALL_CANCEL)) {
                            throw new GeneralSecurityException("Invalid outbox metadata");
                        }
                        byte[] ciphertext = new byte[buffer.remaining()];
                        buffer.get(ciphertext);
                        pending.add(new Outgoing(id, hex(recipient), created, type, ciphertext));
                    } finally {
                        Arrays.fill(plaintext, (byte) 0);
                    }
                }
            }
            return pending;
        }
    }

    boolean acceptReceipt(String peer, byte[] id, byte[] referencedId) throws IOException, GeneralSecurityException {
        synchronized (STORE_LOCK) {
            validateMessageId(id);
            validateMessageId(referencedId);
            byte[] contact = contact(peer);
            MessageDigest digest = MessageDigest.getInstance("SHA-256");
            digest.update(contact);
            String token = hex(digest.digest(id));
            key(true);
            SQLiteDatabase db = getWritableDatabase();
            db.beginTransaction();
            try {
                ContentValues values = new ContentValues();
                values.put("token", token);
                if (db.insertWithOnConflict("received", null, values, SQLiteDatabase.CONFLICT_IGNORE) == -1) {
                    db.setTransactionSuccessful();
                    return false;
                }
                for (Outgoing outgoing : pendingOutbox()) {
                    if (Arrays.equals(outgoing.id, referencedId)) {
                        if (outgoing.type != OfflinePayload.MESSAGE || !outgoing.recipient.equalsIgnoreCase(peer)) {
                            throw new IOException("Receipt does not match the recipient");
                        }
                        db.delete("outbox", "id = ?", new String[]{hex(referencedId)});
                        break;
                    }
                }
                db.setTransactionSuccessful();
                return true;
            } finally {
                db.endTransaction();
            }
        }
    }

    void submittedReceipt(byte[] id) throws IOException, GeneralSecurityException {
        submittedOutbox(id, OfflinePayload.RECEIPT);
    }

    void submittedCallCancellation(byte[] id) throws IOException, GeneralSecurityException {
        submittedOutbox(id, OfflinePayload.CALL_CANCEL);
    }

    private void submittedOutbox(byte[] id, int expectedType) throws IOException, GeneralSecurityException {
        synchronized (STORE_LOCK) {
            validateMessageId(id);
            for (Outgoing outgoing : pendingOutbox()) {
                if (Arrays.equals(outgoing.id, id)) {
                    if (outgoing.type != expectedType) throw new IOException("Unexpected outbox item type");
                    getWritableDatabase().delete("outbox", "id = ?", new String[]{hex(id)});
                    return;
                }
            }
        }
    }

    private static void validateMessageId(byte[] id) throws IOException {
        if (id == null || id.length != 16) throw new IOException("Invalid message ID");
    }

    static byte[] peerBytes(String peer) throws IOException {
        if (peer == null) throw new IOException("Invalid contact identity");
        return parseHex(peer.toLowerCase(Locale.ROOT), 32);
    }

    private static byte[] parseHex(String value, int length) throws IOException {
        if (value == null || !value.matches("[0-9a-f]{" + (length * 2) + "}")) {
            throw new IOException("Invalid hexadecimal value");
        }
        byte[] result = new byte[length];
        for (int i = 0; i < length; i++) result[i] = (byte) Integer.parseInt(value.substring(i * 2, i * 2 + 2), 16);
        return result;
    }

    Page load(String peer, long before) throws IOException, GeneralSecurityException {
        synchronized (STORE_LOCK) {
            return loadLocked(peer, before, PAGE_SIZE);
        }
    }

    Entry latest(String peer) throws IOException, GeneralSecurityException {
        synchronized (STORE_LOCK) {
            Page page = loadLocked(peer, Long.MAX_VALUE, 1);
            return page.entries.isEmpty() ? null : page.entries.get(0);
        }
    }

    private Page loadLocked(String peer, long before, int limit) throws IOException, GeneralSecurityException {
        byte[] contact = contact(peer);
        if (!context.getDatabasePath(database).exists()) {
            if (existingKey() != null) throw new GeneralSecurityException("Conversation history file is missing");
            return new Page(Collections.emptyList(), 0, false);
        }
        SecretKey key = key(false);
        List<Entry> entries = new ArrayList<>();
        long oldest = 0;
        boolean hasOlder;
        try (Cursor cursor = getReadableDatabase().query("messages", new String[]{"id", "data"},
                "contact = ? AND id < ?", new String[]{hex(contact), Long.toString(before)},
                null, null, "id DESC", Integer.toString(limit + 1))) {
            while (entries.size() < limit && cursor.moveToNext()) {
                oldest = cursor.getLong(0);
                entries.add(decrypt(key, contact, oldest, cursor.getBlob(1)));
            }
            hasOlder = cursor.moveToNext();
        }
        Collections.reverse(entries);
        return new Page(entries, oldest, hasOlder);
    }

    private Entry decrypt(SecretKey key, byte[] contact, long id, byte[] envelope)
            throws GeneralSecurityException, IOException {
        if (envelope == null || envelope.length < 31 || envelope.length > 4126 || envelope[0] != VERSION) {
            throw new GeneralSecurityException("Invalid conversation entry");
        }
        Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
        cipher.init(Cipher.DECRYPT_MODE, key, new GCMParameterSpec(128, envelope, 1, 12));
        cipher.updateAAD(contact);
        byte[] plaintext = cipher.doFinal(envelope, 13, envelope.length - 13);
        try {
            if (plaintext.length < 2 || (plaintext[0] != 0 && plaintext[0] != 1)) {
                throw new GeneralSecurityException("Invalid conversation entry");
            }
            try {
                String text = StandardCharsets.UTF_8.newDecoder()
                    .onMalformedInput(CodingErrorAction.REPORT)
                    .onUnmappableCharacter(CodingErrorAction.REPORT)
                    .decode(ByteBuffer.wrap(plaintext, 1, plaintext.length - 1)).toString();
                return new Entry(id, plaintext[0] == 1, text);
            } catch (CharacterCodingException error) {
                throw new IOException("Invalid conversation text", error);
            }
        } finally {
            Arrays.fill(plaintext, (byte) 0);
        }
    }

    private SecretKey key(boolean create) throws GeneralSecurityException, IOException {
        SecretKey key = existingKey();
        boolean exists = context.getDatabasePath(database).exists();
        if (key != null && !exists) throw new GeneralSecurityException("Conversation history file is missing");
        if (key == null && (exists || !create)) throw new GeneralSecurityException("Conversation key is unavailable");
        if (key == null) {
            KeyGenerator generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore");
            generator.init(new KeyGenParameterSpec.Builder(alias,
                    KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256).build());
            key = generator.generateKey();
        }
        return key;
    }

    private SecretKey existingKey() throws GeneralSecurityException, IOException {
        KeyStore keystore = KeyStore.getInstance("AndroidKeyStore");
        keystore.load(null);
        return (SecretKey) keystore.getKey(alias, null);
    }

    private static byte[] contact(String peer) throws IOException, GeneralSecurityException {
        String normalized = peer.toLowerCase(Locale.ROOT);
        if (!normalized.matches("[0-9a-f]{64}")) throw new IOException("Invalid contact identity");
        return MessageDigest.getInstance("SHA-256").digest(normalized.getBytes(StandardCharsets.US_ASCII));
    }

    static String hex(byte[] bytes) {
        StringBuilder text = new StringBuilder(bytes.length * 2);
        for (byte value : bytes) text.append(String.format(Locale.ROOT, "%02x", value & 0xff));
        return text.toString();
    }
}
