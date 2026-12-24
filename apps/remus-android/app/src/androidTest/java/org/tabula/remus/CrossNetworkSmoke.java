package org.tabula.remus;

import android.app.Instrumentation;
import android.content.Context;
import android.content.Intent;
import android.net.ConnectivityManager;
import android.net.Network;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.util.Log;

import org.json.JSONArray;
import org.json.JSONObject;

import java.net.Socket;
import java.security.KeyStore;
import java.util.Arrays;
import java.util.Map;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.atomic.AtomicReference;
import javax.net.ssl.SSLContext;

final class CrossNetworkSmoke {
    static String run(Instrumentation instrumentation, Bundle arguments, TurnSettings turn) {
        boolean caller = "caller".equals(arguments.getString("cross_role"));
        boolean automatic = "true".equals(arguments.getString("auto_relay"));
        Context context = instrumentation.getTargetContext();
        instrumentation.startActivitySync(new Intent(context, MainActivity.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
        Network network = ((ConnectivityManager) context.getSystemService(Context.CONNECTIVITY_SERVICE)).getActiveNetwork();
        if (network == null) return "No active network";
        CountDownLatch connected = new CountDownLatch(1);
        CountDownLatch ready = new CountDownLatch(1);
        CountDownLatch callConnected = new CountDownLatch(1);
        CountDownLatch peerConnected = new CountDownLatch(1);
        AtomicReference<String> failure = new AtomicReference<>();
        AtomicReference<VoiceCall> voice = new AtomicReference<>();
        AtomicReference<TurnSettings> selectedTurn = new AtomicReference<>(turn);
        boolean directCall = "true".equals(arguments.getString("direct_call"));
        Handler main = new Handler(Looper.getMainLooper());
        byte[] mine = new byte[32];
        byte[] theirs = new byte[32];
        byte[] room = new byte[32];
        int seed = Integer.parseInt(arguments.getString("cross_seed", "1"));
        Arrays.fill(mine, (byte) (caller ? seed : seed + 1));
        Arrays.fill(theirs, (byte) (caller ? seed + 1 : seed));
        Arrays.fill(room, (byte) 42);
        RemusConnection.Listener listener = new RemusConnection.Listener() {
            @Override public void onConnected() { connected.countDown(); }
            @Override public void onMessage(String message) {
                if (message.equals("ready")) ready.countDown();
                else if (message.equals("connected")) peerConnected.countDown();
                else failure.compareAndSet(null, "Unexpected message");
            }
            @Override public void onCallSignal(CallSignal signal) {
                main.post(() -> {
                    try {
                        if (signal.type.equals("offer")) voice.get().answer(signal.payload);
                        else if (signal.type.equals("answer")) voice.get().receiveAnswer(signal.payload);
                    } catch (Exception error) {
                        failure.compareAndSet(null, error.toString());
                        callConnected.countDown();
                    }
                });
            }
            @Override public void onError(String error) { failure.compareAndSet(null, error); }
            @Override public void onClosed() {}
        };
        String socialDatabase = null;
        String socialAlias = null;
        boolean social = "true".equals(arguments.getString("social_test"));
        AtomicReference<RemusConnection> testConnection = new AtomicReference<>();
        try (RemusConnection connection = new RemusConnection(listener, mine);
             RemusConnection peerIdentity = new RemusConnection(listener, theirs)) {
            testConnection.set(connection);
            if (social) {
                int testSeed = Integer.parseInt(arguments.getString("cross_seed", "1"));
                socialDatabase = "social-physical-" + testSeed + "-" + (caller ? "caller" : "receiver") + ".db";
                socialAlias = "org.tabula.remus." + socialDatabase;
                if (ConversationStoreSmoke.databaseFilesExist(context.getDatabasePath(socialDatabase))) {
                    return "Social physical-test database already exists; refusing to overwrite it";
                }
                String database = socialDatabase;
                String alias = socialAlias;
                String peer = hex(peerIdentity.publicKey());
                JSONObject settings = new JSONObject().put("contacts", new JSONArray()
                    .put(new JSONObject().put("key", peer).put("alias", "Physical peer")))
                    .put(CallListeningService.DELIVERY_ENABLED, true);
                connection.enableLiveDelivery(context, peerIdentity.publicKey(),
                    () -> new ConversationStore(context, database, alias), () -> settings);
            }
            String certificate = arguments.getString("relay_certificate");
            SSLContext tls = certificate == null ? SSLContext.getDefault() : RelaySmoke.testTls(certificate);
            byte[] peerKey = peerIdentity.publicKey();
            Thread worker = new Thread(() -> {
                try {
                    Socket socket;
                    boolean initiator = caller;
                    if (automatic) {
                        AutoRelayTransport.Connected result = AutoRelayTransport.connect(network, connection,
                            arguments.getString("relay_host"), Integer.parseInt(arguments.getString("relay_port")),
                            peerKey, arguments.getString("auto_turn_address"),
                            Integer.parseInt(arguments.getString("auto_turn_port")), tls.getSocketFactory());
                        selectedTurn.set(result.turn);
                        socket = result.socket;
                        initiator = RelayTransport.initiatorFor(hex(connection.publicKey()), hex(peerKey));
                    } else {
                        socket = RelayTransport.connect(network, connection, arguments.getString("relay_host"),
                            Integer.parseInt(arguments.getString("relay_port")), room, caller, tls.getSocketFactory());
                    }
                    connection.run(socket, peerKey, initiator);
                } catch (Exception error) {
                    failure.compareAndSet(null, error.toString());
                    connected.countDown();
                }
            });
            worker.start();
            if (!connected.await(30, TimeUnit.SECONDS) || failure.get() != null) return "Connection failed: " + failure.get();
            if (social) {
                String peer = hex(peerIdentity.publicKey());
                connection.send("ready");
                if (!ready.await(20, TimeUnit.SECONDS)) return "Peer was not ready for social delivery";
                connection.requestLiveDelivery();
                Thread.sleep(2000);
                try (ConversationStore store = new ConversationStore(context, socialDatabase, socialAlias)) {
                    if (caller) {
                        SocialDelivery.queue(connection, store, Map.of(peer, "Physical peer"),
                            "physical social " + seed, System.currentTimeMillis());
                    }
                }
                connection.requestLiveDelivery();
                long socialDeadline = SystemClock.uptimeMillis() + 30_000;
                while (SystemClock.uptimeMillis() < socialDeadline) {
                    try (ConversationStore store = new ConversationStore(context,
                            socialDatabase, socialAlias)) {
                        if (caller) {
                            if (store.pendingOutbox().isEmpty()) {
                                return "PASS: encrypted public-relay social delivery and acknowledgement between devices";
                            }
                        } else if (store.socialPosts(System.currentTimeMillis()).size() == 1) {
                            Thread.sleep(2000);
                            return "PASS: encrypted public-relay social received from a physical device";
                        }
                    }
                    connection.requestLiveDelivery();
                    Thread.sleep(100);
                }
                String deliveryState;
                try (ConversationStore store = new ConversationStore(context, socialDatabase, socialAlias)) {
                    deliveryState = "posts=" + store.socialPosts(System.currentTimeMillis()).size()
                        + ", outbox=" + store.pendingOutbox().size()
                        + ", " + deliveryState(connection);
                }
                return "Physical social delivery timed out: " + failure.get() + " (" + deliveryState + ")";
            }
            String id = "0123456789abcdef0123456789abcdef";
            instrumentation.runOnMainSync(() -> {
                try {
                    String localAddress = directCall ? arguments.getString("call_local_address")
                        : connection.localAddress();
                    String remoteAddress = directCall ? arguments.getString("call_remote_address")
                        : connection.remoteAddress();
                    voice.set(new VoiceCall(context, network, localAddress, remoteAddress,
                        directCall ? null : selectedTurn.get(), new VoiceCall.Listener() {
                            @Override public void onDescription(String type, String sdp) {
                                new Thread(() -> {
                                    try {
                                        connection.sendCallSignal(new CallSignal(id, type, sdp));
                                    } catch (Exception error) {
                                        failure.compareAndSet(null, error.toString());
                                        callConnected.countDown();
                                    }
                                }).start();
                            }
                            @Override public void onConnected() { callConnected.countDown(); }
                            @Override public void onFailure(String error) {
                                failure.compareAndSet(null, error);
                                callConnected.countDown();
                            }
                        }));
                } catch (Exception error) {
                    failure.compareAndSet(null, error.toString());
                }
            });
            if (failure.get() != null) return "Call setup failed: " + failure.get();
            connection.send("ready");
            if (!ready.await(20, TimeUnit.SECONDS)) return "Peer was not ready";
            if (caller) instrumentation.runOnMainSync(() -> voice.get().makeOffer());
            if (!callConnected.await(45, TimeUnit.SECONDS) || failure.get() != null) return "Call failed: " + failure.get();
            connection.send("connected");
            if (!peerConnected.await(20, TimeUnit.SECONDS)) return "Peer call did not connect: " + failure.get();
            return directCall
                ? "PASS: encrypted messaging and direct Wi-Fi call connected between devices"
                : "PASS: encrypted messaging and TURN call connected between devices";
        } catch (Exception error) {
            return "Cross-network smoke failed: " + error;
        } finally {
            if (socialDatabase != null) {
                RemusConnection connection = testConnection.get();
                if (connection != null) awaitDeliveryWorker(connection);
                context.deleteDatabase(socialDatabase);
                try {
                    KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
                    keys.load(null);
                    keys.deleteEntry(socialAlias);
                } catch (Exception ignored) {
                    Log.e("TabulaRemus", "Could not remove physical social test key", ignored);
                }
            }
            instrumentation.runOnMainSync(() -> {
                VoiceCall active = voice.get();
                if (active != null) {
                    try {
                        active.close();
                    } catch (Exception error) {
                        failure.compareAndSet(null, error.toString());
                    }

                }
            });
        }
    }

    private static String hex(byte[] value) {
        StringBuilder text = new StringBuilder();
        for (byte b : value) text.append(String.format(java.util.Locale.ROOT, "%02x", b & 0xff));
        return text.toString();
    }

    private static void awaitDeliveryWorker(RemusConnection connection) {
        try {
            java.lang.reflect.Field deliveryField = RemusConnection.class.getDeclaredField("liveDelivery");
            deliveryField.setAccessible(true);
            Object delivery = deliveryField.get(connection);
            if (delivery == null) return;
            java.lang.reflect.Field workerField = LiveDelivery.class.getDeclaredField("worker");
            workerField.setAccessible(true);
            ScheduledExecutorService worker = (ScheduledExecutorService) workerField.get(delivery);
            if (!worker.awaitTermination(5, TimeUnit.SECONDS)) {
                throw new AssertionError("Physical social delivery worker did not stop");
            }
        } catch (ReflectiveOperationException error) {
            throw new AssertionError("Could not wait for physical social cleanup", error);
        } catch (InterruptedException error) {
            Thread.currentThread().interrupt();
            throw new AssertionError(error);
        }
    }

    private static String deliveryState(RemusConnection connection)
            throws ReflectiveOperationException {
        java.lang.reflect.Field deliveryField = RemusConnection.class.getDeclaredField("liveDelivery");
        deliveryField.setAccessible(true);
        Object delivery = deliveryField.get(connection);
        if (delivery == null) return "delivery=none";
        java.lang.reflect.Field compatible = LiveDelivery.class.getDeclaredField("compatible");
        java.lang.reflect.Field social = LiveDelivery.class.getDeclaredField("socialCompatible");
        java.lang.reflect.Field sent = LiveDelivery.class.getDeclaredField("sentAt");
        compatible.setAccessible(true);
        social.setAccessible(true);
        sent.setAccessible(true);
        Map<?, ?> sentAt = (Map<?, ?>) sent.get(delivery);
        return "compatible=" + compatible.getBoolean(delivery)
            + ", social=" + social.getBoolean(delivery) + ", sent=" + sentAt.size();
    }

    private CrossNetworkSmoke() {}
}
