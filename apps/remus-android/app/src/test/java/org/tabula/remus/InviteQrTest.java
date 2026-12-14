package org.tabula.remus;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;
import static org.junit.Assert.fail;

import com.google.zxing.BarcodeFormat;
import com.google.zxing.BinaryBitmap;
import com.google.zxing.MultiFormatReader;
import com.google.zxing.RGBLuminanceSource;
import com.google.zxing.common.BitMatrix;
import com.google.zxing.common.HybridBinarizer;
import com.google.zxing.qrcode.QRCodeWriter;

import org.junit.Test;

public class InviteQrTest {
    @Test
    public void invitationContainsVerifiedKeyAndServerSettings() throws Exception {
        SetupQr setup = new SetupQr("relay.example.com", 41415, "ab".repeat(32),
            "203.0.113.1", 3478, "remus", "secret-password");
        InviteQr invite = new InviteQr("12".repeat(32), setup);
        assertTrue(InviteQr.isInvite(invite.encode()));
        InviteQr decoded = InviteQr.decode(invite.encode());
        assertEquals(invite.key, decoded.key);
        assertEquals(setup.encode(), decoded.setup.encode());
        assertFalse(InviteQr.isInvite("tabula-remus:key:v1:" + invite.key));
        BitMatrix matrix = new QRCodeWriter().encode(invite.encode(), BarcodeFormat.QR_CODE, 768, 768);
        int[] pixels = new int[matrix.getWidth() * matrix.getHeight()];
        for (int y = 0; y < matrix.getHeight(); y++) {
            for (int x = 0; x < matrix.getWidth(); x++) {
                pixels[y * matrix.getWidth() + x] = matrix.get(x, y) ? 0xff000000 : 0xffffffff;
            }
        }
        BinaryBitmap image = new BinaryBitmap(new HybridBinarizer(
            new RGBLuminanceSource(matrix.getWidth(), matrix.getHeight(), pixels)));
        assertEquals(invite.encode(), InviteQr.decode(new MultiFormatReader().decode(image).getText()).encode());
    }

    @Test
    public void malformedInvitationIsRejected() {
        String[] invalid = {null, "", "tabula-remus:invite:v1:bad:tabula-remus:setup:v1:",
            "tabula-remus:invite:v1:" + "00".repeat(32)};
        for (String value : invalid) {
            try {
                InviteQr.decode(value);
                fail("Invalid invitation accepted");
            } catch (IllegalArgumentException expected) {
                // Invalid invitation must not alter contacts or settings.
            }
        }
    }
}
