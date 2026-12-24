package org.tabula.remus;

import android.app.Activity;
import android.app.Instrumentation;
import android.app.NotificationManager;
import android.content.Context;
import android.content.Intent;
import android.os.SystemClock;
import android.view.View;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.TextView;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.File;
import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.security.KeyStore;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;

final class CallHistoryUiSmoke {
    static String run(Instrumentation instrumentation) {
        Context context = instrumentation.getTargetContext();
        File settings = new File(context.getFilesDir(), "settings.v1");
        File identity = new File(context.getFilesDir(), "identity.v1");
        File conversations = context.getDatabasePath("conversations.v1.db");
        File calls = context.getDatabasePath("call-history.v1.db");
        Activity activity = null;
        boolean created = false;
        byte[] alertId = new byte[16];
        alertId[0] = 17;
        try {
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            if (settings.exists() || new File(settings.getPath() + ".bak").exists()
                    || new File(settings.getPath() + ".new").exists() || identity.exists()
                    || new File(identity.getPath() + ".bak").exists()
                    || new File(identity.getPath() + ".new").exists()
                    || ConversationStoreSmoke.databaseFilesExist(conversations)
                    || ConversationStoreSmoke.databaseFilesExist(calls)
                    || keys.containsAlias("org.tabula.remus.settings.v1")
                    || keys.containsAlias("org.tabula.remus.identity.v1")
                    || keys.containsAlias("org.tabula.remus.conversations.v1")
                    || keys.containsAlias("org.tabula.remus.call-history.v1")
                    || ((NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE))
                        .getNotificationChannel("remus-incoming-calls") != null) {
                return "Existing app data found; refusing to overwrite it";
            }
            created = true;
            String peer = "12".repeat(32);
            String expiringPeer = "34".repeat(32);
            new AppStore(context).save(new JSONObject()
                .put(CallListeningService.DELIVERY_ENABLED, false)
                .put("contacts", new JSONArray().put(new JSONObject().put("key", peer).put("alias", "Alice"))
                    .put(new JSONObject().put("key", expiringPeer).put("alias", "Bob"))));
            activity = instrumentation.startActivitySync(new Intent(context, MainActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            Activity screen = activity;
            Field serviceField = MainActivity.class.getDeclaredField("activeCallService");
            serviceField.setAccessible(true);
            AtomicReference<ActiveCallService> service = new AtomicReference<>();
            long deadline = SystemClock.uptimeMillis() + 10_000;
            while (service.get() == null && SystemClock.uptimeMillis() < deadline) {
                instrumentation.runOnMainSync(() -> {
                    try {
                        service.set((ActiveCallService) serviceField.get(screen));
                    } catch (IllegalAccessException error) {
                        throw new AssertionError(error);
                    }
                });
                if (service.get() == null) Thread.sleep(50);
            }
            if (service.get() == null) return "Active call service did not bind";
            Method record = ActiveCallService.class.getDeclaredMethod("recordCallHistory",
                String.class, String.class, boolean.class, boolean.class);
            record.setAccessible(true);
            record(instrumentation, service.get(), record, peer);
            flush();
            if (calls.exists()) return "Call history was saved without opt-in";
            CallNotifications notifications = new CallNotifications(context);
            notifications.show(peer, alertId, "Alice", System.currentTimeMillis() + 30_000);
            flush();
            if (calls.exists()) return "Incoming alert was saved without opt-in";
            notifications.cancel(peer, alertId);
            click(instrumentation, screen, context.getString(R.string.settings));
            click(instrumentation, screen, context.getString(R.string.call_history_enable));
            if (!new AppStore(context).load().getBoolean(CallHistoryStore.ENABLED)) return "Opt-in was not saved";
            record(instrumentation, service.get(), record, peer);
            flush();
            try (CallHistoryStore store = new CallHistoryStore(context)) {
                if (store.load(System.currentTimeMillis()).size() != 1) return "Opted-in call was not recorded";
                store.append(expiringPeer, System.currentTimeMillis() - CallHistoryStore.RETENTION_MS + 6000,
                    false, false);
            }
            click(instrumentation, screen, context.getString(R.string.calls_tab));
            waitForText(instrumentation, screen, "Alice");
            waitForText(instrumentation, screen, "Bob");
            waitForTextGone(instrumentation, screen, "Bob");
            try (CallHistoryStore store = new CallHistoryStore(context)) {
                if (store.load(System.currentTimeMillis()).size() != 1) return "Expired call was not removed";
            }
            long expires = System.currentTimeMillis() + 30_000;
            notifications.show(expiringPeer, alertId, "Bob", expires);
            notifications.show(expiringPeer, alertId, "Bob", expires);
            flush();
            waitForText(instrumentation, screen, "Bob");
            waitForContaining(instrumentation, screen, context.getString(R.string.call_history_ringing));
            CallHistoryEvents.stopped(context, expiringPeer, alertId);
            flush();
            waitForContaining(instrumentation, screen, context.getString(R.string.call_history_missed));
            try (CallHistoryStore store = new CallHistoryStore(context)) {
                if (store.load(System.currentTimeMillis()).size() != 2) return "Repeated alert was duplicated";
            }
            CallHistoryEvents.updateIncoming(context, expiringPeer, ConversationStore.hex(alertId), true);
            flush();
            waitForContaining(instrumentation, screen, context.getString(R.string.call_history_started));
            notifications.cancel(expiringPeer, alertId);
            byte[] timeoutId = new byte[16];
            timeoutId[0] = 18;
            notifications.show(expiringPeer, timeoutId, "Bob", System.currentTimeMillis() + 6000);
            flush();
            waitForContaining(instrumentation, screen, context.getString(R.string.call_history_ringing));
            waitForContaining(instrumentation, screen, context.getString(R.string.call_history_missed));
            notifications.cancel(expiringPeer, timeoutId);
            byte[] queuedId = new byte[16];
            queuedId[0] = 19;
            notifications.show(peer, queuedId, "Alice", System.currentTimeMillis() + 30_000);
            click(instrumentation, screen, context.getString(R.string.settings));
            click(instrumentation, screen, context.getString(R.string.call_history_disable));
            flush();
            if (new AppStore(context).load().getBoolean(CallHistoryStore.ENABLED)) return "Opt-out was not saved";
            try (CallHistoryStore store = new CallHistoryStore(context)) {
                if (!store.load(System.currentTimeMillis()).isEmpty()) return "Opt-out did not clear history";
            }
            record(instrumentation, service.get(), record, peer);
            notifications.show(peer, alertId, "Alice", System.currentTimeMillis() + 30_000);
            flush();
            try (CallHistoryStore store = new CallHistoryStore(context)) {
                if (!store.load(System.currentTimeMillis()).isEmpty()) return "Opted-out call was recorded";
            }
            notifications.cancel(peer, alertId);
            notifications.cancel(peer, queuedId);
            return "PASS: call history opt-in, display and opt-out";
        } catch (Exception | AssertionError error) {
            return "FAIL: call history UI: " + error;
        } finally {
            if (activity != null) {
                Activity finished = activity;
                instrumentation.runOnMainSync(finished::finish);
            }
            if (created) {
                context.stopService(new Intent(context, ActiveCallService.class));
                context.stopService(new Intent(context, CallListeningService.class));
                try {
                    flush();
                    if (settings.exists() && !context.deleteFile("settings.v1")) {
                        throw new AssertionError("Could not remove test settings");
                    }
                    if (identity.exists() && !context.deleteFile("identity.v1")) {
                        throw new AssertionError("Could not remove test identity");
                    }
                    if (conversations.exists() && !context.deleteDatabase("conversations.v1.db")) {
                        throw new AssertionError("Could not remove test conversations");
                    }
                    if (calls.exists() && !context.deleteDatabase("call-history.v1.db")) {
                        throw new AssertionError("Could not remove test call history");
                    }
                    KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
                    keys.load(null);
                    keys.deleteEntry("org.tabula.remus.settings.v1");
                    keys.deleteEntry("org.tabula.remus.identity.v1");
                    keys.deleteEntry("org.tabula.remus.conversations.v1");
                    keys.deleteEntry("org.tabula.remus.call-history.v1");
                    ((NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE))
                        .deleteNotificationChannel("remus-incoming-calls");
                } catch (Exception error) {
                    throw new AssertionError("Could not clean up call history UI test", error);
                }
            }
        }
    }

    private static void record(Instrumentation instrumentation, ActiveCallService service, Method method, String peer) {
        instrumentation.runOnMainSync(() -> {
            try {
                method.invoke(service, peer, "01".repeat(16), true, true);
            } catch (ReflectiveOperationException error) {
                throw new AssertionError(error);
            }
        });
    }

    private static void flush() throws Exception {
        ConversationStore.HISTORY_WORKER.submit(() -> {}).get(10, TimeUnit.SECONDS);
    }

    private static void click(Instrumentation instrumentation, Activity activity, String text) {
        instrumentation.runOnMainSync(() -> {
            TextView found = findText(activity.getWindow().getDecorView(), text);
            if (!(found instanceof Button) || !found.performClick()) {
                throw new AssertionError("Button unavailable: " + text);
            }
        });
        instrumentation.waitForIdleSync();
    }

    private static void waitForText(Instrumentation instrumentation, Activity activity, String text)
            throws InterruptedException {
        long deadline = SystemClock.uptimeMillis() + 10_000;
        while (SystemClock.uptimeMillis() < deadline) {
            AtomicReference<TextView> found = new AtomicReference<>();
            instrumentation.runOnMainSync(() -> found.set(findText(activity.getWindow().getDecorView(), text)));
            if (found.get() != null) return;
            Thread.sleep(50);
        }
        throw new AssertionError("Call history entry was not displayed");
    }

    private static void waitForTextGone(Instrumentation instrumentation, Activity activity, String text)
            throws InterruptedException {
        long deadline = SystemClock.uptimeMillis() + 10_000;
        while (SystemClock.uptimeMillis() < deadline) {
            AtomicReference<TextView> found = new AtomicReference<>();
            instrumentation.runOnMainSync(() -> found.set(findText(activity.getWindow().getDecorView(), text)));
            if (found.get() == null) return;
            Thread.sleep(50);
        }
        throw new AssertionError("Expired call history entry remained visible");
    }

    private static void waitForContaining(Instrumentation instrumentation, Activity activity, String text)
            throws InterruptedException {
        long deadline = SystemClock.uptimeMillis() + 10_000;
        while (SystemClock.uptimeMillis() < deadline) {
            AtomicReference<TextView> found = new AtomicReference<>();
            instrumentation.runOnMainSync(() -> found.set(findContaining(activity.getWindow().getDecorView(), text)));
            if (found.get() != null) return;
            Thread.sleep(50);
        }
        throw new AssertionError("Call history state was not displayed: " + text);
    }

    private static TextView findContaining(View view, String text) {
        if (view instanceof TextView && view.isShown() && ((TextView) view).getText().toString().contains(text)) {
            return (TextView) view;
        }
        if (view instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) view;
            for (int i = 0; i < group.getChildCount(); i++) {
                TextView found = findContaining(group.getChildAt(i), text);
                if (found != null) return found;
            }
        }
        return null;
    }

    private static TextView findText(View view, String text) {
        if (view instanceof TextView && view.isShown() && text.contentEquals(((TextView) view).getText())) {
            return (TextView) view;
        }
        if (view instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) view;
            for (int i = 0; i < group.getChildCount(); i++) {
                TextView found = findText(group.getChildAt(i), text);
                if (found != null) return found;
            }
        }
        return null;
    }

    private CallHistoryUiSmoke() {}
}
