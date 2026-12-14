package org.tabula.remus;

import android.content.Context;

import java.io.File;
import java.nio.file.Files;
import java.security.GeneralSecurityException;
import java.util.Arrays;

final class IdentityWipeSmoke {
    static String run(Context context) {
        try {
            File identity = new File(context.getFilesDir(), "identity.v1");
            byte[] original = Files.readAllBytes(identity.toPath());
            try {
                byte[] privateKey = new IdentityStore(context).loadOrCreate();
                Arrays.fill(privateKey, (byte) 0);
                return "Old identity unexpectedly decrypted after app data was cleared";
            } catch (GeneralSecurityException expected) {
                if (!Arrays.equals(original, Files.readAllBytes(identity.toPath()))) {
                    return "Old identity was unexpectedly replaced";
                }
                return "PASS: an old identity cannot be recovered with the new device key";
            }
        } catch (Exception error) {
            return "Identity wipe test failed: " + error;
        }
    }

    private IdentityWipeSmoke() {}
}
