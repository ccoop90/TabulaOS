import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.nio.channels.Channels;
import java.nio.channels.FileChannel;
import java.nio.channels.FileLock;
import java.nio.channels.OverlappingFileLockException;
import java.nio.file.DirectoryStream;
import java.nio.file.Files;
import java.nio.file.LinkOption;
import java.nio.file.Path;
import java.nio.file.StandardCopyOption;
import java.nio.file.StandardOpenOption;
import java.nio.file.attribute.PosixFilePermission;
import java.nio.file.attribute.PosixFilePermissions;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.security.SecureRandom;
import java.util.Arrays;
import java.util.HashMap;
import java.util.HexFormat;
import java.util.Iterator;
import java.util.Map;
import java.util.Set;
import java.util.UUID;
import java.util.function.LongSupplier;

final class InvitationStore implements AutoCloseable {
    static final long LIFETIME_MS = 60L * 60 * 1000;
    private static final int MAX_INVITATIONS = 10000;
    private static final int MAX_PER_IDENTITY = 10;
    private static final int MAGIC = 0x54494e31;
    private static final int RECORD_LENGTH = 4 + 8 + 32;
    private static final Set<PosixFilePermission> DIRECTORY_PERMISSIONS =
        PosixFilePermissions.fromString("rwx------");
    private static final Set<PosixFilePermission> FILE_PERMISSIONS =
        PosixFilePermissions.fromString("rw-------");
    private static final HexFormat HEX = HexFormat.of();
    private final Path directory;
    private final LongSupplier clock;
    private final SecureRandom random = new SecureRandom();
    private final FileChannel lockChannel;
    private final FileLock lock;
    private final Map<String, Record> records = new HashMap<>();
    private boolean closed;
    private boolean cleanupStopping;

    static final class QuotaExceeded extends IOException {
        QuotaExceeded() { super("Invitation quota exceeded"); }
    }

    static final class Unavailable extends IOException {
        Unavailable() { super("Invitation is unavailable"); }
    }

    private static final class Record {
        final long expires;
        final byte[] identity;
        Record(long expires, byte[] identity) {
            this.expires = expires;
            this.identity = identity.clone();
        }
    }

    InvitationStore(Path directory) throws IOException {
        this(directory, System::currentTimeMillis);
    }

    InvitationStore(Path directory, LongSupplier clock) throws IOException {
        this.directory = directory.toAbsolutePath().normalize();
        this.clock = clock;
        Files.createDirectories(this.directory, PosixFilePermissions.asFileAttribute(DIRECTORY_PERMISSIONS));
        if (!Files.isDirectory(this.directory, LinkOption.NOFOLLOW_LINKS)
                || !DIRECTORY_PERMISSIONS.containsAll(
                    Files.getPosixFilePermissions(this.directory, LinkOption.NOFOLLOW_LINKS))) {
            throw new IOException("Invitation directory must be private");
        }
        lockChannel = FileChannel.open(this.directory.resolve(".lock"),
            Set.of(StandardOpenOption.CREATE, StandardOpenOption.WRITE, LinkOption.NOFOLLOW_LINKS),
            PosixFilePermissions.asFileAttribute(FILE_PERMISSIONS));
        FileLock acquired = null;
        try {
            try {
                acquired = lockChannel.tryLock();
            } catch (OverlappingFileLockException error) {
                throw new IOException("Invitation directory is already in use", error);
            }
            if (acquired == null) throw new IOException("Invitation directory is already in use");
            lock = acquired;
            load();
        } catch (IOException | RuntimeException error) {
            if (acquired != null) acquired.close();
            lockChannel.close();
            throw error;
        }
    }

    private void load() throws IOException {
        boolean removedTemporary = false;
        try (DirectoryStream<Path> files = Files.newDirectoryStream(directory)) {
            for (Path path : files) {
                String name = path.getFileName().toString();
                if (name.equals(".lock")) continue;
                if (name.matches("\\.tmp-[0-9a-f-]{36}")
                        && Files.isRegularFile(path, LinkOption.NOFOLLOW_LINKS)) {
                    Files.delete(path);
                    removedTemporary = true;
                    continue;
                }
                if (!name.matches("[0-9a-f]{64}\\.invite")
                        || !Files.isRegularFile(path, LinkOption.NOFOLLOW_LINKS)
                        || Files.size(path) != RECORD_LENGTH) {
                    throw new IOException("Invalid invitation store file");
                }
                try (DataInputStream input = new DataInputStream(Files.newInputStream(path))) {
                    if (input.readInt() != MAGIC) throw new IOException("Invalid invitation record");
                    long expires = input.readLong();
                    byte[] identity = new byte[32];
                    input.readFully(identity);
                    if (expires < LIFETIME_MS) throw new IOException("Invalid invitation expiry");
                    AutoAuth.decode(identity);
                    records.put(name.substring(0, 64), new Record(expires, identity));
                }
            }
        }
        if (removedTemporary) syncDirectory();
        expire();
        if (records.size() > MAX_INVITATIONS) throw new IOException("Invitation quota exceeded");
    }

