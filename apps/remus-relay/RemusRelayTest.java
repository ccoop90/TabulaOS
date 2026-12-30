import javax.net.ssl.KeyManagerFactory;
import javax.net.ssl.SSLContext;
import javax.net.ssl.SSLParameters;
import javax.net.ssl.SSLServerSocket;
import javax.net.ssl.SSLSocket;
import javax.net.ssl.TrustManagerFactory;
import java.io.InputStream;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.Socket;
import java.nio.file.Files;
import java.nio.file.Path;
import java.security.KeyStore;
import java.security.KeyFactory;
import java.security.KeyPair;
import java.security.KeyPairGenerator;
import java.security.SecureRandom;
import java.security.spec.NamedParameterSpec;
import java.security.spec.XECPublicKeySpec;
import java.security.interfaces.XECPublicKey;
import java.util.Arrays;
import java.util.ArrayList;
import java.util.List;
import java.util.Set;
import java.util.concurrent.TimeUnit;
import javax.crypto.KeyAgreement;
import java.io.DataInputStream;

public final class RemusRelayTest {
    public static void main(String[] args) throws Exception {
        String sensitive = "198.51.100.10 private-error-detail";
        String summary = RemusRelay.errorSummary("Relay connection failed", new java.io.IOException(sensitive));
        if (summary.contains(sensitive) || !summary.contains("IOException")) {
            throw new AssertionError("Relay error summary exposed details or omitted the error type");
        }
        Path directory = Files.createTempDirectory("remus-relay-test");
        Path keystore = directory.resolve("test.p12");
        try {
            Process keytool = new ProcessBuilder(
                Path.of(System.getProperty("java.home"), "bin", "keytool").toString(),
                "-genkeypair", "-alias", "test", "-keyalg", "RSA", "-storetype", "PKCS12",
                "-keystore", keystore.toString(), "-storepass", "testpassword",
                "-keypass", "testpassword", "-dname", "CN=localhost",
                "-ext", "SAN=dns:localhost", "-validity", "1")
                .redirectErrorStream(true).start();
            keytool.getInputStream().transferTo(OutputStreamSink.INSTANCE);
            if (!keytool.waitFor(30, TimeUnit.SECONDS) || keytool.exitValue() != 0) {
                throw new AssertionError("Could not create test certificate");
            }
            KeyStore store = KeyStore.getInstance("PKCS12");
            try (InputStream input = Files.newInputStream(keystore)) {
                store.load(input, "testpassword".toCharArray());
            }
            KeyManagerFactory keys = KeyManagerFactory.getInstance(KeyManagerFactory.getDefaultAlgorithm());
            keys.init(store, "testpassword".toCharArray());
            TrustManagerFactory trust = TrustManagerFactory.getInstance(TrustManagerFactory.getDefaultAlgorithm());
            trust.init(store);
            SSLContext context = SSLContext.getInstance("TLS");
            context.init(keys.getKeyManagers(), trust.getTrustManagers(), null);
            byte[] room = new byte[32];
            new SecureRandom().nextBytes(room);
            byte[] turnSecret = new byte[32];
            new SecureRandom().nextBytes(turnSecret);
            Thread thread;
            try (SSLServerSocket server = (SSLServerSocket) context.getServerSocketFactory()
                    .createServerSocket(0, 50, InetAddress.getByName("127.0.0.1"))) {
                thread = new Thread(() -> {
                    try {
                        new RemusRelay(room, turnSecret).serve(server);
                    } catch (Exception error) {
                        if (!server.isClosed()) throw new RuntimeException(error);
                    }
                });
                thread.start();
                try (SSLSocket disabled = (SSLSocket) context.getSocketFactory()
                        .createSocket("localhost", server.getLocalPort())) {
                    disabled.setSoTimeout(10000);
                    disabled.startHandshake();
                    disabled.getOutputStream().write("TCAL1".getBytes(java.nio.charset.StandardCharsets.US_ASCII));
                    disabled.getOutputStream().flush();
                    if (disabled.getInputStream().read() != -1) {
                        throw new AssertionError("Transient calls were enabled without configuration");
                    }
                }
                byte[] wrongRoom = room.clone();
                wrongRoom[0] ^= 1;
                try (SSLSocket rejected = connect(context, server.getLocalPort(), wrongRoom, 0)) {
                    if (rejected.getInputStream().read() != -1) throw new AssertionError("Wrong room accepted");
                }
                try (SSLSocket first = connect(context, server.getLocalPort(), room, 0);
                     SSLSocket duplicate = connect(context, server.getLocalPort(), room, 0)) {
                    if (duplicate.getInputStream().read() != -1) throw new AssertionError("Duplicate role accepted");
                    try (SSLSocket second = connect(context, server.getLocalPort(), room, 1)) {
                        if (first.getInputStream().read() != 1 || second.getInputStream().read() != 1) {
                            throw new AssertionError("Pairing failed");
                        }
                        byte[] payload = new byte[4096];
                        new SecureRandom().nextBytes(payload);
                        first.getOutputStream().write(payload);
                        first.getOutputStream().flush();
                        if (!Arrays.equals(payload, second.getInputStream().readNBytes(payload.length))) {
                            throw new AssertionError("Forward payload changed");
                        }
                        second.getOutputStream().write(payload);
                        second.getOutputStream().flush();
                        if (!Arrays.equals(payload, first.getInputStream().readNBytes(payload.length))) {
                            throw new AssertionError("Reverse payload changed");
                        }
                    }
                    KeyPairGenerator generator = KeyPairGenerator.getInstance("X25519");
                    KeyPair alice = generator.generateKeyPair();
                    KeyPair bob = generator.generateKeyPair();
                    KeyPair impostor = generator.generateKeyPair();
                    byte[] aliceKey = AutoAuth.encode((XECPublicKey) alice.getPublic());
                    byte[] bobKey = AutoAuth.encode((XECPublicKey) bob.getPublic());
                    try (SSLSocket forged = connectAuto(context, server.getLocalPort(), "TRLY3",
                            aliceKey, bobKey, impostor)) {
                        if (forged.getInputStream().read() != -1) throw new AssertionError("Forged identity accepted");
                    }
                    try (SSLSocket autoFirst = connectAuto(context, server.getLocalPort(), "TRLY3", aliceKey, bobKey, alice);
                         SSLSocket autoSecond = connectAuto(context, server.getLocalPort(), "TRLY3", bobKey, aliceKey, bob)) {
                        assertTurn(autoFirst, turnSecret, aliceKey);
                        assertTurn(autoSecond, turnSecret, bobKey);
                        autoFirst.getOutputStream().write(87);
                        autoFirst.getOutputStream().flush();
                        if (autoSecond.getInputStream().read() != 87) throw new AssertionError("Automatic route failed");
                    }
                    try (SSLSocket refresh = connectAuto(context, server.getLocalPort(), "TAUT1",
                            aliceKey, new byte[32], alice)) {
                        assertTurn(refresh, turnSecret, aliceKey);
                    }
                    byte[] routeA = new byte[32];
                    byte[] routeB = new byte[32];
                    Arrays.fill(routeA, (byte) 1);
                    Arrays.fill(routeB, (byte) 2);
                    try (SSLSocket a0 = connectContact(context, server.getLocalPort(), room, routeA, 0);
                         SSLSocket b1 = connectContact(context, server.getLocalPort(), room, routeB, 1);
                         SSLSocket a1 = connectContact(context, server.getLocalPort(), room, routeA, 1);
                         SSLSocket b0 = connectContact(context, server.getLocalPort(), room, routeB, 0)) {
                        if (a0.getInputStream().read() != 1 || a1.getInputStream().read() != 1
                                || b0.getInputStream().read() != 1 || b1.getInputStream().read() != 1) {
                            throw new AssertionError("Contact routes did not pair");
                        }
                        a0.getOutputStream().write(42);
                        a0.getOutputStream().flush();
                        b0.getOutputStream().write(43);
                        b0.getOutputStream().flush();
                        if (a1.getInputStream().read() != 42 || b1.getInputStream().read() != 43) {
                            throw new AssertionError("Contact routes crossed");
                        }
                    }
                }
            }
            thread.join(5000);
            if (thread.isAlive()) throw new AssertionError("Server did not stop");
            testWaiting(context, room, turnSecret);
            testSources();
            testMailbox(context, directory, room, turnSecret);
            testTransientCalls(context, room, turnSecret);
            testConnectionCapacity(context, room, turnSecret);
            testTransientCapacity(context, room, turnSecret);
            testApprovedIdentityFile(directory);
            testReservedCapacity(context, room, turnSecret);
            testReservedListenerCapacity(context, room, turnSecret);
            System.out.println("PASS: relay authentication, pairing, waiting, TURN, mailbox, transient calls and capacity");
        } finally {
            Files.deleteIfExists(keystore);
            Files.deleteIfExists(directory);
        }
    }

