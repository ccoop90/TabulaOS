package org.tabula.remus;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ApplicationInfo;
import android.view.View;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.EditText;
import android.widget.TextView;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.File;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.security.GeneralSecurityException;
import java.security.KeyStore;
import java.util.Arrays;
import javax.crypto.AEADBadTagException;
import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;

final class AppUiSmoke {
    static String run(Instrumentation instrumentation) {
        Context context = instrumentation.getTargetContext();
        File settings = new File(context.getFilesDir(), "settings.v1");
        if (settings.exists()) return "Settings already exist; refusing to overwrite them";
        Activity activity = null;
        try {
            SetupQr setup = new SetupQr("relay.example.com", 41415, "ab".repeat(32),
                "203.0.113.1", 3478, "remus", "0123456789abcdef");
            AppStore store = new AppStore(context);
            activity = instrumentation.startActivitySync(new Intent(context, MainActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            Activity fresh = activity;
            verifyDeviceBoundIdentity(context);
            instrumentation.runOnMainSync(() -> {
                View root = fresh.getWindow().getDecorView();
                if (!visibleButton(root, context.getString(R.string.scan_contact))) {
                    throw new AssertionError("Contacts are not shown on first launch");
                }
                if (visibleButton(root, context.getString(R.string.scan_setup))) {
                    throw new AssertionError("Settings replaced contacts on first launch");
                }
                click(root, context.getString(R.string.invite_contact));
                MainActivity screen = (MainActivity) fresh;
                if (screen.qrDialog == null || !screen.qrDialog.isShowing()) {
                    throw new AssertionError("Contact code required setup");
                }
                screen.qrDialog.dismiss();
                screen.acceptSharedKey(new KeyQr.SharedKey("23".repeat(32), null, true));
            });
            instrumentation.waitForIdleSync();
            instrumentation.runOnMainSync(() -> {
                MainActivity screen = (MainActivity) fresh;
                View window = screen.contactDialog.getWindow().getDecorView();
                if (visibleInputs(window) != 1) throw new AssertionError("Contact form exposed a key");
                findInput(window).setText("Example contact");
                click(window, context.getString(R.string.save));
                if (screen.qrDialog == null || !screen.qrDialog.isShowing()) {
                    throw new AssertionError("Invitation did not show a return code");
                }
                screen.qrDialog.dismiss();
            });
            saveInvitation(instrumentation, fresh, context, new InviteQr("23".repeat(32), setup), "Example contact");
            JSONObject freshData = store.load();
            if (!setup.encode().equals(freshData.getString("setup"))
                    || !"Example contact".equals(freshData.getJSONArray("contacts").getJSONObject(0).getString("alias"))) {
                return "Invitation did not automatically configure a new device";
            }
            instrumentation.runOnMainSync(() ->
                ((MainActivity) fresh).acceptSharedKey(new KeyQr.SharedKey("45".repeat(32), null)));
            instrumentation.runOnMainSync(() -> {
                MainActivity screen = (MainActivity) fresh;
                View window = screen.contactDialog.getWindow().getDecorView();
                if (visibleInputs(window) != 1) throw new AssertionError("Scanned key was not hidden");
                findInput(window).setText("Second contact");
                click(window, context.getString(R.string.save));
                if (screen.qrDialog != null) throw new AssertionError("Return code caused a scan loop");
            });
            instrumentation.runOnMainSync(fresh::finish);
            activity = null;
            if (!context.deleteFile("settings.v1")) return "Could not remove first-launch test settings";
            JSONObject contact = new JSONObject().put("alias", "Example contact")
                .put("key", "23".repeat(32));
            store.save(new JSONObject().put("contacts", new JSONArray().put(contact)));
            activity = instrumentation.startActivitySync(new Intent(context, MainActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            Activity unconfigured = activity;
            instrumentation.runOnMainSync(() -> {
                View root = unconfigured.getWindow().getDecorView();
                click(root, "Example contact");
                if (!visibleButton(root, context.getString(R.string.send))
                        || visibleButton(root, context.getString(R.string.scan_setup))) {
                    throw new AssertionError("Contact required manual setup");
                }
                if (!findButton(root, context.getString(R.string.send)).isEnabled()) {
                    throw new AssertionError("Queued messaging was disabled for a saved contact");
                }
                click(root, context.getString(R.string.calls_tab));
                if (!findButton(root, context.getString(R.string.call_start)).isEnabled()) {
                    throw new AssertionError("Calling was disabled for a saved contact");
                }
            });
            instrumentation.runOnMainSync(unconfigured::finish);
            activity = null;
            JSONObject original = new JSONObject().put("setup", setup.encode())
                .put("contacts", new JSONArray().put(contact));
            store.save(original);
            JSONObject loaded = store.load();
            if (!setup.encode().equals(loaded.getString("setup"))
                    || !"Example contact".equals(loaded.getJSONArray("contacts").getJSONObject(0).getString("alias"))) {
                return "Saved settings or contacts did not round-trip";
            }
            String disk = new String(Files.readAllBytes(settings.toPath()), StandardCharsets.ISO_8859_1);
            if (disk.contains("Example contact") || disk.contains(setup.password) || disk.contains(setup.room)) {
                return "Settings or contact data is visible in the encrypted file";
            }
            activity = instrumentation.startActivitySync(new Intent(context, MainActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            Activity current = activity;
            instrumentation.runOnMainSync(() -> {
                if (!visibleButton(current.getWindow().getDecorView(), "Example contact")) {
                    throw new AssertionError("Saved contacts are not shown on launch");
                }
            });
            SetupQr updated = new SetupQr("relay2.example.com", 41415, "cd".repeat(32),
                "203.0.113.2", 3478, "remus", "setup-password");
            instrumentation.runOnMainSync(() -> ((MainActivity) current).importSetup(updated.encode()));
            if (!updated.encode().equals(store.load().getString("setup"))) {
                return "Scanned settings were not saved";
            }
            instrumentation.runOnMainSync(() -> ((MainActivity) current).importSetup("invalid QR"));
            if (!updated.encode().equals(store.load().getString("setup"))) {
                return "Invalid QR changed the saved settings";
            }
            InviteQr invite = new InviteQr("23".repeat(32), updated);
            saveInvitation(instrumentation, current, context, invite, "Renamed contact");
            loaded = store.load();
            if (!updated.encode().equals(loaded.getString("setup"))
                    || loaded.getJSONArray("contacts").length() != 1
                    || !"Renamed contact".equals(loaded.getJSONArray("contacts").getJSONObject(0).getString("alias"))) {
                return "Invitation did not update existing contact and settings";
            }
            instrumentation.runOnMainSync(() -> {
                View root = current.getWindow().getDecorView();
                click(root, context.getString(R.string.contacts_tab));
                if (!visibleButton(root, "Renamed contact")) throw new AssertionError("Saved contact not shown");
                click(root, context.getString(R.string.calls_tab));
                click(root, context.getString(R.string.messages_tab));
                click(root, context.getString(R.string.settings));
                if (!visibleButton(root, context.getString(R.string.show_advanced))
                        || visibleButton(root, context.getString(R.string.show_qr))) {
                    throw new AssertionError("Advanced settings are not hidden by default");
                }
                click(root, context.getString(R.string.show_advanced));
                if (!visibleButton(root, context.getString(R.string.show_qr))) {
                    throw new AssertionError("Advanced settings did not open");
                }
                if (visibleText(root, "23".repeat(32))) {
                    throw new AssertionError("Contact key is displayed");
                }
                click(root, context.getString(R.string.contacts_tab));
                if (!visibleButton(root, "Renamed contact")) throw new AssertionError("Contact disappeared");
                click(root, context.getString(R.string.invite_contact));
                MainActivity screen = (MainActivity) current;
                if (screen.qrDialog == null || !screen.qrDialog.isShowing()) {
                    throw new AssertionError("Contact code did not open");
                }
                screen.qrDialog.dismiss();
            });
            instrumentation.runOnMainSync(current::finish);
            activity = null;
            activity = instrumentation.startActivitySync(new Intent(context, MainActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            Activity restarted = activity;
            instrumentation.runOnMainSync(() -> {
                View root = restarted.getWindow().getDecorView();
                click(root, context.getString(R.string.contacts_tab));
                if (!visibleButton(root, "Renamed contact")) throw new AssertionError("Contact did not persist");
            });
            byte[] corrupted = Files.readAllBytes(settings.toPath());
            corrupted[corrupted.length - 1] ^= 1;
            Files.write(settings.toPath(), corrupted);
            try {
                store.load();
                return "Tampered settings were accepted";
            } catch (GeneralSecurityException expected) {
                if (!java.util.Arrays.equals(corrupted, Files.readAllBytes(settings.toPath()))) {
                    return "Tampered settings were unexpectedly replaced";
                }
            }
            return "PASS: invitation auto-configuration, contacts, navigation, restart and tamper rejection";
        } catch (Exception | AssertionError error) {
            return "App UI test failed: " + error;
        } finally {
            if (activity != null) {
                Activity finalActivity = activity;
                instrumentation.runOnMainSync(finalActivity::finish);
            }
            if (settings.exists() && !context.deleteFile("settings.v1")) {
                throw new IllegalStateException("Could not remove test settings");
            }
        }
    }

    private static void click(View root, String text) {
        Button button = findButton(root, text);
        if (button == null || !button.performClick()) throw new AssertionError("Cannot click " + text);
    }

    private static void verifyDeviceBoundIdentity(Context context) throws Exception {
        if ((context.getApplicationInfo().flags & ApplicationInfo.FLAG_ALLOW_BACKUP) != 0) {
            throw new AssertionError("App backup is enabled");
        }
        KeyStore keystore = KeyStore.getInstance("AndroidKeyStore");
        keystore.load(null);
        SecretKey stored = (SecretKey) keystore.getKey("org.tabula.remus.identity.v1", null);
        if (stored == null || stored.getEncoded() != null) {
            throw new AssertionError("Identity wrapping key is exportable or missing");
        }
        byte[] envelope = Files.readAllBytes(new File(context.getFilesDir(), "identity.v1").toPath());
        KeyGenerator generator = KeyGenerator.getInstance("AES");
        generator.init(256);
        Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
        cipher.init(Cipher.DECRYPT_MODE, generator.generateKey(), new GCMParameterSpec(128, envelope, 1, 12));
        cipher.updateAAD(new byte[]{1});
        try {
            byte[] plaintext = cipher.doFinal(envelope, 13, envelope.length - 13);
            Arrays.fill(plaintext, (byte) 0);
            throw new AssertionError("Identity decrypted with another device key");
        } catch (AEADBadTagException expected) {
            // A different device's wrapping key must not decrypt the identity.
        }
    }

    private static void saveInvitation(Instrumentation instrumentation, Activity activity,
            Context context, InviteQr invite, String name) {
        instrumentation.runOnMainSync(() -> ((MainActivity) activity).acceptInvitation(invite));
        instrumentation.waitForIdleSync();
        instrumentation.runOnMainSync(() -> {
            if (((MainActivity) activity).contactDialog == null) throw new AssertionError("Invitation form not shown");
            View window = ((MainActivity) activity).contactDialog.getWindow().getDecorView();
            if (visibleInputs(window) != 1) throw new AssertionError("Invitation key was not hidden");
            EditText input = findInput(window);
            if (input == null) throw new AssertionError("Invitation alias missing");
            input.setText(name);
            click(window, context.getString(R.string.save));
            if (((MainActivity) activity).qrDialog == null || !((MainActivity) activity).qrDialog.isShowing()) {
                throw new AssertionError("Return contact code was not shown");
            }
            ((MainActivity) activity).qrDialog.dismiss();
        });
        instrumentation.waitForIdleSync();
    }

    private static boolean visibleButton(View root, String text) {
        Button button = findButton(root, text);
        return button != null && button.isShown();
    }

    private static boolean visibleText(View view, String text) {
        if (view instanceof TextView && view.isShown()
                && ((TextView) view).getText().toString().equals(text)) return true;
        if (view instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) view;
            for (int i = 0; i < group.getChildCount(); i++) {
                if (visibleText(group.getChildAt(i), text)) return true;
            }
        }
        return false;
    }

    private static Button findButton(View view, String text) {
        if (view instanceof Button && ((Button) view).getText().toString().equals(text)) return (Button) view;
        if (view instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) view;
            for (int i = 0; i < group.getChildCount(); i++) {
                Button found = findButton(group.getChildAt(i), text);
                if (found != null) return found;
            }
        }
        return null;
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

    private static int visibleInputs(View view) {
        int count = view instanceof EditText && view.isShown() ? 1 : 0;
        if (view instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) view;
            for (int i = 0; i < group.getChildCount(); i++) count += visibleInputs(group.getChildAt(i));
        }
        return count;
    }

    private AppUiSmoke() {}
}
