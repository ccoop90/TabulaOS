import javax.net.ssl.KeyManagerFactory;
import javax.net.ssl.SSLContext;
import javax.net.ssl.SSLServerSocket;
import javax.net.ssl.SSLSocket;
import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.InetSocketAddress;
import java.net.InetAddress;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.security.KeyStore;
import java.security.MessageDigest;
import java.security.SecureRandom;
import java.util.Arrays;
import java.util.HashMap;
import java.util.Map;
import java.util.HashSet;
import java.util.Set;
import java.util.concurrent.ArrayBlockingQueue;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.Semaphore;
import java.util.concurrent.TimeUnit;

public final class RemusRelay {
    private static final byte[] LEGACY_MAGIC = "TRLY1".getBytes(StandardCharsets.US_ASCII);
    private static final byte[] CONTACT_MAGIC = "TRLY2".getBytes(StandardCharsets.US_ASCII);
    private static final byte[] AUTO_MAGIC = "TRLY3".getBytes(StandardCharsets.US_ASCII);
    private static final byte[] TURN_MAGIC = "TAUT1".getBytes(StandardCharsets.US_ASCII);
    private static final byte[] MAILBOX_MAGIC = "TMBX1".getBytes(StandardCharsets.US_ASCII);
    private static final byte[] CALL_ALERT_MAGIC = "TCAL1".getBytes(StandardCharsets.US_ASCII);
    private static final int CAPACITY = 64;
    private static final int PER_ADDRESS = 8;
    private static final long AUTO_SESSION_BYTES = 8L * 1024 * 1024;
    private static final long AUTO_DAILY_BYTES = 2L * 1024 * 1024 * 1024;
    private static final SecureRandom RANDOM = new SecureRandom();
    private final Semaphore slots = new Semaphore(CAPACITY);
    private final Map<String, Waiting> waiting = new HashMap<>();
    private final Map<String, CallWaiter> callWaiters = new HashMap<>();
    private final Map<InetAddress, Integer> addresses = new HashMap<>();
    private final byte[] allowedRoom;
    private final byte[] turnSecret;
    private final MailboxStore mailbox;
    private final boolean transientCalls;
    private long trafficDay = -1;
    private long dailyTraffic;

    RemusRelay(byte[] allowedRoom) {
        this(allowedRoom, null);
    }

    RemusRelay(byte[] allowedRoom, byte[] turnSecret) {
        this(allowedRoom, turnSecret, null);
    }

    RemusRelay(byte[] allowedRoom, byte[] turnSecret, MailboxStore mailbox) {
        this(allowedRoom, turnSecret, mailbox, false);
    }

    RemusRelay(byte[] allowedRoom, byte[] turnSecret, MailboxStore mailbox, boolean transientCalls) {
        this.allowedRoom = allowedRoom.clone();
        this.turnSecret = turnSecret == null ? null : turnSecret.clone();
        this.mailbox = mailbox;
        this.transientCalls = transientCalls;
    }

    private static final class Waiting {
        final int role;
        final byte[] autoIdentity;
        final CountDownLatch paired = new CountDownLatch(1);
        SSLSocket peer;
        byte[] peerIdentity;
        Waiting(int role, byte[] autoIdentity) {
            this.role = role;
            this.autoIdentity = autoIdentity;
        }
    }

    private static final class CallAlert {
        final byte[] sender;
        final byte[] id;
        final byte[] ciphertext;

        CallAlert(byte[] sender, byte[] id, byte[] ciphertext) {
            this.sender = sender;
            this.id = id;
            this.ciphertext = ciphertext;
        }
    }

    private static final class CallWaiter {
        final byte[] salt;
        final Set<String> tokens;
        final ArrayBlockingQueue<CallAlert> alerts = new ArrayBlockingQueue<>(1);

        CallWaiter(byte[] salt, Set<String> tokens) {
            this.salt = salt;
            this.tokens = tokens;
        }
    }