    private static void testWaiting(SSLContext context, byte[] room, byte[] turnSecret) throws Exception {
        KeyPairGenerator generator = KeyPairGenerator.getInstance("X25519");
        KeyPair alice = generator.generateKeyPair();
        KeyPair bob = generator.generateKeyPair();
        byte[] aliceKey = AutoAuth.encode((XECPublicKey) alice.getPublic());
        byte[] bobKey = AutoAuth.encode((XECPublicKey) bob.getPublic());
        Thread serverThread;
        try (SSLServerSocket server = (SSLServerSocket) context.getServerSocketFactory()
                .createServerSocket(0, 50, InetAddress.getByName("127.0.0.1"))) {
            serverThread = new Thread(() -> {
                try {
                    new RemusRelay(room, turnSecret).serve(server);
                } catch (Exception error) {
                    if (!server.isClosed()) throw new RuntimeException(error);
                }
            });
            serverThread.start();
            int port = server.getLocalPort();
            try (SSLSocket vanished = connectAuto(context, port, "TRLY3", aliceKey, bobKey, alice);
                 SSLSocket again = connectAuto(context, port, "TRLY3", aliceKey, bobKey, alice)) {
                if (vanished.getInputStream().read() != -1) {
                    throw new AssertionError("A client that connected again was not replaced");
                }
                try (SSLSocket peer = connectAuto(context, port, "TRLY3", bobKey, aliceKey, bob)) {
                    assertTurn(again, turnSecret, aliceKey);
                    assertTurn(peer, turnSecret, bobKey);
                    assertKeepalive(peer);
                }
            }
            connectAuto(context, port, "TRLY3", aliceKey, bobKey, alice).close();
            Thread.sleep(1500);
            try (SSLSocket peer = connectAuto(context, port, "TRLY3", bobKey, aliceKey, bob)) {
                peer.setSoTimeout(1500);
                try {
                    peer.getInputStream().read();
                    throw new AssertionError("Paired with a client that had left");
                } catch (java.net.SocketTimeoutException expected) {
                    // It waits, and must still be able to pair after the relay has looked for it.
                }
                peer.setSoTimeout(10000);
                try (SSLSocket again = connectAuto(context, port, "TRLY3", aliceKey, bobKey, alice)) {
                    assertTurn(again, turnSecret, aliceKey);
                    assertTurn(peer, turnSecret, bobKey);
                    again.getOutputStream().write(42);
                    peer.getOutputStream().write(43);
                    if (peer.getInputStream().read() != 42 || again.getInputStream().read() != 43) {
                        throw new AssertionError("Route failed after waiting");
                    }
                }
            }
        }
        serverThread.join(5000);
        if (serverThread.isAlive()) throw new AssertionError("Waiting test server did not stop");
    }

