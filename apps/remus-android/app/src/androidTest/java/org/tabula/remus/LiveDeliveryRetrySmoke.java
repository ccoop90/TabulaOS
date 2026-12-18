package org.tabula.remus;

import android.content.Context;
import android.os.SystemClock;

import java.net.ServerSocket;
import java.net.Socket;
import java.security.KeyStore;
import java.security.SecureRandom;
import java.util.Arrays;
import java.util.concurrent.atomic.AtomicLong;

final class LiveDeliveryRetrySmoke {
    private static final String SENDER_DB = "live-retry-sender.db";
    private static final String RECEIVER_DB = "live-retry-receiver.db";
    private static final String SENDER_ALIAS = "org.tabula.remus.live-retry-sender";
    private static final String RECEIVER_ALIAS = "org.tabula.remus.live-retry-receiver";

    static String run(Context context) {
        byte[] senderKey = new byte[32];
        byte[] receiverKey = new byte[32];
        Pair pair = null;
        boolean started = false;
        try {
            if (MessageNotifications.notificationsAvailable(context)) {
                return "Test requires message notifications to be denied";
            }
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            if (ConversationStoreSmoke.databaseFilesExist(context.getDatabasePath(SENDER_DB))
                    || ConversationStoreSmoke.databaseFilesExist(context.getDatabasePath(RECEIVER_DB))
                    || keys.containsAlias(SENDER_ALIAS) || keys.containsAlias(RECEIVER_ALIAS)) {
                return "Existing retry test data; refusing to overwrite it";
            }
            started = true;
            SecureRandom random = new SecureRandom();
            random.nextBytes(senderKey);
            random.nextBytes(receiverKey);
            AtomicLong clock = new AtomicLong(System.currentTimeMillis());
            pair = new Pair(context, senderKey, receiverKey, clock);
            String sender = ConversationStore.hex(pair.sender.publicKey());
            String receiver = ConversationStore.hex(pair.receiver.publicKey());
            try (ConversationStore store = new ConversationStore(context, SENDER_DB, SENDER_ALIAS)) {
                MailboxSynchronizer.queueMessage(pair.sender, store, receiver, "retry once", System.currentTimeMillis());
            }
            pair.connect();
            long deadline = SystemClock.uptimeMillis() + 10_000;
            boolean received = false;
            while (SystemClock.uptimeMillis() < deadline) {
                try (ConversationStore store = new ConversationStore(context, RECEIVER_DB, RECEIVER_ALIAS)) {
                    if (store.latest(sender) != null) {
                        received = true;
                        break;
                    }
                }
                Thread.sleep(25);
            }
            if (!received) return "First delivery did not reach the recipient";
            try (ConversationStore store = new ConversationStore(context, SENDER_DB, SENDER_ALIAS)) {
                if (store.latest(receiver).delivery != ConversationStore.Entry.QUEUED) {
                    return "Receipt arrived before the interruption";
                }
            }
            pair.close();
            pair = new Pair(context, senderKey, receiverKey, clock);
            pair.connect();
            deadline = SystemClock.uptimeMillis() + 30_000;
            boolean confirmed = false;
            while (SystemClock.uptimeMillis() < deadline) {
                try (ConversationStore sent = new ConversationStore(context, SENDER_DB, SENDER_ALIAS);
                        ConversationStore receivedStore = new ConversationStore(context, RECEIVER_DB, RECEIVER_ALIAS)) {
                    ConversationStore.Entry entry = sent.latest(receiver);
                    if (entry != null && entry.delivery == ConversationStore.Entry.DELIVERED) {
                        if (receivedStore.load(sender, Long.MAX_VALUE).entries.size() != 1) {
                            return "Retry duplicated the received message";
                        }
                        confirmed = true;
                        break;
                    }
                }
                Thread.sleep(100);
            }
            if (!confirmed) return "Retry did not recover the lost receipt";
            pair.close();
            pair = new Pair(context, senderKey, receiverKey, clock);
            try (ConversationStore store = new ConversationStore(context, SENDER_DB, SENDER_ALIAS)) {
                MailboxSynchronizer.queueMessage(pair.sender, store, receiver, "half-hour retry", clock.get());
                ConversationStore.Outgoing outgoing = store.pendingOutbox().stream()
                    .filter(item -> item.type == OfflinePayload.MESSAGE).findFirst().orElseThrow();
                if (!store.claimMessageAttempt(outgoing, clock.get())) return "Could not record the first attempt";
            }
            pair.connect();
            deadline = SystemClock.uptimeMillis() + 10_000;
            while (!pair.sender.supportsLiveDelivery() && SystemClock.uptimeMillis() < deadline) Thread.sleep(25);
            if (!pair.sender.supportsLiveDelivery()) return "Retry peers did not reconnect";
            clock.addAndGet(1_799_999L);
            pair.sender.requestLiveDelivery();
            Thread.sleep(1000);
            try (ConversationStore store = new ConversationStore(context, RECEIVER_DB, RECEIVER_ALIAS)) {
                if (store.load(sender, Long.MAX_VALUE).entries.size() != 1) {
                    return "Message was retried before 30 minutes";
                }
            }
            clock.incrementAndGet();
            pair.sender.requestLiveDelivery();
            deadline = SystemClock.uptimeMillis() + 10_000;
            while (SystemClock.uptimeMillis() < deadline) {
                try (ConversationStore store = new ConversationStore(context, RECEIVER_DB, RECEIVER_ALIAS)) {
                    ConversationStore.Entry latest = store.latest(sender);
                    if (latest != null && latest.text.equals("half-hour retry")) {
                        if (store.load(sender, Long.MAX_VALUE).entries.size() != 2) {
                            return "Half-hour retry duplicated a message";
                        }
                        return "PASS: lost receipt recovery and exact 30-minute retry";
                    }
                }
                Thread.sleep(50);
            }
            return "Message was not retried at 30 minutes";
        } catch (Exception error) {
            return "Live retry test failed: " + error;
        } finally {
            if (pair != null) pair.close();
            Arrays.fill(senderKey, (byte) 0);
            Arrays.fill(receiverKey, (byte) 0);
            if (started) {
                context.deleteDatabase(SENDER_DB);
                context.deleteDatabase(RECEIVER_DB);
                try {
                    KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
                    keys.load(null);
                    keys.deleteEntry(SENDER_ALIAS);
                    keys.deleteEntry(RECEIVER_ALIAS);
                } catch (Exception error) {
                    throw new AssertionError("Could not clean up retry test keys", error);
                }
            }
        }
    }

