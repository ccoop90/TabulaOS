package org.tabula.remus;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.fail;

import com.google.zxing.BinaryBitmap;
import com.google.zxing.MultiFormatReader;
import com.google.zxing.RGBLuminanceSource;
import com.google.zxing.BarcodeFormat;
import com.google.zxing.common.BitMatrix;
import com.google.zxing.common.HybridBinarizer;
import com.google.zxing.qrcode.QRCodeWriter;

import org.junit.Test;

public class SetupQrTest {
    @Test
    public void roundTripsAndRejectsMalformedConfiguration() throws Exception {
        SetupQr setup = new SetupQr("relay.example.com", 41415, "ab".repeat(32),
            "203.0.113.1", 3478, "remus", "pa:ss+word");
        assertEquals(setup.encode(), SetupQr.decode(setup.encode()).encode());
        BitMatrix image = new QRCodeWriter().encode(setup.encode(), BarcodeFormat.QR_CODE, 512, 512);
        int[] pixels = new int[image.getWidth() * image.getHeight()];
        for (int y = 0; y < image.getHeight(); y++) {
            for (int x = 0; x < image.getWidth(); x++) {
                pixels[y * image.getWidth() + x] = image.get(x, y) ? 0xff000000 : 0xffffffff;
            }
        }
        BinaryBitmap bitmap = new BinaryBitmap(new HybridBinarizer(
            new RGBLuminanceSource(image.getWidth(), image.getHeight(), pixels)));
        assertEquals(setup.encode(), SetupQr.decode(new MultiFormatReader().decode(bitmap).getText()).encode());
        String[] invalid = {
            null, "", setup.encode() + ":extra",
            setup.encode().replace("203.0.113.1", "203.0.113.999"),
            setup.encode().replace(":3478:", ":0:"),
            setup.encode().replace("ab".repeat(32), "short"),
            setup.encode().replace("pa%3Ass%2Bword", "")
        };
        for (String value : invalid) {
            try {
                SetupQr.decode(value);
                fail("Invalid setup accepted");
            } catch (IllegalArgumentException expected) {
                // Invalid provisioning data must not replace saved settings.
            }
        }
    }
}
