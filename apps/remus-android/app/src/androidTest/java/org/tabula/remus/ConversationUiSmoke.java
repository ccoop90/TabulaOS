package org.tabula.remus;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.net.ConnectivityManager;
import android.net.Network;
import android.view.View;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.EditText;
import android.widget.TextView;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.File;
import java.security.KeyStore;
import java.util.Arrays;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;

final class ConversationUiSmoke {
    static String run(Instrumentation instrumentation) {
        Context context = instrumentation.getTargetContext();
        File settings = new File(context.getFilesDir(), "settings.v1");
        File database = context.getDatabasePath("conversations.v1.db");
        Activity activity = null;
        Thread remoteThread = null;
        RemusConnection remote = null;
        boolean settingsKeyExisted = false;
        boolean historyKeyExisted = false;
        boolean setupStarted = false;
        try {
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            if (settings.exists() || new File(settings.getPath() + ".bak").exists()
                    || new File(settings.getPath() + ".new").exists()
                    || ConversationStoreSmoke.databaseFilesExist(database)) {
                return "Existing app data found; refusing to overwrite it";
            }
            settingsKeyExisted = keys.containsAlias("org.tabula.remus.settings.v1");
            historyKeyExisted = keys.containsAlias("org.tabula.remus.conversations.v1");
            setupStarted = true;
            CountDownLatch connected = new CountDownLatch(1);
            LinkedBlockingQueue<String> received = new LinkedBlockingQueue<>();
            LinkedBlockingQueue<CallSignal> signals = new LinkedBlockingQueue<>();
            AtomicReference<String> failure = new AtomicReference<>();
            remote = new RemusConnection(new RemusConnection.Listener() {
                @Override public void onConnected() { connected.countDown(); }
                @Override public void onMessage(String text) { received.add(text); }
                @Override public void onCallSignal(CallSignal signal) { signals.add(signal); }
                @Override public void onError(String error) { failure.compareAndSet(null, error); }
                @Override public void onClosed() {}
            });
            byte[] privateKey = new IdentityStore(context).loadOrCreate();
            byte[] ownKey;
            try (RemusConnection identity = new RemusConnection(new RemusConnection.Listener() {
                @Override public void onConnected() {}
                @Override public void onMessage(String text) {}
                @Override public void onError(String error) {}
                @Override public void onClosed() {}
            }, privateKey)) {
                ownKey = identity.publicKey();
            } finally {
                Arrays.fill(privateKey, (byte) 0);
            }
            String contactKey = hex(remote.publicKey());
            JSONObject contact = new JSONObject().put("alias", "History test contact").put("key", contactKey);
            String otherKey = "45".repeat(32);
            JSONObject other = new JSONObject().put("alias", "Other chat").put("key", otherKey);
            new AppStore(context).save(new JSONObject().put("contacts", new JSONArray().put(contact).put(other)));
            try (ConversationStore store = new ConversationStore(context)) {
                for (int i = 0; i < 51; i++) store.append(contactKey, false, "History item " + i);
                store.append(otherKey, false, "Other recent message");
            }
            activity = open(instrumentation, context);
            Activity first = activity;
            click(instrumentation, first, context.getString(R.string.messages_tab));
            waitForText(instrumentation, first, "History item 50");
            waitForText(instrumentation, first, "Other recent message");
            assertChatOrder(instrumentation, first, "Other chat", "History test contact");
            click(instrumentation, first, context.getString(R.string.contacts_tab));
            clickDescription(instrumentation, first, context.getString(R.string.call_contact, "History test contact"));
            waitForText(instrumentation, first, context.getString(R.string.call_waiting_contact));
            click(instrumentation, first, context.getString(R.string.call_cancel));
            waitForText(instrumentation, first, context.getString(R.string.call_cancelled));
            click(instrumentation, first, context.getString(R.string.contacts_tab));
            clickDescription(instrumentation, first, context.getString(R.string.call_contact, "History test contact"));
            if (context.checkSelfPermission(android.Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
                return "Microphone permission is required for the call test";
            }

            Network network = ((ConnectivityManager) context.getSystemService(Context.CONNECTIVITY_SERVICE))
                .getActiveNetwork();
            if (network == null) return "No active network for relay test";
            RemusConnection peer = remote;
            remoteThread = new Thread(() -> {
                try {
                    AutoRelayTransport.Connected relay = AutoRelayTransport.connect(network, peer,
                        context.getString(R.string.default_relay_host), 41415, ownKey,
                        context.getString(R.string.default_turn_address), 3479);
                    peer.run(relay.socket, ownKey,
                        RelayTransport.initiatorFor(hex(peer.publicKey()), hex(ownKey)));
                } catch (Exception error) {
                    failure.compareAndSet(null, error.toString());
                }
            });
            remoteThread.start();
            if (!connected.await(30, TimeUnit.SECONDS)) return "Relay connection failed: " + failure.get();
            CallSignal offer = signals.poll(30, TimeUnit.SECONDS);
            if (offer == null || !offer.type.equals("offer")) {
                return "Contact call did not place a call after connecting: " + failure.get();
            }
            click(instrumentation, first, context.getString(R.string.call_hangup));
            click(instrumentation, first, context.getString(R.string.contacts_tab));
            clickDescription(instrumentation, first, context.getString(R.string.message_contact, "History test contact"));
            waitForText(instrumentation, first, "History item 50");
            click(instrumentation, first, context.getString(R.string.older_messages));
            waitForText(instrumentation, first, "History item 0");
            click(instrumentation, first, context.getString(R.string.latest_messages));
            waitForText(instrumentation, first, "History item 50");

            waitForEnabled(instrumentation, first, context.getString(R.string.send));
            peer.send("Incoming saved message");
            waitForText(instrumentation, first, "Peer: Incoming saved message");
            instrumentation.runOnMainSync(() -> {
                View root = first.getWindow().getDecorView();
                EditText input = findInput(root, context.getString(R.string.message_hint));
                if (input == null) throw new AssertionError("Message input not found");
                input.setText("Outgoing saved message");
                Button send = findButton(root, context.getString(R.string.send));
                if (send == null || !send.performClick()) throw new AssertionError("Could not send message");
            });
            if (!"Outgoing saved message".equals(received.poll(15, TimeUnit.SECONDS))) {
                return "Remote peer did not receive the message: " + failure.get();
            }
            waitForText(instrumentation, first, "You: Outgoing saved message");
            click(instrumentation, first, context.getString(R.string.messages_tab));
            waitForText(instrumentation, first, "You: Outgoing saved message");
            assertChatOrder(instrumentation, first, "History test contact", "Other chat");
            click(instrumentation, first, "History test contact");
            waitForText(instrumentation, first, "Peer: Incoming saved message");
            instrumentation.runOnMainSync(first::finish);
            activity = null;
            peer.close();
            remoteThread.join(10000);
            if (remoteThread.isAlive()) return "Relay test did not stop";
            activity = open(instrumentation, context);
            Activity reopened = activity;
            click(instrumentation, reopened, "History test contact");
            waitForText(instrumentation, reopened, "Peer: Incoming saved message");
            waitForText(instrumentation, reopened, "You: Outgoing saved message");
            return "PASS: contact actions, queued call, chat previews, paging and live messages";
        } catch (Exception | AssertionError error) {
            return "Conversation UI test failed: " + error;
        } finally {
            if (activity != null) {
                Activity finished = activity;
                instrumentation.runOnMainSync(finished::finish);
            }
            if (remote != null) remote.close();
            if (remoteThread != null) {
                try {
                    remoteThread.join(10000);
                } catch (InterruptedException error) {
                    Thread.currentThread().interrupt();
                }
            }
            if (setupStarted) {
                if (settings.exists() && !context.deleteFile("settings.v1")) {
                    throw new AssertionError("Could not remove conversation UI test settings");
                }
                if (database.exists() && !context.deleteDatabase("conversations.v1.db")) {
                    throw new AssertionError("Could not remove conversation UI test history");
                }
                try {
                    KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
                    keys.load(null);
                    if (!settingsKeyExisted) keys.deleteEntry("org.tabula.remus.settings.v1");
                    if (!historyKeyExisted) keys.deleteEntry("org.tabula.remus.conversations.v1");
                } catch (Exception error) {
                    throw new AssertionError("Could not clean up conversation UI test keys", error);
                }
            }
        }
    }

    private static Activity open(Instrumentation instrumentation, Context context) {
        return instrumentation.startActivitySync(new Intent(context, MainActivity.class)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
    }

    private static void click(Instrumentation instrumentation, Activity activity, String text) {
        instrumentation.runOnMainSync(() -> {
            Button button = findButton(activity.getWindow().getDecorView(), text);
            if (button == null || !button.isEnabled() || !button.performClick()) {
                throw new AssertionError("Button unavailable: " + text);
            }
        });
    }

    private static void clickDescription(Instrumentation instrumentation, Activity activity, String description) {
        instrumentation.runOnMainSync(() -> {
            View view = findDescription(activity.getWindow().getDecorView(), description);
            if (view == null || !view.isEnabled() || !view.performClick()) {
                throw new AssertionError("Action unavailable: " + description);
            }
        });
    }

    private static View findDescription(View view, String description) {
        if (view.isShown() && description.contentEquals(view.getContentDescription() == null
                ? "" : view.getContentDescription())) return view;
        if (view instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) view;
            for (int i = 0; i < group.getChildCount(); i++) {
                View found = findDescription(group.getChildAt(i), description);
                if (found != null) return found;
            }
        }
        return null;
    }

    private static void assertChatOrder(Instrumentation instrumentation, Activity activity, String first, String second) {
        instrumentation.runOnMainSync(() -> {
            List<String> names = new ArrayList<>();
            collectChatNames(activity.getWindow().getDecorView(), first, second, names);
            if (names.size() != 2 || !names.get(0).equals(first) || !names.get(1).equals(second)) {
                throw new AssertionError("Chats were not ordered by the latest saved message");
            }
        });
    }

    private static void collectChatNames(View view, String first, String second, List<String> names) {
        if (view.isShown() && view instanceof Button) {
            String text = ((Button) view).getText().toString();
            if (text.equals(first) || text.equals(second)) names.add(text);
        }
        if (view instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) view;
            for (int i = 0; i < group.getChildCount(); i++) collectChatNames(group.getChildAt(i), first, second, names);
        }
    }

