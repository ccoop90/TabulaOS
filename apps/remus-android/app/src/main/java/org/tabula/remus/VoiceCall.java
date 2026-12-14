package org.tabula.remus;

import android.content.Context;
import android.media.AudioAttributes;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.NetworkCapabilities;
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
import java.util.Objects;

final class VoiceCall implements Closeable {
    interface Listener {
        void onDescription(String type, String sdp);
        void onConnected();
        void onFailure(String message);
    }

    private static boolean initialized;
    private final Handler main = new Handler(Looper.getMainLooper());
    private Listener listener;
    private final String localAddress;
    private final String remoteAddress;
    private final TurnSettings turn;
    private final AudioManager audioManager;
    private final AudioFocusRequest focus;
    private final ConnectivityManager connectivity;
    private final Network previousNetwork;
    private final int previousAudioMode;
    private final boolean previousSpeaker;
    private PeerConnectionFactory factory;
    private PeerConnection peer;
    private AudioSource source;
    private AudioTrack track;
    private boolean closed;
    private boolean localSet;
    private boolean gatheringComplete;
    private boolean descriptionSent;
    private boolean announcedConnected;
    private boolean networkBound;

    VoiceCall(Context context, Network wifi, String localAddress, String remoteAddress, Listener listener) throws IOException {
        this(context, wifi, localAddress, remoteAddress, null, listener);
    }

