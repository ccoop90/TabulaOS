package org.tabula.remus;

import android.content.Context;
import android.net.ConnectivityManager;
import android.net.Network;

import java.io.FileInputStream;
import java.io.InputStream;
import java.net.Socket;
import java.security.KeyStore;
import java.security.cert.Certificate;
import java.security.cert.CertificateFactory;
import java.util.Arrays;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;
import javax.net.ssl.SSLContext;
import javax.net.ssl.TrustManagerFactory;

final class RelaySmoke {
    static String run(Context context, String host, int port, String certificateFile, boolean automatic) {
        CountDownLatch connected = new CountDownLatch(2);
        CountDownLatch messages = new CountDownLatch(2);
        AtomicReference<String> failure = new AtomicReference<>();
        RemusConnection.Listener listener = new RemusConnection.Listener() {
            @Override public void onConnected() { connected.countDown(); }
            @Override public void onMessage(String text) {
                if (!text.equals("relay message")) failure.set("Unexpected message");
                messages.countDown();
            }
            @Override public void onError(String error) { failure.compareAndSet(null, error); }
            @Override public void onClosed() {}
        };
        try (RemusConnection first = new RemusConnection(listener);
             RemusConnection second = new RemusConnection(listener)) {
            SSLContext tls = certificateFile == null ? SSLContext.getDefault() : testTls(certificateFile);
            Network network = ((ConnectivityManager) context.getSystemService(Context.CONNECTIVITY_SERVICE)).getActiveNetwork();
            if (network == null) return "No active network";
            byte[] room = new byte[32];
            Arrays.fill(room, (byte) 42);
            Thread a = new Thread(() -> runPeer(network, first, second.publicKey(), host, port, room, true, tls, failure, automatic));
            Thread b = new Thread(() -> runPeer(network, second, first.publicKey(), host, port, room, false, tls, failure, automatic));
            a.start();
            b.start();
            if (!connected.await(30, TimeUnit.SECONDS)) return "Relay connection timed out: " + failure.get();
            first.send("relay message");
            second.send("relay message");
            if (!messages.await(10, TimeUnit.SECONDS)) return "Relay messages timed out: " + failure.get();
            if (automatic) {
                TurnSettings turn = AutoRelayTransport.refreshTurn(network, first, host, port, "127.0.0.1", 3479, tls.getSocketFactory());
                if (turn.username.isEmpty() || turn.password.isEmpty()) return "TURN credential renewal failed";
            }
            return failure.get() == null ? "PASS: authenticated Noise messages over contact-routed TLS relay" : failure.get();
        } catch (Exception error) {
            return "Relay smoke failed: " + error;
        }
    }

    static SSLContext testTls(String certificateFile) throws Exception {
        Certificate certificate;
        try (InputStream input = new FileInputStream(certificateFile)) {
            certificate = CertificateFactory.getInstance("X.509").generateCertificate(input);
        }
        KeyStore store = KeyStore.getInstance(KeyStore.getDefaultType());
        store.load(null);
        store.setCertificateEntry("relay-test", certificate);
        TrustManagerFactory trust = TrustManagerFactory.getInstance(TrustManagerFactory.getDefaultAlgorithm());
        trust.init(store);
        SSLContext tls = SSLContext.getInstance("TLS");
        tls.init(null, trust.getTrustManagers(), null);
        return tls;
    }

    private static void runPeer(Network network, RemusConnection connection, byte[] key,
            String host, int port, byte[] room, boolean initiator, SSLContext tls,
            AtomicReference<String> failure, boolean automatic) {
        try {
            Socket socket;
            boolean role = initiator;
            if (automatic) {
                AutoRelayTransport.Connected connected = AutoRelayTransport.connect(network, connection, host, port,
                    key, "127.0.0.1", 3479, tls.getSocketFactory());
                if (connected.turn.username.isEmpty() || connected.turn.password.isEmpty()) {
                    throw new java.io.IOException("Missing TURN credentials");
                }
                socket = connected.socket;
                role = RelayTransport.initiatorFor(hex(connection.publicKey()), hex(key));
            } else {
                socket = RelayTransport.connectContact(network, connection, host, port, room,
                    connection.publicKey(), key, initiator, tls.getSocketFactory());
            }
            connection.run(socket, key, role);
        } catch (Exception error) {
            failure.compareAndSet(null, error.toString());
        }
    }

    private static String hex(byte[] value) {
        StringBuilder text = new StringBuilder();
        for (byte b : value) text.append(String.format(java.util.Locale.ROOT, "%02x", b & 0xff));
        return text.toString();
    }

    private RelaySmoke() {}
}