    private static void waitForText(Instrumentation instrumentation, Activity activity, String text)
            throws InterruptedException {
        for (int i = 0; i < 150; i++) {
            boolean[] found = {false};
            instrumentation.runOnMainSync(() ->
                found[0] = containsText(activity.getWindow().getDecorView(), text));
            if (found[0]) return;
            Thread.sleep(100);
        }
        throw new AssertionError("Text did not appear: " + text);
    }

    private static void waitForEnabled(Instrumentation instrumentation, Activity activity, String text)
            throws InterruptedException {
        for (int i = 0; i < 150; i++) {
            boolean[] enabled = {false};
            instrumentation.runOnMainSync(() -> {
                Button button = findButton(activity.getWindow().getDecorView(), text);
                enabled[0] = button != null && button.isEnabled();
            });
            if (enabled[0]) return;
            Thread.sleep(100);
        }
        throw new AssertionError("Button did not become available: " + text);
    }

    private static boolean containsText(View view, String text) {
        if (view.isShown() && view instanceof TextView
                && ((TextView) view).getText().toString().contains(text)) return true;
        if (view instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) view;
            for (int i = 0; i < group.getChildCount(); i++) {
                if (containsText(group.getChildAt(i), text)) return true;
            }
        }
        return false;
    }

    private static Button findButton(View view, String text) {
        if (view.isShown() && view instanceof Button && ((Button) view).getText().toString().equals(text)) {
            return (Button) view;
        }
        if (view instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) view;
            for (int i = 0; i < group.getChildCount(); i++) {
                Button found = findButton(group.getChildAt(i), text);
                if (found != null) return found;
            }
        }
        return null;
    }

    private static EditText findInput(View view, String hint) {
        if (view.isShown() && view instanceof EditText && ((EditText) view).getHint() != null
                && hint.contentEquals(((EditText) view).getHint())) {
            return (EditText) view;
        }
        if (view instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) view;
            for (int i = 0; i < group.getChildCount(); i++) {
                EditText found = findInput(group.getChildAt(i), hint);
                if (found != null) return found;
            }
        }
        return null;
    }

    private static String hex(byte[] value) {
        StringBuilder text = new StringBuilder();
        for (byte b : value) text.append(String.format(Locale.ROOT, "%02x", b & 0xff));
        return text.toString();
    }

    private ConversationUiSmoke() {}
}
