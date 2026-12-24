package org.tabula.remus;

import android.content.Context;

import java.io.Closeable;
import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.EOFException;
import java.io.IOException;
import java.net.ServerSocket;
import java.net.Socket;
import java.nio.ByteBuffer;
import java.nio.charset.CharacterCodingException;
import java.nio.charset.CodingErrorAction;
import java.nio.charset.StandardCharsets;
import java.util.Objects;
import java.util.function.Consumer;
import java.util.function.Supplier;
import java.util.function.LongSupplier;

final class RemusConnection implements Closeable {
    interface Listener {
        void onConnected();
        void onMessage(String text);
        default void onCallSignal(CallSignal signal) {}
        default void onDeliveryCapabilitiesChanged() {}
        void onError(String message);
        void onClosed();
    }

    private final Object lock = new Object();
    private final Object sendLock = new Object();
    private final Object listenerLock = new Object();
    private Listener listener;
    private long identity;
    private Socket socket;
    private ServerSocket server;
    private DataOutputStream output;
    private boolean connected;
    private boolean closed;
    private boolean writeFailed;
    private volatile LiveDelivery liveDelivery;

    RemusConnection(Listener listener) {
        this.listener = Objects.requireNonNull(listener);
        identity = NativeBridge.create();
    }

    RemusConnection(Listener listener, byte[] privateKey) {
        this.listener = Objects.requireNonNull(listener);
        identity = NativeBridge.createFromPrivate(privateKey);
    }

    // Callbacks must not wait for a thread that is transferring the listener.
    boolean transferListener(Listener expected, Listener replacement) {
        Objects.requireNonNull(replacement);
        synchronized (listenerLock) {
            synchronized (lock) {
                ensureOpen();
                if (listener != expected) return false;
                listener = replacement;
                return true;
            }
        }
    }

    private void emit(Consumer<Listener> event) {
        synchronized (listenerLock) {
            event.accept(listener);
        }
    }

    byte[] publicKey() {
        synchronized (lock) {
            ensureOpen();
            return NativeBridge.publicKey(identity);
        }
    }

    byte[] relayAuthProof(byte[] ephemeral, byte[] nonce, byte[] target) {
        synchronized (lock) {
            ensureOpen();
            return NativeBridge.relayAuthProof(identity, ephemeral, nonce, target);
        }
    }

    byte[] callAlertToken(byte[] peer, byte[] salt, boolean caller) {
        synchronized (lock) {
            ensureOpen();
            return NativeBridge.callAlertToken(identity, peer, salt, caller);
        }
    }

    byte[] sealOffline(byte[] recipient, byte[] plaintext) {
        synchronized (lock) {
            ensureOpen();
            return NativeBridge.sealOffline(identity, recipient, plaintext);
        }
    }

    byte[] openOffline(byte[] sender, byte[] ciphertext) {
        synchronized (lock) {
            ensureOpen();
            return NativeBridge.openOffline(identity, sender, ciphertext);
        }
    }

    void setServer(ServerSocket server) throws IOException {
        synchronized (lock) {
            if (closed) {
                server.close();
                throw new IOException("Connection is closed");
            }
            this.server = server;
        }
    }

    void setSocket(Socket socket) throws IOException {
        synchronized (lock) {
            if (closed) {
                socket.close();
                throw new IOException("Connection is closed");
            }
            this.socket = socket;
        }
    }

