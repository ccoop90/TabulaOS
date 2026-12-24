package org.tabula.remus;

import android.content.Context;
import android.os.SystemClock;

import java.io.IOException;
import java.net.ServerSocket;
import java.net.Socket;
import java.security.KeyStore;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicReference;

final class ConnectionHeartbeatSmoke {
    private static final String DB = "heartbeat-smoke.db";
    private static final String ALIAS = "org.tabula.remus.heartbeat-smoke";
    private static final String HELLO = "Remus delivery compatibility check. Update Remus for delivery receipts. [delivery-v1:";
    private static final String READY = "Remus delivery compatibility confirmation [delivery-v1:";

    static String run(Context context) {
        RemusConnection sender = null;
        RemusConnection receiver = null;
        Thread first = null;
        Thread second = null;
        boolean started = false;
        try {
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            if (ConversationStoreSmoke.databaseFilesExist(context.getDatabasePath(DB))
                    || keys.containsAlias(ALIAS)) return "Existing heartbeat test data; refusing to overwrite it";
            started = true;
            AtomicReference<RemusConnection> remote = new AtomicReference<>();
            AtomicReference<String> failure = new AtomicReference<>();
            AtomicInteger hellos = new AtomicInteger();
            RemusConnection.Listener listener = new RemusConnection.Listener() {
                @Override public void onConnected() {}
                @Override public void onMessage(String text) {
                    if (!text.startsWith(HELLO)) {
                        failure.set("Unexpected peer message");
                    } else if (hellos.incrementAndGet() == 1) {
                        try {
                            remote.get().sendDeliveryNotice(READY + text.substring(HELLO.length()));
                        } catch (IOException error) {
                            failure.set("Could not respond to compatibility check: " + error);
                        }
                    }
                }
                @Override public void onError(String error) { failure.compareAndSet(null, error); }
                @Override public void onClosed() {}
            };
            sender = new RemusConnection(new RemusConnection.Listener() {
                @Override public void onConnected() {}
                @Override public void onMessage(String text) { failure.set("Unexpected sender message"); }
                @Override public void onError(String error) { failure.compareAndSet(null, error); }
                @Override public void onClosed() {}
            });
            receiver = new RemusConnection(listener);
            remote.set(receiver);
            sender.enableLiveDelivery(context, receiver.publicKey(), () -> new ConversationStore(context, DB, ALIAS));
            RemusConnection local = sender;
            RemusConnection other = receiver;
            byte[] localKey = sender.publicKey();
            byte[] otherKey = receiver.publicKey();
            try (ServerSocket server = new ServerSocket(0)) {
                Socket outgoing = new Socket("127.0.0.1", server.getLocalPort());
                Socket incoming = server.accept();
                first = new Thread(() -> local.run(outgoing, otherKey, true));
                second = new Thread(() -> other.run(incoming, localKey, false));
                first.start();
                second.start();
            }
            long deadline = SystemClock.uptimeMillis() + 10_000;
            while (!sender.supportsLiveDelivery() && SystemClock.uptimeMillis() < deadline) Thread.sleep(25);
            if (!sender.supportsLiveDelivery()) return "Compatibility negotiation failed: " + failure.get();
            deadline = SystemClock.uptimeMillis() + 25_000;
            while (hellos.get() < 2 && SystemClock.uptimeMillis() < deadline) Thread.sleep(50);
            if (hellos.get() < 2 || !sender.isConnected()) return "Heartbeat was not sent on a live connection";
            deadline = SystemClock.uptimeMillis() + 55_000;
            while (sender.isConnected() && SystemClock.uptimeMillis() < deadline) Thread.sleep(100);
            if (sender.isConnected()) return "Unresponsive peer did not time out";
            return "PASS: compatible silent peer detected and stale connection closed";
        } catch (Exception error) {
            return "Heartbeat test failed: " + error;
        } finally {
            if (sender != null) sender.close();
            if (receiver != null) receiver.close();
            try {
                if (first != null) first.join(5000);
                if (second != null) second.join(5000);
                if (started) {
                    context.deleteDatabase(DB);
                    KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
                    keys.load(null);
                    keys.deleteEntry(ALIAS);
                }
            } catch (Exception error) {
                throw new AssertionError("Could not clean up heartbeat test", error);
            }
        }
    }

    private ConnectionHeartbeatSmoke() {}
}
