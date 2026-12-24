package org.tabula.remus;

import android.app.Activity;
import android.app.Instrumentation;
import android.app.NotificationManager;
import android.content.Context;
import android.content.Intent;
import android.os.SystemClock;
import android.service.notification.StatusBarNotification;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.IOException;
import java.security.MessageDigest;
import java.util.Arrays;
import javax.net.ssl.SSLSocketFactory;

final class SavedContactCallAlertSmoke {
    static String run(Instrumentation instrumentation, String host, int port, String certificate,
            String alias, String callId, boolean caller) {
        Context context = instrumentation.getTargetContext();
        Activity activity = null;
        OutgoingCallAlerts alerts = null;
        CallListeningService.CallTransportFactory original = CallListeningService.callTransportFactory;
        try {
            byte[] id = CallSignal.idBytes(callId);
            JSONObject settings = new AppStore(context).load();
            JSONArray contacts = settings.getJSONArray("contacts");
            String peer = null;
            for (int i = 0; i < contacts.length(); i++) {
                JSONObject contact = contacts.getJSONObject(i);
                if (alias.equals(contact.getString("alias"))) {
                    if (peer != null) return "Test contact alias is ambiguous";
                    peer = contact.getString("key");
                }
            }
            if (peer == null) return "Test contact not found";
            if (!settings.optBoolean(CallListeningService.DELIVERY_ENABLED, true)
                    && !settings.optBoolean(CallListeningService.CALLS_WITHOUT_MESSAGES, false)) {
                return "Background call listening is disabled";
            }
            SSLSocketFactory factory = RelaySmoke.testTls(certificate).getSocketFactory();
            CallListeningService.callTransportFactory = (network, identity, ignoredHost, ignoredPort) ->
                new TransientCallTransport(network, identity, host, port, factory);
            if (caller) {
                byte[] privateKey = new IdentityStore(context).loadExisting();
                String sender;
                try (RemusConnection identity =
                        new RemusConnection(new CallListeningService.IdentityListener(), privateKey)) {
                    sender = ConversationStore.hex(identity.publicKey());
                } finally {
                    Arrays.fill(privateKey, (byte) 0);
                }
                Thread.sleep(5000);
                alerts = new OutgoingCallAlerts(context, peer, sender, callId, () -> {});
                alerts.start();
                Thread.sleep(20_000);
                alerts.close();
                alerts = null;
                Thread.sleep(10_000);
                return "PASS: saved-contact call invitation and cancellation sent";
            }

            NotificationManager notifications =
                (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
            MessageDigest digest = MessageDigest.getInstance("SHA-256");
            digest.update(ConversationStore.peerBytes(peer));
            String tag = "remus.call." + ConversationStore.hex(digest.digest(id));
            if (shown(notifications, tag)) return "Test call notification already exists";
            try (ConversationStore store = new ConversationStore(context)) {
                if (store.activeCall(peer, id, System.currentTimeMillis()) != null) {
                    return "Test call ID is already in use";
                }
            }
            activity = instrumentation.startActivitySync(new Intent(context, MainActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            Activity screen = activity;
            Thread.sleep(2000);
            instrumentation.runOnMainSync(screen::finish);
            instrumentation.waitForIdleSync();
            long deadline = SystemClock.uptimeMillis() + 35_000;
            while (!shown(notifications, tag) && SystemClock.uptimeMillis() < deadline) Thread.sleep(100);
            if (!shown(notifications, tag)) return "Background saved-contact alert was not shown";
            try (ConversationStore store = new ConversationStore(context)) {
                if (store.activeCall(peer, id, System.currentTimeMillis()) == null) {
                    return "Background alert was not recorded";
                }
            }
            deadline = SystemClock.uptimeMillis() + 30_000;
            while (shown(notifications, tag) && SystemClock.uptimeMillis() < deadline) Thread.sleep(100);
            if (shown(notifications, tag)) return "Background cancellation did not dismiss the alert";
            try (ConversationStore store = new ConversationStore(context)) {
                if (store.activeCall(peer, id, System.currentTimeMillis()) != null) {
                    return "Background cancellation did not end the saved alert";
                }
            }
            return "PASS: background saved-contact notification and cancellation";
        } catch (Exception error) {
            return "Saved-contact call alert test failed: " + error;
        } finally {
            if (alerts != null) alerts.close();
            if (activity != null && !activity.isFinishing()) {
                Activity screen = activity;
                instrumentation.runOnMainSync(screen::finish);
            }
            CallListeningService.callTransportFactory = original;
        }
    }

    private static boolean shown(NotificationManager manager, String tag) throws IOException {
        for (StatusBarNotification notification : manager.getActiveNotifications()) {
            if (tag.equals(notification.getTag())) return true;
        }
        return false;
    }

    private SavedContactCallAlertSmoke() {}
}