    void run(Socket socket, byte[] peerKey, boolean initiator) {
        try {
            setSocket(socket);
            socket.setSoTimeout(15000);
            DataInputStream input = new DataInputStream(socket.getInputStream());
            DataOutputStream out = new DataOutputStream(socket.getOutputStream());
            byte[] first = null;
            synchronized (lock) {
                ensureOpen();
                NativeBridge.start(identity, peerKey, initiator);
                if (initiator) first = NativeBridge.writeHandshake(identity);
            }
            if (first != null) writeFrame(out, first);
            byte[] handshake = readFrame(input);
            byte[] response = null;
            synchronized (lock) {
                ensureOpen();
                NativeBridge.readHandshake(identity, handshake);
                if (!initiator) response = NativeBridge.writeHandshake(identity);
                NativeBridge.finish(identity);
            }
            if (response != null) writeFrame(out, response);
            synchronized (lock) {
                ensureOpen();
                output = out;
                connected = true;
            }
            socket.setSoTimeout(0);
            emit(Listener::onConnected);
            if (liveDelivery != null) liveDelivery.start();
            while (true) {
                byte[] ciphertext = readFrame(input);
                byte[] plaintext;
                synchronized (lock) {
                    ensureOpen();
                    plaintext = NativeBridge.decrypt(identity, ciphertext);
                }
                String text = decode(plaintext);
                if (liveDelivery != null && liveDelivery.receive(text)) {
                    continue;
                } else if (CallSignal.isSignal(text)) {
                    if (plaintext.length > 16384) throw new IOException("Call signal is too large.");
                    CallSignal signal = CallSignal.decode(text);
                    emit(current -> current.onCallSignal(signal));
                } else {
                    if (plaintext.length > 4096) throw new IOException("Peer message is too large.");
                    emit(current -> current.onMessage(text));
                }
            }
        } catch (EOFException error) {
            if (!isClosed()) emit(current -> current.onError("The other device disconnected."));
        } catch (IOException | IllegalStateException error) {
            if (!isClosed()) emit(current -> current.onError("Connection failed: " + error.getMessage()));
        } finally {
            close();
            emit(Listener::onClosed);
        }
    }

    void send(String text) throws IOException {
        byte[] bytes = text.getBytes(StandardCharsets.UTF_8);
        if (bytes.length == 0 || bytes.length > 4096 || CallSignal.isSignal(text)
                || LiveDelivery.isReserved(text)) {
            throw new IOException("Message must be between 1 and 4096 UTF-8 bytes.");
        }
        sendBytes(bytes);
    }

    void enableLiveDelivery(Context context, byte[] peer) {
        if (liveDelivery != null) throw new IllegalStateException("Live delivery is already configured");
        liveDelivery = new LiveDelivery(context, this, peer);
    }

    void enableLiveDelivery(Context context, byte[] peer, Supplier<ConversationStore> stores) {
        if (liveDelivery != null) throw new IllegalStateException("Live delivery is already configured");
        liveDelivery = new LiveDelivery(context, this, peer, stores);
    }

    void enableLiveDelivery(Context context, byte[] peer, Supplier<ConversationStore> stores, LongSupplier clock) {
        if (liveDelivery != null) throw new IllegalStateException("Live delivery is already configured");
        liveDelivery = new LiveDelivery(context, this, peer, stores, clock);
    }

    void enableLiveDelivery(Context context, byte[] peer, Supplier<ConversationStore> stores,
            LiveDelivery.SettingsSupplier settings) {
        if (liveDelivery != null) throw new IllegalStateException("Live delivery is already configured");
        liveDelivery = new LiveDelivery(context, this, peer, stores, settings,
            System::currentTimeMillis);
    }

    void sendDeliveryNotice(String text) throws IOException {
        if (!LiveDelivery.isDeliveryNotice(text)) throw new IOException("Invalid delivery notice");
        sendBytes(text.getBytes(StandardCharsets.UTF_8));
    }

    void sendDeliveryFrame(String text) throws IOException {
        byte[] bytes = text.getBytes(StandardCharsets.UTF_8);
        if (!text.startsWith("\u0000tabula-remus-delivery:1:") || bytes.length > 24_576) {
            throw new IOException("Invalid delivery frame");
        }
        sendBytes(bytes);
    }

    void sendNativeSocial(long timestamp, String text) throws IOException {
        if (!isConnected() || !supportsNativeSocial()) {
            throw new IOException("The connected contact does not support native social posts.");
        }
        if (timestamp <= 0 || text == null) throw new IOException("Invalid social post.");
        byte[] body = text.getBytes(StandardCharsets.UTF_8);
        if (body.length == 0 || body.length > 4000
                || !new String(body, StandardCharsets.UTF_8).equals(text)) {
            throw new IOException("Social post must be valid UTF-8 and at most 4000 bytes.");
        }
        byte[] frame = ("\u0000tabula-remus-social:1:" + timestamp + ":" + text)
            .getBytes(StandardCharsets.UTF_8);
        if (frame.length > 4096) throw new IOException("Social post exceeds the native frame limit.");
        sendBytes(frame);
    }

    boolean deliveryNegotiating() {
        LiveDelivery delivery = liveDelivery;
        return delivery != null && delivery.negotiating();
    }

