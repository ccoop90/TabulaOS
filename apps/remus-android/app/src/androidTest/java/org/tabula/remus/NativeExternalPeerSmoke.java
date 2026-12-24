package org.tabula.remus;

import android.content.Context;
import android.net.ConnectivityManager;
import android.net.Network;
import android.os.Bundle;
import android.os.SystemClock;

import org.json.JSONArray;
import org.json.JSONObject;

import java.net.Socket;
import java.security.KeyStore;
import java.util.Map;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;

final class NativeExternalPeerSmoke {
    static String run(Context context, Bundle arguments) {
        String database = "native-external-" + System.currentTimeMillis() + ".db";
        String alias = "org.tabula.remus." + database;
        CountDownLatch connected = new CountDownLatch(1);
        CountDownLatch nativeMessage = new CountDownLatch(1);
        AtomicReference<String> failure = new AtomicReference<>();
        AtomicReference<String> message = new AtomicReference<>();
        RemusConnection connection = null;
        Thread worker = null;
        byte[] privateKey = new byte[32];
        privateKey[0] = 9;
        try {
            byte[] peerKey = ConversationStore.peerBytes(arguments.getString("external_peer"));
            String peer = ConversationStore.hex(peerKey);
            JSONObject settings = new JSONObject().put("contacts", new JSONArray()
                .put(new JSONObject().put("key", peer).put("alias", "TabulaOS Remus")))
                .put(CallListeningService.DELIVERY_ENABLED, true);
            RemusConnection.Listener listener = new RemusConnection.Listener() {
                @Override public void onConnected() { connected.countDown(); }
                @Override public void onMessage(String text) {
                    message.set(text);
                    nativeMessage.countDown();
                }
                @Override public void onError(String error) {
                    failure.compareAndSet(null, error);
                }
                @Override public void onClosed() {}
            };
            connection = new RemusConnection(listener, privateKey);
            connection.enableLiveDelivery(context, peerKey,
                () -> new ConversationStore(context, database, alias), () -> settings);
            Network network = ((ConnectivityManager) context.getSystemService(
                Context.CONNECTIVITY_SERVICE)).getActiveNetwork();
            if (network == null) return "No active network";
            RemusConnection active = connection;
            worker = new Thread(() -> {
                try {
                    AutoRelayTransport.Connected paired = AutoRelayTransport.connect(
                        network, active, arguments.getString("relay_host"),
                        Integer.parseInt(arguments.getString("relay_port")), peerKey,
                        arguments.getString("auto_turn_address"),
                        Integer.parseInt(arguments.getString("auto_turn_port")));
                    boolean initiator = RelayTransport.initiatorFor(
                        ConversationStore.hex(active.publicKey()), peer);
                    active.run(paired.socket, peerKey, initiator);
                } catch (Exception error) {
                    failure.compareAndSet(null, error.toString());
                    connected.countDown();
                }
            });
            worker.start();
            if (!connected.await(45, TimeUnit.SECONDS) || failure.get() != null) {
                return "Native relay connection failed: " + failure.get();
            }
            connection.send("Hello from Moto");
            try (ConversationStore store = new ConversationStore(context, database, alias)) {
                SocialDelivery.queue(connection, store, Map.of(peer, "TabulaOS Remus"),
                    "Social from Moto", System.currentTimeMillis());
            }
            connection.requestLiveDelivery();
            if (!nativeMessage.await(45, TimeUnit.SECONDS)) {
                return "Native TabulaOS message was not received";
            }
            if (!"Hello from TabulaOS".equals(message.get())) {
                return "Unexpected native message: " + message.get();
            }
            long deadline = SystemClock.uptimeMillis() + 45_000;
            boolean incomingSocial = false;
            while (SystemClock.uptimeMillis() < deadline) {
                try (ConversationStore store = new ConversationStore(context, database, alias)) {
                    incomingSocial = store.socialPosts(System.currentTimeMillis()).stream()
                        .anyMatch(post -> peer.equals(post.author)
                            && "Social from TabulaOS".equals(post.text));
                    boolean motoSocialAcknowledged = store.pendingOutbox().isEmpty();
                    if (incomingSocial && motoSocialAcknowledged) {
                        return "PASS: TabulaOS native and Moto exchanged messages and social posts over relay";
                    }
                }
                connection.requestLiveDelivery();
                Thread.sleep(100);
            }
            return "Native social exchange timed out (received=" + incomingSocial
                + ", failure=" + failure.get() + ")";
        } catch (Exception error) {
            return "Native external peer test failed: " + error;
        } finally {
            if (connection != null) connection.close();
            if (worker != null) {
                try {
                    worker.join(5000);
                } catch (InterruptedException error) {
                    Thread.currentThread().interrupt();
                }
            }
            context.deleteDatabase(database);
            try {
                KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
                keys.load(null);
                keys.deleteEntry(alias);
            } catch (Exception ignored) {
                // Best-effort cleanup of an isolated test key.
            }
        }
    }

    private NativeExternalPeerSmoke() {}
}
