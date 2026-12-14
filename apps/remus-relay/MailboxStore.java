import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.IOException;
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
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Comparator;
import java.util.HashMap;
import java.util.HexFormat;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.TreeSet;
import java.util.function.LongSupplier;

/** Durable opaque mailbox records. The caller must authenticate identities. */
final class MailboxStore implements AutoCloseable {
    static final long RETENTION_MS = 30L * 24 * 60 * 60 * 1000;
    static final int MAX_CIPHERTEXT = 16_384 + 96;
    static final int MIN_CIPHERTEXT = 96;
    private static final int MAX_RECORDS = 20_000;
    private static final long MAX_BYTES = 256L * 1024 * 1024;
    private static final int MAX_RECIPIENT = 512;
    private static final int MAX_SENDER = 2_048;
    private static final int MAX_PAIR = 256;
    private static final int MAGIC = 0x4d425831;
    private static final int ACL_MAGIC = 0x4d424131;
    static final int MAX_CONTACTS = 256;
    private static final int MAX_ACCOUNTS = 20_000;
    private static final int HEADER_SIZE = 16;
    private static final HexFormat HEX = HexFormat.of();
    private static final Set<PosixFilePermission> DIRECTORY_PERMISSIONS =
        PosixFilePermissions.fromString("rwx------");
    private final Path directory;
    private final LongSupplier clock;
    private final FileChannel lockChannel;
    private final FileLock lock;
    private final Map<String, Record> records = new HashMap<>();
    private final Map<String, Set<String>> contacts = new HashMap<>();
    private long bytes;
    private boolean closed;
    private boolean cleanupStopping;

    static final class Record {
        final byte[] recipient;
        final byte[] sender;
        final byte[] id;
        final long created;
        final int length;
        final Path path;

        Record(byte[] recipient, byte[] sender, byte[] id, long created, int length, Path path) {
            this.recipient = recipient.clone();
            this.sender = sender.clone();
            this.id = id.clone();
            this.created = created;
            this.length = length;
            this.path = path;
        }
    }

    static final class QuotaExceeded extends IOException {
        QuotaExceeded() { super("Mailbox quota exceeded"); }
    }

    static final class IdConflict extends IOException {
        IdConflict() { super("Mailbox message ID already has different contents"); }
    }

    static final class SenderNotAllowed extends IOException {
        SenderNotAllowed() { super("Recipient has not authorized this sender"); }
    }

    MailboxStore(Path directory) throws IOException {
        this(directory, System::currentTimeMillis);
    }

