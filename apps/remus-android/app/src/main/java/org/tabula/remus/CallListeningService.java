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
import android.os.SystemClock;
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
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.TimeUnit;

public final class CallListeningService extends Service {
    interface CallTransportFactory {
        TransientCallTransport create(Network network, RemusConnection identity, String host, int port);
    }

    static volatile CallTransportFactory callTransportFactory = TransientCallTransport::new;
    static final String ACTION_CALL_ENDED = "org.tabula.remus.CALL_ALERT_ENDED";
    static final String EVENT_PERMISSION = "org.tabula.remus.permission.INTERNAL_CALL_EVENTS";
    static final String ACTION_SYNC_MESSAGES = "org.tabula.remus.SYNC_MESSAGES_EXPERIMENTAL";
    static final String DELIVERY_ENABLED = "experimentalBackgroundDelivery";
    static final String CALLS_WITHOUT_MESSAGES = "experimentalCallsWithoutBackgroundMessages";
    private static final String CHANNEL = "remus-call-listening";
    private static final int SERVICE_NOTIFICATION = 2;
    private static final int STOPPED_NOTIFICATION = 3;
    private final Object stateLock = new Object();
    private final Handler main = new Handler(Looper.getMainLooper());
    private ScheduledExecutorService worker;
    private ExecutorService callWorker;
    private TransientCallTransport callTransport;
    private NotificationManager notifications;
    private boolean running;
    private volatile boolean includeMessages;
    private volatile boolean callAlertsReady;
    private volatile boolean callAlertsAttempted;
    private boolean networkCallbackRegistered;
    private long networkGeneration;
    private long lastSocialCleanup;
    private final ConnectivityManager.NetworkCallback networkCallback = new ConnectivityManager.NetworkCallback() {
        @Override public void onAvailable(Network network) {
            synchronized (stateLock) {
                networkGeneration++;
                stateLock.notifyAll();
            }
        }
    };

    @Override public void onCreate() {
        super.onCreate();
        notifications = (NotificationManager) getSystemService(Context.NOTIFICATION_SERVICE);
        notifications.createNotificationChannel(new NotificationChannel(CHANNEL,
            getString(R.string.call_listener_channel), NotificationManager.IMPORTANCE_LOW));
    }

    @Override public int onStartCommand(Intent intent, int flags, int startId) {
        synchronized (stateLock) {
            if (!running) {
                includeMessages = intent == null || ACTION_SYNC_MESSAGES.equals(intent.getAction());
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
            }
            boolean requestedMessages;
            try {
                JSONObject settings = new AppStore(this).load();
                boolean deliveryEnabled = !settings.has(DELIVERY_ENABLED) || settings.getBoolean(DELIVERY_ENABLED);
                boolean callsEnabled = settings.has(CALLS_WITHOUT_MESSAGES)
                    && settings.getBoolean(CALLS_WITHOUT_MESSAGES);
                requestedMessages = intent == null ? deliveryEnabled : ACTION_SYNC_MESSAGES.equals(intent.getAction());
                if ((requestedMessages && !deliveryEnabled) || (!requestedMessages && !callsEnabled)) {
                    Log.w("TabulaRemus", "Cannot start listener without consent for its mode");
                    stopForeground(STOP_FOREGROUND_REMOVE);
                    stopSelf(startId);
                    return START_NOT_STICKY;
                }
            } catch (IOException | GeneralSecurityException | JSONException | ProviderException error) {
                Log.e("TabulaRemus", "Could not verify background delivery consent", error);
                try {
                    notifications.notify(STOPPED_NOTIFICATION, notification(R.string.delivery_listener_error, false));
                } catch (SecurityException denied) {
                    Log.w("TabulaRemus", "Could not report delivery consent error", denied);
                }
                stopForeground(STOP_FOREGROUND_REMOVE);
                stopSelf(startId);
                return START_NOT_STICKY;
            }
            if (running) {
                if (requestedMessages != includeMessages) {
                    includeMessages = requestedMessages;
                    updateStatus(requestedMessages || !callAlertsAttempted
                        ? R.string.call_listener_connecting
                        : callAlertsReady ? R.string.call_listener_active : R.string.call_listener_error);
                    worker.execute(this::poll);
                }
                return START_STICKY;
            }
            includeMessages = requestedMessages;
            if (!notificationsAvailable()) {
                Log.w("TabulaRemus", "Cannot start call listening without notifications");
                stopForeground(STOP_FOREGROUND_REMOVE);
                stopSelf(startId);
                return START_NOT_STICKY;
            }
            notifications.cancel(STOPPED_NOTIFICATION);
            running = true;
            updateStatus(R.string.call_listener_connecting);
            try {
                ((ConnectivityManager) getSystemService(Context.CONNECTIVITY_SERVICE))
                    .registerDefaultNetworkCallback(networkCallback);
                networkCallbackRegistered = true;
            } catch (SecurityException error) {
                Log.w("TabulaRemus", "Could not monitor network changes; using timed retries", error);
            }
            worker = Executors.newSingleThreadScheduledExecutor();
            worker.scheduleWithFixedDelay(this::poll, 0, 15, TimeUnit.SECONDS);
            callWorker = Executors.newSingleThreadExecutor();
            callWorker.execute(this::listenForCalls);
        }
        return START_STICKY;
    }

