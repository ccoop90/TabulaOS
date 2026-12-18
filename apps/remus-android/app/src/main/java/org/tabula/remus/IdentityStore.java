package org.tabula.remus;

import android.content.Context;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.util.AtomicFile;

import java.io.File;
import java.io.FileNotFoundException;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.security.GeneralSecurityException;
import java.security.Key;
import java.security.KeyStore;
import java.security.MessageDigest;
import java.security.SecureRandom;
import java.util.Arrays;

import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;

final class IdentityStore {
    private static final String ALIAS = "org.tabula.remus.identity.v1";
    private static final byte VERSION = 1;
    private static final int NONCE_SIZE = 12;
    private static final int KEY_SIZE = 32;
    private static final int ENVELOPE_SIZE = 1 + NONCE_SIZE + KEY_SIZE + 16;
    private final AtomicFile file;

    IdentityStore(Context context) {
        file = new AtomicFile(new File(context.getFilesDir(), "identity.v1"));
    }

    byte[] loadOrCreate() throws IOException, GeneralSecurityException {
        return load(true);
    }

    byte[] loadExisting() throws IOException, GeneralSecurityException {
        return load(false);
    }

    private byte[] load(boolean create) throws IOException, GeneralSecurityException {
        KeyStore keystore = KeyStore.getInstance("AndroidKeyStore");
        keystore.load(null);
        boolean hasWrappingKey = keystore.containsAlias(ALIAS);
        byte[] envelope = readEnvelope();
        if (hasWrappingKey != (envelope != null)) {
            throw new GeneralSecurityException("Identity file and keystore key do not match.");
        }
        if (hasWrappingKey) {
            Key storedKey = keystore.getKey(ALIAS, null);
            if (!(storedKey instanceof SecretKey)) {
                throw new GeneralSecurityException("Identity keystore key is unavailable.");
            }
            if (envelope.length != ENVELOPE_SIZE || envelope[0] != VERSION) {
                throw new GeneralSecurityException("Identity file is invalid.");
            }
            Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
            cipher.init(Cipher.DECRYPT_MODE, storedKey, new GCMParameterSpec(128, envelope, 1, NONCE_SIZE));
            cipher.updateAAD(new byte[]{VERSION});
            byte[] privateKey = cipher.doFinal(envelope, 1 + NONCE_SIZE, envelope.length - 1 - NONCE_SIZE);
            if (privateKey.length != KEY_SIZE) {
                Arrays.fill(privateKey, (byte) 0);
                throw new GeneralSecurityException("Identity key has invalid length.");
            }
            return privateKey;
        }

        if (!create) throw new IOException("Device identity is unavailable.");
        KeyGenerator generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore");
        generator.init(new KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .build());
        SecretKey key = generator.generateKey();
        byte[] privateKey = new byte[KEY_SIZE];
        boolean success = false;
        try {
            new SecureRandom().nextBytes(privateKey);
            Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
            cipher.init(Cipher.ENCRYPT_MODE, key);
            cipher.updateAAD(new byte[]{VERSION});
            byte[] nonce = cipher.getIV();
            if (nonce.length != NONCE_SIZE) throw new GeneralSecurityException("Unexpected identity nonce length.");
            byte[] encrypted = cipher.doFinal(privateKey);
            byte[] output = new byte[1 + nonce.length + encrypted.length];
            output[0] = VERSION;
            System.arraycopy(nonce, 0, output, 1, nonce.length);
            System.arraycopy(encrypted, 0, output, 1 + nonce.length, encrypted.length);
            writeEnvelope(output);
            byte[] written = readEnvelope();
            if (written == null || !MessageDigest.isEqual(output, written)) {
                throw new IOException("Identity file could not be verified.");
            }
            success = true;
            return privateKey;
        } finally {
            if (!success) Arrays.fill(privateKey, (byte) 0);
        }
    }

    private byte[] readEnvelope() throws IOException {
        try (InputStream input = file.openRead()) {
            byte[] bytes = new byte[ENVELOPE_SIZE + 1];
            int offset = 0;
            int count;
            while (offset < bytes.length && (count = input.read(bytes, offset, bytes.length - offset)) != -1) {
                offset += count;
            }
            return Arrays.copyOf(bytes, offset);
        } catch (FileNotFoundException error) {
            if (file.getBaseFile().exists()) throw error;
            return null;
        }
    }

    private void writeEnvelope(byte[] envelope) throws IOException {
        FileOutputStream output = file.startWrite();
        try {
            output.write(envelope);
            file.finishWrite(output);
        } catch (IOException error) {
            file.failWrite(output);
            throw error;
        }
    }
}
