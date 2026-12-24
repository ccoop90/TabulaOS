package org.tabula.remus;

import android.content.Context;
import android.os.SystemClock;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.File;
import java.io.IOException;
import java.net.ServerSocket;
import java.net.Socket;
import java.security.KeyStore;
import java.util.Map;
import java.util.UUID;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicReference;

final class LiveDeliveryLegacySmoke {
    private static final String HELLO =
        "Remus delivery compatibility check. Update Remus for delivery receipts. [delivery-v1:";
    private static final String READY = "Remus delivery compatibility confirmation [delivery-v1:";

    static String run(Context context, boolean social) {
        RemusConnection updated = null;
        RemusConnection legacy = null;
        Thread updatedThread = null;
        Thread legacyThread = null;
        boolean created = false;
        String database = "social-legacy-smoke.db";
        String alias = "org.tabula.remus.social-legacy-smoke";
        File settings = new File(context.getFilesDir(), "settings.v1");
        try {
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            if (settings.exists() || new File(settings.getPath() + ".bak").exists()
                    || new File(settings.getPath() + ".new").exists()
                    || keys.containsAlias("org.tabula.remus.settings.v1")
                    || ConversationStoreSmoke.databaseFilesExist(context.getDatabasePath(database))
                    || keys.containsAlias(alias)) {
                return "Existing settings found; refusing to run compatibility test";
            }
            AtomicReference<String> failure = new AtomicReference<>();
            AtomicReference<RemusConnection> oldPeer = new AtomicReference<>();
            AtomicBoolean answered = new AtomicBoolean();
            AtomicBoolean confirmed = new AtomicBoolean();
            String legacyId = social ? LiveDelivery.newSocialChallenge()
                : UUID.randomUUID().toString().replace("-", "");
            RemusConnection.Listener oldListener = new RemusConnection.Listener() {
                @Override public void onConnected() {
                    try {
                        oldPeer.get().sendDeliveryNotice(HELLO + legacyId + "]");
                    } catch (IOException error) {
                        failure.set(error.toString());
                    }
                }
                @Override public void onMessage(String text) {
                    try {
                        if (text.startsWith(HELLO) && text.endsWith("]")) {
                            String id = text.substring(HELLO.length(), text.length() - 1);
                            if (!id.matches("[0-9a-f]{32}")) throw new IOException("Invalid legacy notice");
                            oldPeer.get().sendDeliveryNotice(READY + id + "]");
                            answered.set(true);
                        } else if (text.equals(READY + legacyId + "]")) {
                            confirmed.set(true);
                        } else {
                            throw new IOException("Unexpected legacy message");
                        }
                    } catch (IOException error) {
                        failure.set(error.toString());
                    }
                }
                @Override public void onError(String error) { failure.compareAndSet(null, error); }
                @Override public void onClosed() {}
            };
            RemusConnection.Listener updatedListener = new RemusConnection.Listener() {
                @Override public void onConnected() {}
                @Override public void onMessage(String text) { failure.set("Unexpected updated message"); }
                @Override public void onError(String error) { failure.compareAndSet(null, error); }
                @Override public void onClosed() {}
            };
            updated = new RemusConnection(updatedListener);
            legacy = new RemusConnection(oldListener);
            oldPeer.set(legacy);
            byte[] updatedKey = updated.publicKey();
            byte[] legacyKey = legacy.publicKey();
            if (!social) {
                created = true;
                String peer = ConversationStore.hex(legacyKey);
                JSONArray contacts = new JSONArray().put(new JSONObject().put("key", peer).put("alias", "Legacy"));
                new AppStore(context).save(new JSONObject().put("contacts", contacts));
                try (ConversationStore store = new ConversationStore(context, database, alias)) {
                    SocialDelivery.queue(updated, store, Map.of(peer, "Legacy"), "legacy compatibility",
                        System.currentTimeMillis());
                }
            }
            updated.enableLiveDelivery(context, legacyKey, () -> new ConversationStore(context, database, alias));
            RemusConnection first = updated;
            RemusConnection second = legacy;
            try (ServerSocket server = new ServerSocket(0)) {
                Socket outgoing = new Socket("127.0.0.1", server.getLocalPort());
                Socket incoming = server.accept();
                updatedThread = new Thread(() -> first.run(outgoing, legacyKey, true));
                legacyThread = new Thread(() -> second.run(incoming, updatedKey, false));
                updatedThread.start();
                legacyThread.start();
            }
            long deadline = SystemClock.uptimeMillis() + 15_000;
            while (SystemClock.uptimeMillis() < deadline) {
                if (failure.get() != null) return "Legacy compatibility failed: " + failure.get();
                if (answered.get() && confirmed.get() && updated.supportsLiveDelivery()) {
                    if (updated.socialDeliveryCompatible() != social) {
                        return "Peer social capability was not detected correctly";
                    }
                    if (!social) {
                        Thread.sleep(1000);
                        if (failure.get() != null) return "Legacy peer received a social frame: " + failure.get();
                        try (ConversationStore store = new ConversationStore(context, database, alias)) {
                            if (store.pendingOutbox().size() != 1) return "Legacy social post was not retained";
                        }
                    }
                    return "PASS: delivery remains compatible with peer capability detection";
                }
                Thread.sleep(50);
            }
            return "Legacy compatibility handshake timed out";
        } catch (Exception error) {
            return "Legacy compatibility test failed: " + error;
        } finally {
            if (updated != null) updated.close();
            if (legacy != null) legacy.close();
            try {
                if (updatedThread != null) updatedThread.join(5000);
                if (legacyThread != null) legacyThread.join(5000);
                if (created) {
                    context.deleteDatabase(database);
                    if (settings.exists() && !settings.delete()) throw new AssertionError("Settings cleanup failed");
                    KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
                    keys.load(null);
                    keys.deleteEntry(alias);
                    keys.deleteEntry("org.tabula.remus.settings.v1");
                }
            } catch (Exception error) {
                throw new AssertionError(error);
            }
        }
    }

    private LiveDeliveryLegacySmoke() {}
}