    VoiceCall(Context context, Network network, String localAddress, String remoteAddress,
            TurnSettings turn, Listener listener) throws IOException {
        this.listener = Objects.requireNonNull(listener);
        this.localAddress = localAddress;
        this.remoteAddress = remoteAddress;
        this.turn = turn;
        audioManager = (AudioManager) context.getSystemService(Context.AUDIO_SERVICE);
        connectivity = (ConnectivityManager) context.getSystemService(Context.CONNECTIVITY_SERVICE);
        previousNetwork = connectivity.getBoundNetworkForProcess();
        previousAudioMode = audioManager.getMode();
        previousSpeaker = audioManager.isSpeakerphoneOn();
        AudioAttributes attributes = new AudioAttributes.Builder()
            .setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
            .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
            .build();
        focus = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT)
            .setAudioAttributes(attributes)
            .setOnAudioFocusChangeListener(change -> {
                if (change < 0 && !closed) this.listener.onFailure("Audio focus was lost.");
            }, main)
            .build();
        if (audioManager.requestAudioFocus(focus) != AudioManager.AUDIOFOCUS_REQUEST_GRANTED) {
            throw new IOException("Audio focus is unavailable.");
        }
        try {
            Network activeNetwork = connectivity.getActiveNetwork();
            NetworkCapabilities active = activeNetwork == null ? null : connectivity.getNetworkCapabilities(activeNetwork);
            NetworkCapabilities selected = network == null ? null : connectivity.getNetworkCapabilities(network);
            if (network == null || selected == null
                    || (turn == null && !selected.hasTransport(NetworkCapabilities.TRANSPORT_WIFI))
                    || (turn != null && !selected.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET))
                    || (active != null && active.hasTransport(NetworkCapabilities.TRANSPORT_VPN))
                    || (previousNetwork != null && !previousNetwork.equals(network))) {
                throw new IOException("Calling is unavailable on the current network.");
            }
            if (!connectivity.bindProcessToNetwork(network)) throw new IOException("Could not bind call to the selected network.");
            networkBound = true;
            audioManager.setMode(AudioManager.MODE_IN_COMMUNICATION);
            if (!initialized) {
                PeerConnectionFactory.initialize(PeerConnectionFactory.InitializationOptions.builder(context.getApplicationContext())
                    .createInitializationOptions());
                initialized = true;
            }
            PeerConnectionFactory.Options options = new PeerConnectionFactory.Options();
            options.disableNetworkMonitor = true;
            boolean wifiSelected = selected.hasTransport(NetworkCapabilities.TRANSPORT_WIFI);
            options.networkIgnoreMask = PeerConnectionFactory.Options.ADAPTER_TYPE_VPN
                | PeerConnectionFactory.Options.ADAPTER_TYPE_LOOPBACK
                | (wifiSelected
                    ? PeerConnectionFactory.Options.ADAPTER_TYPE_ETHERNET | PeerConnectionFactory.Options.ADAPTER_TYPE_CELLULAR
                    : PeerConnectionFactory.Options.ADAPTER_TYPE_WIFI);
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
            config.continualGatheringPolicy = PeerConnection.ContinualGatheringPolicy.GATHER_ONCE;
            peer = factory.createPeerConnection(config, new Observer());
            if (peer == null) throw new IOException("Could not create call connection.");
            source = factory.createAudioSource(new MediaConstraints());
            track = factory.createAudioTrack("remus-audio", source);
            if (peer.addTrack(track, Collections.singletonList("remus")) == null) {
                throw new IOException("Could not add microphone to call.");
            }
        } catch (IOException | RuntimeException error) {
            try {
                close();
            } catch (IOException closeError) {
                error.addSuppressed(closeError);
            }
            throw new IOException("Could not start audio: " + error.getMessage(), error);
        }
    }

    void makeOffer() {
        peer.createOffer(new CreateObserver(), new MediaConstraints());
    }

    boolean transferListener(Listener expected, Listener replacement) {
        if (Looper.myLooper() != Looper.getMainLooper()) {
            throw new IllegalStateException("Call listener must be transferred on the main thread.");
        }
        Objects.requireNonNull(replacement);
        if (closed) throw new IllegalStateException("Call is closed.");
        if (listener != expected) return false;
        listener = replacement;
        return true;
    }

    void answer(String sdp) throws IOException {
        String checked = restrict(sdp, false);
        peer.setRemoteDescription(new SetObserver(() ->
            peer.createAnswer(new CreateObserver(), new MediaConstraints())),
            new SessionDescription(SessionDescription.Type.OFFER, checked));
    }

    void receiveAnswer(String sdp) throws IOException {
        String checked = restrict(sdp, false);
        peer.setRemoteDescription(new SetObserver(() -> {}), new SessionDescription(SessionDescription.Type.ANSWER, checked));
    }

    void setMuted(boolean muted) {
        if (!closed) track.setEnabled(!muted);
    }

    void setSpeaker(boolean speaker) {
        if (!closed) audioManager.setSpeakerphoneOn(speaker);
    }

    private void maybeSendDescription() {
        if (closed || !localSet || !gatheringComplete || descriptionSent) return;
        try {
            SessionDescription description = peer.getLocalDescription();
            if (description == null) throw new IOException("Call description is unavailable.");
            String sdp = restrict(description.description, true);
            descriptionSent = true;
            listener.onDescription(description.type == SessionDescription.Type.OFFER ? "offer" : "answer", sdp);
        } catch (IOException error) {
            listener.onFailure(error.getMessage());
        }
    }

    private String restrict(String sdp, boolean local) throws IOException {
        return turn == null
            ? CallSdp.restrict(sdp, local ? localAddress : remoteAddress, local)
            : CallSdp.restrictRelay(sdp, turn.address, local);
    }

    private void post(Runnable action) {
        main.post(() -> {
            if (!closed) action.run();
        });
    }

    private final class CreateObserver implements SdpObserver {
        @Override public void onCreateSuccess(SessionDescription description) {
            post(() -> peer.setLocalDescription(new SetObserver(() -> {
                localSet = true;
                maybeSendDescription();
            }), description));
        }
        @Override public void onCreateFailure(String error) { post(() -> listener.onFailure("Call setup failed: " + error)); }
        @Override public void onSetSuccess() {}
        @Override public void onSetFailure(String error) {}
    }

    private final class SetObserver implements SdpObserver {
        private final Runnable success;
        SetObserver(Runnable success) { this.success = success; }
        @Override public void onSetSuccess() { post(success); }
        @Override public void onSetFailure(String error) { post(() -> listener.onFailure("Call setup failed: " + error)); }
        @Override public void onCreateSuccess(SessionDescription description) {}
        @Override public void onCreateFailure(String error) {}
    }

    private final class Observer implements PeerConnection.Observer {
        @Override public void onSignalingChange(PeerConnection.SignalingState state) {}
        @Override public void onIceConnectionChange(PeerConnection.IceConnectionState state) {}
        @Override public void onIceConnectionReceivingChange(boolean receiving) {}
        @Override public void onIceGatheringChange(PeerConnection.IceGatheringState state) {
            if (state == PeerConnection.IceGatheringState.COMPLETE) {
                post(() -> {
                    gatheringComplete = true;
                    maybeSendDescription();
                });
            }
        }
        @Override public void onIceCandidate(IceCandidate candidate) {}
        @Override public void onIceCandidatesRemoved(IceCandidate[] candidates) {}
        @Override public void onAddStream(MediaStream stream) {}
        @Override public void onRemoveStream(MediaStream stream) {}
        @Override public void onDataChannel(DataChannel channel) {}
        @Override public void onRenegotiationNeeded() {}
        @Override public void onConnectionChange(PeerConnection.PeerConnectionState state) {
            post(() -> {
                if (state == PeerConnection.PeerConnectionState.CONNECTED && !announcedConnected) {
                    announcedConnected = true;
                    listener.onConnected();
                } else if (state == PeerConnection.PeerConnectionState.FAILED
                        || state == PeerConnection.PeerConnectionState.DISCONNECTED) {
                    listener.onFailure("Call connection was lost.");
                }
            });
        }
    }

    @Override public void close() throws IOException {
        if (closed) return;
        closed = true;
        if (peer != null) {
            peer.close();
            peer.dispose();
        }
        if (track != null) track.dispose();
        if (source != null) source.dispose();
        if (factory != null) factory.dispose();
        audioManager.setSpeakerphoneOn(previousSpeaker);
        audioManager.setMode(previousAudioMode);
        audioManager.abandonAudioFocusRequest(focus);
        if (networkBound && !connectivity.bindProcessToNetwork(previousNetwork)) {
            throw new IOException("Could not restore the previous network binding.");
        }
    }
}
