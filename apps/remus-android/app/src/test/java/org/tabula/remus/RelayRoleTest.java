package org.tabula.remus;

import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;
import static org.junit.Assert.fail;
import static org.junit.Assert.assertArrayEquals;

import java.util.Arrays;
import org.junit.Test;

public class RelayRoleTest {
    @Test
    public void peersChooseComplementaryRoles() {
        String first = "ab".repeat(32);
        String second = "cd".repeat(32);
        assertTrue(RelayTransport.initiatorFor(first, second));
        assertFalse(RelayTransport.initiatorFor(second, first));
        try {
            RelayTransport.initiatorFor(first, first.toUpperCase());
            fail("A device cannot connect to itself");
        } catch (IllegalArgumentException expected) {
            // Same identity has no complementary role.
        }
    }

    @Test
    public void contactRoutesAreSymmetricAndSeparatePairs() throws Exception {
        byte[] room = new byte[32];
        byte[] first = new byte[32];
        byte[] second = new byte[32];
        byte[] third = new byte[32];
        Arrays.fill(first, (byte) 1);
        Arrays.fill(second, (byte) 2);
        Arrays.fill(third, (byte) 3);
        byte[] route = RelayTransport.routeFor(room, first, second);
        assertArrayEquals(route, RelayTransport.routeFor(room, second, first));
        assertFalse(Arrays.equals(route, RelayTransport.routeFor(room, first, third)));
        room[0] = 1;
        assertFalse(Arrays.equals(route, RelayTransport.routeFor(room, first, second)));
        try {
            RelayTransport.routeFor(room, first, first);
            fail("A device cannot route to itself");
        } catch (java.io.IOException expected) {
            // Same identity cannot form a contact pair.
        }
    }
}
