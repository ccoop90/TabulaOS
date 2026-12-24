package org.tabula.remus;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Context;
import android.content.Intent;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowManager;
import android.widget.Button;
import android.widget.EditText;
import android.widget.TextView;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.File;
import java.security.KeyStore;
import java.util.Arrays;
import java.util.Locale;

final class ManualContactSmoke {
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
            if (settings.exists() || new File(settings + ".bak").exists() || new File(settings + ".new").exists()
                    || identity.exists() || new File(identity + ".bak").exists() || new File(identity + ".new").exists()
                    || ConversationStoreSmoke.databaseFilesExist(database)
                    || keys.containsAlias("org.tabula.remus.settings.v1")
                    || keys.containsAlias("org.tabula.remus.identity.v1")
                    || keys.containsAlias("org.tabula.remus.conversations.v1")) {
                return "Existing app data found; refusing to overwrite it";
            }
            created = true;
            new AppStore(context).save(new JSONObject().put("contacts", new JSONArray())
                .put(CallListeningService.DELIVERY_ENABLED, false));
            activity = instrumentation.startActivitySync(new Intent(context, MainActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            Activity screen = activity;
            byte[] privateKey = new IdentityStore(context).loadExisting();
            String ownKey;
            try (RemusConnection connection = new RemusConnection(
                    new CallListeningService.IdentityListener(), privateKey)) {
                ownKey = ConversationStore.hex(connection.publicKey());
            } finally {
                Arrays.fill(privateKey, (byte) 0);
            }
            instrumentation.runOnMainSync(() -> {
                View root = screen.getWindow().getDecorView();
                click(root, context.getString(R.string.invite_contact));
                MainActivity main = (MainActivity) screen;
                View qr = main.qrDialog.getWindow().getDecorView();
                if (!visibleText(qr, context.getString(R.string.own_identity_code, ownKey))
                        || (main.qrDialog.getWindow().getAttributes().flags
                            & WindowManager.LayoutParams.FLAG_SECURE) == 0) {
                    throw new AssertionError("Public identity code or secure dialog missing");
                }
                main.qrDialog.dismiss();
                click(root, context.getString(R.string.enter_contact_code));
            });
            instrumentation.waitForIdleSync();
            instrumentation.runOnMainSync(() -> {
                MainActivity main = (MainActivity) screen;
                View dialog = main.contactDialog.getWindow().getDecorView();
                EditText code = findInput(dialog);
                code.setText("invalid");
                click(dialog, context.getString(R.string.continue_contact_code));
                if (code.getError() == null) throw new AssertionError("Invalid contact code was accepted");
                code.setText("\uff14\uff15".repeat(32));
                click(dialog, context.getString(R.string.continue_contact_code));
                if (code.getError() == null) throw new AssertionError("Non-ASCII contact code was accepted");
                code.setText("45".repeat(32).toUpperCase(Locale.ROOT));
                click(dialog, context.getString(R.string.continue_contact_code));
            });
            instrumentation.waitForIdleSync();
            instrumentation.runOnMainSync(() -> {
                MainActivity main = (MainActivity) screen;
                View dialog = main.contactDialog.getWindow().getDecorView();
                findInput(dialog).setText("Native contact");
                click(dialog, context.getString(R.string.save));
            });
            JSONArray contacts = new AppStore(context).load().getJSONArray("contacts");
            if (contacts.length() != 1
                    || !"45".repeat(32).equals(contacts.getJSONObject(0).getString("key"))
                    || !"Native contact".equals(contacts.getJSONObject(0).getString("alias"))) {
                return "Manual contact code was not saved correctly";
            }
            return "PASS: public identity display and verified manual contact entry";
        } catch (Exception | AssertionError error) {
            return "FAIL: manual contact: " + error;
        } finally {
            if (activity != null) {
                Activity finished = activity;
                instrumentation.runOnMainSync(finished::finish);
            }
            if (created) {
                context.stopService(new Intent(context, CallListeningService.class));
                context.stopService(new Intent(context, ActiveCallService.class));
                if (settings.exists() && !context.deleteFile("settings.v1")) {
                    throw new AssertionError("Could not remove test settings");
                }
                if (identity.exists() && !context.deleteFile("identity.v1")) {
                    throw new AssertionError("Could not remove test identity");
                }
                if (database.exists() && !context.deleteDatabase("conversations.v1.db")) {
                    throw new AssertionError("Could not remove test history");
                }
                try {
                    KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
                    keys.load(null);
                    keys.deleteEntry("org.tabula.remus.settings.v1");
                    keys.deleteEntry("org.tabula.remus.identity.v1");
                    keys.deleteEntry("org.tabula.remus.conversations.v1");
                } catch (Exception error) {
                    throw new AssertionError("Could not clean up test keys", error);
                }
            }
        }
    }

    private static void click(View root, String text) {
        View view = find(root, Button.class, text);
        if (view == null || !view.performClick()) throw new AssertionError("Cannot click " + text);
    }

    private static boolean visibleText(View root, String text) {
        View view = find(root, TextView.class, text);
        return view != null && view.isShown();
    }

    private static EditText findInput(View root) {
        if (root instanceof EditText) return (EditText) root;
        if (root instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) root;
            for (int i = 0; i < group.getChildCount(); i++) {
                EditText found = findInput(group.getChildAt(i));
                if (found != null) return found;
            }
        }
        return null;
    }

    private static View find(View view, Class<? extends TextView> type, String text) {
        if (type.isInstance(view) && text.contentEquals(((TextView) view).getText())) return view;
        if (view instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) view;
            for (int i = 0; i < group.getChildCount(); i++) {
                View found = find(group.getChildAt(i), type, text);
                if (found != null) return found;
            }
        }
        return null;
    }

    private ManualContactSmoke() {}
}
