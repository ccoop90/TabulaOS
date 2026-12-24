package org.tabula.remus;

import android.content.Context;
import android.content.Intent;
import android.database.sqlite.SQLiteException;
import android.os.SystemClock;
import android.util.Log;

import org.json.JSONException;
import org.json.JSONObject;

import java.io.IOException;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.security.MessageDigest;
import java.security.ProviderException;
import java.security.SecureRandom;
import java.util.Arrays;
import java.util.Base64;
import java.util.HashMap;
import java.util.Map;
import java.util.UUID;
import java.util.concurrent.Executors;
import java.util.concurrent.RejectedExecutionException;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.Semaphore;
import java.util.concurrent.TimeUnit;
import java.util.function.Supplier;
import java.util.function.LongSupplier;

final class LiveDelivery implements AutoCloseable {
    private static final String HELLO = "Remus delivery compatibility check. Update Remus for delivery receipts. [delivery-v1:";
    private static final String READY = "Remus delivery compatibility confirmation [delivery-v1:";
    private static final String FRAME = "\u0000tabula-remus-delivery:1:";
    private static final String NATIVE_SOCIAL = "\u0000tabula-remus-social:1:";
    private static final int MAX_FRAME = 24_576;
    private static final long HEARTBEAT_TIMEOUT_MS = 45_000;
    private final Context context;
    private final RemusConnection connection;
    private final byte[] peer;
    private final String peerHex;
    private final Supplier<ConversationStore> stores;
    private final SettingsSupplier settings;
    private final LongSupplier clock;
    private final String challenge = newSocialChallenge();
    private final SecureRandom random = new SecureRandom();
    private final ScheduledExecutorService worker = Executors.newSingleThreadScheduledExecutor();
    private final Semaphore incoming = new Semaphore(128);
    private final Map<String, Long> sentAt = new HashMap<>();
    private boolean offered;
    private String heartbeat;
    private long heartbeatSentAt;
    private volatile boolean compatible;
    private volatile boolean socialCompatible;
    private volatile boolean nativeSocialCompatible;
    private volatile boolean negotiating = true;

    LiveDelivery(Context context, RemusConnection connection, byte[] peer) {
        this(context, connection, peer, () -> new ConversationStore(context),
            () -> new AppStore(context).load(), System::currentTimeMillis);
    }

    LiveDelivery(Context context, RemusConnection connection, byte[] peer, Supplier<ConversationStore> stores) {
        this(context, connection, peer, stores,
            () -> new AppStore(context).load(), System::currentTimeMillis);
    }

    LiveDelivery(Context context, RemusConnection connection, byte[] peer, Supplier<ConversationStore> stores,
            LongSupplier clock) {
        this(context, connection, peer, stores, () -> new AppStore(context).load(), clock);
    }

    LiveDelivery(Context context, RemusConnection connection, byte[] peer,
            Supplier<ConversationStore> stores, SettingsSupplier settings, LongSupplier clock) {
        this.context = context.getApplicationContext();
        this.connection = connection;
        this.peer = peer.clone();
        this.peerHex = ConversationStore.hex(peer);
        this.stores = stores;
        this.settings = settings;
        this.clock = clock;
    }

    void start() {
        worker.execute(() -> runSafely(() -> {
            connection.sendDeliveryNotice(HELLO + challenge + "]");
            offered = true;
        }));
        worker.schedule(() -> {
            negotiating = false;
            connection.deliveryCapabilitiesChanged();
        }, 3, TimeUnit.SECONDS);
        worker.scheduleWithFixedDelay(() -> runSafely(this::sync), 0, 15, TimeUnit.SECONDS);
        worker.scheduleWithFixedDelay(() -> runSafely(this::checkHeartbeat), 15, 15, TimeUnit.SECONDS);
    }

