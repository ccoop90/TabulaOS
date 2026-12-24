package org.tabula.remus;

import android.content.ContentValues;
import android.content.Context;
import android.database.Cursor;
import android.database.sqlite.SQLiteDatabase;
import android.database.sqlite.SQLiteException;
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
    static final Object CALL_ALERT_LOCK = new Object();
    private static final String DATABASE = "conversations.v1.db";
    private static final String ALIAS = "org.tabula.remus.conversations.v1";
    private static final byte VERSION = 1;
    private static final int PAGE_SIZE = 50;
    private static final int MAX_OFFLINE_CIPHERTEXT = 16_384 + 96;
    private static final byte[] OUTBOX_CONTEXT = "tabula-remus-outbox-v1".getBytes(StandardCharsets.US_ASCII);
    private static final byte[] CALL_CONTEXT = "tabula-remus-call-alert-v1".getBytes(StandardCharsets.US_ASCII);
    private static final byte[] INCOMING_CONTEXT = "tabula-remus-incoming-id-v1".getBytes(StandardCharsets.US_ASCII);
    private static final byte[] ATTEMPT_CONTEXT = "tabula-remus-message-attempt-v1".getBytes(StandardCharsets.US_ASCII);
    private static final byte[] SOCIAL_CONTEXT = "tabula-remus-social-v1".getBytes(StandardCharsets.US_ASCII);
    static final long SOCIAL_RETENTION_MS = 7L * 24 * 60 * 60 * 1000;
    private static final long SOCIAL_CLOCK_SKEW_MS = 30_000;
    private static final Object STORE_LOCK = new Object();
    private final Context context;
    private final String database;
    private final String alias;

    static final class Entry {
        static final int LIVE = 0;
        static final int QUEUED = 1;
        static final int DELIVERED = 2;
        static final int EXPIRED = 3;
        static final int UNKNOWN = 4;
        static final int READ = 5;
        final long id;
        final boolean own;
        final String text;
        final int delivery;
        final long expiresAt;

        Entry(long id, boolean own, String text) {
            this(id, own, text, LIVE);
        }

        Entry(long id, boolean own, String text, int delivery) {
            this(id, own, text, delivery, 0);
        }

        Entry(long id, boolean own, String text, int delivery, long expiresAt) {
            this.id = id;
            this.own = own;
            this.text = text;
            this.delivery = delivery;
            this.expiresAt = expiresAt;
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

    static final class SocialPost {
        final String author;
        final byte[] id;
        final long created;
        final String text;

        SocialPost(String author, OfflinePayload payload) {
            this.author = author;
            this.id = payload.id.clone();
            this.created = payload.created;
            this.text = payload.text;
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
        super(context, database, null, 12);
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
        createPendingReceiptTable(db);
        createDeliveryTable(db);
        createIncomingTable(db);
        createAttemptTable(db);
        createUnreadTable(db);
        createSocialTable(db);
    }

    @Override public void onUpgrade(SQLiteDatabase db, int oldVersion, int newVersion) {
        if (newVersion != 12 || oldVersion < 1 || oldVersion > 11) {
            throw new IllegalStateException("Unsupported conversation database version");
        }
        if (oldVersion == 1) createMailboxTables(db);
        if (oldVersion < 3) createNotificationTable(db);
        if (oldVersion < 4) createCallTable(db);
        if (oldVersion < 5) createPendingReceiptTable(db);
        if (oldVersion < 9) {
            if (oldVersion < 6) {
                createDeliveryTable(db);
            } else {
                if (oldVersion == 6) {
                    db.execSQL("ALTER TABLE message_delivery ADD COLUMN delivered INTEGER NOT NULL DEFAULT 0");
                }
                db.execSQL("ALTER TABLE message_delivery ADD COLUMN read INTEGER NOT NULL DEFAULT 0");
            }
            createIncomingTable(db);
        }
        if (oldVersion < 10) createAttemptTable(db);
        if (oldVersion < 11) createUnreadTable(db);
        createSocialTable(db);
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

    private static void createPendingReceiptTable(SQLiteDatabase db) {
        db.execSQL("CREATE TABLE pending_receipts (token TEXT PRIMARY KEY NOT NULL, outbox_id TEXT UNIQUE NOT NULL)");
    }

    private static void createDeliveryTable(SQLiteDatabase db) {
        db.execSQL("CREATE TABLE message_delivery (message_id INTEGER PRIMARY KEY NOT NULL, "
            + "outbox_id TEXT UNIQUE NOT NULL, delivered INTEGER NOT NULL DEFAULT 0, "
            + "read INTEGER NOT NULL DEFAULT 0)");
    }

    private static void createIncomingTable(SQLiteDatabase db) {
        db.execSQL("CREATE TABLE incoming_ids (message_id INTEGER PRIMARY KEY NOT NULL, "
            + "data BLOB NOT NULL, read_queued INTEGER NOT NULL DEFAULT 0)");
    }

    private static void createAttemptTable(SQLiteDatabase db) {
        db.execSQL("CREATE TABLE outbox_attempts (id TEXT PRIMARY KEY NOT NULL, data BLOB NOT NULL)");
    }

    private static void createUnreadTable(SQLiteDatabase db) {
        db.execSQL("CREATE TABLE unread_messages (message_id INTEGER PRIMARY KEY NOT NULL)");
    }

    private static void createSocialTable(SQLiteDatabase db) {
        db.execSQL("CREATE TABLE IF NOT EXISTS social_posts (token TEXT PRIMARY KEY NOT NULL, data BLOB NOT NULL)");
    }

    boolean acceptSocial(String author, OfflinePayload payload, long now)
            throws IOException, GeneralSecurityException {
        byte[] peer = peerBytes(author);
        if (payload == null || payload.type != OfflinePayload.SOCIAL || now < 0
                || (payload.created > now && payload.created - now > SOCIAL_CLOCK_SKEW_MS)) {
            throw new IOException("Invalid social post");
        }
        if (socialExpired(payload.created, now)) return false;
        byte[] encoded = payload.encode();
        byte[] plaintext = ByteBuffer.allocate(peer.length + encoded.length).put(peer).put(encoded).array();
        String token = socialToken(peer, payload.id);
        try {
            synchronized (STORE_LOCK) {
                SecretKey secret = key(true);
                Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
                cipher.init(Cipher.ENCRYPT_MODE, secret);
                cipher.updateAAD(SOCIAL_CONTEXT);
                cipher.updateAAD(token.getBytes(StandardCharsets.US_ASCII));
                byte[] nonce = cipher.getIV();
                if (nonce.length != 12) throw new GeneralSecurityException("Unexpected social nonce");
                byte[] encrypted = cipher.doFinal(plaintext);
                ContentValues values = new ContentValues();
                values.put("token", token);
                values.put("data", ByteBuffer.allocate(1 + nonce.length + encrypted.length)
                    .put(VERSION).put(nonce).put(encrypted).array());
                return getWritableDatabase().insertWithOnConflict(
                    "social_posts", null, values, SQLiteDatabase.CONFLICT_IGNORE) != -1;
            }
        } finally {
            Arrays.fill(encoded, (byte) 0);
            Arrays.fill(plaintext, (byte) 0);
        }
    }

    void queueSocial(String author, OfflinePayload post, List<Outgoing> recipients, long now)
            throws IOException, GeneralSecurityException {
        synchronized (STORE_LOCK) {
            if (post == null || post.type != OfflinePayload.SOCIAL || socialExpired(post.created, now)) {
                throw new IOException("Invalid outgoing social post");
            }
            SecretKey secret = key(true);
            SQLiteDatabase db = getWritableDatabase();
            db.beginTransaction();
            try {
                if (!acceptSocial(author, post, now)) throw new IOException("Duplicate social post");
                for (Outgoing outgoing : recipients) {
                    if (outgoing.type != OfflinePayload.SOCIAL || outgoing.created != post.created) {
                        throw new IOException("Invalid social recipient");
                    }
                    byte[] peer = peerBytes(outgoing.recipient);
                    if (author.equalsIgnoreCase(outgoing.recipient)) {
                        throw new IOException("Cannot send a social post to this device");
                    }
                    validateMessageId(outgoing.id);
                    insertOutbox(db, secret, peer, outgoing.id, outgoing.created, outgoing.type, outgoing.ciphertext);
                }
                db.setTransactionSuccessful();
            } finally {
                db.endTransaction();
            }
        }
    }

    void acknowledgeSocial(String peer, byte[] id) throws IOException, GeneralSecurityException {
        synchronized (STORE_LOCK) {
            for (Outgoing outgoing : pendingOutbox()) {
                if (Arrays.equals(outgoing.id, id)) {
                    if (outgoing.type != OfflinePayload.SOCIAL || !outgoing.recipient.equalsIgnoreCase(peer)) {
                        throw new IOException("Social acknowledgement does not match recipient");
                    }
                    deleteOutbox(getWritableDatabase(), hex(id));
                    return;
                }
            }
        }
    }

    void pruneSocialOutbox(long now) throws IOException, GeneralSecurityException {
        if (now < 0) throw new IOException("Invalid device clock");
        synchronized (STORE_LOCK) {
            for (Outgoing outgoing : pendingOutbox()) {
                if (outgoing.type == OfflinePayload.SOCIAL && socialExpired(outgoing.created, now)) {
                    deleteOutbox(getWritableDatabase(), hex(outgoing.id));
                }
            }
        }
    }

    List<SocialPost> socialPosts(long now) throws IOException, GeneralSecurityException {
        if (now < 0) throw new IOException("Invalid device clock");
        synchronized (STORE_LOCK) {
            List<SocialPost> posts = new ArrayList<>();
            if (!context.getDatabasePath(database).exists()) {
                if (existingKey() != null) throw new GeneralSecurityException("Conversation history file is missing");
                return posts;
            }
            SecretKey secret = key(false);
            pruneSocialOutbox(now);
            SQLiteDatabase db = getWritableDatabase();
            db.beginTransaction();
            try {
                List<String> expired = new ArrayList<>();
                try (Cursor cursor = db.query("social_posts", new String[]{"token", "data"},
                        null, null, null, null, null)) {
                    while (cursor.moveToNext()) {
                        String token = cursor.getString(0);
                        SocialPost post = decryptSocial(secret, token, cursor.getBlob(1));
                        if (socialExpired(post.created, now)) expired.add(token);
                        else posts.add(post);
                    }
                }
                for (String token : expired) db.delete("social_posts", "token = ?", new String[]{token});
                posts.sort((a, b) -> Long.compare(b.created, a.created));
                db.setTransactionSuccessful();
                return posts;
            } finally {
                db.endTransaction();
            }
        }
    }

    private static SocialPost decryptSocial(SecretKey secret, String token, byte[] envelope)
            throws IOException, GeneralSecurityException {
        if (token == null || !token.matches("[0-9a-f]{64}") || envelope == null
                || envelope.length < 1 + 12 + 16 + 32 + 31
                || envelope.length > 1 + 12 + 16 + 32 + 31 + 4096 || envelope[0] != VERSION) {
            throw new GeneralSecurityException("Invalid social post record");
        }
        Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
        cipher.init(Cipher.DECRYPT_MODE, secret, new GCMParameterSpec(128, envelope, 1, 12));
        cipher.updateAAD(SOCIAL_CONTEXT);
        cipher.updateAAD(token.getBytes(StandardCharsets.US_ASCII));
        byte[] plaintext = cipher.doFinal(envelope, 13, envelope.length - 13);
        try {
            byte[] peer = Arrays.copyOfRange(plaintext, 0, 32);
            byte[] encoded = Arrays.copyOfRange(plaintext, 32, plaintext.length);
            try {
                byte[] id = Arrays.copyOfRange(encoded, 5, 21);
                OfflinePayload payload = OfflinePayload.decode(encoded, id);
                if (payload.type != OfflinePayload.SOCIAL || !socialToken(peer, id).equals(token)) {
                    throw new GeneralSecurityException("Invalid social post metadata");
                }
                return new SocialPost(hex(peer), payload);
            } finally {
                Arrays.fill(encoded, (byte) 0);
            }
        } finally {
            Arrays.fill(plaintext, (byte) 0);
        }
    }

    private static String socialToken(byte[] peer, byte[] id) throws GeneralSecurityException {
        MessageDigest digest = MessageDigest.getInstance("SHA-256");
        digest.update(peer);
        return hex(digest.digest(id));
    }

    static boolean socialExpired(long created, long now) {
        return now >= created && now - created >= SOCIAL_RETENTION_MS;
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

    CallAlert claimLiveCall(String peer, byte[] id, long now, long expires)
            throws IOException, GeneralSecurityException {
        synchronized (STORE_LOCK) {
            if (now < 0 || expires <= now) throw new IOException("Invalid call time");
            validateMessageId(id);
            byte[] contact = contact(peer);
            SecretKey secret = key(true);
            SQLiteDatabase db = getWritableDatabase();
            String token = callToken(contact, id);
            CallAlert call = readCall(db, secret, contact, token);
            if (call != null && (call.expires <= now
                    || (call.state != CallAlert.RING && call.state != CallAlert.SHOWN))) return null;
            if (call == null) call = new CallAlert(id, expires, CallAlert.RING);
            writeCall(db, secret, contact, token, new CallAlert(call.id, call.expires, CallAlert.CLAIMED));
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
            key(true);
            SQLiteDatabase db = getWritableDatabase();
            db.beginTransaction();
            try {
                appendLocked(peer, own, text);
                db.setTransactionSuccessful();
            } finally {
                db.endTransaction();
            }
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
            SQLiteDatabase db = getWritableDatabase();
            long id = db.insertOrThrow("messages", null, values);
            if (!own) {
                ContentValues unread = new ContentValues();
                unread.put("message_id", id);
                db.insertOrThrow("unread_messages", null, unread);
            }
            return id;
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
                long messageId = appendLocked(peer, true, text);
                insertOutbox(db, secret, recipient, id, created, OfflinePayload.MESSAGE, ciphertext);
                ContentValues delivery = new ContentValues();
                delivery.put("message_id", messageId);
                delivery.put("outbox_id", hex(id));
                db.insertOrThrow("message_delivery", null, delivery);
                db.setTransactionSuccessful();
            } finally {
                db.endTransaction();
            }
        }
    }

    void queueCallInvitation(String peer, byte[] id, long created, byte[] ciphertext)
            throws IOException, GeneralSecurityException {
        synchronized (STORE_LOCK) {
            byte[] recipient = peerBytes(peer);
            validateMessageId(id);
            SecretKey secret = key(true);
            insertOutbox(getWritableDatabase(), secret, recipient, id, created, OfflinePayload.CALL, ciphertext);
        }
    }

    void queueCallCancellation(String peer, byte[] callId, byte[] id, long created, byte[] ciphertext)
            throws IOException, GeneralSecurityException {
        synchronized (STORE_LOCK) {
            byte[] recipient = peerBytes(peer);
            validateMessageId(callId);
            validateMessageId(id);
            if (Arrays.equals(callId, id)) throw new IOException("Invalid call cancellation ID");
            SecretKey secret = key(true);
            SQLiteDatabase db = getWritableDatabase();
            db.beginTransaction();
            try {
                try (Cursor cursor = db.query("outbox", new String[]{"data"}, "id = ?",
                        new String[]{hex(callId)}, null, null, null)) {
                    if (cursor.moveToFirst()) {
                        Outgoing invitation = decryptOutbox(secret, hex(callId), cursor.getBlob(0));
                        if (invitation.type != OfflinePayload.CALL
                                || !invitation.recipient.equalsIgnoreCase(peer)) {
                            throw new IOException("Call cancellation does not match the invitation");
                        }
                    }
                }
                insertOutbox(db, secret, recipient, id, created, OfflinePayload.CALL_CANCEL, ciphertext);
                deleteOutbox(db, hex(callId));
                db.setTransactionSuccessful();
            } finally {
                db.endTransaction();
            }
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
                boolean inserted = db.insertWithOnConflict("received", null, values,
                    SQLiteDatabase.CONFLICT_IGNORE) != -1;
                if (inserted) {
                    long messageId = appendLocked(peer, false, text);
                    Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
                    cipher.init(Cipher.ENCRYPT_MODE, secret);
                    cipher.updateAAD(INCOMING_CONTEXT);
                    cipher.updateAAD(contact);
                    cipher.updateAAD(ByteBuffer.allocate(8).putLong(messageId).array());
                    byte[] nonce = cipher.getIV();
                    if (nonce.length != 12) throw new GeneralSecurityException("Unexpected incoming ID nonce");
                    byte[] data = cipher.doFinal(id);
                    ContentValues incoming = new ContentValues();
                    incoming.put("message_id", messageId);
                    incoming.put("data", ByteBuffer.allocate(12 + data.length).put(nonce).put(data).array());
                    db.insertOrThrow("incoming_ids", null, incoming);
                    ContentValues notification = new ContentValues();
                    notification.put("message_id", messageId);
                    db.insertOrThrow("pending_notifications", null, notification);
                }
                // Retry a lost receipt, but keep only one unsent receipt per received message.
                try (Cursor cursor = db.rawQuery("SELECT outbox_id FROM pending_receipts WHERE token = ?",
                        new String[]{token})) {
                    if (!cursor.moveToFirst()) {
                        insertOutbox(db, secret, recipient, receiptId, created, OfflinePayload.RECEIPT, receiptCiphertext);
                        ContentValues pendingReceipt = new ContentValues();
                        pendingReceipt.put("token", token);
                        pendingReceipt.put("outbox_id", hex(receiptId));
                        db.insertOrThrow("pending_receipts", null, pendingReceipt);
                    }
                }
                db.setTransactionSuccessful();
                return inserted;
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
                    pending.add(decryptOutbox(secret, cursor.getString(0), cursor.getBlob(1)));
                }
            }
            return pending;
        }
    }

    boolean claimMessageAttempt(Outgoing outgoing, long now) throws IOException, GeneralSecurityException {
        synchronized (STORE_LOCK) {
            if (now < 0 || outgoing.type != OfflinePayload.MESSAGE) throw new IOException("Invalid message attempt");
            validateMessageId(outgoing.id);
            String id = hex(outgoing.id);
            SecretKey secret = key(true);
            SQLiteDatabase db = getWritableDatabase();
            db.beginTransaction();
            try {
                try (Cursor cursor = db.query("outbox", new String[]{"data"}, "id = ?",
                        new String[]{id}, null, null, null)) {
                    if (!cursor.moveToFirst()) {
                        db.setTransactionSuccessful();
                        return false;
                    }
                    Outgoing current = decryptOutbox(secret, id, cursor.getBlob(0));
                    if (current.type != OfflinePayload.MESSAGE
                            || !current.recipient.equalsIgnoreCase(outgoing.recipient)) {
                        throw new IOException("Message attempt does not match the outbox");
                    }
                    if (MailboxSynchronizer.messageExpired(current.created, now)) {
                        db.setTransactionSuccessful();
                        return false;
                    }
                }
                try (Cursor cursor = db.query("outbox_attempts", new String[]{"data"}, "id = ?",
                        new String[]{id}, null, null, null)) {
                    if (cursor.moveToFirst()) {
                        byte[] data = cursor.getBlob(0);
                        if (data == null || data.length != 36) throw new GeneralSecurityException("Invalid attempt record");
                        Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
                        cipher.init(Cipher.DECRYPT_MODE, secret, new GCMParameterSpec(128, data, 0, 12));
                        cipher.updateAAD(ATTEMPT_CONTEXT);
                        cipher.updateAAD(outgoing.id);
                        byte[] plaintext = cipher.doFinal(data, 12, data.length - 12);
                        long last;
                        try {
                            last = ByteBuffer.wrap(plaintext).getLong();
                        } finally {
                            Arrays.fill(plaintext, (byte) 0);
                        }
                        if (last < 0) throw new GeneralSecurityException("Invalid attempt time");
                        if (now < last || now - last < MailboxSynchronizer.MESSAGE_RETRY_MS) {
                            db.setTransactionSuccessful();
                            return false;
                        }
                    }
                }
                Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
                cipher.init(Cipher.ENCRYPT_MODE, secret);
                cipher.updateAAD(ATTEMPT_CONTEXT);
                cipher.updateAAD(outgoing.id);
                byte[] nonce = cipher.getIV();
                if (nonce.length != 12) throw new GeneralSecurityException("Unexpected attempt nonce");
                byte[] encrypted = cipher.doFinal(ByteBuffer.allocate(8).putLong(now).array());
                ContentValues values = new ContentValues();
                values.put("id", id);
                values.put("data", ByteBuffer.allocate(12 + encrypted.length).put(nonce).put(encrypted).array());
                if (db.insertWithOnConflict("outbox_attempts", null, values, SQLiteDatabase.CONFLICT_REPLACE) == -1) {
                    throw new SQLiteException("Could not save message attempt");
                }
                db.setTransactionSuccessful();
                return true;
            } finally {
                db.endTransaction();
            }
        }
    }

    private static void deleteOutbox(SQLiteDatabase db, String id) {
        db.delete("outbox_attempts", "id = ?", new String[]{id});
        db.delete("outbox", "id = ?", new String[]{id});
    }

    private static Outgoing decryptOutbox(SecretKey secret, String encodedId, byte[] data)
            throws IOException, GeneralSecurityException {
        byte[] id = parseHex(encodedId, 16);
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
                    && type != OfflinePayload.CALL
                    && type != OfflinePayload.CALL_CANCEL && type != OfflinePayload.READ
                    && type != OfflinePayload.SOCIAL)) {
                throw new GeneralSecurityException("Invalid outbox metadata");
            }
            byte[] ciphertext = new byte[buffer.remaining()];
            buffer.get(ciphertext);
            return new Outgoing(id, hex(recipient), created, type, ciphertext);
        } finally {
            Arrays.fill(plaintext, (byte) 0);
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
                        ContentValues delivered = new ContentValues();
                        delivered.put("delivered", 1);
                        db.update("message_delivery", delivered, "outbox_id = ?",
                            new String[]{hex(referencedId)});
                        deleteOutbox(db, hex(referencedId));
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

    void queueReadReceipts(String peer, List<Entry> entries, RemusConnection identity, long now)
            throws IOException, GeneralSecurityException {
        synchronized (STORE_LOCK) {
            byte[] contact = contact(peer);
            byte[] recipient = peerBytes(peer);
            SecretKey secret = key(true);
            SQLiteDatabase db = getWritableDatabase();
            db.beginTransaction();
            try {
                for (Entry entry : entries) {
                    if (entry.own) continue;
                    try (Cursor cursor = db.rawQuery(
                            "SELECT i.data FROM incoming_ids i JOIN messages m ON m.id = i.message_id "
                            + "WHERE i.message_id = ? AND m.contact = ? AND i.read_queued = 0",
                            new String[]{Long.toString(entry.id), hex(contact)})) {
                        if (!cursor.moveToFirst()) continue;
                        byte[] data = cursor.getBlob(0);
                        if (data == null || data.length != 44) throw new GeneralSecurityException("Invalid incoming ID");
                        Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
                        cipher.init(Cipher.DECRYPT_MODE, secret, new GCMParameterSpec(128, data, 0, 12));
                        cipher.updateAAD(INCOMING_CONTEXT);
                        cipher.updateAAD(contact);
                        cipher.updateAAD(ByteBuffer.allocate(8).putLong(entry.id).array());
                        byte[] reference = cipher.doFinal(data, 12, data.length - 12);
                        byte[] id = new byte[16];
                        new java.security.SecureRandom().nextBytes(id);
                        byte[] plaintext = OfflinePayload.read(id, now, reference).encode();
                        try {
                            insertOutbox(db, secret, recipient, id, now, OfflinePayload.READ,
                                identity.sealOffline(recipient, plaintext));
                        } catch (IllegalStateException error) {
                            throw new IOException("Could not encrypt read receipt", error);
                        } finally {
                            Arrays.fill(reference, (byte) 0);
                            Arrays.fill(plaintext, (byte) 0);
                        }
                        ContentValues values = new ContentValues();
                        values.put("read_queued", 1);
                        db.update("incoming_ids", values, "message_id = ?",
                            new String[]{Long.toString(entry.id)});
                    }
                }
                db.setTransactionSuccessful();
            } finally {
                db.endTransaction();
            }
        }
    }

    void acceptRead(String peer, byte[] id, byte[] reference) throws IOException, GeneralSecurityException {
        synchronized (STORE_LOCK) {
            validateMessageId(id);
            validateMessageId(reference);
            byte[] contact = contact(peer);
            MessageDigest digest = MessageDigest.getInstance("SHA-256");
            digest.update(contact);
            String token = hex(digest.digest(id));
            key(true);
            SQLiteDatabase db = getWritableDatabase();
            db.beginTransaction();
            try {
                ContentValues replay = new ContentValues();
                replay.put("token", token);
                if (db.insertWithOnConflict("received", null, replay, SQLiteDatabase.CONFLICT_IGNORE) != -1) {
                    try (Cursor cursor = db.rawQuery(
                            "SELECT m.contact FROM message_delivery d JOIN messages m ON m.id = d.message_id "
                            + "WHERE d.outbox_id = ?", new String[]{hex(reference)})) {
                        if (cursor.moveToFirst()) {
                            if (!hex(contact).equals(cursor.getString(0))) {
                                throw new IOException("Read receipt does not match the recipient");
                            }
                            ContentValues values = new ContentValues();
                            values.put("delivered", 1);
                            values.put("read", 1);
                            db.update("message_delivery", values, "outbox_id = ?", new String[]{hex(reference)});
                            deleteOutbox(db, hex(reference));
                        }
                    }
                }
                db.setTransactionSuccessful();
            } finally {
                db.endTransaction();
            }
        }
    }

    void submittedReceipt(byte[] id) throws IOException, GeneralSecurityException {
        submittedOutbox(id, OfflinePayload.RECEIPT);
    }

    void submittedRead(byte[] id) throws IOException, GeneralSecurityException {
        submittedOutbox(id, OfflinePayload.READ);
    }

    void submittedCallCancellation(byte[] id) throws IOException, GeneralSecurityException {
        submittedOutbox(id, OfflinePayload.CALL_CANCEL);
    }

    void finishedCallInvitation(byte[] id) throws IOException, GeneralSecurityException {
        submittedOutbox(id, OfflinePayload.CALL);
    }

    private void submittedOutbox(byte[] id, int expectedType) throws IOException, GeneralSecurityException {
        synchronized (STORE_LOCK) {
            validateMessageId(id);
            for (Outgoing outgoing : pendingOutbox()) {
                if (Arrays.equals(outgoing.id, id)) {
                    if (outgoing.type != expectedType) throw new IOException("Unexpected outbox item type");
                    SQLiteDatabase db = getWritableDatabase();
                    db.beginTransaction();
                    try {
                        deleteOutbox(db, hex(id));
                        if (expectedType == OfflinePayload.RECEIPT) {
                            db.delete("pending_receipts", "outbox_id = ?", new String[]{hex(id)});
                        }
                        db.setTransactionSuccessful();
                    } finally {
                        db.endTransaction();
                    }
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

    int unreadCount(String peer) throws IOException, GeneralSecurityException {
        synchronized (STORE_LOCK) {
            byte[] contact = contact(peer);
            if (!context.getDatabasePath(database).exists()) {
                if (existingKey() != null) throw new GeneralSecurityException("Conversation history file is missing");
                return 0;
            }
            key(false);
            try (Cursor cursor = getReadableDatabase().rawQuery(
                    "SELECT COUNT(*) FROM unread_messages u JOIN messages m ON m.id = u.message_id WHERE m.contact = ?",
                    new String[]{hex(contact)})) {
                if (!cursor.moveToFirst()) throw new IOException("Could not count unread messages");
                return cursor.getInt(0);
            }
        }
    }

    void markDisplayedRead(String peer, List<Entry> entries) throws IOException, GeneralSecurityException {
        synchronized (STORE_LOCK) {
            byte[] contact = contact(peer);
            if (entries.isEmpty()) return;
            key(false);
            SQLiteDatabase db = getWritableDatabase();
            db.beginTransaction();
            try {
                for (Entry entry : entries) {
                    if (entry.own) continue;
                    if (entry.id <= 0) throw new IOException("Invalid message ID");
                    db.execSQL("DELETE FROM unread_messages WHERE message_id IN "
                            + "(SELECT id FROM messages WHERE contact = ? AND id = ?)",
                        new Object[]{hex(contact), entry.id});
                }
                db.setTransactionSuccessful();
            } finally {
                db.endTransaction();
            }
        }
    }

    boolean hasIncomingMessage(String peer, long id) throws IOException, GeneralSecurityException {
        synchronized (STORE_LOCK) {
            if (id <= 0) throw new IOException("Invalid message ID");
            byte[] contact = contact(peer);
            if (!context.getDatabasePath(database).exists()) {
                if (existingKey() != null) throw new GeneralSecurityException("Conversation history file is missing");
                return false;
            }
            SecretKey secret = key(false);
            try (Cursor cursor = getReadableDatabase().query("messages", new String[]{"data"},
                    "contact = ? AND id = ?", new String[]{hex(contact), Long.toString(id)},
                    null, null, null)) {
                return cursor.moveToFirst() && !decrypt(secret, contact, id, cursor.getBlob(0)).own;
            }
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
        try (Cursor cursor = getReadableDatabase().rawQuery(
                "SELECT m.id, m.data, d.message_id, d.delivered, o.id, o.data, d.read FROM messages m "
                    + "LEFT JOIN message_delivery d ON d.message_id = m.id "
                    + "LEFT JOIN outbox o ON o.id = d.outbox_id "
                    + "WHERE m.contact = ? AND m.id < ? ORDER BY m.id DESC LIMIT ?",
                new String[]{hex(contact), Long.toString(before), Integer.toString(limit + 1)})) {
            while (entries.size() < limit && cursor.moveToNext()) {
                oldest = cursor.getLong(0);
                Entry entry = decrypt(key, contact, oldest, cursor.getBlob(1));
                int delivery = Entry.LIVE;
                long expiresAt = 0;
                if (!cursor.isNull(2)) {
                    if (cursor.getInt(3) == 1 && cursor.isNull(4)) {
                        delivery = cursor.getInt(6) == 1 ? Entry.READ : Entry.DELIVERED;
                    } else if (cursor.getInt(3) == 0 && !cursor.isNull(4)) {
                        Outgoing outgoing = decryptOutbox(key, cursor.getString(4), cursor.getBlob(5));
                        if (outgoing.type != OfflinePayload.MESSAGE || !outgoing.recipient.equalsIgnoreCase(peer)) {
                            throw new GeneralSecurityException("Invalid message delivery recipient");
                        }
                        long now = System.currentTimeMillis();
                        delivery = MailboxSynchronizer.messageExpired(outgoing.created, now)
                            ? Entry.EXPIRED : Entry.QUEUED;
                        if (delivery == Entry.QUEUED) {
                            expiresAt = outgoing.created > Long.MAX_VALUE - MailboxSynchronizer.MESSAGE_RETENTION_MS
                                ? Long.MAX_VALUE : outgoing.created + MailboxSynchronizer.MESSAGE_RETENTION_MS;
                        }
                    } else if (cursor.getInt(3) == 0 && cursor.isNull(4)) {
                        delivery = Entry.UNKNOWN;
                    } else {
                        throw new GeneralSecurityException("Invalid message delivery state");
                    }
                }
                if (!entry.own && delivery != Entry.LIVE) {
                    throw new GeneralSecurityException("Invalid message delivery state");
                }
                entries.add(new Entry(entry.id, entry.own, entry.text, delivery, expiresAt));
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
