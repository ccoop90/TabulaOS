package org.tabula.remus;

import android.content.Context;
import android.content.Intent;
import android.util.Log;

import org.json.JSONException;

import java.io.IOException;
import java.security.GeneralSecurityException;
import java.util.Map;

final class BackgroundDeliveryListener implements MailboxSynchronizer.Listener {
    static final String ACTION_HISTORY_CHANGED = "org.tabula.remus.BACKGROUND_HISTORY_CHANGED";
    static final String EXTRA_PEER = "org.tabula.remus.HISTORY_PEER";
    interface State {
        boolean running();
        boolean notificationsAvailable();
        Map<String, String> contacts() throws IOException, GeneralSecurityException, JSONException;
    }

    private final Context context;
    private final Object stateLock;
    private final State state;
    private final Map<String, String> contacts;
    private final CallNotifications calls;
    private final MessageNotifications messages;

    BackgroundDeliveryListener(Context context, Object stateLock, State state, Map<String, String> contacts,
            CallNotifications calls, MessageNotifications messages) {
        this.context = context.getApplicationContext();
        this.stateLock = stateLock;
        this.state = state;
        this.contacts = contacts;
        this.calls = calls;
        this.messages = messages;
    }

    @Override public void onMessage(String peer, long id, String text) throws IOException {
        synchronized (stateLock) {
            verifyContact(peer);
            historyChanged(peer);
            messages.show(peer, id);
        }
    }

    @Override public void onReceipt(String peer) {
        historyChanged(peer);
    }

    private void historyChanged(String peer) {
        context.sendBroadcast(new Intent(ACTION_HISTORY_CHANGED).setPackage(context.getPackageName())
            .putExtra(EXTRA_PEER, peer), CallListeningService.EVENT_PERMISSION);
    }

    @Override public void onRemovedContact() {
        Log.w("TabulaRemus", "Discarded a mailbox item from a removed contact");
    }

    @Override public void onIncomingCall(String peer, byte[] id, long expires) throws IOException {
        synchronized (stateLock) {
            String alias = verifyContact(peer);
            calls.show(peer, id, alias, expires);
        }
    }

    @Override public void onCallEnded(String peer, byte[] id) throws IOException {
        synchronized (stateLock) {
            if (!state.running()) throw new IOException("Background delivery stopped");
            calls.cancel(peer, id);
            CallHistoryEvents.stopped(context, peer, id);
            context.sendBroadcast(new Intent(CallListeningService.ACTION_CALL_ENDED)
                .setPackage(context.getPackageName())
                .putExtra(CallNotifications.EXTRA_PEER, peer)
                .putExtra(CallNotifications.EXTRA_CALL_ID, id), CallListeningService.EVENT_PERMISSION);
        }
    }

    private String verifyContact(String peer) throws IOException {
        if (!state.running()) throw new IOException("Background delivery stopped");
        if (!state.notificationsAvailable()) throw new IOException("Background notifications are unavailable");
        String alias;
        try {
            alias = state.contacts().get(peer);
        } catch (GeneralSecurityException | JSONException error) {
            throw new IOException("Could not verify delivery contact", error);
        }
        if (alias == null || !alias.equals(contacts.get(peer))) {
            throw new IOException("Contact changed during synchronization");
        }
        return alias;
    }
}
