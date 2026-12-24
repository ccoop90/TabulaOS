package org.tabula.remus;

import android.app.Activity;
import android.app.ActivityManager;
import android.app.Instrumentation;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.content.Context;
import android.content.Intent;
import android.net.ConnectivityManager;
import android.service.notification.StatusBarNotification;
import android.view.KeyEvent;
import android.widget.Button;

import java.io.File;
import java.security.KeyStore;

final class CallListeningServiceSmoke {
    static String runPreferences(Instrumentation instrumentation) {
        Context context = instrumentation.getTargetContext();
        NotificationManager notifications = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
        Activity activity = null;
        boolean started = false;
        try {
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            if (new File(context.getFilesDir(), "identity.v1").exists()
                    || new File(context.getFilesDir(), "settings.v1").exists()
                    || keys.containsAlias("org.tabula.remus.identity.v1")
                    || keys.containsAlias("org.tabula.remus.settings.v1")
                    || ConversationStoreSmoke.databaseFilesExist(context.getDatabasePath("conversations.v1.db"))) {
                return "Existing app data; refusing to overwrite it";
            }
            if (!notifications.areNotificationsEnabled()) return "Test requires notification permission";
            started = true;
            new AppStore(context).save(new org.json.JSONObject()
                .put(CallListeningService.DELIVERY_ENABLED, false));
            activity = instrumentation.startActivitySync(new Intent(context, MainActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            Activity screen = activity;
            instrumentation.runOnMainSync(() -> screen.startForegroundService(
                new Intent(context, CallListeningService.class)));
            Thread.sleep(1000);
            if (running(context)) return "Existing delivery opt-out unexpectedly enabled call listening";
            java.lang.reflect.Field calls = MainActivity.class.getDeclaredField("callListeningToggle");
            java.lang.reflect.Field messages = MainActivity.class.getDeclaredField("deliveryToggle");
            java.lang.reflect.Method enableMessages = MainActivity.class.getDeclaredMethod("enableDelivery");
            calls.setAccessible(true);
            messages.setAccessible(true);
            enableMessages.setAccessible(true);
            instrumentation.runOnMainSync(() -> {
                try {
                    ((Button) calls.get(screen)).performClick();
                } catch (IllegalAccessException error) {
                    throw new AssertionError(error);
                }
            });
            if (!waitForTitle(notifications, context.getString(R.string.call_listener_title))) {
                return "Enabling calls did not start call-only listening";
            }
            org.json.JSONObject settings = new AppStore(context).load();
            if (settings.getBoolean(CallListeningService.DELIVERY_ENABLED)
                    || !settings.getBoolean(CallListeningService.CALLS_WITHOUT_MESSAGES)) {
                return "Enabling calls changed the background-message preference";
            }
            instrumentation.runOnMainSync(() -> {
                try {
                    enableMessages.invoke(screen);
                } catch (ReflectiveOperationException error) {
                    throw new AssertionError(error);
                }
            });
            if (!waitForTitle(notifications, context.getString(R.string.delivery_listener_title))) {
                return "Listener did not switch to message-and-call mode";
            }
            instrumentation.runOnMainSync(() -> {
                try {
                    ((Button) messages.get(screen)).performClick();
                } catch (IllegalAccessException error) {
                    throw new AssertionError(error);
                }
            });
            if (!waitForTitle(notifications, context.getString(R.string.call_listener_title))) {
                return "Listener did not return to call-only mode";
            }
            instrumentation.runOnMainSync(() -> {
                try {
                    ((Button) calls.get(screen)).performClick();
                } catch (IllegalAccessException error) {
                    throw new AssertionError(error);
                }
            });
            long deadline = System.currentTimeMillis() + 5000;
            while (running(context) && System.currentTimeMillis() < deadline) Thread.sleep(50);
            settings = new AppStore(context).load();
            if (running(context) || settings.getBoolean(CallListeningService.DELIVERY_ENABLED)
                    || settings.getBoolean(CallListeningService.CALLS_WITHOUT_MESSAGES)) {
                return "Disabling call listening did not stop the listener";
            }
            return "PASS: call-only consent preserves message opt-out and switches listener modes";
        } catch (Exception error) {
            return "Call listening preferences test failed: " + error;
        } finally {
            context.stopService(new Intent(context, CallListeningService.class));
            if (activity != null) {
                Activity finished = activity;
                instrumentation.runOnMainSync(finished::finish);
                instrumentation.waitForIdleSync();
            }
            notifications.deleteNotificationChannel("remus-call-listening");
            notifications.cancel(3);
            if (started) {
                context.deleteFile("identity.v1");
                context.deleteFile("settings.v1");
                try {
                    KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
                    keys.load(null);
                    keys.deleteEntry("org.tabula.remus.identity.v1");
                    keys.deleteEntry("org.tabula.remus.settings.v1");
                } catch (Exception error) {
                    throw new AssertionError("Could not clean up test identity", error);
                }
            }
        }
    }

    private static boolean waitForTitle(NotificationManager manager, String expected) throws InterruptedException {
        long deadline = System.currentTimeMillis() + 8000;
        while (System.currentTimeMillis() < deadline) {
            Notification shown = findNotification(manager);
            if (shown != null && expected.contentEquals(shown.extras.getCharSequence(Notification.EXTRA_TITLE))) {
                return true;
            }
            Thread.sleep(50);
        }
        return false;
    }

    static String prepareRestart(Instrumentation instrumentation) {
        Context context = instrumentation.getTargetContext();
        NotificationManager notifications = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
        Activity activity = null;
        try {
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            if (new File(context.getFilesDir(), "identity.v1").exists()
                    || new File(context.getFilesDir(), "settings.v1").exists()
                    || keys.containsAlias("org.tabula.remus.identity.v1")
                    || keys.containsAlias("org.tabula.remus.settings.v1")
                    || ConversationStoreSmoke.databaseFilesExist(context.getDatabasePath("conversations.v1.db"))) {
                return "Existing app data; refusing to overwrite it";
            }
            if (((ConnectivityManager) context.getSystemService(Context.CONNECTIVITY_SERVICE))
                    .getActiveNetwork() != null || !notifications.areNotificationsEnabled()) {
                return "Restart test requires an offline emulator with notifications enabled";
            }
            activity = instrumentation.startActivitySync(new Intent(context, MainActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            new AppStore(context).save(new org.json.JSONObject()
                .put(CallListeningService.DELIVERY_ENABLED, true));
            Activity screen = activity;
            instrumentation.runOnMainSync(() -> screen.startForegroundService(
                new Intent(context, CallListeningService.class).setAction(CallListeningService.ACTION_SYNC_MESSAGES)));
            if (!waitForStatus(notifications, context.getString(R.string.delivery_listener_error)) || !running(context)) {
                return "Could not start delivery listener for restart test";
            }
            return "PASS: delivery listener prepared for process restart";
        } catch (Exception error) {
            return "Could not prepare listener restart test: " + error;
        } finally {
            if (activity != null) {
                Activity finished = activity;
                instrumentation.runOnMainSync(finished::finish);
            }
        }
    }

    static String run(Instrumentation instrumentation, boolean denied, boolean timeout, boolean blockChannel,
            boolean includeMessages) {
        Context context = instrumentation.getTargetContext();
        NotificationManager notifications = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
        Activity activity = null;
        boolean setupStarted = false;
        Intent service = new Intent(context, CallListeningService.class);
        if (includeMessages) service.setAction(CallListeningService.ACTION_SYNC_MESSAGES);
        try {
            ConnectivityManager network = (ConnectivityManager) context.getSystemService(Context.CONNECTIVITY_SERVICE);
            if (network.getActiveNetwork() != null) return "Test requires an isolated offline emulator";
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            if (new File(context.getFilesDir(), "identity.v1").exists()
                    || keys.containsAlias("org.tabula.remus.identity.v1")
                    || new File(context.getFilesDir(), "settings.v1").exists()
                    || ConversationStoreSmoke.databaseFilesExist(context.getDatabasePath("conversations.v1.db"))) {
                return "Existing app data; refusing to overwrite it";
            }
            if (notifications.areNotificationsEnabled() == denied) {
                return "Notification permission does not match test mode";
            }
            setupStarted = true;
            if (!includeMessages) {
                new AppStore(context).save(new org.json.JSONObject()
                    .put(CallListeningService.DELIVERY_ENABLED, false)
                    .put(CallListeningService.CALLS_WITHOUT_MESSAGES, true));
            }
            activity = instrumentation.startActivitySync(new Intent(context, MainActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            Activity screen = activity;
            instrumentation.runOnMainSync(() -> screen.startForegroundService(service));
            if (denied) {
                Thread.sleep(1000);
                if (running(context) || findNotification(notifications) != null) {
                    return "Listener started without notification permission";
                }
                if (includeMessages && !new AppStore(context).load()
                        .optBoolean(MainActivity.DELIVERY_NOTIFICATION_ASKED, false)) {
                    return "Default delivery did not request notification permission";
                }
                return "PASS: listener refuses to run without notification permission";
            }
            if (!waitForStatus(notifications, context.getString(includeMessages
                    ? R.string.delivery_listener_error : R.string.call_listener_error))) {
                return "Offline listener did not report its failure";
            }
            instrumentation.sendKeyDownUpSync(KeyEvent.KEYCODE_HOME);
            if (blockChannel) {
                notifications.createNotificationChannel(new NotificationChannel("remus-call-listening",
                    context.getString(R.string.call_listener_channel), NotificationManager.IMPORTANCE_NONE));
                if (notifications.getNotificationChannel("remus-call-listening").getImportance()
                        != NotificationManager.IMPORTANCE_NONE) {
                    return "Could not disable the listener notification channel";
                }
                long deadline = System.currentTimeMillis() + 20000;
                while (System.currentTimeMillis() < deadline && running(context)) Thread.sleep(100);
                if (running(context)) return "Listener continued after its notification channel was disabled";
                return "PASS: listener stops if its notification channel is disabled";
            }
            if (timeout) {
                long deadline = System.currentTimeMillis() + 15000;
                while (System.currentTimeMillis() < deadline
                        && (!hasStatus(notifications, context.getString(R.string.call_listener_timeout)) || running(context))) {
                    Thread.sleep(50);
                }
                if (!hasStatus(notifications, context.getString(R.string.call_listener_timeout)) || running(context)) {
                    return "Listener did not stop and report its Android timeout";
                }
                return "PASS: listener stops and reports the Android foreground-service timeout";
            }
            Thread.sleep(500);
            Notification shown = findNotification(notifications);
            if (!running(context) || shown == null || (shown.flags & Notification.FLAG_ONGOING_EVENT) == 0) {
                return "Listener did not remain visible after leaving the app";
            }
            if (includeMessages && !context.getString(R.string.delivery_listener_title)
                    .contentEquals(shown.extras.getCharSequence(Notification.EXTRA_TITLE))) {
                return "Message-and-call listener did not identify its delivery mode";
            }
            context.stopService(service);
            long deadline = System.currentTimeMillis() + 5000;
            while (System.currentTimeMillis() < deadline && (running(context) || findNotification(notifications) != null)) {
                Thread.sleep(50);
            }
            if (running(context) || findNotification(notifications) != null) return "Listener did not stop";
            return "PASS: offline listener reports failure, remains visible in background, and stops";
        } catch (Exception error) {
            return "Call listening service test failed: " + error;
        } finally {
            context.stopService(service);
            if (activity != null) {
                Activity finished = activity;
                instrumentation.runOnMainSync(finished::finish);
            }
            notifications.deleteNotificationChannel("remus-call-listening");
            notifications.cancel(3);
            if (setupStarted) {
                context.deleteFile("identity.v1");
                context.deleteFile("settings.v1");
                try {
                    KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
                    keys.load(null);
                    keys.deleteEntry("org.tabula.remus.identity.v1");
                    keys.deleteEntry("org.tabula.remus.settings.v1");
                } catch (Exception error) {
                    throw new AssertionError("Could not clean up test identity", error);
                }
            }
        }
    }

    private static boolean running(Context context) {
        ActivityManager manager = (ActivityManager) context.getSystemService(Context.ACTIVITY_SERVICE);
        for (ActivityManager.RunningServiceInfo service : manager.getRunningServices(Integer.MAX_VALUE)) {
            if (CallListeningService.class.getName().equals(service.service.getClassName())) return true;
        }
        return false;
    }

    private static Notification findNotification(NotificationManager manager) {
        for (StatusBarNotification item : manager.getActiveNotifications()) {
            if ("remus-call-listening".equals(item.getNotification().getChannelId())) return item.getNotification();
        }
        return null;
    }

    static boolean waitForStatus(NotificationManager manager, String expected) throws InterruptedException {
        long deadline = System.currentTimeMillis() + 8000;
        while (System.currentTimeMillis() < deadline) {
            if (hasStatus(manager, expected)) return true;
            Thread.sleep(50);
        }
        return false;
    }

    private static boolean hasStatus(NotificationManager manager, String expected) {
        for (StatusBarNotification item : manager.getActiveNotifications()) {
            Notification notification = item.getNotification();
            if ("remus-call-listening".equals(notification.getChannelId())
                    && expected.contentEquals(notification.extras.getCharSequence(Notification.EXTRA_TEXT, ""))) {
                return true;
            }
        }
        return false;
    }

    private CallListeningServiceSmoke() {}
}
