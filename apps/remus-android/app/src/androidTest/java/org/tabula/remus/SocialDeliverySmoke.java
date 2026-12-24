package org.tabula.remus;

import android.content.Context;
import android.os.SystemClock;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.File;
import java.io.IOException;
import java.net.ServerSocket;
import java.net.Socket;
import java.security.KeyStore;
import java.util.LinkedHashMap;
import java.util.Map;
import java.util.List;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicReference;

final class SocialDeliverySmoke {
    private static final String FIRST_DB = "social-live-first.db";
    private static final String SECOND_DB = "social-live-second.db";
    private static final String FIRST_ALIAS = "org.tabula.remus.social-live-first";
    private static final String SECOND_ALIAS = "org.tabula.remus.social-live-second";
    private static final String SETTINGS_ALIAS = "org.tabula.remus.settings.v1";

    static String run(Context context) {
        RemusConnection first = null;
        RemusConnection second = null;
        RemusConnection third = null;
        Thread firstThread = null;
        Thread secondThread = null;
        boolean started = false;
        File settings = new File(context.getFilesDir(), "settings.v1");
        try {
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            if (ConversationStoreSmoke.databaseFilesExist(context.getDatabasePath(FIRST_DB))
                    || ConversationStoreSmoke.databaseFilesExist(context.getDatabasePath(SECOND_DB))
                    || keys.containsAlias(FIRST_ALIAS) || keys.containsAlias(SECOND_ALIAS)
                    || keys.containsAlias(SETTINGS_ALIAS) || settings.exists()
                    || new File(settings + ".bak").exists() || new File(settings + ".new").exists()) {
                return "Existing data; refusing to run social delivery test";
            }
            started = true;
            AtomicReference<String> failure = new AtomicReference<>();
            RemusConnection.Listener listener = new RemusConnection.Listener() {
                @Override public void onConnected() {}
                @Override public void onMessage(String text) { failure.set("Unexpected message"); }
                @Override public void onError(String error) { failure.compareAndSet(null, error); }
                @Override public void onClosed() {}
            };
            first = new RemusConnection(listener);
            second = new RemusConnection(listener);
            third = new RemusConnection(listener);
            byte[] firstKey = first.publicKey();
            byte[] secondKey = second.publicKey();
            String firstPeer = ConversationStore.hex(firstKey);
            String secondPeer = ConversationStore.hex(secondKey);
            String thirdPeer = ConversationStore.hex(third.publicKey());
            JSONObject data = new JSONObject();
            JSONArray saved = new JSONArray();
            saved.put(new JSONObject().put("key", firstPeer).put("alias", "First"));
            saved.put(new JSONObject().put("key", secondPeer).put("alias", "Second"));
            saved.put(new JSONObject().put("key", thirdPeer).put("alias", "Third"));
            data.put("contacts", saved);
            new AppStore(context).save(data);
            Map<String, String> snapshot = new LinkedHashMap<>();
            snapshot.put(secondPeer, "Second");
            snapshot.put(thirdPeer, "Third");
            try (ConversationStore store = new ConversationStore(context, FIRST_DB, FIRST_ALIAS)) {
                SocialDelivery.queue(first, store, snapshot, "hello contacts", System.currentTimeMillis());
                if (store.pendingOutbox().size() != 2 || store.socialPosts(System.currentTimeMillis()).size() != 1) {
                    return "Social recipient snapshot was not stored";
                }
                AtomicInteger puts = new AtomicInteger();
                MailboxSynchronizer.Gateway gateway = new MailboxSynchronizer.Gateway() {
                    @Override public void setContacts(List<byte[]> contacts) {}
                    @Override public void put(byte[] recipient, byte[] id, byte[] ciphertext) { puts.incrementAndGet(); }
                    @Override public List<MailboxTransport.Entry> fetch(MailboxTransport.Entry after) {
                        return List.of();
                    }
                    @Override public void acknowledge(byte[] sender, byte[] id) {}
                };
                MailboxSynchronizer.Listener events = new MailboxSynchronizer.Listener() {
                    @Override public void onMessage(String peer, long id, String text) throws IOException {
                        throw new IOException("Unexpected message");
                    }
                    @Override public void onReceipt(String peer) {}
                    @Override public void onRemovedContact() {}
                    @Override public void onIncomingCall(String peer, byte[] id, long expires) {}
                    @Override public void onCallEnded(String peer, byte[] id) {}
                };
                new MailboxSynchronizer(first, store, gateway, events, System::currentTimeMillis).sync(snapshot);
                if (puts.get() != 0 || store.pendingOutbox().size() != 2) {
                    return "Social post was sent through an unnegotiated mailbox";
                }
            }
            first.enableLiveDelivery(context, secondKey, () -> new ConversationStore(context, FIRST_DB, FIRST_ALIAS));
            second.enableLiveDelivery(context, firstKey, () -> new ConversationStore(context, SECOND_DB, SECOND_ALIAS));
            RemusConnection sender = first;
            RemusConnection receiver = second;
            try (ServerSocket server = new ServerSocket(0)) {
                Socket outgoing = new Socket("127.0.0.1", server.getLocalPort());
                Socket incoming = server.accept();
                firstThread = new Thread(() -> sender.run(outgoing, secondKey, true));
                secondThread = new Thread(() -> receiver.run(incoming, firstKey, false));
                firstThread.start();
                secondThread.start();
            }
            long deadline = SystemClock.uptimeMillis() + 30_000;
            boolean delivered = false;
            while (SystemClock.uptimeMillis() < deadline) {
                if (failure.get() != null) return "Social connection failed: " + failure.get();
                try (ConversationStore sent = new ConversationStore(context, FIRST_DB, FIRST_ALIAS);
                        ConversationStore received = new ConversationStore(context, SECOND_DB, SECOND_ALIAS)) {
                    if (received.socialPosts(System.currentTimeMillis()).size() == 1
                            && sent.pendingOutbox().size() == 1) {
                        ConversationStore.SocialPost post = received.socialPosts(System.currentTimeMillis()).get(0);
                        if (!post.author.equals(firstPeer) || !post.text.equals("hello contacts")
                                || !sent.pendingOutbox().get(0).recipient.equals(thirdPeer)) {
                            return "Social post or recipient acknowledgement was incorrect";
                        }
                        delivered = true;
                        break;
                    }
                }
                Thread.sleep(100);
            }
            if (!delivered) return "Social delivery timed out";

            JSONArray remaining = new JSONArray();
            remaining.put(new JSONObject().put("key", secondPeer).put("alias", "Second"));
            remaining.put(new JSONObject().put("key", thirdPeer).put("alias", "Third"));
            data.put("contacts", remaining);
            new AppStore(context).save(data);
            try (ConversationStore store = new ConversationStore(context, FIRST_DB, FIRST_ALIAS)) {
                SocialDelivery.queue(first, store, Map.of(secondPeer, "Second"),
                    "not from a saved contact", System.currentTimeMillis());
            }
            first.requestLiveDelivery();
            Thread.sleep(2000);
            try (ConversationStore sent = new ConversationStore(context, FIRST_DB, FIRST_ALIAS);
                    ConversationStore received = new ConversationStore(context, SECOND_DB, SECOND_ALIAS)) {
                if (received.socialPosts(System.currentTimeMillis()).size() != 1
                        || sent.pendingOutbox().size() != 2) {
                    return "A removed contact's post was accepted or acknowledged";
                }
            }
            long nativePostTime = System.currentTimeMillis();
            try (ConversationStore store = new ConversationStore(context, FIRST_DB, FIRST_ALIAS)) {
                int previous = store.pendingOutbox().size();
                SocialDelivery.queue(first, store, snapshot, "native live post", nativePostTime, secondPeer);
                ConversationStore.Outgoing nativeOutgoing = null;
                int newOutboxItems = 0;
                for (ConversationStore.Outgoing outgoing : store.pendingOutbox()) {
                    if (outgoing.created == nativePostTime) {
                        nativeOutgoing = outgoing;
                        newOutboxItems++;
                    }
                }
                if (newOutboxItems != 1 || !nativeOutgoing.recipient.equals(thirdPeer)
                        || store.pendingOutbox().size() != previous + 1) {
                    return "Native live post was also queued as an Android delivery frame";
                }
            }
            return "PASS: social snapshot, live delivery, acknowledgement and saved-contact authorization";
        } catch (Exception error) {
            return "FAIL: " + error;
        } finally {
            if (first != null) first.close();
            if (second != null) second.close();
            if (third != null) third.close();
            try {
                if (firstThread != null) firstThread.join(5000);
                if (secondThread != null) secondThread.join(5000);
                if (started) {
                    context.deleteDatabase(FIRST_DB);
                    context.deleteDatabase(SECOND_DB);
                    if (settings.exists() && !settings.delete()) throw new IllegalStateException("Settings cleanup failed");
                    KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
                    keys.load(null);
                    keys.deleteEntry(FIRST_ALIAS);
                    keys.deleteEntry(SECOND_ALIAS);
                    keys.deleteEntry(SETTINGS_ALIAS);
                }
            } catch (Exception error) {
                throw new AssertionError("Could not clean up social delivery test", error);
            }
        }
    }

    private SocialDeliverySmoke() {}
}
