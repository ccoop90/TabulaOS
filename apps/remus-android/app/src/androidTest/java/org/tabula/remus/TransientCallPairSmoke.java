package org.tabula.remus;

import android.app.NotificationManager;
import android.content.Context;
import android.net.ConnectivityManager;
import android.net.Network;
import android.os.SystemClock;

import java.io.IOException;
import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.security.KeyStore;
import java.util.Arrays;
import java.util.List;
import java.util.Map;
import java.util.UUID;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.concurrent.TimeUnit;
import javax.net.ssl.SSLSocketFactory;
import javax.net.ssl.SSLSocket;

final class TransientCallPairSmoke {
    private static final String DB = "transient-pair-smoke.db";
    private static final String ALIAS = "org.tabula.remus.transient-pair-smoke";

    static String run(Context context, String host, int port, String certificate, boolean caller) {
        NotificationManager notifications = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
        String channel = "remus-transient-pair-" + UUID.randomUUID();
        boolean started = false;
        try {
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            if (ConversationStoreSmoke.databaseFilesExist(context.getDatabasePath(DB))
                    || keys.containsAlias(ALIAS)) return "Existing transient pair test data";
            Network network = ((ConnectivityManager) context.getSystemService(Context.CONNECTIVITY_SERVICE))
                .getActiveNetwork();
            if (network == null) return "Test requires an active network";
            SSLSocketFactory factory = RelaySmoke.testTls(certificate).getSocketFactory();
            byte[] mine = new byte[32];
            byte[] theirs = new byte[32];
            Arrays.fill(mine, (byte) (caller ? 17 : 34));
            Arrays.fill(theirs, (byte) (caller ? 34 : 17));
            started = true;
            try (RemusConnection identity = new RemusConnection(new CallListeningService.IdentityListener(), mine);
                    RemusConnection other = new RemusConnection(new CallListeningService.IdentityListener(), theirs);
                    TransientCallTransport transport = new TransientCallTransport(network, identity, host, port, factory)) {
                byte[] peer = other.publicKey();
                byte[] id = new byte[16];
                id[0] = 9;
                if (caller) {
                    Thread.sleep(5000);
                    OfflinePayload invitation = OfflinePayload.call(id, System.currentTimeMillis());
                    if (!sendUntilListening(transport, identity, peer, invitation)
                            || !sendUntilListening(transport, identity, peer, invitation)) {
                        return "Could not route invitation and duplicate";
                    }
                    byte[] cancelId = id.clone();
                    cancelId[0]++;
                    OfflinePayload cancel = OfflinePayload.cancelCall(cancelId, System.currentTimeMillis(), id);
                    if (!sendUntilListening(transport, identity, peer, cancel)
                            || !sendUntilListening(transport, identity, peer, invitation)) {
                        return "Could not route cancellation and late invitation";
                    }
                    return "PASS: sent encrypted invitation, duplicate, cancellation and late invitation";
                }
                String peerHex = ConversationStore.hex(peer);
                Map<String, String> contacts = Map.of(peerHex, "Test caller");
                BackgroundDeliveryListener.State state = new BackgroundDeliveryListener.State() {
                    @Override public boolean running() { return true; }
                    @Override public boolean notificationsAvailable() { return true; }
                    @Override public Map<String, String> contacts() { return contacts; }
                };
                try (ConversationStore store = new ConversationStore(context, DB, ALIAS)) {
                    BackgroundDeliveryListener listener = new BackgroundDeliveryListener(context, new Object(), state,
                        contacts, new CallNotifications(context, channel), new MessageNotifications(context));
                    MailboxSynchronizer sync = new MailboxSynchronizer(identity, store, null, listener,
                        System::currentTimeMillis);
                    apply(replaceListener(network, identity, other, host, port, factory, transport, peer),
                        identity, store, sync, contacts);
                    if (CallNotificationSmoke.waitForCount(notifications, channel, 1).size() != 1
                            || store.activeCall(peerHex, id, System.currentTimeMillis()) == null) {
                        return "Incoming notification was not shown";
                    }
                    apply(transport.listen(List.of(peer)), identity, store, sync, contacts);
                    if (CallNotificationSmoke.waitForCount(notifications, channel, 1).size() != 1) {
                        return "Duplicate invitation changed the notification";
                    }
                    apply(transport.listen(List.of(peer)), identity, store, sync, contacts);
                    if (!CallNotificationSmoke.waitForCount(notifications, channel, 0).isEmpty()
                            || store.activeCall(peerHex, id, System.currentTimeMillis()) != null) {
                        return "Cancellation did not dismiss the call";
                    }
                    apply(transport.listen(List.of(peer)), identity, store, sync, contacts);
                    if (!CallNotificationSmoke.waitForCount(notifications, channel, 0).isEmpty()) {
                        return "Late invitation reopened a cancelled call";
                    }
                    return "PASS: listener replacement, incoming notification, duplicate suppression and cancellation";
                }
            } finally {
                Arrays.fill(mine, (byte) 0);
                Arrays.fill(theirs, (byte) 0);
            }
        } catch (Exception error) {
            return "Transient pair test failed: " + error;
        } finally {
            notifications.deleteNotificationChannel(channel);
            if (started) {
                context.deleteDatabase(DB);
                try {
                    KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
                    keys.load(null);
                    keys.deleteEntry(ALIAS);
                } catch (Exception error) {
                    throw new AssertionError("Could not clean transient pair test key", error);
                }
            }
        }
    }

