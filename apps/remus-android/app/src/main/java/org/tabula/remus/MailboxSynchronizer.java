package org.tabula.remus;

import android.database.sqlite.SQLiteException;

import java.io.IOException;
import java.security.GeneralSecurityException;
import java.security.ProviderException;
import java.security.SecureRandom;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.function.LongSupplier;

final class MailboxSynchronizer {
    static final long RETENTION_MS = 30L * 24 * 60 * 60 * 1000;
    static final long MESSAGE_RETENTION_MS = 24L * 60 * 60 * 1000;
    static final long MESSAGE_RETRY_MS = 30L * 60 * 1000;
    private static final long CALL_LIFETIME_MS = 45_000;
    private static final long MAX_CLOCK_SKEW_MS = 30_000;
    private static final int MAX_BATCHES = 16;
    private final RemusConnection identity;
    private final ConversationStore store;
    private final Gateway gateway;
    private final Listener listener;
    private final LongSupplier clock;
    private final SecureRandom random = new SecureRandom();

    interface Gateway {
        void setContacts(List<byte[]> contacts) throws IOException;
        void put(byte[] recipient, byte[] id, byte[] ciphertext) throws IOException;
        List<MailboxTransport.Entry> fetch(MailboxTransport.Entry after) throws IOException;
        void acknowledge(byte[] sender, byte[] id) throws IOException;
    }

    interface Listener {
        // Use messageId as a stable notification identifier: delivery can be retried after a crash.
        void onMessage(String peer, long messageId, String text) throws IOException;
        void onReceipt(String peer);
        void onRemovedContact();
        // Call notifications must use peer and callId as a stable identifier and expire at expires.
        void onIncomingCall(String peer, byte[] callId, long expires) throws IOException;
        void onCallEnded(String peer, byte[] callId) throws IOException;
    }

    static final class CallEvent {
        private final byte[] recipient;
        private final byte[] id;
        private final byte[] ciphertext;
        private final long created;
        private final boolean invitation;

        private CallEvent(byte[] recipient, byte[] id, byte[] ciphertext, long created, boolean invitation) {
            this.recipient = recipient.clone();
            this.id = id.clone();
            this.ciphertext = ciphertext.clone();
            this.created = created;
            this.invitation = invitation;
        }
    }

    MailboxSynchronizer(RemusConnection identity, ConversationStore store, Gateway gateway,
            Listener listener, LongSupplier clock) {
        this.identity = identity;
        this.store = store;
        this.gateway = gateway;
        this.listener = listener;
        this.clock = clock;
    }

    synchronized void queueMessage(String peer, String text) throws IOException, GeneralSecurityException {
        queueMessage(identity, store, peer, text, clock.getAsLong(), random);
    }

    static void queueMessage(RemusConnection identity, ConversationStore store, String peer, String text,
            long created) throws IOException, GeneralSecurityException {
        queueMessage(identity, store, peer, text, created, new SecureRandom());
    }

    private static void queueMessage(RemusConnection identity, ConversationStore store, String peer, String text,
            long created, SecureRandom random) throws IOException, GeneralSecurityException {
        byte[] recipient = ConversationStore.peerBytes(peer);
        if (Arrays.equals(identity.publicKey(), recipient)) throw new IOException("Cannot message this device");
        byte[] id = new byte[16];
        random.nextBytes(id);
        byte[] plaintext = OfflinePayload.message(id, created, text).encode();
        try {
            byte[] ciphertext = identity.sealOffline(recipient, plaintext);
            store.queueMessage(peer, id, created, ciphertext, text);
        } catch (IllegalStateException error) {
            throw new IOException("Could not encrypt outgoing message", error);
        } finally {
            Arrays.fill(plaintext, (byte) 0);
        }
    }

    synchronized CallEvent prepareCallInvitation(String peer, byte[] callId) throws IOException {
        return prepareCallPayload(peer, OfflinePayload.call(callId, clock.getAsLong()));
    }

    synchronized void queueCallInvitation(String peer, byte[] callId) throws IOException, GeneralSecurityException {
        CallEvent event = prepareCallInvitation(peer, callId);
        store.queueCallInvitation(peer, event.id, event.created, event.ciphertext);
    }

    synchronized CallEvent prepareCallCancellation(String peer, byte[] callId) throws IOException {
        byte[] eventId = new byte[16];
        do {
            random.nextBytes(eventId);
        } while (Arrays.equals(eventId, callId));
        return prepareCallPayload(peer, OfflinePayload.cancelCall(eventId, clock.getAsLong(), callId));
    }

