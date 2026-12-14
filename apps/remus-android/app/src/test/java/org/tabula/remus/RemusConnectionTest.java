package org.tabula.remus;

import static org.junit.Assert.*;

import org.junit.Test;

import java.io.IOException;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.ServerSocket;
import java.net.Socket;
import java.util.concurrent.BlockingQueue;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;

public class RemusConnectionTest {
    private static final class Events implements RemusConnection.Listener {
        final CountDownLatch connected = new CountDownLatch(1);
        final CountDownLatch closed = new CountDownLatch(1);
        final BlockingQueue<String> messages = new LinkedBlockingQueue<>();
        final BlockingQueue<String> errors = new LinkedBlockingQueue<>();
        final BlockingQueue<CallSignal> calls = new LinkedBlockingQueue<>();
        @Override public void onConnected() { connected.countDown(); }
        @Override public void onMessage(String text) { messages.add(text); }
        @Override public void onCallSignal(CallSignal signal) { calls.add(signal); }
        @Override public void onError(String error) { errors.add(error); }
        @Override public void onClosed() { closed.countDown(); }
    }

    @Test
    public void restoringPrivateKeyPreservesPublicKeyAcrossConnections() {
        byte[] privateKey = new byte[32];
        privateKey[0] = 42;
        byte[] publicKey;
        try (RemusConnection first = new RemusConnection(new Events(), privateKey)) {
            publicKey = first.publicKey();
        }
        try (RemusConnection restored = new RemusConnection(new Events(), privateKey)) {
            assertArrayEquals(publicKey, restored.publicKey());
        }
        try {
            new RemusConnection(new Events(), new byte[31]);
            fail("Invalid identity key length accepted");
        } catch (IllegalStateException expected) {
            assertNotNull(expected.getMessage());
        }
    }

    @Test
    public void relayAuthenticationUsesTheSharedProtocol() {
        byte[] privateKey = new byte[32];
        byte[] nonce = new byte[32];
        byte[] target = new byte[32];
        for (int i = 0; i < 32; i++) {
            privateKey[i] = (byte) i;
            nonce[i] = (byte) (i + 64);
            target[i] = (byte) (i + 96);
        }
        byte[] ephemeral = java.util.HexFormat.of().parseHex(
            "358072d6365880d1aeea329adf9121383851ed21a28e3b75e965d0d2cd166254");
        byte[] expected = java.util.HexFormat.of().parseHex(
            "61066627c5bdc5343e692ee67d3cdb14423168a70b08a056727e722019c185b5");
        try (RemusConnection connection = new RemusConnection(new Events(), privateKey)) {
            assertArrayEquals(expected, connection.relayAuthProof(ephemeral, nonce, target));
            try {
                connection.relayAuthProof(ephemeral, new byte[31], target);
                fail("Invalid relay nonce accepted");
            } catch (IllegalStateException expectedError) {
                assertNotNull(expectedError.getMessage());
            }
        }
    }

    @Test
    public void offlineEnvelopesAuthenticatePeersAcrossNativeBridge() {
        long alice = NativeBridge.create();
        long bob = NativeBridge.create();
        long stranger = NativeBridge.create();
        try {
            byte[] plaintext = "Offline message".getBytes(java.nio.charset.StandardCharsets.UTF_8);
            byte[] aliceKey = NativeBridge.publicKey(alice);
            byte[] bobKey = NativeBridge.publicKey(bob);
            byte[] ciphertext = NativeBridge.sealOffline(alice, bobKey, plaintext);
            assertArrayEquals(plaintext, NativeBridge.openOffline(bob, aliceKey, ciphertext));
            assertThrows(IllegalStateException.class,
                () -> NativeBridge.openOffline(bob, NativeBridge.publicKey(stranger), ciphertext));
            ciphertext[ciphertext.length - 1] ^= 1;
            assertThrows(IllegalStateException.class,
                () -> NativeBridge.openOffline(bob, aliceKey, ciphertext));
            assertThrows(IllegalStateException.class,
                () -> NativeBridge.sealOffline(alice, bobKey, new byte[16_385]));
        } finally {
            NativeBridge.destroy(alice);
            NativeBridge.destroy(bob);
            NativeBridge.destroy(stranger);
        }
    }

