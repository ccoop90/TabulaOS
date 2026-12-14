package org.tabula.remus;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.content.Context;
import android.service.notification.StatusBarNotification;

import java.io.IOException;
import java.util.ArrayList;
import java.util.List;
import java.util.UUID;

final class CallNotificationSmoke {
    static String run(Context context, boolean denied) {
        NotificationManager manager = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
        String channel = "remus-test-call-" + UUID.randomUUID();
        String blockedChannel = channel + "-blocked";
        CallNotifications notifications = new CallNotifications(context, channel);
        String peer = "12".repeat(32);
        byte[] first = new byte[16];
        byte[] second = new byte[16];
        second[0] = 1;
        try {
            if (denied) {
                try {
                    notifications.show(peer, first, "Alice", System.currentTimeMillis() + 10_000);
                    return "Call notification was accepted without permission";
                } catch (IOException expected) {
                    return expected.getMessage().contains("permission") && active(manager, channel).isEmpty()
                        ? "PASS: denied notification permission is reported"
                        : "A notification appeared without permission";
                }
            }
            manager.createNotificationChannel(new NotificationChannel(blockedChannel, "Test blocked calls",
                NotificationManager.IMPORTANCE_NONE));
            try {
                new CallNotifications(context, blockedChannel).show(peer, first, "Alice",
                    System.currentTimeMillis() + 10_000);
                return "Blocked call channel was accepted";
            } catch (IOException expected) {
                if (!expected.getMessage().contains("channel") || !active(manager, blockedChannel).isEmpty()) {
                    return "Blocked channel failure was not reported";
                }
            }
            long expires = System.currentTimeMillis() + 30_000;
            notifications.show(peer, first, "Alice", expires);
            notifications.show(peer, first, "Alice", expires);
            notifications.show(peer, second, "Alice", expires);
            List<StatusBarNotification> shown = waitForCount(manager, channel, 2);
            if (shown.size() != 2 || shown.get(0).getTag().equals(shown.get(1).getTag())) {
                return "Call retries duplicated or replaced a different call (count=" + shown.size() + ")";
            }
            if (shown.get(0).getNotification().contentIntent.equals(shown.get(1).getNotification().contentIntent)) {
                return "Different calls shared a notification action";
            }
            for (StatusBarNotification entry : shown) {
                Notification notification = entry.getNotification();
                if (notification.visibility != Notification.VISIBILITY_PRIVATE
                        || notification.publicVersion == null || notification.contentIntent == null
                        || notification.getTimeoutAfter() <= 0 || notification.getTimeoutAfter() > 30_000
                        || (notification.flags & Notification.FLAG_ONLY_ALERT_ONCE) == 0
                        || !"Alice is calling".contentEquals(notification.extras.getCharSequence(Notification.EXTRA_TITLE))
                        || notification.publicVersion.extras.toString().contains("Alice")
                        || entry.getTag().contains(peer)) {
                    return "Call notification was not private, bounded, or actionable";
                }
            }
            NotificationChannel created = manager.getNotificationChannel(channel);
            if (created == null || created.getImportance() != NotificationManager.IMPORTANCE_HIGH
                    || created.getSound() == null) return "Call channel cannot alert the user";
            notifications.cancel(peer, first);
            if (waitForCount(manager, channel, 1).size() != 1) return "Call cancellation removed the wrong notification";
            notifications.cancel(peer, second);
            if (!waitForCount(manager, channel, 0).isEmpty()) return "Cancelled notification remained visible";
            notifications.show(peer, first, "Alice", System.currentTimeMillis() + 1500);
            if (waitForCount(manager, channel, 1).size() != 1) return "Expiring call was not displayed";
            long deadline = System.currentTimeMillis() + 8000;
            while (!active(manager, channel).isEmpty() && System.currentTimeMillis() < deadline) Thread.sleep(100);
            if (!active(manager, channel).isEmpty()) return "Expired call notification remained visible";
            notifications.show(peer, second, "Alice", System.currentTimeMillis() - 1);
            if (!active(manager, channel).isEmpty()) return "Expired call notification was displayed";
            return "PASS: private call notifications, retry, cancellation, expiry and blocked channel";
        } catch (Exception error) {
            return "Call notification test failed: " + error;
        } finally {
            try {
                notifications.cancel(peer, first);
                notifications.cancel(peer, second);
            } catch (IOException error) {
                throw new AssertionError("Could not clean up call notifications", error);
            }
            manager.deleteNotificationChannel(channel);
            manager.deleteNotificationChannel(blockedChannel);
        }
    }

    private static List<StatusBarNotification> active(NotificationManager manager, String channel) {
        List<StatusBarNotification> result = new ArrayList<>();
        for (StatusBarNotification entry : manager.getActiveNotifications()) {
            if (channel.equals(entry.getNotification().getChannelId())) result.add(entry);
        }
        return result;
    }

    static List<StatusBarNotification> waitForCount(NotificationManager manager, String channel, int expected)
            throws InterruptedException {
        long deadline = System.currentTimeMillis() + 3000;
        List<StatusBarNotification> entries;
        do {
            entries = active(manager, channel);
            if (entries.size() == expected) return entries;
            Thread.sleep(50);
        } while (System.currentTimeMillis() < deadline);
        return entries;
    }

    private CallNotificationSmoke() {}
}
