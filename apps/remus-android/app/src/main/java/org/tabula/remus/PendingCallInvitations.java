package org.tabula.remus;

import java.io.IOException;
import java.security.GeneralSecurityException;
import java.util.HashSet;
import java.util.Locale;
import java.util.Set;

final class PendingCallInvitations {
    // Ownership is process-local; a restarted listener cancels any durable invitation without an owner.
    static final PendingCallInvitations INSTANCE = new PendingCallInvitations();

    private final Set<String> owned = new HashSet<>();

    synchronized void queue(MailboxSynchronizer sync, String peer, byte[] id)
            throws IOException, GeneralSecurityException {
        String key = key(peer, id);
        if (owned.contains(key)) throw new IOException("Call invitation is already active");
        sync.queueCallInvitation(peer, id);
        owned.add(key);
    }

    synchronized void cancel(MailboxSynchronizer sync, String peer, byte[] id)
            throws IOException, GeneralSecurityException {
        String key = key(peer, id);
        if (!owned.contains(key)) throw new IOException("Call invitation is not active");
        try {
            sync.queueCallCancellation(peer, id);
        } finally {
            owned.remove(key);
        }
    }

    synchronized void finish(ConversationStore store, String peer, byte[] id)
            throws IOException, GeneralSecurityException {
        String key = key(peer, id);
        if (!owned.contains(key)) throw new IOException("Call invitation is not active");
        try {
            store.finishedCallInvitation(id);
        } finally {
            owned.remove(key);
        }
    }

    synchronized void recover(MailboxSynchronizer sync, ConversationStore store)
            throws IOException, GeneralSecurityException {
        for (ConversationStore.Outgoing outgoing : store.pendingOutbox()) {
            if (outgoing.type == OfflinePayload.CALL
                    && !owned.contains(key(outgoing.recipient, outgoing.id))) {
                sync.queueCallCancellation(outgoing.recipient, outgoing.id);
            }
        }
    }

    private static String key(String peer, byte[] id) throws IOException {
        ConversationStore.peerBytes(peer);
        if (id == null || id.length != 16) throw new IOException("Invalid call ID");
        return peer.toLowerCase(Locale.ROOT) + ":" + ConversationStore.hex(id);
    }
}
