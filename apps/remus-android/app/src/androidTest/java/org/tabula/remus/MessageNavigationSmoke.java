package org.tabula.remus;

import android.app.Activity;
import android.app.Instrumentation;
import android.app.NotificationManager;
import android.content.Context;
import android.content.Intent;
import android.net.ConnectivityManager;
import android.os.SystemClock;
import android.service.notification.StatusBarNotification;
import android.widget.TextView;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.File;
import java.security.KeyStore;
import java.util.List;
import java.util.UUID;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.TimeUnit;

final class MessageNavigationSmoke {
    static String run(Instrumentation instrumentation) {
        Context context = instrumentation.getTargetContext();
        NotificationManager manager = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
        String channel = "remus-test-message-navigation-" + UUID.randomUUID();
        MessageNotifications notifications = new MessageNotifications(context, channel);
        String alice = "12".repeat(32);
        String bob = "34".repeat(32);
        Activity activity = null;
        boolean setup = false;
        long aliceId = 0;
        long bobId = 0;
        try {
            if (((ConnectivityManager) context.getSystemService(Context.CONNECTIVITY_SERVICE))
                    .getActiveNetwork() != null) return "Test requires an isolated offline emulator";
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            if (new File(context.getFilesDir(), "settings.v1").exists()
                    || new File(context.getFilesDir(), "identity.v1").exists()
                    || ConversationStoreSmoke.databaseFilesExist(context.getDatabasePath("conversations.v1.db"))
                    || keys.containsAlias("org.tabula.remus.settings.v1")
                    || keys.containsAlias("org.tabula.remus.identity.v1")
                    || keys.containsAlias("org.tabula.remus.conversations.v1")) {
                return "Existing app data; refusing to overwrite it";
            }
            setup = true;
            new AppStore(context).save(new JSONObject().put("contacts", new JSONArray()
                .put(new JSONObject().put("key", alice).put("alias", "Alice"))
                .put(new JSONObject().put("key", bob).put("alias", "Bob"))));
            byte[] ciphertext = new byte[120];
            byte[] id = new byte[16];
            byte[] receipt = new byte[16];
            receipt[0] = 1;
            try (ConversationStore store = new ConversationStore(context)) {
                store.acceptMessage(alice, id, "Alice message", receipt, 1, ciphertext);
                aliceId = store.nextNotification(alice).id;
                id[0] = 2;
                receipt[0] = 3;
                store.acceptMessage(bob, id, "Bob message", receipt, 1, ciphertext);
                bobId = store.nextNotification(bob).id;
                store.append(alice, true, "Own message");
                if (store.hasIncomingMessage(bob, aliceId) || store.hasIncomingMessage(alice, bobId)) {
                    return "Message lookup matched the wrong contact";
                }
                if (store.hasIncomingMessage(alice, store.latest(alice).id)) {
                    return "Outgoing message was accepted as an incoming alert";
                }
            }
            Intent initial = new Intent(context, MainActivity.class)
                .setAction(MessageNotifications.ACTION_OPEN_MESSAGE)
                .putExtra(MessageNotifications.EXTRA_PEER, alice)
                .putExtra(MessageNotifications.EXTRA_MESSAGE_ID, aliceId)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            activity = instrumentation.startActivitySync(initial);
            Activity screen = activity;
            if (!waitFor(instrumentation, screen, "transcript", "Alice message")) {
                java.lang.reflect.Field field = MainActivity.class.getDeclaredField("status");
                field.setAccessible(true);
                return "Cold-start message notification did not open the saved conversation: "
                    + ((TextView) field.get(screen)).getText();
            }
            ConversationStore.HISTORY_WORKER.submit(() -> {}).get(10, TimeUnit.SECONDS);
            try (ConversationStore store = new ConversationStore(context)) {
                boolean aliceRead = store.pendingOutbox().stream().anyMatch(
                    item -> item.type == OfflinePayload.READ && item.recipient.equals(alice));
                boolean bobRead = store.pendingOutbox().stream().anyMatch(
                    item -> item.type == OfflinePayload.READ && item.recipient.equals(bob));
                if (!aliceRead || bobRead) return "Read receipt was not limited to the opened conversation";
            }
            notifications.show(bob, bobId);
            List<StatusBarNotification> shown = CallNotificationSmoke.waitForCount(manager, channel, 1);
            if (shown.size() != 1) return "Message notification was not shown";
            shown.get(0).getNotification().contentIntent.send();
            if (!waitFor(instrumentation, screen, "transcript", "Bob message")) {
                return "Notification tap did not open the correct conversation";
            }
            ConversationStore.HISTORY_WORKER.submit(() -> {}).get(10, TimeUnit.SECONDS);
            try (ConversationStore store = new ConversationStore(context)) {
                if (store.pendingOutbox().stream().noneMatch(
                        item -> item.type == OfflinePayload.READ && item.recipient.equals(bob))) {
                    return "Opening Bob's conversation did not queue a read receipt";
                }
            }
            notifications.cancel(bobId);
            java.lang.reflect.Field defaultSend = MainActivity.class.getDeclaredField("send");
            java.lang.reflect.Field defaultToggle = MainActivity.class.getDeclaredField("deliveryToggle");
            java.lang.reflect.Field warning = MainActivity.class.getDeclaredField("deliveryWarning");
            defaultSend.setAccessible(true);
            defaultToggle.setAccessible(true);
            warning.setAccessible(true);
            boolean[] defaultReady = {false};
            instrumentation.runOnMainSync(() -> {
                try {
                    defaultReady[0] = ((android.widget.Button) defaultSend.get(screen)).isEnabled()
                        && ((android.view.View) warning.get(screen)).getVisibility() == android.view.View.VISIBLE
                        && context.getString(R.string.delivery_disable)
                            .contentEquals(((android.widget.Button) defaultToggle.get(screen)).getText());
                    ((android.widget.Button) defaultToggle.get(screen)).performClick();
                } catch (IllegalAccessException error) {
                    throw new AssertionError(error);
                }
            });
            if (!defaultReady[0] || new AppStore(context).load().getBoolean(CallListeningService.DELIVERY_ENABLED)) {
                return "Default offline send or explicit opt-out did not work";
            }
            byte[] queuedId = new byte[16];
            queuedId[0] = 4;
            try (ConversationStore store = new ConversationStore(context)) {
                store.queueMessage(bob, queuedId, System.currentTimeMillis(), ciphertext, "queued for Bob");
            }
            BackgroundDeliveryListener listener = new BackgroundDeliveryListener(context, new Object(),
                new BackgroundDeliveryListener.State() {
                    @Override public boolean running() { return true; }
                    @Override public boolean notificationsAvailable() { return true; }
                    @Override public java.util.Map<String, String> contacts() { return java.util.Map.of(bob, "Bob"); }
                }, java.util.Map.of(bob, "Bob"), new CallNotifications(context), notifications);
            listener.onReceipt(bob);
            if (!waitFor(instrumentation, screen, "transcript", context.getString(R.string.message_queued))) {
                return "Open conversation did not show queued delivery";
            }
            byte[] confirmation = new byte[16];
            confirmation[0] = 5;
            try (ConversationStore store = new ConversationStore(context)) {
                store.acceptReceipt(bob, confirmation, queuedId);
            }
            listener.onReceipt(bob);
            if (!waitFor(instrumentation, screen, "transcript", context.getString(R.string.message_delivered))) {
                return "Receipt did not refresh delivery state in the open conversation";
            }
            byte[] expiringId = new byte[16];
            expiringId[0] = 88;
            try (ConversationStore store = new ConversationStore(context)) {
                store.queueMessage(bob, expiringId, System.currentTimeMillis() - 86_400_000L + 3000,
                    ciphertext, "expiring message");
            }
            listener.onReceipt(bob);
            if (!waitFor(instrumentation, screen, "transcript", "expiring message")
                    || !waitFor(instrumentation, screen, "transcript", context.getString(R.string.message_expired))) {
                return "Open conversation did not show the 24-hour expiry";
            }
            java.lang.reflect.Field currentCall = MainActivity.class.getDeclaredField("callId");
            currentCall.setAccessible(true);
            instrumentation.runOnMainSync(() -> {
                try {
                    currentCall.set(screen, "test-active-call");
                } catch (IllegalAccessException error) {
                    throw new AssertionError(error);
                }
            });
            Intent duringCall = new Intent(context, MainActivity.class)
                .setAction(MessageNotifications.ACTION_OPEN_MESSAGE)
                .putExtra(MessageNotifications.EXTRA_PEER, alice)
                .putExtra(MessageNotifications.EXTRA_MESSAGE_ID, aliceId);
            instrumentation.runOnMainSync(() -> ((MainActivity) screen).onNewIntent(duringCall));
            if (!waitFor(instrumentation, screen, "status", context.getString(R.string.message_alert_call_active))
                    || !"test-active-call".equals(currentCall.get(screen))
                    || !waitFor(instrumentation, screen, "transcript", "Bob message")) {
                return "Notification switched conversations during an active call";
            }
            instrumentation.runOnMainSync(() -> {
                try {
                    currentCall.set(screen, null);
                } catch (IllegalAccessException error) {
                    throw new AssertionError(error);
                }
            });
            Intent invalid = new Intent(context, MainActivity.class)
                .setAction(MessageNotifications.ACTION_OPEN_MESSAGE)
                .putExtra(MessageNotifications.EXTRA_PEER, alice)
                .putExtra(MessageNotifications.EXTRA_MESSAGE_ID, bobId);
            instrumentation.runOnMainSync(() -> ((MainActivity) screen).onNewIntent(invalid));
            if (!waitFor(instrumentation, screen, "status", context.getString(R.string.message_alert_unavailable))
                    || !waitFor(instrumentation, screen, "transcript", "Bob message")) {
                return "Mismatched notification was not rejected";
            }
            try (ConversationStore store = new ConversationStore(context)) {
                for (int i = 0; i < 50; i++) store.append(bob, true, "newer " + i);
            }
            listener.onReceipt(bob);
            if (!waitFor(instrumentation, screen, "transcript", "newer 49")) {
                return "Conversation did not refresh after new history";
            }
            java.lang.reflect.Field olderButton = MainActivity.class.getDeclaredField("olderMessages");
            olderButton.setAccessible(true);
            instrumentation.runOnMainSync(() -> {
                try {
                    ((android.widget.Button) olderButton.get(screen)).performClick();
                } catch (IllegalAccessException error) {
                    throw new AssertionError(error);
                }
            });
            if (!waitFor(instrumentation, screen, "transcript", "Bob message")) {
                return "Could not open older conversation history";
            }
            listener.onReceipt(bob);
            instrumentation.waitForIdleSync();
            ConversationStore.HISTORY_WORKER.submit(() -> {}).get(10, TimeUnit.SECONDS);
            instrumentation.waitForIdleSync();
            if (!waitFor(instrumentation, screen, "transcript", "Bob message")) {
                return "Delivery update unexpectedly switched away from older history";
            }
            java.lang.reflect.Field toggleField = MainActivity.class.getDeclaredField("deliveryToggle");
            java.lang.reflect.Field sendField = MainActivity.class.getDeclaredField("send");
            java.lang.reflect.Field messageField = MainActivity.class.getDeclaredField("message");
            toggleField.setAccessible(true);
            sendField.setAccessible(true);
            messageField.setAccessible(true);
            instrumentation.runOnMainSync(() -> {
                try {
                    ((android.widget.Button) toggleField.get(screen)).performClick();
                    ((MainActivity) screen).deliveryDialog.getButton(android.app.AlertDialog.BUTTON_NEGATIVE).performClick();
                } catch (IllegalAccessException error) {
                    throw new AssertionError(error);
                }
            });
            if (new AppStore(context).load().optBoolean(CallListeningService.DELIVERY_ENABLED, false)) {
                return "Declining experimental delivery unexpectedly enabled it";
            }
            boolean[] sendEnabled = {false};
            instrumentation.runOnMainSync(() -> {
                try {
                    ((android.widget.Button) toggleField.get(screen)).performClick();
                    ((MainActivity) screen).deliveryDialog.getButton(android.app.AlertDialog.BUTTON_POSITIVE).performClick();
                } catch (IllegalAccessException error) {
                    throw new AssertionError(error);
                }
            });
            instrumentation.waitForIdleSync();
            instrumentation.runOnMainSync(() -> {
                try {
                    ((android.widget.EditText) messageField.get(screen)).setText("queued from UI");
                    sendEnabled[0] = ((android.widget.Button) sendField.get(screen)).isEnabled();
                    if (sendEnabled[0]) ((android.widget.Button) sendField.get(screen)).performClick();
                } catch (IllegalAccessException error) {
                    throw new AssertionError(error);
                }
            });
            if (!sendEnabled[0]) {
                java.lang.reflect.Field deliveryStatus = MainActivity.class.getDeclaredField("deliveryStatus");
                deliveryStatus.setAccessible(true);
                return "Offline send is disabled after opt-in: " + ((TextView) deliveryStatus.get(screen)).getText();
            }
            if (!new AppStore(context).load().getBoolean(CallListeningService.DELIVERY_ENABLED)
                    || !waitFor(instrumentation, screen, "transcript", "queued from UI")
                    || !waitFor(instrumentation, screen, "transcript", context.getString(R.string.message_queued))) {
                return "Offline UI send was not saved and shown as queued";
            }
            try (ConversationStore store = new ConversationStore(context)) {
                java.util.List<ConversationStore.Outgoing> pending = store.pendingOutbox();
                if (pending.stream().noneMatch(item -> item.type == OfflinePayload.MESSAGE
                        && item.recipient.equals(bob))) {
                    return "Offline UI send did not enter the encrypted outbox";
                }
            }
            instrumentation.runOnMainSync(() -> {
                try {
                    ((android.widget.Button) toggleField.get(screen)).performClick();
                } catch (IllegalAccessException error) {
                    throw new AssertionError(error);
                }
            });
            if (new AppStore(context).load().getBoolean(CallListeningService.DELIVERY_ENABLED)) {
                return "Disabling experimental delivery was not persisted";
            }
            instrumentation.runOnMainSync(() -> screen.startForegroundService(
                new Intent(context, CallListeningService.class).setAction(CallListeningService.ACTION_SYNC_MESSAGES)));
            Thread.sleep(1000);
            android.app.ActivityManager activityManager =
                (android.app.ActivityManager) context.getSystemService(Context.ACTIVITY_SERVICE);
            for (android.app.ActivityManager.RunningServiceInfo running
                    : activityManager.getRunningServices(Integer.MAX_VALUE)) {
                if (CallListeningService.class.getName().equals(running.service.getClassName())) {
                    return "Background listener ran without persisted consent";
                }
            }
            return "PASS: notification navigation, default offline queue and persistent opt-out";
        } catch (Exception error) {
            return "Message navigation test failed: " + error;
        } finally {
            context.stopService(new Intent(context, CallListeningService.class));
            if (activity != null) {
                Activity finished = activity;
                instrumentation.runOnMainSync(finished::finish);
            }
            try {
                if (aliceId > 0) notifications.cancel(aliceId);
                if (bobId > 0) notifications.cancel(bobId);
                manager.deleteNotificationChannel(channel);
                manager.deleteNotificationChannel("remus-call-listening");
                if (setup) {
                    java.lang.reflect.Field worker = MainActivity.class.getDeclaredField("historyWorker");
                    worker.setAccessible(true);
                    ((ExecutorService) worker.get(null)).submit(() -> {}).get(10, TimeUnit.SECONDS);
                    context.deleteFile("settings.v1");
                    context.deleteFile("identity.v1");
                    context.deleteDatabase("conversations.v1.db");
                    KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
                    keys.load(null);
                    keys.deleteEntry("org.tabula.remus.settings.v1");
                    keys.deleteEntry("org.tabula.remus.identity.v1");
                    keys.deleteEntry("org.tabula.remus.conversations.v1");
                }
            } catch (Exception error) {
                throw new AssertionError("Could not clean up navigation test", error);
            }
        }
    }

    private static boolean waitFor(Instrumentation instrumentation, Activity activity, String field, String text)
            throws Exception {
        java.lang.reflect.Field view = MainActivity.class.getDeclaredField(field);
        view.setAccessible(true);
        long deadline = SystemClock.uptimeMillis() + 10_000;
        boolean[] found = {false};
        while (!found[0] && SystemClock.uptimeMillis() < deadline) {
            instrumentation.runOnMainSync(() -> {
                try {
                    found[0] = ((TextView) view.get(activity)).getText().toString().contains(text);
                } catch (IllegalAccessException error) {
                    throw new AssertionError(error);
                }
            });
            if (!found[0]) Thread.sleep(50);
        }
        return found[0];
    }

    private MessageNavigationSmoke() {}
}
