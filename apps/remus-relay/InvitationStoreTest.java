import java.io.IOException;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Arrays;
import java.util.Comparator;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicLong;

public final class InvitationStoreTest {
    public static void main(String[] args) throws Exception {
        Path directory = Files.createTempDirectory("remus-invitation-test");
        AtomicLong clock = new AtomicLong(1000000);
        byte[] identity = new byte[32];
        identity[0] = 9;
        try {
            byte[] durable;
            try (InvitationStore store = new InvitationStore(directory, clock::get)) {
                durable = store.publish(identity);
                if (durable.length != 32) throw new AssertionError("Invalid token length");
                try (java.util.stream.Stream<Path> files = Files.list(directory)) {
                    for (Path path : files.filter(p -> p.getFileName().toString().endsWith(".invite")).toList()) {
                        if (path.getFileName().toString().contains(java.util.HexFormat.of().formatHex(durable))
                                || contains(Files.readAllBytes(path), durable)) {
                            throw new AssertionError("Bearer token was stored in plaintext");
                        }
                    }
                }
                try {
                    new InvitationStore(directory, clock::get).close();
                    throw new AssertionError("Concurrent store access accepted");
                } catch (IOException expected) {
                    if (!expected.getMessage().contains("already in use")) throw expected;
                }
            }
            try (InvitationStore store = new InvitationStore(directory, clock::get)) {
                if (!store.available(durable) || !store.available(durable)) {
                    throw new AssertionError("Checking availability consumed an invitation");
                }
                if (!Arrays.equals(identity, store.redeem(durable))) {
                    throw new AssertionError("Invitation did not survive restart");
                }
                if (store.available(durable)) throw new AssertionError("Redeemed invitation is available");
                unavailable(store, durable);
                byte[] expiring = store.publish(identity);
                clock.addAndGet(InvitationStore.LIFETIME_MS - 1);
                if (!store.available(expiring)) throw new AssertionError("Invitation expired too early");
                byte[] stillValid = store.publish(identity);
                clock.incrementAndGet();
                if (store.available(expiring)) throw new AssertionError("Expired invitation is available");
                unavailable(store, expiring);
                if (!Arrays.equals(identity, store.redeem(stillValid))) {
                    throw new AssertionError("Invitation expired too early");
                }
                byte[] contested = store.publish(identity);
                CountDownLatch start = new CountDownLatch(1);
                ExecutorService workers = Executors.newFixedThreadPool(2);
                try {
                    Future<Boolean> first = workers.submit(() -> tryRedeem(store, contested, identity, start));
                    Future<Boolean> second = workers.submit(() -> tryRedeem(store, contested, identity, start));
                    start.countDown();
                    if (first.get(10, TimeUnit.SECONDS) == second.get(10, TimeUnit.SECONDS)) {
                        throw new AssertionError("Invitation was not redeemed exactly once");
                    }
                } finally {
                    workers.shutdownNow();
                }
                for (int i = 0; i < 10; i++) store.publish(identity);
                try {
                    store.publish(identity);
                    throw new AssertionError("Per-identity quota was not enforced");
                } catch (IOException expected) {
                    if (!expected.getMessage().contains("quota")) throw expected;
                }
                clock.addAndGet(InvitationStore.LIFETIME_MS);
                store.expire();
                byte[] cleanupToken = store.publish(identity);
                Path cleanupPath = directory.resolve(java.util.HexFormat.of().formatHex(
                    java.security.MessageDigest.getInstance("SHA-256").digest(cleanupToken)) + ".invite");
                store.prepareCleanup();
                Thread cleanup = new Thread(store::runCleanup);
                cleanup.start();
                try {
                    synchronized (store) {
                        clock.addAndGet(InvitationStore.LIFETIME_MS);
                        store.notifyAll();
                    }
                    long deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(5);
                    while (Files.exists(cleanupPath) && System.nanoTime() < deadline) Thread.sleep(10);
                    if (Files.exists(cleanupPath)) throw new AssertionError("Expired invitation was not cleaned up");
                } finally {
                    store.stopCleanup();
                    cleanup.join(5000);
                    if (cleanup.isAlive()) throw new AssertionError("Invitation cleanup did not stop");
                }
            }
            System.out.println("PASS: invitation expiry, persistence, one-use redemption, locking and quota");
        } finally {
            try (java.util.stream.Stream<Path> paths = Files.walk(directory)) {
                for (Path path : paths.sorted(Comparator.reverseOrder()).toList()) Files.delete(path);
            }
        }
    }

    private static boolean tryRedeem(InvitationStore store, byte[] token, byte[] identity,
            CountDownLatch start) throws Exception {
        start.await();
        try {
            if (!Arrays.equals(identity, store.redeem(token))) throw new AssertionError("Incorrect identity");
            return true;
        } catch (IOException error) {
            if (!error.getMessage().contains("unavailable")) throw error;
            return false;
        }
    }

    private static void unavailable(InvitationStore store, byte[] token) throws IOException {
        try {
            store.redeem(token);
            throw new AssertionError("Unavailable invitation was accepted");
        } catch (IOException expected) {
            if (!expected.getMessage().contains("unavailable")) throw expected;
        }
    }

    private static boolean contains(byte[] data, byte[] target) {
        for (int i = 0; i <= data.length - target.length; i++) {
            if (Arrays.equals(data, i, i + target.length, target, 0, target.length)) return true;
        }
        return false;
    }
}