    public static void main(String[] args) throws Exception {
        String room = System.getenv("REMUS_RELAY_ROOM");
        String autoSecret = System.getenv("REMUS_AUTO_TURN_SECRET");
        if (args.length != 3 || System.getenv("REMUS_RELAY_KEYSTORE_PASSWORD") == null
                || room == null || !room.matches("[0-9a-fA-F]{64}")
                || (autoSecret != null && !autoSecret.matches("[0-9a-fA-F]{64}"))) {
            throw new IllegalArgumentException("Usage: RemusRelay <bind address> <port> <PKCS12 keystore>; set REMUS_RELAY_KEYSTORE_PASSWORD and 64-hex-character REMUS_RELAY_ROOM");
        }
        int port = Integer.parseInt(args[1]);
        if (port < 1 || port > 65535) throw new IllegalArgumentException("Invalid port");
        char[] password = System.getenv("REMUS_RELAY_KEYSTORE_PASSWORD").toCharArray();
        KeyStore store = KeyStore.getInstance("PKCS12");
        try (InputStream input = java.nio.file.Files.newInputStream(java.nio.file.Path.of(args[2]))) {
            store.load(input, password);
        }
        KeyManagerFactory managers = KeyManagerFactory.getInstance(KeyManagerFactory.getDefaultAlgorithm());
        managers.init(store, password);
        Arrays.fill(password, '\0');
        SSLContext context = SSLContext.getInstance("TLS");
        context.init(managers.getKeyManagers(), null, null);
        String mailboxDirectory = System.getenv("REMUS_MAILBOX_DIR");
        try (MailboxStore mailbox = mailboxDirectory == null ? null : new MailboxStore(java.nio.file.Path.of(mailboxDirectory));
             SSLServerSocket server = (SSLServerSocket) context.getServerSocketFactory().createServerSocket()) {
            server.bind(new InetSocketAddress(args[0], port));
            System.out.println("Remus relay listening on port " + port);
            new RemusRelay(java.util.HexFormat.of().parseHex(room),
                autoSecret == null ? null : autoSecret.getBytes(StandardCharsets.US_ASCII), mailbox,
                "1".equals(System.getenv("REMUS_TRANSIENT_CALL_ALERTS"))).serve(server);
        }
    }

    void serve(SSLServerSocket server) throws IOException {
        Thread cleanup = null;
        if (mailbox != null) {
            mailbox.prepareCleanup();
            cleanup = new Thread(mailbox::runCleanup, "remus-mailbox-expiry");
            cleanup.setDaemon(true);
            cleanup.start();
        }
        try {
            while (!server.isClosed()) {
                SSLSocket socket = (SSLSocket) server.accept();
                if (!slots.tryAcquire()) {
                    socket.close();
                    continue;
                }
                synchronized (addresses) {
                    InetAddress address = socket.getInetAddress();
                    int count = addresses.getOrDefault(address, 0);
                    if (count >= PER_ADDRESS) {
                        slots.release();
                        socket.close();
                        continue;
                    }
                    addresses.put(address, count + 1);
                }
                new Thread(() -> handle(socket), "remus-relay-client").start();
            }
        } finally {
            if (cleanup != null) mailbox.stopCleanup();
        }
    }

