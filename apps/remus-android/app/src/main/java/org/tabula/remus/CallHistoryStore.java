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
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.security.KeyStore;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;

final class CallHistoryStore extends SQLiteOpenHelper {
    static final String ENABLED = "callHistoryEnabled";
    static final long RETENTION_MS = 7L * 24 * 60 * 60 * 1000;
    private static final String DATABASE = "call-history.v1.db";
    private static final String ALIAS = "org.tabula.remus.call-history.v1";
    private static final byte VERSION = 1;
    private static final byte[] CONTEXT = "tabula-remus-call-history-v1".getBytes(StandardCharsets.US_ASCII);
    private static final Object LOCK = new Object();
    private final Context context;
    private final String database;
    private final String alias;

    static final class Entry {
        static final int PENDING = 0;
        static final int ENDED = 1;
        static final int CONNECTED = 2;
        static final int ACTIVE = 3;
        final String peer;
        final long time;
        final boolean outgoing;
        final boolean connected;
        final byte[] callId;
        final long ringExpires;
        final int state;

        Entry(String peer, long time, boolean outgoing, boolean connected) {
            this(peer, time, outgoing, connected ? CONNECTED : ENDED, null, 0);
        }

        Entry(String peer, long time, boolean outgoing, int state, byte[] callId, long ringExpires) {
            this.peer = peer;
            this.time = time;
            this.outgoing = outgoing;
            this.connected = state == CONNECTED;
            this.callId = callId == null ? null : callId.clone();
            this.ringExpires = ringExpires;
            this.state = state;
        }

        boolean missed(long now) {
            return !outgoing && state == PENDING && now >= ringExpires;
        }
    }

    CallHistoryStore(Context context) {
        this(context, DATABASE, ALIAS);
    }

    CallHistoryStore(Context context, String database, String alias) {
        super(context, database, null, 1);
        this.context = context.getApplicationContext();
        this.database = database;
        this.alias = alias;
    }

    @Override public void onCreate(SQLiteDatabase db) {
        db.execSQL("CREATE TABLE calls (id INTEGER PRIMARY KEY AUTOINCREMENT, data BLOB NOT NULL)");
    }

    @Override public void onUpgrade(SQLiteDatabase db, int oldVersion, int newVersion) {
        throw new IllegalStateException("Unsupported call history database version");
    }

    void append(String peer, long time, boolean outgoing, boolean connected)
            throws IOException, GeneralSecurityException {
        save(new Entry(peer, time, outgoing, connected), false);
    }

    void incoming(String peer, byte[] callId, long time, long expires)
            throws IOException, GeneralSecurityException {
        validateCallId(callId);
        if (time < 0 || expires < time) throw new IOException("Invalid incoming call time");
        save(new Entry(peer, time, false, Entry.PENDING, callId, expires), true);
    }

    void finish(String peer, byte[] callId, long time, boolean outgoing, boolean connected)
            throws IOException, GeneralSecurityException {
        validateCallId(callId);
        save(new Entry(peer, time, outgoing, connected ? Entry.CONNECTED : Entry.ENDED, callId, 0), false);
    }

    void activate(String peer, byte[] callId, long time) throws IOException, GeneralSecurityException {
        validateCallId(callId);
        save(new Entry(peer, time, false, Entry.ACTIVE, callId, 0), false);
    }

