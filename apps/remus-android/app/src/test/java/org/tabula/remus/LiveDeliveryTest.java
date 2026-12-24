package org.tabula.remus;

import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import org.junit.Test;

import java.util.UUID;

public class LiveDeliveryTest {
    @Test
    public void socialChallengesRemainValidLegacyNoticesButDifferFromLegacyUuids() {
        for (int i = 0; i < 100; i++) {
            String challenge = LiveDelivery.newSocialChallenge();
            assertTrue(challenge.matches("[0-9a-f]{32}"));
            assertTrue(LiveDelivery.isSocialChallenge(challenge));
            assertFalse(LiveDelivery.isSocialChallenge(UUID.randomUUID().toString().replace("-", "")));
        }
        assertFalse(LiveDelivery.isSocialChallenge(null));
        assertFalse(LiveDelivery.isSocialChallenge("not-a-challenge"));
    }

    @Test
    public void nativeSocialCapabilityHasDistinctChallengeMarker() {
        String nativeChallenge = "0123456789ab9" + "0".repeat(19);
        assertTrue(LiveDelivery.isNativeSocialChallenge(nativeChallenge));
        assertFalse(LiveDelivery.isNativeSocialChallenge("0123456789ab8" + "0".repeat(19)));
        assertFalse(LiveDelivery.isSocialChallenge(nativeChallenge));
    }
}
