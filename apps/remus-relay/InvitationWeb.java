import com.sun.net.httpserver.HttpExchange;
import com.sun.net.httpserver.HttpsConfigurator;
import com.sun.net.httpserver.HttpsServer;

import javax.net.ssl.SSLContext;
import java.io.DataInputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.InetSocketAddress;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.LinkOption;
import java.nio.file.Path;
import java.util.HexFormat;
import java.util.concurrent.ArrayBlockingQueue;
import java.util.concurrent.ThreadPoolExecutor;
import java.util.concurrent.TimeUnit;

final class InvitationWeb implements AutoCloseable {
    private static final long MAX_APK_SIZE = 128L * 1024 * 1024;
    private static final String PAGE = """
        <!doctype html>
        <html lang="en"><head><meta charset="utf-8">
        <meta name="viewport" content="width=device-width, initial-scale=1">
        <title>Remus invitation</title></head><body>
        <h1>Remus invitation</h1>
        <p>This invitation expires after one hour or when the contact file is downloaded.
        Anyone with the link can use it once.</p>
        <ol><li>Download the experimental Remus APK and install it. Android may ask
        you to allow installation from your browser. Only install it if you trust
        the sender and have verified the app's origin.</li>
        <li>Return to this page, then download the contact key file. This consumes
        the invitation even if the download is interrupted.</li>
        <li>Open Remus and import the downloaded contact file. Verify the contact's
        identity using another trusted channel.</li></ol>
        <p>Downloading the APK does not consume the invitation. Existing copies of
        the link, the APK, or the contact file cannot be erased by this page.</p>
        <button id="apk" type="button">1. Download Remus APK</button>
        <button id="key" type="button">2. Download contact key (one use)</button>
        <p id="status" role="status"></p><script src="/invite.js" defer></script>
        </body></html>
        """;
    private static final String SCRIPT = """
        "use strict";
        const status = document.getElementById("status");
        function tokenBytes() {
            const token = location.hash.slice(1);
            if (!/^[0-9a-f]{64}$/.test(token)) throw new Error("Invalid invitation link.");
            const bytes = new Uint8Array(32);
            for (let i = 0; i < bytes.length; i++) bytes[i] = parseInt(token.slice(i * 2, i * 2 + 2), 16);
            return bytes;
        }
        async function download(button, endpoint, filename, consumes) {
            button.disabled = true;
            try {
                status.textContent = "Downloading...";
                const response = await fetch(endpoint, {method: "POST", body: tokenBytes(),
                    headers: {"Content-Type": "application/octet-stream"}, cache: "no-store",
                    credentials: "omit", redirect: "error"});
                if (!response.ok) throw new Error(response.status === 410
                    ? "The invitation has already been used or has expired."
                    : "Download failed. Please contact the sender.");
                const blob = await response.blob();
                const url = URL.createObjectURL(blob);
                const link = document.createElement("a");
                link.href = url;
                link.download = filename;
                document.body.appendChild(link);
                link.click();
                link.remove();
                setTimeout(() => URL.revokeObjectURL(url), 60000);
                if (consumes) {
                    history.replaceState(null, "", location.pathname);
                    status.textContent = "Contact file downloaded. Open Remus to import it.";
                } else {
                    status.textContent = "Install the APK, then return here for the contact file.";
                }
            } catch (error) {
                status.textContent = error.message || "Download failed.";
            } finally {
                button.disabled = false;
            }
        }
        const apk = document.getElementById("apk");
        const key = document.getElementById("key");
        apk.addEventListener("click", () => download(apk, "/invite/apk", "remus-debug.apk", false));
        key.addEventListener("click", () => download(key, "/invite/key", "remus-contact.txt", true));
        """;

    private final InvitationStore invitations;
    private final Path apk;
    private final HttpsServer server;
    private final ThreadPoolExecutor executor;

    InvitationWeb(SSLContext tls, InvitationStore invitations, String bind, int port, Path apk)
            throws IOException {
        if (invitations == null || port < 1 || port > 65535) throw new IOException("Invalid invitation website configuration");
        this.invitations = invitations;
        this.apk = apk.toAbsolutePath().normalize();
        if (!Files.isRegularFile(this.apk, LinkOption.NOFOLLOW_LINKS)) throw new IOException("Invitation APK is unavailable");
        long length = Files.size(this.apk);
        if (length <= 0 || length > MAX_APK_SIZE) throw new IOException("Invalid invitation APK size");
        server = HttpsServer.create(new InetSocketAddress(bind, port), 32);
        executor = new ThreadPoolExecutor(4, 4, 0, TimeUnit.MILLISECONDS, new ArrayBlockingQueue<>(16));
        server.setHttpsConfigurator(new HttpsConfigurator(tls));
        server.setExecutor(executor);
        server.createContext("/invite", this::handle);
    }