    void stopRinging(String peer, byte[] callId, long time) throws IOException, GeneralSecurityException {
        validateCallId(callId);
        ConversationStore.peerBytes(peer);
        if (time < 0) throw new IOException("Invalid call time");
        synchronized (LOCK) {
            if (!context.getDatabasePath(database).exists()) {
                if (existingKey() != null) throw new GeneralSecurityException("Call history file is missing");
                return;
            }
            SecretKey key = key(false);
            SQLiteDatabase db = getWritableDatabase();
            db.beginTransaction();
            try {
                try (Cursor cursor = db.query("calls", new String[]{"id", "data"},
                        null, null, null, null, null)) {
                    while (cursor.moveToNext()) {
                        long id = cursor.getLong(0);
                        Entry existing = decrypt(key, id, cursor.getBlob(1));
                        if (existing.state != Entry.PENDING || existing.callId == null
                                || !existing.peer.equalsIgnoreCase(peer)
                                || !Arrays.equals(existing.callId, callId)) continue;
                        long expires = Math.max(existing.time, Math.min(existing.ringExpires, time));
                        byte[] plaintext = ByteBuffer.allocate(66).put(ConversationStore.peerBytes(peer))
                            .put(callId).putLong(existing.time).putLong(expires).put((byte) 0)
                            .put((byte) Entry.PENDING).array();
                        try {
                            write(db, key, id, plaintext);
                        } finally {
                            Arrays.fill(plaintext, (byte) 0);
                        }
                        break;
                    }
                }
                db.setTransactionSuccessful();
            } finally {
                db.endTransaction();
            }
        }
    }

    private void save(Entry entry, boolean incoming) throws IOException, GeneralSecurityException {
        byte[] contact = ConversationStore.peerBytes(entry.peer);
        long time = entry.time;
        if (time < 0) throw new IOException("Invalid call time");
        synchronized (LOCK) {
            SecretKey key = key(true);
            SQLiteDatabase db = getWritableDatabase();
            db.beginTransaction();
            try {
                long id = 0;
                if (entry.callId != null) {
                    try (Cursor cursor = db.query("calls", new String[]{"id", "data"},
                            null, null, null, null, null)) {
                        while (cursor.moveToNext()) {
                            Entry existing = decrypt(key, cursor.getLong(0), cursor.getBlob(1));
                            if (existing.callId != null && existing.peer.equalsIgnoreCase(entry.peer)
                                    && Arrays.equals(existing.callId, entry.callId)) {
                                if (incoming || existing.state == Entry.ENDED || existing.state == Entry.CONNECTED
                                        || (existing.state == Entry.ACTIVE && entry.state == Entry.ACTIVE)) {
                                    db.setTransactionSuccessful();
                                    return;
                                }
                                if (entry.outgoing) throw new IOException("Invalid call history direction");
                                id = cursor.getLong(0);
                                entry = new Entry(entry.peer, existing.time, false, entry.state, entry.callId, 0);
                                break;
                            }
                        }
                    }
                }
                if (id == 0) {
                    ContentValues placeholder = new ContentValues();
                    placeholder.put("data", new byte[0]);
                    id = db.insertOrThrow("calls", null, placeholder);
                }
                byte[] plaintext = entry.callId == null
                    ? ByteBuffer.allocate(42).put(contact).putLong(entry.time)
                        .put((byte) (entry.outgoing ? 1 : 0)).put((byte) (entry.connected ? 1 : 0)).array()
                    : ByteBuffer.allocate(66).put(contact).put(entry.callId).putLong(entry.time)
                        .putLong(entry.ringExpires).put((byte) (entry.outgoing ? 1 : 0))
                        .put((byte) entry.state).array();
                try {
                    write(db, key, id, plaintext);
                } finally {
                    Arrays.fill(plaintext, (byte) 0);
                }
                db.setTransactionSuccessful();
            } finally {
                db.endTransaction();
            }
        }
    }

    private static void write(SQLiteDatabase db, SecretKey key, long id, byte[] plaintext)
            throws GeneralSecurityException, IOException {
        Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
        cipher.init(Cipher.ENCRYPT_MODE, key);
        cipher.updateAAD(CONTEXT);
        cipher.updateAAD(ByteBuffer.allocate(8).putLong(id).array());
        byte[] nonce = cipher.getIV();
        if (nonce.length != 12) throw new GeneralSecurityException("Unexpected call history nonce");
        byte[] ciphertext = cipher.doFinal(plaintext);
        ByteBuffer envelope = ByteBuffer.allocate(1 + nonce.length + ciphertext.length);
        envelope.put(VERSION).put(nonce).put(ciphertext);
        ContentValues values = new ContentValues();
        values.put("data", envelope.array());
        if (db.update("calls", values, "id = ?", new String[]{Long.toString(id)}) != 1) {
            throw new IOException("Could not save call history");
        }
    }

