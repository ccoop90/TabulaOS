package org.tabula.remus;

import android.content.Context;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.File;
import java.security.KeyStore;
import java.util.Arrays;

final class DeliveryPairSmoke {
    private static final String MESSAGE = "isolated background delivery test";

    static String identity(Context context) {
        try {
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            if (new File(context.getFilesDir(), "identity.v1").exists()
                    || new File(context.getFilesDir(), "settings.v1").exists()
                    || keys.containsAlias("org.tabula.remus.identity.v1")
                    || keys.containsAlias("org.tabula.remus.settings.v1")
                    || ConversationStoreSmoke.databaseFilesExist(context.getDatabasePath("conversations.v1.db"))) {
                return "Existing app data; refusing to overwrite it";
            }
            byte[] privateKey = new IdentityStore(context).loadOrCreate();
            try (RemusConnection identity = new RemusConnection(new CallListeningService.IdentityListener(), privateKey)) {
                return "PASS: " + ConversationStore.hex(identity.publicKey());
            } finally {
                Arrays.fill(privateKey, (byte) 0);
            }
        } catch (Exception error) {
            return "Could not create test identity: " + error;
        }
    }

    static String configure(Context context, String peer, boolean sender) {
        try {
            ConversationStore.peerBytes(peer);
            if (!new File(context.getFilesDir(), "identity.v1").exists()
                    || new File(context.getFilesDir(), "settings.v1").exists()
                    || ConversationStoreSmoke.databaseFilesExist(context.getDatabasePath("conversations.v1.db"))) {
                return "Unexpected test state; refusing to overwrite it";
            }
            SetupQr setup = new SetupQr("10.0.2.2", 41435, "00".repeat(32),
                "127.0.0.1", 3478, "test", "test");
            JSONObject settings = new JSONObject()
                .put("setup", setup.encode())
                .put("contacts", new JSONArray().put(new JSONObject().put("key", peer).put("alias", "Test peer")))
                .put(CallListeningService.DELIVERY_ENABLED, true);
            new AppStore(context).save(settings);
            if (sender) {
                byte[] privateKey = new IdentityStore(context).loadOrCreate();
                try (RemusConnection identity = new RemusConnection(new CallListeningService.IdentityListener(), privateKey);
                     ConversationStore store = new ConversationStore(context)) {
                    MailboxSynchronizer.queueMessage(identity, store, peer, MESSAGE, System.currentTimeMillis());
                } finally {
                    Arrays.fill(privateKey, (byte) 0);
                }
            }
            return "PASS: test peer configured";
        } catch (Exception error) {
            return "Could not configure test peer: " + error;
        }
    }

    static String check(Context context, String peer, boolean sender) {
        try (ConversationStore store = new ConversationStore(context)) {
            ConversationStore.Entry entry = store.latest(peer);
            if (entry == null || !MESSAGE.equals(entry.text) || entry.own != sender) {
                return "Expected background message was not saved";
            }
            if (sender && entry.delivery != ConversationStore.Entry.DELIVERED) {
                return "Background message lacks a confirmed delivery receipt: " + entry.delivery;
            }
            return "PASS: background message " + (sender ? "confirmed delivered" : "received");
        } catch (Exception error) {
            return "Could not verify background message: " + error;
        }
    }

    private DeliveryPairSmoke() {}
}
