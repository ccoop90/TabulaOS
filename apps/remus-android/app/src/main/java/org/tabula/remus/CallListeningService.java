package org.tabula.remus;

import android.Manifest;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.pm.ServiceInfo;
import android.database.sqlite.SQLiteException;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.os.Build;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.util.Log;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.io.File;
import java.io.IOException;
import java.security.GeneralSecurityException;
import java.security.ProviderException;
import java.util.Arrays;
import java.util.LinkedHashMap;
import java.util.Locale;
import java.util.Map;
import java.util.concurrent.Executors;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.TimeUnit;

public final class CallListeningService extends Service {
    static final String ACTION_CALL_ENDED = "org.tabula.remus.CALL_ALERT_ENDED";
    static final String EVENT_PERMISSION = "org.tabula.remus.permission.INTERNAL_CALL_EVENTS";
    private static final String CHANNEL = "remus-call-listening";
    private static final int SERVICE_NOTIFICATION = 2;
    private static final int STOPPED_NOTIFICATION = 3;
    private final Object stateLock = new Object();
    private final Handler main = new Handler(Looper.getMainLooper());
    private ScheduledExecutorService worker;
    private NotificationManager notifications;
    private boolean running;

    @Override public void onCreate() {
        super.onCreate();
        notifications = (NotificationManager) getSystemService(Context.NOTIFICATION_SERVICE);
        notifications.createNotificationChannel(new NotificationChannel(CHANNEL,
            getString(R.string.call_listener_channel), NotificationManager.IMPORTANCE_LOW));
    }

    @Override public int onStartCommand(Intent intent, int flags, int startId) {
        synchronized (stateLock) {
            if (running) return START_NOT_STICKY;
            try {
                Notification notification = notification(R.string.call_listener_connecting, true);
                if (Build.VERSION.SDK_INT >= 29) {
                    startForeground(SERVICE_NOTIFICATION, notification,
                        ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC);
                } else {
                    startForeground(SERVICE_NOTIFICATION, notification);
                }
            } catch (IllegalStateException | SecurityException error) {
                Log.e("TabulaRemus", "Could not start call listening", error);
                stopSelf(startId);
                return START_NOT_STICKY;
            }
            if (!notificationsAvailable()) {
                Log.w("TabulaRemus", "Cannot start call listening without notifications");
                stopForeground(STOP_FOREGROUND_REMOVE);
                stopSelf(startId);
                return START_NOT_STICKY;
            }
            notifications.cancel(STOPPED_NOTIFICATION);
            running = true;
            worker = Executors.newSingleThreadScheduledExecutor();
            worker.scheduleWithFixedDelay(this::poll, 0, 15, TimeUnit.SECONDS);
        }
        return START_NOT_STICKY;
    }

    private boolean notificationsAvailable() {
        NotificationChannel channel = notifications.getNotificationChannel(CHANNEL);
        return (Build.VERSION.SDK_INT < 33
                || checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED)
            && notifications.areNotificationsEnabled() && channel != null
            && channel.getImportance() != NotificationManager.IMPORTANCE_NONE;
    }