    List<Entry> load(long now) throws IOException, GeneralSecurityException {
        if (now < 0) throw new IOException("Invalid device clock");
        synchronized (LOCK) {
            List<Entry> entries = new ArrayList<>();
            if (!context.getDatabasePath(database).exists()) {
                if (existingKey() != null) throw new GeneralSecurityException("Call history file is missing");
                return entries;
            }
            SecretKey key = key(false);
            SQLiteDatabase db = getWritableDatabase();
            db.beginTransaction();
            try {
                List<Long> expired = new ArrayList<>();
                try (Cursor cursor = db.query("calls", new String[]{"id", "data"},
                        null, null, null, null, "id DESC")) {
                    while (cursor.moveToNext()) {
                        long id = cursor.getLong(0);
                        Entry entry = decrypt(key, id, cursor.getBlob(1));
                        if (now >= entry.time && now - entry.time >= RETENTION_MS) expired.add(id);
                        else entries.add(entry);
                    }
                }
                for (long id : expired) db.delete("calls", "id = ?", new String[]{Long.toString(id)});
                db.setTransactionSuccessful();
                return entries;
            } finally {
                db.endTransaction();
            }
        }
    }

    void clear() throws IOException, GeneralSecurityException {
        synchronized (LOCK) {
            if (!context.getDatabasePath(database).exists()) {
                if (existingKey() != null) throw new GeneralSecurityException("Call history file is missing");
                return;
            }
            key(false);
            getWritableDatabase().delete("calls", null, null);
        }
    }

    private static Entry decrypt(SecretKey key, long id, byte[] envelope) throws GeneralSecurityException {
        if (envelope == null || (envelope.length != 71 && envelope.length != 95) || envelope[0] != VERSION) {
            throw new GeneralSecurityException("Invalid call history entry");
        }
        Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
        cipher.init(Cipher.DECRYPT_MODE, key, new GCMParameterSpec(128, envelope, 1, 12));
        cipher.updateAAD(CONTEXT);
        cipher.updateAAD(ByteBuffer.allocate(8).putLong(id).array());
        byte[] plaintext = cipher.doFinal(envelope, 13, envelope.length - 13);
        try {
            ByteBuffer data = ByteBuffer.wrap(plaintext);
            byte[] peer = new byte[32];
            data.get(peer);
            if (envelope.length == 95) {
                byte[] callId = new byte[16];
                data.get(callId);
                long time = data.getLong();
                long expires = data.getLong();
                byte outgoing = data.get();
                byte state = data.get();
                if (time < 0 || (outgoing != 0 && outgoing != 1) || state < Entry.PENDING
                        || state > Entry.ACTIVE || (state == Entry.PENDING
                            ? outgoing != 0 || expires < time : expires != 0)) {
                    throw new GeneralSecurityException("Invalid call history entry");
                }
                return new Entry(ConversationStore.hex(peer), time, outgoing == 1, state, callId, expires);
            }
            long time = data.getLong();
            byte outgoing = data.get();
            byte connected = data.get();
            if (time < 0 || (outgoing != 0 && outgoing != 1) || (connected != 0 && connected != 1)) {
                throw new GeneralSecurityException("Invalid call history entry");
            }
            return new Entry(ConversationStore.hex(peer), time, outgoing == 1, connected == 1);
        } finally {
            Arrays.fill(plaintext, (byte) 0);
        }
    }

    private static void validateCallId(byte[] id) throws IOException {
        if (id == null || id.length != 16) throw new IOException("Invalid call ID");
    }

    private SecretKey key(boolean create) throws IOException, GeneralSecurityException {
        SecretKey key = existingKey();
        boolean exists = context.getDatabasePath(database).exists();
        if (key != null && !exists) throw new GeneralSecurityException("Call history file is missing");
        if (key == null && (exists || !create)) throw new GeneralSecurityException("Call history key is unavailable");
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

    private SecretKey existingKey() throws IOException, GeneralSecurityException {
        KeyStore keystore = KeyStore.getInstance("AndroidKeyStore");
        keystore.load(null);
        return (SecretKey) keystore.getKey(alias, null);
    }
}
