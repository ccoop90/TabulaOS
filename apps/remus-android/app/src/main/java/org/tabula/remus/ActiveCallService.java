package org.tabula.remus;

import android.Manifest;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.content.pm.PackageManager;
import android.database.sqlite.SQLiteException;
import android.net.Network;
import android.net.Uri;
import android.os.Binder;
import android.os.Build;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.util.Log;

import java.io.IOException;
import java.security.GeneralSecurityException;
import java.security.ProviderException;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

public final class ActiveCallService extends Service {
    private static final String CHANNEL = "remus-active-call";
    private static final String ACTION_HANGUP = "org.tabula.remus.HANGUP_ACTIVE_CALL";
    private static final String EXTRA_CALL_ID = "org.tabula.remus.ACTIVE_CALL_ID";
    private static final int NOTIFICATION_ID = 4;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final ExecutorService sender = Executors.newSingleThreadExecutor();
    private final IBinder binder = new LocalBinder();
    private RemusConnection connection;
    private VoiceCall voice;
    private Observer observer;
    private ConnectionEvents events;
    private Object ownerToken;
    private String peer;
    private String id;
    private boolean outgoing;
    private boolean connected;
    private boolean muted;
    private boolean speaker;
    private boolean foreground;
    private boolean historyError;
    private boolean startFinished;
    private Runnable ready;
    private Network network;
    private TurnSettings turn;
    private boolean relay;
    private boolean automaticRelay;
    private String endedReason;

    interface Observer {
        void onCallStateChanged();
        void onCallEnded(String reason);
        void onMessageSaved();
        void onHistoryError();
    }

    final class LocalBinder extends Binder {
        ActiveCallService service() { return ActiveCallService.this; }
    }

    private final class ConnectionEvents implements RemusConnection.Listener {
        private final RemusConnection active;
        private final String contact;
        private RemusConnection.Listener returned;

        ConnectionEvents(RemusConnection active, String contact) {
            this.active = active;
            this.contact = contact;
        }

        @Override public void onConnected() {}
        @Override public void onMessage(String text) {
            main.post(() -> {
                if ((connection != active || events != this) && returned != null) returned.onMessage(text);
                else saveMessage(contact, text);
            });
        }
        @Override public void onCallSignal(CallSignal signal) {
            main.post(() -> {
                if (connection == active && events == this) receiveSignal(signal);
                else if (returned != null) returned.onCallSignal(signal);
            });
        }
        @Override public void onError(String error) {
            main.post(() -> {
                if (connection == active && events == this) finishCall(false, getString(R.string.call_connection_lost));
                else if (returned != null) returned.onError(error);
            });
        }
        @Override public void onClosed() {
            main.post(() -> {
                if (connection == active && events == this) finishCall(false, getString(R.string.call_connection_lost));
                else if (returned != null) returned.onClosed();
            });
        }
    }

    @Override public void onCreate() {
        super.onCreate();
        NotificationManager manager = (NotificationManager) getSystemService(Context.NOTIFICATION_SERVICE);
        manager.createNotificationChannel(new NotificationChannel(CHANNEL,
            getString(R.string.active_call_channel), NotificationManager.IMPORTANCE_LOW));
    }

    @Override public int onStartCommand(Intent intent, int flags, int startId) {
        if (intent != null && ACTION_HANGUP.equals(intent.getAction())) {
            if (id != null && id.equals(intent.getStringExtra(EXTRA_CALL_ID))) {
                finishCall(true, getString(R.string.call_ended));
            } else if (connection == null && !foreground) {
                stopSelf(startId);
            }
            return START_NOT_STICKY;
        }
        try {
            Notification notification = notification();
            if (Build.VERSION.SDK_INT >= 30) {
                startForeground(NOTIFICATION_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE);
            } else if (Build.VERSION.SDK_INT >= 29) {
                startForeground(NOTIFICATION_ID, notification, 0);
            } else {
                startForeground(NOTIFICATION_ID, notification);
            }
            foreground = true;
            if (!notificationsAvailable(this)) {
                foreground = false;
                stopForeground(STOP_FOREGROUND_REMOVE);
                stopSelf(startId);
            }
            main.postDelayed(() -> {
                if (connection == null) stopSelf();
            }, 10_000);
        } catch (IllegalStateException | SecurityException error) {
            Log.e("TabulaRemus", "Could not start active call service", error);
            stopSelf(startId);
        }
        startFinished = true;
        if (ready != null) {
            Runnable waiting = ready;
            ready = null;
            waiting.run();
        }
        return START_NOT_STICKY;
    }

