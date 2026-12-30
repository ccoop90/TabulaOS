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
import java.net.SocketTimeoutException;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.security.KeyStore;
import java.security.MessageDigest;
import java.security.SecureRandom;
import java.util.Arrays;
import java.util.ArrayDeque;
import java.util.HashMap;
import java.util.Map;
import java.util.HashSet;
import java.util.Set;
import java.util.concurrent.ArrayBlockingQueue;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.ScheduledFuture;
import java.util.concurrent.ScheduledThreadPoolExecutor;
import java.util.concurrent.Semaphore;
import java.util.concurrent.TimeUnit;
import jdk.net.ExtendedSocketOptions;

public final class RemusRelay {
    private static final byte[] LEGACY_MAGIC = "TRLY1".getBytes(StandardCharsets.US_ASCII);
    private static final byte[] CONTACT_MAGIC = "TRLY2".getBytes(StandardCharsets.US_ASCII);
    private static final byte[] AUTO_MAGIC = "TRLY3".getBytes(StandardCharsets.US_ASCII);
    private static final byte[] TURN_MAGIC = "TAUT1".getBytes(StandardCharsets.US_ASCII);
    private static final byte[] MAILBOX_MAGIC = "TMBX1".getBytes(StandardCharsets.US_ASCII);
    private static final byte[] CALL_ALERT_MAGIC = "TCAL1".getBytes(StandardCharsets.US_ASCII);
    private static final byte[] INVITATION_MAGIC = "TINV1".getBytes(StandardCharsets.US_ASCII);
    private static final int CAPACITY = 64;
    private static final int PER_ADDRESS = 8;
    private static final int RESERVED_CAPACITY = 4;
    private static final int RESERVED_PER_ADDRESS = 2;
    private static final int PENDING_CAPACITY = 16;
    private static final int PENDING_PER_ADDRESS = 4;
    private static final int AUTH_TIMEOUT_SECONDS = 10;
    private static final long AUTO_SESSION_BYTES = 8L * 1024 * 1024;
    private static final long AUTO_DAILY_BYTES = 2L * 1024 * 1024 * 1024;
    private static final SecureRandom RANDOM = new SecureRandom();
    private static final CallAlert REPLACED_LISTENER = new CallAlert(null, null, null);
    private final Semaphore slots = new Semaphore(CAPACITY);
    private final Semaphore pendingSlots = new Semaphore(PENDING_CAPACITY);
    private final Semaphore sharedListenerSlots;
    private final Semaphore protectedListenerSlots;
    private final Map<String, Waiting> waiting = new HashMap<>();
    private final Map<String, CallWaiter> callWaiters = new HashMap<>();
    private final Map<ByteBuffer, Integer> addresses = new HashMap<>();
    private final Map<ByteBuffer, Integer> pendingAddresses = new HashMap<>();
    private final Map<ByteBuffer, Integer> unapprovedAddresses = new HashMap<>();
    private final ArrayDeque<PendingConnection> pendingConnections = new ArrayDeque<>();
    private final byte[] allowedRoom;
    private final byte[] turnSecret;
    private final MailboxStore mailbox;
    private final InvitationStore invitations;
    private final boolean transientCalls;
    private final Set<String> approvedIdentities;
    private int unapprovedCount;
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
        this(allowedRoom, turnSecret, mailbox, transientCalls, Set.of());
    }

    RemusRelay(byte[] allowedRoom, byte[] turnSecret, MailboxStore mailbox, boolean transientCalls,
            Set<String> approvedIdentities) {
        this(allowedRoom, turnSecret, mailbox, transientCalls, approvedIdentities, null);
    }

    RemusRelay(byte[] allowedRoom, byte[] turnSecret, MailboxStore mailbox, boolean transientCalls,
            Set<String> approvedIdentities, InvitationStore invitations) {
        this.allowedRoom = allowedRoom.clone();
        this.turnSecret = turnSecret == null ? null : turnSecret.clone();
        this.mailbox = mailbox;
        this.invitations = invitations;
        this.transientCalls = transientCalls;
        this.approvedIdentities = Set.copyOf(approvedIdentities);
        this.sharedListenerSlots = new Semaphore(CAPACITY / 2
            - (approvedIdentities.isEmpty() ? 0 : RESERVED_CAPACITY));
        this.protectedListenerSlots = new Semaphore(approvedIdentities.isEmpty() ? 0 : RESERVED_CAPACITY);
    }

    private static final class Waiting {
        final int role;
        final byte[] autoIdentity;
        final CountDownLatch paired = new CountDownLatch(1);
        SSLSocket peer;
        byte[] peerIdentity;
        PendingConnection peerAdmission;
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
        Semaphore permit;
        final ArrayBlockingQueue<CallAlert> alerts = new ArrayBlockingQueue<>(1);

        CallWaiter(byte[] salt, Set<String> tokens) {
            this.salt = salt;
            this.tokens = tokens;
        }
    }

    private final class PendingConnection {
        private final SSLSocket socket;
        private ScheduledFuture<?> deadline;
        private boolean finished;
        private boolean expired;
        private boolean unapproved;

        PendingConnection(SSLSocket socket, ScheduledThreadPoolExecutor deadlines) {
            this.socket = socket;
            deadline = deadlines.schedule(this::expire, AUTH_TIMEOUT_SECONDS, TimeUnit.SECONDS);
        }

        synchronized void authenticate(boolean approved) throws IOException {
            if (expired) throw new IOException("Authentication deadline expired");
            if (!approved && !approvedIdentities.isEmpty()) {
                synchronized (addresses) {
                    ByteBuffer address = source(socket.getInetAddress());
                    int count = unapprovedAddresses.getOrDefault(address, 0);
                    if (unapprovedCount >= CAPACITY - RESERVED_CAPACITY
                            || count >= PER_ADDRESS - RESERVED_PER_ADDRESS) {
                        throw new IOException("Unapproved connection capacity reached");
                    }
                    unapprovedCount++;
                    unapprovedAddresses.put(address, count + 1);
                    unapproved = true;
                }
            }
            finish();
        }

        synchronized void release() {
            if (!unapproved) return;
            unapproved = false;
            synchronized (addresses) {
                ByteBuffer address = source(socket.getInetAddress());
                int count = unapprovedAddresses.get(address);
                if (count == 1) unapprovedAddresses.remove(address);
                else unapprovedAddresses.put(address, count - 1);
                unapprovedCount--;
            }
        }

        synchronized void finish() {
            if (finished) return;
            finished = true;
            deadline.cancel(false);
            synchronized (addresses) {
                ByteBuffer address = source(socket.getInetAddress());
                int count = pendingAddresses.get(address);
                if (count == 1) pendingAddresses.remove(address);
                else pendingAddresses.put(address, count - 1);
                pendingConnections.remove(this);
                addresses.notifyAll();
            }
            pendingSlots.release();
        }

        private synchronized void expire() {
            if (!finished) {
                expired = true;
                close(socket);
            }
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
        String invitationDirectory = System.getenv("REMUS_INVITATION_DIR");
        String invitationWebPort = System.getenv("REMUS_INVITATION_WEB_PORT");
        String invitationApk = System.getenv("REMUS_INVITATION_APK");
        if ((invitationWebPort == null) != (invitationApk == null)
                || (invitationWebPort != null && invitationDirectory == null)) {
            throw new IllegalArgumentException("Invitation website requires an invitation store, port and APK");
        }
        String approvedFile = System.getenv("REMUS_APPROVED_IDENTITIES_FILE");
        Set<String> approved = approvedFile == null ? Set.of() : loadApprovedIdentities(java.nio.file.Path.of(approvedFile));
        try (MailboxStore mailbox = mailboxDirectory == null ? null : new MailboxStore(java.nio.file.Path.of(mailboxDirectory));
             InvitationStore invitations = invitationDirectory == null ? null
                 : new InvitationStore(java.nio.file.Path.of(invitationDirectory));
             SSLServerSocket server = (SSLServerSocket) context.getServerSocketFactory().createServerSocket();
             InvitationWeb website = invitationWebPort == null ? null : new InvitationWeb(context, invitations,
                 System.getenv().getOrDefault("REMUS_INVITATION_WEB_BIND", "127.0.0.1"),
                 Integer.parseInt(invitationWebPort), java.nio.file.Path.of(invitationApk))) {
            server.bind(new InetSocketAddress(args[0], port));
            if (website != null) website.start();
            System.out.println("Remus relay listening on port " + port);
            new RemusRelay(java.util.HexFormat.of().parseHex(room),
                autoSecret == null ? null : autoSecret.getBytes(StandardCharsets.US_ASCII), mailbox,
                "1".equals(System.getenv("REMUS_TRANSIENT_CALL_ALERTS")), approved, invitations).serve(server);
        }
    }

    static Set<String> loadApprovedIdentities(java.nio.file.Path path) throws IOException {
        if (java.nio.file.Files.size(path) > 65536) throw new IOException("Approved identities file is too large");
        Set<String> identities = new HashSet<>();
        for (String line : java.nio.file.Files.readAllLines(path, StandardCharsets.US_ASCII)) {
            String value = line.trim();
            if (value.isEmpty() || value.startsWith("#")) continue;
            if (!value.matches("[0-9a-fA-F]{64}")) throw new IOException("Invalid approved identity");
            byte[] key = java.util.HexFormat.of().parseHex(value);
            AutoAuth.decode(key);
            if (!identities.add(java.util.HexFormat.of().formatHex(key))) {
                throw new IOException("Duplicate approved identity");
            }
        }
        if (identities.isEmpty()) throw new IOException("Approved identities file is empty");
        return Set.copyOf(identities);
    }

    void serve(SSLServerSocket server) throws IOException {
        Thread cleanup = null;
        Thread invitationCleanup = null;
        ScheduledThreadPoolExecutor deadlines = new ScheduledThreadPoolExecutor(1);
        deadlines.setRemoveOnCancelPolicy(true);
        try {
            if (mailbox != null) {
                mailbox.prepareCleanup();
                cleanup = new Thread(mailbox::runCleanup, "remus-mailbox-expiry");
                cleanup.setDaemon(true);
                cleanup.start();
            }
            if (invitations != null) {
                invitations.prepareCleanup();
                invitationCleanup = new Thread(invitations::runCleanup, "remus-invitation-expiry");
                invitationCleanup.setDaemon(true);
                invitationCleanup.start();
            }
            while (!server.isClosed()) {
                SSLSocket socket = (SSLSocket) server.accept();
                boolean addressAllowed;
                try {
                    addressAllowed = admitAddress(source(socket.getInetAddress()));
                } catch (IOException error) {
                    close(socket);
                    throw error;
                }
                if (!addressAllowed) {
                    socket.close();
                    continue;
                }
                boolean admitted;
                try {
                    admitted = acquireWithPendingEviction(slots);
                } catch (IOException error) {
                    close(socket);
                    throw error;
                }
                if (!admitted) {
                    socket.close();
                    continue;
                }
                try {
                    admitted = acquireWithPendingEviction(pendingSlots);
                } catch (IOException error) {
                    slots.release();
                    close(socket);
                    throw error;
                }
                if (!admitted) {
                    slots.release();
                    socket.close();
                    continue;
                }
                synchronized (addresses) {
                    ByteBuffer address = source(socket.getInetAddress());
                    int count = addresses.getOrDefault(address, 0);
                    int pending = pendingAddresses.getOrDefault(address, 0);
                    if (count >= PER_ADDRESS || pending >= PENDING_PER_ADDRESS) {
                        pendingSlots.release();
                        slots.release();
                        socket.close();
                        continue;
                    }
                    addresses.put(address, count + 1);
                    pendingAddresses.put(address, pending + 1);
                }
                PendingConnection pending = new PendingConnection(socket, deadlines);
                synchronized (addresses) {
                    pendingConnections.addLast(pending);
                }
                new Thread(() -> handle(socket, pending), "remus-relay-client").start();
            }
        } finally {
            deadlines.shutdown();
            if (cleanup != null) mailbox.stopCleanup();
            if (invitationCleanup != null) invitations.stopCleanup();
        }
    }

    private boolean admitAddress(ByteBuffer address) throws IOException {
        PendingConnection oldest;
        synchronized (addresses) {
            if (addressHasCapacity(address)) return true;
            if (approvedIdentities.isEmpty()) return false;
            oldest = pendingConnections.stream()
                .filter(pending -> source(pending.socket.getInetAddress()).equals(address))
                .findFirst().orElse(null);
        }
        if (oldest == null) return false;
        oldest.expire();
        long deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(1);
        synchronized (addresses) {
            while (!addressHasCapacity(address)) {
                long remaining = deadline - System.nanoTime();
                if (remaining <= 0) return false;
                try {
                    TimeUnit.NANOSECONDS.timedWait(addresses, remaining);
                } catch (InterruptedException error) {
                    Thread.currentThread().interrupt();
                    throw new IOException("Relay admission interrupted", error);
                }
            }
            return true;
        }
    }

    private boolean addressHasCapacity(ByteBuffer address) {
        return addresses.getOrDefault(address, 0) < PER_ADDRESS
            && pendingAddresses.getOrDefault(address, 0) < PENDING_PER_ADDRESS;
    }

    /** What the limits count: IPv4 addresses, and IPv6 networks because one client can use all of a /64. */
    static ByteBuffer source(InetAddress address) {
        byte[] bytes = address.getAddress();
        return ByteBuffer.wrap(bytes, 0, bytes.length == 16 ? 8 : bytes.length);
    }

    /** Notice within two minutes that a client has vanished without closing its connection. */
    private static void keepAlive(SSLSocket socket) throws IOException {
        socket.setKeepAlive(true);
        if (socket.supportedOptions().contains(ExtendedSocketOptions.TCP_KEEPIDLE)) {
            socket.setOption(ExtendedSocketOptions.TCP_KEEPIDLE, 60);
            socket.setOption(ExtendedSocketOptions.TCP_KEEPINTERVAL, 15);
            socket.setOption(ExtendedSocketOptions.TCP_KEEPCOUNT, 4);
        }
    }

    /** Whether an unpaired client is still there. It has nothing to say until it is paired. */
    private static boolean isWaiting(SSLSocket socket) {
        try {
            socket.setSoTimeout(1);
            socket.getInputStream().read();
            return false;
        } catch (SocketTimeoutException expected) {
            return true;
        } catch (IOException error) {
            return false;
        }
    }

    private boolean acquireWithPendingEviction(Semaphore semaphore) throws IOException {
        if (semaphore.tryAcquire()) return true;
        PendingConnection oldest;
        synchronized (addresses) {
            oldest = pendingConnections.peekFirst();
        }
        if (oldest == null) return false;
        oldest.expire();
        try {
            return semaphore.tryAcquire(1, TimeUnit.SECONDS);
        } catch (InterruptedException error) {
            Thread.currentThread().interrupt();
            throw new IOException("Relay admission interrupted", error);
        }
    }

    private void handle(SSLSocket socket, PendingConnection pending) {
        SSLSocket peer = null;
        PendingConnection peerAdmission = null;
        boolean transferred = false;
        try {
            socket.setSoTimeout(10000);
            keepAlive(socket);
            DataInputStream input = new DataInputStream(socket.getInputStream());
            byte[] magic = new byte[LEGACY_MAGIC.length];
            input.readFully(magic);
            boolean automatic = Arrays.equals(magic, AUTO_MAGIC);
            boolean turnOnly = Arrays.equals(magic, TURN_MAGIC);
            boolean mailboxRequest = Arrays.equals(magic, MAILBOX_MAGIC);
            boolean callAlertRequest = Arrays.equals(magic, CALL_ALERT_MAGIC);
            boolean invitationRequest = Arrays.equals(magic, INVITATION_MAGIC);
            byte[] identity = null;
            String roomKey;
            int role;
            if (automatic || turnOnly || mailboxRequest || callAlertRequest || invitationRequest) {
                if (callAlertRequest && !transientCalls) throw new IOException("Call alerts are unavailable");
                if (!mailboxRequest && !callAlertRequest && !invitationRequest && turnSecret == null) {
                    throw new IOException("Automatic enrollment is unavailable");
                }
                if (mailboxRequest && mailbox == null) throw new IOException("Mailbox is unavailable");
                if (invitationRequest && invitations == null) throw new IOException("Invitations are unavailable");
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
                boolean approved = approvedIdentities.contains(java.util.HexFormat.of().formatHex(identity));
                pending.authenticate(approved);
                if (invitationRequest) {
                    handleInvitation(socket, input, identity);
                    return;
                }
                if (mailboxRequest) {
                    handleMailbox(socket, input, identity, target);
                    return;
                }
                if (callAlertRequest) {
                    handleCallAlert(socket, input, identity, target, approved);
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
                pending.authenticate(false);
                roomKey = (contactRouting ? "2:" : "1:")
                    + java.util.Base64.getEncoder().encodeToString(route);
            }
            Waiting entry;
            synchronized (waiting) {
                entry = waiting.get(roomKey);
                if (entry != null && automatic && entry.role == role) {
                    // The same client has connected again, so its earlier connection is of no more use.
                    entry.paired.countDown();
                    entry = null;
                }
                if (entry == null) {
                    entry = new Waiting(role, identity);
                    waiting.put(roomKey, entry);
                } else {
                    if (entry.role == role) throw new IOException("Room role already occupied");
                    waiting.remove(roomKey);
                    entry.peer = socket;
                    entry.peerIdentity = identity;
                    entry.peerAdmission = pending;
                    transferred = true;
                    entry.paired.countDown();
                    return;
                }
            }
            for (int seconds = 1; !entry.paired.await(1, TimeUnit.SECONDS); seconds++) {
                if (seconds == 120 || !isWaiting(socket)) {
                    synchronized (waiting) {
                        if (waiting.remove(roomKey, entry)) throw new IOException("Peer did not connect");
                    }
                }
            }
            peer = entry.peer;
            if (peer == null) throw new IOException("Replaced by a later connection");
            peerAdmission = entry.peerAdmission;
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
            System.err.println(errorSummary("Relay connection failed", error));
        } catch (InterruptedException error) {
            Thread.currentThread().interrupt();
            System.err.println("Relay connection interrupted");
        } finally {
            pending.finish();
            if (!transferred) {
                close(socket);
                pending.release();
                slots.release();
                releaseAddress(socket);
                if (peer != null) {
                    close(peer);
                    peerAdmission.release();
                    slots.release();
                    releaseAddress(peer);
                }
            }
        }
    }

    private void handleCallAlert(SSLSocket socket, DataInputStream input, byte[] identity, byte[] target,
            boolean approved)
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
                CallWaiter previous = callWaiters.get(identityKey);
                if (previous != null && !previous.alerts.offer(REPLACED_LISTENER)) {
                    throw new IOException("Could not replace the previous call listener");
                }
                if (previous != null) {
                    waiter.permit = previous.permit;
                    previous.permit = null;
                } else if (approved && protectedListenerSlots.tryAcquire()) {
                    waiter.permit = protectedListenerSlots;
                } else if (sharedListenerSlots.tryAcquire()) {
                    waiter.permit = sharedListenerSlots;
                } else {
                    throw new IOException("Call listener capacity reached");
                }
                callWaiters.put(identityKey, waiter);
            }
            try {
                output.writeByte(1);
                output.flush();
                CallAlert alert = waiter.alerts.poll(25, TimeUnit.SECONDS);
                if (alert == null || alert == REPLACED_LISTENER) {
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
                    if (waiter.permit != null) {
                        waiter.permit.release();
                        waiter.permit = null;
                    }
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

    private void handleInvitation(SSLSocket socket, DataInputStream input, byte[] identity)
            throws IOException {
        DataOutputStream output = new DataOutputStream(socket.getOutputStream());
        int operation = input.readUnsignedByte();
        if (operation == 1) {
            if (!reserveTraffic(128)) {
                output.writeByte(4);
            } else {
                try {
                    byte[] token = invitations.publish(identity);
                    output.writeByte(1);
                    output.write(token);
                } catch (InvitationStore.QuotaExceeded error) {
                    output.writeByte(2);
                }
            }
        } else if (operation == 2) {
            byte[] token = new byte[32];
            input.readFully(token);
            if (!reserveTraffic(128)) {
                output.writeByte(4);
            } else {
                try {
                    byte[] publisher = invitations.redeem(token);
                    output.writeByte(1);
                    output.write(publisher);
                } catch (InvitationStore.Unavailable error) {
                    output.writeByte(2);
                }
            }
        } else {
            throw new IOException("Invalid invitation operation");
        }
        output.flush();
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
            ByteBuffer address = source(socket.getInetAddress());
            int count = addresses.get(address);
            if (count == 1) addresses.remove(address);
            else addresses.put(address, count - 1);
            addresses.notifyAll();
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
            System.err.println(errorSummary("Relay stream ended", error));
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
            System.err.println(errorSummary("Relay close failed", error));
        }
    }

    static String errorSummary(String operation, Exception error) {
        return operation + " (" + error.getClass().getSimpleName() + ")";
    }
}
