package org.tabula.remus;

import android.Manifest;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.net.Uri;
import android.os.Build;

import java.io.IOException;

final class MessageNotifications {
    private static final String CHANNEL = "remus-incoming-messages";
    static final String ACTION_OPEN_MESSAGE = "org.tabula.remus.OPEN_INCOMING_MESSAGE";
    static final String EXTRA_PEER = "org.tabula.remus.MESSAGE_PEER";
    static final String EXTRA_MESSAGE_ID = "org.tabula.remus.MESSAGE_ID";
    private static final int NOTIFICATION_ID = 1;
    private final Context context;
    private final NotificationManager manager;
    private final String channel;

    MessageNotifications(Context context) {
        this(context, CHANNEL);
    }

    MessageNotifications(Context context, String channel) {
        this.context = context.getApplicationContext();
        this.manager = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
        this.channel = channel;
    }

    static boolean notificationsAvailable(Context context) {
        NotificationManager manager = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
        NotificationChannel channel = manager.getNotificationChannel(CHANNEL);
        return (Build.VERSION.SDK_INT < 33
                || context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED)
            && manager.areNotificationsEnabled()
            && (channel == null || channel.getImportance() != NotificationManager.IMPORTANCE_NONE);
    }

    void show(String peer, long messageId) throws IOException {
        if (messageId <= 0) throw new IOException("Invalid message notification ID");
        ConversationStore.peerBytes(peer);
        if (Build.VERSION.SDK_INT >= 33
                && context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS)
                    != PackageManager.PERMISSION_GRANTED) {
            throw new IOException("Notification permission is required for incoming messages");
        }
        if (!manager.areNotificationsEnabled()) throw new IOException("Message notifications are disabled");
        NotificationChannel existing = manager.getNotificationChannel(channel);
        if (existing == null) {
            manager.createNotificationChannel(new NotificationChannel(channel,
                context.getString(R.string.message_notification_channel), NotificationManager.IMPORTANCE_DEFAULT));
            existing = manager.getNotificationChannel(channel);
        }
        if (existing == null || existing.getImportance() == NotificationManager.IMPORTANCE_NONE) {
            throw new IOException("Incoming message notification channel is disabled");
        }
        Intent open = new Intent(context, MainActivity.class)
            .setAction(ACTION_OPEN_MESSAGE)
            .setData(Uri.parse("remus-message:" + messageId))
            .putExtra(EXTRA_PEER, peer)
            .putExtra(EXTRA_MESSAGE_ID, messageId)
            .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        PendingIntent content = PendingIntent.getActivity(context, 0, open, PendingIntent.FLAG_IMMUTABLE);
        Notification publicVersion = new Notification.Builder(context, channel)
            .setSmallIcon(R.drawable.ic_message_notification)
            .setContentTitle(context.getString(R.string.message_notification_title))
            .build();
        Notification notification = new Notification.Builder(context, channel)
            .setSmallIcon(R.drawable.ic_message_notification)
            .setContentTitle(context.getString(R.string.message_notification_title))
            .setContentText(context.getString(R.string.message_notification_open))
            .setContentIntent(content)
            .setCategory(Notification.CATEGORY_MESSAGE)
            .setVisibility(Notification.VISIBILITY_PRIVATE)
            .setPublicVersion(publicVersion)
            .setOnlyAlertOnce(true)
            .setAutoCancel(true)
            .build();
        try {
            manager.notify(tag(messageId), NOTIFICATION_ID, notification);
        } catch (SecurityException error) {
            throw new IOException("Could not display incoming message", error);
        }
    }

    void cancel(long messageId) throws IOException {
        manager.cancel(tag(messageId), NOTIFICATION_ID);
    }

    private static String tag(long messageId) throws IOException {
        if (messageId <= 0) throw new IOException("Invalid message notification ID");
        return "remus.message." + messageId;
    }
}