    @Test
    public void restoredIdentitiesAuthenticateAndExchangeMessages() {
        byte[] alicePrivate = new byte[32];
        byte[] bobPrivate = new byte[32];
        alicePrivate[0] = 3;
        bobPrivate[0] = 9;
        long alice = NativeBridge.createFromPrivate(alicePrivate);
        long bob = NativeBridge.createFromPrivate(bobPrivate);
        byte[] aliceKey;
        byte[] bobKey;
        try {
            aliceKey = NativeBridge.publicKey(alice);
            bobKey = NativeBridge.publicKey(bob);
        } finally {
            NativeBridge.destroy(alice);
            NativeBridge.destroy(bob);
        }
        alice = NativeBridge.createFromPrivate(alicePrivate);
        bob = NativeBridge.createFromPrivate(bobPrivate);
        try {
            NativeBridge.start(alice, bobKey, true);
            NativeBridge.start(bob, aliceKey, false);
            NativeBridge.readHandshake(bob, NativeBridge.writeHandshake(alice));
            NativeBridge.readHandshake(alice, NativeBridge.writeHandshake(bob));
            NativeBridge.finish(alice);
            NativeBridge.finish(bob);
            byte[] plaintext = "Restored identity".getBytes(java.nio.charset.StandardCharsets.UTF_8);
            assertArrayEquals(plaintext, NativeBridge.decrypt(bob, NativeBridge.encrypt(alice, plaintext)));
        } finally {
            NativeBridge.destroy(alice);
            NativeBridge.destroy(bob);
        }
    }

    @Test
    public void verifiedPeersExchangeMessagesOverSockets() throws Exception {
        Events aliceEvents = new Events();
        Events bobEvents = new Events();
        try (RemusConnection alice = new RemusConnection(aliceEvents);
             RemusConnection bob = new RemusConnection(bobEvents);
             ServerSocket server = new ServerSocket(0, 1, InetAddress.getLoopbackAddress())) {
            bob.setServer(server);
            byte[] aliceKey = alice.publicKey();
            byte[] bobKey = bob.publicKey();
            Thread receive = new Thread(() -> {
                try {
                    bob.run(server.accept(), aliceKey, false);
                } catch (IOException error) {
                    bobEvents.onError(error.toString());
                }
            });
            Thread connect = new Thread(() -> {
                try {
                    Socket socket = new Socket();
                    socket.connect(new InetSocketAddress(InetAddress.getLoopbackAddress(), server.getLocalPort()));
                    alice.run(socket, bobKey, true);
                } catch (IOException error) {
                    aliceEvents.onError(error.toString());
                }
            });
            receive.start();
            connect.start();
            try {
                assertTrue("Alice did not connect", aliceEvents.connected.await(10, TimeUnit.SECONDS));
                assertTrue("Bob did not connect", bobEvents.connected.await(10, TimeUnit.SECONDS));
                alice.send("Hello Bob!");
                assertEquals("Hello Bob!", bobEvents.messages.poll(10, TimeUnit.SECONDS));
                bob.send("Hello Alice!");
                assertEquals("Hello Alice!", aliceEvents.messages.poll(10, TimeUnit.SECONDS));
                String callId = CallSignal.newId();
                alice.sendCallSignal(new CallSignal(callId, "offer", "test call description"));
                CallSignal offer = bobEvents.calls.poll(10, TimeUnit.SECONDS);
                assertNotNull(offer);
                assertEquals(callId, offer.id);
                assertEquals("offer", offer.type);
                assertTrue(bobEvents.messages.isEmpty());
                try {
                    alice.send("");
                    fail("Empty messages must be rejected");
                } catch (IOException expected) {
                    assertTrue(alice.isConnected());
                }
                assertTrue(aliceEvents.errors.isEmpty());
                assertTrue(bobEvents.errors.isEmpty());
            } finally {
                alice.close();
                bob.close();
                connect.join(10000);
                receive.join(10000);
                assertFalse(connect.isAlive());
                assertFalse(receive.isAlive());
            }
        }
    }