    /** Linux lists what a connection waits for: "02" and the time until then, in hundredths of a second. */
    private static void assertKeepalive(SSLSocket client) throws Exception {
        if (!Files.exists(Path.of("/proc/net/tcp6"))) return;
        List<String> connections = new ArrayList<>(Files.readAllLines(Path.of("/proc/net/tcp")));
        connections.addAll(Files.readAllLines(Path.of("/proc/net/tcp6")));
        for (String connection : connections) {
            String[] fields = connection.trim().split("\\s+");
            if (fields[1].endsWith(String.format(":%04X", client.getPort()))
                    && fields[2].endsWith(String.format(":%04X", client.getLocalPort()))
                    && fields[5].startsWith("02:") && Long.parseLong(fields[5].substring(3), 16) <= 6000) {
                return;
            }
        }
        throw new AssertionError("The relay does not notice vanished clients");
    }

    private static void testSources() throws Exception {
        var network = RemusRelay.source(InetAddress.getByName("2001:db8:1:2::1"));
        if (!network.equals(RemusRelay.source(InetAddress.getByName("2001:db8:1:2:3:4:5:6")))
                || network.equals(RemusRelay.source(InetAddress.getByName("2001:db8:1:3::1")))
                || RemusRelay.source(InetAddress.getByName("192.0.2.1"))
                    .equals(RemusRelay.source(InetAddress.getByName("192.0.2.2")))) {
            throw new AssertionError("Limits do not count IPv4 addresses and IPv6 networks");
        }
    }

    private static void testApprovedIdentityFile(Path directory) throws Exception {
        Path file = directory.resolve("approved-identities.txt");
        KeyPair identity = KeyPairGenerator.getInstance("X25519").generateKeyPair();
        String key = java.util.HexFormat.of().formatHex(AutoAuth.encode((XECPublicKey) identity.getPublic()));
        try {
            Files.writeString(file, "# test identities\n" + key.toUpperCase(java.util.Locale.ROOT) + "\n");
            if (!RemusRelay.loadApprovedIdentities(file).equals(Set.of(key))) {
                throw new AssertionError("Approved identities were not loaded");
            }
            Files.writeString(file, key + "\n" + key + "\n");
            try {
                RemusRelay.loadApprovedIdentities(file);
                throw new AssertionError("Duplicate approved identities were accepted");
            } catch (java.io.IOException expected) {
                // Invalid configuration must fail rather than silently disable reservations.
            }
        } finally {
            Files.deleteIfExists(file);
        }
    }

    private static void testReservedListenerCapacity(SSLContext context, byte[] room, byte[] turnSecret)
            throws Exception {
        KeyPairGenerator generator = KeyPairGenerator.getInstance("X25519");
        List<KeyPair> approved = new ArrayList<>();
        java.util.Set<String> approvedKeys = new java.util.HashSet<>();
        for (int i = 0; i < 5; i++) {
            KeyPair identity = generator.generateKeyPair();
            approved.add(identity);
            approvedKeys.add(java.util.HexFormat.of().formatHex(AutoAuth.encode((XECPublicKey) identity.getPublic())));
        }
        List<SSLSocket> listeners = new ArrayList<>();
        Thread serverThread;
        try (SSLServerSocket server = (SSLServerSocket) context.getServerSocketFactory()
                .createServerSocket(0, 50, InetAddress.getByName("127.0.0.1"))) {
            serverThread = new Thread(() -> {
                try {
                    new RemusRelay(room, turnSecret, null, true, approvedKeys).serve(server);
                } catch (Exception error) {
                    if (!server.isClosed()) throw new RuntimeException(error);
                }
            });
            serverThread.start();
            int port = server.getLocalPort();
            try {
                for (int i = 0; i < 28; i++) {
                    SSLSocket listener = openCallListener(context, port, generator.generateKeyPair(),
                        "127.0.0." + (2 + i / 6));
                    listeners.add(listener);
                    if (listener.getInputStream().read() != 1) throw new AssertionError("Open listener rejected");
                }
                assertListenerRejected(context, port, generator.generateKeyPair(), "127.0.0.20");
                try (SSLSocket first = openCallListener(context, port, approved.get(0), "127.0.0.21");
                     SSLSocket second = openCallListener(context, port, approved.get(1), "127.0.0.22");
                     SSLSocket third = openCallListener(context, port, approved.get(2), "127.0.0.23");
                     SSLSocket fourth = openCallListener(context, port, approved.get(3), "127.0.0.24")) {
                    if (first.getInputStream().read() != 1) throw new AssertionError("Protected listener rejected");
                    if (second.getInputStream().read() != 1 || third.getInputStream().read() != 1
                            || fourth.getInputStream().read() != 1) {
                        throw new AssertionError("Protected listener rejected");
                    }
                    assertListenerRejected(context, port, approved.get(4), "127.0.0.25");
                    try (SSLSocket replacement = openCallListener(context, port, approved.get(0), "127.0.0.26")) {
                        if (replacement.getInputStream().read() != 1 || first.getInputStream().read() != 0) {
                            throw new AssertionError("Protected listener replacement failed");
                        }
                        second.setSoTimeout(35000);
                        if (second.getInputStream().read() != 0) {
                            throw new AssertionError("Protected listener did not expire");
                        }
                        try (SSLSocket recovered = openCallListener(context, port, approved.get(4), "127.0.0.27")) {
                            if (recovered.getInputStream().read() != 1) {
                                throw new AssertionError("Protected listener capacity did not recover");
                            }
                        }
                    }
                }
            } finally {
                for (SSLSocket listener : listeners) listener.close();
            }
        }
        serverThread.join(5000);
        if (serverThread.isAlive()) throw new AssertionError("Protected listener server did not stop");
    }

    private static void assertListenerRejected(SSLContext context, int port, KeyPair identity, String source)
            throws Exception {
        try (SSLSocket rejected = openCallListener(context, port, identity, source)) {
            if (rejected.getInputStream().read() != -1) {
                throw new AssertionError("Unapproved listener consumed protected capacity");
            }
        } catch (java.net.SocketTimeoutException error) {
            throw new AssertionError("Listener rejection timed out", error);
        } catch (java.io.IOException expected) {
            // The relay can close while the rejected registration is being written.
        }
    }