    boolean receive(String text) throws IOException {
        boolean hello = isNotice(text, HELLO);
        boolean ready = isNotice(text, READY);
        boolean nativeSocial = text.startsWith(NATIVE_SOCIAL);
        if (!hello && !ready && !text.startsWith(FRAME) && !nativeSocial) return false;
        if (!incoming.tryAcquire()) throw new IOException("Too many pending delivery frames");
        try {
            worker.execute(() -> {
                try {
                    runSafely(() -> {
                        if (hello) {
                            compatible = true;
                            String peerChallenge = noticeId(text, HELLO);
                            if (isSocialChallenge(peerChallenge)
                                    || isNativeSocialChallenge(peerChallenge)) socialCompatible = true;
                            if (isNativeSocialChallenge(peerChallenge)) nativeSocialCompatible = true;
                            negotiating = false;
                            connection.sendDeliveryNotice(READY + noticeId(text, HELLO) + "]");
                            connection.deliveryCapabilitiesChanged();
                            sync();
                        } else if (ready) {
                            String response = noticeId(text, READY);
                            if (heartbeat != null && heartbeat.equals(response)) heartbeat = null;
                            if (offered && challenge.equals(response)) {
                                compatible = true;
                                negotiating = false;
                                connection.deliveryCapabilitiesChanged();
                                sync();
                            }
                        } else if (nativeSocial) {
                            receiveNativeSocial(text);
                        } else {
                            receiveFrame(text);
                        }
                    });
                } finally {
                    incoming.release();
                }
            });
        } catch (RejectedExecutionException error) {
            incoming.release();
            throw new IOException("Delivery processing stopped", error);
        }
        return true;
    }

    private void checkHeartbeat() throws IOException {
        if (!compatible || !connection.isConnected()) return;
        long now = SystemClock.elapsedRealtime();
        if (heartbeat != null) {
            if (now - heartbeatSentAt >= HEARTBEAT_TIMEOUT_MS) {
                Log.w("TabulaRemus", "Peer connection timed out");
                connection.close();
            }
            return;
        }
        heartbeat = UUID.randomUUID().toString().replace("-", "");
        heartbeatSentAt = now;
        connection.sendDeliveryNotice(HELLO + heartbeat + "]");
    }

    private void sync() throws IOException, GeneralSecurityException, JSONException {
        if (!connection.isConnected()) return;
        JSONObject settings = this.settings.get();
        boolean enabled = !settings.has(CallListeningService.DELIVERY_ENABLED)
            || settings.getBoolean(CallListeningService.DELIVERY_ENABLED);
        try (ConversationStore store = stores.get()) {
            int sent = 0;
            long now = clock.getAsLong();
            if (now < 0) throw new IOException("Invalid device clock");
            store.pruneSocialOutbox(now);
            for (ConversationStore.Outgoing outgoing : store.pendingOutbox()) {
                if (!outgoing.recipient.equalsIgnoreCase(peerHex)
                        || (outgoing.type != OfflinePayload.MESSAGE && outgoing.type != OfflinePayload.RECEIPT
                            && outgoing.type != OfflinePayload.READ && outgoing.type != OfflinePayload.SOCIAL)
                        || (!enabled && (outgoing.type == OfflinePayload.MESSAGE || outgoing.type == OfflinePayload.SOCIAL))
                        || (outgoing.type == OfflinePayload.SOCIAL
                            && (!socialCompatible || !CallListeningService.contacts(settings).containsKey(peerHex)))
                        || (outgoing.type == OfflinePayload.MESSAGE
                            ? MailboxSynchronizer.messageExpired(outgoing.created, now)
                            : outgoing.type == OfflinePayload.SOCIAL
                                ? ConversationStore.socialExpired(outgoing.created, now)
                                : now >= outgoing.created
                                && now - outgoing.created >= MailboxSynchronizer.RETENTION_MS)) {
                    continue;
                }
                if (!compatible) {
                    if (!offered) {
                        connection.sendDeliveryNotice(HELLO + challenge + "]");
                        offered = true;
                    }
                    return;
                }
                String outgoingId = ConversationStore.hex(outgoing.id);
                if (outgoing.type == OfflinePayload.MESSAGE) {
                    if (!store.claimMessageAttempt(outgoing, now)) continue;
                } else {
                    Long previous = sentAt.get(outgoingId);
                    if (previous != null && now >= previous && now - previous < 15_000) continue;
                }
                String encoded = FRAME + "item:" + outgoingId + ":"
                    + Base64.getEncoder().encodeToString(outgoing.ciphertext);
                connection.sendDeliveryFrame(encoded);
                if (outgoing.type != OfflinePayload.MESSAGE) sentAt.put(outgoingId, now);
                if (++sent == 8) break;
            }
        }
    }

