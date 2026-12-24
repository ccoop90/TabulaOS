package org.tabula.remus;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Context;
import android.content.Intent;
import android.media.AudioAttributes;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.net.ConnectivityManager;
import android.net.LinkAddress;
import android.net.LinkProperties;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.os.Handler;
import android.os.Looper;

import java.io.IOException;
import java.net.Inet4Address;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicReference;

final class VoiceCallTransferSmoke {
    static String run(Instrumentation instrumentation) {
        Context context = instrumentation.getTargetContext();
        Activity activity = null;
        AtomicReference<VoiceCall> voice = new AtomicReference<>();
        AtomicReference<TestRemoteCall> remote = new AtomicReference<>();
        AtomicReference<String> failure = new AtomicReference<>();
        AtomicInteger oldCallbacks = new AtomicInteger();
        AtomicInteger connections = new AtomicInteger();
        CountDownLatch connected = new CountDownLatch(1);
        CountDownLatch focusLost = new CountDownLatch(1);
        AudioManager audio = (AudioManager) context.getSystemService(Context.AUDIO_SERVICE);
        AtomicReference<AudioFocusRequest> otherFocus = new AtomicReference<>();
        try {
            ConnectivityManager manager = (ConnectivityManager) context.getSystemService(Context.CONNECTIVITY_SERVICE);
            Network network = null;
            String address = null;
            for (Network candidate : manager.getAllNetworks()) {
                NetworkCapabilities caps = manager.getNetworkCapabilities(candidate);
                LinkProperties properties = manager.getLinkProperties(candidate);
                if (caps == null || properties == null || !caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)) {
                    continue;
                }
                for (LinkAddress link : properties.getLinkAddresses()) {
                    if (link.getAddress() instanceof Inet4Address && !link.getAddress().isLoopbackAddress()) {
                        network = candidate;
                        address = link.getAddress().getHostAddress();
                        break;
                    }
                }
                if (network != null) break;
            }
            if (network == null) return "No Wi-Fi address for voice transfer test";
            activity = instrumentation.startActivitySync(new Intent(context, MainActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            Network selected = network;
            String ip = address;
            VoiceCall.Listener old = new VoiceCall.Listener() {
                @Override public void onDescription(String type, String sdp) { oldCallbacks.incrementAndGet(); }
                @Override public void onConnected() { oldCallbacks.incrementAndGet(); }
                @Override public void onFailure(String message) { oldCallbacks.incrementAndGet(); }
            };
            VoiceCall.Listener owner = new VoiceCall.Listener() {
                @Override public void onDescription(String type, String sdp) {
                    try {
                        remote.get().answer(sdp);
                    } catch (IOException error) {
                        failure.set(error.toString());
                        connected.countDown();
                    }
                }
                @Override public void onConnected() {
                    if (connections.incrementAndGet() == 2) connected.countDown();
                }
                @Override public void onFailure(String message) {
                    if ("Audio focus was lost.".equals(message) && otherFocus.get() != null) {
                        focusLost.countDown();
                    } else {
                        failure.set(message);
                        connected.countDown();
                        focusLost.countDown();
                    }
                }
            };
            instrumentation.runOnMainSync(() -> {
                try {
                    VoiceCall call = new VoiceCall(context, selected, ip, ip, old);
                    voice.set(call);
                    if (!call.transferListener(old, owner) || call.transferListener(old, old)) {
                        throw new AssertionError("Voice listener transfer failed");
                    }
                    remote.set(new TestRemoteCall(context, ip, new TestRemoteCall.Listener() {
                        @Override public void onDescription(String type, String sdp) {
                            try {
                                call.receiveAnswer(sdp);
                            } catch (IOException error) {
                                failure.set(error.toString());
                                connected.countDown();
                            }
                        }
                        @Override public void onConnected() {
                            if (connections.incrementAndGet() == 2) connected.countDown();
                        }
                        @Override public void onFailure(String message) {
                            failure.set(message);
                            connected.countDown();
                        }
                    }));
                    call.makeOffer();
                } catch (IOException | RuntimeException error) {
                    failure.set(error.toString());
                    connected.countDown();
                }
            });
            try {
                voice.get().transferListener(owner, old);
                return "Off-main-thread voice listener transfer was accepted";
            } catch (IllegalStateException expected) {
                // Voice ownership changes are serialized with main-thread callbacks.
            }
            if (!connected.await(40, TimeUnit.SECONDS) || failure.get() != null) {
                return "Voice call did not connect: " + failure.get();
            }
            instrumentation.runOnMainSync(() -> {
                AudioFocusRequest request = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
                    .setAudioAttributes(new AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_MEDIA).build())
                    .setOnAudioFocusChangeListener(change -> {}, new Handler(Looper.getMainLooper()))
                    .build();
                otherFocus.set(request);
                if (audio.requestAudioFocus(request) != AudioManager.AUDIOFOCUS_REQUEST_GRANTED) {
                    failure.set("Could not request competing audio focus");
                    focusLost.countDown();
                }
            });
            if (!focusLost.await(10, TimeUnit.SECONDS) || failure.get() != null) {
                return "Transferred owner did not receive audio focus loss: " + failure.get();
            }
            if (oldCallbacks.get() != 0) return "Previous voice owner received a callback";
            return "PASS: voice connection and audio focus follow the transferred owner";
        } catch (Exception | AssertionError error) {
            return "Voice transfer test failed: " + error;
        } finally {
            instrumentation.runOnMainSync(() -> {
                VoiceCall call = voice.get();
                if (call != null) {
                    try {
                        call.close();
                    } catch (IOException error) {
                        throw new AssertionError(error);
                    }
                }
                if (remote.get() != null) remote.get().close();
                if (otherFocus.get() != null) audio.abandonAudioFocusRequest(otherFocus.get());
            });
            if (activity != null) {
                Activity finished = activity;
                instrumentation.runOnMainSync(finished::finish);
            }
        }
    }

    private VoiceCallTransferSmoke() {}
}
