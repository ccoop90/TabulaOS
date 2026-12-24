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
import android.net.ConnectivityManager;
import android.net.NetworkCapabilities;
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
import java.util.Arrays;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

public final class ActiveCallService extends Service {
    static final String ACTION_OUTGOING = "org.tabula.remus.START_OUTGOING_CALL";
    static final String EXTRA_PEER = "org.tabula.remus.OUTGOING_PEER";
    static final String EXTRA_OUTGOING_ID = "org.tabula.remus.OUTGOING_ID";
    static volatile AutoRelayTransport.Connector outgoingConnector = AutoRelayTransport::connect;
    interface TurnRefresher {
        TurnSettings refresh(Network network, RemusConnection identity, String host, int port,
            String turnAddress, int turnPort) throws IOException;
    }
    static volatile TurnRefresher turnRefresher = AutoRelayTransport::refreshTurn;
    private static final String CHANNEL = "remus-active-call";
    static final String ACTION_CALL_HISTORY_CHANGED = "org.tabula.remus.CALL_HISTORY_CHANGED";
    private static final String ACTION_HANGUP = "org.tabula.remus.HANGUP_ACTIVE_CALL";
    private static final String EXTRA_CALL_ID = "org.tabula.remus.ACTIVE_CALL_ID";
    private static final int NOTIFICATION_ID = 4;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final ExecutorService sender = Executors.newSingleThreadExecutor();
    private final ExecutorService connector = Executors.newSingleThreadExecutor();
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
    private boolean waitingForContact;
    private boolean alertUnavailable;
    private OutgoingCallAlerts alerts;
    private boolean answered;

    interface Observer {
        void onCallStateChanged();
        void onCallEnded(String reason);
        void onMessageSaved();
        void onHistoryError();
        void onCallHistoryError();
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