    private static MailboxTransport.Entry replaceListener(Network network, RemusConnection identity,
            RemusConnection attacker, String host, int port, SSLSocketFactory factory,
            TransientCallTransport replacement, byte[] peer) throws Exception {
        ExecutorService worker = Executors.newFixedThreadPool(2);
        try (TransientCallTransport previous = new TransientCallTransport(network, identity, host, port, factory)) {
            CountDownLatch firstReady = new CountDownLatch(1);
            CountDownLatch secondReady = new CountDownLatch(1);
            Future<MailboxTransport.Entry> first = worker.submit(() -> previous.listen(List.of(peer), firstReady::countDown));
            if (!firstReady.await(10, TimeUnit.SECONDS)) throw new IOException("First listener did not register");
            try (SSLSocket forged = AutoRelayTransport.open(network, attacker, host, port, false, factory)) {
                DataOutputStream output = new DataOutputStream(forged.getOutputStream());
                byte[] noTarget = new byte[32];
                output.write("TCAL1".getBytes(java.nio.charset.StandardCharsets.US_ASCII));
                output.write(identity.publicKey());
                output.write(noTarget);
                output.flush();
                DataInputStream input = new DataInputStream(forged.getInputStream());
                byte[] ephemeral = new byte[32];
                byte[] nonce = new byte[32];
                input.readFully(ephemeral);
                input.readFully(nonce);
                output.write(attacker.relayAuthProof(ephemeral, nonce, noTarget));
                output.flush();
                if (input.read() != -1) throw new IOException("Forged identity was accepted");
            }
            if (first.isDone()) throw new IOException("Forged identity displaced the listener");
            Future<MailboxTransport.Entry> second =
                worker.submit(() -> replacement.listen(List.of(peer), secondReady::countDown));
            if (!secondReady.await(10, TimeUnit.SECONDS)) throw new IOException("Replacement listener did not register");
            if (first.get(5, TimeUnit.SECONDS) != null) throw new IOException("Replaced listener received an alert");
            return second.get(20, TimeUnit.SECONDS);
        } finally {
            worker.shutdownNow();
        }
    }

    private static boolean sendUntilListening(TransientCallTransport transport, RemusConnection identity,
            byte[] peer, OfflinePayload payload) throws Exception {
        byte[] plaintext = payload.encode();
        byte[] ciphertext;
        try {
            ciphertext = identity.sealOffline(peer, plaintext);
        } finally {
            Arrays.fill(plaintext, (byte) 0);
        }
        long deadline = SystemClock.uptimeMillis() + 20_000;
        while (SystemClock.uptimeMillis() < deadline) {
            if (transport.send(peer, payload.id, ciphertext)) return true;
            Thread.sleep(100);
        }
        return false;
    }

    private static void apply(MailboxTransport.Entry entry, RemusConnection identity, ConversationStore store,
            MailboxSynchronizer sync, Map<String, String> contacts) throws Exception {
        if (entry == null) throw new IOException("Missing call alert");
        byte[] plaintext = identity.openOffline(entry.sender, entry.ciphertext);
        try {
            MailboxSynchronizer.acceptCallPayload(store, ConversationStore.hex(entry.sender), entry,
                OfflinePayload.decode(plaintext, entry.id), System.currentTimeMillis());
            IOException failure = sync.dispatchCallAlerts(contacts, true);
            if (failure != null) throw failure;
        } finally {
            Arrays.fill(plaintext, (byte) 0);
        }
    }

    private TransientCallPairSmoke() {}
}
