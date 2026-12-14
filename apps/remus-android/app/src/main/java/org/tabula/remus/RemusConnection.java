package org.tabula.remus;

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

final class RemusConnection implements Closeable {
    interface Listener {
        void onConnected();
        void onMessage(String text);
        default void onCallSignal(CallSignal signal) {}
        void onError(String message);
        void onClosed();
    }

    private final Object lock = new Object();
    private final Object sendLock = new Object();
    private final Listener listener;
    private long identity;
    private Socket socket;
    private ServerSocket server;
    private DataOutputStream output;
    private boolean connected;
    private boolean closed;

    RemusConnection(Listener listener) {
        this.listener = listener;
        identity = NativeBridge.create();
    }

    RemusConnection(Listener listener, byte[] privateKey) {
        this.listener = listener;
        identity = NativeBridge.createFromPrivate(privateKey);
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
            listener.onConnected();
            while (true) {
                byte[] ciphertext = readFrame(input);
                byte[] plaintext;
                synchronized (lock) {
                    ensureOpen();
                    plaintext = NativeBridge.decrypt(identity, ciphertext);
                }
                String text = decode(plaintext);
                if (CallSignal.isSignal(text)) {
                    if (plaintext.length > 16384) throw new IOException("Call signal is too large.");
                    listener.onCallSignal(CallSignal.decode(text));
                } else {
                    if (plaintext.length > 4096) throw new IOException("Peer message is too large.");
                    listener.onMessage(text);
                }
            }
        } catch (EOFException error) {
            if (!isClosed()) listener.onError("The other device disconnected.");
        } catch (IOException | IllegalStateException error) {
            if (!isClosed()) listener.onError("Connection failed: " + error.getMessage());
        } finally {
            close();
            listener.onClosed();
        }
    }

    void send(String text) throws IOException {
        byte[] bytes = text.getBytes(StandardCharsets.UTF_8);
        if (bytes.length == 0 || bytes.length > 4096 || CallSignal.isSignal(text)) {
            throw new IOException("Message must be between 1 and 4096 UTF-8 bytes.");
        }
        sendBytes(bytes);
    }

    void sendCallSignal(CallSignal signal) throws IOException {
        byte[] bytes = signal.encode().getBytes(StandardCharsets.UTF_8);
        if (bytes.length > 16384) throw new IOException("Call signal is too large.");
        sendBytes(bytes);
    }

    private void sendBytes(byte[] bytes) throws IOException {
        synchronized (sendLock) {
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
                close();
                throw error;
            }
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
        synchronized (lock) {
            if (closed) return;
            closed = true;
            try {
                if (socket != null) socket.close();
            } catch (IOException error) {
                listener.onError("Could not close connection: " + error.getMessage());
            }
            try {
                if (server != null) server.close();
            } catch (IOException error) {
                listener.onError("Could not close listener: " + error.getMessage());
            }
            if (identity != 0) {
                NativeBridge.destroy(identity);
                identity = 0;
            }
            connected = false;
        }
    }
}