    private static void testReservedCapacity(SSLContext context, byte[] room, byte[] turnSecret)
            throws Exception {
        KeyPairGenerator generator = KeyPairGenerator.getInstance("X25519");
        KeyPair approved1 = generator.generateKeyPair();
        KeyPair approved2 = generator.generateKeyPair();
        String approvedKey1 = java.util.HexFormat.of().formatHex(AutoAuth.encode((XECPublicKey) approved1.getPublic()));
        String approvedKey2 = java.util.HexFormat.of().formatHex(AutoAuth.encode((XECPublicKey) approved2.getPublic()));
        List<SSLSocket> sockets = new ArrayList<>();
        List<Socket> pending = new ArrayList<>();
        Thread serverThread;
        try (SSLServerSocket server = (SSLServerSocket) context.getServerSocketFactory().createServerSocket()) {
            server.bind(new InetSocketAddress(InetAddress.getByName("127.0.0.1"), 0));
            serverThread = new Thread(() -> {
                try {
                    new RemusRelay(room, turnSecret, null, true, Set.of(approvedKey1, approvedKey2)).serve(server);
                } catch (Exception error) {
                    if (!server.isClosed()) throw new RuntimeException(error);
                }
            });
            serverThread.start();
            int port = server.getLocalPort();
            try {
                for (int i = 0; i < 16; i++) {
                    KeyPair first = generator.generateKeyPair();
                    KeyPair second = generator.generateKeyPair();
                    byte[] firstKey = AutoAuth.encode((XECPublicKey) first.getPublic());
                    byte[] secondKey = AutoAuth.encode((XECPublicKey) second.getPublic());
                    SSLSocket a = connectAuto(context, port, "TRLY3", firstKey, secondKey, first,
                        "127.0.0." + (40 + i));
                    sockets.add(a);
                    SSLSocket b = connectAuto(context, port, "TRLY3", secondKey, firstKey, second,
                        "127.0.0." + (40 + i));
                    sockets.add(b);
                    assertTurn(a, turnSecret, firstKey);
                    assertTurn(b, turnSecret, secondKey);
                }
                for (int i = 0; i < 28; i++) {
                    SSLSocket socket = openCallListener(context, port, generator.generateKeyPair(),
                        "127.0.0." + (2 + i / 6));
                    sockets.add(socket);
                    if (socket.getInputStream().read() != 1) throw new AssertionError("Open listener rejected");
                }
                KeyPair unapproved = generator.generateKeyPair();
                byte[] unapprovedKey = AutoAuth.encode((XECPublicKey) unapproved.getPublic());
                try (SSLSocket turn = connectAuto(context, port, "TAUT1", unapprovedKey, new byte[32],
                        unapproved, "127.0.0.71")) {
                    if (turn.getInputStream().read() != -1) {
                        throw new AssertionError("Unapproved connection consumed reserved capacity");
                    }
                }
                for (int i = 0; i < 2; i++) {
                    Socket socket = new Socket();
                    pending.add(socket);
                    socket.bind(new InetSocketAddress(InetAddress.getByName("127.0.0.2"), 0));
                    socket.connect(new InetSocketAddress(InetAddress.getByName("127.0.0.1"), port));
                }
                try (SSLSocket approved = openCallListener(context, port, approved1, "127.0.0.2")) {
                    if (approved.getInputStream().read() != 1) {
                        throw new AssertionError("Approved listener could not use reserved capacity");
                    }
                    try (SSLSocket second = openCallListener(context, port, approved2, "127.0.0.2")) {
                        if (second.getInputStream().read() != 1) {
                            throw new AssertionError("Second approved listener could not use reserved capacity");
                        }
                        try (SSLSocket forged = connectAuto(context, port, "TCAL1",
                                AutoAuth.encode((XECPublicKey) approved1.getPublic()), new byte[32],
                                generator.generateKeyPair(), "127.0.0.70")) {
                            if (forged.getInputStream().read() != -1) {
                                throw new AssertionError("Forged approved identity was accepted");
                            }
                        }
                    }
                }
                try (SSLSocket rejected = openCallListener(context, port, generator.generateKeyPair(),
                        "127.0.0.71")) {
                    if (rejected.getInputStream().read() != -1) {
                        throw new AssertionError("Unapproved listener consumed reserved capacity");
                    }
                } catch (java.net.SocketTimeoutException error) {
                    throw new AssertionError("Unapproved listener rejection timed out", error);
                } catch (java.io.IOException expected) {
                    // The relay may close while the rejected client is still writing its registration.
                }
            } finally {
                for (Socket socket : pending) socket.close();
                for (SSLSocket socket : sockets) socket.close();
            }
        }
        serverThread.join(5000);
        if (serverThread.isAlive()) throw new AssertionError("Reserved capacity server did not stop");
    }

