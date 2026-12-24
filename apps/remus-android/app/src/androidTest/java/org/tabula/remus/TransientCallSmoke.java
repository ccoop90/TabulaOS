package org.tabula.remus;

import android.app.NotificationManager;
import android.content.Context;
import android.net.ConnectivityManager;
import android.net.Network;
import android.os.SystemClock;

import java.io.IOException;
import java.security.KeyStore;
import java.util.Arrays;
import java.util.List;
import java.util.Map;
import java.util.UUID;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.concurrent.TimeUnit;
import javax.net.ssl.SSLSocketFactory;

final class TransientCallSmoke {
    private static final String DATABASE = "transient-call-smoke.db";
    private static final String ALIAS = "org.tabula.remus.transient-call-smoke";

    static String run(Context context, String host, int port, String certificate) {
        ExecutorService worker = Executors.newSingleThreadExecutor();
        NotificationManager notifications = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
        String channel = "remus-transient-call-test-" + UUID.randomUUID();
        boolean started = false;
        try {
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            if (ConversationStoreSmoke.databaseFilesExist(context.getDatabasePath(DATABASE))
                    || keys.containsAlias(ALIAS)) return "Existing transient call test data";
            started = true;
            Network network = ((ConnectivityManager) context.getSystemService(Context.CONNECTIVITY_SERVICE))
                .getActiveNetwork();
            if (network == null) return "Test requires an active network";
            SSLSocketFactory factory = RelaySmoke.testTls(certificate).getSocketFactory();
            try (RemusConnection alice = new RemusConnection(new CallListeningService.IdentityListener());
                    RemusConnection bob = new RemusConnection(new CallListeningService.IdentityListener());
                    ConversationStore store = new ConversationStore(context, DATABASE, ALIAS);
                    TransientCallTransport sender = new TransientCallTransport(network, alice, host, port, factory);
                    TransientCallTransport receiver = new TransientCallTransport(network, bob, host, port, factory)) {
                byte[] aliceKey = alice.publicKey();
                byte[] bobKey = bob.publicKey();
                String peer = ConversationStore.hex(aliceKey);
                Map<String, String> contacts = Map.of(peer, "Alice");
                BackgroundDeliveryListener.State state = new BackgroundDeliveryListener.State() {
                    @Override public boolean running() { return true; }
                    @Override public boolean notificationsAvailable() { return true; }
                    @Override public Map<String, String> contacts() { return contacts; }
                };
                BackgroundDeliveryListener listener = new BackgroundDeliveryListener(context, new Object(), state,
                    contacts, new CallNotifications(context, channel), new MessageNotifications(context));
                MailboxSynchronizer sync = new MailboxSynchronizer(bob, store, null, listener,
                    System::currentTimeMillis);
                byte[] id = new byte[16];
                id[0] = 9;
                OfflinePayload call = OfflinePayload.call(id, System.currentTimeMillis());
                byte[] ciphertext = seal(alice, bobKey, call);
                if (sender.send(bobKey, id, ciphertext)) return "Offline listener accepted an alert";
                Future<MailboxTransport.Entry> listening = worker.submit(() -> receiver.listen(List.of(aliceKey)));
                if (!sendUntilListening(sender, bobKey, id, ciphertext)) return "Call listener did not register";
                MailboxTransport.Entry entry = listening.get(10, TimeUnit.SECONDS);
                apply(entry, bob, store, sync, contacts);
                if (CallNotificationSmoke.waitForCount(notifications, channel, 1).size() != 1
                        || store.activeCall(peer, id, System.currentTimeMillis()) == null) {
                    return "Transient invitation did not produce an incoming call";
                }
                listening = worker.submit(() -> receiver.listen(List.of(aliceKey)));
                if (!sendUntilListening(sender, bobKey, id, ciphertext)) return "Retry was not routed";
                apply(listening.get(10, TimeUnit.SECONDS), bob, store, sync, contacts);
                if (CallNotificationSmoke.waitForCount(notifications, channel, 1).size() != 1) {
                    return "Duplicate alert changed the incoming notification";
                }
                byte[] cancelId = id.clone();
                cancelId[0]++;
                OfflinePayload cancel = OfflinePayload.cancelCall(cancelId, System.currentTimeMillis(), id);
                listening = worker.submit(() -> receiver.listen(List.of(aliceKey)));
                if (!sendUntilListening(sender, bobKey, cancelId, seal(alice, bobKey, cancel))) {
                    return "Cancellation was not routed";
                }
                apply(listening.get(10, TimeUnit.SECONDS), bob, store, sync, contacts);
                if (!CallNotificationSmoke.waitForCount(notifications, channel, 0).isEmpty()
                        || store.activeCall(peer, id, System.currentTimeMillis()) != null) {
                    return "Transient cancellation did not dismiss the call";
                }
                listening = worker.submit(() -> receiver.listen(List.of(aliceKey)));
                if (!sendUntilListening(sender, bobKey, id, ciphertext)) return "Late alert was not routed";
                apply(listening.get(10, TimeUnit.SECONDS), bob, store, sync, contacts);
                if (!CallNotificationSmoke.waitForCount(notifications, channel, 0).isEmpty()) {
                    return "Late invitation reopened a cancelled call";
                }
                return "PASS: transient encrypted call, duplicate and cancellation";
            }
        } catch (Exception error) {
            return "Transient call test failed: " + error;
        } finally {
            worker.shutdownNow();
            notifications.deleteNotificationChannel(channel);
            if (started) {
                context.deleteDatabase(DATABASE);
                try {
                    KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
                    keys.load(null);
                    keys.deleteEntry(ALIAS);
                } catch (Exception error) {
                    throw new AssertionError("Could not clean transient call test key", error);
                }
            }
        }
    }

    private static byte[] seal(RemusConnection sender, byte[] recipient, OfflinePayload payload) throws IOException {
        byte[] plaintext = payload.encode();
        try {
            return sender.sealOffline(recipient, plaintext);
        } finally {
            Arrays.fill(plaintext, (byte) 0);
        }
    }

    private static boolean sendUntilListening(TransientCallTransport sender, byte[] peer, byte[] id, byte[] data)
            throws Exception {
        long deadline = SystemClock.uptimeMillis() + 10_000;
        while (SystemClock.uptimeMillis() < deadline) {
            if (sender.send(peer, id, data)) return true;
            Thread.sleep(100);
        }
        return false;
    }

    private static void apply(MailboxTransport.Entry entry, RemusConnection receiver, ConversationStore store,
            MailboxSynchronizer sync, Map<String, String> contacts) throws Exception {
        if (entry == null) throw new IOException("Missing call alert");
        byte[] plaintext = receiver.openOffline(entry.sender, entry.ciphertext);
        try {
            MailboxSynchronizer.acceptCallPayload(store, ConversationStore.hex(entry.sender), entry,
                OfflinePayload.decode(plaintext, entry.id), System.currentTimeMillis());
            IOException failure = sync.dispatchCallAlerts(contacts, true);
            if (failure != null) throw failure;
        } finally {
            Arrays.fill(plaintext, (byte) 0);
        }
    }

    private TransientCallSmoke() {}
}
