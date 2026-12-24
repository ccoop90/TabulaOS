package org.tabula.remus;

import static org.junit.Assert.*;

import org.junit.Test;

import java.io.IOException;
import java.util.Arrays;

public class OfflinePayloadTest {
    @Test
    public void preservesMessagesAndCallInvitationsWithAuthenticatedIds() throws Exception {
        byte[] id = new byte[16];
        id[0] = 4;
        OfflinePayload message = OfflinePayload.decode(
            OfflinePayload.message(id, 123, "Hello \u00e9").encode(), id);
        assertEquals(OfflinePayload.MESSAGE, message.type);
        assertEquals("Hello \u00e9", message.text);
        assertEquals(123, message.created);
        OfflinePayload call = OfflinePayload.decode(OfflinePayload.call(id, 456).encode(), id);
        assertEquals(OfflinePayload.CALL, call.type);
        assertEquals("", call.text);
        byte[] receiptId = id.clone();
        receiptId[0] = 9;
        OfflinePayload receipt = OfflinePayload.decode(OfflinePayload.receipt(receiptId, 789, id).encode(), receiptId);
        assertEquals(OfflinePayload.RECEIPT, receipt.type);
        assertArrayEquals(id, receipt.reference);
        OfflinePayload cancel = OfflinePayload.decode(
            OfflinePayload.cancelCall(receiptId, 790, id).encode(), receiptId);
        assertEquals(OfflinePayload.CALL_CANCEL, cancel.type);
        assertArrayEquals(id, cancel.reference);
        assertThrows(IOException.class, () -> OfflinePayload.cancelCall(id, 790, id));
        byte[] otherId = id.clone();
        otherId[0] ^= 1;
        assertThrows(IOException.class, () -> OfflinePayload.decode(call.encode(), otherId));
    }

    @Test
    public void preservesAndValidatesSocialPostPayloads() throws Exception {
        byte[] id = new byte[16];
        id[0] = 7;
        OfflinePayload post = OfflinePayload.decode(OfflinePayload.social(id, 456, "Hello \u00e9").encode(), id);
        assertEquals(OfflinePayload.SOCIAL, post.type);
        assertEquals(456, post.created);
        assertEquals("Hello \u00e9", post.text);
        byte[] wrongId = id.clone();
        wrongId[0]++;
        assertThrows(IOException.class, () -> OfflinePayload.decode(post.encode(), wrongId));
        assertThrows(IOException.class, () -> OfflinePayload.social(id, 1, ""));
        assertThrows(IOException.class, () -> OfflinePayload.social(id, -1, "post"));
        assertThrows(IOException.class, () -> OfflinePayload.social(id, 1, "\u00e9".repeat(2048) + "x"));
        assertThrows(IOException.class, () -> OfflinePayload.social(id, 1, "\ud800"));
    }

    @Test
    public void rejectsMalformedAndOversizedPayloads() throws Exception {
        byte[] id = new byte[16];
        byte[] good = OfflinePayload.message(id, 1, "test").encode();
        assertThrows(IOException.class, () -> OfflinePayload.decode(Arrays.copyOf(good, good.length - 1), id));
        byte[] badType = good.clone();
        badType[4] = 3;
        assertThrows(IOException.class, () -> OfflinePayload.decode(badType, id));
        byte[] badUtf8 = good.clone();
        badUtf8[badUtf8.length - 1] = (byte) 0xff;
        assertThrows(IOException.class, () -> OfflinePayload.decode(badUtf8, id));
        assertThrows(IOException.class, () -> OfflinePayload.message(id, 1, "\u00e9".repeat(2048) + "x"));
        assertThrows(IOException.class, () -> OfflinePayload.message(id, 1, "\ud800"));
    }
}
