package org.tabula.remus;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.content.Context;
import android.net.ConnectivityManager;
import android.net.Network;
import android.service.notification.StatusBarNotification;

import java.io.IOException;
import java.security.KeyStore;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.UUID;
import javax.net.ssl.SSLSocketFactory;

final class MessageNotificationDeliverySmoke {
    private static final String DATABASE = "message-notification-delivery-smoke.db";
    private static final String ALIAS = "org.tabula.remus.message-notification-delivery-smoke";

    static String run(Context context, boolean denied) {
        return run(context, denied, null, 0, null);
    }

    static String runLive(Context context, String host, int port, String certificate) {
        try {
            return run(context, false, host, port, RelaySmoke.testTls(certificate).getSocketFactory());
        } catch (Exception error) {
            return "Message notification TLS setup failed: " + error;
        }
    }

    private static String run(Context context, boolean denied, String host, int port, SSLSocketFactory factory) {
        String channel = "remus-test-messages-" + UUID.randomUUID();
        String blockedChannel = channel + "-blocked";
        NotificationManager manager = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
        MessageNotifications notifications = new MessageNotifications(context, channel);
        boolean setupStarted = false;
        long messageId = 0;
        try {
            if (denied) {
                try {
                    notifications.show("12".repeat(32), 1);
                    return "Message notification was accepted without permission";
                } catch (IOException expected) {
                    return expected.getMessage().contains("permission")
                        && CallNotificationSmoke.waitForCount(manager, channel, 0).isEmpty()
                        ? "PASS: denied message notification permission is reported"
                        : "Message notification permission failure was not reported";
                }
            }
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            if (ConversationStoreSmoke.databaseFilesExist(context.getDatabasePath(DATABASE))
                    || keys.containsAlias(ALIAS)) return "Message test data already exists";
            setupStarted = true;
            manager.createNotificationChannel(new NotificationChannel(blockedChannel, "Test messages",
                NotificationManager.IMPORTANCE_NONE));
            try (RemusConnection alice = new RemusConnection(new Events());
                 RemusConnection bob = new RemusConnection(new Events());
                 ConversationStore store = new ConversationStore(context, DATABASE, ALIAS)) {
                String peer = ConversationStore.hex(alice.publicKey());
                Network network = factory == null ? null
                    : ((ConnectivityManager) context.getSystemService(Context.CONNECTIVITY_SERVICE)).getActiveNetwork();
                if (factory != null && network == null) return "No active test network";
                MailboxSynchronizer.Gateway aliceGateway = factory == null ? null
                    : MailboxTransport.gateway(network, alice, host, port, factory);
                TestGateway relay = new TestGateway(factory == null ? null
                    : MailboxTransport.gateway(network, bob, host, port, factory));
                if (aliceGateway != null) {
                    relay.setContacts(List.of(alice.publicKey()));
                    aliceGateway.setContacts(List.of(bob.publicKey()));
                }
                byte[] id = new byte[16];
                id[0] = 9;
                relay.add(alice, bob.publicKey(), OfflinePayload.message(id, System.currentTimeMillis(),
                    "private message text"), aliceGateway);
                Map<String, String> contacts = Map.of(peer, "Alice");
                TestState state = new TestState(contacts);
                BackgroundDeliveryListener listener = new BackgroundDeliveryListener(context, new Object(), state,
                    contacts, new CallNotifications(context), new MessageNotifications(context, blockedChannel));
                MailboxSynchronizer sync = new MailboxSynchronizer(bob, store, relay, listener,
                    System::currentTimeMillis);
                try {
                    sync.sync(contacts);
                    return "Blocked message notification was accepted";
                } catch (IOException expected) {
                    ConversationStore.Entry pending = store.nextNotification(peer);
                    if (pending == null || !relay.fetch(null).isEmpty() || relay.sentReceipts.size() != 1
                            || !CallNotificationSmoke.waitForCount(manager, blockedChannel, 0).isEmpty()) {
                        return "Blocked notification lost the saved message or appeared";
                    }
                    if (aliceGateway != null) {
                        List<MailboxTransport.Entry> receipts = aliceGateway.fetch(null);
                        if (receipts.size() != 1) return "Delivery receipt did not reach the TLS relay";
                        MailboxTransport.Entry receipt = receipts.get(0);
                        byte[] plaintext = alice.openOffline(receipt.sender, receipt.ciphertext);
                        try {
                            OfflinePayload payload = OfflinePayload.decode(plaintext, receipt.id);
                            if (payload.type != OfflinePayload.RECEIPT || !Arrays.equals(payload.reference, id)) {
                                return "TLS relay receipt did not match the delivered message";
                            }
                        } finally {
                            Arrays.fill(plaintext, (byte) 0);
                        }
                    }
                    messageId = pending.id;
                }
                listener = new BackgroundDeliveryListener(context, new Object(), state, contacts,
                    new CallNotifications(context), notifications);
                sync = new MailboxSynchronizer(bob, store, relay, listener, System::currentTimeMillis);
                state.contacts = Map.of();
                try {
                    sync.sync(contacts);
                    return "Removed contact produced a message notification";
                } catch (IOException expected) {
                    if (store.nextNotification(peer) == null
                            || !CallNotificationSmoke.waitForCount(manager, channel, 0).isEmpty()) {
                        return "Contact change lost or displayed a pending notification";
                    }
                }
                state.contacts = contacts;
                state.running = false;
                try {
                    sync.sync(contacts);
                    return "Stopped listener produced a message notification";
                } catch (IOException expected) {
                    if (store.nextNotification(peer) == null
                            || !CallNotificationSmoke.waitForCount(manager, channel, 0).isEmpty()) {
                        return "Stopped listener lost or displayed a pending notification";
                    }
                }
                state.running = true;
                relay.failContacts = true;
                try {
                    sync.sync(contacts);
                    return "Offline relay failure was not reported";
                } catch (IOException expected) {
                    if (store.nextNotification(peer) != null) return "Saved notification did not retry offline";
                }
                List<StatusBarNotification> shown = CallNotificationSmoke.waitForCount(manager, channel, 1);
                if (shown.size() != 1) return "Saved message did not produce a notification";
                Notification notification = shown.get(0).getNotification();
                if (notification.visibility != Notification.VISIBILITY_PRIVATE
                        || notification.publicVersion == null || notification.contentIntent == null
                        || (notification.flags & Notification.FLAG_ONLY_ALERT_ONCE) == 0
                        || notification.extras.toString().contains("private message text")
                        || notification.publicVersion.extras.toString().contains("Alice")
                        || shown.get(0).getTag().contains(peer)) {
                    return "Message notification exposed private details or was not actionable";
                }
                notifications.show(peer, messageId);
                if (CallNotificationSmoke.waitForCount(manager, channel, 1).size() != 1) {
                    return "Message notification retry produced a duplicate";
                }
                notifications.show(peer, messageId + 1);
                if (CallNotificationSmoke.waitForCount(manager, channel, 2).size() != 2) {
                    return "Different messages replaced each other's notifications";
                }
                shown = CallNotificationSmoke.waitForCount(manager, channel, 2);
                if (shown.get(0).getNotification().contentIntent.equals(
                        shown.get(1).getNotification().contentIntent)) {
                    return "Different messages shared a notification action";
                }
                notifications.cancel(messageId + 1);
                return "PASS: background message callback, contact changes, retries and privacy";
            }
        } catch (Exception error) {
            return "Message notification delivery test failed: " + error;
        } finally {
            if (messageId != 0) {
                try {
                    notifications.cancel(messageId);
                } catch (IOException error) {
                    throw new AssertionError("Could not clean up message notification", error);
                }
            }
            manager.deleteNotificationChannel(channel);
            manager.deleteNotificationChannel(blockedChannel);
            if (setupStarted) {
                context.deleteDatabase(DATABASE);
                try {
                    KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
                    keys.load(null);
                    keys.deleteEntry(ALIAS);
                } catch (Exception error) {
                    throw new AssertionError("Could not clean up message test key", error);
                }
            }
        }
    }

