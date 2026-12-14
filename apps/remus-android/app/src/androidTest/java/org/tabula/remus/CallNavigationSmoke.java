package org.tabula.remus;

import android.app.Activity;
import android.app.AlertDialog;
import android.app.Instrumentation;
import android.app.NotificationManager;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.net.ConnectivityManager;
import android.os.SystemClock;
import android.service.notification.StatusBarNotification;
import android.view.View;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.TextView;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.File;
import java.security.KeyStore;
import java.util.List;
import java.util.UUID;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.TimeUnit;

final class CallNavigationSmoke {
    static String run(Instrumentation instrumentation) {
        Context context = instrumentation.getTargetContext();
        NotificationManager manager = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
        String channel = "remus-test-navigation-" + UUID.randomUUID();
        CallNotifications notifications = new CallNotifications(context, channel);
        String peer = "12".repeat(32);
        byte[] callId = new byte[16];
        callId[0] = 8;
        byte[] cancelled = new byte[16];
        cancelled[0] = 9;
        byte[] cancelEvent = new byte[16];
        cancelEvent[0] = 10;
        boolean setupStarted = false;
        Activity activity = null;
        try {
            ConnectivityManager network = (ConnectivityManager) context.getSystemService(Context.CONNECTIVITY_SERVICE);
            if (network.getActiveNetwork() != null) return "Test requires an isolated offline emulator";
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            File settings = new File(context.getFilesDir(), "settings.v1");
            File database = context.getDatabasePath("conversations.v1.db");
            if (settings.exists() || ConversationStoreSmoke.databaseFilesExist(database)
                    || keys.containsAlias("org.tabula.remus.settings.v1")
                    || keys.containsAlias("org.tabula.remus.conversations.v1")) {
                return "Existing app data; refusing to overwrite it";
            }
            setupStarted = true;
            new AppStore(context).save(new JSONObject().put("contacts", new JSONArray().put(
                new JSONObject().put("key", peer).put("alias", "Alice"))));
            long now = System.currentTimeMillis();
            try (ConversationStore store = new ConversationStore(context)) {
                store.acceptCall(peer, callId, callId, now + 30_000, false, now);
                store.acceptCall(peer, cancelled, cancelled, now + 30_000, false, now);
                store.acceptCall(peer, cancelEvent, cancelled, now + 30_000, true, now);
            }
            Intent stale = new Intent(context, MainActivity.class)
                .setAction(CallNotifications.ACTION_OPEN_CALL)
                .putExtra(CallNotifications.EXTRA_PEER, peer)
                .putExtra(CallNotifications.EXTRA_CALL_ID, cancelled)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            activity = instrumentation.startActivitySync(stale);
            Activity screen = activity;
            if (!waitForText(instrumentation, screen, context.getString(R.string.call_alert_unavailable))) {
                return "Cancelled notification was not rejected";
            }
            notifications.show(peer, callId, "Alice", now + 30_000);
            List<StatusBarNotification> posted = CallNotificationSmoke.waitForCount(manager, channel, 1);
            if (posted.size() != 1) return "Call notification was not posted";
            posted.get(0).getNotification().contentIntent.send();
            if (!waitForText(instrumentation, screen, context.getString(R.string.selected_contact, "Alice"))
                    || !waitForText(instrumentation, screen, context.getString(R.string.call_could_not_connect))) {
                return "Notification did not open the correct call when offline";
            }
            java.lang.reflect.Field pending = MainActivity.class.getDeclaredField("pendingIncomingCall");
            pending.setAccessible(true);
            instrumentation.runOnMainSync(() -> {
                try {
                    pending.set(screen, ConversationStore.hex(callId));
                } catch (IllegalAccessException error) {
                    throw new AssertionError(error);
                }
            });
            byte[] wrongId = callId.clone();
            wrongId[1] = 1;
            sendEnded(context, peer, wrongId);
            if (!ConversationStore.hex(callId).equals(pending.get(screen))) {
                return "Unrelated cancellation ended a pending call";
            }
            sendEnded(context, peer, callId);
            if (!waitForText(instrumentation, screen, context.getString(R.string.call_peer_ended))
                    || pending.get(screen) != null) {
                return "Call cancellation did not dismiss the pending call";
            }
            java.lang.reflect.Field current = MainActivity.class.getDeclaredField("callId");
            java.lang.reflect.Field dialogField = MainActivity.class.getDeclaredField("incomingCallDialog");
            java.lang.reflect.Field connected = MainActivity.class.getDeclaredField("callConnected");
            current.setAccessible(true);
            dialogField.setAccessible(true);
            connected.setAccessible(true);
            instrumentation.runOnMainSync(() -> {
                try {
                    current.set(screen, ConversationStore.hex(callId));
                    AlertDialog dialog = new AlertDialog.Builder(screen).setMessage("Incoming call").create();
                    dialogField.set(screen, dialog);
                    dialog.show();
                } catch (IllegalAccessException error) {
                    throw new AssertionError(error);
                }
            });
            sendEnded(context, "34".repeat(32), callId);
            if (current.get(screen) == null) return "Another contact ended the call";
            sendEnded(context, peer, callId);
            if (current.get(screen) != null || dialogField.get(screen) != null) {
                return "Call cancellation did not dismiss the incoming dialog";
            }
            instrumentation.runOnMainSync(() -> {
                try {
                    current.set(screen, ConversationStore.hex(callId));
                    connected.setBoolean(screen, true);
                } catch (IllegalAccessException error) {
                    throw new AssertionError(error);
                }
            });
            sendEnded(context, peer, callId);
            if (current.get(screen) == null) return "Alert expiry ended an already connected call";

            java.lang.reflect.Field workerField = MainActivity.class.getDeclaredField("historyWorker");
            java.lang.reflect.Field statusField = MainActivity.class.getDeclaredField("callStatus");
            workerField.setAccessible(true);
            statusField.setAccessible(true);
            ExecutorService worker = (ExecutorService) workerField.get(null);
            TextView callStatus = (TextView) statusField.get(screen);
            CountDownLatch eventDelivered = new CountDownLatch(1);
            CountDownLatch lookupFinished = new CountDownLatch(1);
            instrumentation.runOnMainSync(() -> {
                try {
                    current.set(screen, null);
                    connected.setBoolean(screen, false);
                    callStatus.setText("Waiting for call validation");
                    Intent event = new Intent(CallListeningService.ACTION_CALL_ENDED)
                        .setPackage(context.getPackageName())
                        .putExtra(CallNotifications.EXTRA_PEER, peer)
                        .putExtra(CallNotifications.EXTRA_CALL_ID, callId);
                    context.sendOrderedBroadcast(event, CallListeningService.EVENT_PERMISSION, new BroadcastReceiver() {
                        @Override public void onReceive(Context unused, Intent intent) {
                            eventDelivered.countDown();
                        }
                    }, null, Activity.RESULT_OK, null, null);
                    Thread.sleep(250);
                    ((MainActivity) screen).onNewIntent(new Intent(context, MainActivity.class)
                        .setAction(CallNotifications.ACTION_OPEN_CALL)
                        .putExtra(CallNotifications.EXTRA_PEER, peer)
                        .putExtra(CallNotifications.EXTRA_CALL_ID, callId));
                    worker.execute(lookupFinished::countDown);
                    if (!lookupFinished.await(5, TimeUnit.SECONDS)) {
                        throw new AssertionError("Call validation timed out");
                    }
                } catch (IllegalAccessException | InterruptedException error) {
                    throw new AssertionError(error);
                }
            });
            if (!eventDelivered.await(5, TimeUnit.SECONDS)) return "Call cancellation event timed out";
            instrumentation.waitForIdleSync();
            if (!"Waiting for call validation".contentEquals(callStatus.getText())) {
                return "A stale lookup reopened a cancelled call";
            }
            String timeoutFailure = checkContactCallTimeout(instrumentation, screen, callStatus);
            if (timeoutFailure != null) return timeoutFailure;
            return "PASS: call navigation, cancellation races and contact-call timeout";
        } catch (Exception error) {
            return "Call navigation test failed: " + error;
        } finally {
            if (activity != null) {
                Activity finished = activity;
                instrumentation.runOnMainSync(finished::finish);
            }
            try {
                notifications.cancel(peer, callId);
            } catch (Exception error) {
                throw new AssertionError("Could not clean up notification", error);
            }
            manager.deleteNotificationChannel(channel);
            if (setupStarted) {
                context.deleteFile("settings.v1");
                context.deleteDatabase("conversations.v1.db");
                try {
                    KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
                    keys.load(null);
                    keys.deleteEntry("org.tabula.remus.settings.v1");
                    keys.deleteEntry("org.tabula.remus.conversations.v1");
                } catch (Exception error) {
                    throw new AssertionError("Could not clean up test keys", error);
                }
            }
        }
    }

