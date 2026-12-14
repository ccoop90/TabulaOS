package org.tabula.remus;

import android.content.Context;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.util.AtomicFile;

import org.json.JSONException;
import org.json.JSONObject;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileNotFoundException;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.security.KeyStore;
import java.util.Arrays;

import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;

final class AppStore {
    private static final String ALIAS = "org.tabula.remus.settings.v1";
    private static final byte VERSION = 1;
    private final AtomicFile file;

    AppStore(Context context) {
        file = new AtomicFile(new File(context.getFilesDir(), "settings.v1"));
    }

    JSONObject load() throws IOException, GeneralSecurityException, JSONException {
        byte[] envelope;
        try (InputStream input = file.openRead()) {
            ByteArrayOutputStream bytes = new ByteArrayOutputStream();
            byte[] buffer = new byte[4096];
            int count;
            while ((count = input.read(buffer)) != -1) {
                bytes.write(buffer, 0, count);
                if (bytes.size() > 65536) throw new IOException("Settings file is too large");
            }
            envelope = bytes.toByteArray();
        } catch (FileNotFoundException error) {
            if (file.getBaseFile().exists()) throw error;
            return new JSONObject();
        }
        if (envelope.length < 29 || envelope.length > 65536 || envelope[0] != VERSION) {
            throw new GeneralSecurityException("Invalid settings file");
        }
        KeyStore keystore = KeyStore.getInstance("AndroidKeyStore");
        keystore.load(null);
        SecretKey key = (SecretKey) keystore.getKey(ALIAS, null);
        if (key == null) throw new GeneralSecurityException("Settings key is unavailable");
        Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
        cipher.init(Cipher.DECRYPT_MODE, key, new GCMParameterSpec(128, envelope, 1, 12));
        cipher.updateAAD(new byte[]{VERSION});
        byte[] plaintext = cipher.doFinal(envelope, 13, envelope.length - 13);
        try {
            return new JSONObject(new String(plaintext, StandardCharsets.UTF_8));
        } finally {
            Arrays.fill(plaintext, (byte) 0);
        }
    }

    void save(JSONObject data) throws IOException, GeneralSecurityException {
        KeyStore keystore = KeyStore.getInstance("AndroidKeyStore");
        keystore.load(null);
        SecretKey key = (SecretKey) keystore.getKey(ALIAS, null);
        if (key == null) {
            if (file.getBaseFile().exists()) throw new GeneralSecurityException("Settings key is unavailable");
            KeyGenerator generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore");
            generator.init(new KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256).build());
            key = generator.generateKey();
        }
        byte[] plaintext = data.toString().getBytes(StandardCharsets.UTF_8);
        if (plaintext.length > 65000) throw new IOException("Settings are too large");
        try {
            Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
            cipher.init(Cipher.ENCRYPT_MODE, key);
            cipher.updateAAD(new byte[]{VERSION});
            byte[] nonce = cipher.getIV();
            if (nonce.length != 12) throw new GeneralSecurityException("Unexpected settings nonce");
            byte[] ciphertext = cipher.doFinal(plaintext);
            FileOutputStream output = file.startWrite();
            try {
                output.write(VERSION);
                output.write(nonce);
                output.write(ciphertext);
                file.finishWrite(output);
            } catch (IOException error) {
                file.failWrite(output);
                throw error;
            }
        } finally {
            Arrays.fill(plaintext, (byte) 0);
        }
    }
}
