import javax.crypto.KeyAgreement;
import javax.crypto.Mac;
import javax.crypto.spec.SecretKeySpec;
import java.io.IOException;
import java.math.BigInteger;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.security.KeyFactory;
import java.security.KeyPair;
import java.security.KeyPairGenerator;
import java.security.MessageDigest;
import java.security.SecureRandom;
import java.security.interfaces.XECPublicKey;
import java.security.spec.NamedParameterSpec;
import java.security.spec.XECPublicKeySpec;
import java.util.Arrays;
import java.util.Base64;

final class AutoAuth {
    private static final byte[] CONTEXT = "tabula-remus-auto-auth-v1".getBytes(StandardCharsets.US_ASCII);
    private static final BigInteger PRIME = BigInteger.ONE.shiftLeft(255).subtract(BigInteger.valueOf(19));
    private static final SecureRandom RANDOM = new SecureRandom();

    static final class Challenge {
        private final KeyPair ephemeral;
        final byte[] publicKey;
        final byte[] nonce = new byte[32];

        Challenge() throws GeneralSecurityException {
            KeyPairGenerator generator = KeyPairGenerator.getInstance("X25519");
            ephemeral = generator.generateKeyPair();
            publicKey = encode((XECPublicKey) ephemeral.getPublic());
            RANDOM.nextBytes(nonce);
        }

        boolean verify(byte[] own, byte[] peer, byte[] proof) throws GeneralSecurityException, IOException {
            KeyAgreement agreement = KeyAgreement.getInstance("X25519");
            agreement.init(ephemeral.getPrivate());
            agreement.doPhase(KeyFactory.getInstance("X25519").generatePublic(
                new XECPublicKeySpec(NamedParameterSpec.X25519, decode(own))), true);
            byte[] secret = agreement.generateSecret();
            try {
                return MessageDigest.isEqual(proof, proof(secret, publicKey, nonce, own, peer));
            } finally {
                Arrays.fill(secret, (byte) 0);
            }
        }
    }

    static byte[] proof(byte[] shared, byte[] ephemeral, byte[] nonce, byte[] own, byte[] peer)
            throws GeneralSecurityException {
        Mac mac = Mac.getInstance("HmacSHA256");
        mac.init(new SecretKeySpec(shared, "HmacSHA256"));
        mac.update(CONTEXT);
        mac.update(ephemeral);
        mac.update(nonce);
        mac.update(own);
        return mac.doFinal(peer);
    }

    static String[] turnCredentials(byte[] secret, byte[] own, long expires)
            throws GeneralSecurityException {
        String username = expires + ":" + java.util.HexFormat.of().formatHex(own);
        Mac mac = Mac.getInstance("HmacSHA1");
        mac.init(new SecretKeySpec(secret, "HmacSHA1"));
        return new String[]{username, Base64.getEncoder().encodeToString(
            mac.doFinal(username.getBytes(StandardCharsets.UTF_8)))};
    }

    static BigInteger decode(byte[] key) throws IOException {
        if (key.length != 32 || (key[31] & 0x80) != 0) throw new IOException("Invalid identity");
        byte[] bigEndian = key.clone();
        reverse(bigEndian);
        BigInteger value = new BigInteger(1, bigEndian);
        if (value.compareTo(PRIME) >= 0) throw new IOException("Invalid identity");
        return value;
    }

    static byte[] encode(XECPublicKey key) {
        byte[] bigEndian = key.getU().toByteArray();
        byte[] raw = new byte[32];
        for (int i = 0; i < raw.length && i < bigEndian.length; i++) {
            raw[i] = bigEndian[bigEndian.length - 1 - i];
        }
        return raw;
    }

    private static void reverse(byte[] bytes) {
        for (int i = 0; i < bytes.length / 2; i++) {
            byte value = bytes[i];
            bytes[i] = bytes[bytes.length - 1 - i];
            bytes[bytes.length - 1 - i] = value;
        }
    }

    private AutoAuth() {}
}
