package org.tabula.remus;

import android.app.Activity;
import android.app.AlertDialog;
import android.app.Instrumentation;
import android.app.NotificationManager;
import android.content.Context;
import android.content.Intent;
import android.net.ConnectivityManager;
import android.net.Network;
import android.service.notification.StatusBarNotification;
import android.widget.Button;
import android.view.KeyEvent;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.File;
import java.io.IOException;
import java.security.KeyStore;
import java.util.Arrays;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;
import javax.net.ssl.SSLSocketFactory;

final class TransientCallServiceSmoke {
    static String runRecovery(Instrumentation instrumentation, String host, int port, String certificate) {
        Context context = instrumentation.getTargetContext();
        NotificationManager notifications = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
        ConnectivityManager connectivity = (ConnectivityManager) context.getSystemService(Context.CONNECTIVITY_SERVICE);
        Activity activity = null;
        boolean started = false;
        try {
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            if (new File(context.getFilesDir(), "identity.v1").exists()
                    || new File(context.getFilesDir(), "settings.v1").exists()
                    || ConversationStoreSmoke.databaseFilesExist(context.getDatabasePath("conversations.v1.db"))
                    || keys.containsAlias("org.tabula.remus.identity.v1")
                    || keys.containsAlias("org.tabula.remus.settings.v1")
                    || keys.containsAlias("org.tabula.remus.conversations.v1")
                    || notifications.getNotificationChannel("remus-incoming-calls") != null) {
                return "Existing app data; refusing to overwrite it";
            }
            if (connectivity.getActiveNetwork() != null) return "Test requires an initially offline emulator";
            started = true;
            SSLSocketFactory factory = RelaySmoke.testTls(certificate).getSocketFactory();
            CallListeningService.callTransportFactory =
                (network, identity, ignoredHost, ignoredPort) ->
                    new TransientCallTransport(network, identity, host, port, factory);
            try (RemusConnection caller = new RemusConnection(new CallListeningService.IdentityListener())) {
                String peer = ConversationStore.hex(caller.publicKey());
                new AppStore(context).save(new JSONObject()
                    .put(CallListeningService.DELIVERY_ENABLED, false)
                    .put(CallListeningService.CALLS_WITHOUT_MESSAGES, true)
                    .put("contacts", new JSONArray().put(
                        new JSONObject().put("key", peer).put("alias", "Alice"))));
                activity = instrumentation.startActivitySync(new Intent(context, MainActivity.class)
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
                byte[] privateKey = new IdentityStore(context).loadExisting();
                byte[] recipient;
                try (RemusConnection identity = new RemusConnection(new CallListeningService.IdentityListener(),
                        privateKey)) {
                    recipient = identity.publicKey();
                } finally {
                    Arrays.fill(privateKey, (byte) 0);
                }
                instrumentation.sendKeyDownUpSync(KeyEvent.KEYCODE_HOME);
                if (!CallListeningServiceSmoke.waitForStatus(notifications,
                        context.getString(R.string.call_listener_error))) {
                    return "Offline listener did not report the failed connection";
                }
                android.util.Log.i("RemusCallRecoveryTest", "Ready for network restoration");
                long deadline = android.os.SystemClock.elapsedRealtime() + 15_000;
                Network network;
                while ((network = connectivity.getActiveNetwork()) == null
                        && android.os.SystemClock.elapsedRealtime() < deadline) Thread.sleep(50);
                if (network == null) return "Test network was not restored";
                try (TransientCallTransport sender = new TransientCallTransport(network, caller, host, port, factory)) {
                    byte[] id = new byte[16];
                    id[0] = 23;
                    if (!sendUntilListening(sender, caller, recipient, OfflinePayload.call(id, System.currentTimeMillis()))) {
                        return "Listener did not reconnect promptly after network restoration";
                    }
                    if (CallNotificationSmoke.waitForCount(notifications, "remus-incoming-calls", 1).size() != 1) {
                        return "Recovered listener did not show the call";
                    }
                    if (!CallListeningServiceSmoke.waitForStatus(notifications,
                            context.getString(R.string.call_listener_active))) {
                        return "Recovered listener did not report its active status";
                    }
                }
                return "PASS: call-only listener reconnects promptly after network restoration";
            }
        } catch (Exception error) {
            return "Call listener recovery test failed: " + error;
        } finally {
            context.stopService(new Intent(context, CallListeningService.class));
            if (activity != null) {
                Activity finished = activity;
                instrumentation.runOnMainSync(finished::finish);
                instrumentation.waitForIdleSync();
            }
            if (started) {
                notifications.deleteNotificationChannel("remus-incoming-calls");
                notifications.deleteNotificationChannel("remus-call-listening");
                cleanup(context);
            }
            CallListeningService.callTransportFactory = TransientCallTransport::new;
        }
    }

    static String runNavigation(Instrumentation instrumentation, String host, int port, String certificate) {
        return runNavigation(instrumentation, host, port, certificate, false);
    }

    static String runNavigation(Instrumentation instrumentation, String host, int port, String certificate,
            boolean answerCall) {
        Context context = instrumentation.getTargetContext();
        NotificationManager notifications = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
        Activity activity = null;
        Thread relayThread = null;
        AtomicReference<TestRemoteCall> remoteVoice = new AtomicReference<>();
        AtomicReference<TurnSettings> remoteTurn = new AtomicReference<>();
        AtomicReference<ActiveCallService> service = new AtomicReference<>();
        boolean started = false;
        try {
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            if (new File(context.getFilesDir(), "identity.v1").exists()
                    || new File(context.getFilesDir(), "settings.v1").exists()
                    || ConversationStoreSmoke.databaseFilesExist(context.getDatabasePath("conversations.v1.db"))
                    || keys.containsAlias("org.tabula.remus.identity.v1")
                    || keys.containsAlias("org.tabula.remus.settings.v1")
                    || keys.containsAlias("org.tabula.remus.conversations.v1")
                    || notifications.getNotificationChannel("remus-incoming-calls") != null) {
                return "Existing app data; refusing to overwrite it";
            }
            started = true;
            Network network = ((ConnectivityManager) context.getSystemService(Context.CONNECTIVITY_SERVICE))
                .getActiveNetwork();
            if (network == null) return "Test requires an active network";
            SSLSocketFactory factory = RelaySmoke.testTls(certificate).getSocketFactory();
            CallListeningService.callTransportFactory =
                (selected, identity, ignoredHost, ignoredPort) ->
                    new TransientCallTransport(selected, identity, host, port, factory);
            MainActivity.automaticConnector =
                (selected, identity, ignoredHost, ignoredPort, peer, turnAddress, turnPort) ->
                    AutoRelayTransport.connect(selected, identity, host, port, peer,
                        answerCall ? host : turnAddress, answerCall ? 41437 : turnPort, factory);
            ActiveCallService.turnRefresher =
                (selected, identity, ignoredHost, ignoredPort, turnAddress, turnPort) ->
                    AutoRelayTransport.refreshTurn(selected, identity, host, port, host, 41437, factory);
            CountDownLatch connected = new CountDownLatch(1);
            AtomicReference<String> failure = new AtomicReference<>();
            java.util.concurrent.BlockingQueue<CallSignal> signals = new java.util.concurrent.LinkedBlockingQueue<>();
            RemusConnection.Listener events = new RemusConnection.Listener() {
                @Override public void onConnected() { connected.countDown(); }
                @Override public void onMessage(String text) {}
                @Override public void onError(String error) { failure.compareAndSet(null, error); }
                @Override public void onClosed() {}
                @Override public void onCallSignal(CallSignal signal) { signals.add(signal); }
            };
            try (RemusConnection caller = new RemusConnection(events);
                    TransientCallTransport sender = new TransientCallTransport(network, caller, host, port, factory)) {
                String peer = ConversationStore.hex(caller.publicKey());
                new AppStore(context).save(new JSONObject()
                    .put(CallListeningService.DELIVERY_ENABLED, false)
                    .put(CallListeningService.CALLS_WITHOUT_MESSAGES, true)
                    .put("contacts", new JSONArray().put(
                        new JSONObject().put("key", peer).put("alias", "Alice"))));
                activity = instrumentation.startActivitySync(new Intent(context, MainActivity.class)
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
                Activity screen = activity;
                byte[] privateKey = new IdentityStore(context).loadExisting();
                byte[] recipient;
                try (RemusConnection identity = new RemusConnection(new CallListeningService.IdentityListener(),
                        privateKey)) {
                    recipient = identity.publicKey();
                } finally {
                    Arrays.fill(privateKey, (byte) 0);
                }
                instrumentation.sendKeyDownUpSync(KeyEvent.KEYCODE_HOME);
                byte[] id = new byte[16];
                id[0] = 18;
                if (!sendUntilListening(sender, caller, recipient, OfflinePayload.call(id, System.currentTimeMillis()))) {
                    return "Background listener did not register";
                }
                List<StatusBarNotification> posted =
                    CallNotificationSmoke.waitForCount(notifications, "remus-incoming-calls", 1);
                if (posted.size() != 1) return "Incoming notification was not shown";
                relayThread = new Thread(() -> {
                    try {
                        AutoRelayTransport.Connected link = AutoRelayTransport.connect(network, caller, host, port,
                            recipient, answerCall ? host : context.getString(R.string.default_turn_address),
                            answerCall ? 41437 : 3479, factory);
                        remoteTurn.set(link.turn);
                        caller.run(link.socket, recipient,
                            RelayTransport.initiatorFor(peer, ConversationStore.hex(recipient)));
                    } catch (Exception error) {
                        failure.compareAndSet(null, error.toString());
                        connected.countDown();
                    }
                });
                relayThread.start();
                posted.get(0).getNotification().contentIntent.send();
                if (!connected.await(20, TimeUnit.SECONDS) || failure.get() != null) {
                    return "Notification did not connect the peers: " + failure.get();
                }
                String callId = ConversationStore.hex(id);
                String turnAddress = context.getString(R.string.default_turn_address);
                String sdp = "v=0\r\no=- 1 1 IN IP4 0.0.0.0\r\n"
                    + "m=audio 9 UDP/TLS/RTP/SAVPF 111\r\nc=IN IP4 0.0.0.0\r\n"
                    + "a=fingerprint:sha-256 " + "00:".repeat(31) + "00\r\n"
                    + "a=ice-ufrag:test\r\na=ice-pwd:password123456\r\na=rtcp-mux\r\n"
                    + "a=candidate:1 1 UDP 1 " + turnAddress + " 3479 typ relay\r\n";
                CountDownLatch mediaConnected = new CountDownLatch(1);
                if (answerCall) {
                    java.util.concurrent.CompletableFuture<String> description = new java.util.concurrent.CompletableFuture<>();
                    instrumentation.runOnMainSync(() -> {
                        try {
                            org.webrtc.PeerConnectionFactory.initialize(
                                org.webrtc.PeerConnectionFactory.InitializationOptions.builder(context)
                                    .createInitializationOptions());
                            TestRemoteCall voice = new TestRemoteCall(context, host, remoteTurn.get(), false,
                                new TestRemoteCall.Listener() {
                                    @Override public void onDescription(String type, String offer) { description.complete(offer); }
                                    @Override public void onConnected() { mediaConnected.countDown(); }
                                    @Override public void onFailure(String error) {
                                        failure.set(error);
                                        mediaConnected.countDown();
                                        description.completeExceptionally(new IOException(error));
                                    }
                                });
                            remoteVoice.set(voice);
                            voice.makeOffer();
                        } catch (IOException error) { description.completeExceptionally(error); }
                    });
                    sdp = description.get(20, TimeUnit.SECONDS);
                }
                java.lang.reflect.Field dialogField = MainActivity.class.getDeclaredField("incomingCallDialog");
                dialogField.setAccessible(true);
                byte[] wrongId = id.clone();
                wrongId[1] = 1;
                caller.sendCallSignal(new CallSignal(ConversationStore.hex(wrongId), "offer", sdp));
                if (waitForDialog(instrumentation, screen, dialogField, true, 1000)) {
                    return "Notification accepted a different live call";
                }
                signals.clear();
                caller.sendCallSignal(new CallSignal(callId, "offer", sdp));
                if (!waitForDialog(instrumentation, screen, dialogField, true, 15_000)) {
                    return "Notification did not open the matching live offer";
                }
                if (answerCall) {
                    instrumentation.runOnMainSync(() -> {
                        try {
                            AlertDialog dialog = (AlertDialog) dialogField.get(screen);
                            dialog.getButton(AlertDialog.BUTTON_POSITIVE).performClick();
                        } catch (IllegalAccessException error) { throw new AssertionError(error); }
                    });
                    CallSignal answer = signals.poll(20, TimeUnit.SECONDS);
                    if (answer == null || !answer.type.equals("answer") || !answer.id.equals(callId)) {
                        return "Notification answer did not send the matching live answer";
                    }
                    instrumentation.runOnMainSync(() -> {
                        try { remoteVoice.get().receiveAnswer(answer.payload); }
                        catch (IOException error) { throw new AssertionError(error); }
                    });
                    if (!mediaConnected.await(20, TimeUnit.SECONDS) || failure.get() != null) {
                        return "Incoming notification call media did not connect: " + failure.get();
                    }
                    java.lang.reflect.Field bound = MainActivity.class.getDeclaredField("activeCallService");
                    bound.setAccessible(true);
                    instrumentation.runOnMainSync(() -> {
                        try { service.set((ActiveCallService) bound.get(screen)); }
                        catch (IllegalAccessException error) { throw new AssertionError(error); }
                    });
                    instrumentation.sendKeyDownUpSync(KeyEvent.KEYCODE_HOME);
                    instrumentation.runOnMainSync(screen::finish);
                    instrumentation.waitForIdleSync();
                    activity = null;
                    if (service.get() == null || !service.get().hasCall()) {
                        return "Answered notification call ended with the activity";
                    }
                }
                caller.sendCallSignal(new CallSignal(callId, "hangup", ""));
                if (!waitForDialog(instrumentation, screen, dialogField, false, 10_000)) {
                    return "Live hangup did not dismiss the call";
                }
                if (answerCall) {
                    long deadline = android.os.SystemClock.elapsedRealtime() + 5000;
                    while (service.get().hasCall() && android.os.SystemClock.elapsedRealtime() < deadline) Thread.sleep(50);
                    if (service.get().hasCall()) return "Remote hangup did not end the background incoming call";
                }
                return answerCall ? "PASS: background notification opens, answers over TURN, and survives activity destruction"
                    : "PASS: background notification opens and cancels the matching live call";
            }
        } catch (Exception error) {
            return "Transient call navigation test failed: " + error;
        } finally {
            if (service.get() != null) instrumentation.runOnMainSync(() -> service.get().hangup());
            context.stopService(new Intent(context, ActiveCallService.class));
            context.stopService(new Intent(context, CallListeningService.class));
            instrumentation.runOnMainSync(() -> {
                if (remoteVoice.get() != null) remoteVoice.get().close();
            });
            if (activity != null) {
                Activity finished = activity;
                instrumentation.runOnMainSync(finished::finish);
                instrumentation.waitForIdleSync();
            }
            if (relayThread != null) {
                try {
                    relayThread.join(5000);
                } catch (InterruptedException error) {
                    Thread.currentThread().interrupt();
                    throw new AssertionError("Interrupted while closing the relay test", error);
                }
            }
            if (started) {
                notifications.deleteNotificationChannel("remus-incoming-calls");
                cleanup(context);
            }
            CallListeningService.callTransportFactory = TransientCallTransport::new;
            MainActivity.automaticConnector = AutoRelayTransport::connect;
            ActiveCallService.turnRefresher = AutoRelayTransport::refreshTurn;
        }
    }

    private static boolean waitForDialog(Instrumentation instrumentation, Activity activity,
            java.lang.reflect.Field field, boolean expected, long timeout) throws InterruptedException {
        long deadline = android.os.SystemClock.uptimeMillis() + timeout;
        do {
            boolean[] shown = {false};
            instrumentation.runOnMainSync(() -> {
                try {
                    AlertDialog dialog = (AlertDialog) field.get(activity);
                    shown[0] = dialog != null && dialog.isShowing();
                } catch (IllegalAccessException error) {
                    throw new AssertionError(error);
                }
            });
            if (shown[0] == expected) return true;
            Thread.sleep(50);
        } while (android.os.SystemClock.uptimeMillis() < deadline);
        return false;
    }

    static String runCaller(Instrumentation instrumentation, String host, int port, String certificate) {
        return runCaller(instrumentation, host, port, certificate, 0);
    }

    static String runCaller(Instrumentation instrumentation, String host, int port, String certificate, int mode) {
        boolean media = mode == 1 || mode == 4;
        Context context = instrumentation.getTargetContext();
        Activity activity = null;
        ExecutorService worker = Executors.newSingleThreadExecutor();
        NotificationManager notifications = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
        java.net.ServerSocket localServer = null;
        Thread peerThread = null;
        AtomicReference<TestRemoteCall> remoteVoice = new AtomicReference<>();
        CountDownLatch releaseConnection = new CountDownLatch(1);
        AtomicReference<ActiveCallService> service = new AtomicReference<>();
        AtomicReference<TurnSettings> remoteTurn = new AtomicReference<>();
        boolean started = false;
        try {
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            if (new File(context.getFilesDir(), "identity.v1").exists()
                    || new File(context.getFilesDir(), "settings.v1").exists()
                    || ConversationStoreSmoke.databaseFilesExist(context.getDatabasePath("conversations.v1.db"))
                    || keys.containsAlias("org.tabula.remus.identity.v1")
                    || keys.containsAlias("org.tabula.remus.settings.v1")
                    || keys.containsAlias("org.tabula.remus.conversations.v1")) {
                return "Existing app data; refusing to overwrite it";
            }
            started = true;
            try {
                new IdentityStore(context).loadExisting();
                return "A missing identity was unexpectedly created";
            } catch (IOException expected) {
                if (new File(context.getFilesDir(), "identity.v1").exists()
                        || keys.containsAlias("org.tabula.remus.identity.v1")) {
                    return "Loading a missing identity created data";
                }
            }
            Network network = ((ConnectivityManager) context.getSystemService(Context.CONNECTIVITY_SERVICE))
                .getActiveNetwork();
            if (network == null) return "Test requires an active network";
            SSLSocketFactory factory = RelaySmoke.testTls(certificate).getSocketFactory();
            CallListeningService.callTransportFactory =
                (selected, identity, ignoredHost, ignoredPort) ->
                    new TransientCallTransport(selected, identity, host, port, factory);
            java.util.concurrent.BlockingQueue<CallSignal> signals = new java.util.concurrent.LinkedBlockingQueue<>();
            RemusConnection.Listener remoteEvents = new RemusConnection.Listener() {
                @Override public void onConnected() {}
                @Override public void onMessage(String text) {}
                @Override public void onError(String error) { android.util.Log.w("RemusCallerTest", error); }
                @Override public void onClosed() {}
                @Override public void onCallSignal(CallSignal signal) { signals.add(signal); }
            };
            if (mode == 1) {
                localServer = new java.net.ServerSocket(0);
                int localPort = localServer.getLocalPort();
                String address = null;
                for (android.net.LinkAddress link : ((ConnectivityManager)
                        context.getSystemService(Context.CONNECTIVITY_SERVICE)).getLinkProperties(network).getLinkAddresses()) {
                    if (link.getAddress() instanceof java.net.Inet4Address) address = link.getAddress().getHostAddress();
                }
                if (address == null) return "Test requires an IPv4 Wi-Fi address";
                String target = address;
                ActiveCallService.outgoingConnector =
                    (selected, identity, ignoredHost, ignoredPort, peer, turnAddress, turnPort) -> {
                        try {
                            if (!releaseConnection.await(25, TimeUnit.SECONDS)) throw new IOException("Test connection gate timed out");
                        } catch (InterruptedException error) {
                            Thread.currentThread().interrupt();
                            throw new IOException("Test connection interrupted", error);
                        }
                        java.net.Socket socket = selected.getSocketFactory().createSocket();
                        identity.setSocket(socket);
                        socket.connect(new java.net.InetSocketAddress(target, localPort), 5000);
                        return new AutoRelayTransport.Connected(socket, null);
                    };
            } else if (mode == 4) {
                ActiveCallService.outgoingConnector =
                    (selected, identity, ignoredHost, ignoredPort, peer, turnAddress, turnPort) -> {
                        try {
                            if (!releaseConnection.await(25, TimeUnit.SECONDS)) throw new IOException("Test connection gate timed out");
                        } catch (InterruptedException error) {
                            Thread.currentThread().interrupt();
                            throw new IOException("Test connection interrupted", error);
                        }
                        return AutoRelayTransport.connect(selected, identity, host, port, peer, host, 41437, factory);
                    };
            } else {
                ActiveCallService.outgoingConnector =
                    (selected, identity, ignoredHost, ignoredPort, peer, turnAddress, turnPort) ->
                        AutoRelayTransport.connect(selected, identity, host, port, peer, turnAddress, turnPort, factory);
            }
            try (RemusConnection remote = new RemusConnection(remoteEvents);
                    TransientCallTransport listener = new TransientCallTransport(network, remote, host, port, factory)) {
                String peer = ConversationStore.hex(remote.publicKey());
                new AppStore(context).save(new JSONObject().put("contacts", new JSONArray().put(
                    new JSONObject().put("key", peer).put("alias", "Bob"))));
                activity = instrumentation.startActivitySync(new Intent(context, MainActivity.class)
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
                Activity screen = activity;
                byte[] privateKey = new IdentityStore(context).loadOrCreate();
                byte[] sender;
                try (RemusConnection identity = new RemusConnection(new CallListeningService.IdentityListener(),
                        privateKey)) {
                    sender = identity.publicKey();
                } finally {
                    Arrays.fill(privateKey, (byte) 0);
                }
                Future<MailboxTransport.Entry> waiting = worker.submit(() -> listener.listen(List.of(sender)));
                java.lang.reflect.Field serviceField = MainActivity.class.getDeclaredField("activeCallService");
                java.lang.reflect.Method call = MainActivity.class.getDeclaredMethod(
                    "selectContact", String.class, String.class, boolean.class);
                serviceField.setAccessible(true);
                call.setAccessible(true);
                long startedAt = android.os.SystemClock.elapsedRealtime();
                instrumentation.runOnMainSync(() -> {
                    try {
                        call.invoke(screen, "Bob", peer, true);
                    } catch (ReflectiveOperationException error) {
                        throw new AssertionError(error);
                    }
                });
                if (mode == 3) {
                    java.lang.reflect.Field statusField = MainActivity.class.getDeclaredField("callStatus");
                    statusField.setAccessible(true);
                    long deadline = android.os.SystemClock.elapsedRealtime() + 5000;
                    boolean[] denied = {false};
                    while (!denied[0] && android.os.SystemClock.elapsedRealtime() < deadline) {
                        instrumentation.runOnMainSync(() -> {
                            try {
                                denied[0] = context.getString(R.string.microphone_permission_denied)
                                    .contentEquals(((android.widget.TextView) statusField.get(screen)).getText());
                                ActiveCallService bound = (ActiveCallService) serviceField.get(screen);
                                if (bound != null && bound.hasCall()) throw new AssertionError("Call started without permission");
                            } catch (IllegalAccessException error) { throw new AssertionError(error); }
                        });
                        if (!denied[0]) Thread.sleep(50);
                    }
                    return denied[0] ? "PASS: denied microphone prevents outgoing call setup and invitations"
                        : "Pending call did not report microphone denial";
                }
                MailboxTransport.Entry invitation = waiting.get(20, TimeUnit.SECONDS);
                if (invitation == null) return "Caller did not send a transient invitation";
                byte[] data = remote.openOffline(sender, invitation.ciphertext);
                OfflinePayload sent;
                try {
                    sent = OfflinePayload.decode(data, invitation.id);
                } finally {
                    Arrays.fill(data, (byte) 0);
                }
                if (sent.type != OfflinePayload.CALL) return "Caller sent the wrong alert type";
                instrumentation.runOnMainSync(() -> {
                    try {
                        service.set((ActiveCallService) serviceField.get(screen));
                    } catch (IllegalAccessException error) {
                        throw new AssertionError(error);
                    }
                });
                if (service.get() == null || !service.get().waitingForContact()) return "Service did not own pending call";
                instrumentation.sendKeyDownUpSync(KeyEvent.KEYCODE_HOME);
                instrumentation.runOnMainSync(screen::finish);
                instrumentation.waitForIdleSync();
                activity = null;
                waiting = worker.submit(() -> listener.listen(List.of(sender)));
                MailboxTransport.Entry retry = waiting.get(15, TimeUnit.SECONDS);
                if (retry == null || !Arrays.equals(retry.id, sent.id) || !service.get().hasCall()) {
                    return "Pending call did not survive backgrounding and activity destruction";
                }
                Activity restored = instrumentation.startActivitySync(new Intent(context, MainActivity.class)
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
                activity = restored;
                java.lang.reflect.Field idField = MainActivity.class.getDeclaredField("callId");
                idField.setAccessible(true);
                long restoreDeadline = android.os.SystemClock.elapsedRealtime() + 5000;
                boolean[] matches = {false};
                while (!matches[0] && android.os.SystemClock.elapsedRealtime() < restoreDeadline) {
                    instrumentation.runOnMainSync(() -> {
                        try {
                            matches[0] = serviceField.get(restored) == service.get()
                                && ConversationStore.hex(sent.id).equals(idField.get(restored));
                        } catch (IllegalAccessException error) { throw new AssertionError(error); }
                    });
                    if (!matches[0]) Thread.sleep(50);
                }
                if (!matches[0]) return "Recreated screen did not restore the pending service call";
                instrumentation.sendKeyDownUpSync(KeyEvent.KEYCODE_HOME);
                instrumentation.runOnMainSync(restored::finish);
                instrumentation.waitForIdleSync();
                activity = null;
                if (media) {
                    java.net.ServerSocket server = localServer;
                    String contact = peer;
                    peerThread = new Thread(() -> {
                        try {
                            java.net.Socket socket;
                            if (mode == 4) {
                                AutoRelayTransport.Connected link = AutoRelayTransport.connect(
                                    network, remote, host, port, sender, host, 41437, factory);
                                socket = link.socket;
                                remoteTurn.set(link.turn);
                            } else socket = server.accept();
                            remote.run(socket, sender,
                                RelayTransport.initiatorFor(contact, ConversationStore.hex(sender)));
                        } catch (IOException error) {
                            throw new AssertionError(error);
                        }
                    });
                    peerThread.start();
                    releaseConnection.countDown();
                    CallSignal offer = signals.poll(20, TimeUnit.SECONDS);
                    if (offer == null || !offer.type.equals("offer") || !offer.id.equals(ConversationStore.hex(sent.id))) {
                        return "Background setup did not send the matching live offer";
                    }
                    CountDownLatch mediaConnected = new CountDownLatch(1);
                    AtomicReference<String> mediaError = new AtomicReference<>();
                    String address = service.get().connection().localAddress();
                    instrumentation.runOnMainSync(() -> {
                        try {
                            TestRemoteCall voice = new TestRemoteCall(context, address, remoteTurn.get(), false,
                                new TestRemoteCall.Listener() {
                                @Override public void onDescription(String type, String sdp) {
                                    new Thread(() -> {
                                        try {
                                            remote.sendCallSignal(new CallSignal(offer.id, type, sdp));
                                        } catch (IOException error) {
                                            mediaError.set(error.toString());
                                            mediaConnected.countDown();
                                        }
                                    }).start();
                                }
                                @Override public void onConnected() { mediaConnected.countDown(); }
                                @Override public void onFailure(String error) {
                                    mediaError.set(error);
                                    mediaConnected.countDown();
                                }
                            });
                            remoteVoice.set(voice);
                            voice.answer(offer.payload);
                        } catch (IOException error) {
                            mediaError.set(error.toString());
                            mediaConnected.countDown();
                        }
                    });
                    if (!mediaConnected.await(20, TimeUnit.SECONDS) || mediaError.get() != null) {
                        return "Background call media did not connect: " + mediaError.get();
                    }
                    long deadline = android.os.SystemClock.elapsedRealtime() + 5000;
                    while (!service.get().isConnected() && android.os.SystemClock.elapsedRealtime() < deadline) Thread.sleep(50);
                    if (!service.get().isConnected()) return "Service did not confirm background media connection";
                }
                if (mode == 2) {
                    long deadline = android.os.SystemClock.elapsedRealtime() + 50_000;
                    while (service.get().hasCall() && android.os.SystemClock.elapsedRealtime() < deadline) Thread.sleep(100);
                    if (service.get().hasCall() || !context.getString(R.string.call_timeout).equals(service.get().endedReason())) {
                        return "Unanswered background call did not time out";
                    }
                    long elapsed = android.os.SystemClock.elapsedRealtime() - startedAt;
                    if (elapsed < 44_000 || elapsed > 51_000) return "Background setup timeout was outside 45-second bound: " + elapsed;
                    return "PASS: pending background call expires after its setup timeout";
                }
                if (!media) waiting = worker.submit(() -> listener.listen(List.of(sender)));
                StatusBarNotification activeNotification = null;
                for (StatusBarNotification notification : notifications.getActiveNotifications()) {
                    if (notification.getId() == 4 && notification.isOngoing()) activeNotification = notification;
                }
                if (activeNotification == null || activeNotification.getNotification().actions == null) {
                    return "Background call notification has no hangup action";
                }
                activeNotification.getNotification().actions[0].actionIntent.send();
                if (media) {
                    CallSignal hangup = signals.poll(10, TimeUnit.SECONDS);
                    if (hangup == null || !hangup.type.equals("hangup")
                            || !hangup.id.equals(ConversationStore.hex(sent.id))) {
                        return "Notification did not hang up the matching live background call";
                    }
                    return mode == 4
                        ? "PASS: TLS relay setup and TURN-only background media survive activity destruction; notification hangs up"
                        : "PASS: outgoing setup and answered media survive activity destruction; notification hangs up";
                }
                MailboxTransport.Entry cancelled = waiting.get(20, TimeUnit.SECONDS);
                if (cancelled == null) return "Caller did not send cancellation";
                data = remote.openOffline(sender, cancelled.ciphertext);
                try {
                    OfflinePayload payload = OfflinePayload.decode(data, cancelled.id);
                    if (payload.type != OfflinePayload.CALL_CANCEL || !Arrays.equals(payload.reference, sent.id)) {
                        return "Cancellation did not match the call";
                    }
                } finally {
                    Arrays.fill(data, (byte) 0);
                }
                return "PASS: pending caller survives activity destruction, retries and cancels from notification";
            }
        } catch (Exception error) {
            return "Transient caller test failed: " + error;
        } finally {
            worker.shutdownNow();
            releaseConnection.countDown();
            if (service.get() != null) instrumentation.runOnMainSync(() -> service.get().hangup());
            context.stopService(new Intent(context, ActiveCallService.class));
            context.stopService(new Intent(context, CallListeningService.class));
            instrumentation.runOnMainSync(() -> {
                if (remoteVoice.get() != null) remoteVoice.get().close();
            });
            if (localServer != null) {
                try { localServer.close(); } catch (IOException error) { throw new AssertionError(error); }
            }
            if (peerThread != null) {
                try { peerThread.join(5000); } catch (InterruptedException error) {
                    Thread.currentThread().interrupt();
                    throw new AssertionError(error);
                }
            }
            if (activity != null) {
                Activity finished = activity;
                instrumentation.runOnMainSync(finished::finish);
                instrumentation.waitForIdleSync();
            }
            if (started) {
                cleanup(context);
                try {
                    Thread.sleep(4000);
                    KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
                    keys.load(null);
                    if (new File(context.getFilesDir(), "identity.v1").exists()
                            || keys.containsAlias("org.tabula.remus.identity.v1")) {
                        throw new AssertionError("Call retry recreated a removed identity");
                    }
                } catch (InterruptedException error) {
                    Thread.currentThread().interrupt();
                    throw new AssertionError("Interrupted while checking call retry cleanup", error);
                } catch (java.security.GeneralSecurityException | IOException error) {
                    throw new AssertionError("Could not check call retry cleanup", error);
                }
            }
            CallListeningService.callTransportFactory = TransientCallTransport::new;
            ActiveCallService.outgoingConnector = AutoRelayTransport::connect;
        }
    }

    static String run(Instrumentation instrumentation, String host, int port, String certificate) {
        Context context = instrumentation.getTargetContext();
        NotificationManager notifications = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
        Activity activity = null;
        boolean started = false;
        try {
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            if (new File(context.getFilesDir(), "identity.v1").exists()
                    || new File(context.getFilesDir(), "settings.v1").exists()
                    || ConversationStoreSmoke.databaseFilesExist(context.getDatabasePath("conversations.v1.db"))
                    || keys.containsAlias("org.tabula.remus.identity.v1")
                    || keys.containsAlias("org.tabula.remus.settings.v1")
                    || keys.containsAlias("org.tabula.remus.conversations.v1")
                    || notifications.getNotificationChannel("remus-incoming-calls") != null) {
                return "Existing app data; refusing to overwrite it";
            }
            started = true;
            Network network = ((ConnectivityManager) context.getSystemService(Context.CONNECTIVITY_SERVICE))
                .getActiveNetwork();
            if (network == null) return "Test requires an active network";
            SSLSocketFactory factory = RelaySmoke.testTls(certificate).getSocketFactory();
            CallListeningService.callTransportFactory =
                (selected, identity, ignoredHost, ignoredPort) ->
                    new TransientCallTransport(selected, identity, host, port, factory);
            try (RemusConnection caller = new RemusConnection(new CallListeningService.IdentityListener());
                    TransientCallTransport sender = new TransientCallTransport(network, caller, host, port, factory)) {
                String peer = ConversationStore.hex(caller.publicKey());
                new AppStore(context).save(new JSONObject().put("contacts", new JSONArray().put(
                    new JSONObject().put("key", peer).put("alias", "Alice"))));
                activity = instrumentation.startActivitySync(new Intent(context, MainActivity.class)
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
                byte[] privateKey = new IdentityStore(context).loadOrCreate();
                byte[] recipient;
                try (RemusConnection identity = new RemusConnection(new CallListeningService.IdentityListener(),
                        privateKey)) {
                    recipient = identity.publicKey();
                } finally {
                    Arrays.fill(privateKey, (byte) 0);
                }
                instrumentation.sendKeyDownUpSync(KeyEvent.KEYCODE_HOME);
                byte[] id = new byte[16];
                id[0] = 15;
                OfflinePayload call = OfflinePayload.call(id, System.currentTimeMillis());
                if (!sendUntilListening(sender, caller, recipient, call)) return "Background listener did not register";
                if (CallNotificationSmoke.waitForCount(notifications, "remus-incoming-calls", 1).size() != 1) {
                    return "Background service did not show the incoming call";
                }
                byte[] cancelId = id.clone();
                cancelId[0]++;
                if (!sendUntilListening(sender, caller, recipient,
                        OfflinePayload.cancelCall(cancelId, System.currentTimeMillis(), id))) {
                    return "Background listener did not receive cancellation";
                }
                if (!CallNotificationSmoke.waitForCount(notifications, "remus-incoming-calls", 0).isEmpty()) {
                    return "Background service did not dismiss the cancelled call";
                }
                return "PASS: background listener receives and cancels transient calls";
            }
        } catch (Exception error) {
            return "Transient call service test failed: " + error;
        } finally {
            context.stopService(new Intent(context, CallListeningService.class));
            if (activity != null) {
                Activity finished = activity;
                instrumentation.runOnMainSync(finished::finish);
                instrumentation.waitForIdleSync();
            }
            if (started) {
                notifications.deleteNotificationChannel("remus-incoming-calls");
                cleanup(context);
            }
            CallListeningService.callTransportFactory = TransientCallTransport::new;
        }
    }

    static void cleanup(Context context) {
        context.deleteFile("identity.v1");
        context.deleteFile("settings.v1");
        context.deleteDatabase("conversations.v1.db");
        try {
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            keys.deleteEntry("org.tabula.remus.identity.v1");
            keys.deleteEntry("org.tabula.remus.settings.v1");
            keys.deleteEntry("org.tabula.remus.conversations.v1");
        } catch (Exception error) {
            throw new AssertionError("Could not clean transient service test keys", error);
        }
    }

    private static boolean sendUntilListening(TransientCallTransport transport, RemusConnection caller,
            byte[] recipient, OfflinePayload payload) throws Exception {
        byte[] plaintext = payload.encode();
        byte[] ciphertext;
        try {
            ciphertext = caller.sealOffline(recipient, plaintext);
        } finally {
            Arrays.fill(plaintext, (byte) 0);
        }
        long deadline = android.os.SystemClock.uptimeMillis() + 20_000;
        while (android.os.SystemClock.uptimeMillis() < deadline) {
            if (transport.send(recipient, payload.id, ciphertext)) return true;
            Thread.sleep(100);
        }
        return false;
    }

    private TransientCallServiceSmoke() {}
}
