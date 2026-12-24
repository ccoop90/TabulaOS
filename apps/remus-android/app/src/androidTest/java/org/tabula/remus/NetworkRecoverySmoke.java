package org.tabula.remus;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Context;
import android.content.Intent;
import android.net.ConnectivityManager;
import android.net.Network;
import android.os.SystemClock;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.File;
import java.io.IOException;
import java.lang.reflect.Field;
import java.security.KeyStore;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;

final class NetworkRecoverySmoke {
    static String run(Instrumentation instrumentation) {
        Context context = instrumentation.getTargetContext();
        Activity activity = null;
        boolean setup = false;
        AutoRelayTransport.Connector original = MainActivity.automaticConnector;
        try {
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            for (String name : new String[] {"identity.v1", "identity.v1.bak", "identity.v1.new",
                    "settings.v1", "settings.v1.bak", "settings.v1.new"}) {
                if (new File(context.getFilesDir(), name).exists()) {
                    return "Existing app data; refusing to overwrite it";
                }
            }
            if (ConversationStoreSmoke.databaseFilesExist(context.getDatabasePath("conversations.v1.db"))
                    || keys.containsAlias("org.tabula.remus.identity.v1")
                    || keys.containsAlias("org.tabula.remus.settings.v1")
                    || keys.containsAlias("org.tabula.remus.conversations.v1")) {
                return "Existing app data; refusing to overwrite it";
            }
            ConnectivityManager manager = (ConnectivityManager) context.getSystemService(Context.CONNECTIVITY_SERVICE);
            Network network = manager.getActiveNetwork();
            if (network == null) return "Test requires an active default network";
            String peer = "12".repeat(32);
            setup = true;
            new AppStore(context).save(new JSONObject()
                .put(CallListeningService.DELIVERY_ENABLED, false)
                .put("contacts", new JSONArray().put(new JSONObject().put("key", peer).put("alias", "Test"))));
            AtomicInteger attempts = new AtomicInteger();
            MainActivity.automaticConnector = (selected, connection, host, port, key, turn, turnPort) -> {
                attempts.incrementAndGet();
                throw new IOException("Controlled network recovery test");
            };
            activity = instrumentation.startActivitySync(new Intent(context, MainActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            Activity screen = activity;
            Field peerKey = field("peerKey");
            Field automatic = field("automaticRelay");
            Field callNetwork = field("callNetwork");
            Field invalidated = field("automaticNetworkInvalidated");
            Field callId = field("callId");
            Field callbackField = field("networkCallback");
            ConnectivityManager.NetworkCallback callback =
                (ConnectivityManager.NetworkCallback) callbackField.get(screen);
            instrumentation.runOnMainSync(() -> {
                try {
                    peerKey.set(screen, peer);
                    automatic.setBoolean(screen, true);
                    callNetwork.set(screen, network);
                    callId.set(screen, "active-test-call");
                    callback.onLost(network);
                    callback.onAvailable(network);
                } catch (IllegalAccessException error) {
                    throw new AssertionError(error);
                }
            });
            instrumentation.waitForIdleSync();
            if (attempts.get() != 0 || !invalidated.getBoolean(screen)) {
                return "Network loss did not defer recovery during a call";
            }
            instrumentation.runOnMainSync(() -> {
                try {
                    callId.set(screen, null);
                    callback.onAvailable(network);
                } catch (IllegalAccessException error) {
                    throw new AssertionError(error);
                }
            });
            if (!waitForAttempts(attempts, 1)) return "Lost network did not trigger recovery after the call";
            instrumentation.waitForIdleSync();
            callback.onAvailable(network);
            instrumentation.waitForIdleSync();
            if (attempts.get() != 1) return "Unchanged network triggered a duplicate reconnect";

            Network oldNetwork = Network.fromNetworkHandle(network.getNetworkHandle() + (1L << 32));
            instrumentation.runOnMainSync(() -> {
                try {
                    callNetwork.set(screen, oldNetwork);
                    callback.onAvailable(network);
                } catch (IllegalAccessException error) {
                    throw new AssertionError(error);
                }
            });
            if (!waitForAttempts(attempts, 2)) return "Changed default network did not trigger recovery";
            instrumentation.waitForIdleSync();
            instrumentation.runOnMainSync(() -> {
                try {
                    callNetwork.set(screen, null);
                    invalidated.setBoolean(screen, true);
                    callback.onAvailable(network);
                } catch (IllegalAccessException error) {
                    throw new AssertionError(error);
                }
            });
            if (!waitForAttempts(attempts, 3)) return "Initially offline connection did not recover";
            return "PASS: network changes reconnect once, defer during calls, and recover from offline";
        } catch (Exception error) {
            return "Network recovery test failed: " + error;
        } finally {
            if (activity != null) {
                Activity screen = activity;
                instrumentation.runOnMainSync(screen::finish);
                instrumentation.waitForIdleSync();
            }
            MainActivity.automaticConnector = original;
            if (setup) {
                try {
                    ConversationStore.HISTORY_WORKER.submit(() -> {}).get(10, TimeUnit.SECONDS);
                } catch (Exception error) {
                    throw new AssertionError("Could not finish test history work", error);
                }
                TransientCallServiceSmoke.cleanup(context);
            }
        }
    }

    private static Field field(String name) throws NoSuchFieldException {
        Field field = MainActivity.class.getDeclaredField(name);
        field.setAccessible(true);
        return field;
    }

    private static boolean waitForAttempts(AtomicInteger attempts, int count) throws InterruptedException {
        long deadline = SystemClock.uptimeMillis() + 10_000;
        while (attempts.get() < count && SystemClock.uptimeMillis() < deadline) Thread.sleep(25);
        return attempts.get() == count;
    }

    private NetworkRecoverySmoke() {}
}
