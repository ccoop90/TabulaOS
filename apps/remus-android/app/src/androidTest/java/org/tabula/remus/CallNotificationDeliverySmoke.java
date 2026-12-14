package org.tabula.remus;

import android.app.NotificationManager;
import android.content.Context;

import java.io.IOException;
import java.security.KeyStore;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.UUID;

final class CallNotificationDeliverySmoke {
    private static final String DATABASE = "call-notification-delivery-smoke.db";
    private static final String ALIAS = "org.tabula.remus.call-notification-delivery-smoke";

    static String run(Context context) {
        String channel = "remus-test-call-delivery-" + UUID.randomUUID();
        NotificationManager manager = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
        CallNotifications notifications = new CallNotifications(context, channel);
        byte[] callId = new byte[16];
        callId[0] = 9;
        String peer = null;
        boolean setupStarted = false;
        try {
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            if (ConversationStoreSmoke.databaseFilesExist(context.getDatabasePath(DATABASE)) || keys.containsAlias(ALIAS)) {
                return "Call notification test data already exists";
            }
            setupStarted = true;
            try (RemusConnection alice = new RemusConnection(new Events());
                 RemusConnection bob = new RemusConnection(new Events());
                 ConversationStore store = new ConversationStore(context, DATABASE, ALIAS)) {
                peer = ConversationStore.hex(alice.publicKey());
                TestGateway relay = new TestGateway();
                MailboxSynchronizer.Listener listener = new MailboxSynchronizer.Listener() {
                    @Override public void onMessage(String contact, long id, String text) {
                        throw new AssertionError("Unexpected message");
                    }
                    @Override public void onReceipt(String contact) { throw new AssertionError("Unexpected receipt"); }
                    @Override public void onRemovedContact() { throw new AssertionError("Unexpected removed contact"); }
                    @Override public void onIncomingCall(String contact, byte[] id, long expires) throws IOException {
                        notifications.show(contact, id, "Alice", expires);
                    }
                    @Override public void onCallEnded(String contact, byte[] id) throws IOException {
                        notifications.cancel(contact, id);
                    }
                };
                MailboxSynchronizer sync = new MailboxSynchronizer(bob, store, relay, listener, System::currentTimeMillis);
                Map<String, String> contacts = Map.of(peer, "Alice");
                long now = System.currentTimeMillis();
                relay.add(alice, bob.publicKey(), OfflinePayload.call(callId, now), now);
                relay.failNextAck = true;
                try {
                    sync.sync(contacts);
                    return "Call acknowledgement failure was ignored";
                } catch (IOException expected) {
                    if (CallNotificationSmoke.waitForCount(manager, channel, 1).size() != 1) {
                        return "Encrypted call did not produce a notification";
                    }
                }
                sync.sync(contacts);
                if (CallNotificationSmoke.waitForCount(manager, channel, 1).size() != 1) {
                    return "Call retry duplicated the notification";
                }
                byte[] cancelId = callId.clone();
                cancelId[0]++;
                now = System.currentTimeMillis();
                relay.add(alice, bob.publicKey(), OfflinePayload.cancelCall(cancelId, now, callId), now);
                sync.sync(contacts);
                if (!CallNotificationSmoke.waitForCount(manager, channel, 0).isEmpty()) {
                    return "Encrypted cancellation did not dismiss the notification";
                }
                return "PASS: encrypted call notification, acknowledgement retry and cancellation";
            }
        } catch (Exception error) {
            return "Call notification delivery test failed: " + error;
        } finally {
            if (peer != null) {
                try {
                    notifications.cancel(peer, callId);
                } catch (IOException error) {
                    throw new AssertionError("Could not clean up call notification", error);
                }
            }
            manager.deleteNotificationChannel(channel);
            if (setupStarted) {
                context.deleteDatabase(DATABASE);
                try {
                    KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
                    keys.load(null);
                    keys.deleteEntry(ALIAS);
                } catch (Exception error) {
                    throw new AssertionError("Could not clean up test key", error);
                }
            }
        }
    }

    private static final class TestGateway implements MailboxSynchronizer.Gateway {
        final Map<String, MailboxTransport.Entry> entries = new LinkedHashMap<>();
        boolean failNextAck;

        void add(RemusConnection sender, byte[] recipient, OfflinePayload payload, long created) throws IOException {
            byte[] plaintext = payload.encode();
            try {
                entries.put(ConversationStore.hex(payload.id), new MailboxTransport.Entry(sender.publicKey(),
                    payload.id.clone(), created, sender.sealOffline(recipient, plaintext)));
            } finally {
                Arrays.fill(plaintext, (byte) 0);
            }
        }
        @Override public void setContacts(List<byte[]> contacts) {}
        @Override public void put(byte[] recipient, byte[] id, byte[] ciphertext) throws IOException {
            throw new IOException("Unexpected outgoing message");
        }
        @Override public List<MailboxTransport.Entry> fetch(MailboxTransport.Entry after) throws IOException {
            if (after != null) throw new IOException("Unexpected extra mailbox page");
            return new ArrayList<>(entries.values());
        }
        @Override public void acknowledge(byte[] sender, byte[] id) throws IOException {
            if (failNextAck) {
                failNextAck = false;
                throw new IOException("Simulated interruption");
            }
            entries.remove(ConversationStore.hex(id));
        }
    }

    private static final class Events implements RemusConnection.Listener {
        @Override public void onConnected() {}
        @Override public void onMessage(String text) {}
        @Override public void onError(String error) {}
        @Override public void onClosed() {}
    }

    private CallNotificationDeliverySmoke() {}
}