    private void receiveFrame(String text) throws IOException, GeneralSecurityException, JSONException {
        if (!compatible || text.length() > MAX_FRAME) throw new IOException("Unexpected delivery frame");
        String[] parts = text.substring(FRAME.length()).split(":", 3);
        if (parts.length < 2) throw new IOException("Invalid delivery frame");
        byte[] id = parseId(parts[1]);
        try (ConversationStore store = stores.get()) {
            if (parts[0].equals("ack") && parts.length == 2) {
                for (ConversationStore.Outgoing outgoing : store.pendingOutbox()) {
                    if ((outgoing.type == OfflinePayload.RECEIPT || outgoing.type == OfflinePayload.READ
                            || outgoing.type == OfflinePayload.SOCIAL)
                            && outgoing.recipient.equalsIgnoreCase(peerHex)
                            && Arrays.equals(outgoing.id, id)) {
                        if (outgoing.type == OfflinePayload.RECEIPT) store.submittedReceipt(id);
                        else if (outgoing.type == OfflinePayload.READ) store.submittedRead(id);
                        else store.acknowledgeSocial(peerHex, id);
                        sentAt.remove(parts[1]);
                        break;
                    }
                }
            } else if (parts[0].equals("item") && parts.length == 3) {
                byte[] ciphertext;
                try {
                    ciphertext = Base64.getDecoder().decode(parts[2]);
                } catch (IllegalArgumentException error) {
                    throw new IOException("Invalid delivery ciphertext", error);
                }
                byte[] plaintext;
                try {
                    plaintext = connection.openOffline(peer, ciphertext);
                } catch (IllegalStateException error) {
                    throw new IOException("Could not authenticate delivery", error);
                }
                try {
                    OfflinePayload payload = OfflinePayload.decode(plaintext, id);
                    if (payload.type == OfflinePayload.MESSAGE) {
                        if (MailboxSynchronizer.messageExpired(payload.created, clock.getAsLong())) {
                            Log.w("TabulaRemus", "Discarding an expired live message");
                            return;
                        }
                        MailboxSynchronizer.acceptMessage(connection, store, peerHex, peer, id,
                            payload.text, System.currentTimeMillis(), random);
                        historyChanged();
                        notifyPending(store);
                    } else if (payload.type == OfflinePayload.SOCIAL) {
                        if (!socialCompatible
                                || !CallListeningService.contacts(settings.get()).containsKey(peerHex)) {
                            throw new IOException("Social post is not from a saved contact");
                        }
                        store.acceptSocial(peerHex, payload, clock.getAsLong());
                        connection.sendDeliveryFrame(FRAME + "ack:" + parts[1]);
                        historyChanged();
                    } else if (payload.type == OfflinePayload.RECEIPT) {
                        store.acceptReceipt(peerHex, id, payload.reference);
                        sentAt.remove(ConversationStore.hex(payload.reference));
                        connection.sendDeliveryFrame(FRAME + "ack:" + parts[1]);
                        historyChanged();
                    } else if (payload.type == OfflinePayload.READ) {
                        store.acceptRead(peerHex, id, payload.reference);
                        sentAt.remove(ConversationStore.hex(payload.reference));
                        connection.sendDeliveryFrame(FRAME + "ack:" + parts[1]);
                        historyChanged();
                    } else {
                        throw new IOException("Unsupported live delivery item");
                    }
                } finally {
                    Arrays.fill(plaintext, (byte) 0);
                }
            } else {
                throw new IOException("Invalid delivery frame type");
            }
        }
        sync();
    }

