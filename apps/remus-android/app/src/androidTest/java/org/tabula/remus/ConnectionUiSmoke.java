package org.tabula.remus;

import android.app.Activity;
import android.app.Instrumentation;
import android.app.NotificationManager;
import android.app.NotificationChannel;
import android.content.Context;
import android.content.Intent;
import android.net.ConnectivityManager;
import android.net.LinkAddress;
import android.net.LinkProperties;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.widget.EditText;
import android.widget.TextView;
import android.widget.Button;

import java.io.File;
import java.io.IOException;
import java.net.Inet4Address;
import java.net.InetSocketAddress;
import java.net.ServerSocket;
import java.net.Socket;
import java.security.KeyStore;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;

final class ConnectionUiSmoke {
    private static final String DELIVERY_DB = "connection-live-delivery.db";
    private static final String DELIVERY_ALIAS = "org.tabula.remus.connection-live-delivery";
    static String run(Instrumentation instrumentation) {
        return run(instrumentation, 0);
    }

    static String run(Instrumentation instrumentation, int mode) {
        Context context = instrumentation.getTargetContext();
        Activity activity = null;
        RemusConnection peer = null;
        Thread peerThread = null;
        AtomicReference<TestRemoteCall> remoteVoice = new AtomicReference<>();
        boolean setupStarted = false;
        boolean testChannelCreated = false;
        try {
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            if (new File(context.getFilesDir(), "identity.v1").exists()
                    || new File(context.getFilesDir(), "identity.v1.bak").exists()
                    || new File(context.getFilesDir(), "identity.v1.new").exists()
                    || new File(context.getFilesDir(), "settings.v1").exists()
                    || new File(context.getFilesDir(), "settings.v1.bak").exists()
                    || new File(context.getFilesDir(), "settings.v1.new").exists()
                    || ConversationStoreSmoke.databaseFilesExist(context.getDatabasePath("conversations.v1.db"))
                    || keys.containsAlias("org.tabula.remus.identity.v1")
                    || keys.containsAlias("org.tabula.remus.settings.v1")
                    || keys.containsAlias("org.tabula.remus.conversations.v1")
                    || ((mode == 13 || mode == 14) && (ConversationStoreSmoke.databaseFilesExist(
                            context.getDatabasePath("call-history.v1.db"))
                        || keys.containsAlias("org.tabula.remus.call-history.v1")))
                    || (mode == 10 && (ConversationStoreSmoke.databaseFilesExist(context.getDatabasePath(DELIVERY_DB))
                        || keys.containsAlias(DELIVERY_ALIAS)))) {
                return "Existing app data; refusing to overwrite it";
            }
            ConnectivityManager manager = (ConnectivityManager) context.getSystemService(Context.CONNECTIVITY_SERVICE);
            Inet4Address address = null;
            for (Network network : manager.getAllNetworks()) {
                NetworkCapabilities caps = manager.getNetworkCapabilities(network);
                LinkProperties properties = manager.getLinkProperties(network);
                if (caps == null || properties == null || !caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)) {
                    continue;
                }
                for (LinkAddress link : properties.getLinkAddresses()) {
                    if (link.getAddress() instanceof Inet4Address && !link.getAddress().isLoopbackAddress()
                            && !link.getAddress().isLinkLocalAddress() && link.getPrefixLength() > 0) {
                        address = (Inet4Address) link.getAddress();
                        break;
                    }
                }
                if (address != null) break;
            }
            if (address == null) return "No Wi-Fi address for connection test";
            int port;
            try (ServerSocket available = new ServerSocket(0, 1, address)) {
                port = available.getLocalPort();
            }
            setupStarted = true;
            if (mode == 13 || mode == 14) {
                new AppStore(context).save(new org.json.JSONObject()
                    .put(CallListeningService.DELIVERY_ENABLED, false)
                    .put(CallHistoryStore.ENABLED, true));
            }
            CountDownLatch connected = new CountDownLatch(1);
            LinkedBlockingQueue<String> messages = new LinkedBlockingQueue<>();
            LinkedBlockingQueue<String> deliveryNotices = new LinkedBlockingQueue<>();
            LinkedBlockingQueue<CallSignal> signals = new LinkedBlockingQueue<>();
            AtomicReference<String> failure = new AtomicReference<>();
            peer = new RemusConnection(new RemusConnection.Listener() {
                @Override public void onConnected() { connected.countDown(); }
                @Override public void onMessage(String text) {
                    if (LiveDelivery.isDeliveryNotice(text)) deliveryNotices.add(text);
                    else messages.add(text);
                }
                @Override public void onCallSignal(CallSignal signal) { signals.add(signal); }
                @Override public void onError(String error) { failure.compareAndSet(null, error); }
                @Override public void onClosed() {}
            });
            activity = instrumentation.startActivitySync(new Intent(context, MainActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            Activity screen = activity;
            RemusConnection remote = peer;
            String remoteKey = ConversationStore.hex(remote.publicKey());
            java.lang.reflect.Field peerKey = MainActivity.class.getDeclaredField("peerKey");
            java.lang.reflect.Field connectionField = MainActivity.class.getDeclaredField("connection");
            java.lang.reflect.Field portField = MainActivity.class.getDeclaredField("port");
            java.lang.reflect.Field workerField = MainActivity.class.getDeclaredField("networkWorker");
            java.lang.reflect.Field transcriptField = MainActivity.class.getDeclaredField("transcript");
            java.lang.reflect.Method reset = MainActivity.class.getDeclaredMethod("resetConnection");
            java.lang.reflect.Method open = MainActivity.class.getDeclaredMethod("open", boolean.class);
            peerKey.setAccessible(true);
            connectionField.setAccessible(true);
            portField.setAccessible(true);
            workerField.setAccessible(true);
            transcriptField.setAccessible(true);
            reset.setAccessible(true);
            open.setAccessible(true);
            instrumentation.runOnMainSync(() -> {
                try {
                    peerKey.set(screen, ConversationStore.hex(remote.publicKey()));
                    reset.invoke(screen);
                    ((EditText) portField.get(screen)).setText(Integer.toString(port));
                    open.invoke(screen, false);
                } catch (ReflectiveOperationException error) {
                    throw new AssertionError(error);
                }
            });
            RemusConnection active = (RemusConnection) connectionField.get(screen);
            byte[] ownKey = active.publicKey();
            String invitedId = "102030405060708090a0b0c0d0e0f000";
            if (mode == 10) {
                remote.enableLiveDelivery(context, ownKey,
                    () -> new ConversationStore(context, DELIVERY_DB, DELIVERY_ALIAS));
            }
            Inet4Address target = address;
            peerThread = new Thread(() -> {
                try {
                    Socket socket = null;
                    for (int attempt = 0; attempt < 50 && socket == null; attempt++) {
                        Socket candidate = new Socket();
                        try {
                            candidate.connect(new InetSocketAddress(target, port), 1000);
                            socket = candidate;
                        } catch (IOException error) {
                            candidate.close();
                            Thread.sleep(100);
                        }
                    }
                    if (socket == null) throw new IOException("Activity did not listen");
                    remote.run(socket, ownKey, true);
                } catch (IOException | InterruptedException error) {
                    failure.compareAndSet(null, error.toString());
                    connected.countDown();
                }
            });
            peerThread.start();
            if (!connected.await(15, TimeUnit.SECONDS) || failure.get() != null) {
                return "Activity connection failed: " + failure.get();
            }
            if (mode != 10 && deliveryNotices.poll(5, TimeUnit.SECONDS) == null) {
                return "Legacy peer did not receive the compatibility notice";
            }
            ExecutorService worker = (ExecutorService) workerField.get(screen);
            worker.submit(() -> {}).get(5, TimeUnit.SECONDS);
            remote.send("Message from peer");
            long deadline = android.os.SystemClock.uptimeMillis() + 10_000;
            boolean[] displayed = {false};
            while (!displayed[0] && android.os.SystemClock.uptimeMillis() < deadline) {
                instrumentation.runOnMainSync(() -> {
                    try {
                        displayed[0] = ((TextView) transcriptField.get(screen)).getText()
                            .toString().contains("Message from peer");
                    } catch (IllegalAccessException error) {
                        throw new AssertionError(error);
                    }
                });
                if (!displayed[0]) Thread.sleep(50);
            }
            if (!displayed[0]) return "Activity did not receive the peer's message";
            active.send("Message from activity");
            if (!"Message from activity".equals(messages.poll(10, TimeUnit.SECONDS))) {
                return "Peer did not receive the activity's message";
            }
            if (mode == 0) {
                long negotiationDeadline = android.os.SystemClock.uptimeMillis() + 5000;
                while (active.deliveryNegotiating()
                        && android.os.SystemClock.uptimeMillis() < negotiationDeadline) Thread.sleep(50);
                if (active.deliveryNegotiating()) return "Legacy peer compatibility check did not finish";
                java.lang.reflect.Field dataField = MainActivity.class.getDeclaredField("appData");
                java.lang.reflect.Field messageField = MainActivity.class.getDeclaredField("message");
                java.lang.reflect.Field sendField = MainActivity.class.getDeclaredField("send");
                java.lang.reflect.Method updateSend = MainActivity.class.getDeclaredMethod("updateSendEnabled");
                dataField.setAccessible(true);
                messageField.setAccessible(true);
                sendField.setAccessible(true);
                updateSend.setAccessible(true);
                instrumentation.runOnMainSync(() -> {
                    try {
                        org.json.JSONObject data = (org.json.JSONObject) dataField.get(screen);
                        data.put("contacts", new org.json.JSONArray().put(new org.json.JSONObject()
                            .put("key", ConversationStore.hex(remote.publicKey())).put("alias", "Test peer")));
                        data.put(CallListeningService.DELIVERY_ENABLED, true);
                        updateSend.invoke(screen);
                        ((EditText) messageField.get(screen)).setText("live with background enabled");
                        ((android.widget.Button) sendField.get(screen)).performClick();
                    } catch (ReflectiveOperationException | org.json.JSONException error) {
                        throw new AssertionError(error);
                    }
                });
                if (!"live with background enabled".equals(messages.poll(10, TimeUnit.SECONDS))) {
                    return "Background opt-in changed connected messages away from the live protocol";
                }
                ConversationStore.HISTORY_WORKER.submit(() -> {}).get(10, TimeUnit.SECONDS);
                try (ConversationStore store = new ConversationStore(context)) {
                    if (!store.pendingOutbox().isEmpty()) return "Live message was also queued for delivery";
                }
            }
            if (mode == 10) {
                long negotiationDeadline = android.os.SystemClock.uptimeMillis() + 10_000;
                while (!active.supportsLiveDelivery()
                        && android.os.SystemClock.uptimeMillis() < negotiationDeadline) Thread.sleep(50);
                if (!active.supportsLiveDelivery()) return "Updated peers did not negotiate live delivery";
                java.lang.reflect.Field dataField = MainActivity.class.getDeclaredField("appData");
                java.lang.reflect.Field messageField = MainActivity.class.getDeclaredField("message");
                java.lang.reflect.Field sendField = MainActivity.class.getDeclaredField("send");
                java.lang.reflect.Method updateSend = MainActivity.class.getDeclaredMethod("updateSendEnabled");
                dataField.setAccessible(true);
                messageField.setAccessible(true);
                sendField.setAccessible(true);
                updateSend.setAccessible(true);
                instrumentation.runOnMainSync(() -> {
                    try {
                        org.json.JSONObject data = (org.json.JSONObject) dataField.get(screen);
                        data.put("contacts", new org.json.JSONArray().put(new org.json.JSONObject()
                            .put("key", ConversationStore.hex(remote.publicKey())).put("alias", "Test peer")));
                        updateSend.invoke(screen);
                        ((EditText) messageField.get(screen)).setText("reliable live message");
                        android.widget.Button button = (android.widget.Button) sendField.get(screen);
                        if (!button.isEnabled() || !button.performClick()) {
                            throw new AssertionError("Could not send to updated peer");
                        }
                    } catch (ReflectiveOperationException | org.json.JSONException error) {
                        throw new AssertionError(error);
                    }
                });
                String senderPeer = ConversationStore.hex(ownKey);
                String receiverPeer = ConversationStore.hex(remote.publicKey());
                long deliveryDeadline = android.os.SystemClock.uptimeMillis() + 20_000;
                boolean queuedRead = false;
                while (android.os.SystemClock.uptimeMillis() < deliveryDeadline) {
                    try (ConversationStore sent = new ConversationStore(context);
                            ConversationStore received = new ConversationStore(context, DELIVERY_DB, DELIVERY_ALIAS)) {
                        ConversationStore.Entry outgoing = sent.latest(receiverPeer);
                        ConversationStore.Entry incomingMessage = received.latest(senderPeer);
                        if (!queuedRead && outgoing != null
                                && outgoing.delivery == ConversationStore.Entry.DELIVERED
                                && incomingMessage != null && incomingMessage.text.equals("reliable live message")) {
                            received.queueReadReceipts(senderPeer, received.load(senderPeer, Long.MAX_VALUE).entries,
                                remote, System.currentTimeMillis());
                            queuedRead = true;
                        } else if (queuedRead && outgoing != null && outgoing.delivery == ConversationStore.Entry.READ) {
                            return "PASS: updated peers deliver and acknowledge live messages";
                        }
                    }
                    Thread.sleep(50);
                }
                return "Updated live message or its receipts timed out";
            }
            if (mode != 0) {
                boolean incoming = mode == 6 || mode == 9 || mode == 12 || mode == 14;
                java.lang.reflect.Method request = MainActivity.class.getDeclaredMethod("requestCall");
                java.lang.reflect.Field serviceField = MainActivity.class.getDeclaredField("activeCallService");
                request.setAccessible(true);
                serviceField.setAccessible(true);
                NotificationManager notifications =
                    (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
                if (mode == 3) {
                    if (notifications.getNotificationChannel("remus-active-call") != null) {
                        return "Existing active-call channel; refusing to change it";
                    }
                    notifications.createNotificationChannel(new NotificationChannel(
                        "remus-active-call", "Active call test", NotificationManager.IMPORTANCE_NONE));
                    testChannelCreated = true;
                }
                if (!incoming) {
                    instrumentation.runOnMainSync(() -> {
                        try {
                            if (mode == 11) {
                                java.lang.reflect.Method invited =
                                    MainActivity.class.getDeclaredMethod("requestCall", String.class);
                                invited.setAccessible(true);
                                invited.invoke(screen, invitedId);
                            } else request.invoke(screen);
                        } catch (ReflectiveOperationException error) {
                            throw new AssertionError(error);
                        }
                    });
                } else if (mode == 9 || mode == 12) {
                    java.lang.reflect.Field dataField = MainActivity.class.getDeclaredField("appData");
                    dataField.setAccessible(true);
                    instrumentation.runOnMainSync(() -> {
                        try {
                            org.json.JSONObject data = (org.json.JSONObject) dataField.get(screen);
                            data.put("contacts", new org.json.JSONArray().put(new org.json.JSONObject()
                                .put("key", ConversationStore.hex(remote.publicKey())).put("alias", "Test peer")));
                            data.put(CallListeningService.DELIVERY_ENABLED, true);
                            if (mode == 12) new AppStore(context).save(data);
                        } catch (IllegalAccessException | org.json.JSONException | IOException
                                | java.security.GeneralSecurityException error) {
                            throw new AssertionError(error);
                        }
                    });
                }
                if (mode == 3 || mode == 5 || mode == 7) {
                    java.lang.reflect.Field callStatusField = MainActivity.class.getDeclaredField("callStatus");
                    callStatusField.setAccessible(true);
                    TextView callStatus = (TextView) callStatusField.get(screen);
                    long permissionDeadline = android.os.SystemClock.uptimeMillis() + 10_000;
                    boolean[] rejected = {false};
                    while (!rejected[0] && android.os.SystemClock.uptimeMillis() < permissionDeadline) {
                        instrumentation.runOnMainSync(() -> rejected[0] =
                            context.getString(mode == 7 ? R.string.microphone_permission_denied
                                    : R.string.active_call_notifications_required)
                                .contentEquals(callStatus.getText()));
                        if (!rejected[0]) Thread.sleep(50);
                    }
                    if (!rejected[0] || signals.poll(1, TimeUnit.SECONDS) != null) {
                        return "A call started despite blocked active-call notifications";
                    }
                    return "PASS: denied call permission prevents starting the call";
                }
                CallSignal offer = incoming ? new CallSignal(CallSignal.newId(), "offer", "pending")
                    : signals.poll(30, TimeUnit.SECONDS);
                if (offer == null || !offer.type.equals("offer")) return "Call offer was not sent";
                if (mode == 11 && !invitedId.equals(offer.id)) return "Live offer changed the invitation ID";
                CountDownLatch mediaConnected = new CountDownLatch(1);
                AtomicReference<CallSignal> liveOffer = new AtomicReference<>();
                if (mode == 12) {
                    context.startActivity(new Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_HOME)
                        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
                    java.lang.reflect.Field resumed = MainActivity.class.getDeclaredField("resumed");
                    resumed.setAccessible(true);
                    long backgroundDeadline = android.os.SystemClock.elapsedRealtime() + 5000;
                    boolean[] foreground = {true};
                    while (foreground[0] && android.os.SystemClock.elapsedRealtime() < backgroundDeadline) {
                        instrumentation.runOnMainSync(() -> {
                            try { foreground[0] = resumed.getBoolean(screen); }
                            catch (IllegalAccessException error) { throw new AssertionError(error); }
                        });
                        if (foreground[0]) Thread.sleep(50);
                    }
                    if (foreground[0]) return "Test activity did not enter the background";
                }
                instrumentation.runOnMainSync(() -> {
                    try {
                        if (incoming) {
                            org.webrtc.PeerConnectionFactory.initialize(
                                org.webrtc.PeerConnectionFactory.InitializationOptions.builder(context)
                                    .createInitializationOptions());
                        }
                        TestRemoteCall call = new TestRemoteCall(context, target.getHostAddress(),
                            new TestRemoteCall.Listener() {
                                @Override public void onDescription(String type, String sdp) {
                                    new Thread(() -> {
                                        try {
                                            CallSignal description = new CallSignal(offer.id, type, sdp);
                                            if (type.equals("offer")) liveOffer.set(description);
                                            remote.sendCallSignal(description);
                                        } catch (IOException error) {
                                            failure.set(error.toString());
                                            mediaConnected.countDown();
                                        }
                                    }).start();
                                }
                                @Override public void onConnected() { mediaConnected.countDown(); }
                                @Override public void onFailure(String error) {
                                    failure.set(error);
                                    mediaConnected.countDown();
                                }
                            });
                        remoteVoice.set(call);
                        if (incoming) call.makeOffer();
                        else call.answer(offer.payload);
                    } catch (IOException error) {
                        failure.set(error.toString());
                        mediaConnected.countDown();
                    }
                });
                if (incoming) {
                    if (mode == 12) {
                        long offerDeadline = android.os.SystemClock.elapsedRealtime() + 20_000;
                        while (liveOffer.get() == null && failure.get() == null
                                && android.os.SystemClock.elapsedRealtime() < offerDeadline) Thread.sleep(50);
                        if (liveOffer.get() == null) return "Test peer did not create its live offer: " + failure.get();
                        java.util.List<android.service.notification.StatusBarNotification> shown =
                            CallNotificationSmoke.waitForCount(notifications, "remus-incoming-calls", 1);
                        if (shown.size() != 1) return "Background live offer did not show a notification";
                        shown.get(0).getNotification().contentIntent.send();
                        instrumentation.waitForIdleSync();
                        Thread.sleep(500);
                        remote.sendCallSignal(liveOffer.get());
                    }
                    java.lang.reflect.Field dialogField = MainActivity.class.getDeclaredField("incomingCallDialog");
                    dialogField.setAccessible(true);
                    long dialogDeadline = android.os.SystemClock.uptimeMillis() + 30_000;
                    boolean[] accepted = {false};
                    while (!accepted[0] && android.os.SystemClock.uptimeMillis() < dialogDeadline) {
                        instrumentation.runOnMainSync(() -> {
                            try {
                                android.app.AlertDialog dialog =
                                    (android.app.AlertDialog) dialogField.get(screen);
                                if (dialog != null && dialog.isShowing()) {
                                    accepted[0] = dialog.getButton(android.app.AlertDialog.BUTTON_POSITIVE)
                                        .performClick();
                                }
                            } catch (IllegalAccessException error) {
                                throw new AssertionError(error);
                            }
                        });
                        if (!accepted[0]) Thread.sleep(50);
                    }
                    if (!accepted[0]) return "Incoming call dialog was not shown";
                    CallSignal answer = signals.poll(30, TimeUnit.SECONDS);
                    if (answer == null || !answer.type.equals("answer") || !offer.id.equals(answer.id)) {
                        return "Incoming call answer was not sent";
                    }
                    if (mode == 9 || mode == 12) {
                        byte[] callId = new byte[16];
                        for (int i = 0; i < callId.length; i++) {
                            callId[i] = (byte) Integer.parseInt(offer.id.substring(i * 2, i * 2 + 2), 16);
                        }
                        try (ConversationStore store = new ConversationStore(context)) {
                            long now = System.currentTimeMillis();
                            String contact = ConversationStore.hex(remote.publicKey());
                            store.acceptCall(contact, callId, callId, now + 30_000, false, now);
                            if (store.nextCallAlert(contact, now, true) != null) {
                                return "Late mailbox invitation rang during an incoming live call";
                            }
                        }
                    }
                    instrumentation.runOnMainSync(() -> {
                        try {
                            remoteVoice.get().receiveAnswer(answer.payload);
                        } catch (IOException error) {
                            failure.set(error.toString());
                            mediaConnected.countDown();
                        }
                    });
                }
                if (!mediaConnected.await(40, TimeUnit.SECONDS) || failure.get() != null) {
                    return "Call media did not connect: " + failure.get();
                }
                long callDeadline = android.os.SystemClock.uptimeMillis() + 10_000;
                ActiveCallService service = null;
                while (android.os.SystemClock.uptimeMillis() < callDeadline) {
                    service = (ActiveCallService) serviceField.get(screen);
                    if (service != null && service.isConnected()) break;
                    Thread.sleep(50);
                }
                if (service == null || !service.isConnected()) return "Active call service did not connect";
                Intent home = new Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_HOME)
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
                context.startActivity(home);
                instrumentation.waitForIdleSync();
                Thread.sleep(1000);
                if (!service.hasCall() || !service.isConnected() || !active.isConnected()) {
                    return "Call ended after leaving the foreground";
                }
                boolean ongoing = false;
                android.app.Notification activeNotification = null;
                for (android.service.notification.StatusBarNotification notification
                        : notifications.getActiveNotifications()) {
                    if (notification.getId() == 4 && notification.isOngoing()) {
                        ongoing = true;
                        activeNotification = notification.getNotification();
                    }
                }
                if (!ongoing) return "Active call notification was not shown";
                if (mode == 8) {
                    notifications.createNotificationChannel(new NotificationChannel(
                        "remus-active-call", "Active call test", NotificationManager.IMPORTANCE_NONE));
                    if (notifications.getNotificationChannel("remus-active-call").getImportance()
                            != NotificationManager.IMPORTANCE_NONE) {
                        return "Could not block the active-call channel";
                    }
                    CallSignal end = signals.poll(15, TimeUnit.SECONDS);
                    if (end == null || !end.type.equals("hangup") || !offer.id.equals(end.id)
                            || service.hasCall()) {
                        return "Blocking notifications did not end the background call";
                    }
                    return "PASS: blocking notifications ends the background call";
                }
                if (mode == 2 || mode == 13 || mode == 14) {
                    long notificationDeadline = android.os.SystemClock.uptimeMillis() + 5000;
                    while ((activeNotification.actions == null || activeNotification.actions.length != 1)
                            && android.os.SystemClock.uptimeMillis() < notificationDeadline) {
                        Thread.sleep(50);
                        for (android.service.notification.StatusBarNotification notification
                                : notifications.getActiveNotifications()) {
                            if (notification.getId() == 4 && notification.isOngoing()) {
                                activeNotification = notification.getNotification();
                            }
                        }
                    }
                    if (activeNotification.actions == null || activeNotification.actions.length != 1) {
                        return "Active call hangup action is missing";
                    }
                    ActiveCallService currentService = service;
                    instrumentation.runOnMainSync(() -> currentService.onStartCommand(
                        new Intent(context, ActiveCallService.class)
                            .setAction("org.tabula.remus.HANGUP_ACTIVE_CALL")
                            .putExtra("org.tabula.remus.ACTIVE_CALL_ID", "00".repeat(16)), 0, 0));
                    if (!service.hasCall()) return "A stale hangup action ended the call";
                    activeNotification.actions[0].actionIntent.send();
                    CallSignal end = signals.poll(10, TimeUnit.SECONDS);
                    if (end == null || !end.type.equals("hangup") || !offer.id.equals(end.id)) {
                        return "Notification hangup did not reach the peer";
                    }
                    long endedDeadline = android.os.SystemClock.uptimeMillis() + 10_000;
                    while (service.hasCall() && android.os.SystemClock.uptimeMillis() < endedDeadline) {
                        Thread.sleep(50);
                    }
                    if (service.hasCall()) return "Notification hangup left the call active";
                    if (mode == 13 || mode == 14) {
                        ConversationStore.HISTORY_WORKER.submit(() -> {}).get(10, TimeUnit.SECONDS);
                        try (CallHistoryStore store = new CallHistoryStore(context)) {
                            java.util.List<CallHistoryStore.Entry> entries = store.load(System.currentTimeMillis());
                            if (entries.size() != 1 || entries.get(0).outgoing != (mode == 13)
                                    || !entries.get(0).connected
                                    || !entries.get(0).peer.equals(remoteKey)) {
                                return "Finished background call was not recorded correctly";
                            }
                        }
                        return "PASS: active background call is recorded on hangup";
                    }
                    return "PASS: notification hangs up a background call";
                }
                if (mode == 4) {
                    remote.sendCallSignal(new CallSignal(offer.id, "hangup", ""));
                    long endedDeadline = android.os.SystemClock.uptimeMillis() + 10_000;
                    while (service.hasCall() && android.os.SystemClock.uptimeMillis() < endedDeadline) {
                        Thread.sleep(50);
                    }
                    if (service.hasCall()) return "Peer hangup left the background call active";
                    context.startActivity(new Intent(context, MainActivity.class)
                        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_CLEAR_TOP
                            | Intent.FLAG_ACTIVITY_SINGLE_TOP));
                    instrumentation.waitForIdleSync();
                    java.lang.reflect.Field callStatusField = MainActivity.class.getDeclaredField("callStatus");
                    callStatusField.setAccessible(true);
                    AtomicReference<String> shownReason = new AtomicReference<>();
                    long reasonDeadline = android.os.SystemClock.uptimeMillis() + 10_000;
                    do {
                        instrumentation.runOnMainSync(() -> {
                            try {
                                shownReason.set(((TextView) callStatusField.get(screen)).getText().toString());
                            } catch (IllegalAccessException error) {
                                throw new AssertionError(error);
                            }
                        });
                        if (!context.getString(R.string.call_peer_ended).equals(shownReason.get())) {
                            Thread.sleep(50);
                        }
                    } while (!context.getString(R.string.call_peer_ended).equals(shownReason.get())
                        && android.os.SystemClock.uptimeMillis() < reasonDeadline);
                    if (!context.getString(R.string.call_peer_ended).equals(shownReason.get())) {
                        return "Peer hangup reason was not restored: " + shownReason.get()
                            + "; service reason: " + service.endedReason();
                    }
                    return "PASS: peer hangup ends a background call";
                }
                remote.send("Message while backgrounded");
                instrumentation.runOnMainSync(screen::finish);
                activity = null;
                if (!service.hasCall() || !active.isConnected()) return "Call ended when the activity was destroyed";
                activity = instrumentation.startActivitySync(new Intent(context, MainActivity.class)
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
                Activity reopened = activity;
                long restoreDeadline = android.os.SystemClock.uptimeMillis() + 10_000;
                boolean[] restored = {false};
                while (!restored[0] && android.os.SystemClock.uptimeMillis() < restoreDeadline) {
                    instrumentation.runOnMainSync(() -> {
                        try {
                            ActiveCallService current = (ActiveCallService) serviceField.get(reopened);
                            TextView transcript = (TextView) transcriptField.get(reopened);
                            restored[0] = current != null && current.isConnected()
                                && transcript.getText().toString().contains("Message while backgrounded");
                        } catch (IllegalAccessException error) {
                            throw new AssertionError(error);
                        }
                    });
                    if (!restored[0]) Thread.sleep(50);
                }
                if (!restored[0]) return "Reopened activity did not restore the call and message";
                java.lang.reflect.Field selectedContact = MainActivity.class.getDeclaredField("selectedContact");
                selectedContact.setAccessible(true);
                boolean[] privateLabel = {false};
                instrumentation.runOnMainSync(() -> {
                    try {
                        privateLabel[0] = !((TextView) selectedContact.get(reopened)).getText()
                            .toString().contains(ConversationStore.hex(remote.publicKey()));
                    } catch (IllegalAccessException error) {
                        throw new AssertionError(error);
                    }
                });
                if (!privateLabel[0]) return "Restored call exposed the peer key";
                if (mode == 1) {
                    String contact = ConversationStore.hex(remote.publicKey());
                    String other = "34".repeat(32);
                    long contactMessage;
                    long otherMessage;
                    byte[] incomingCall = new byte[16];
                    incomingCall[0] = 42;
                    try (ConversationStore store = new ConversationStore(context)) {
                        contactMessage = store.latest(contact).id;
                        store.append(other, false, "Another contact's message");
                        otherMessage = store.latest(other).id;
                        long now = System.currentTimeMillis();
                        store.acceptCall(other, incomingCall, incomingCall, now + 30_000, false, now);
                    }
                    java.lang.reflect.Field data = MainActivity.class.getDeclaredField("appData");
                    java.lang.reflect.Field status = MainActivity.class.getDeclaredField("status");
                    java.lang.reflect.Field bindingPending = MainActivity.class.getDeclaredField("activeCallBindingPending");
                    java.lang.reflect.Field currentCall = MainActivity.class.getDeclaredField("callId");
                    java.lang.reflect.Field historyField = MainActivity.class.getDeclaredField("historyWorker");
                    data.setAccessible(true);
                    status.setAccessible(true);
                    bindingPending.setAccessible(true);
                    currentCall.setAccessible(true);
                    historyField.setAccessible(true);
                    instrumentation.runOnMainSync(() -> {
                        try {
                            ((org.json.JSONObject) data.get(reopened)).put("contacts", new org.json.JSONArray()
                                .put(new org.json.JSONObject().put("key", contact).put("alias", "Caller"))
                                .put(new org.json.JSONObject().put("key", other).put("alias", "Other")));
                            bindingPending.setBoolean(reopened, true);
                            currentCall.set(reopened, null);
                            ((MainActivity) reopened).onNewIntent(new Intent(context, MainActivity.class)
                                .setAction(CallNotifications.ACTION_OPEN_CALL)
                                .putExtra(CallNotifications.EXTRA_PEER, other)
                                .putExtra(CallNotifications.EXTRA_CALL_ID, incomingCall));
                            CountDownLatch checked = new CountDownLatch(1);
                            ((ExecutorService) historyField.get(null)).execute(checked::countDown);
                            if (!checked.await(5, TimeUnit.SECONDS)) {
                                throw new AssertionError("Incoming call validation timed out");
                            }
                        } catch (ReflectiveOperationException | org.json.JSONException | InterruptedException error) {
                            throw new AssertionError(error);
                        }
                    });
                    instrumentation.waitForIdleSync();
                    if (!service.hasCall() || !service.isConnected()
                            || connectionField.get(reopened) != active) {
                        return "Incoming call notification interrupted a call during service binding";
                    }
                    java.lang.reflect.Field binding = MainActivity.class.getDeclaredField("activeCallBinding");
                    binding.setAccessible(true);
                    ActiveCallService boundService = service;
                    instrumentation.runOnMainSync(() -> {
                        try {
                            android.content.ServiceConnection callback =
                                (android.content.ServiceConnection) binding.get(reopened);
                            callback.onServiceConnected(new android.content.ComponentName(context, ActiveCallService.class),
                                boundService.onBind(new Intent(context, ActiveCallService.class)));
                        } catch (ReflectiveOperationException error) {
                            throw new AssertionError(error);
                        }
                    });
                    long callNavigationDeadline = android.os.SystemClock.uptimeMillis() + 10_000;
                    boolean[] rejected = {false};
                    while (!rejected[0] && android.os.SystemClock.uptimeMillis() < callNavigationDeadline) {
                        instrumentation.runOnMainSync(() -> {
                            try {
                                rejected[0] = context.getString(R.string.call_alert_unavailable)
                                    .contentEquals(((TextView) status.get(reopened)).getText());
                            } catch (IllegalAccessException error) {
                                throw new AssertionError(error);
                            }
                        });
                        if (!rejected[0]) Thread.sleep(50);
                    }
                    if (!rejected[0] || !service.hasCall() || !service.isConnected()) {
                        return "Deferred incoming call notification was not safely rejected";
                    }
                    instrumentation.runOnMainSync(() -> {
                        try {
                            ((MainActivity) reopened).onNewIntent(new Intent(context, MainActivity.class)
                                .setAction(MessageNotifications.ACTION_OPEN_MESSAGE)
                                .putExtra(MessageNotifications.EXTRA_PEER, other)
                                .putExtra(MessageNotifications.EXTRA_MESSAGE_ID, otherMessage));
                        } catch (RuntimeException error) {
                            throw new AssertionError(error);
                        }
                    });
                    boolean[] blocked = {false};
                    long navigationDeadline = android.os.SystemClock.uptimeMillis() + 10_000;
                    while (!blocked[0] && android.os.SystemClock.uptimeMillis() < navigationDeadline) {
                        instrumentation.runOnMainSync(() -> {
                            try {
                                blocked[0] = context.getString(R.string.message_alert_call_active)
                                    .contentEquals(((TextView) status.get(reopened)).getText());
                            } catch (IllegalAccessException error) {
                                throw new AssertionError(error);
                            }
                        });
                        if (!blocked[0]) Thread.sleep(50);
                    }
                    if (!blocked[0] || !service.hasCall() || !service.isConnected()) {
                        return "Opening another contact interrupted the active call";
                    }
                    instrumentation.runOnMainSync(() -> ((MainActivity) reopened).onNewIntent(
                        new Intent(context, MainActivity.class)
                            .setAction(MessageNotifications.ACTION_OPEN_MESSAGE)
                            .putExtra(MessageNotifications.EXTRA_PEER, contact)
                            .putExtra(MessageNotifications.EXTRA_MESSAGE_ID, contactMessage)));
                    boolean[] messagePanel = {false};
                    java.lang.reflect.Field panel = MainActivity.class.getDeclaredField("messagesPanel");
                    panel.setAccessible(true);
                    navigationDeadline = android.os.SystemClock.uptimeMillis() + 10_000;
                    while (!messagePanel[0] && android.os.SystemClock.uptimeMillis() < navigationDeadline) {
                        instrumentation.runOnMainSync(() -> {
                            try {
                                messagePanel[0] = ((android.view.View) panel.get(reopened)).getVisibility()
                                    == android.view.View.VISIBLE;
                            } catch (IllegalAccessException error) {
                                throw new AssertionError(error);
                            }
                        });
                        if (!messagePanel[0]) Thread.sleep(50);
                    }
                    if (!messagePanel[0] || !service.hasCall() || !service.isConnected()) {
                        return "Opening the active caller's message interrupted the call";
                    }
                }
                java.lang.reflect.Field hangup = MainActivity.class.getDeclaredField("hangupCall");
                hangup.setAccessible(true);
                instrumentation.runOnMainSync(() -> {
                    try {
                        if (!((Button) hangup.get(reopened)).performClick()) {
                            throw new AssertionError("Could not hang up restored call");
                        }
                    } catch (IllegalAccessException error) {
                        throw new AssertionError(error);
                    }
                });
                CallSignal end = signals.poll(10, TimeUnit.SECONDS);
                if (end == null || !end.type.equals("hangup") || !offer.id.equals(end.id)) {
                    return "Hangup was not delivered to the peer";
                }
                if (!active.isConnected()) return "Ending the call closed the foreground conversation";
                return "PASS: active call survives background and activity recreation";
            }
            return "PASS: activity connection exchanges messages without retaining its network worker";
        } catch (Exception | AssertionError error) {
            return "Activity connection test failed: " + error;
        } finally {
            if (activity != null) {
                Activity finished = activity;
                instrumentation.runOnMainSync(finished::finish);
            }
            if (remoteVoice.get() != null) instrumentation.runOnMainSync(() -> remoteVoice.get().close());
            if (peer != null) peer.close();
            if (peerThread != null) {
                try {
                    peerThread.join(10000);
                    if (peerThread.isAlive()) throw new AssertionError("Peer thread did not stop");
                } catch (InterruptedException error) {
                    Thread.currentThread().interrupt();
                    throw new AssertionError(error);
                }
            }
            if (setupStarted) {
                try {
                    context.stopService(new Intent(context, ActiveCallService.class));
                    context.stopService(new Intent(context, CallListeningService.class));
                    instrumentation.waitForIdleSync();
                    if (mode == 12) {
                        ((NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE))
                            .deleteNotificationChannel("remus-incoming-calls");
                    }
                    if (testChannelCreated) {
                        ((NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE))
                            .deleteNotificationChannel("remus-active-call");
                    }
                    java.lang.reflect.Field worker = MainActivity.class.getDeclaredField("historyWorker");
                    worker.setAccessible(true);
                    ((ExecutorService) worker.get(null)).submit(() -> {}).get(10, TimeUnit.SECONDS);
                    deleteFile(context, "identity.v1");
                    deleteFile(context, "identity.v1.bak");
                    deleteFile(context, "identity.v1.new");
                    deleteFile(context, "settings.v1");
                    deleteFile(context, "settings.v1.bak");
                    deleteFile(context, "settings.v1.new");
                    if (ConversationStoreSmoke.databaseFilesExist(context.getDatabasePath("conversations.v1.db"))
                            && !context.deleteDatabase("conversations.v1.db")) {
                        throw new IOException("Could not remove connection test history");
                    }
                    KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
                    keys.load(null);
                    keys.deleteEntry("org.tabula.remus.identity.v1");
                    keys.deleteEntry("org.tabula.remus.settings.v1");
                    keys.deleteEntry("org.tabula.remus.conversations.v1");
                    if (mode == 13 || mode == 14) {
                        if (ConversationStoreSmoke.databaseFilesExist(context.getDatabasePath("call-history.v1.db"))
                                && !context.deleteDatabase("call-history.v1.db")) {
                            throw new IOException("Could not remove call history test database");
                        }
                        keys.deleteEntry("org.tabula.remus.call-history.v1");
                    }
                    if (mode == 10) {
                        context.deleteDatabase(DELIVERY_DB);
                        keys.deleteEntry(DELIVERY_ALIAS);
                    }
                } catch (Exception error) {
                    throw new AssertionError("Could not clean up connection test data", error);
                }
            }
        }
    }

    private static void deleteFile(Context context, String name) throws IOException {
        if (new File(context.getFilesDir(), name).exists() && !context.deleteFile(name)) {
            throw new IOException("Could not remove connection test file: " + name);
        }
    }

    private ConnectionUiSmoke() {}
}
