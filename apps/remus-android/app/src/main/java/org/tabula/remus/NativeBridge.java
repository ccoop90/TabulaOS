package org.tabula.remus;

final class NativeBridge {
    static {
        System.loadLibrary("remus_android");
    }

    private NativeBridge() {}

    static native long create();
    static native long createFromPrivate(byte[] privateKey);
    static native void destroy(long id);
    static native byte[] publicKey(long id);
    static native byte[] relayAuthProof(long id, byte[] ephemeral, byte[] nonce, byte[] target);
    static native byte[] callAlertToken(long id, byte[] contact, byte[] salt, boolean caller);
    static native byte[] sealOffline(long id, byte[] recipient, byte[] plaintext);
    static native byte[] openOffline(long id, byte[] sender, byte[] ciphertext);
    static native void start(long id, byte[] key, boolean initiator);
    static native byte[] writeHandshake(long id);
    static native void readHandshake(long id, byte[] message);
    static native void finish(long id);
    static native byte[] encrypt(long id, byte[] plaintext);
    static native byte[] decrypt(long id, byte[] ciphertext);
}
