package org.tabula.remus;

import android.content.Context;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.os.SystemClock;
import android.util.Log;

import java.io.IOException;
import java.security.GeneralSecurityException;
import java.security.ProviderException;
import java.util.Arrays;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.TimeUnit;

final class OutgoingCallAlerts implements AutoCloseable {
    private final Context context;
    private final String peer;
    private final String sender;
    private final byte[] id;
    private final long created = System.currentTimeMillis();
    private final long deadline = SystemClock.elapsedRealtime() + 45_000;
    private final Runnable unavailable;
    private final ScheduledExecutorService worker = Executors.newSingleThreadScheduledExecutor();
    private volatile boolean inviting = true;
    private boolean closed;

    OutgoingCallAlerts(Context context, String peer, String sender, String id, Runnable unavailable)
            throws IOException {
        this.context = context.getApplicationContext();
        this.peer = peer;
        this.sender = sender;
        this.id = CallSignal.idBytes(id);
        this.unavailable = unavailable;
    }

    void start() { worker.execute(this::invite); }

    void connected() { inviting = false; }

    private void invite() {
        if (!inviting || SystemClock.elapsedRealtime() >= deadline) return;
        try {
            if (!send(OfflinePayload.call(id, created))) unavailable.run();
        } catch (IOException | GeneralSecurityException | ProviderException | IllegalStateException error) {
            Log.w("TabulaRemus", "Could not send transient call invitation", error);
            unavailable.run();
        }
        if (inviting) worker.schedule(this::invite, 3, TimeUnit.SECONDS);
    }

    private boolean send(OfflinePayload payload) throws IOException, GeneralSecurityException {
        ConnectivityManager manager = (ConnectivityManager) context.getSystemService(Context.CONNECTIVITY_SERVICE);
        Network network = manager.getActiveNetwork();
        NetworkCapabilities capabilities = network == null ? null : manager.getNetworkCapabilities(network);
        if (capabilities == null || !capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
                || capabilities.hasTransport(NetworkCapabilities.TRANSPORT_VPN)
                || (!capabilities.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)
                    && !capabilities.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR))) {
            throw new IOException("No supported network for call invitation");
        }
        byte[] privateKey = new IdentityStore(context).loadExisting();
        RemusConnection identity;
        try {
            identity = new RemusConnection(new CallListeningService.IdentityListener(), privateKey);
        } finally {
            Arrays.fill(privateKey, (byte) 0);
        }
        try (identity; TransientCallTransport transport = CallListeningService.callTransportFactory.create(
                network, identity, context.getString(R.string.default_relay_host), 41415)) {
            if (!sender.equals(ConversationStore.hex(identity.publicKey()))) {
                throw new IOException("Call identity changed");
            }
            byte[] plaintext = payload.encode();
            try {
                byte[] recipient = ConversationStore.peerBytes(peer);
                return transport.send(recipient, payload.id, identity.sealOffline(recipient, plaintext));
            } finally {
                Arrays.fill(plaintext, (byte) 0);
            }
        }
    }

    @Override public synchronized void close() {
        if (closed) return;
        closed = true;
        inviting = false;
        worker.execute(() -> cancel(null, 0));
    }

    private void cancel(OfflinePayload cancellation, int accepted) {
        if (SystemClock.elapsedRealtime() >= deadline) {
            worker.shutdown();
            return;
        }
        try {
            if (cancellation == null) {
                cancellation = OfflinePayload.cancelCall(CallSignal.idBytes(CallSignal.newId()), System.currentTimeMillis(), id);
            }
            if (send(cancellation)) accepted++;
        } catch (IOException | GeneralSecurityException | ProviderException | IllegalStateException error) {
            Log.w("TabulaRemus", "Could not cancel transient call invitation", error);
        }
        if (accepted >= 2) {
            worker.shutdown();
        } else {
            OfflinePayload event = cancellation;
            int count = accepted;
            worker.schedule(() -> cancel(event, count), 3, TimeUnit.SECONDS);
        }
    }
}
