package org.tabula.remus;

import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;
import java.util.Arrays;

import javax.net.ssl.SSLSocketFactory;

final class OrbotRelaySmoke {
    static String runPair(String host, String turnAddress, boolean first) {
        CountDownLatch connected = new CountDownLatch(1);
        CountDownLatch received = new CountDownLatch(1);
        AtomicReference<String> failure = new AtomicReference<>();
        String ownMessage = first ? "Orbot phone test A" : "Orbot phone test B";
        String peerMessage = first ? "Orbot phone test B" : "Orbot phone test A";
        RemusConnection.Listener listener = new RemusConnection.Listener() {
            @Override public void onConnected() { connected.countDown(); }
            @Override public void onMessage(String text) {
                if (!peerMessage.equals(text)) failure.compareAndSet(null, "Unexpected message");
                received.countDown();
            }
            @Override public void onError(String error) { failure.compareAndSet(null, error); }
            @Override public void onClosed() {}
        };
        try (RemusConnection connection = new RemusConnection(listener, fixture(first));
                RemusConnection peer = new RemusConnection(listener, fixture(!first))) {
            byte[] peerKey = peer.publicKey();
            if (Arrays.equals(connection.publicKey(), peerKey)) {
                return "FAIL: two-phone test identities are identical";
            }
            Thread worker = new Thread(() -> runPeer(connection, peerKey, host, turnAddress, failure),
                "orbot-pair-test");
            worker.start();
            if (!connected.await(90, TimeUnit.SECONDS)) {
                return "FAIL: two-phone Orbot connection timed out: " + failure.get();
            }
            connection.send(ownMessage);
            if (!received.await(30, TimeUnit.SECONDS)) {
                return "FAIL: two-phone Orbot message timed out: " + failure.get();
            }
            return failure.get() == null ? "PASS: two-phone authenticated messaging through Orbot"
                : "FAIL: two-phone Orbot message exchange: " + failure.get();
        } catch (Exception error) {
            return "FAIL: two-phone Orbot test: " + error;
        }
    }

    static void validatePairFixtures() {
        long first = NativeBridge.createFromPrivate(fixture(true));
        long second = NativeBridge.createFromPrivate(fixture(false));
        try {
            if (Arrays.equals(NativeBridge.publicKey(first), NativeBridge.publicKey(second))) {
                throw new IllegalStateException("Two-phone test identities are identical");
            }
        } finally {
            NativeBridge.destroy(first);
            NativeBridge.destroy(second);
        }
    }

    private static byte[] fixture(boolean first) {
        byte[] key = new byte[32];
        key[0] = (byte) (first ? 0x20 : 0x40);
        return key;
    }

    static String run(String host, String turnAddress) {
        String tls = OrbotProxySmoke.runLive(host);
        if (!tls.startsWith("PASS:")) return tls;
        CountDownLatch connected = new CountDownLatch(2);
        CountDownLatch messages = new CountDownLatch(2);
        AtomicReference<String> failure = new AtomicReference<>();
        RemusConnection.Listener listener = new RemusConnection.Listener() {
            @Override public void onConnected() { connected.countDown(); }
            @Override public void onMessage(String text) {
                if (!"isolated Orbot transport test".equals(text)) failure.compareAndSet(null, "Unexpected message");
                messages.countDown();
            }
            @Override public void onError(String error) { failure.compareAndSet(null, error); }
            @Override public void onClosed() {}
        };
        try (RemusConnection first = new RemusConnection(listener);
                RemusConnection second = new RemusConnection(listener)) {
            byte[] firstKey = first.publicKey();
            byte[] secondKey = second.publicKey();
            Thread a = new Thread(() -> runPeer(first, secondKey, host, turnAddress, failure), "orbot-test-first");
            Thread b = new Thread(() -> runPeer(second, firstKey, host, turnAddress, failure), "orbot-test-second");
            a.start();
            b.start();
            if (!connected.await(90, TimeUnit.SECONDS)) {
                return "FAIL: Orbot relay connection timed out: " + failure.get();
            }
            first.send("isolated Orbot transport test");
            second.send("isolated Orbot transport test");
            if (!messages.await(30, TimeUnit.SECONDS)) {
                return "FAIL: Orbot relay message exchange timed out: " + failure.get();
            }
            return failure.get() == null ? "PASS: authenticated relay messaging through Orbot"
                : "FAIL: Orbot relay message exchange: " + failure.get();
        } catch (Exception error) {
            return "FAIL: Orbot relay test: " + error;
        }
    }

    private static void runPeer(RemusConnection connection, byte[] peer, String host, String turnAddress,
            AtomicReference<String> failure) {
        try {
            AutoRelayTransport.Connected connected = AutoRelayTransport.connectViaOrbot(connection,
                host, 41415, peer, turnAddress, 3479, (SSLSocketFactory) SSLSocketFactory.getDefault());
            boolean initiator = RelayTransport.initiatorFor(
                ConversationStore.hex(connection.publicKey()), ConversationStore.hex(peer));
            connection.run(connected.socket, peer, initiator);
        } catch (Exception error) {
            failure.compareAndSet(null, error.toString());
        }
    }

    private OrbotRelaySmoke() {}
}
