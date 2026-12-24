package org.tabula.remus;

import android.content.Context;
import android.net.ConnectivityManager;
import android.net.Network;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.net.Proxy;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.security.MessageDigest;
import java.util.Arrays;

import javax.net.ssl.HttpsURLConnection;
import javax.net.ssl.SSLSocketFactory;

final class InvitationWebSmoke {
    static String run(Context context, String host, int relayPort, int webPort, String certificate) {
        Network network = ((ConnectivityManager) context.getSystemService(Context.CONNECTIVITY_SERVICE))
            .getActiveNetwork();
        if (network == null) return "FAIL: no network for invitation website test";
        try {
            SSLSocketFactory factory = RelaySmoke.testTls(certificate).getSocketFactory();
            try (RemusConnection publisher = new RemusConnection(new CallListeningService.IdentityListener())) {
                byte[] token = InvitationTransport.publish(network, publisher, host, relayPort, factory);
                HttpsURLConnection page = open(host, webPort, "/invite", factory);
                try {
                    if (page.getResponseCode() != 200
                            || !new String(readSmall(page.getInputStream()), StandardCharsets.UTF_8)
                                .contains("Download contact key")) {
                        return "FAIL: invitation landing page was unavailable";
                    }
                } finally {
                    page.disconnect();
                }
                HttpsURLConnection apk = post(host, webPort, "/invite/apk", token, factory);
                try {
                    if (apk.getResponseCode() != 200) return "FAIL: invitation APK was unavailable";
                    byte[] received;
                    try (InputStream input = apk.getInputStream()) {
                        received = digest(input);
                    }
                    try (InputStream input = Files.newInputStream(Path.of(context.getApplicationInfo().sourceDir))) {
                        if (!Arrays.equals(received, digest(input))) return "FAIL: downloaded APK did not match";
                    }
                } finally {
                    apk.disconnect();
                }
                HttpsURLConnection key = post(host, webPort, "/invite/key", token, factory);
                try {
                    if (key.getResponseCode() != 200) return "FAIL: contact file was unavailable";
                    String payload = new String(readSmall(key.getInputStream()), StandardCharsets.US_ASCII).trim();
                    KeyQr.SharedKey shared = KeyQr.decode(payload);
                    if (!shared.key.equals(ConversationStore.hex(publisher.publicKey()))) {
                        return "FAIL: contact file contained the wrong public key";
                    }
                } finally {
                    key.disconnect();
                }
                HttpsURLConnection replay = post(host, webPort, "/invite/key", token, factory);
                try {
                    if (replay.getResponseCode() != 410) return "FAIL: used invitation was accepted again";
                } finally {
                    replay.disconnect();
                }
            }
            return "PASS: HTTPS preview, APK download, one-use contact file and replay rejection";
        } catch (Exception error) {
            return "FAIL: invitation website test: " + error;
        }
    }

    private static HttpsURLConnection open(String host, int port, String path, SSLSocketFactory factory)
            throws IOException {
        HttpsURLConnection connection = (HttpsURLConnection)
            new URL("https", host, port, path).openConnection(Proxy.NO_PROXY);
        connection.setSSLSocketFactory(factory);
        connection.setConnectTimeout(10000);
        connection.setReadTimeout(30000);
        return connection;
    }

    private static HttpsURLConnection post(String host, int port, String path, byte[] token,
            SSLSocketFactory factory) throws IOException {
        HttpsURLConnection connection = open(host, port, path, factory);
        connection.setRequestMethod("POST");
        connection.setDoOutput(true);
        connection.setRequestProperty("Content-Type", "application/octet-stream");
        connection.setFixedLengthStreamingMode(token.length);
        try (java.io.OutputStream output = connection.getOutputStream()) {
            output.write(token);
        }
        return connection;
    }

    private static byte[] digest(InputStream input) throws Exception {
        MessageDigest digest = MessageDigest.getInstance("SHA-256");
        byte[] buffer = new byte[8192];
        int count;
        while ((count = input.read(buffer)) != -1) digest.update(buffer, 0, count);
        return digest.digest();
    }

    private static byte[] readSmall(InputStream input) throws IOException {
        try (input; ByteArrayOutputStream output = new ByteArrayOutputStream()) {
            byte[] buffer = new byte[1024];
            int count;
            while ((count = input.read(buffer)) != -1) {
                output.write(buffer, 0, count);
                if (output.size() > 16384) throw new IOException("Unexpectedly large website response");
            }
            return output.toByteArray();
        }
    }

    private InvitationWebSmoke() {}
}