    private void handle(SSLSocket socket) {
        SSLSocket peer = null;
        boolean transferred = false;
        try {
            socket.setSoTimeout(10000);
            DataInputStream input = new DataInputStream(socket.getInputStream());
            byte[] magic = new byte[LEGACY_MAGIC.length];
            input.readFully(magic);
            boolean automatic = Arrays.equals(magic, AUTO_MAGIC);
            boolean turnOnly = Arrays.equals(magic, TURN_MAGIC);
            boolean mailboxRequest = Arrays.equals(magic, MAILBOX_MAGIC);
            boolean callAlertRequest = Arrays.equals(magic, CALL_ALERT_MAGIC);
            byte[] identity = null;
            String roomKey;
            int role;
            if (automatic || turnOnly || mailboxRequest || callAlertRequest) {
                if (callAlertRequest && !transientCalls) throw new IOException("Call alerts are unavailable");
                if (!mailboxRequest && !callAlertRequest && turnSecret == null) {
                    throw new IOException("Automatic enrollment is unavailable");
                }
                if (mailboxRequest && mailbox == null) throw new IOException("Mailbox is unavailable");
                identity = new byte[32];
                byte[] target = new byte[32];
                input.readFully(identity);
                input.readFully(target);
                AutoAuth.decode(identity);
                if (automatic) {
                    AutoAuth.decode(target);
                    if (Arrays.equals(identity, target)) throw new IOException("Invalid identity pair");
                } else if ((mailboxRequest || callAlertRequest) && !Arrays.equals(target, new byte[32])) {
                    AutoAuth.decode(target);
                    if (Arrays.equals(identity, target)) throw new IOException("Invalid identity pair");
                } else if (!Arrays.equals(target, new byte[32])) {
                    throw new IOException("Invalid TURN request");
                }
                AutoAuth.Challenge challenge = new AutoAuth.Challenge();
                OutputStream output = socket.getOutputStream();
                output.write(challenge.publicKey);
                output.write(challenge.nonce);
                output.flush();
                byte[] proof = new byte[32];
                input.readFully(proof);
                if (!challenge.verify(identity, target, proof)) throw new IOException("Invalid identity proof");
                if (mailboxRequest) {
                    handleMailbox(socket, input, identity, target);
                    return;
                }
                if (callAlertRequest) {
                    handleCallAlert(socket, input, identity, target);
                    return;
                }
                if (turnOnly) {
                    writeTurn(socket, identity);
                    return;
                }

                role = Arrays.compareUnsigned(identity, target) < 0 ? 0 : 1;
                byte[] first = role == 0 ? identity : target;
                byte[] second = role == 0 ? target : identity;
                roomKey = "3:" + java.util.Base64.getEncoder().encodeToString(first)
                    + ":" + java.util.Base64.getEncoder().encodeToString(second);
            } else {
                byte[] room = new byte[32];
                input.readFully(room);
                boolean contactRouting = Arrays.equals(magic, CONTACT_MAGIC);
                if (!contactRouting && !Arrays.equals(magic, LEGACY_MAGIC)) throw new IOException("Invalid registration");
                if (!MessageDigest.isEqual(room, allowedRoom)) throw new IOException("Invalid registration");
                byte[] route = room;
                if (contactRouting) {
                    route = new byte[32];
                    input.readFully(route);
                }
                role = input.readUnsignedByte();
                if (role > 1) throw new IOException("Invalid registration");
                roomKey = (contactRouting ? "2:" : "1:")
                    + java.util.Base64.getEncoder().encodeToString(route);
            }
            Waiting entry;
            synchronized (waiting) {
                entry = waiting.get(roomKey);
                if (entry == null) {
                    entry = new Waiting(role, identity);
                    waiting.put(roomKey, entry);
                } else {
                    if (entry.role == role) throw new IOException("Room role already occupied");
                    waiting.remove(roomKey);
                    entry.peer = socket;
                    entry.peerIdentity = identity;
                    transferred = true;
                    entry.paired.countDown();
                    return;
                }
            }
            if (!entry.paired.await(120, TimeUnit.SECONDS)) {
                synchronized (waiting) {
                    if (waiting.remove(roomKey, entry)) throw new IOException("Peer did not connect");
                }
                entry.paired.await();
            }
            peer = entry.peer;
            socket.setSoTimeout(0);
            peer.setSoTimeout(0);
            socket.getOutputStream().write(1);
            if (entry.autoIdentity != null) writeTurnFields(socket, entry.autoIdentity);
            socket.getOutputStream().flush();
            peer.getOutputStream().write(1);
            if (entry.peerIdentity != null) writeTurnFields(peer, entry.peerIdentity);
            peer.getOutputStream().flush();
            SSLSocket other = peer;
            Thread forward = new Thread(() -> copyAndClose(socket, other, automatic), "remus-relay-forward");
            forward.start();
            copyAndClose(other, socket, automatic);
            forward.join();
        } catch (IOException | GeneralSecurityException error) {
            System.err.println("Relay connection failed: " + error.getMessage());
        } catch (InterruptedException error) {
            Thread.currentThread().interrupt();
            System.err.println("Relay connection interrupted");
        } finally {
            if (!transferred) {
                close(socket);
                slots.release();
                releaseAddress(socket);
                if (peer != null) {
                    close(peer);
                    slots.release();
                    releaseAddress(peer);
                }
            }
        }
    }