    private void receiveNativeSocial(String frame) throws IOException, GeneralSecurityException, JSONException {
        String post = frame.substring(NATIVE_SOCIAL.length());
        int separator = post.indexOf(':');
        if (separator <= 0 || !post.substring(0, separator).matches("[1-9][0-9]{0,18}")) {
            throw new IOException("Invalid native social post timestamp");
        }
        long created;
        try {
            created = Long.parseLong(post.substring(0, separator));
        } catch (NumberFormatException error) {
            throw new IOException("Invalid native social post timestamp", error);
        }
        String text = post.substring(separator + 1);
        if (text.isEmpty() || text.getBytes(StandardCharsets.UTF_8).length > 4000) {
            throw new IOException("Invalid native social post text");
        }
        JSONObject settings = new AppStore(context).load();
        if (!CallListeningService.contacts(settings).containsKey(peerHex)) {
            throw new IOException("Social post is not from a saved contact");
        }
        long now = clock.getAsLong();
        if (now < 0) throw new IOException("Invalid device clock");
        byte[] payloadBytes = text.getBytes(StandardCharsets.UTF_8);
        byte[] digest;
        try {
            MessageDigest hash = MessageDigest.getInstance("SHA-256");
            hash.update("tabula-remus-social-id-v1".getBytes(StandardCharsets.US_ASCII));
            hash.update(peer);
            hash.update(ByteBuffer.allocate(Long.BYTES).putLong(created).array());
            digest = hash.digest(payloadBytes);
        } finally {
            Arrays.fill(payloadBytes, (byte) 0);
        }
        byte[] id = Arrays.copyOf(digest, 16);
        Arrays.fill(digest, (byte) 0);
        OfflinePayload payload = OfflinePayload.social(id, created, text);
        try (ConversationStore store = stores.get()) {
            if (store.acceptSocial(peerHex, payload, now)) historyChanged();
        }
    }

    private void notifyPending(ConversationStore store) throws IOException, GeneralSecurityException {
        MessageNotifications notifications = new MessageNotifications(context);
        ConversationStore.Entry entry;
        while ((entry = store.nextNotification(peerHex)) != null) {
            notifications.show(peerHex, entry.id);
            store.notificationDisplayed(entry.id);
        }
    }

    private void historyChanged() {
        context.sendBroadcast(new Intent(BackgroundDeliveryListener.ACTION_HISTORY_CHANGED)
            .setPackage(context.getPackageName()).putExtra(BackgroundDeliveryListener.EXTRA_PEER, peerHex),
            CallListeningService.EVENT_PERMISSION);
    }

    static boolean isReserved(String text) {
        return text.startsWith(FRAME) || text.startsWith(NATIVE_SOCIAL)
            || isNotice(text, HELLO) || isNotice(text, READY);
    }

    static boolean isDeliveryNotice(String text) {
        return isNotice(text, HELLO) || isNotice(text, READY);
    }

    boolean compatible() { return compatible; }
    boolean socialCompatible() { return socialCompatible; }
    boolean nativeSocialCompatible() { return nativeSocialCompatible; }
    boolean negotiating() { return negotiating; }

    static String newSocialChallenge() {
        // Legacy peers use UUIDv4 and accept any 32 lowercase hex digits in delivery notices.
        String id = UUID.randomUUID().toString().replace("-", "");
        return id.substring(0, 12) + "8" + id.substring(13);
    }

    static boolean isSocialChallenge(String challenge) {
        return challenge != null && challenge.matches("[0-9a-f]{12}8[0-9a-f]{19}");
    }

    static boolean isNativeSocialChallenge(String challenge) {
        return challenge != null && challenge.matches("[0-9a-f]{12}9[0-9a-f]{19}");
    }

    void requestSync() {
        try {
            worker.execute(() -> runSafely(this::sync));
        } catch (RejectedExecutionException error) {
            if (connection.isConnected()) Log.e("TabulaRemus", "Could not schedule message delivery", error);
        }
    }

    private static boolean isNotice(String text, String prefix) {
        return text.startsWith(prefix) && text.length() == prefix.length() + 33
            && text.endsWith("]") && text.substring(prefix.length(), text.length() - 1).matches("[0-9a-f]{32}");
    }

    private static String noticeId(String text, String prefix) {
        return text.substring(prefix.length(), text.length() - 1);
    }

    private static byte[] parseId(String text) throws IOException {
        if (!text.matches("[0-9a-f]{32}")) throw new IOException("Invalid delivery ID");
        byte[] id = new byte[16];
        for (int i = 0; i < id.length; i++) id[i] = (byte) Integer.parseInt(text.substring(i * 2, i * 2 + 2), 16);
        return id;
    }

    private void runSafely(Operation operation) {
        try {
            operation.run();
        } catch (IOException | GeneralSecurityException | JSONException | SQLiteException | ProviderException
                | IllegalStateException error) {
            Log.e("TabulaRemus", "Live message delivery failed", error);
        }
    }

    @Override public void close() {
        worker.shutdownNow();
    }

    private interface Operation {
        void run() throws IOException, GeneralSecurityException, JSONException;
    }

    interface SettingsSupplier {
        JSONObject get() throws IOException, GeneralSecurityException, JSONException, ProviderException;
    }
}