    private static void testConnectionCapacity(SSLContext context, byte[] room, byte[] turnSecret)
            throws Exception {
        List<Socket> connections = new ArrayList<>();
        Thread serverThread;
        try (SSLServerSocket server = (SSLServerSocket) context.getServerSocketFactory().createServerSocket()) {
            server.bind(new InetSocketAddress(InetAddress.getByName("127.0.0.1"), 0));
            serverThread = new Thread(() -> {
                try {
                    new RemusRelay(room, turnSecret, null, true).serve(server);
                } catch (Exception error) {
                    if (!server.isClosed()) throw new RuntimeException(error);
                }
            });
            serverThread.start();
            int port = server.getLocalPort();
            KeyPairGenerator generator = KeyPairGenerator.getInstance("X25519");
            KeyPair alice = generator.generateKeyPair();
            KeyPair bob = generator.generateKeyPair();
            byte[] aliceKey = AutoAuth.encode((XECPublicKey) alice.getPublic());
            byte[] bobKey = AutoAuth.encode((XECPublicKey) bob.getPublic());
            try (SSLSocket first = connectAuto(context, port, "TRLY3", aliceKey, bobKey, alice);
                 SSLSocket second = connectAuto(context, port, "TRLY3", bobKey, aliceKey, bob)) {
                assertTurn(first, turnSecret, aliceKey);
                assertTurn(second, turnSecret, bobKey);
                for (int i = 0; i < 64; i++) {
                    Socket socket = new Socket();
                    connections.add(socket);
                    socket.bind(new InetSocketAddress(InetAddress.getByName("127.0.0." + (10 + i / 4)), 0));
                    socket.connect(new InetSocketAddress(InetAddress.getByName("127.0.0.1"), port));
                    if (i == 3) assertConnectionRejected(context, port, "127.0.0.10");
                }
                try (SSLSocket slow = openBoundTls(context, port, "127.0.0.30")) {
                    slow.getOutputStream().write('T');
                    slow.getOutputStream().flush();
                    KeyPair identity = generator.generateKeyPair();
                    byte[] key = AutoAuth.encode((XECPublicKey) identity.getPublic());
                    try (SSLSocket turn = connectAuto(context, port, "TAUT1", key, new byte[32],
                            identity, "127.0.0.31")) {
                        assertTurn(turn, turnSecret, key);
                    }
                    first.getOutputStream().write(42);
                    first.getOutputStream().flush();
                    if (second.getInputStream().read() != 42) {
                        throw new AssertionError("Pending connections interrupted an established route");
                    }
                    for (byte next : new byte[] {'C', 'A', 'L'}) {
                        Thread.sleep(2000);
                        slow.getOutputStream().write(next);
                        slow.getOutputStream().flush();
                    }
                    slow.setSoTimeout(7000);
                    if (slow.getInputStream().read() != -1) {
                        throw new AssertionError("Slow unauthenticated connection remained open");
                    }
                    try (SSLSocket turn = connectAuto(context, port, "TAUT1", key, new byte[32],
                            identity, "127.0.0.31")) {
                        assertTurn(turn, turnSecret, key);
                    }
                }
            } finally {
                for (Socket connection : connections) connection.close();
            }
        }
        serverThread.join(5000);
        if (serverThread.isAlive()) throw new AssertionError("Connection capacity server did not stop");
    }

    private static void testTransientCapacity(SSLContext context, byte[] room, byte[] turnSecret)
            throws Exception {
        KeyPairGenerator generator = KeyPairGenerator.getInstance("X25519");
        List<KeyPair> identities = new ArrayList<>();
        for (int i = 0; i < 33; i++) identities.add(generator.generateKeyPair());
        List<SSLSocket> listeners = new ArrayList<>();
        Thread serverThread;
        try (SSLServerSocket server = (SSLServerSocket) context.getServerSocketFactory().createServerSocket()) {
            server.bind(new InetSocketAddress(InetAddress.getByName("127.0.0.1"), 0));
            serverThread = new Thread(() -> {
                try {
                    new RemusRelay(room, turnSecret, null, true).serve(server);
                } catch (Exception error) {
                    if (!server.isClosed()) throw new RuntimeException(error);
                }
            });
            serverThread.start();
            int port = server.getLocalPort();
            try {
                for (int i = 0; i < 32; i++) {
                    SSLSocket listener = openCallListener(context, port, identities.get(i),
                        "127.0.0." + (2 + i / 8));
                    listeners.add(listener);
                    if (listener.getInputStream().read() != 1) {
                        throw new AssertionError("Listener " + i + " was not admitted");
                    }
                }
                try (SSLSocket full = openCallListener(context, port, identities.get(32), "127.0.0.6")) {
                    if (full.getInputStream().read() != -1) {
                        throw new AssertionError("Listener admitted beyond capacity");
                    }
                }
                assertConnectionRejected(context, port, "127.0.0.2");
                KeyPair spare = identities.get(32);
                byte[] spareKey = AutoAuth.encode((XECPublicKey) spare.getPublic());
                try (SSLSocket turn = connectAuto(context, port, "TAUT1", spareKey, new byte[32],
                        spare, "127.0.0.6")) {
                    assertTurn(turn, turnSecret, spareKey);
                }
                try (SSLSocket replacement = openCallListener(context, port, identities.get(0), "127.0.0.7")) {
                    if (replacement.getInputStream().read() != 1
                            || listeners.get(0).getInputStream().read() != 0) {
                        throw new AssertionError("Existing listener was not replaced at capacity");
                    }
                }
                listeners.get(1).setSoTimeout(35000);
                if (listeners.get(1).getInputStream().read() != 0) {
                    throw new AssertionError("Listener did not expire");
                }
                try (SSLSocket recovered = openCallListener(context, port, spare, "127.0.0.8")) {
                    if (recovered.getInputStream().read() != 1) {
                        throw new AssertionError("Listener capacity did not recover after expiry");
                    }
                }
            } finally {
                for (SSLSocket listener : listeners) listener.close();
            }
        }
        serverThread.join(5000);
        if (serverThread.isAlive()) throw new AssertionError("Capacity test server did not stop");
    }

    private static SSLSocket openCallListener(SSLContext context, int port, KeyPair identity, String source)
            throws Exception {
        byte[] key = AutoAuth.encode((XECPublicKey) identity.getPublic());
        SSLSocket socket = connectAuto(context, port, "TCAL1", key, new byte[32], identity, source);
        java.io.DataOutputStream output = new java.io.DataOutputStream(socket.getOutputStream());
        output.write(new byte[32]);
        output.writeShort(0);
        output.flush();
        return socket;
    }

    private static void assertConnectionRejected(SSLContext context, int port, String source) throws Exception {
        try (Socket raw = new Socket()) {
            raw.bind(new InetSocketAddress(InetAddress.getByName(source), 0));
            raw.connect(new InetSocketAddress(InetAddress.getByName("127.0.0.1"), port));
            try (SSLSocket socket = (SSLSocket) context.getSocketFactory().createSocket(raw, "localhost", port, true)) {
                socket.setSoTimeout(10000);
                try {
                    socket.startHandshake();
                } catch (java.net.SocketTimeoutException error) {
                    throw new AssertionError("Connection rejection timed out", error);
                } catch (java.io.IOException expected) {
                    return;
                }
                throw new AssertionError("Connection admitted beyond capacity");
            }
        }
    }

