package org.tabula.remus;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Context;
import android.content.Intent;
import android.net.ConnectivityManager;
import android.net.LinkAddress;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.os.SystemClock;

import org.webrtc.PeerConnection;
import org.webrtc.RTCStats;

import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.lang.reflect.Field;
import java.net.Inet4Address;
import java.net.Socket;
import java.util.concurrent.BlockingQueue;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;

/** A call with the Linux client, which passes on both descriptions over a local connection. */
final class NativeCallSmoke {
    private static final int TIMEOUT_SECONDS = 20;

    private interface Action {
        void run() throws Exception;
    }

    static String run(Instrumentation instrumentation, int port, boolean calling) {
        Context context = instrumentation.getTargetContext();
        ConnectivityManager manager = context.getSystemService(ConnectivityManager.class);
        Network wifi = null;
        String address = null;
        for (Network network : manager.getAllNetworks()) {
            NetworkCapabilities capabilities = manager.getNetworkCapabilities(network);
            if (capabilities == null || !capabilities.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)) continue;
            for (LinkAddress link : manager.getLinkProperties(network).getLinkAddresses()) {
                if (link.getAddress() instanceof Inet4Address) {
                    wifi = network;
                    address = link.getAddress().getHostAddress();
                }
            }
        }
        if (wifi == null) return "No Wi-Fi IPv4 address";
        Network network = wifi;
        String local = address;
        BlockingQueue<String> events = new LinkedBlockingQueue<>();
        VoiceCall[] call = new VoiceCall[1];
        // Only the app in front may use the sound.
        Activity activity = instrumentation.startActivitySync(new Intent(context, MainActivity.class)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
        try (Socket socket = new Socket("127.0.0.1", port)) {
            socket.setSoTimeout(TIMEOUT_SECONDS * 1000);
            DataInputStream input = new DataInputStream(socket.getInputStream());
            DataOutputStream output = new DataOutputStream(socket.getOutputStream());
            output.writeUTF(local);
            String remote = input.readUTF();
            onMain(instrumentation, () -> {
                call[0] = new VoiceCall(context, network, local, remote, new VoiceCall.Listener() {
                    @Override public void onDescription(String type, String sdp) { events.add(sdp); }
                    @Override public void onConnected() { events.add("connected"); }
                    @Override public void onFailure(String message) { events.add("failed: " + message); }
                });
                if (calling) call[0].makeOffer();
            });
            if (calling) {
                output.writeUTF(next(events, "v=0"));
                String answer = input.readUTF();
                onMain(instrumentation, () -> call[0].receiveAnswer(answer));
            } else {
                String offer = input.readUTF();
                onMain(instrumentation, () -> call[0].answer(offer));
                output.writeUTF(next(events, "v=0"));
            }
            next(events, "connected");
            double level = loudness(call[0]);
            output.writeUTF("heard " + level);
            input.readUTF();
            return "PASS: a call with the Linux client carried its sound at level " + level;
        } catch (Exception error) {
            return "Call with the Linux client failed: " + error + " " + events;
        } finally {
            try {
                onMain(instrumentation, () -> {
                    if (call[0] != null) call[0].close();
                    activity.finish();
                });
            } catch (Exception ignored) {
                // The result above says more.
            }
        }
    }

    private static void onMain(Instrumentation instrumentation, Action action) throws Exception {
        Exception[] failure = new Exception[1];
        instrumentation.runOnMainSync(() -> {
            try {
                action.run();
            } catch (Exception error) {
                failure[0] = error;
            }
        });
        if (failure[0] != null) throw failure[0];
    }

    private static String next(BlockingQueue<String> events, String start) throws Exception {
        String event = events.poll(TIMEOUT_SECONDS, TimeUnit.SECONDS);
        if (event == null || !event.startsWith(start)) throw new IOException("Expected " + start + ", got " + event);
        return event;
    }

    /** Waits until the call plays something loud. */
    private static double loudness(VoiceCall call) throws Exception {
        Field field = VoiceCall.class.getDeclaredField("peer");
        field.setAccessible(true);
        PeerConnection peer = (PeerConnection) field.get(call);
        long deadline = SystemClock.uptimeMillis() + TIMEOUT_SECONDS * 1000;
        while (SystemClock.uptimeMillis() < deadline) {
            BlockingQueue<Double> levels = new LinkedBlockingQueue<>();
            peer.getStats(report -> {
                double level = 0;
                for (RTCStats stats : report.getStatsMap().values()) {
                    Object value = stats.getMembers().get("audioLevel");
                    if (stats.getType().equals("inbound-rtp") && value != null) level = (Double) value;
                }
                levels.add(level);
            });
            Double level = levels.poll(TIMEOUT_SECONDS, TimeUnit.SECONDS);
            if (level != null && level > 0.1) return level;
            Thread.sleep(100);
        }
        throw new IOException("The call stayed silent");
    }

    private NativeCallSmoke() {}
}