    void start() {
        server.start();
    }

    private void handle(HttpExchange exchange) {
        try (exchange) {
            exchange.getResponseHeaders().set("Cache-Control", "no-store");
            exchange.getResponseHeaders().set("X-Content-Type-Options", "nosniff");
            exchange.getResponseHeaders().set("Referrer-Policy", "no-referrer");
            exchange.getResponseHeaders().set("Content-Security-Policy",
                "default-src 'none'; script-src 'self'; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'");
            String path = exchange.getRequestURI().getRawPath();
            if (exchange.getRequestURI().getRawQuery() != null) {
                respond(exchange, 400, "text/plain", "Invalid request".getBytes(StandardCharsets.UTF_8));
            } else if ("/invite".equals(path) && "GET".equals(exchange.getRequestMethod())) {
                respond(exchange, 200, "text/html; charset=utf-8", PAGE.getBytes(StandardCharsets.UTF_8));
            } else if ("/invite.js".equals(path) && "GET".equals(exchange.getRequestMethod())) {
                respond(exchange, 200, "text/javascript; charset=utf-8", SCRIPT.getBytes(StandardCharsets.UTF_8));
            } else if (("/invite/apk".equals(path) || "/invite/key".equals(path))
                    && "POST".equals(exchange.getRequestMethod())) {
                download(exchange, "/invite/apk".equals(path));
            } else {
                respond(exchange, 404, "text/plain", "Not found".getBytes(StandardCharsets.UTF_8));
            }
        } catch (IOException error) {
            System.err.println("Invitation website request failed (" + error.getClass().getSimpleName() + ")");
        }
    }

    private void download(HttpExchange exchange, boolean application) throws IOException {
        String length = exchange.getRequestHeaders().getFirst("Content-Length");
        if (!"32".equals(length) || exchange.getRequestHeaders().containsKey("Transfer-Encoding")) {
            respond(exchange, 400, "text/plain", "Invalid request".getBytes(StandardCharsets.UTF_8));
            return;
        }
        byte[] token = new byte[32];
        new DataInputStream(exchange.getRequestBody()).readFully(token);
        if (application) {
            if (!invitations.available(token)) {
                respond(exchange, 410, "text/plain", "Invitation unavailable".getBytes(StandardCharsets.UTF_8));
                return;
            }
            long size = Files.size(apk);
            if (size <= 0 || size > MAX_APK_SIZE) throw new IOException("Invalid invitation APK size");
            exchange.getResponseHeaders().set("Content-Type", "application/vnd.android.package-archive");
            exchange.getResponseHeaders().set("Content-Disposition", "attachment; filename=\"remus-debug.apk\"");
            try (InputStream input = Files.newInputStream(apk, LinkOption.NOFOLLOW_LINKS)) {
                exchange.sendResponseHeaders(200, size);
                input.transferTo(exchange.getResponseBody());
            }
        } else {
            byte[] identity;
            try {
                identity = invitations.redeem(token);
            } catch (InvitationStore.Unavailable error) {
                respond(exchange, 410, "text/plain", "Invitation unavailable".getBytes(StandardCharsets.UTF_8));
                return;
            }
            exchange.getResponseHeaders().set("Content-Disposition", "attachment; filename=\"remus-contact.txt\"");
            respond(exchange, 200, "text/plain; charset=utf-8",
                ("tabula-remus:key:v1:" + HexFormat.of().formatHex(identity) + "\n").getBytes(StandardCharsets.US_ASCII));
        }
    }

    private static void respond(HttpExchange exchange, int status, String type, byte[] body) throws IOException {
        exchange.getResponseHeaders().set("Content-Type", type);
        exchange.sendResponseHeaders(status, body.length);
        try (OutputStream output = exchange.getResponseBody()) {
            output.write(body);
        }
    }

    @Override public void close() {
        server.stop(0);
        executor.shutdownNow();
    }
}