    private static SSLSocket openBoundTls(SSLContext context, int port, String source) throws Exception {
        Socket raw = new Socket();
        try {
            raw.bind(new InetSocketAddress(InetAddress.getByName(source), 0));
            raw.connect(new InetSocketAddress(InetAddress.getByName("127.0.0.1"), port));
            SSLSocket socket = (SSLSocket) context.getSocketFactory().createSocket(raw, "localhost", port, true);
            socket.setSoTimeout(10000);
            socket.startHandshake();
            return socket;
        } catch (Exception error) {
            raw.close();
            throw error;
        }
    }

    private static void testTransientCalls(SSLContext context, byte[] room, byte[] turnSecret) throws Exception {
        KeyPairGenerator generator = KeyPairGenerator.getInstance("X25519");
        KeyPair alice = generator.generateKeyPair();
        KeyPair bob = generator.generateKeyPair();
        KeyPair stranger = generator.generateKeyPair();
        byte[] aliceKey = AutoAuth.encode((XECPublicKey) alice.getPublic());
        byte[] bobKey = AutoAuth.encode((XECPublicKey) bob.getPublic());
        byte[] strangerKey = AutoAuth.encode((XECPublicKey) stranger.getPublic());
        byte[] id = new byte[16];
        byte[] ciphertext = new byte[127];
        new SecureRandom().nextBytes(id);
        new SecureRandom().nextBytes(ciphertext);
        Thread serverThread;
        try (SSLServerSocket server = (SSLServerSocket) context.getServerSocketFactory()
                .createServerSocket(0, 50, InetAddress.getByName("127.0.0.1"))) {
            serverThread = new Thread(() -> {
                try {
                    new RemusRelay(room, turnSecret, null, true).serve(server);
                } catch (Exception error) {
                    if (!server.isClosed()) throw new RuntimeException(error);
                }
            });
            serverThread.start();
            int port = server.getLocalPort();
            sendCallAlert(context, port, aliceKey, bobKey, alice, id, ciphertext, 0);
            try (SSLSocket forged = connectAuto(context, port, "TCAL1", aliceKey, bobKey, stranger)) {
                if (forged.getInputStream().read() != -1) throw new AssertionError("Forged call identity accepted");
            }
            byte[] previousSalt = new byte[32];
            new SecureRandom().nextBytes(previousSalt);
            try (SSLSocket listening = connectAuto(context, port, "TCAL1", bobKey, new byte[32], bob)) {
                java.io.DataOutputStream output = new java.io.DataOutputStream(listening.getOutputStream());
                output.write(previousSalt);
                output.writeShort(1);
                output.write(callToken(bob, aliceKey, aliceKey, bobKey, previousSalt));
                output.flush();
                DataInputStream input = new DataInputStream(listening.getInputStream());
                if (input.readUnsignedByte() != 1) throw new AssertionError("Call listener did not register");
                sendCallAlert(context, port, strangerKey, bobKey, stranger, id, ciphertext, 0);
                sendCallAlert(context, port, aliceKey, bobKey, alice, id, ciphertext, 1);
                if (input.readUnsignedByte() != 1 || !Arrays.equals(input.readNBytes(32), aliceKey)
                        || !Arrays.equals(input.readNBytes(16), id)
                        || input.readUnsignedShort() != ciphertext.length
                        || !Arrays.equals(input.readNBytes(ciphertext.length), ciphertext)) {
                    throw new AssertionError("Transient call alert was changed");
                }
            }
            sendCallAlert(context, port, aliceKey, bobKey, alice, id, ciphertext, 0);
            try (SSLSocket listening = connectAuto(context, port, "TCAL1", bobKey, new byte[32], bob)) {
                byte[] salt = previousSalt.clone();
                salt[0] ^= 1;
                java.io.DataOutputStream output = new java.io.DataOutputStream(listening.getOutputStream());
                output.write(salt);
                output.writeShort(1);
                output.write(callToken(bob, aliceKey, aliceKey, bobKey, salt));
                output.flush();
                DataInputStream input = new DataInputStream(listening.getInputStream());
                if (input.readUnsignedByte() != 1) throw new AssertionError("Second listener did not register");
                try (SSLSocket replay = connectAuto(context, port, "TCAL1", aliceKey, bobKey, alice)) {
                    DataInputStream response = new DataInputStream(replay.getInputStream());
                    response.readNBytes(32);
                    java.io.DataOutputStream request = new java.io.DataOutputStream(replay.getOutputStream());
                    request.write(callToken(alice, bobKey, aliceKey, bobKey, previousSalt));
                    request.write(id);
                    request.writeShort(ciphertext.length);
                    request.write(ciphertext);
                    request.flush();
                    if (response.readUnsignedByte() != 0) throw new AssertionError("Old call token was accepted");
                }
                sendCallAlert(context, port, aliceKey, bobKey, alice, id, ciphertext, 1);
                if (input.readUnsignedByte() != 1) throw new AssertionError("Fresh call token was rejected");
            }
        }
        serverThread.join(5000);
        if (serverThread.isAlive()) throw new AssertionError("Call alert server did not stop");
    }

    private static void sendCallAlert(SSLContext context, int port, byte[] sender, byte[] recipient,
            KeyPair signer, byte[] id, byte[] ciphertext, int expected) throws Exception {
        try (SSLSocket socket = connectAuto(context, port, "TCAL1", sender, recipient, signer)) {
            byte[] salt = new DataInputStream(socket.getInputStream()).readNBytes(32);
            if (salt.length != 32) throw new AssertionError("Missing call alert salt");
            java.io.DataOutputStream output = new java.io.DataOutputStream(socket.getOutputStream());
            output.write(callToken(signer, recipient, sender, recipient, salt));
            output.write(id);
            output.writeShort(ciphertext.length);
            output.write(ciphertext);
            output.flush();
            if (socket.getInputStream().read() != expected) throw new AssertionError("Call alert routing failed");
        }
    }