    private static final class Pair implements AutoCloseable {
        final RemusConnection sender;
        final RemusConnection receiver;
        private Thread senderThread;
        private Thread receiverThread;

        Pair(Context context, byte[] senderKey, byte[] receiverKey, AtomicLong clock) {
            RemusConnection.Listener listener = new RemusConnection.Listener() {
                @Override public void onConnected() {}
                @Override public void onMessage(String text) {}
                @Override public void onError(String message) {}
                @Override public void onClosed() {}
            };
            sender = new RemusConnection(listener, senderKey);
            receiver = new RemusConnection(listener, receiverKey);
            sender.enableLiveDelivery(context, receiver.publicKey(),
                () -> new ConversationStore(context, SENDER_DB, SENDER_ALIAS), clock::get);
            receiver.enableLiveDelivery(context, sender.publicKey(),
                () -> new ConversationStore(context, RECEIVER_DB, RECEIVER_ALIAS), clock::get);
        }

        void connect() throws Exception {
            byte[] senderKey = sender.publicKey();
            byte[] receiverKey = receiver.publicKey();
            try (ServerSocket server = new ServerSocket(0)) {
                Socket outgoing = new Socket("127.0.0.1", server.getLocalPort());
                Socket incoming = server.accept();
                senderThread = new Thread(() -> sender.run(outgoing, receiverKey, true));
                receiverThread = new Thread(() -> receiver.run(incoming, senderKey, false));
                senderThread.start();
                receiverThread.start();
            }
        }

        @Override public void close() {
            sender.close();
            receiver.close();
            try {
                if (senderThread != null) senderThread.join(5000);
                if (receiverThread != null) receiverThread.join(5000);
            } catch (InterruptedException error) {
                Thread.currentThread().interrupt();
                throw new AssertionError("Interrupted while closing retry test", error);
            }
        }
    }

    private LiveDeliveryRetrySmoke() {}
}
