package org.tabula.remus;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Context;
import android.content.Intent;
import android.graphics.Rect;
import android.os.SystemClock;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.accessibility.AccessibilityNodeInfo;
import android.widget.Button;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.File;
import java.security.KeyStore;
import java.util.concurrent.atomic.AtomicReference;

final class SlateStateSmoke {
    static String run(Instrumentation instrumentation) {
        Context context = instrumentation.getTargetContext();
        File settings = new File(context.getFilesDir(), "settings.v1");
        File identity = new File(context.getFilesDir(), "identity.v1");
        File database = context.getDatabasePath("conversations.v1.db");
        Activity activity = null;
        boolean created = false;
        try {
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            if (settings.exists() || new File(settings.getPath() + ".bak").exists()
                    || new File(settings.getPath() + ".new").exists()
                    || identity.exists() || new File(identity.getPath() + ".bak").exists()
                    || new File(identity.getPath() + ".new").exists()
                    || ConversationStoreSmoke.databaseFilesExist(database)
                    || keys.containsAlias("org.tabula.remus.settings.v1")
                    || keys.containsAlias("org.tabula.remus.identity.v1")
                    || keys.containsAlias("org.tabula.remus.conversations.v1")) {
                return "Existing app data found; refusing to overwrite it";
            }
            created = true;
            String peer = "12".repeat(32);
            JSONArray contacts = new JSONArray().put(new JSONObject()
                .put("alias", "Slate test contact").put("key", peer).put("pinned", true));
            new AppStore(context).save(new JSONObject().put("contacts", contacts)
                .put(CallListeningService.DELIVERY_ENABLED, false));
            try (ConversationStore store = new ConversationStore(context)) {
                store.append(peer, false, "Synthetic unread message");
            }
            activity = instrumentation.startActivitySync(new Intent(context, MainActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            Activity screen = activity;
            instrumentation.waitForIdleSync();
            instrumentation.runOnMainSync(() -> {
                View tile = findDescription(screen.getWindow().getDecorView(),
                    context.getString(R.string.open_pinned_contact, "Slate test contact"));
                if (tile == null || tile.getWidth() <= 0 || tile.getWidth() != tile.getHeight()) {
                    throw new AssertionError("Pinned contact is missing or not square");
                }
            });
            togglePin(instrumentation, screen, context.getString(R.string.unpin_contact));
            waitForPin(instrumentation, screen, context, false);
            togglePin(instrumentation, screen, context.getString(R.string.pin_contact));
            waitForPin(instrumentation, screen, context, true);
            instrumentation.runOnMainSync(() -> {
                Button messages = findButton(screen.getWindow().getDecorView(), context.getString(R.string.messages_tab));
                if (messages == null || !messages.performClick()) throw new AssertionError("Messages tab unavailable");
            });
            waitForDescription(instrumentation, screen, context.getString(R.string.unread_messages_count, 1));
            instrumentation.runOnMainSync(() -> {
                Button entry = findButton(screen.getWindow().getDecorView(), "Slate test contact");
                if (entry == null || !entry.performClick()) throw new AssertionError("Conversation unavailable");
            });
            long deadline = android.os.SystemClock.uptimeMillis() + 10_000;
            while (android.os.SystemClock.uptimeMillis() < deadline) {
                try (ConversationStore store = new ConversationStore(context)) {
                    if (store.unreadCount(peer) == 0) return "PASS: pinned Slate and unread conversation";
                }
                Thread.sleep(100);
            }
            return "FAIL: displayed conversation remained unread";
        } catch (Exception | AssertionError error) {
            return "FAIL: Slate contact state: " + error;
        } finally {
            if (activity != null) {
                Activity finished = activity;
                instrumentation.runOnMainSync(finished::finish);
            }
            if (created) {
                context.stopService(new Intent(context, CallListeningService.class));
                context.stopService(new Intent(context, ActiveCallService.class));
                if (settings.exists() && !context.deleteFile("settings.v1")) {
                    throw new AssertionError("Could not remove Slate test settings");
                }
                if (identity.exists() && !context.deleteFile("identity.v1")) {
                    throw new AssertionError("Could not remove Slate test identity");
                }
                if (database.exists() && !context.deleteDatabase("conversations.v1.db")) {
                    throw new AssertionError("Could not remove Slate test history");
                }
                try {
                    KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
                    keys.load(null);
                    keys.deleteEntry("org.tabula.remus.settings.v1");
                    keys.deleteEntry("org.tabula.remus.identity.v1");
                    keys.deleteEntry("org.tabula.remus.conversations.v1");
                } catch (Exception error) {
                    throw new AssertionError("Could not clean up Slate test keys", error);
                }
            }
        }
    }

    private static void waitForPin(Instrumentation instrumentation, Activity activity, Context context,
            boolean expected) throws Exception {
        long deadline = SystemClock.uptimeMillis() + 10_000;
        String description = context.getString(R.string.open_pinned_contact, "Slate test contact");
        while (SystemClock.uptimeMillis() < deadline) {
            AtomicReference<View> tile = new AtomicReference<>();
            instrumentation.runOnMainSync(() -> tile.set(findDescription(
                activity.getWindow().getDecorView(), description)));
            if ((tile.get() != null) == expected) {
                if (new AppStore(context).load().getJSONArray("contacts").getJSONObject(0)
                        .getBoolean("pinned") != expected) {
                    throw new AssertionError("Contact pin state was not saved");
                }
                return;
            }
            Thread.sleep(100);
        }
        throw new AssertionError("Pinned contact layout did not update");
    }

    private static void togglePin(Instrumentation instrumentation, Activity activity, String action)
            throws InterruptedException {
        instrumentation.runOnMainSync(() -> {
            Button contact = findContactName(activity.getWindow().getDecorView());
            if (contact == null || !contact.performLongClick()) throw new AssertionError("Contact menu unavailable");
        });
        long deadline = android.os.SystemClock.uptimeMillis() + 10_000;
        while (android.os.SystemClock.uptimeMillis() < deadline) {
            AccessibilityNodeInfo root = instrumentation.getUiAutomation().getRootInActiveWindow();
            if (root != null) {
                for (AccessibilityNodeInfo node : root.findAccessibilityNodeInfosByText(action)) {
                    if (action.contentEquals(node.getText())) {
                        Rect bounds = new Rect();
                        node.getBoundsInScreen(bounds);
                        long now = SystemClock.uptimeMillis();
                        MotionEvent down = MotionEvent.obtain(now, now, MotionEvent.ACTION_DOWN,
                            bounds.centerX(), bounds.centerY(), 0);
                        MotionEvent up = MotionEvent.obtain(now, now + 20, MotionEvent.ACTION_UP,
                            bounds.centerX(), bounds.centerY(), 0);
                        try {
                            instrumentation.sendPointerSync(down);
                            instrumentation.sendPointerSync(up);
                        } finally {
                            down.recycle();
                            up.recycle();
                        }
                        instrumentation.waitForIdleSync();
                        return;
                    }
                }
            }
            Thread.sleep(100);
        }
        throw new AssertionError("Contact pin action unavailable");
    }

    private static Button findContactName(View view) {
        if (view instanceof Button && view.isShown() && view.getContentDescription() == null
                && "Slate test contact".contentEquals(((Button) view).getText())) return (Button) view;
        if (view instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) view;
            for (int i = 0; i < group.getChildCount(); i++) {
                Button found = findContactName(group.getChildAt(i));
                if (found != null) return found;
            }
        }
        return null;
    }

    private static void waitForDescription(Instrumentation instrumentation, Activity activity, String description)
            throws InterruptedException {
        long deadline = android.os.SystemClock.uptimeMillis() + 10_000;
        while (android.os.SystemClock.uptimeMillis() < deadline) {
            AtomicReference<View> result = new AtomicReference<>();
            instrumentation.runOnMainSync(() -> result.set(findDescription(
                activity.getWindow().getDecorView(), description)));
            if (result.get() != null) return;
            Thread.sleep(100);
        }
        throw new AssertionError("Unread badge was not displayed");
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

    private static Button findButton(View view, String text) {
        if (view instanceof Button && view.isShown() && text.contentEquals(((Button) view).getText())) {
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

    private SlateStateSmoke() {}
}