    private static String checkContactCallTimeout(Instrumentation instrumentation, Activity screen,
            TextView callStatus) throws Exception {
        java.lang.reflect.Method wait = MainActivity.class.getDeclaredMethod("waitForContactCall");
        java.lang.reflect.Field pending = MainActivity.class.getDeclaredField("pendingContactCall");
        java.lang.reflect.Field hangup = MainActivity.class.getDeclaredField("hangupCall");
        wait.setAccessible(true);
        pending.setAccessible(true);
        hangup.setAccessible(true);
        Runnable start = () -> {
            try {
                wait.invoke(screen);
            } catch (ReflectiveOperationException error) {
                throw new AssertionError(error);
            }
        };
        instrumentation.runOnMainSync(start);
        long firstStarted = SystemClock.uptimeMillis();
        SystemClock.sleep(3000);
        instrumentation.runOnMainSync(() -> {
            try {
                if (!((Button) hangup.get(screen)).performClick()) {
                    throw new AssertionError("Could not cancel pending call");
                }
                wait.invoke(screen);
            } catch (ReflectiveOperationException error) {
                throw new AssertionError(error);
            }
        });
        long secondStarted = SystemClock.uptimeMillis();
        SystemClock.sleep(Math.max(0, firstStarted + 46_000 - SystemClock.uptimeMillis()));
        instrumentation.waitForIdleSync();
        if (!pending.getBoolean(screen)) return "An earlier timeout cancelled a newer call";
        SystemClock.sleep(Math.max(0, secondStarted + 46_000 - SystemClock.uptimeMillis()));
        instrumentation.waitForIdleSync();
        if (pending.getBoolean(screen)
                || !screen.getString(R.string.call_timeout).contentEquals(callStatus.getText())) {
            return "Waiting for a contact did not time out";
        }
        return null;
    }