    @Test
    public void listenerTransferWaitsForInFlightSignalsAndPreservesConnection() throws Exception {
        Events aliceEvents = new Events();
        Events replacement = new Events();
        CountDownLatch callbackEntered = new CountDownLatch(1);
        CountDownLatch releaseCallback = new CountDownLatch(1);
        CountDownLatch bobConnected = new CountDownLatch(1);
        RemusConnection.Listener initial = new RemusConnection.Listener() {
            @Override public void onConnected() { bobConnected.countDown(); }
            @Override public void onMessage(String text) {}
            @Override public void onCallSignal(CallSignal signal) {
                callbackEntered.countDown();
                try {
                    if (!releaseCallback.await(10, TimeUnit.SECONDS)) {
                        throw new AssertionError("Signal callback timed out");
                    }
                } catch (InterruptedException error) {
                    Thread.currentThread().interrupt();
                    throw new AssertionError(error);
                }
            }
            @Override public void onError(String error) {}
            @Override public void onClosed() {}
        };
        try (RemusConnection alice = new RemusConnection(aliceEvents);
             RemusConnection bob = new RemusConnection(initial);
             ServerSocket server = new ServerSocket(0, 1, InetAddress.getLoopbackAddress())) {
            bob.setServer(server);
            byte[] aliceKey = alice.publicKey();
            byte[] bobKey = bob.publicKey();
            Thread receive = new Thread(() -> {
                try {
                    bob.run(server.accept(), aliceKey, false);
                } catch (IOException error) {
                    throw new AssertionError(error);
                }
            });
            Thread connect = new Thread(() -> {
                try {
                    Socket socket = new Socket();
                    socket.connect(new InetSocketAddress(InetAddress.getLoopbackAddress(), server.getLocalPort()));
                    alice.run(socket, bobKey, true);
                } catch (IOException error) {
                    throw new AssertionError(error);
                }
            });
            receive.start();
            connect.start();
            Thread transfer = null;
            try {
                assertTrue(aliceEvents.connected.await(10, TimeUnit.SECONDS));
                assertTrue(bobConnected.await(10, TimeUnit.SECONDS));
                String id = CallSignal.newId();
                alice.sendCallSignal(new CallSignal(id, "offer", "offer"));
                assertTrue(callbackEntered.await(10, TimeUnit.SECONDS));
                CountDownLatch attempted = new CountDownLatch(1);
                CountDownLatch transferred = new CountDownLatch(1);
                AtomicBoolean success = new AtomicBoolean();
                transfer = new Thread(() -> {
                    attempted.countDown();
                    success.set(bob.transferListener(initial, replacement));
                    transferred.countDown();
                });
                transfer.start();
                assertTrue(attempted.await(10, TimeUnit.SECONDS));
                assertFalse("Listener changed during a callback", transferred.await(100, TimeUnit.MILLISECONDS));
                releaseCallback.countDown();
                assertTrue(transferred.await(10, TimeUnit.SECONDS));
                assertTrue(success.get());
                assertFalse(bob.transferListener(initial, new Events()));
                assertThrows(NullPointerException.class, () -> bob.transferListener(replacement, null));
                alice.sendCallSignal(new CallSignal(id, "hangup", ""));
                assertEquals("hangup", replacement.calls.poll(10, TimeUnit.SECONDS).type);
                alice.send("message after transfer");
                assertEquals("message after transfer", replacement.messages.poll(10, TimeUnit.SECONDS));
            } finally {
                releaseCallback.countDown();
                alice.close();
                bob.close();
                connect.join(10000);
                receive.join(10000);
                if (transfer != null) transfer.join(10000);
                assertFalse(connect.isAlive());
                assertFalse(receive.isAlive());
                if (transfer != null) assertFalse(transfer.isAlive());
            }
            assertThrows(IllegalStateException.class, () -> bob.transferListener(replacement, initial));
        }
    }

    @Test
    public void rejectsAnUntrustedPeerWithoutConnecting() throws Exception {
        Events aliceEvents = new Events();
        Events bobEvents = new Events();
        try (RemusConnection alice = new RemusConnection(aliceEvents);
             RemusConnection bob = new RemusConnection(bobEvents);
             RemusConnection stranger = new RemusConnection(new Events());
             ServerSocket server = new ServerSocket(0, 1, InetAddress.getLoopbackAddress())) {
            bob.setServer(server);
            byte[] wrongKey = stranger.publicKey();
            byte[] bobKey = bob.publicKey();
            Thread receive = new Thread(() -> {
                try {
                    bob.run(server.accept(), wrongKey, false);
                } catch (IOException error) {
                    bobEvents.onError(error.toString());
                }
            });
            Thread connect = new Thread(() -> {
                try {
                    Socket socket = new Socket();
                    socket.connect(new InetSocketAddress(InetAddress.getLoopbackAddress(), server.getLocalPort()));
                    alice.run(socket, bobKey, true);
                } catch (IOException error) {
                    aliceEvents.onError(error.toString());
                }
            });
            receive.start();
            connect.start();
            try {
                assertTrue(bobEvents.closed.await(10, TimeUnit.SECONDS));
                assertTrue(aliceEvents.closed.await(10, TimeUnit.SECONDS));
                assertEquals(1, bobEvents.connected.getCount());
                assertEquals(1, aliceEvents.connected.getCount());
                assertNotNull(bobEvents.errors.poll(1, TimeUnit.SECONDS));
            } finally {
                alice.close();
                bob.close();
                connect.join(10000);
                receive.join(10000);
                assertFalse(connect.isAlive());
                assertFalse(receive.isAlive());
            }
        }
    }
}