        @Override public void onConnected() {
            main.post(() -> {
                if (connection != active || events != this || !waitingForContact) return;
                waitingForContact = false;
                if (alerts != null) alerts.connected();
                try {
                    startMedia(null);
                } catch (IOException | IllegalStateException | SecurityException error) {
                    Log.w("TabulaRemus", "Could not start outgoing call media", error);
                    finishCall(true, getString(R.string.call_failed, error.getMessage()));
                }
            });
        }
        @Override public void onDeliveryCapabilitiesChanged() {
            main.post(() -> {
                if (connection == active && events == this) {
                    if (observer != null) observer.onCallStateChanged();
                } else if (returned != null) {
                    returned.onDeliveryCapabilitiesChanged();
                }
            });
        }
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
            if (foreground && intent != null && ACTION_OUTGOING.equals(intent.getAction())) {
                String requested = intent.getStringExtra(EXTRA_OUTGOING_ID);
                if (id == null) startOutgoing(intent.getStringExtra(EXTRA_PEER), requested);
                else if (!id.equals(requested)) Log.w("TabulaRemus", "Ignoring a second outgoing call");
            }
            main.postDelayed(() -> {
                if (connection == null) stopSelf();
            }, 10_000);
        } catch (IOException | GeneralSecurityException | JSONException | ProviderException
                | IllegalStateException | SecurityException error) {
            Log.e("TabulaRemus", "Could not start active call service", error);
            if (connection != null) finishCall(false, getString(R.string.call_failed, error.getMessage()));
            else {
                endedReason = getString(R.string.call_failed, error.getMessage());
                foreground = false;
                stopForeground(STOP_FOREGROUND_REMOVE);
            }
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
            .setContentText(getString(historyError ? R.string.active_call_history_error
                : waitingForContact ? (alertUnavailable ? R.string.call_alert_send_unavailable
                    : R.string.call_waiting_contact) : R.string.active_call_text))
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

    private void startOutgoing(String peer, String id)
            throws IOException, GeneralSecurityException, JSONException {
        if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            throw new IOException("Microphone permission is required");
        }
        byte[] recipient = ConversationStore.peerBytes(peer);
        new CallSignal(id, "offer", "pending");
        JSONObject settings = new AppStore(this).load();
        JSONArray contacts = settings.has("contacts") ? settings.getJSONArray("contacts") : new JSONArray();
        boolean trusted = false;
        for (int i = 0; i < contacts.length(); i++) {
            if (peer.equalsIgnoreCase(contacts.getJSONObject(i).getString("key"))) trusted = true;
        }
        if (!trusted) throw new IOException("Call contact is unavailable");
        ConnectivityManager manager = (ConnectivityManager) getSystemService(Context.CONNECTIVITY_SERVICE);
        Network selected = manager.getActiveNetwork();
        NetworkCapabilities capabilities = selected == null ? null : manager.getNetworkCapabilities(selected);
        if (capabilities == null || !capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
                || capabilities.hasTransport(NetworkCapabilities.TRANSPORT_VPN)
                || (!capabilities.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)
                    && !capabilities.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR))) {
            throw new IOException(getString(R.string.relay_network_unavailable));
        }
        byte[] privateKey = new IdentityStore(this).loadExisting();
        RemusConnection active;
        RemusConnection.Listener initial = new CallListeningService.IdentityListener();
        try {
            active = new RemusConnection(initial, privateKey);
        } finally {
            Arrays.fill(privateKey, (byte) 0);
        }
        ConnectionEvents next = new ConnectionEvents(active, peer);
        active.transferListener(initial, next);
        connection = active;
        events = next;
        ownerToken = new Object();
        this.peer = peer;
        this.id = id;
        outgoing = true;
        answered = false;
        network = selected;
        turn = null;
        relay = true;
        automaticRelay = true;
        connected = false;
        waitingForContact = true;
        alertUnavailable = false;
        historyError = false;
        endedReason = null;
        alerts = new OutgoingCallAlerts(this, peer, ConversationStore.hex(active.publicKey()), id,
            () -> main.post(() -> {
                if (connection == active && waitingForContact) {
                    alertUnavailable = true;
                    try {
                        ((NotificationManager) getSystemService(Context.NOTIFICATION_SERVICE))
                            .notify(NOTIFICATION_ID, notification());
                    } catch (SecurityException error) {
                        Log.w("TabulaRemus", "Could not report call invitation failure", error);
                        finishCall(false, getString(R.string.active_call_notifications_required));
                    }
                    notifyState();
                }
            }));
        alerts.start();
        ((NotificationManager) getSystemService(Context.NOTIFICATION_SERVICE)).notify(NOTIFICATION_ID, notification());
        main.postDelayed(() -> {
            if (connection == active && id.equals(this.id) && !connected) {
                finishCall(true, getString(R.string.call_timeout));
            }
        }, 45_000);
        monitorNotifications(id);
        connector.execute(() -> {
            try {
                AutoRelayTransport.Connected link = outgoingConnector.connect(selected, active,
                    getString(R.string.default_relay_host), 41415, recipient,
                    getString(R.string.default_turn_address), 3479);
                main.post(() -> {
                    if (connection == active && id.equals(this.id)) turn = link.turn;
                });
                active.enableLiveDelivery(getApplicationContext(), recipient);
                boolean initiator = RelayTransport.initiatorFor(ConversationStore.hex(active.publicKey()), peer);
                new Thread(() -> active.run(link.socket, recipient, initiator), "remus-call-session").start();
            } catch (IOException | IllegalStateException | SecurityException error) {
                Log.w("TabulaRemus", "Could not connect outgoing call", error);
                main.post(() -> {
                    if (connection == active && id.equals(this.id)) {
                        finishCall(false, getString(R.string.call_could_not_connect));
                    }
                });
                active.close();
            }
        });
        notifyState();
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
        answered = false;
        this.network = network;
        this.turn = turn;
        this.relay = relay;
        this.automaticRelay = automaticRelay;
        waitingForContact = false;
        connected = false;
        historyError = false;
        endedReason = null;
        try {
            if (automaticRelay) {
                ((NotificationManager) getSystemService(Context.NOTIFICATION_SERVICE))
                    .notify(NOTIFICATION_ID, notification());
                connector.execute(() -> {
                    try {
                        TurnSettings fresh = turnRefresher.refresh(network, active,
                            getString(R.string.default_relay_host), 41415,
                            getString(R.string.default_turn_address), 3479);
                        main.post(() -> {
                            if (connection != active || !id.equals(this.id)) return;
                            this.turn = fresh;
                            try {
                                startMedia(offer);
                            } catch (IOException | IllegalStateException | SecurityException error) {
                                Log.w("TabulaRemus", "Could not start call media", error);
                                finishCall(true, getString(R.string.call_failed, error.getMessage()));
                            }
                        });
                    } catch (IOException | IllegalStateException | SecurityException error) {
                        Log.w("TabulaRemus", "Could not refresh call credentials", error);
                        main.post(() -> {
                            if (connection == active && id.equals(this.id)) {
                                finishCall(true, getString(R.string.call_failed, error.getMessage()));
                            }
                        });
                    }
                });
            } else startMedia(offer);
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
                    sender.execute(active::close);
                    throw new IOException("Could not restore connection owner", error);
                }
            } catch (IllegalStateException closed) {
                sender.execute(active::close);
                throw new IOException("Could not restore connection owner", error);
            }
            throw new IOException("Could not start call: " + error.getMessage(), error);
        }
        if (!outgoing) CallHistoryEvents.updateIncoming(this, peer, id, true);
    }

    private void startMedia(String offer) throws IOException {
        if (!notificationsAvailable(this)) throw new IOException("Call notifications are unavailable");
        String currentId = id;
        RemusConnection active = connection;
        ((NotificationManager) getSystemService(Context.NOTIFICATION_SERVICE)).notify(NOTIFICATION_ID, notification());
        voice = new VoiceCall(this, network, active.localAddress(), active.remoteAddress(), turn,
            new VoiceCall.Listener() {
                @Override public void onDescription(String type, String sdp) {
                    if (connection == active && currentId.equals(id)) {
                        sendSignal(currentId, type, sdp);
                        if (outgoing && type.equals("offer")) retryOffer(active, currentId, sdp);
                    }
                }
                @Override public void onConnected() {
                    if (connection != active || !currentId.equals(id)) return;
                    connected = true;
                    notifyState();
                }
                @Override public void onFailure(String error) {
                    if (connection == active && currentId.equals(id)) {
                        finishCall(true, getString(R.string.call_failed, error));
                    }
                }
            });
        if (outgoing) voice.makeOffer();
        else voice.answer(offer);
        notifyState();
    }

    private void retryOffer(RemusConnection active, String callId, String sdp) {
        main.postDelayed(() -> {
            if (connection != active || !callId.equals(id) || connected || answered) return;
            sendSignal(callId, "offer", sdp);
            retryOffer(active, callId, sdp);
        }, 3_000);
    }

    boolean hasCall() { return connection != null; }
    boolean waitingForContact() { return waitingForContact; }
    boolean alertUnavailable() { return alertUnavailable; }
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
            if (signal.id.equals(id) && !outgoing) return;
            sendSignal(signal.id, "decline", "");
        } else if (signal.id.equals(id)) {
            if (signal.type.equals("answer") && outgoing && !connected && voice != null) {
                if (answered) return;
                answered = true;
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
        recordCallHistory(peer, oldId, outgoing, connected);
        id = null;
        if (alerts != null) {
            alerts.close();
            alerts = null;
        }
        boolean wasWaiting = waitingForContact;
        waitingForContact = false;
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
        if (notifyPeer && active.isConnected()) sendSignal(oldId, "hangup", "");
        boolean unattended = observer == null;
        if (wasWaiting) {
            connection = null;
            sender.execute(active::close);
        }
        if (observer != null) observer.onCallEnded(reason);
        if (connection == active) {
            connection = null;
            sender.execute(active::close);
            main.postDelayed(() -> new Thread(active::close, "remus-call-close").start(), 5_000);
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

    private void recordCallHistory(String contact, String callId, boolean outgoingCall, boolean connectedCall) {
        synchronized (CallHistoryEvents.CONSENT_LOCK) {
            try {
                if (!CallHistoryEvents.enabled(this)) return;
                byte[] id = CallSignal.idBytes(callId);
                long finished = System.currentTimeMillis();
                ConversationStore.HISTORY_WORKER.execute(() -> {
                    try (CallHistoryStore store = new CallHistoryStore(this)) {
                        store.finish(contact, id, finished, outgoingCall, connectedCall);
                        store.load(finished);
                        CallHistoryEvents.changed(this, false);
                    } catch (IOException | GeneralSecurityException | SQLiteException | ProviderException error) {
                        Log.e("TabulaRemus", "Could not save call history", error);
                        main.post(this::reportCallHistoryError);
                    }
                });
            } catch (IOException | GeneralSecurityException | JSONException | ProviderException error) {
                Log.e("TabulaRemus", "Could not read call history preference", error);
                reportCallHistoryError();
            }
        }
    }

    private void reportCallHistoryError() {
        if (observer != null) {
            observer.onCallHistoryError();
            return;
        }
        try {
            Notification failed = new Notification.Builder(this, CHANNEL)
                .setSmallIcon(R.drawable.ic_call_notification)
                .setContentTitle(getString(R.string.call_history_save_failed))
                .setVisibility(Notification.VISIBILITY_PRIVATE)
                .setAutoCancel(true)
                .build();
            ((NotificationManager) getSystemService(Context.NOTIFICATION_SERVICE)).notify(6, failed);
        } catch (SecurityException error) {
            Log.w("TabulaRemus", "Could not report call history error", error);
        }
    }

    @Override public void onDestroy() {
        if (connection != null) finishCall(false, getString(R.string.call_connection_lost));
        observer = null;
        connector.shutdownNow();
        sender.shutdown();
        super.onDestroy();
    }

    @Override public IBinder onBind(Intent intent) { return binder; }
}
