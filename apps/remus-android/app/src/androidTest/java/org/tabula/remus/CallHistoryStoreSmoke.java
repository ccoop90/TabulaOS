package org.tabula.remus;

import android.content.ContentValues;
import android.content.Context;
import android.database.Cursor;
import android.database.sqlite.SQLiteDatabase;

import java.io.File;
import java.security.GeneralSecurityException;
import java.security.KeyStore;
import java.util.Arrays;
import java.util.List;

final class CallHistoryStoreSmoke {
    private static final String DATABASE = "call-history-smoke.db";
    private static final String ALIAS = "org.tabula.remus.call-history-smoke";

    static String run(Context context) {
        File database = context.getDatabasePath(DATABASE);
        boolean created = false;
        try {
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            if (ConversationStoreSmoke.databaseFilesExist(database) || keys.containsAlias(ALIAS)) {
                return "Existing call history test data found; refusing to overwrite it";
            }
            created = true;
            String first = "12".repeat(32);
            String second = "34".repeat(32);
            long now = CallHistoryStore.RETENTION_MS + 1000;
            try (CallHistoryStore store = new CallHistoryStore(context, DATABASE, ALIAS)) {
                if (!store.load(now).isEmpty()) return "New call history was not empty";
                store.append(first, now - CallHistoryStore.RETENTION_MS, true, true);
                store.append(second, now - CallHistoryStore.RETENTION_MS + 1, false, false);
                store.append(first, now, true, true);
                List<CallHistoryStore.Entry> entries = store.load(now);
                if (entries.size() != 2 || !entries.get(0).peer.equals(first)
                        || !entries.get(0).outgoing || !entries.get(0).connected
                        || !entries.get(1).peer.equals(second) || entries.get(1).outgoing
                        || entries.get(1).connected) return "Call history retention or fields were incorrect";
                SQLiteDatabase db = store.getWritableDatabase();
                byte[] envelope;
                try (Cursor cursor = db.rawQuery("SELECT data FROM calls ORDER BY id DESC LIMIT 1", null)) {
                    if (!cursor.moveToFirst()) return "Call history entry was not stored";
                    envelope = cursor.getBlob(0);
                }
                if (contains(envelope, ConversationStore.peerBytes(first))) {
                    return "Call history was stored in plaintext";
                }
                ContentValues copy = new ContentValues();
                copy.put("data", envelope);
                long duplicate = db.insertOrThrow("calls", null, copy);
                try {
                    store.load(now);
                    return "Call history accepted an entry copied to another row";
                } catch (GeneralSecurityException expected) {
                    db.delete("calls", "id = ?", new String[]{Long.toString(duplicate)});
                }
                store.clear();
                byte[] incomingId = new byte[16];
                incomingId[0] = 9;
                store.incoming(second, incomingId, now, now + 100);
                store.incoming(second, incomingId, now + 1, now + 100);
                entries = store.load(now + 99);
                if (entries.size() != 1 || entries.get(0).missed(now + 99)
                        || !entries.get(0).missed(now + 100)) {
                    return "Incoming call was duplicated or missed at the wrong time";
                }
                store.activate(second, incomingId, now + 10);
                entries = store.load(now + 100);
                if (entries.get(0).state != CallHistoryStore.Entry.ACTIVE || entries.get(0).missed(now + 100)) {
                    return "Answered call was marked missed while active";
                }
                store.finish(second, incomingId, now + 20, false, true);
                store.incoming(second, incomingId, now + 21, now + 100);
                entries = store.load(now + 100);
                if (entries.size() != 1 || !entries.get(0).connected || entries.get(0).missed(now + 100)) {
                    return "Answered call was duplicated or remained missed";
                }
                byte[] otherId = new byte[16];
                otherId[0] = 10;
                store.incoming(second, otherId, now, now + 100);
                store.incoming(first, otherId, now, now + 100);
                if (store.load(now + 100).size() != 3) return "Calls from distinct contacts were merged";
                store.stopRinging(second, otherId, now + 20);
                entries = store.load(now + 20);
                if (entries.get(0).missed(now + 20) || !entries.get(1).missed(now + 20)) {
                    return "Stopped ringing changed the wrong contact or remained ringing";
                }
                store.stopRinging(second, incomingId, now + 20);
                if (!store.load(now + 20).get(2).connected) return "Cancellation changed an answered call";
            }
            try (CallHistoryStore reopened = new CallHistoryStore(context, DATABASE, ALIAS)) {
                if (reopened.load(now).size() != 3) return "Call history did not survive reopen";
                reopened.clear();
                if (!reopened.load(now).isEmpty()) return "Call history was not cleared";
            }
            return "PASS: encrypted call history, retention, integrity and clearing";
        } catch (Exception error) {
            return "FAIL: call history store: " + error;
        } finally {
            if (created) {
                if (ConversationStoreSmoke.databaseFilesExist(database) && !context.deleteDatabase(DATABASE)) {
                    throw new AssertionError("Could not remove call history test database");
                }
                try {
                    KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
                    keys.load(null);
                    keys.deleteEntry(ALIAS);
                } catch (Exception error) {
                    throw new AssertionError("Could not remove call history test key", error);
                }
            }
        }
    }

    private static boolean contains(byte[] bytes, byte[] needle) {
        for (int i = 0; i <= bytes.length - needle.length; i++) {
            if (Arrays.equals(Arrays.copyOfRange(bytes, i, i + needle.length), needle)) return true;
        }
        return false;
    }

    private CallHistoryStoreSmoke() {}
}