    MailboxStore(Path directory, LongSupplier clock) throws IOException {
        this.directory = directory.toAbsolutePath().normalize();
        this.clock = clock;
        Files.createDirectories(this.directory, PosixFilePermissions.asFileAttribute(DIRECTORY_PERMISSIONS));
        if (!Files.isDirectory(this.directory, LinkOption.NOFOLLOW_LINKS)) {
            throw new IOException("Mailbox directory is not a directory");
        }
        if (!DIRECTORY_PERMISSIONS.containsAll(Files.getPosixFilePermissions(this.directory, LinkOption.NOFOLLOW_LINKS))) {
            throw new IOException("Mailbox directory must not be accessible to group or other users");
        }
        lockChannel = FileChannel.open(this.directory.resolve(".lock"),
            Set.of(StandardOpenOption.CREATE, StandardOpenOption.WRITE, LinkOption.NOFOLLOW_LINKS),
            PosixFilePermissions.asFileAttribute(PosixFilePermissions.fromString("rw-------")));
        FileLock acquired = null;
        try {
            try {
                acquired = lockChannel.tryLock();
            } catch (OverlappingFileLockException error) {
                throw new IOException("Mailbox directory is already in use", error);
            }
            if (acquired == null) throw new IOException("Mailbox directory is already in use");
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
                if (name.matches("\\.tmp-[0-9a-f-]{36}")) {
                    if (!Files.isRegularFile(path, LinkOption.NOFOLLOW_LINKS)) {
                        throw new IOException("Invalid temporary mailbox file");
                    }
                    Files.delete(path);
                    removedTemporary = true;
                    continue;
                }
                if (name.matches("[0-9a-f]{64}\\.acl")
                        && Files.isRegularFile(path, LinkOption.NOFOLLOW_LINKS)) {
                    if (contacts.size() >= MAX_ACCOUNTS) throw new IOException("Too many mailbox registrations");
                    contacts.put(name.substring(0, 64), readContacts(path));
                    continue;
                }
                if (!name.matches("[0-9a-f]{160}\\.msg")
                        || !Files.isRegularFile(path, LinkOption.NOFOLLOW_LINKS)) {
                    throw new IOException("Unexpected mailbox file");
                }
                byte[] recipient = HEX.parseHex(name.substring(0, 64));
                byte[] sender = HEX.parseHex(name.substring(64, 128));
                byte[] id = HEX.parseHex(name.substring(128, 160));
                Record record = readMetadata(recipient, sender, id, path);
                records.put(name, record);
                bytes += record.length;
            }
        }
        if (removedTemporary) syncDirectory();
        expire();
        if (records.size() > MAX_RECORDS || bytes > MAX_BYTES) {
            throw new IOException("Mailbox storage exceeds configured limits");
        }
    }

    synchronized boolean put(byte[] recipient, byte[] sender, byte[] id, byte[] ciphertext)
            throws IOException {
        ensureOpen();
        validate(recipient, sender, id);
        if (ciphertext == null || ciphertext.length < MIN_CIPHERTEXT || ciphertext.length > MAX_CIPHERTEXT) {
            throw new IOException("Invalid mailbox ciphertext length");
        }
        expire();
        Set<String> allowed = contacts.get(HEX.formatHex(recipient));
        if (allowed == null || !allowed.contains(HEX.formatHex(sender))) throw new SenderNotAllowed();
        String name = name(recipient, sender, id);
        Record old = records.get(name);
        if (old != null) {
            if (!Arrays.equals(read(old), ciphertext)) throw new IdConflict();
            syncDirectory();
            return false;
        }
        int recipientCount = 0;
        int senderCount = 0;
        int pairCount = 0;
        for (Record record : records.values()) {
            boolean sameRecipient = Arrays.equals(recipient, record.recipient);
            boolean sameSender = Arrays.equals(sender, record.sender);
            if (sameRecipient) recipientCount++;
            if (sameSender) senderCount++;
            if (sameRecipient && sameSender) pairCount++;
        }
        if (records.size() >= MAX_RECORDS || bytes + ciphertext.length > MAX_BYTES
                || recipientCount >= MAX_RECIPIENT || senderCount >= MAX_SENDER
                || pairCount >= MAX_PAIR) throw new QuotaExceeded();
        long created = clock.getAsLong();
        if (created < 0 || created > Long.MAX_VALUE - RETENTION_MS) {
            throw new IOException("Invalid mailbox clock");
        }
        Path temporary = directory.resolve(".tmp-" + java.util.UUID.randomUUID());
        Path destination = directory.resolve(name);
        boolean moved = false;
        try {
            try (FileChannel file = FileChannel.open(temporary,
                    Set.of(StandardOpenOption.CREATE_NEW, StandardOpenOption.WRITE, LinkOption.NOFOLLOW_LINKS),
                    PosixFilePermissions.asFileAttribute(PosixFilePermissions.fromString("rw-------")));
                 DataOutputStream output = new DataOutputStream(java.nio.channels.Channels.newOutputStream(file))) {
                output.writeInt(MAGIC);
                output.writeLong(created);
                output.writeInt(ciphertext.length);
                output.write(ciphertext);
                output.flush();
                file.force(true);
            }
            Files.move(temporary, destination, StandardCopyOption.ATOMIC_MOVE);
            moved = true;
            Record record = new Record(recipient, sender, id, created, ciphertext.length, destination);
            records.put(name, record);
            bytes += ciphertext.length;
            syncDirectory();
            notifyAll();
            return true;
        } finally {
            if (!moved) Files.deleteIfExists(temporary);
        }
    }

    synchronized void setContacts(byte[] recipient, List<byte[]> senders) throws IOException {
        ensureOpen();
        if (recipient == null || recipient.length != 32 || senders == null || senders.size() > MAX_CONTACTS) {
            throw new IOException("Invalid mailbox contact list");
        }
        AutoAuth.decode(recipient);
        TreeSet<String> unique = new TreeSet<>();
        for (byte[] sender : senders) {
            if (sender == null || sender.length != 32 || Arrays.equals(sender, recipient)) {
                throw new IOException("Invalid mailbox contact");
            }
            AutoAuth.decode(sender);
            if (!unique.add(HEX.formatHex(sender))) throw new IOException("Duplicate mailbox contact");
        }
        String identity = HEX.formatHex(recipient);
        Path destination = directory.resolve(identity + ".acl");
        if (unique.isEmpty()) {
            if (contacts.containsKey(identity)) {
                Files.delete(destination);
                contacts.remove(identity);
                syncDirectory();
            }
            return;
        }
        if (!contacts.containsKey(identity) && contacts.size() >= MAX_ACCOUNTS) throw new QuotaExceeded();
        Path temporary = directory.resolve(".tmp-" + java.util.UUID.randomUUID());
        boolean moved = false;
        try {
            try (FileChannel file = FileChannel.open(temporary,
                    Set.of(StandardOpenOption.CREATE_NEW, StandardOpenOption.WRITE, LinkOption.NOFOLLOW_LINKS),
                    PosixFilePermissions.asFileAttribute(PosixFilePermissions.fromString("rw-------")));
                 DataOutputStream output = new DataOutputStream(java.nio.channels.Channels.newOutputStream(file))) {
                output.writeInt(ACL_MAGIC);
                output.writeShort(unique.size());
                for (String sender : unique) output.write(HEX.parseHex(sender));
                output.flush();
                file.force(true);
            }
            Files.move(temporary, destination, StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING);
            moved = true;
            contacts.put(identity, Set.copyOf(unique));
            syncDirectory();
        } finally {
            if (!moved) Files.deleteIfExists(temporary);
        }
    }

    private static Set<String> readContacts(Path path) throws IOException {
        try (DataInputStream input = new DataInputStream(Files.newInputStream(path, LinkOption.NOFOLLOW_LINKS))) {
            if (input.readInt() != ACL_MAGIC) throw new IOException("Invalid mailbox contacts");
            int count = input.readUnsignedShort();
            if (count < 1 || count > MAX_CONTACTS || Files.size(path) != 6L + count * 32L) {
                throw new IOException("Invalid mailbox contacts");
            }
            Set<String> result = new TreeSet<>();
            for (int i = 0; i < count; i++) {
                byte[] key = new byte[32];
                input.readFully(key);
                AutoAuth.decode(key);
                if (!result.add(HEX.formatHex(key))) throw new IOException("Duplicate mailbox contact");
            }
            return Set.copyOf(result);
        }
    }

    synchronized List<Record> list(byte[] recipient, int limit) throws IOException {
        return list(recipient, limit, -1, null, null);
    }

    synchronized List<Record> list(byte[] recipient, int limit, long afterCreated, byte[] afterSender, byte[] afterId)
            throws IOException {
        ensureOpen();
        boolean first = afterCreated == -1 && afterSender == null && afterId == null;
        if (recipient == null || recipient.length != 32 || limit < 1 || limit > 100
                || (!first && (afterCreated < 0 || afterSender == null || afterSender.length != 32
                    || afterId == null || afterId.length != 16))) {
            throw new IOException("Invalid mailbox query");
        }
        String afterName = first ? null : name(recipient, afterSender, afterId);
        expire();
        List<Record> result = new ArrayList<>();
        for (Record record : records.values()) {
            if (Arrays.equals(recipient, record.recipient)
                    && (first || record.created > afterCreated || (record.created == afterCreated
                        && record.path.getFileName().toString().compareTo(afterName) > 0))) {
                result.add(record);
            }
        }
        result.sort(Comparator.comparingLong((Record record) -> record.created)
            .thenComparing(record -> record.path.getFileName().toString()));
        return new ArrayList<>(result.subList(0, Math.min(limit, result.size())));
    }

    synchronized byte[] read(Record record) throws IOException {
        ensureOpen();
        Record current = records.get(record.path.getFileName().toString());
        if (current != record) throw new IOException("Mailbox record is no longer available");
        try (DataInputStream input = new DataInputStream(Files.newInputStream(record.path, LinkOption.NOFOLLOW_LINKS))) {
            if (input.readInt() != MAGIC || input.readLong() != record.created || input.readInt() != record.length) {
                throw new IOException("Invalid mailbox record");
            }
            byte[] data = new byte[record.length];
            input.readFully(data);
            if (input.read() != -1) throw new IOException("Invalid mailbox record size");
            return data;
        }
    }

    synchronized void acknowledge(byte[] recipient, byte[] sender, byte[] id) throws IOException {
        ensureOpen();
        validate(recipient, sender, id);
        String name = name(recipient, sender, id);
        Record record = records.get(name);
        if (record != null) {
            Files.delete(record.path);
            records.remove(name);
            bytes -= record.length;
        }
        syncDirectory();
    }

    private void expire() throws IOException {
        long now = clock.getAsLong();
        if (now < 0) throw new IOException("Invalid mailbox clock");
        boolean removed = false;
        try {
            for (Record record : new ArrayList<>(records.values())) {
                if (now >= record.created + RETENTION_MS) {
                    Files.delete(record.path);
                    records.remove(record.path.getFileName().toString());
                    bytes -= record.length;
                    removed = true;
                }
            }
        } finally {
            if (removed) syncDirectory();
        }
    }

    private static Record readMetadata(byte[] recipient, byte[] sender, byte[] id, Path path) throws IOException {
        try (DataInputStream input = new DataInputStream(Files.newInputStream(path, LinkOption.NOFOLLOW_LINKS))) {
            if (input.readInt() != MAGIC) throw new IOException("Invalid mailbox record");
            long created = input.readLong();
            int length = input.readInt();
            if (created < 0 || created > Long.MAX_VALUE - RETENTION_MS
                    || length < MIN_CIPHERTEXT || length > MAX_CIPHERTEXT
                    || Files.size(path) != HEADER_SIZE + (long) length) {
                throw new IOException("Invalid mailbox record");
            }
            return new Record(recipient, sender, id, created, length, path);
        }
    }

    private static void validate(byte[] recipient, byte[] sender, byte[] id) throws IOException {
        if (recipient == null || sender == null || id == null
                || recipient.length != 32 || sender.length != 32 || id.length != 16
                || Arrays.equals(recipient, sender)) throw new IOException("Invalid mailbox identity or ID");
    }

    private static String name(byte[] recipient, byte[] sender, byte[] id) {
        return HEX.formatHex(recipient) + HEX.formatHex(sender) + HEX.formatHex(id) + ".msg";
    }

    private void syncDirectory() throws IOException {
        try (FileChannel channel = FileChannel.open(directory, StandardOpenOption.READ)) {
            channel.force(true);
        }
    }

    private void ensureOpen() throws IOException {
        if (closed) throw new IOException("Mailbox storage is closed");
    }

    void runCleanup() {
        synchronized (this) {
            while (!closed && !cleanupStopping && !Thread.currentThread().isInterrupted()) {
                try {
                    expire();
                    long delay = 60_000;
                    long now = clock.getAsLong();
                    for (Record record : records.values()) {
                        delay = Math.min(delay, Math.max(1, record.created + RETENTION_MS - now));
                    }
                    wait(delay);
                } catch (IOException error) {
                    System.err.println("Mailbox expiry failed: " + error.getMessage());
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
