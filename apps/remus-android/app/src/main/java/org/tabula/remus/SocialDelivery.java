package org.tabula.remus;

import java.io.IOException;
import java.security.GeneralSecurityException;
import java.security.SecureRandom;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.Map;

final class SocialDelivery {
    static void queue(RemusConnection identity, ConversationStore store, Map<String, String> contacts,
            String text, long now) throws IOException, GeneralSecurityException {
        queue(identity, store, contacts, text, now, null);
    }

    static void queue(RemusConnection identity, ConversationStore store, Map<String, String> contacts,
            String text, long now, String liveNativePeer) throws IOException, GeneralSecurityException {
        if (contacts.isEmpty()) throw new IOException("Add a contact before posting");
        SecureRandom random = new SecureRandom();
        byte[] author = identity.publicKey();
        byte[] postId = new byte[16];
        random.nextBytes(postId);
        OfflinePayload post = OfflinePayload.social(postId, now, text);
        List<ConversationStore.Outgoing> outgoing = new ArrayList<>();
        for (String contact : contacts.keySet()) {
            if (liveNativePeer != null && liveNativePeer.equalsIgnoreCase(contact)) continue;
            byte[] recipient = ConversationStore.peerBytes(contact);
            if (Arrays.equals(author, recipient)) throw new IOException("Contact list contains this device");
            byte[] id = new byte[16];
            random.nextBytes(id);
            byte[] plaintext = OfflinePayload.social(id, now, text).encode();
            try {
                byte[] ciphertext = identity.sealOffline(recipient, plaintext);
                outgoing.add(new ConversationStore.Outgoing(id, contact, now, OfflinePayload.SOCIAL, ciphertext));
            } catch (IllegalStateException error) {
                throw new IOException("Could not encrypt social post", error);
            } finally {
                Arrays.fill(plaintext, (byte) 0);
            }
        }
        store.queueSocial(ConversationStore.hex(author), post, outgoing, now);
    }

    private SocialDelivery() {}
}
