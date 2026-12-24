package org.tabula.remus;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Context;
import android.content.Intent;
import android.database.DatabaseUtils;
import android.os.SystemClock;
import android.view.View;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.EditText;
import android.widget.TextView;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.File;
import java.security.KeyStore;
import java.util.concurrent.atomic.AtomicBoolean;

final class SocialUiSmoke {
    static String run(Instrumentation instrumentation) {
        return run(instrumentation, false);
    }

    static String runExpiry(Instrumentation instrumentation) {
        return run(instrumentation, true);
    }

    private static String run(Instrumentation instrumentation, boolean expiry) {
        Context context = instrumentation.getTargetContext();
        File settings = new File(context.getFilesDir(), "settings.v1");
        File identity = new File(context.getFilesDir(), "identity.v1");
        File database = context.getDatabasePath("conversations.v1.db");
        Activity activity = null;
        boolean created = false;
        try {
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            if (settings.exists() || new File(settings + ".bak").exists() || new File(settings + ".new").exists()
                    || identity.exists() || new File(identity + ".bak").exists() || new File(identity + ".new").exists()
                    || ConversationStoreSmoke.databaseFilesExist(database)
                    || keys.containsAlias("org.tabula.remus.settings.v1")
                    || keys.containsAlias("org.tabula.remus.identity.v1")
                    || keys.containsAlias("org.tabula.remus.conversations.v1")) {
                return "Existing app data found; refusing to overwrite it";
            }
            created = true;
            String peer = "12".repeat(32);
            JSONArray contacts = new JSONArray().put(new JSONObject().put("alias", "Social contact").put("key", peer));
            new AppStore(context).save(new JSONObject().put("contacts", contacts)
                .put(CallListeningService.DELIVERY_ENABLED, !expiry)
                .put(MainActivity.DELIVERY_NOTIFICATION_ASKED, true));
            if (expiry) {
                long now = System.currentTimeMillis();
                try (ConversationStore store = new ConversationStore(context)) {
                    store.acceptSocial("34".repeat(32), OfflinePayload.social(new byte[16],
                        now - ConversationStore.SOCIAL_RETENTION_MS + 10_000, "Hidden post"), now);
                }
            }
            activity = instrumentation.startActivitySync(new Intent(context, MainActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            Activity screen = activity;
            instrumentation.waitForIdleSync();
            if (expiry) {
                try (ConversationStore store = new ConversationStore(context)) {
                    if (DatabaseUtils.queryNumEntries(store.getReadableDatabase(), "social_posts") != 1) {
                        return "FAIL: hidden post expired before the test started";
                    }
                }
                long expiryDeadline = SystemClock.uptimeMillis() + 25_000;
                while (SystemClock.uptimeMillis() < expiryDeadline) {
                    try (ConversationStore store = new ConversationStore(context)) {
                        if (DatabaseUtils.queryNumEntries(store.getReadableDatabase(), "social_posts") == 0) {
                            return "PASS: hidden contact post expires while the app stays open";
                        }
                    }
                    Thread.sleep(100);
                }
                return "FAIL: hidden contact post remained after expiry";
            }
            instrumentation.runOnMainSync(() -> {
                View root = screen.getWindow().getDecorView();
                Button tab = (Button) find(root, Button.class, context.getString(R.string.social_tab), false);
                if (tab == null || !tab.performClick()) throw new AssertionError("Social tab unavailable");
                EditText composer = (EditText) find(root, EditText.class, context.getString(R.string.social_hint), true);
                Button publish = (Button) find(root, Button.class, context.getString(R.string.social_publish), false);
                if (composer == null || publish == null) throw new AssertionError("Social composer unavailable");
                composer.setText("Social UI post");
                if (!publish.performClick()) throw new AssertionError("Social post action unavailable");
            });
            long deadline = SystemClock.uptimeMillis() + 15_000;
            while (SystemClock.uptimeMillis() < deadline) {
                AtomicBoolean visible = new AtomicBoolean();
                instrumentation.runOnMainSync(() -> visible.set(find(screen.getWindow().getDecorView(),
                    TextView.class, "Social UI post", false) != null));
                try (ConversationStore store = new ConversationStore(context)) {
                    if (visible.get() && store.socialPosts(System.currentTimeMillis()).size() == 1
                            && store.pendingOutbox().size() == 1
                            && store.pendingOutbox().get(0).recipient.equals(peer)) {
                        return "PASS: social composer saves and displays the contact snapshot";
                    }
                }
                Thread.sleep(100);
            }
            return "FAIL: social post was not saved and displayed";
        } catch (Exception | AssertionError error) {
            return "FAIL: Social UI: " + error;
        } finally {
            if (activity != null) {
                Activity finished = activity;
                instrumentation.runOnMainSync(finished::finish);
            }
            if (created) {
                context.stopService(new Intent(context, CallListeningService.class));
                context.stopService(new Intent(context, ActiveCallService.class));
                if (settings.exists() && !context.deleteFile("settings.v1")) {
                    throw new AssertionError("Could not remove social UI test settings");
                }
                if (identity.exists() && !context.deleteFile("identity.v1")) {
                    throw new AssertionError("Could not remove social UI test identity");
                }
                if (database.exists() && !context.deleteDatabase("conversations.v1.db")) {
                    throw new AssertionError("Could not remove social UI test history");
                }
                try {
                    KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
                    keys.load(null);
                    keys.deleteEntry("org.tabula.remus.settings.v1");
                    keys.deleteEntry("org.tabula.remus.identity.v1");
                    keys.deleteEntry("org.tabula.remus.conversations.v1");
                } catch (Exception error) {
                    throw new AssertionError("Could not clean up social UI test keys", error);
                }
            }
        }
    }

    private static View find(View view, Class<? extends TextView> type, String text, boolean hint) {
        if (type.isInstance(view) && view.isShown() && (type != TextView.class || !(view instanceof EditText))) {
            TextView found = (TextView) view;
            CharSequence value = hint ? found.getHint() : found.getText();
            if (value != null && text.contentEquals(value)) return view;
        }
        if (view instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) view;
            for (int i = 0; i < group.getChildCount(); i++) {
                View found = find(group.getChildAt(i), type, text, hint);
                if (found != null) return found;
            }
        }
        return null;
    }

    private SocialUiSmoke() {}
}
