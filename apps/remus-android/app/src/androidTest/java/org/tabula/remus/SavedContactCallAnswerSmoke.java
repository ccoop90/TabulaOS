package org.tabula.remus;

import android.app.Activity;
import android.app.Instrumentation;
import android.app.NotificationManager;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.ServiceConnection;
import android.os.IBinder;
import android.os.SystemClock;
import android.service.notification.StatusBarNotification;
import android.util.Log;

import org.json.JSONArray;
import org.json.JSONObject;

import java.lang.reflect.Method;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;
import javax.net.ssl.SSLSocketFactory;

final class SavedContactCallAnswerSmoke {
    static String run(Instrumentation instrumentation, String host, int port, String certificate,
            String alias, boolean caller) {
        Context context = instrumentation.getTargetContext();
        Activity activity = null;
        AtomicReference<ActiveCallService> active = new AtomicReference<>();
        CountDownLatch bound = new CountDownLatch(1);
        ServiceConnection binding = new ServiceConnection() {
            @Override public void onServiceConnected(ComponentName name, IBinder binder) {
                active.set(((ActiveCallService.LocalBinder) binder).service());
                bound.countDown();
            }
            @Override public void onServiceDisconnected(ComponentName name) { active.set(null); }
        };
        boolean[] registered = {false};
        CallListeningService.CallTransportFactory original = CallListeningService.callTransportFactory;
        try {
            JSONObject settings = new AppStore(context).load();
            JSONArray contacts = settings.getJSONArray("contacts");
            String found = null;
            for (int i = 0; i < contacts.length(); i++) {
                JSONObject contact = contacts.getJSONObject(i);
                if (alias.equals(contact.getString("alias"))) {
                    if (found != null) return "Test contact alias is ambiguous";
                    found = contact.getString("key");
                }
            }
            if (found == null) return "Test contact not found";
            if (!settings.optBoolean(CallListeningService.DELIVERY_ENABLED, true)
                    && !settings.optBoolean(CallListeningService.CALLS_WITHOUT_MESSAGES, false)) {
                return "Background call listening is disabled";
            }
            String peer = found;
            SSLSocketFactory factory = RelaySmoke.testTls(certificate).getSocketFactory();
            CallListeningService.callTransportFactory = (network, identity, ignoredHost, ignoredPort) ->
                new TransientCallTransport(network, identity, host, port, factory);
            NotificationManager notifications =
                (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
            if (!caller && incomingCount(notifications) != 0) return "Existing incoming call notification";
            activity = instrumentation.startActivitySync(new Intent(context, MainActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            Activity screen = activity;
            instrumentation.runOnMainSync(() -> registered[0] = context.bindService(
                new Intent(context, ActiveCallService.class), binding, Context.BIND_AUTO_CREATE));
            if (!registered[0] || !bound.await(10, TimeUnit.SECONDS)) return "Could not bind call service";
            if (caller) {
                Thread.sleep(5000);
                Method select = MainActivity.class.getDeclaredMethod("selectContact", String.class, String.class, boolean.class);
                select.setAccessible(true);
                instrumentation.runOnMainSync(() -> {
                    try {
                        select.invoke(screen, alias, peer, true);
                    } catch (ReflectiveOperationException error) {
                        throw new AssertionError(error);
                    }
                });
            } else {
                Thread.sleep(2000);
                instrumentation.runOnMainSync(screen::finish);
                long deadline = SystemClock.uptimeMillis() + 35_000;
                while (incomingCount(notifications) == 0 && SystemClock.uptimeMillis() < deadline) Thread.sleep(100);
                if (incomingCount(notifications) == 0) return "Background call notification was not shown";
                Log.i("RemusEndToEndTest", "Incoming notification ready for user tap");
            }
            long deadline = SystemClock.uptimeMillis() + 55_000;
            boolean[] connected = {false};
            while (!connected[0] && SystemClock.uptimeMillis() < deadline) {
                instrumentation.runOnMainSync(() -> {
                    ActiveCallService service = active.get();
                    connected[0] = service != null && service.isConnected() && peer.equalsIgnoreCase(service.peer());
                });
                if (!connected[0]) Thread.sleep(100);
            }
            if (!connected[0]) return "Saved-contact call did not connect after notification";
            Log.i("RemusEndToEndTest", "Call connected");
            Thread.sleep(caller ? 8000 : 15000);
            return "PASS: saved-contact call answered from background notification";
        } catch (Exception error) {
            return "Background call answer test failed: " + error;
        } finally {
            instrumentation.runOnMainSync(() -> {
                ActiveCallService service = active.get();
                if (service != null && service.hasCall()) service.endCall(true, "Test completed");
                if (registered[0]) context.unbindService(binding);
            });
            if (activity != null && !activity.isFinishing()) {
                Activity screen = activity;
                instrumentation.runOnMainSync(screen::finish);
            }
            CallListeningService.callTransportFactory = original;
        }
    }

    private static int incomingCount(NotificationManager manager) {
        int count = 0;
        for (StatusBarNotification notification : manager.getActiveNotifications()) {
            if ("remus-incoming-calls".equals(notification.getNotification().getChannelId())) count++;
        }
        return count;
    }

    private SavedContactCallAnswerSmoke() {}
}