    void whenReady(Runnable waiting) {
        if (foreground || startFinished) waiting.run();
        else ready = waiting;
    }

    void prepareStart() {
        if (!foreground) startFinished = false;
    }

    void clearReady() { ready = null; }

    void stopIfIdle() {
        if (connection == null && foreground) {
            stopForeground(STOP_FOREGROUND_REMOVE);
            foreground = false;
            stopSelf();
        }
    }

    static boolean notificationsAvailable(Context context) {
        NotificationManager manager = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
        NotificationChannel channel = manager.getNotificationChannel(CHANNEL);
        return (Build.VERSION.SDK_INT < 33
                || context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS)
                    == PackageManager.PERMISSION_GRANTED)
            && manager.areNotificationsEnabled()
            && (channel == null || channel.getImportance() != NotificationManager.IMPORTANCE_NONE);
    }

    private Notification notification() {
        Intent open = new Intent(this, MainActivity.class)
            .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        Notification.Builder builder = new Notification.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_call_notification)
            .setContentTitle(getString(R.string.active_call_title))
            .setContentText(getString(historyError ? R.string.active_call_history_error : R.string.active_call_text))
            .setContentIntent(PendingIntent.getActivity(this, 0, open, PendingIntent.FLAG_IMMUTABLE))
            .setCategory(Notification.CATEGORY_CALL)
            .setVisibility(Notification.VISIBILITY_PRIVATE)
            .setOngoing(true)
            .setOnlyAlertOnce(true);
        if (id != null) {
            Intent hangup = new Intent(this, ActiveCallService.class).setAction(ACTION_HANGUP)
                .setData(Uri.parse("remus-active-call:" + id)).putExtra(EXTRA_CALL_ID, id);
            builder.addAction(new Notification.Action.Builder(null, getString(R.string.call_hangup),
                PendingIntent.getService(this, 0, hangup, PendingIntent.FLAG_IMMUTABLE)).build());
        }
        if (Build.VERSION.SDK_INT >= 31) {
            builder.setForegroundServiceBehavior(Notification.FOREGROUND_SERVICE_IMMEDIATE);
        }
        return builder.build();
    }

    void startCall(RemusConnection active, RemusConnection.Listener previous, Object token, String peer, String id,
            boolean outgoing, String offer, Network network, TurnSettings turn, boolean relay,
            boolean automaticRelay) throws IOException {
        if (!foreground || connection != null || !active.isConnected()) {
            throw new IOException("Active call service is unavailable");
        }
        ConversationStore.peerBytes(peer);
        new CallSignal(id, outgoing ? "offer" : "answer", "pending");
        if (!outgoing && (offer == null || offer.isEmpty())) throw new IOException("Incoming call offer is missing");
        ConnectionEvents next = new ConnectionEvents(active, peer);
        if (!active.transferListener(previous, next)) throw new IOException("Connection owner changed");
        events = next;
        ownerToken = token;
        connection = active;
        this.peer = peer;
        this.id = id;
        this.outgoing = outgoing;
        this.network = network;
        this.turn = turn;
        this.relay = relay;
        this.automaticRelay = automaticRelay;
        historyError = false;
        endedReason = null;
        try {
            if (!notificationsAvailable(this)) throw new IOException("Call notifications are unavailable");
            ((NotificationManager) getSystemService(Context.NOTIFICATION_SERVICE)).notify(NOTIFICATION_ID, notification());
            voice = new VoiceCall(this, network, active.localAddress(), active.remoteAddress(), turn,
                new VoiceCall.Listener() {
                    @Override public void onDescription(String type, String sdp) { sendSignal(id, type, sdp); }
                    @Override public void onConnected() {
                        connected = true;
                        notifyState();
                    }
                    @Override public void onFailure(String error) {
                        finishCall(true, getString(R.string.call_failed, error));
                    }
                });
            if (outgoing) voice.makeOffer();
            else voice.answer(offer);
            main.postDelayed(() -> {
                if (id.equals(ActiveCallService.this.id) && !connected) {
                    finishCall(true, getString(R.string.call_timeout));
                }
            }, 45_000);
            monitorNotifications(id);
            notifyState();
        } catch (IOException | RuntimeException error) {
            if (voice != null) {
                try {
                    voice.close();
                } catch (IOException closeError) {
                    error.addSuppressed(closeError);
                }
                voice = null;
            }
            connection = null;
            this.id = null;
            next.returned = previous;
            try {
                if (!active.transferListener(next, previous)) {
                    active.close();
                    throw new IOException("Could not restore connection owner", error);
                }
            } catch (IllegalStateException closed) {
                active.close();
                throw new IOException("Could not restore connection owner", error);
            }
            throw new IOException("Could not start call: " + error.getMessage(), error);
        }
    }

    boolean hasCall() { return connection != null; }
    String peer() { return peer; }
    String callId() { return id; }
    boolean isConnected() { return connected; }
    boolean isMuted() { return muted; }
    boolean isSpeaker() { return speaker; }
    RemusConnection connection() { return connection; }
    Network network() { return network; }
    TurnSettings turn() { return turn; }
    boolean relay() { return relay; }
    boolean automaticRelay() { return automaticRelay; }
    boolean ownsToken(Object token) { return ownerToken == token; }
    String endedReason() { return endedReason; }

    void setObserver(Observer observer) { this.observer = observer; }

    void setMuted(boolean value) {
        if (voice != null) {
            voice.setMuted(value);
            muted = value;
            notifyState();
        }
    }

    void setSpeaker(boolean value) {
        if (voice != null) {
            voice.setSpeaker(value);
            speaker = value;
            notifyState();
        }
    }

    void hangup() { finishCall(true, getString(R.string.call_ended)); }
    void endCall(boolean notifyPeer, String reason) { finishCall(notifyPeer, reason); }
    void acceptForwardedSignal(CallSignal signal) { receiveSignal(signal); }
    void acceptForwardedClosed() { finishCall(false, getString(R.string.call_connection_lost)); }

    RemusConnection releaseConnection(RemusConnection.Listener next) {
        RemusConnection active = connection;
        if (active == null) return null;
        if (!active.transferListener(events, next)) throw new IllegalStateException("Connection owner changed");
        events.returned = next;
        connection = null;
        return active;
    }

    private void receiveSignal(CallSignal signal) {
        if (signal.type.equals("offer")) {
            sendSignal(signal.id, "decline", "");
        } else if (signal.id.equals(id)) {
            if (signal.type.equals("answer") && outgoing && !connected && voice != null) {
                try {
                    voice.receiveAnswer(signal.payload);
                } catch (IOException | IllegalStateException error) {
                    finishCall(true, getString(R.string.call_failed, error.getMessage()));
                }
            } else if (signal.type.equals("decline") || signal.type.equals("hangup")) {
                finishCall(false, getString(signal.type.equals("decline")
                    ? R.string.call_peer_declined : R.string.call_peer_ended));
            }
        }
    }

    private void sendSignal(String callId, String type, String payload) {
        RemusConnection active = connection;
        if (active == null) return;
        sender.execute(() -> {
            try {
                active.sendCallSignal(new CallSignal(callId, type, payload));
            } catch (IOException | IllegalStateException error) {
                Log.w("TabulaRemus", "Could not send call signal", error);
                main.post(() -> {
                    if (connection == active && callId.equals(id)) {
                        finishCall(false, getString(R.string.call_failed, error.getMessage()));
                    }
                });
            }
        });
    }

    private void saveMessage(String contact, String text) {
        ConversationStore.HISTORY_WORKER.execute(() -> {
            try (ConversationStore store = new ConversationStore(this)) {
                store.append(contact, false, text);
                main.post(() -> { if (observer != null) observer.onMessageSaved(); });
            } catch (IOException | GeneralSecurityException | SQLiteException | ProviderException error) {
                Log.e("TabulaRemus", "Could not save message during call", error);
                main.post(() -> {
                    if (observer != null) observer.onHistoryError();
                    if (connection != null) {
                        historyError = true;
                        try {
                            ((NotificationManager) getSystemService(Context.NOTIFICATION_SERVICE))
                                .notify(NOTIFICATION_ID, notification());
                        } catch (SecurityException notifyError) {
                            Log.w("TabulaRemus", "Could not report call history error", notifyError);
                        }
                    } else if (observer == null) {
                        try {
                            Notification failed = new Notification.Builder(this, CHANNEL)
                                .setSmallIcon(R.drawable.ic_call_notification)
                                .setContentTitle(getString(R.string.history_save_failed))
                                .setVisibility(Notification.VISIBILITY_PRIVATE)
                                .setAutoCancel(true)
                                .build();
                            ((NotificationManager) getSystemService(Context.NOTIFICATION_SERVICE))
                                .notify(5, failed);
                        } catch (SecurityException notifyError) {
                            Log.w("TabulaRemus", "Could not report call history error", notifyError);
                        }
                    }
                });
            }
        });
    }

    private void notifyState() {
        if (observer != null) observer.onCallStateChanged();
    }

    private void monitorNotifications(String callId) {
        main.postDelayed(() -> {
            if (!callId.equals(id)) return;
            if (!notificationsAvailable(this)) {
                Log.w("TabulaRemus", "Ending call because notifications are unavailable");
                finishCall(true, getString(R.string.active_call_notifications_required));
            } else {
                monitorNotifications(callId);
            }
        }, 5_000);
    }

    private void finishCall(boolean notifyPeer, String reason) {
        if (connection == null || id == null) return;
        RemusConnection active = connection;
        String oldId = id;
        id = null;
        if (voice != null) {
            try {
                voice.close();
            } catch (IOException error) {
                reason = getString(R.string.call_failed, error.getMessage());
            }
            voice = null;
        }
        connected = false;
        endedReason = reason;
        if (notifyPeer) sendSignal(oldId, "hangup", "");
        boolean unattended = observer == null;
        if (observer != null) observer.onCallEnded(reason);
        if (connection == active) {
            connection = null;
            sender.execute(active::close);
            main.postDelayed(active::close, 5_000);
        }
        stopForeground(STOP_FOREGROUND_REMOVE);
        foreground = false;
        if (unattended) {
            try {
                Intent open = new Intent(this, MainActivity.class)
                    .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP | Intent.FLAG_ACTIVITY_SINGLE_TOP);
                Notification ended = new Notification.Builder(this, CHANNEL)
                    .setSmallIcon(R.drawable.ic_call_notification)
                    .setContentTitle(getString(R.string.call_ended))
                    .setContentText(reason)
                    .setContentIntent(PendingIntent.getActivity(this, 0, open, PendingIntent.FLAG_IMMUTABLE))
                    .setVisibility(Notification.VISIBILITY_PRIVATE)
                    .setAutoCancel(true)
                    .build();
                ((NotificationManager) getSystemService(Context.NOTIFICATION_SERVICE)).notify(NOTIFICATION_ID, ended);
            } catch (SecurityException error) {
                Log.w("TabulaRemus", "Could not report call completion", error);
            }
        }
        stopSelf();
    }

    @Override public void onDestroy() {
        if (connection != null) finishCall(false, getString(R.string.call_connection_lost));
        observer = null;
        sender.shutdown();
        super.onDestroy();
    }

    @Override public IBinder onBind(Intent intent) { return binder; }
}
