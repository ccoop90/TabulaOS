package org.tabula.remus;

import android.Manifest;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.graphics.Color;
import android.media.AudioAttributes;
import android.media.RingtoneManager;
import android.net.Uri;
import android.os.Build;

import java.io.IOException;
import java.security.GeneralSecurityException;
import java.security.MessageDigest;

final class CallNotifications {
    private static final String CHANNEL = "remus-incoming-calls";
    static final String ACTION_OPEN_CALL = "org.tabula.remus.OPEN_INCOMING_CALL";
    static final String EXTRA_PEER = "org.tabula.remus.CALL_PEER";
    static final String EXTRA_CALL_ID = "org.tabula.remus.CALL_ID";
    private static final int NOTIFICATION_ID = 1;
    private final Context context;
    private final NotificationManager manager;
    private final String channel;

    CallNotifications(Context context) {
        this(context, CHANNEL);
    }

    CallNotifications(Context context, String channel) {
        this.context = context.getApplicationContext();
        this.manager = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
        this.channel = channel;
    }

    void show(String peer, byte[] callId, String alias, long expires) throws IOException {
        String tag = tag(peer, callId);
        long now = System.currentTimeMillis();
        if (expires <= now) {
            manager.cancel(tag, NOTIFICATION_ID);
            return;
        }
        if (alias == null || alias.trim().isEmpty() || alias.length() > 80) {
            throw new IOException("Invalid contact name");
        }
        if (Build.VERSION.SDK_INT >= 33
                && context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            throw new IOException("Notification permission is required for incoming calls");
        }
        if (!manager.areNotificationsEnabled()) throw new IOException("Incoming call notifications are disabled");
        NotificationChannel existing = manager.getNotificationChannel(channel);
        if (existing == null) {
            NotificationChannel created = new NotificationChannel(channel,
                context.getString(R.string.call_notification_channel), NotificationManager.IMPORTANCE_HIGH);
            created.setSound(RingtoneManager.getDefaultUri(RingtoneManager.TYPE_RINGTONE),
                new AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_NOTIFICATION_RINGTONE).build());
            created.enableVibration(true);
            manager.createNotificationChannel(created);
            existing = manager.getNotificationChannel(channel);
        }
        if (existing == null || existing.getImportance() == NotificationManager.IMPORTANCE_NONE) {
            throw new IOException("Incoming call notification channel is disabled");
        }
        Intent open = new Intent(context, MainActivity.class)
            .setAction(ACTION_OPEN_CALL)
            .setData(Uri.parse("remus-call:" + tag))
            .putExtra(EXTRA_PEER, peer)
            .putExtra(EXTRA_CALL_ID, callId)
            .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        PendingIntent content = PendingIntent.getActivity(context, 0, open, PendingIntent.FLAG_IMMUTABLE);
        Notification publicVersion = new Notification.Builder(context, channel)
            .setSmallIcon(R.drawable.ic_call_notification)
            .setContentTitle(context.getString(R.string.call_incoming_title))
            .build();
        Notification notification = new Notification.Builder(context, channel)
            .setSmallIcon(R.drawable.ic_call_notification)
            .setColor(Color.rgb(61, 61, 61))
            .setContentTitle(context.getString(R.string.call_notification_from, alias))
            .setContentText(context.getString(R.string.call_notification_open))
            .setContentIntent(content)
            .setCategory(Notification.CATEGORY_CALL)
            .setVisibility(Notification.VISIBILITY_PRIVATE)
            .setPublicVersion(publicVersion)
            .setOnlyAlertOnce(true)
            .setTimeoutAfter(expires - now)
            .build();
        try {
            manager.notify(tag, NOTIFICATION_ID, notification);
            CallHistoryEvents.incoming(context, peer, callId, expires);
        } catch (SecurityException error) {
            throw new IOException("Could not display incoming call", error);
        }
    }

    void cancel(String peer, byte[] callId) throws IOException {
        manager.cancel(tag(peer, callId), NOTIFICATION_ID);
    }

    private static String tag(String peer, byte[] callId) throws IOException {
        byte[] key = ConversationStore.peerBytes(peer);
        if (callId == null || callId.length != 16) throw new IOException("Invalid call ID");
        try {
            MessageDigest digest = MessageDigest.getInstance("SHA-256");
            digest.update(key);
            return "remus.call." + ConversationStore.hex(digest.digest(callId));
        } catch (GeneralSecurityException error) {
            throw new IOException("Could not identify incoming call", error);
        }
    }
}
