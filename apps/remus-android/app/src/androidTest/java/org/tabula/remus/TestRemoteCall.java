package org.tabula.remus;

import android.content.Context;
import android.os.Handler;
import android.os.Looper;

import org.webrtc.AudioSource;
import org.webrtc.AudioTrack;
import org.webrtc.DataChannel;
import org.webrtc.IceCandidate;
import org.webrtc.MediaConstraints;
import org.webrtc.MediaStream;
import org.webrtc.PeerConnection;
import org.webrtc.PeerConnectionFactory;
import org.webrtc.SdpObserver;
import org.webrtc.SessionDescription;

import java.io.Closeable;
import java.io.IOException;
import java.util.Collections;

final class TestRemoteCall implements Closeable {
    interface Listener {
        void onDescription(String type, String sdp);
        void onConnected();
        void onFailure(String error);
    }

    private final Handler main = new Handler(Looper.getMainLooper());
    private final String address;
    private final TurnSettings turn;
    private final Listener listener;
    private final PeerConnectionFactory factory;
    private final PeerConnection peer;
    private final AudioSource source;
    private final AudioTrack track;
    private boolean closed;
    private boolean set;
    private boolean gathered;
    private boolean sent;

    TestRemoteCall(Context context, String address, Listener listener) throws IOException {
        this(context, address, null, false, listener);
    }

    TestRemoteCall(Context context, String address, TurnSettings turn, boolean cellular, Listener listener) throws IOException {
        this.address = address;
        this.turn = turn;
        this.listener = listener;
        PeerConnectionFactory.Options options = new PeerConnectionFactory.Options();
        options.disableNetworkMonitor = true;
        if (turn != null) options.networkIgnoreMask = PeerConnectionFactory.Options.ADAPTER_TYPE_VPN
            | PeerConnectionFactory.Options.ADAPTER_TYPE_LOOPBACK
            | (cellular ? PeerConnectionFactory.Options.ADAPTER_TYPE_WIFI
                : PeerConnectionFactory.Options.ADAPTER_TYPE_ETHERNET | PeerConnectionFactory.Options.ADAPTER_TYPE_CELLULAR);
        factory = PeerConnectionFactory.builder().setOptions(options).createPeerConnectionFactory();
        PeerConnection.RTCConfiguration config = new PeerConnection.RTCConfiguration(turn == null
            ? Collections.emptyList()
            : Collections.singletonList(PeerConnection.IceServer.builder(
                "turn:" + turn.address + ":" + turn.port + "?transport=udp")
                .setUsername(turn.username).setPassword(turn.password).createIceServer()));
        if (turn != null) config.iceTransportsType = PeerConnection.IceTransportsType.RELAY;
        config.tcpCandidatePolicy = PeerConnection.TcpCandidatePolicy.DISABLED;
        config.disableIPv6OnWifi = true;
        config.maxIPv6Networks = 0;
        peer = factory.createPeerConnection(config, new Observer());
        if (peer == null) throw new IOException("Unable to create test peer.");
        source = factory.createAudioSource(new MediaConstraints());
        track = factory.createAudioTrack("test-audio", source);
        if (peer.addTrack(track, Collections.singletonList("test")) == null) throw new IOException("Unable to add test audio.");
    }

    void answer(String offer) throws IOException {
        peer.setRemoteDescription(new SetObserver(() ->
            peer.createAnswer(new CreateObserver(), new MediaConstraints())),
            new SessionDescription(SessionDescription.Type.OFFER, restrict(offer, false)));
    }

    void makeOffer() {
        peer.createOffer(new CreateObserver(), new MediaConstraints());
    }

    void receiveAnswer(String answer) throws IOException {
        peer.setRemoteDescription(new SetObserver(() -> {}),
            new SessionDescription(SessionDescription.Type.ANSWER, restrict(answer, false)));
    }

    private void sendAnswer() {
        if (!set || !gathered || sent) return;
        try {
            sent = true;
            SessionDescription description = peer.getLocalDescription();
            listener.onDescription(description.type == SessionDescription.Type.OFFER ? "offer" : "answer",
                restrict(description.description, true));
        } catch (IOException error) {
            listener.onFailure(error.getMessage());
        }
    }

    private String restrict(String sdp, boolean local) throws IOException {
        return turn == null ? CallSdp.restrict(sdp, address, local)
            : CallSdp.restrictRelay(sdp, turn.address, local);
    }

    private void post(Runnable action) {
        main.post(() -> { if (!closed) action.run(); });
    }

    private final class SetObserver implements SdpObserver {
        private final Runnable action;
        SetObserver(Runnable action) { this.action = action; }
        @Override public void onSetSuccess() { post(action); }
        @Override public void onSetFailure(String error) { post(() -> listener.onFailure(error)); }
        @Override public void onCreateSuccess(SessionDescription sdp) {}
        @Override public void onCreateFailure(String error) {}
    }

    private final class CreateObserver implements SdpObserver {
        @Override public void onCreateSuccess(SessionDescription description) {
            post(() -> peer.setLocalDescription(new SetObserver(() -> {
                set = true;
                sendAnswer();
            }), description));
        }
        @Override public void onCreateFailure(String error) { post(() -> listener.onFailure(error)); }
        @Override public void onSetSuccess() {}
        @Override public void onSetFailure(String error) {}
    }

    private final class Observer implements PeerConnection.Observer {
        @Override public void onSignalingChange(PeerConnection.SignalingState state) {}
        @Override public void onIceConnectionChange(PeerConnection.IceConnectionState state) {}
        @Override public void onIceConnectionReceivingChange(boolean receiving) {}
        @Override public void onIceGatheringChange(PeerConnection.IceGatheringState state) {
            if (state == PeerConnection.IceGatheringState.COMPLETE) post(() -> {
                gathered = true;
                sendAnswer();
            });
        }
        @Override public void onIceCandidate(IceCandidate candidate) {}
        @Override public void onIceCandidatesRemoved(IceCandidate[] candidates) {}
        @Override public void onAddStream(MediaStream stream) {}
        @Override public void onRemoveStream(MediaStream stream) {}
        @Override public void onDataChannel(DataChannel channel) {}
        @Override public void onRenegotiationNeeded() {}
        @Override public void onConnectionChange(PeerConnection.PeerConnectionState state) {
            if (state == PeerConnection.PeerConnectionState.CONNECTED) post(listener::onConnected);
            if (state == PeerConnection.PeerConnectionState.FAILED) post(() -> listener.onFailure("Test peer connection failed"));
        }
    }

    @Override public void close() {
        closed = true;
        peer.close();
        peer.dispose();
        track.dispose();
        source.dispose();
        factory.dispose();
    }
}