    private Notification notification(int text, boolean ongoing) {
        Intent open = new Intent(this, MainActivity.class)
            .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        PendingIntent content = PendingIntent.getActivity(this, 0, open, PendingIntent.FLAG_IMMUTABLE);
        Notification.Builder builder = new Notification.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_call_notification)
            .setContentTitle(getString(R.string.call_listener_title))
            .setContentText(getString(text))
            .setContentIntent(content)
            .setVisibility(Notification.VISIBILITY_PRIVATE)
            .setOnlyAlertOnce(true)
            .setOngoing(ongoing);
        if (Build.VERSION.SDK_INT >= 31) {
            builder.setForegroundServiceBehavior(Notification.FOREGROUND_SERVICE_IMMEDIATE);
        }
        return builder.build();
    }

    private void poll() {
        if (!notificationsAvailable()) {
            Log.w("TabulaRemus", "Stopping call listening because notifications are unavailable");
            stopSelf();
            return;
        }
        try {
            ConnectivityManager manager = (ConnectivityManager) getSystemService(Context.CONNECTIVITY_SERVICE);
            Network network = manager.getActiveNetwork();
            NetworkCapabilities capabilities = network == null ? null : manager.getNetworkCapabilities(network);
            if (capabilities == null || !capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
                    || capabilities.hasTransport(NetworkCapabilities.TRANSPORT_VPN)
                    || (!capabilities.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)
                        && !capabilities.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR))) {
                throw new IOException("No supported network for call listening");
            }
            Map<String, String> contacts = contacts();
            if (!new File(getFilesDir(), "identity.v1").exists()) {
                throw new IOException("Device identity is unavailable");
            }
            byte[] privateKey = new IdentityStore(this).loadOrCreate();
            RemusConnection identity;
            try {
                identity = new RemusConnection(new IdentityListener(), privateKey);
            } finally {
                Arrays.fill(privateKey, (byte) 0);
            }
            try (identity; ConversationStore store = new ConversationStore(this)) {
                MailboxSynchronizer sync = new MailboxSynchronizer(identity, store,
                    MailboxTransport.gateway(network, identity, getString(R.string.default_relay_host), 41415),
                    listener(contacts), System::currentTimeMillis);
                sync.syncCalls(contacts);
            }
            updateStatus(R.string.call_listener_active);
        } catch (IOException | GeneralSecurityException | JSONException | SQLiteException
                | ProviderException | IllegalStateException | SecurityException error) {
            Log.w("TabulaRemus", "Background call check failed", error);
            updateStatus(R.string.call_listener_error);
        }
    }

    private Map<String, String> contacts() throws IOException, GeneralSecurityException, JSONException {
        JSONObject data = new AppStore(this).load();
        if (!data.has("contacts")) throw new IOException("Contact settings are unavailable");
        JSONArray saved = data.getJSONArray("contacts");
        Map<String, String> contacts = new LinkedHashMap<>();
        for (int i = 0; i < saved.length(); i++) {
            JSONObject contact = saved.getJSONObject(i);
            String key = contact.getString("key").toLowerCase(Locale.ROOT);
            String alias = contact.getString("alias");
            ConversationStore.peerBytes(key);
            if (alias.trim().isEmpty() || alias.length() > 80 || contacts.put(key, alias) != null) {
                throw new IOException("Invalid contact settings");
            }
        }
        return contacts;
    }

    private MailboxSynchronizer.Listener listener(Map<String, String> contacts) {
        CallNotifications calls = new CallNotifications(this);
        return new MailboxSynchronizer.Listener() {
            @Override public void onMessage(String peer, long id, String text) throws IOException {
                throw new IOException("Unexpected message in call-only synchronization");
            }
            @Override public void onReceipt(String peer) {
                throw new IllegalStateException("Unexpected receipt in call-only synchronization");
            }
            @Override public void onRemovedContact() {
                throw new IllegalStateException("Unexpected removed contact in call-only synchronization");
            }
            @Override public void onIncomingCall(String peer, byte[] id, long expires) throws IOException {
                synchronized (stateLock) {
                    if (!running) throw new IOException("Call listening stopped");
                    if (!notificationsAvailable()) throw new IOException("Call notifications are unavailable");
                    String alias;
                    try {
                        alias = contacts().get(peer);
                    } catch (GeneralSecurityException | JSONException error) {
                        throw new IOException("Could not verify call contact", error);
                    }
                    if (alias == null || !alias.equals(contacts.get(peer))) {
                        throw new IOException("Call contact changed during synchronization");
                    }
                    calls.show(peer, id, alias, expires);
                }
            }
            @Override public void onCallEnded(String peer, byte[] id) throws IOException {
                synchronized (stateLock) {
                    if (!running) throw new IOException("Call listening stopped");
                    calls.cancel(peer, id);
                    sendBroadcast(new Intent(ACTION_CALL_ENDED).setPackage(getPackageName())
                        .putExtra(CallNotifications.EXTRA_PEER, peer)
                        .putExtra(CallNotifications.EXTRA_CALL_ID, id), EVENT_PERMISSION);
                }
            }
        };
    }

    private void updateStatus(int text) {
        main.post(() -> {
            synchronized (stateLock) {
                if (running) {
                    try {
                        notifications.notify(SERVICE_NOTIFICATION, notification(text, true));
                    } catch (SecurityException error) {
                        Log.w("TabulaRemus", "Could not update call listening status", error);
                    }
                }
            }
        });
    }

    @Override public void onTimeout(int startId, int fgsType) {
        synchronized (stateLock) {
            running = false;
            if (worker != null) worker.shutdownNow();
        }
        stopSelf();
        if (Build.VERSION.SDK_INT < 33
                || checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED) {
            try {
                notifications.notify(STOPPED_NOTIFICATION, notification(R.string.call_listener_timeout, false));
            } catch (SecurityException error) {
                Log.w("TabulaRemus", "Could not report call listening timeout", error);
            }
        }
    }

    @Override public void onDestroy() {
        synchronized (stateLock) {
            running = false;
            if (worker != null) worker.shutdownNow();
        }
        super.onDestroy();
    }

    @Override public IBinder onBind(Intent intent) {
        return null;
    }

    private static final class IdentityListener implements RemusConnection.Listener {
        @Override public void onConnected() { throw new IllegalStateException("Unexpected live connection"); }
        @Override public void onMessage(String text) { throw new IllegalStateException("Unexpected live message"); }
        @Override public void onError(String error) { throw new IllegalStateException(error); }
        @Override public void onClosed() {}
    }
}