    private boolean notificationsAvailable() {
        NotificationChannel channel = notifications.getNotificationChannel(CHANNEL);
        return notificationsAvailable(this) && channel != null
            && channel.getImportance() != NotificationManager.IMPORTANCE_NONE;
    }

    static boolean notificationsAvailable(Context context) {
        NotificationManager manager = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
        NotificationChannel channel = manager.getNotificationChannel(CHANNEL);
        return (Build.VERSION.SDK_INT < 33
                || context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED)
            && manager.areNotificationsEnabled()
            && (channel == null || channel.getImportance() != NotificationManager.IMPORTANCE_NONE);
    }

    private Notification notification(int text, boolean ongoing) {
        Intent open = new Intent(this, MainActivity.class)
            .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        PendingIntent content = PendingIntent.getActivity(this, 0, open, PendingIntent.FLAG_IMMUTABLE);
        Notification.Builder builder = new Notification.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_call_notification)
            .setContentTitle(getString(includeMessages
                ? R.string.delivery_listener_title : R.string.call_listener_title))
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
            JSONObject settings = new AppStore(this).load();
            Map<String, String> contacts = contacts(settings);
            if (!new File(getFilesDir(), "identity.v1").exists()) {
                throw new IOException("Device identity is unavailable");
            }
            byte[] privateKey = new IdentityStore(this).loadExisting();
            RemusConnection identity;
            try {
                identity = new RemusConnection(new IdentityListener(), privateKey);
            } finally {
                Arrays.fill(privateKey, (byte) 0);
            }
            try (identity; ConversationStore store = new ConversationStore(this)) {
                long elapsed = SystemClock.elapsedRealtime();
                if (lastSocialCleanup == 0 || elapsed - lastSocialCleanup >= 60_000) {
                    store.socialPosts(System.currentTimeMillis());
                    lastSocialCleanup = elapsed;
                }
                if (includeMessages) {
                    ConnectivityManager manager = (ConnectivityManager) getSystemService(Context.CONNECTIVITY_SERVICE);
                    Network network = manager.getActiveNetwork();
                    NetworkCapabilities capabilities = network == null ? null : manager.getNetworkCapabilities(network);
                    if (capabilities == null || !capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
                            || capabilities.hasTransport(NetworkCapabilities.TRANSPORT_VPN)
                            || (!capabilities.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)
                                && !capabilities.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR))) {
                        throw new IOException("No supported network for background delivery");
                    }
                    SetupQr setup = settings.has("setup") ? SetupQr.decode(settings.getString("setup")) : null;
                    String host = setup == null ? getString(R.string.default_relay_host) : setup.host;
                    int port = setup == null ? 41415 : setup.relayPort;
                    MailboxSynchronizer sync = new MailboxSynchronizer(identity, store,
                        MailboxTransport.gateway(network, identity, host, port),
                        listener(contacts), System::currentTimeMillis);
                    PendingCallInvitations.INSTANCE.recover(sync, store);
                    sync.sync(contacts);
                    updateStatus(callAlertsReady ? R.string.delivery_listener_active
                        : R.string.delivery_listener_call_unavailable);
                } else {
                    MailboxSynchronizer sync = new MailboxSynchronizer(identity, store, null,
                        listener(contacts), System::currentTimeMillis);
                    IOException failure = sync.dispatchCallAlerts(contacts, true);
                    if (failure != null) throw failure;
                }
            }
        } catch (IOException | GeneralSecurityException | JSONException | SQLiteException
                | ProviderException | IllegalStateException | IllegalArgumentException | SecurityException error) {
            Log.w("TabulaRemus", "Background call check failed", error);
            updateStatus(includeMessages ? R.string.delivery_listener_error : R.string.call_listener_error);
        }
    }

    private Map<String, String> contacts() throws IOException, GeneralSecurityException, JSONException {
        return contacts(new AppStore(this).load());
    }

    private void listenForCalls() {
        long retryDelay = 30_000;
        while (true) {
            long observedNetwork;
            synchronized (stateLock) {
                if (!running) return;
                observedNetwork = networkGeneration;
            }
            try {
                receiveCallAlert();
                retryDelay = 30_000;
            } catch (IOException | GeneralSecurityException | JSONException | SQLiteException
                    | ProviderException | IllegalStateException | SecurityException error) {
                synchronized (stateLock) {
                    if (!running) return;
                    callAlertsReady = false;
                    callAlertsAttempted = true;
                    updateStatus(includeMessages ? R.string.delivery_listener_call_unavailable
                        : R.string.call_listener_error);
                    Log.w("TabulaRemus", "Transient call listener unavailable", error);
                    try {
                        if (observedNetwork == networkGeneration) stateLock.wait(retryDelay);
                    } catch (InterruptedException interrupted) {
                        Thread.currentThread().interrupt();
                        return;
                    }
                }
                retryDelay = Math.min(retryDelay * 2, 15 * 60_000L);
            }
        }
    }

    private void receiveCallAlert() throws IOException, GeneralSecurityException, JSONException {
        if (!notificationsAvailable()) throw new IOException("Call notifications are unavailable");
        ConnectivityManager manager = (ConnectivityManager) getSystemService(Context.CONNECTIVITY_SERVICE);
        Network network = manager.getActiveNetwork();
        NetworkCapabilities capabilities = network == null ? null : manager.getNetworkCapabilities(network);
        if (capabilities == null || !capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
                || capabilities.hasTransport(NetworkCapabilities.TRANSPORT_VPN)
                || (!capabilities.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)
                    && !capabilities.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR))) {
            throw new IOException("No supported network for call alerts");
        }
        Map<String, String> trusted = contacts();
        List<byte[]> keys = new ArrayList<>();
        for (String peer : trusted.keySet()) keys.add(ConversationStore.peerBytes(peer));
        if (!new File(getFilesDir(), "identity.v1").exists()) throw new IOException("Device identity is unavailable");
        byte[] privateKey = new IdentityStore(this).loadExisting();
        RemusConnection identity;
        try {
            identity = new RemusConnection(new IdentityListener(), privateKey);
        } finally {
            Arrays.fill(privateKey, (byte) 0);
        }
        try (identity; TransientCallTransport transport = callTransportFactory.create(
                network, identity, getString(R.string.default_relay_host), 41415)) {
            synchronized (stateLock) {
                if (!running) return;
                callTransport = transport;
            }
            MailboxTransport.Entry entry;
            try {
                entry = transport.listen(keys, () -> {
                    callAlertsReady = true;
                    callAlertsAttempted = true;
                    if (!includeMessages) updateStatus(R.string.call_listener_active);
                });
            } finally {
                synchronized (stateLock) {
                    if (callTransport == transport) callTransport = null;
                }
            }
            if (entry == null) return;
            String peer = ConversationStore.hex(entry.sender);
            if (!trusted.containsKey(peer) || !contacts().containsKey(peer)) {
                throw new IOException("Call alert is from an unknown contact");
            }
            byte[] plaintext;
            try {
                plaintext = identity.openOffline(entry.sender, entry.ciphertext);
            } catch (IllegalStateException error) {
                throw new IOException("Call alert could not be authenticated", error);
            }
            try (ConversationStore store = new ConversationStore(this)) {
                OfflinePayload payload = OfflinePayload.decode(plaintext, entry.id);
                MailboxSynchronizer.acceptCallPayload(store, peer, entry, payload, System.currentTimeMillis());
                MailboxSynchronizer sync = new MailboxSynchronizer(identity, store, null,
                    listener(trusted), System::currentTimeMillis);
                IOException failure = sync.dispatchCallAlerts(trusted, true);
                if (failure != null) throw failure;
            } finally {
                Arrays.fill(plaintext, (byte) 0);
            }
        }
    }

    static Map<String, String> contacts(JSONObject data) throws IOException, JSONException {
        JSONArray saved = data.has("contacts") ? data.getJSONArray("contacts") : new JSONArray();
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

    static void receiveLiveCallAlert(Context context, String peer, CallSignal signal) {
        if (!signal.type.equals("offer") && !signal.type.equals("hangup") && !signal.type.equals("decline")) return;
        ConversationStore.HISTORY_WORKER.execute(() -> {
            try {
                JSONObject settings = new AppStore(context).load();
                boolean enabled = !settings.has(DELIVERY_ENABLED) || settings.getBoolean(DELIVERY_ENABLED);
                enabled |= settings.has(CALLS_WITHOUT_MESSAGES) && settings.getBoolean(CALLS_WITHOUT_MESSAGES);
                String alias = contacts(settings).get(peer.toLowerCase(Locale.ROOT));
                if (!enabled || alias == null) {
                    Log.w("TabulaRemus", "Ignoring live call alert without saved contact and listening consent");
                    return;
                }
                byte[] id = CallSignal.idBytes(signal.id);
                boolean cancel = !signal.type.equals("offer");
                long now = System.currentTimeMillis();
                synchronized (ConversationStore.CALL_ALERT_LOCK) {
                    try (ConversationStore store = new ConversationStore(context)) {
                        store.acceptCall(peer, cancel ? CallSignal.idBytes(CallSignal.newId()) : id,
                            id, now + 45_000, cancel, now);
                        CallNotifications notifications = new CallNotifications(context);
                        ConversationStore.CallAlert alert;
                        while ((alert = store.nextCallAlert(peer, now, true)) != null) {
                            if (alert.state == ConversationStore.CallAlert.RING) {
                                notifications.show(peer, alert.id, alias, alert.expires);
                            } else {
                                notifications.cancel(peer, alert.id);
                                CallHistoryEvents.stopped(context, peer, alert.id);
                            }
                            store.callAlertHandled(peer, alert);
                        }
                    }
                }
            } catch (IOException | GeneralSecurityException | JSONException | SQLiteException | ProviderException error) {
                Log.e("TabulaRemus", "Could not display authenticated live call alert", error);
            }
        });
    }

    private MailboxSynchronizer.Listener listener(Map<String, String> contacts) {
        BackgroundDeliveryListener.State state = new BackgroundDeliveryListener.State() {
            @Override public boolean running() { return running; }
            @Override public boolean notificationsAvailable() {
                return CallListeningService.this.notificationsAvailable();
            }
            @Override public Map<String, String> contacts()
                    throws IOException, GeneralSecurityException, JSONException {
                return CallListeningService.this.contacts();
            }
        };
        return new BackgroundDeliveryListener(this, stateLock, state, contacts,
            new CallNotifications(this), new MessageNotifications(this));
    }

    private void updateStatus(int text) {
        boolean messages = includeMessages;
        main.post(() -> {
            synchronized (stateLock) {
                if (running && messages == includeMessages) {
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
            stopCallWorker();
        }
        stopSelf();
        if (Build.VERSION.SDK_INT < 33
                || checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED) {
            try {
                notifications.notify(STOPPED_NOTIFICATION, notification(includeMessages
                    ? R.string.delivery_listener_timeout : R.string.call_listener_timeout, false));
            } catch (SecurityException error) {
                Log.w("TabulaRemus", "Could not report call listening timeout", error);
            }
        }
    }

    @Override public void onDestroy() {
        synchronized (stateLock) {
            running = false;
            stateLock.notifyAll();
            if (worker != null) worker.shutdownNow();
            stopCallWorker();
            if (networkCallbackRegistered) {
                ((ConnectivityManager) getSystemService(Context.CONNECTIVITY_SERVICE))
                    .unregisterNetworkCallback(networkCallback);
                networkCallbackRegistered = false;
            }
        }

        super.onDestroy();
    }

    private void stopCallWorker() {
        if (callWorker != null) callWorker.shutdownNow();
        if (callTransport != null) {
            TransientCallTransport transport = callTransport;
            callTransport = null;
            new Thread(() -> {
                try {
                    transport.close();
                } catch (IOException error) {
                    Log.w("TabulaRemus", "Could not close the call listener", error);
                }
            }, "remus-call-listener-close").start();
        }
    }

    @Override public IBinder onBind(Intent intent) {
        return null;
    }

    static final class IdentityListener implements RemusConnection.Listener {
        @Override public void onConnected() { throw new IllegalStateException("Unexpected live connection"); }
        @Override public void onMessage(String text) { throw new IllegalStateException("Unexpected live message"); }
        @Override public void onError(String error) { throw new IllegalStateException(error); }
        @Override public void onClosed() {}
    }
}
