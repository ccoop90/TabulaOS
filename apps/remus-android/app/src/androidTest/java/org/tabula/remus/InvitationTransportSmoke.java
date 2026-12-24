package org.tabula.remus;

import android.content.Context;
import android.net.ConnectivityManager;
import android.net.Network;

import java.io.IOException;
import java.util.Arrays;

import javax.net.ssl.SSLSocketFactory;

final class InvitationTransportSmoke {
    static String run(Context context, String host, int port, String certificate) {
        Network network = ((ConnectivityManager) context.getSystemService(Context.CONNECTIVITY_SERVICE))
            .getActiveNetwork();
        if (network == null) return "FAIL: no network for invitation test";
        try {
            SSLSocketFactory factory = RelaySmoke.testTls(certificate).getSocketFactory();
            RemusConnection.Listener listener = new CallListeningService.IdentityListener();
            try (RemusConnection publisher = new RemusConnection(listener);
                    RemusConnection recipient = new RemusConnection(listener)) {
                byte[] token = InvitationTransport.publish(network, publisher, host, port, factory);
                byte[] actual = InvitationTransport.redeem(network, recipient, host, port, token, factory);
                if (!Arrays.equals(publisher.publicKey(), actual)) {
                    return "FAIL: invitation returned the wrong public identity";
                }
                try {
                    InvitationTransport.redeem(network, recipient, host, port, token, factory);
                    return "FAIL: invitation was redeemed twice";
                } catch (IOException expected) {
                    if (!"Invitation is unavailable".equals(expected.getMessage())) throw expected;
                }
            }
            String regression = RelaySmoke.run(context, host, port, certificate, true);
            return regression.startsWith("PASS:")
                ? "PASS: authenticated invitation publication, one-use redemption and relay regression"
                : "FAIL: existing relay regression: " + regression;
        } catch (Exception error) {
            return "FAIL: invitation transport test: " + error;
        }
    }

    private InvitationTransportSmoke() {}
}