    synchronized void queueCallCancellation(String peer, byte[] callId) throws IOException, GeneralSecurityException {
        CallEvent event = prepareCallCancellation(peer, callId);
        store.queueCallCancellation(peer, callId, event.id, event.created, event.ciphertext);
    }

    synchronized void sendCallEvent(CallEvent event) throws IOException {
        long now = clock.getAsLong();
        if (now < 0 || tooFarInFuture(event.created, now)
                || (event.invitation && now >= event.created && now - event.created >= CALL_LIFETIME_MS)) {
            throw new IOException("Call invitation has expired");
        }
        gateway.put(event.recipient, event.id, event.ciphertext);
    }

    private CallEvent prepareCallPayload(String peer, OfflinePayload payload) throws IOException {
        byte[] recipient = ConversationStore.peerBytes(peer);
        if (Arrays.equals(identity.publicKey(), recipient)) throw new IOException("Cannot call this device");
        byte[] plaintext = payload.encode();
        try {
            return new CallEvent(recipient, payload.id, identity.sealOffline(recipient, plaintext),
                payload.created, payload.type == OfflinePayload.CALL);
        } catch (IllegalStateException error) {
            throw new IOException("Could not encrypt call alert", error);
        } finally {
            Arrays.fill(plaintext, (byte) 0);
        }
    }

    synchronized void sync(Map<String, String> contacts) throws IOException, GeneralSecurityException {
        sync(contacts, false);
    }

    synchronized void syncCalls(Map<String, String> contacts) throws IOException, GeneralSecurityException {
        sync(contacts, true);
    }

    private void sync(Map<String, String> contacts, boolean callsOnly) throws IOException, GeneralSecurityException {
        Map<String, String> trusted = new LinkedHashMap<>();
        List<byte[]> keys = new ArrayList<>();
        byte[] own = identity.publicKey();
        for (Map.Entry<String, String> contact : contacts.entrySet()) {
            byte[] key = ConversationStore.peerBytes(contact.getKey());
            if (Arrays.equals(own, key)) throw new IOException("Contact list contains this device");
            String normalized = contact.getKey().toLowerCase(Locale.ROOT);
            if (trusted.containsKey(normalized)) {
                throw new IOException("Duplicate contact identity");
            }
            trusted.put(normalized, contact.getValue());
            keys.add(key);
        }
        IOException failure = callsOnly ? null : dispatchNotifications(trusted);
        failure = addFailure(failure, dispatchCallAlerts(trusted, false));
        try {
            gateway.setContacts(keys);
        } catch (IOException error) {
            throw addFailure(failure, error);
        }
        failure = addFailure(failure, sendCallCancellations(trusted));
        failure = addFailure(failure, sendCallInvitations(trusted));
        if (!callsOnly) failure = addFailure(failure, sendPending(trusted, false));
        MailboxTransport.Entry cursor = null;
        for (int batch = 0; batch < MAX_BATCHES; batch++) {
            List<MailboxTransport.Entry> entries = gateway.fetch(cursor);
            for (MailboxTransport.Entry entry : entries) {
                if (cursor != null && compareEntries(entry, cursor) <= 0) {
                    throw new IOException("Mailbox records are out of order");
                }
                cursor = entry;
                String peer = ConversationStore.hex(entry.sender);
                try {
                    if (!trusted.containsKey(peer)) {
                        if (!callsOnly) {
                            gateway.acknowledge(entry.sender, entry.id);
                            listener.onRemovedContact();
                        }
                    } else {
                        receive(peer, entry, callsOnly);
                    }
                } catch (IOException | GeneralSecurityException | SQLiteException | ProviderException error) {
                    failure = addFailure(failure, new IOException("Could not process a mailbox item", error));
                }
            }
            if (entries.size() < 32) break;
        }
        if (!callsOnly) {
            failure = addFailure(failure, sendPending(trusted, true));
            failure = addFailure(failure, dispatchNotifications(trusted));
        }
        failure = addFailure(failure, dispatchCallAlerts(trusted, true));
        if (failure != null) throw failure;
    }

    IOException dispatchCallAlerts(Map<String, String> contacts, boolean allowRing)
            throws IOException, GeneralSecurityException {
        IOException failure = null;
        for (String peer : contacts.keySet()) {
            try {
                synchronized (ConversationStore.CALL_ALERT_LOCK) {
                    ConversationStore.CallAlert alert;
                    while ((alert = store.nextCallAlert(peer, clock.getAsLong(), allowRing)) != null) {
                        if (alert.state == ConversationStore.CallAlert.RING) {
                            listener.onIncomingCall(peer, alert.id.clone(), alert.expires);
                        } else {
                            listener.onCallEnded(peer, alert.id.clone());
                        }
                        store.callAlertHandled(peer, alert);
                    }
                }
            } catch (IOException error) {
                failure = addFailure(failure, error);
            }
        }
        return failure;
    }