    private static byte[] callToken(KeyPair identity, byte[] peer, byte[] sender, byte[] recipient, byte[] salt)
            throws Exception {
        KeyAgreement agreement = KeyAgreement.getInstance("X25519");
        agreement.init(identity.getPrivate());
        agreement.doPhase(KeyFactory.getInstance("X25519").generatePublic(
            new XECPublicKeySpec(NamedParameterSpec.X25519, AutoAuth.decode(peer))), true);
        byte[] shared = agreement.generateSecret();
        try {
            javax.crypto.Mac mac = javax.crypto.Mac.getInstance("HmacSHA256");
            mac.init(new javax.crypto.spec.SecretKeySpec(shared, "HmacSHA256"));
            mac.update("tabula-remus-transient-call-token-v1".getBytes(java.nio.charset.StandardCharsets.US_ASCII));
            mac.update(salt);
            mac.update(sender);
            return mac.doFinal(recipient);
        } finally {
            Arrays.fill(shared, (byte) 0);
        }
    }

    private static void testMailbox(SSLContext context, Path directory, byte[] room, byte[] turnSecret)
            throws Exception {
        Path mailboxDirectory = directory.resolve("mailbox");
        KeyPairGenerator generator = KeyPairGenerator.getInstance("X25519");
        KeyPair alice = generator.generateKeyPair();
        KeyPair bob = generator.generateKeyPair();
        KeyPair impostor = generator.generateKeyPair();
        byte[] aliceKey = AutoAuth.encode((XECPublicKey) alice.getPublic());
        byte[] bobKey = AutoAuth.encode((XECPublicKey) bob.getPublic());
        byte[] id = new byte[16];
        id[0] = 4;
        byte[] ciphertext = new byte[160];
        new SecureRandom().nextBytes(ciphertext);
        Thread serverThread;
        try {
        try (MailboxStore mailbox = new MailboxStore(mailboxDirectory);
             SSLServerSocket server = (SSLServerSocket) context.getServerSocketFactory()
                 .createServerSocket(0, 50, InetAddress.getByName("127.0.0.1"))) {
            serverThread = new Thread(() -> {
                try {
                    new RemusRelay(room, turnSecret, mailbox).serve(server);
                } catch (Exception error) {
                    if (!server.isClosed()) throw new RuntimeException(error);
                }
            });
            serverThread.start();
            int port = server.getLocalPort();
            try (SSLSocket forged = connectAuto(context, port, "TMBX1", aliceKey, bobKey, impostor)) {
                if (forged.getInputStream().read() != -1) throw new AssertionError("Forged mailbox identity accepted");
            }
            sendMailbox(context, port, aliceKey, bobKey, alice, id, ciphertext, 5);
            try (SSLSocket register = connectAuto(context, port, "TMBX1", bobKey, new byte[32], bob)) {
                java.io.DataOutputStream output = new java.io.DataOutputStream(register.getOutputStream());
                output.writeByte(4);
                output.writeShort(1);
                output.write(aliceKey);
                output.flush();
                if (register.getInputStream().read() != 1) throw new AssertionError("Mailbox registration failed");
            }
            sendMailbox(context, port, aliceKey, bobKey, alice, id, ciphertext, 1);
            sendMailbox(context, port, aliceKey, bobKey, alice, id, ciphertext, 1);
            byte[] changed = ciphertext.clone();
            changed[0] ^= 1;
            sendMailbox(context, port, aliceKey, bobKey, alice, id, changed, 3);
            if (mailboxCount(context, port, aliceKey, alice) != 0) {
                throw new AssertionError("Sender read recipient mailbox");
            }
            long firstCreated;
            try (SSLSocket receiver = connectAuto(context, port, "TMBX1", bobKey, new byte[32], bob)) {
                receiver.getOutputStream().write(2);
                receiver.getOutputStream().flush();
                DataInputStream input = new DataInputStream(receiver.getInputStream());
                if (input.readUnsignedByte() != 1 || input.readUnsignedByte() != 1
                        || !Arrays.equals(input.readNBytes(32), aliceKey)
                        || !Arrays.equals(input.readNBytes(16), id)) {
                    throw new AssertionError("Mailbox record identity changed");
                }
                firstCreated = input.readLong();
                int length = input.readUnsignedShort();
                if (firstCreated <= 0 || length != ciphertext.length
                        || !Arrays.equals(input.readNBytes(length), ciphertext)) {
                    throw new AssertionError("Mailbox record contents changed");
                }
            }
            byte[] nextId = id.clone();
            nextId[0]++;
            sendMailbox(context, port, aliceKey, bobKey, alice, nextId, ciphertext, 1);
            try (SSLSocket receiver = connectAuto(context, port, "TMBX1", bobKey, new byte[32], bob)) {
                receiver.getOutputStream().write(3);
                receiver.getOutputStream().write(aliceKey);
                receiver.getOutputStream().write(id);
                receiver.getOutputStream().flush();
                if (receiver.getInputStream().read() != 1) throw new AssertionError("Mailbox ack failed");
            }
            try (SSLSocket receiver = connectAuto(context, port, "TMBX1", bobKey, new byte[32], bob)) {
                java.io.DataOutputStream output = new java.io.DataOutputStream(receiver.getOutputStream());
                output.writeByte(5);
                output.writeLong(firstCreated);
                output.write(aliceKey);
                output.write(id);
                output.flush();
                DataInputStream input = new DataInputStream(receiver.getInputStream());
                if (input.readUnsignedByte() != 1 || input.readUnsignedByte() != 1
                        || !Arrays.equals(input.readNBytes(32), aliceKey)
                        || !Arrays.equals(input.readNBytes(16), nextId)) {
                    throw new AssertionError("Mailbox cursor fetch failed after acknowledgement");
                }
            }
            try (SSLSocket receiver = connectAuto(context, port, "TMBX1", bobKey, new byte[32], bob)) {
                receiver.getOutputStream().write(3);
                receiver.getOutputStream().write(aliceKey);
                receiver.getOutputStream().write(nextId);
                receiver.getOutputStream().flush();
                if (receiver.getInputStream().read() != 1) throw new AssertionError("Second mailbox ack failed");
            }
            if (mailboxCount(context, port, bobKey, bob) != 0) throw new AssertionError("Mailbox ack did not persist");
        }
        serverThread.join(5000);
        if (serverThread.isAlive()) throw new AssertionError("Mailbox server did not stop");
        } finally {
            if (Files.exists(mailboxDirectory)) {
                try (var files = Files.newDirectoryStream(mailboxDirectory)) {
                    for (Path file : files) Files.delete(file);
                }
                Files.delete(mailboxDirectory);
            }
        }
    }