    private static final class TestState implements BackgroundDeliveryListener.State {
        Map<String, String> contacts;
        boolean running = true;

        TestState(Map<String, String> contacts) { this.contacts = contacts; }
        @Override public boolean running() { return running; }
        @Override public boolean notificationsAvailable() { return true; }
        @Override public Map<String, String> contacts() { return contacts; }
    }

    private static final class TestGateway implements MailboxSynchronizer.Gateway {
        final MailboxSynchronizer.Gateway delegate;
        final Map<String, MailboxTransport.Entry> entries = new LinkedHashMap<>();
        final List<byte[]> sentReceipts = new ArrayList<>();
        boolean failContacts;

        TestGateway(MailboxSynchronizer.Gateway delegate) { this.delegate = delegate; }

        void add(RemusConnection sender, byte[] recipient, OfflinePayload payload,
                MailboxSynchronizer.Gateway senderGateway) throws IOException {
            byte[] plaintext = payload.encode();
            try {
                byte[] ciphertext = sender.sealOffline(recipient, plaintext);
                if (senderGateway != null) senderGateway.put(recipient, payload.id, ciphertext);
                else entries.put(ConversationStore.hex(payload.id), new MailboxTransport.Entry(sender.publicKey(),
                    payload.id.clone(), System.currentTimeMillis(), ciphertext));
            } finally {
                Arrays.fill(plaintext, (byte) 0);
            }
        }
        @Override public void setContacts(List<byte[]> contacts) throws IOException {
            if (failContacts) throw new IOException("Simulated offline relay");
            if (delegate != null) delegate.setContacts(contacts);
        }
        @Override public void put(byte[] recipient, byte[] id, byte[] ciphertext) throws IOException {
            if (delegate != null) delegate.put(recipient, id, ciphertext);
            sentReceipts.add(ciphertext.clone());
        }
        @Override public List<MailboxTransport.Entry> fetch(MailboxTransport.Entry after) throws IOException {
            if (delegate != null) return delegate.fetch(after);
            if (after != null) throw new IOException("Unexpected extra mailbox page");
            return new ArrayList<>(entries.values());
        }
        @Override public void acknowledge(byte[] sender, byte[] id) throws IOException {
            if (delegate != null) delegate.acknowledge(sender, id);
            else entries.remove(ConversationStore.hex(id));
        }
    }

    private static final class Events implements RemusConnection.Listener {
        @Override public void onConnected() {}
        @Override public void onMessage(String text) {}
        @Override public void onError(String error) {}
        @Override public void onClosed() {}
    }

    private MessageNotificationDeliverySmoke() {}
}