    private static int compareEntries(MailboxTransport.Entry first, MailboxTransport.Entry second) {
        int time = Long.compare(first.created, second.created);
        if (time != 0) return time;
        int sender = compareBytes(first.sender, second.sender);
        return sender != 0 ? sender : compareBytes(first.id, second.id);
    }

    private static int compareBytes(byte[] first, byte[] second) {
        for (int i = 0; i < first.length; i++) {
            int difference = (first[i] & 0xff) - (second[i] & 0xff);
            if (difference != 0) return difference;
        }
        return 0;
    }

    private IOException dispatchNotifications(Map<String, String> contacts) throws GeneralSecurityException, IOException {
        IOException failure = null;
        for (String peer : contacts.keySet()) {
            try {
                ConversationStore.Entry entry;
                while ((entry = store.nextNotification(peer)) != null) {
                    listener.onMessage(peer, entry.id, entry.text);
                    store.notificationDisplayed(entry.id);
                }
            } catch (IOException error) {
                failure = addFailure(failure, error);
            }
        }
        return failure;
    }

    private IOException sendPending(Map<String, String> contacts, boolean receiptsOnly)
            throws GeneralSecurityException, IOException {
        IOException failure = null;
        long now = clock.getAsLong();
        if (now < 0) throw new IOException("Invalid device clock");
        for (ConversationStore.Outgoing outgoing : store.pendingOutbox()) {
            if (outgoing.type == OfflinePayload.CALL_CANCEL || outgoing.type == OfflinePayload.CALL
                    || outgoing.type == OfflinePayload.READ) continue;
            if (receiptsOnly && outgoing.type != OfflinePayload.RECEIPT) continue;
            if (!contacts.containsKey(outgoing.recipient)) {
                failure = addFailure(failure, new IOException("An outgoing message belongs to a removed contact"));
                continue;
            }
            long retention = outgoing.type == OfflinePayload.MESSAGE ? MESSAGE_RETENTION_MS : RETENTION_MS;
            if (now >= outgoing.created && now - outgoing.created >= retention) {
                failure = addFailure(failure, new IOException("An outgoing message has expired"));
                continue;
            }
            try {
                if (outgoing.type == OfflinePayload.MESSAGE && !store.claimMessageAttempt(outgoing, now)) continue;
                gateway.put(ConversationStore.peerBytes(outgoing.recipient), outgoing.id, outgoing.ciphertext);
                if (outgoing.type == OfflinePayload.RECEIPT) store.submittedReceipt(outgoing.id);
            } catch (IOException error) {
                failure = addFailure(failure, error);
            }
        }
        return failure;
    }

    private IOException sendCallInvitations(Map<String, String> contacts)
            throws GeneralSecurityException, IOException {
        IOException failure = null;
        long now = clock.getAsLong();
        if (now < 0) throw new IOException("Invalid device clock");
        for (ConversationStore.Outgoing outgoing : store.pendingOutbox()) {
            if (outgoing.type != OfflinePayload.CALL) continue;
            if (now >= outgoing.created && now - outgoing.created >= CALL_LIFETIME_MS) {
                store.finishedCallInvitation(outgoing.id);
            } else if (tooFarInFuture(outgoing.created, now)) {
                failure = addFailure(failure, new IOException("Call invitation clock is invalid"));
            } else if (!contacts.containsKey(outgoing.recipient)) {
                failure = addFailure(failure, new IOException("A call invitation belongs to a removed contact"));
            } else {
                try {
                    gateway.put(ConversationStore.peerBytes(outgoing.recipient), outgoing.id, outgoing.ciphertext);
                } catch (IOException error) {
                    failure = addFailure(failure, error);
                }
            }
        }
        return failure;
    }

