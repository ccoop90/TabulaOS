package org.tabula.remus;

import android.content.Context;
import android.database.Cursor;
import android.database.sqlite.SQLiteDatabase;

import java.io.File;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.security.KeyStore;
import java.util.List;

final class SocialStoreSmoke {
    private static final String DATABASE = "social-smoke.db";
    private static final String ALIAS = "org.tabula.remus.social-smoke";

    static String run(Context context) {
        File database = context.getDatabasePath(DATABASE);
        try {
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            if (database.exists() || new File(database + "-wal").exists()
                    || new File(database + "-shm").exists() || keys.containsAlias(ALIAS)) {
                return "Social test data already exists; refusing to overwrite it";
            }
            try {
                String first = "12".repeat(32);
                String second = "34".repeat(32);
                long now = 1_000_000_000L;
                byte[] id = new byte[16];
                byte[] oldId = new byte[16];
                oldId[0] = 1;
                OfflinePayload post = OfflinePayload.social(id, now, "private social marker");
                try (ConversationStore store = new ConversationStore(context, DATABASE, ALIAS)) {
                    if (!store.acceptSocial(first, post, now) || store.acceptSocial(first, post, now)
                            || !store.acceptSocial(second, post, now)) return "Social deduplication failed";
                    if (store.acceptSocial(first, OfflinePayload.social(oldId,
                            now - ConversationStore.SOCIAL_RETENTION_MS, "expired"), now)) {
                        return "Expired social post was accepted";
                    }
                    try {
                        store.acceptSocial(first, OfflinePayload.social(oldId, now + 30_001, "future"), now);
                        return "Future social post was accepted";
                    } catch (IOException expected) {
                        // Expected validation failure.
                    }
                    try (Cursor cursor = store.getReadableDatabase().query("social_posts", new String[]{"data"},
                            null, null, null, null, null)) {
                        while (cursor.moveToNext()) {
                            String data = new String(cursor.getBlob(0), StandardCharsets.ISO_8859_1);
                            if (data.contains("private social marker")) return "Social text is not encrypted";
                        }
                    }
                    List<ConversationStore.SocialPost> posts = store.socialPosts(now);
                    if (posts.size() != 2 || !posts.get(0).text.equals("private social marker")) {
                        return "Social posts did not survive storage";
                    }
                    if (store.socialPosts(now + ConversationStore.SOCIAL_RETENTION_MS - 1).size() != 2
                            || !store.socialPosts(now + ConversationStore.SOCIAL_RETENTION_MS).isEmpty()) {
                        return "Social retention boundary failed";
                    }
                    byte[] outgoingId = new byte[16];
                    outgoingId[0] = 5;
                    ConversationStore.Outgoing outgoing = new ConversationStore.Outgoing(outgoingId, second, now,
                        OfflinePayload.SOCIAL, new byte[120]);
                    try {
                        store.queueSocial(first, post, List.of(outgoing, outgoing), now);
                        return "Duplicate social recipient ID was accepted";
                    } catch (android.database.sqlite.SQLiteConstraintException expected) {
                        if (!store.socialPosts(now).isEmpty() || !store.pendingOutbox().isEmpty()) {
                            return "Failed social snapshot was not rolled back";
                        }
                    }
                    store.queueSocial(first, post, List.of(outgoing), now);
                    try {
                        store.acknowledgeSocial(first, outgoingId);
                        return "Wrong contact acknowledged a social post";
                    } catch (IOException expected) {
                        if (store.pendingOutbox().size() != 1) return "Wrong contact removed a social post";
                    }
                    store.pruneSocialOutbox(now + ConversationStore.SOCIAL_RETENTION_MS - 1);
                    if (store.pendingOutbox().size() != 1) return "Social outbox expired early";
                    store.pruneSocialOutbox(now + ConversationStore.SOCIAL_RETENTION_MS);
                    if (!store.pendingOutbox().isEmpty()) return "Expired social outbox was not removed";
                    SQLiteDatabase db = store.getWritableDatabase();
                    db.execSQL("DROP TABLE social_posts");
                    db.setVersion(11);
                }
                try (ConversationStore store = new ConversationStore(context, DATABASE, ALIAS)) {
                    if (!store.socialPosts(now).isEmpty() || !store.acceptSocial(first, post, now)) {
                        return "Version 11 social migration failed";
                    }
                    SQLiteDatabase db = store.getWritableDatabase();
                    db.execSQL("UPDATE social_posts SET data = zeroblob(length(data))");
                    try {
                        store.socialPosts(now);
                        return "Corrupt social record was accepted";
                    } catch (java.security.GeneralSecurityException expected) {
                        // Expected integrity failure.
                    }
                }
                return "PASS: encrypted social storage, deduplication, expiry, integrity and migration";
            } finally {
                context.deleteDatabase(DATABASE);
                keys.deleteEntry(ALIAS);
            }
        } catch (Exception error) {
            return "FAIL: " + error;
        }
    }
}
