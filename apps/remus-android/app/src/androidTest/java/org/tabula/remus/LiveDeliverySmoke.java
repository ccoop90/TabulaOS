package org.tabula.remus;

import android.content.Context;
import android.os.SystemClock;

import java.io.File;
import java.net.ServerSocket;
import java.net.Socket;
import java.security.KeyStore;
import java.util.concurrent.atomic.AtomicReference;

final class LiveDeliverySmoke {
    private static final String FIRST_DB = "live-delivery-first.db";
    private static final String SECOND_DB = "live-delivery-second.db";
    private static final String FIRST_ALIAS = "org.tabula.remus.live-delivery-first";
    private static final String SECOND_ALIAS = "org.tabula.remus.live-delivery-second";

    static String run(Context context) {
        File firstDb = context.getDatabasePath(FIRST_DB);
        File secondDb = context.getDatabasePath(SECOND_DB);
        RemusConnection first = null;
        RemusConnection second = null;
        Thread firstThread = null;
        Thread secondThread = null;
        boolean started = false;
        try {
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            if (ConversationStoreSmoke.databaseFilesExist(firstDb)
                    || ConversationStoreSmoke.databaseFilesExist(secondDb)
                    || keys.containsAlias(FIRST_ALIAS) || keys.containsAlias(SECOND_ALIAS)
                    || new File(context.getFilesDir(), "settings.v1").exists()) {
                return "Existing data; refusing to run live delivery test";
            }
            started = true;
            AtomicReference<String> error = new AtomicReference<>();
            RemusConnection.Listener listener = new RemusConnection.Listener() {
                @Override public void onConnected() {}
                @Override public void onMessage(String text) { error.compareAndSet(null, "Unexpected message: " + text); }
                @Override public void onError(String message) { error.compareAndSet(null, message); }
                @Override public void onClosed() {}
            };
            first = new RemusConnection(listener);
            second = new RemusConnection(listener);
            byte[] firstKey = first.publicKey();
            byte[] secondKey = second.publicKey();
            String firstPeer = ConversationStore.hex(firstKey);
            String secondPeer = ConversationStore.hex(secondKey);
            String body = "x".repeat(4096);
            try (ConversationStore store = new ConversationStore(context, FIRST_DB, FIRST_ALIAS)) {
                MailboxSynchronizer.queueMessage(first, store, secondPeer, body, System.currentTimeMillis());
            }
            first.enableLiveDelivery(context, secondKey, () -> new ConversationStore(context, FIRST_DB, FIRST_ALIAS));
            second.enableLiveDelivery(context, firstKey, () -> new ConversationStore(context, SECOND_DB, SECOND_ALIAS));
            RemusConnection sender = first;
            RemusConnection receiver = second;
            try (ServerSocket server = new ServerSocket(0)) {
                Socket outgoing = new Socket("127.0.0.1", server.getLocalPort());
                Socket incoming = server.accept();
                firstThread = new Thread(() -> sender.run(outgoing, secondKey, true));
                secondThread = new Thread(() -> receiver.run(incoming, firstKey, false));
                firstThread.start();
                secondThread.start();
            }
            boolean readQueued = false;
            long deadline = SystemClock.uptimeMillis() + 45_000;
            while (SystemClock.uptimeMillis() < deadline) {
                try (ConversationStore sent = new ConversationStore(context, FIRST_DB, FIRST_ALIAS);
                        ConversationStore received = new ConversationStore(context, SECOND_DB, SECOND_ALIAS)) {
                    ConversationStore.Entry outgoing = sent.latest(secondPeer);
                    ConversationStore.Entry incoming = received.latest(firstPeer);
                    if (!readQueued && outgoing != null && outgoing.delivery == ConversationStore.Entry.DELIVERED
                            && incoming != null && body.equals(incoming.text)) {
                        if (received.load(firstPeer, Long.MAX_VALUE).entries.size() != 1) {
                            return "Queued message was duplicated";
                        }
                        ConversationStore.Page page = received.load(firstPeer, Long.MAX_VALUE);
                        received.queueReadReceipts(firstPeer, page.entries, receiver, System.currentTimeMillis());
                        received.queueReadReceipts(firstPeer, page.entries, receiver, System.currentTimeMillis());
                        long count = received.pendingOutbox().stream()
                            .filter(item -> item.type == OfflinePayload.READ).count();
                        if (count > 1) return "Opening a conversation queued duplicate read receipts";
                        readQueued = true;
                    } else if (readQueued && outgoing != null && outgoing.delivery == ConversationStore.Entry.READ
                            && received.pendingOutbox().stream().noneMatch(item -> item.type == OfflinePayload.READ)) {
                        if (!sender.socialDeliveryCompatible() || !receiver.socialDeliveryCompatible()) {
                            return "Social support was not advertised";
                        }
                        return "PASS: queued live delivery, delivery receipt, and read receipt";
                    }
                }
                if (error.get() != null) return "Live delivery connection failed: " + error.get();
                Thread.sleep(100);
            }
            return "Queued live delivery or receipt timed out: " + error.get();
        } catch (Exception error) {
            return "Live delivery test failed: " + error;
        } finally {
            if (first != null) first.close();
            if (second != null) second.close();
            try {
                if (firstThread != null) firstThread.join(5000);
                if (secondThread != null) secondThread.join(5000);
                if (started) {
                    context.deleteDatabase(FIRST_DB);
                    context.deleteDatabase(SECOND_DB);
                    KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
                    keys.load(null);
                    keys.deleteEntry(FIRST_ALIAS);
                    keys.deleteEntry(SECOND_ALIAS);
                }
            } catch (Exception error) {
                throw new AssertionError("Could not clean up live delivery test", error);
            }
        }
    }

    private LiveDeliverySmoke() {}
}