    private IOException sendCallCancellations(Map<String, String> contacts)
            throws GeneralSecurityException, IOException {
        IOException failure = null;
        long now = clock.getAsLong();
        if (now < 0) throw new IOException("Invalid device clock");
        for (ConversationStore.Outgoing outgoing : store.pendingOutbox()) {
            if (outgoing.type != OfflinePayload.CALL_CANCEL) continue;
            if (now >= outgoing.created && now - outgoing.created >= RETENTION_MS) {
                store.submittedCallCancellation(outgoing.id);
            } else if (tooFarInFuture(outgoing.created, now)) {
                failure = addFailure(failure, new IOException("Call cancellation clock is invalid"));
            } else if (!contacts.containsKey(outgoing.recipient)) {
                failure = addFailure(failure, new IOException("A call cancellation belongs to a removed contact"));
            } else {
                try {
                    gateway.put(ConversationStore.peerBytes(outgoing.recipient), outgoing.id, outgoing.ciphertext);
                    store.submittedCallCancellation(outgoing.id);
                } catch (IOException error) {
                    failure = addFailure(failure, error);
                }
            }
        }
        return failure;
    }

    private void receive(String peer, MailboxTransport.Entry entry, boolean callsOnly)
            throws IOException, GeneralSecurityException {
        byte[] plaintext;
        try {
            plaintext = identity.openOffline(entry.sender, entry.ciphertext);
        } catch (IllegalStateException error) {
            throw new IOException("Mailbox item could not be authenticated", error);
        }
        try {
            OfflinePayload payload = OfflinePayload.decode(plaintext, entry.id);
            if (callsOnly && (payload.type == OfflinePayload.MESSAGE || payload.type == OfflinePayload.RECEIPT)) {
                return;
            }
            if (payload.type == OfflinePayload.MESSAGE) {
                if (messageExpired(payload.created, clock.getAsLong())) {
                    gateway.acknowledge(entry.sender, entry.id);
                    return;
                }
                acceptMessage(identity, store, peer, entry.sender, entry.id, payload.text, clock.getAsLong(), random);
                gateway.acknowledge(entry.sender, entry.id);
            } else if (payload.type == OfflinePayload.RECEIPT) {
                boolean inserted = store.acceptReceipt(peer, entry.id, payload.reference);
                if (inserted) listener.onReceipt(peer);
                gateway.acknowledge(entry.sender, entry.id);
            } else if (payload.type == OfflinePayload.CALL || payload.type == OfflinePayload.CALL_CANCEL) {
                acceptCallPayload(store, peer, entry, payload, clock.getAsLong());
                gateway.acknowledge(entry.sender, entry.id);
            } else {
                throw new IOException("Unsupported mailbox item");
            }

        } finally {
            Arrays.fill(plaintext, (byte) 0);
        }
    }

    static void acceptCallPayload(ConversationStore store, String peer, MailboxTransport.Entry entry,
            OfflinePayload payload, long now) throws IOException, GeneralSecurityException {
        if (payload.type != OfflinePayload.CALL && payload.type != OfflinePayload.CALL_CANCEL) {
            throw new IOException("Unsupported call alert");
        }
        if (now < 0 || tooFarInFuture(payload.created, now) || tooFarInFuture(entry.created, now)) {
            throw new IOException("Call alert clock is invalid");
        }
        long start = Math.min(now, Math.min(payload.created, entry.created));
        long expires = start > Long.MAX_VALUE - CALL_LIFETIME_MS
            ? Long.MAX_VALUE : start + CALL_LIFETIME_MS;
        boolean cancel = payload.type == OfflinePayload.CALL_CANCEL;
        store.acceptCall(peer, entry.id, cancel ? payload.reference : entry.id, expires, cancel, now);
    }

    static void acceptMessage(RemusConnection identity, ConversationStore store, String peer,
            byte[] sender, byte[] id, String text, long now, SecureRandom random)
            throws IOException, GeneralSecurityException {
        byte[] receiptId = new byte[16];
        random.nextBytes(receiptId);
        byte[] receipt = OfflinePayload.receipt(receiptId, now, id).encode();
        byte[] ciphertext;
        try {
            ciphertext = identity.sealOffline(sender, receipt);
        } catch (IllegalStateException error) {
            throw new IOException("Could not encrypt delivery receipt", error);
        } finally {
            Arrays.fill(receipt, (byte) 0);
        }
        store.acceptMessage(peer, id, text, receiptId, now, ciphertext);
    }

    private static boolean tooFarInFuture(long time, long now) {
        return time > now && time - now > MAX_CLOCK_SKEW_MS;
    }

    static boolean messageExpired(long created, long now) {
        return now >= created && now - created >= MESSAGE_RETENTION_MS;
    }

    private static IOException addFailure(IOException failure, IOException next) {
        if (next == null) return failure;
        if (failure == null) return next;
        failure.addSuppressed(next);
        return failure;
    }
}
