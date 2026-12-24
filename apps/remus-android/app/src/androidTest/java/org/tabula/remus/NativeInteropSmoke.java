package org.tabula.remus;

import android.content.Context;
import android.net.ConnectivityManager;
import android.net.Network;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.File;
import java.net.Socket;
import java.security.KeyStore;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;
import java.util.concurrent.ScheduledExecutorService;

final class NativeInteropSmoke {
    private static final String DATABASE = "native-social-interop.db";
    private static final String DATABASE_ALIAS = "org.tabula.remus.native-social-interop";
    private static final String SETTINGS_ALIAS = "org.tabula.remus.settings.v1";

    static String run(Context context, int port, boolean queuedMessages, String relayCertificate,
            boolean reverseRoles) {
        RemusConnection local = null;
        RemusConnection remote = null;
        Thread thread = null;
        boolean started = false;
        File settings = new File(context.getFilesDir(), "settings.v1");
        try {
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            if (settings.exists() || new File(settings + ".bak").exists()
                    || new File(settings + ".new").exists()
                    || ConversationStoreSmoke.databaseFilesExist(context.getDatabasePath(DATABASE))
                    || keys.containsAlias(SETTINGS_ALIAS) || keys.containsAlias(DATABASE_ALIAS)) {
                return "Existing settings found; refusing to run native interoperability test";
            }
            byte[] localPrivate = new byte[32];
            byte[] remotePrivate = new byte[32];
            localPrivate[0] = (byte) (reverseRoles ? 3 : 9);
            remotePrivate[0] = (byte) (reverseRoles ? 9 : 3);
            CountDownLatch connected = new CountDownLatch(1);
            CountDownLatch received = new CountDownLatch(1);
            AtomicReference<String> result = new AtomicReference<>();
            RemusConnection.Listener listener = new RemusConnection.Listener() {
                @Override public void onConnected() { connected.countDown(); }
                @Override public void onMessage(String text) {
                    result.set(text);
                    received.countDown();
                }
                @Override public void onError(String error) { result.compareAndSet(null, error); }
                @Override public void onClosed() {}
            };
            local = new RemusConnection(listener, localPrivate);
            remote = new RemusConnection(listener, remotePrivate);
            byte[] remoteKey = remote.publicKey();
            String remotePeer = ConversationStore.hex(remoteKey);
            JSONObject settingsData = new JSONObject().put("contacts", new JSONArray()
                .put(new JSONObject().put("key", remotePeer).put("alias", "Linux contact")));
            started = true;
            new AppStore(context).save(settingsData);
            try (ConversationStore store = new ConversationStore(context, DATABASE, DATABASE_ALIAS)) {
                if (queuedMessages) {
                    MailboxSynchronizer.queueMessage(local, store, remotePeer,
                        "Queued from Android", System.currentTimeMillis());
                } else {
                    SocialDelivery.queue(local, store, java.util.Map.of(remotePeer, "Linux contact"),
                        "Queued from Android contacts", System.currentTimeMillis());
                }
            }
            local.enableLiveDelivery(context, remoteKey,
                () -> new ConversationStore(context, DATABASE, DATABASE_ALIAS));
            RemusConnection active = local;
            Socket socket;
            boolean initiator;
            if (relayCertificate == null) {
                socket = new Socket("127.0.0.1", port);
                initiator = true;
            } else {
                Network network = ((ConnectivityManager) context.getSystemService(
                    Context.CONNECTIVITY_SERVICE)).getActiveNetwork();
                if (network == null) return "No active network for relay interoperability test";
                socket = AutoRelayTransport.connect(network, local, "localhost", port, remoteKey,
                    "127.0.0.1", 3479, RelaySmoke.testTls(relayCertificate).getSocketFactory()).socket;
                initiator = RelayTransport.initiatorFor(ConversationStore.hex(local.publicKey()), remotePeer);
            }
            thread = new Thread(() -> active.run(socket, remoteKey, initiator));
            thread.start();
            if (!connected.await(10, TimeUnit.SECONDS)) return "Native interoperability connection timed out";
            if (queuedMessages) {
                long deadline = android.os.SystemClock.uptimeMillis() + 20_000;
                while (android.os.SystemClock.uptimeMillis() < deadline) {
                    try (ConversationStore store = new ConversationStore(context, DATABASE, DATABASE_ALIAS)) {
                        boolean receivedNative = false;
                        boolean androidDelivered = false;
                        for (ConversationStore.Entry entry : store.load(remotePeer, Long.MAX_VALUE).entries) {
                            if (!entry.own && "Queued from Linux".equals(entry.text)) receivedNative = true;
                            if (entry.own && "Queued from Android".equals(entry.text)
                                    && entry.delivery == ConversationStore.Entry.DELIVERED) androidDelivered = true;
                        }
                        if (receivedNative && androidDelivered && store.pendingOutbox().isEmpty()) {
                            return "PASS: Android and native queued messages and receipts";
                        }
                    }
                    Thread.sleep(50);
                }
                return "Queued messages or receipts were not delivered";
            }
            local.send("Hello from Android");
            if (!received.await(10, TimeUnit.SECONDS) || !"Hello from Linux".equals(result.get())) {
                return "Native interoperability message failed: " + result.get();
            }
            long deadline = android.os.SystemClock.uptimeMillis() + 10_000;
            while (android.os.SystemClock.uptimeMillis() < deadline) {
                try (ConversationStore store = new ConversationStore(context, DATABASE, DATABASE_ALIAS)) {
                    List<ConversationStore.SocialPost> posts = store.socialPosts(System.currentTimeMillis());
                    boolean nativePostReceived = false;
                    for (ConversationStore.SocialPost post : posts) {
                        if (remotePeer.equals(post.author)
                                && "Hello contacts from Linux".equals(post.text)) {
                            nativePostReceived = true;
                        }
                    }
                    if (nativePostReceived) {
                        if (!local.supportsNativeSocial()) {
                            Thread.sleep(50);
                            continue;
                        }
                        local.sendNativeSocial(System.currentTimeMillis(), "Hello from Android contacts");
                        long acknowledgementDeadline = android.os.SystemClock.uptimeMillis() + 10_000;
                        while (android.os.SystemClock.uptimeMillis() < acknowledgementDeadline) {
                            if (store.pendingOutbox().isEmpty()) {
                                return "PASS: native and Android peers exchanged live and queued social posts with acknowledgement";
                            }
                            Thread.sleep(50);
                        }
                        return "Native transport did not acknowledge the queued Android post";
                    }
                }
                Thread.sleep(50);
            }
            return "Native social post was not saved to the Android feed";
        } catch (Exception error) {
            return "FAIL: native interoperability: " + error;
        } finally {
            if (local != null) local.close();
            if (remote != null) remote.close();
            if (thread != null) {
                try {
                    thread.join(5000);
                    if (thread.isAlive()) throw new AssertionError("Native interoperability session did not stop");
                } catch (InterruptedException error) {
                    Thread.currentThread().interrupt();
                    throw new AssertionError(error);
                }
            }
            if (started) {
                try {
                    java.lang.reflect.Field deliveryField = RemusConnection.class.getDeclaredField("liveDelivery");
                    deliveryField.setAccessible(true);
                    Object delivery = local == null ? null : deliveryField.get(local);
                    if (delivery != null) {
                        java.lang.reflect.Field workerField = LiveDelivery.class.getDeclaredField("worker");
                        workerField.setAccessible(true);
                        ScheduledExecutorService worker = (ScheduledExecutorService) workerField.get(delivery);
                        if (!worker.awaitTermination(5, TimeUnit.SECONDS)) {
                            throw new AssertionError("Native interoperability delivery worker did not stop");
                        }
                    }
                } catch (ReflectiveOperationException error) {
                    throw new AssertionError("Could not wait for interoperability cleanup", error);
                } catch (InterruptedException error) {
                    Thread.currentThread().interrupt();
                    throw new AssertionError(error);
                }
                context.deleteDatabase(DATABASE);
                if (settings.exists() && !context.deleteFile("settings.v1")) {
                    throw new AssertionError("Could not remove interoperability test settings");
                }
                try {
                    KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
                    keys.load(null);
                    keys.deleteEntry(SETTINGS_ALIAS);
                    keys.deleteEntry(DATABASE_ALIAS);
                } catch (Exception error) {
                    throw new AssertionError("Could not remove interoperability test keys", error);
                }
            }
        }
    }

    private NativeInteropSmoke() {}
}
