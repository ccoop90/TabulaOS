package org.tabula.remus;

import com.google.zxing.BarcodeFormat;
import com.google.zxing.WriterException;
import com.google.zxing.common.BitMatrix;
import com.google.zxing.qrcode.QRCodeWriter;

final class KeyQr {
    private static final String KEY_ONLY_PREFIX = "tabula-remus:key:v1:";
    private static final String ADDRESS_PREFIX = "tabula-remus:key:v2:";
    private static final String INVITATION_PREFIX = "tabula-remus:contact:v1:";

    static BitMatrix encodeInvitation(String key, int size) throws WriterException {
        return new QRCodeWriter().encode(INVITATION_PREFIX + validateKey(key), BarcodeFormat.QR_CODE, size, size);
    }

    static BitMatrix encode(String key, String address, int size) throws WriterException {
        String payload = address == null
            ? KEY_ONLY_PREFIX + validateKey(key)
            : ADDRESS_PREFIX + validateKey(key) + ":" + validateAddress(address);
        return new QRCodeWriter().encode(payload, BarcodeFormat.QR_CODE, size, size);
    }

    static SharedKey decode(String payload) {
        if (payload != null && payload.startsWith(INVITATION_PREFIX)) {
            return new SharedKey(validateKey(payload.substring(INVITATION_PREFIX.length())), null, true);
        }
        if (payload != null && payload.startsWith(KEY_ONLY_PREFIX)) {
            return new SharedKey(validateKey(payload.substring(KEY_ONLY_PREFIX.length())), null);
        }
        if (payload != null && payload.startsWith(ADDRESS_PREFIX)) {
            String[] parts = payload.substring(ADDRESS_PREFIX.length()).split(":", -1);
            if (parts.length == 2) {
                return new SharedKey(validateKey(parts[0]), validateAddress(parts[1]));
            }
        }
        throw new IllegalArgumentException("Not a Remus public key.");
    }

    private static String validateKey(String key) {
        if (key == null || !key.matches("[0-9a-f]{64}")) {
            throw new IllegalArgumentException("Invalid Remus public key.");
        }
        return key;
    }

    private static String validateAddress(String address) {
        if (address == null) throw new IllegalArgumentException("Invalid Wi-Fi address.");
        String[] parts = address.split("\\.", -1);
        if (parts.length != 4) throw new IllegalArgumentException("Invalid Wi-Fi address.");
        for (String part : parts) {
            if (!part.matches("[0-9]{1,3}") || Integer.parseInt(part) > 255) {
                throw new IllegalArgumentException("Invalid Wi-Fi address.");
            }
        }
        return address;
    }

    static final class SharedKey {
        final String key;
        final String address;
        final boolean invitation;

        SharedKey(String key, String address) {
            this(key, address, false);
        }

        SharedKey(String key, String address, boolean invitation) {
            this.key = key;
            this.address = address;
            this.invitation = invitation;
        }
    }

    private KeyQr() {}
}