    private void handleCallAlert(SSLSocket socket, DataInputStream input, byte[] identity, byte[] target)
            throws IOException, InterruptedException {
        DataOutputStream output = new DataOutputStream(socket.getOutputStream());
        String identityKey = java.util.HexFormat.of().formatHex(identity);
        if (Arrays.equals(target, new byte[32])) {
            byte[] salt = new byte[32];
            input.readFully(salt);
            int count = input.readUnsignedShort();
            if (count > 256) throw new IOException("Too many call alert contacts");
            Set<String> tokens = new HashSet<>();
            for (int i = 0; i < count; i++) {
                byte[] token = new byte[32];
                input.readFully(token);
                if (!tokens.add(java.util.HexFormat.of().formatHex(token)))
                    throw new IOException("Duplicate call alert token");
            }
            CallWaiter waiter = new CallWaiter(salt, tokens);
            synchronized (callWaiters) {
                if (callWaiters.size() >= CAPACITY / 2) throw new IOException("Call listener capacity reached");
                if (callWaiters.putIfAbsent(identityKey, waiter) != null) {
                    throw new IOException("Call listener already registered");
                }
            }
            try {
                output.writeByte(1);
                output.flush();
                CallAlert alert = waiter.alerts.poll(25, TimeUnit.SECONDS);
                if (alert == null) {
                    output.writeByte(0);
                } else {
                    output.writeByte(1);
                    output.write(alert.sender);
                    output.write(alert.id);
                    output.writeShort(alert.ciphertext.length);
                    output.write(alert.ciphertext);
                }
                output.flush();
            } finally {
                synchronized (callWaiters) {
                    callWaiters.remove(identityKey, waiter);
                }
            }
        } else {
            String targetKey = java.util.HexFormat.of().formatHex(target);
            CallWaiter candidate;
            byte[] salt = new byte[32];
            synchronized (callWaiters) {
                candidate = callWaiters.get(targetKey);
                if (candidate == null) RANDOM.nextBytes(salt);
                else System.arraycopy(candidate.salt, 0, salt, 0, salt.length);
            }
            output.write(salt);
            output.flush();
            byte[] token = new byte[32];
            input.readFully(token);
            byte[] id = new byte[16];
            input.readFully(id);
            int length = input.readUnsignedShort();
            if (length < 96 || length > 512) throw new IOException("Invalid call alert length");
            byte[] ciphertext = new byte[length];
            input.readFully(ciphertext);
            if (!reserveTraffic(length + 128)) throw new IOException("Call alert traffic limit reached");
            boolean accepted = false;
            synchronized (callWaiters) {
                CallWaiter waiter = callWaiters.get(targetKey);
                if (waiter != null && waiter == candidate
                        && waiter.tokens.contains(java.util.HexFormat.of().formatHex(token))
                        && waiter.alerts.offer(new CallAlert(identity, id, ciphertext))) {
                    callWaiters.remove(targetKey, waiter);
                    accepted = true;
                }
            }
            output.writeByte(accepted ? 1 : 0);
            output.flush();
        }
    }