    private static void sendEnded(Context context, String peer, byte[] id) throws Exception {
        CountDownLatch finished = new CountDownLatch(1);
        Intent event = new Intent(CallListeningService.ACTION_CALL_ENDED).setPackage(context.getPackageName())
            .putExtra(CallNotifications.EXTRA_PEER, peer)
            .putExtra(CallNotifications.EXTRA_CALL_ID, id);
        context.sendOrderedBroadcast(event, CallListeningService.EVENT_PERMISSION, new BroadcastReceiver() {
            @Override public void onReceive(Context unused, Intent intent) {
                finished.countDown();
            }
        }, null, Activity.RESULT_OK, null, null);
        if (!finished.await(5, TimeUnit.SECONDS)) throw new IllegalStateException("Call event timed out");
    }

    private static boolean waitForText(Instrumentation instrumentation, Activity activity, String text)
            throws InterruptedException {
        long deadline = System.currentTimeMillis() + 5000;
        while (System.currentTimeMillis() < deadline) {
            boolean[] found = {false};
            instrumentation.runOnMainSync(() -> found[0] = contains(activity.getWindow().getDecorView(), text));
            if (found[0]) return true;
            Thread.sleep(50);
        }
        return false;
    }

    private static boolean contains(View view, String text) {
        if (view instanceof TextView && text.contentEquals(((TextView) view).getText())) return true;
        if (view instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) view;
            for (int i = 0; i < group.getChildCount(); i++) {
                if (contains(group.getChildAt(i), text)) return true;
            }
        }
        return false;
    }

    private CallNavigationSmoke() {}
}