    synchronized byte[] publish(byte[] identity) throws IOException {
        ensureOpen();
        if (identity == null || identity.length != 32) throw new IOException("Invalid invitation identity");
        identity = identity.clone();
        AutoAuth.decode(identity);
        expire();
        int ownerCount = 0;
        for (Record record : records.values()) {
            if (Arrays.equals(identity, record.identity)) ownerCount++;
        }
        if (records.size() >= MAX_INVITATIONS || ownerCount >= MAX_PER_IDENTITY) {
            throw new QuotaExceeded();
        }
        long now = clock.getAsLong();
        if (now < 0 || now > Long.MAX_VALUE - LIFETIME_MS) throw new IOException("Invalid invitation clock");
        byte[] token = new byte[32];
        String hash;
        do {
            random.nextBytes(token);
            hash = tokenHash(token);
        } while (records.containsKey(hash));
        Path temporary = directory.resolve(".tmp-" + UUID.randomUUID());
        Path destination = path(hash);
        boolean moved = false;
        try {
            try (FileChannel file = FileChannel.open(temporary,
                    Set.of(StandardOpenOption.CREATE_NEW, StandardOpenOption.WRITE, LinkOption.NOFOLLOW_LINKS),
                    PosixFilePermissions.asFileAttribute(FILE_PERMISSIONS));
                    DataOutputStream output = new DataOutputStream(Channels.newOutputStream(file))) {
                output.writeInt(MAGIC);
                output.writeLong(now + LIFETIME_MS);
                output.write(identity);
                output.flush();
                file.force(true);
            }
            Files.move(temporary, destination, StandardCopyOption.ATOMIC_MOVE);
            moved = true;
            records.put(hash, new Record(now + LIFETIME_MS, identity));
            syncDirectory();
            notifyAll();
            return token;
        } finally {
            if (!moved) Files.deleteIfExists(temporary);
        }
    }

    synchronized byte[] redeem(byte[] token) throws IOException {
        ensureOpen();
        if (token == null || token.length != 32) throw new IOException("Invalid invitation token");
        expire();
        String hash = tokenHash(token);
        Record record = records.get(hash);
        if (record == null) throw new Unavailable();
        Files.delete(path(hash));
        records.remove(hash);
        syncDirectory();
        return record.identity.clone();
    }

    synchronized boolean available(byte[] token) throws IOException {
        ensureOpen();
        if (token == null || token.length != 32) throw new IOException("Invalid invitation token");
        expire();
        return records.containsKey(tokenHash(token));
    }

    synchronized void expire() throws IOException {
        ensureOpen();
        long now = clock.getAsLong();
        if (now < 0) throw new IOException("Invalid invitation clock");
        boolean removed = false;
        Iterator<Map.Entry<String, Record>> iterator = records.entrySet().iterator();
        try {
            while (iterator.hasNext()) {
                Map.Entry<String, Record> entry = iterator.next();
                if (entry.getValue().expires <= now) {
                    Files.delete(path(entry.getKey()));
                    iterator.remove();
                    removed = true;
                }
            }
        } finally {
            if (removed) syncDirectory();
        }
    }

    private Path path(String hash) {
        return directory.resolve(hash + ".invite");
    }

    private static String tokenHash(byte[] token) {
        try {
            return HEX.formatHex(MessageDigest.getInstance("SHA-256").digest(token));
        } catch (NoSuchAlgorithmException error) {
            throw new IllegalStateException("SHA-256 is unavailable", error);
        }
    }

    private void syncDirectory() throws IOException {
        try (FileChannel channel = FileChannel.open(directory, StandardOpenOption.READ)) {
            channel.force(true);
        }
    }

    private void ensureOpen() throws IOException {
        if (closed) throw new IOException("Invitation store is closed");
    }

    void runCleanup() {
        synchronized (this) {
            while (!closed && !cleanupStopping && !Thread.currentThread().isInterrupted()) {
                try {
                    expire();
                    long delay = 60_000;
                    long now = clock.getAsLong();
                    for (Record record : records.values()) {
                        delay = Math.min(delay, Math.max(1, record.expires - now));
                    }
                    wait(delay);
                } catch (IOException error) {
                    System.err.println("Invitation expiry failed (" + error.getClass().getSimpleName() + ")");
                    try {
                        wait(60_000);
                    } catch (InterruptedException interrupted) {
                        Thread.currentThread().interrupt();
                    }
                } catch (InterruptedException error) {
                    Thread.currentThread().interrupt();
                }
            }
        }
    }

    synchronized void prepareCleanup() throws IOException {
        ensureOpen();
        cleanupStopping = false;
    }

    synchronized void stopCleanup() {
        cleanupStopping = true;
        notifyAll();
    }

    @Override public synchronized void close() throws IOException {
        if (closed) return;
        closed = true;
        notifyAll();
        try {
            lock.close();
        } finally {
            lockChannel.close();
        }
    }
}