    boolean socialDeliveryCompatible() {
        LiveDelivery delivery = liveDelivery;
        return delivery != null && delivery.socialCompatible();
    }

    boolean supportsNativeSocial() {
        LiveDelivery delivery = liveDelivery;
        return delivery != null && delivery.nativeSocialCompatible();
    }

    boolean supportsLiveDelivery() {
        LiveDelivery delivery = liveDelivery;
        return delivery != null && delivery.compatible();
    }

    void requestLiveDelivery() {
        LiveDelivery delivery = liveDelivery;
        if (delivery != null) delivery.requestSync();
    }

    void deliveryCapabilitiesChanged() {
        emit(Listener::onDeliveryCapabilitiesChanged);
    }

    void sendCallSignal(CallSignal signal) throws IOException {
        byte[] bytes = signal.encode().getBytes(StandardCharsets.UTF_8);
        if (bytes.length > 16384) throw new IOException("Call signal is too large.");
        sendBytes(bytes);
    }

    private void sendBytes(byte[] bytes) throws IOException {
        IOException failure = null;
        synchronized (sendLock) {
            if (writeFailed) throw new IOException("Connection is closing after a send failure.");
            byte[] ciphertext;
            DataOutputStream out;
            synchronized (lock) {
                ensureOpen();
                if (!connected) throw new IOException("No connected peer.");
                try {
                    ciphertext = NativeBridge.encrypt(identity, bytes);
                } catch (IllegalStateException error) {
                    throw new IOException("Encryption failed: " + error.getMessage(), error);
                }
                out = output;
            }
            try {
                writeFrame(out, ciphertext);
            } catch (IOException error) {
                writeFailed = true;
                failure = error;
            }
        }
        if (failure != null) {
            close();
            throw failure;
        }
    }

    private static String decode(byte[] plaintext) throws IOException {
        try {
            return StandardCharsets.UTF_8.newDecoder()
                .onMalformedInput(CodingErrorAction.REPORT)
                .onUnmappableCharacter(CodingErrorAction.REPORT)
                .decode(ByteBuffer.wrap(plaintext)).toString();
        } catch (CharacterCodingException error) {
            throw new IOException("Peer sent invalid UTF-8.", error);
        }
    }

    private static void writeFrame(DataOutputStream out, byte[] message) throws IOException {
        if (message.length == 0 || message.length > 65535) throw new IOException("Invalid frame size.");
        out.writeShort(message.length);
        out.write(message);
        out.flush();
    }

    private static byte[] readFrame(DataInputStream input) throws IOException {
        int length = input.readUnsignedShort();
        if (length == 0) throw new IOException("Invalid frame size.");
        byte[] bytes = new byte[length];
        input.readFully(bytes);
        return bytes;
    }

    private void ensureOpen() {
        if (closed || identity == 0) throw new IllegalStateException("Connection is closed.");
    }

    private boolean isClosed() {
        synchronized (lock) {
            return closed;
        }
    }

    boolean isConnected() {
        synchronized (lock) {
            return connected && !closed;
        }
    }

    String localAddress() throws IOException {
        synchronized (lock) {
            if (!connected || socket == null) throw new IOException("No connected peer.");
            return socket.getLocalAddress().getHostAddress();
        }
    }

    String remoteAddress() throws IOException {
        synchronized (lock) {
            if (!connected || socket == null) throw new IOException("No connected peer.");
            return socket.getInetAddress().getHostAddress();
        }
    }

    @Override
    public void close() {
        IOException socketFailure = null;
        IOException serverFailure = null;
        synchronized (lock) {
            if (closed) return;
            closed = true;
            try {
                if (socket != null) socket.close();
            } catch (IOException error) {
                socketFailure = error;
            }
            try {
                if (server != null) server.close();
            } catch (IOException error) {
                serverFailure = error;
            }
            if (identity != 0) {
                NativeBridge.destroy(identity);
                identity = 0;
            }
            connected = false;
        }
        if (liveDelivery != null) liveDelivery.close();
        if (socketFailure != null) {
            IOException error = socketFailure;
            emit(current -> current.onError("Could not close connection: " + error.getMessage()));
        }
        if (serverFailure != null) {
            IOException error = serverFailure;
            emit(current -> current.onError("Could not close listener: " + error.getMessage()));
        }
    }
}