    private void handleMailbox(SSLSocket socket, DataInputStream input, byte[] identity, byte[] target)
            throws IOException {
        DataOutputStream output = new DataOutputStream(socket.getOutputStream());
        int operation = input.readUnsignedByte();
        boolean noTarget = Arrays.equals(target, new byte[32]);
        if (operation == 1 && !noTarget) {
            byte[] id = new byte[16];
            input.readFully(id);
            int length = input.readUnsignedShort();
            if (length < MailboxStore.MIN_CIPHERTEXT || length > MailboxStore.MAX_CIPHERTEXT) {
                throw new IOException("Invalid mailbox ciphertext length");
            }
            byte[] ciphertext = new byte[length];
            input.readFully(ciphertext);
            if (!reserveTraffic(length + 128)) {
                output.writeByte(4);
            } else {
                try {
                    mailbox.put(target, identity, id, ciphertext);
                    output.writeByte(1);
                } catch (MailboxStore.QuotaExceeded error) {
                    output.writeByte(2);
                } catch (MailboxStore.IdConflict error) {
                    output.writeByte(3);
                } catch (MailboxStore.SenderNotAllowed error) {
                    output.writeByte(5);
                }
            }
        } else if ((operation == 2 || operation == 5) && noTarget) {
            long afterCreated = -1;
            byte[] afterSender = null;
            byte[] afterId = null;
            if (operation == 5) {
                // The cursor is an ordering key, not a reference to a still-existing record.
                afterCreated = input.readLong();
                afterSender = new byte[32];
                afterId = new byte[16];
                input.readFully(afterSender);
                input.readFully(afterId);
                if (afterCreated < 0) throw new IOException("Invalid mailbox cursor");
                AutoAuth.decode(afterSender);
            }
            java.io.ByteArrayOutputStream response = new java.io.ByteArrayOutputStream();
            DataOutputStream data = new DataOutputStream(response);
            synchronized (mailbox) {
                java.util.List<MailboxStore.Record> records =
                    mailbox.list(identity, 32, afterCreated, afterSender, afterId);
                data.writeByte(records.size());
                for (MailboxStore.Record record : records) {
                    byte[] ciphertext = mailbox.read(record);
                    data.write(record.sender);
                    data.write(record.id);
                    data.writeLong(record.created);
                    data.writeShort(ciphertext.length);
                    data.write(ciphertext);
                }
            }
            data.flush();
            if (!reserveTraffic(response.size() + 128)) {
                output.writeByte(4);
            } else {
                output.writeByte(1);
                output.write(response.toByteArray());
            }
        } else if (operation == 3 && noTarget) {
            byte[] sender = new byte[32];
            byte[] id = new byte[16];
            input.readFully(sender);
            input.readFully(id);
            AutoAuth.decode(sender);
            if (!reserveTraffic(128)) {
                output.writeByte(4);
            } else {
                mailbox.acknowledge(identity, sender, id);
                output.writeByte(1);
            }
        } else if (operation == 4 && noTarget) {
            int count = input.readUnsignedShort();
            if (count > MailboxStore.MAX_CONTACTS) throw new IOException("Too many mailbox contacts");
            java.util.List<byte[]> contacts = new java.util.ArrayList<>(count);
            for (int i = 0; i < count; i++) {
                byte[] contact = new byte[32];
                input.readFully(contact);
                contacts.add(contact);
            }
            if (!reserveTraffic(128 + count * 32)) {
                output.writeByte(4);
            } else {
                try {
                    mailbox.setContacts(identity, contacts);
                    output.writeByte(1);
                } catch (MailboxStore.QuotaExceeded error) {
                    output.writeByte(2);
                }
            }
        } else {
            throw new IOException("Invalid mailbox operation");
        }
        output.flush();
    }

    private void writeTurn(SSLSocket socket, byte[] identity) throws IOException, GeneralSecurityException {
        socket.getOutputStream().write(1);
        writeTurnFields(socket, identity);
        socket.getOutputStream().flush();
    }

    private void writeTurnFields(SSLSocket socket, byte[] identity) throws IOException, GeneralSecurityException {
        String[] credentials = AutoAuth.turnCredentials(turnSecret, identity,
            System.currentTimeMillis() / 1000 + 86400);
        java.io.DataOutputStream output = new java.io.DataOutputStream(socket.getOutputStream());
        output.writeUTF(credentials[0]);
        output.writeUTF(credentials[1]);
    }

    private void releaseAddress(SSLSocket socket) {
        synchronized (addresses) {
            InetAddress address = socket.getInetAddress();
            int count = addresses.get(address);
            if (count == 1) addresses.remove(address);
            else addresses.put(address, count - 1);
        }
    }

    private void copyAndClose(SSLSocket from, SSLSocket to, boolean automatic) {
        try {
            if (!automatic) {
                from.getInputStream().transferTo(to.getOutputStream());
            } else {
                byte[] buffer = new byte[8192];
                long total = 0;
                int count;
                while ((count = from.getInputStream().read(buffer)) != -1) {
                    if (total + count > AUTO_SESSION_BYTES || !reserveTraffic(count)) {
                        throw new IOException("Automatic relay traffic limit reached");
                    }
                    to.getOutputStream().write(buffer, 0, count);
                    total += count;
                }
            }
        } catch (IOException error) {
            System.err.println("Relay stream ended: " + error.getMessage());
        } finally {
            close(from);
            close(to);
        }
    }

    private synchronized boolean reserveTraffic(int bytes) {
        long day = System.currentTimeMillis() / 86400000L;
        if (day != trafficDay) {
            trafficDay = day;
            dailyTraffic = 0;
        }
        if (dailyTraffic + bytes > AUTO_DAILY_BYTES) return false;
        dailyTraffic += bytes;
        return true;
    }

    private static void close(SSLSocket socket) {
        try {
            socket.close();
        } catch (IOException error) {
            System.err.println("Relay close failed: " + error.getMessage());
        }
    }
}
