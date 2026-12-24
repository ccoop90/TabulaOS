package org.tabula.remus;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.content.Context;
import android.content.Intent;
import android.database.sqlite.SQLiteException;
import android.util.Log;

import org.json.JSONException;
import org.json.JSONObject;

import java.io.IOException;
import java.security.GeneralSecurityException;
import java.security.ProviderException;

final class CallHistoryEvents {
    static final Object CONSENT_LOCK = new Object();
    static final String EXTRA_ERROR = "org.tabula.remus.CALL_HISTORY_ERROR";
    private static final String CHANNEL = "remus-call-history-errors";

    static void incoming(Context context, String peer, byte[] id, long expires) {
        Context app = context.getApplicationContext();
        long now = System.currentTimeMillis();
        if (now >= expires) return;
        byte[] callId = id.clone();
        synchronized (CONSENT_LOCK) {
            try {
                if (!enabled(app)) return;
                ConversationStore.HISTORY_WORKER.execute(() -> {
                    try (CallHistoryStore store = new CallHistoryStore(app)) {
                        store.incoming(peer, callId, now, expires);
                        store.load(System.currentTimeMillis());
                        changed(app, false);
                    } catch (IOException | GeneralSecurityException | SQLiteException | ProviderException error) {
                        failure(app, error);
                    }
                });
            } catch (IOException | GeneralSecurityException | JSONException | ProviderException error) {
                failure(app, error);
            }
        }
    }

    static boolean enabled(Context context) throws IOException, GeneralSecurityException, JSONException {
        JSONObject settings = new AppStore(context).load();
        return settings.has(CallHistoryStore.ENABLED) && settings.getBoolean(CallHistoryStore.ENABLED);
    }

    static void stopped(Context context, String peer, byte[] id) {
        Context app = context.getApplicationContext();
        byte[] callId = id.clone();
        synchronized (CONSENT_LOCK) {
            try {
                if (!enabled(app)) return;
                long now = System.currentTimeMillis();
                ConversationStore.HISTORY_WORKER.execute(() -> {
                    try (CallHistoryStore store = new CallHistoryStore(app)) {
                        store.stopRinging(peer, callId, now);
                        changed(app, false);
                    } catch (IOException | GeneralSecurityException | SQLiteException | ProviderException error) {
                        failure(app, error);
                    }
                });
            } catch (IOException | GeneralSecurityException | JSONException | ProviderException error) {
                failure(app, error);
            }
        }
    }

    static void stopped(Context context, String peer, String id) {
        try {
            stopped(context, peer, CallSignal.idBytes(id));
        } catch (IOException error) {
            failure(context.getApplicationContext(), error);
        }
    }

    static void updateIncoming(Context context, String peer, String id, boolean started) {
        Context app = context.getApplicationContext();
        synchronized (CONSENT_LOCK) {
            try {
                if (!enabled(app)) return;
                byte[] callId = CallSignal.idBytes(id);
                long now = System.currentTimeMillis();
                ConversationStore.HISTORY_WORKER.execute(() -> {
                    try (CallHistoryStore store = new CallHistoryStore(app)) {
                        if (started) store.activate(peer, callId, now);
                        else store.finish(peer, callId, now, false, false);
                        store.load(System.currentTimeMillis());
                        changed(app, false);
                    } catch (IOException | GeneralSecurityException | SQLiteException | ProviderException error) {
                        failure(app, error);
                    }
                });
            } catch (IOException | GeneralSecurityException | JSONException | ProviderException error) {
                failure(app, error);
            }
        }
    }

    static void changed(Context context, boolean error) {
        context.sendBroadcast(new Intent(ActiveCallService.ACTION_CALL_HISTORY_CHANGED)
            .setPackage(context.getPackageName()).putExtra(EXTRA_ERROR, error),
            CallListeningService.EVENT_PERMISSION);
    }

    private static void failure(Context context, Exception error) {
        Log.e("TabulaRemus", "Could not save incoming call history", error);
        changed(context, true);
        try {
            NotificationManager manager = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
            manager.createNotificationChannel(new NotificationChannel(CHANNEL,
                context.getString(R.string.call_history_error_channel), NotificationManager.IMPORTANCE_LOW));
            manager.notify(6, new Notification.Builder(context, CHANNEL)
                .setSmallIcon(R.drawable.ic_call_notification)
                .setContentTitle(context.getString(R.string.call_history_save_failed))
                .setVisibility(Notification.VISIBILITY_PRIVATE)
                .setAutoCancel(true)
                .build());
        } catch (SecurityException denied) {
            Log.w("TabulaRemus", "Could not report call history error", denied);
        }
    }

    private CallHistoryEvents() {}
}
