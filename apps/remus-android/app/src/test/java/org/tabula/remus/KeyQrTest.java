package org.tabula.remus;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNotEquals;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;
import static org.junit.Assert.fail;

import com.google.zxing.BinaryBitmap;
import com.google.zxing.MultiFormatReader;
import com.google.zxing.RGBLuminanceSource;
import com.google.zxing.common.BitMatrix;
import com.google.zxing.common.HybridBinarizer;

import org.junit.Test;

public class KeyQrTest {
    private static KeyQr.SharedKey roundTrip(String key, String address) throws Exception {
        BitMatrix image = KeyQr.encode(key, address, 512);
        int width = image.getWidth();
        int height = image.getHeight();
        int[] pixels = new int[width * height];
        for (int y = 0; y < height; y++) {
            for (int x = 0; x < width; x++) {
                pixels[y * width + x] = image.get(x, y) ? 0xff000000 : 0xffffffff;
            }
        }
        BinaryBitmap bitmap = new BinaryBitmap(new HybridBinarizer(
            new RGBLuminanceSource(width, height, pixels)));
        return KeyQr.decode(new MultiFormatReader().decode(bitmap).getText());
    }

    @Test
    public void publicKeysRoundTripThroughQrAndNewKeysReplaceOldOnes() throws Exception {
        String first = "0123456789abcdef".repeat(4);
        String second = "abcdef0123456789".repeat(4);
        KeyQr.SharedKey withAddress = roundTrip(first, "192.168.1.23");
        assertEquals(first, withAddress.key);
        assertEquals("192.168.1.23", withAddress.address);
        KeyQr.SharedKey keyOnly = roundTrip(second, null);
        assertEquals(second, keyOnly.key);
        assertNull(keyOnly.address);
        assertNotEquals(withAddress.key, keyOnly.key);
    }

    @Test
    public void invitationContainsOnlyThePublicContactIdentity() throws Exception {
        String key = "0123456789abcdef".repeat(4);
        BitMatrix image = KeyQr.encodeInvitation(key, 512);
        int[] pixels = new int[image.getWidth() * image.getHeight()];
        for (int y = 0; y < image.getHeight(); y++) {
            for (int x = 0; x < image.getWidth(); x++) {
                pixels[y * image.getWidth() + x] = image.get(x, y) ? 0xff000000 : 0xffffffff;
            }
        }
        BinaryBitmap bitmap = new BinaryBitmap(new HybridBinarizer(
            new RGBLuminanceSource(image.getWidth(), image.getHeight(), pixels)));
        String payload = new MultiFormatReader().decode(bitmap).getText();
        assertEquals("tabula-remus:contact:v1:" + key, payload);
        KeyQr.SharedKey shared = KeyQr.decode(payload);
        assertTrue(shared.invitation);
        assertNull(shared.address);
    }

    @Test
    public void rejectsUnrelatedMalformedAndUnsupportedQrPayloads() {
        String[] invalid = {
            null, "", "0123456789abcdef".repeat(4),
            "tabula-remus:key:v3:" + "0".repeat(64),
            "tabula-remus:key:v2:" + "0".repeat(64) + ":192.168.1.256",
            "tabula-remus:key:v2:" + "0".repeat(64) + ":127.0.0.1:42",
            "tabula-remus:key:v1:" + "0".repeat(63),
            "tabula-remus:key:v1:" + "z".repeat(64),
            "tabula-remus:key:v1:" + "0".repeat(64) + "\n"
        };
        for (String payload : invalid) {
            try {
                KeyQr.decode(payload);
                fail("Invalid QR payload accepted: " + payload);
            } catch (IllegalArgumentException expected) {
                // Rejected payload must not replace the peer key.
            }
        }
    }
}