    private static void sendMailbox(SSLContext context, int port, byte[] sender, byte[] recipient,
            KeyPair signer, byte[] id, byte[] ciphertext, int expected) throws Exception {
        try (SSLSocket socket = connectAuto(context, port, "TMBX1", sender, recipient, signer)) {
            java.io.DataOutputStream output = new java.io.DataOutputStream(socket.getOutputStream());
            output.writeByte(1);
            output.write(id);
            output.writeShort(ciphertext.length);
            output.write(ciphertext);
            output.flush();
            if (socket.getInputStream().read() != expected) throw new AssertionError("Mailbox put failed");
        }
    }

    private static int mailboxCount(SSLContext context, int port, byte[] identity, KeyPair signer)
            throws Exception {
        try (SSLSocket socket = connectAuto(context, port, "TMBX1", identity, new byte[32], signer)) {
            socket.getOutputStream().write(2);
            socket.getOutputStream().flush();
            DataInputStream input = new DataInputStream(socket.getInputStream());
            if (input.readUnsignedByte() != 1) throw new AssertionError("Mailbox fetch failed");
            return input.readUnsignedByte();
        }
    }

    private static SSLSocket connectAuto(SSLContext context, int port, String magic,
            byte[] own, byte[] target, KeyPair signer) throws Exception {
        return connectAuto(context, port, magic, own, target, signer, null);
    }

    private static SSLSocket connectAuto(SSLContext context, int port, String magic,
            byte[] own, byte[] target, KeyPair signer, String source) throws Exception {
        SSLSocket socket;
        if (source == null) {
            socket = (SSLSocket) context.getSocketFactory().createSocket("localhost", port);
        } else {
            Socket raw = new Socket();
            try {
                raw.bind(new InetSocketAddress(InetAddress.getByName(source), 0));
                raw.connect(new InetSocketAddress(InetAddress.getByName("127.0.0.1"), port));
                socket = (SSLSocket) context.getSocketFactory().createSocket(raw, "localhost", port, true);
            } catch (Exception error) {
                raw.close();
                throw error;
            }
        }
        try {
            socket.setSoTimeout(10000);
            SSLParameters parameters = socket.getSSLParameters();
            parameters.setEndpointIdentificationAlgorithm("HTTPS");
            socket.setSSLParameters(parameters);
            socket.startHandshake();
            socket.getOutputStream().write(magic.getBytes(java.nio.charset.StandardCharsets.US_ASCII));
            socket.getOutputStream().write(own);
            socket.getOutputStream().write(target);
            socket.getOutputStream().flush();
            DataInputStream input = new DataInputStream(socket.getInputStream());
            byte[] ephemeral = new byte[32];
            byte[] nonce = new byte[32];
            input.readFully(ephemeral);
            input.readFully(nonce);
            KeyAgreement agreement = KeyAgreement.getInstance("X25519");
            agreement.init(signer.getPrivate());
            agreement.doPhase(KeyFactory.getInstance("X25519").generatePublic(
                new XECPublicKeySpec(NamedParameterSpec.X25519, AutoAuth.decode(ephemeral))), true);
            byte[] shared = agreement.generateSecret();
            try {
                socket.getOutputStream().write(AutoAuth.proof(shared, ephemeral, nonce, own, target));
                socket.getOutputStream().flush();
            } finally {
                Arrays.fill(shared, (byte) 0);
            }
            return socket;
        } catch (Exception error) {
            try {
                socket.close();
            } catch (java.io.IOException closeError) {
                error.addSuppressed(closeError);
            }
            throw error;
        }
    }

    private static void assertTurn(SSLSocket socket, byte[] secret, byte[] identity) throws Exception {
        DataInputStream input = new DataInputStream(socket.getInputStream());
        if (input.readUnsignedByte() != 1) throw new AssertionError("Automatic enrollment failed");
        String username = input.readUTF();
        String password = input.readUTF();
        String[] parts = username.split(":", -1);
        long expiry = Long.parseLong(parts[0]);
        if (parts.length != 2 || expiry < System.currentTimeMillis() / 1000 + 86300
                || !Arrays.equals(new String[]{username, password}, AutoAuth.turnCredentials(secret, identity, expiry))) {
            throw new AssertionError("Invalid TURN credentials");
        }
    }

    private static SSLSocket connect(SSLContext context, int port, byte[] room, int role) throws Exception {
        return connect(context, port, room, null, role);
    }

    private static SSLSocket connectContact(SSLContext context, int port, byte[] room, byte[] route, int role)
            throws Exception {
        return connect(context, port, room, route, role);
    }

    private static SSLSocket connect(SSLContext context, int port, byte[] room, byte[] route, int role)
            throws Exception {
        SSLSocket socket = (SSLSocket) context.getSocketFactory().createSocket("localhost", port);
        socket.setSoTimeout(10000);
        SSLParameters parameters = socket.getSSLParameters();
        parameters.setEndpointIdentificationAlgorithm("HTTPS");
        socket.setSSLParameters(parameters);
        socket.startHandshake();
        socket.getOutputStream().write((route == null ? "TRLY1" : "TRLY2").getBytes(java.nio.charset.StandardCharsets.US_ASCII));
        socket.getOutputStream().write(room);
        if (route != null) socket.getOutputStream().write(route);
        socket.getOutputStream().write(role);
        socket.getOutputStream().flush();
        return socket;
    }

    private static final class OutputStreamSink extends java.io.OutputStream {
        static final OutputStreamSink INSTANCE = new OutputStreamSink();
        @Override public void write(int value) {}
    }
}
