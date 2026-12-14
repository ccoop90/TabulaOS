package org.tabula.remus;

import android.app.Instrumentation;
import android.content.Context;
import android.content.Intent;
import android.net.ConnectivityManager;
import android.net.Network;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;

import java.net.Socket;
import java.util.Arrays;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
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
        Handler main = new Handler(Looper.getMainLooper());
        byte[] mine = new byte[32];
        byte[] theirs = new byte[32];
        byte[] room = new byte[32];
        Arrays.fill(mine, (byte) (caller ? 1 : 2));
        Arrays.fill(theirs, (byte) (caller ? 2 : 1));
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
        try (RemusConnection connection = new RemusConnection(listener, mine);
             RemusConnection peerIdentity = new RemusConnection(listener, theirs)) {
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
            String id = "0123456789abcdef0123456789abcdef";
            instrumentation.runOnMainSync(() -> {
                try {
                    voice.set(new VoiceCall(context, network, connection.localAddress(), connection.remoteAddress(),
                        selectedTurn.get(), new VoiceCall.Listener() {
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
            return "PASS: encrypted messaging and TURN call connected across emulators";
        } catch (Exception error) {
            return "Cross-network smoke failed: " + error;
        } finally {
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

    private CrossNetworkSmoke() {}
}
