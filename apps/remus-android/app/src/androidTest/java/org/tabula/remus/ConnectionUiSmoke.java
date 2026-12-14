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
                    || keys.containsAlias("org.tabula.remus.conversations.v1")) {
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
            CountDownLatch connected = new CountDownLatch(1);
            LinkedBlockingQueue<String> messages = new LinkedBlockingQueue<>();
            LinkedBlockingQueue<CallSignal> signals = new LinkedBlockingQueue<>();
            AtomicReference<String> failure = new AtomicReference<>();
            peer = new RemusConnection(new RemusConnection.Listener() {
                @Override public void onConnected() { connected.countDown(); }
                @Override public void onMessage(String text) { messages.add(text); }
                @Override public void onCallSignal(CallSignal signal) { signals.add(signal); }
                @Override public void onError(String error) { failure.compareAndSet(null, error); }
                @Override public void onClosed() {}
            });
            activity = instrumentation.startActivitySync(new Intent(context, MainActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            Activity screen = activity;
            RemusConnection remote = peer;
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
            if (mode != 0) {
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
                if (mode != 6) {
                    instrumentation.runOnMainSync(() -> {
                        try {
                            request.invoke(screen);
                        } catch (ReflectiveOperationException error) {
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
                CallSignal offer = mode == 6 ? new CallSignal(CallSignal.newId(), "offer", "pending")
                    : signals.poll(30, TimeUnit.SECONDS);
                if (offer == null || !offer.type.equals("offer")) return "Call offer was not sent";
                CountDownLatch mediaConnected = new CountDownLatch(1);
                instrumentation.runOnMainSync(() -> {
                    try {
                        if (mode == 6) {
                            org.webrtc.PeerConnectionFactory.initialize(
                                org.webrtc.PeerConnectionFactory.InitializationOptions.builder(context)
                                    .createInitializationOptions());
                        }
                        TestRemoteCall call = new TestRemoteCall(context, target.getHostAddress(),
                            new TestRemoteCall.Listener() {
                                @Override public void onDescription(String type, String sdp) {
                                    new Thread(() -> {
                                        try {
                                            remote.sendCallSignal(new CallSignal(offer.id, type, sdp));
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
                        if (mode == 6) call.makeOffer();
                        else call.answer(offer.payload);
                    } catch (IOException error) {
                        failure.set(error.toString());
                        mediaConnected.countDown();
                    }
                });
                if (mode == 6) {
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
                if (mode == 2) {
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
