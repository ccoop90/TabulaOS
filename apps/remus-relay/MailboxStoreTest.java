import java.io.IOException;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Arrays;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.atomic.AtomicLong;
import java.util.concurrent.atomic.AtomicReference;

public final class MailboxStoreTest {
    public static void main(String[] args) throws Exception {
        Path directory = Files.createTempDirectory("remus-mailbox-test");
        AtomicLong clock = new AtomicLong(1_000_000);
        byte[] alice = identity(1);
        byte[] bob = identity(2);
        byte[] carol = identity(3);
        byte[] message = new byte[128];
        Arrays.fill(message, (byte) 42);
        byte[] id = id(1);
        try {
            try (MailboxStore mailbox = new MailboxStore(directory, clock::get)) {
                expect(MailboxStore.SenderNotAllowed.class, () -> mailbox.put(bob, alice, id, message));
                mailbox.setContacts(bob, List.of(alice));
                mailbox.setContacts(carol, List.of(alice));
                expect(MailboxStore.SenderNotAllowed.class, () -> mailbox.put(bob, carol, id, message));
                if (!mailbox.put(bob, alice, id, message)) throw new AssertionError("Message not stored");
                if (mailbox.put(bob, alice, id, message)) throw new AssertionError("Retry was not idempotent");
                byte[] changed = message.clone();
                changed[0] ^= 1;
                expect(MailboxStore.IdConflict.class, () -> mailbox.put(bob, alice, id, changed));
                expect(IOException.class, () -> mailbox.put(bob, alice, id(2), new byte[95]));
                expect(IOException.class, () -> mailbox.put(alice, alice, id(2), message));
                expect(IOException.class, () -> new MailboxStore(directory, clock::get));
                mailbox.acknowledge(carol, alice, id);
                if (mailbox.list(bob, 10).size() != 1) throw new AssertionError("Wrong mailbox acknowledged");
            }
            try (MailboxStore mailbox = new MailboxStore(directory, clock::get)) {
                expect(MailboxStore.SenderNotAllowed.class, () -> mailbox.put(bob, carol, id, message));
                List<MailboxStore.Record> records = mailbox.list(bob, 10);
                if (records.size() != 1 || !Arrays.equals(mailbox.read(records.get(0)), message)) {
                    throw new AssertionError("Message did not survive restart");
                }
                clock.addAndGet(MailboxStore.RETENTION_MS - 1);
                if (mailbox.list(bob, 10).size() != 1) throw new AssertionError("Message expired too early");
                clock.incrementAndGet();
                if (!mailbox.list(bob, 10).isEmpty()) throw new AssertionError("Message did not expire");
                mailbox.put(bob, alice, id, message);
                mailbox.acknowledge(bob, alice, id);
                mailbox.acknowledge(bob, alice, id);
                if (!mailbox.list(bob, 10).isEmpty()) throw new AssertionError("Acknowledged message remains");
                mailbox.put(bob, alice, id, message);
                Thread cleanup = new Thread(mailbox::runCleanup);
                cleanup.start();
                clock.addAndGet(MailboxStore.RETENTION_MS);
                synchronized (mailbox) { mailbox.notifyAll(); }
                long deadline = System.nanoTime() + java.util.concurrent.TimeUnit.SECONDS.toNanos(5);
                while (messageFiles(directory) != 0 && System.nanoTime() < deadline) Thread.sleep(10);
                mailbox.stopCleanup();
                cleanup.join(5000);
                if (cleanup.isAlive() || messageFiles(directory) != 0) {
                    throw new AssertionError("Idle mailbox cleanup failed");
                }
                concurrentWrites(mailbox, bob, alice, message);
                List<MailboxStore.Record> all = mailbox.list(bob, 100);
                if (all.size() != 40) throw new AssertionError("Concurrent messages lost");
                MailboxStore.Record cursor = mailbox.list(bob, 10).get(9);
                mailbox.acknowledge(bob, cursor.sender, cursor.id);
                List<MailboxStore.Record> next = mailbox.list(bob, 10, cursor.created, cursor.sender, cursor.id);
                if (next.size() != 10 || !Arrays.equals(next.get(0).id, all.get(10).id)) {
                    throw new AssertionError("Pagination failed after cursor acknowledgement");
                }
                expect(IOException.class, () -> mailbox.list(bob, 10, -2, alice, id));
                for (MailboxStore.Record record : mailbox.list(bob, 100)) {
                    mailbox.acknowledge(bob, alice, record.id);
                }
                for (int i = 0; i < 256; i++) mailbox.put(bob, alice, id(i), message);
                expect(MailboxStore.QuotaExceeded.class, () -> mailbox.put(bob, alice, id(256), message));
                if (!mailbox.put(carol, alice, id(256), message)) {
                    throw new AssertionError("Pair quota blocked another recipient");
                }
                mailbox.setContacts(carol, List.of());
                expect(MailboxStore.SenderNotAllowed.class, () -> mailbox.put(carol, alice, id(257), message));
            }
            try (MailboxStore mailbox = new MailboxStore(directory, clock::get)) {
                if (mailbox.list(bob, 100).size() != 100 || mailbox.list(carol, 10).size() != 1) {
                    throw new AssertionError("Quota records did not survive restart");
                }
                clock.addAndGet(MailboxStore.RETENTION_MS);
                if (!mailbox.list(bob, 100).isEmpty() || !mailbox.list(carol, 10).isEmpty()) {
                    throw new AssertionError("Restarted records did not expire");
                }
            }
            System.out.println("PASS: durable mailbox, contact authorization, expiry, retry, locking and quotas");
        } finally {
            try (var files = Files.newDirectoryStream(directory)) {
                for (Path file : files) Files.delete(file);
            }
            Files.delete(directory);
        }
    }

    private static long messageFiles(Path directory) throws IOException {
        try (var files = Files.list(directory)) {
            return files.filter(file -> file.getFileName().toString().endsWith(".msg")).count();
        }
    }

    private static void concurrentWrites(MailboxStore mailbox, byte[] recipient, byte[] sender, byte[] payload)
            throws Exception {
        CountDownLatch start = new CountDownLatch(1);
        AtomicReference<Throwable> failure = new AtomicReference<>();
        Thread[] threads = new Thread[4];
        for (int t = 0; t < threads.length; t++) {
            final int base = t * 10;
            threads[t] = new Thread(() -> {
                try {
                    start.await();
                    for (int i = 0; i < 10; i++) mailbox.put(recipient, sender, id(base + i), payload);
                } catch (Exception error) {
                    failure.compareAndSet(null, error);
                }
            });
            threads[t].start();
        }
        start.countDown();
        for (Thread thread : threads) thread.join();
        if (failure.get() != null) throw new AssertionError("Concurrent store failed", failure.get());
    }

    private static byte[] identity(int value) {
        byte[] key = new byte[32];
        key[0] = (byte) value;
        return key;
    }

    private static byte[] id(int value) {
        byte[] id = new byte[16];
        id[0] = (byte) (value >>> 8);
        id[1] = (byte) value;
        return id;
    }

    private interface Checked {
        void run() throws Exception;
    }

    private static void expect(Class<? extends Exception> type, Checked action) throws Exception {
        try {
            action.run();
        } catch (Exception error) {
            if (type.isInstance(error)) return;
            throw error;
        }
        throw new AssertionError("Expected " + type.getSimpleName());
    }

    private MailboxStoreTest() {}
}
