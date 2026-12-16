package org.tabula.remus;

import android.annotation.SuppressLint;
import android.app.NotificationManager;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.os.Build;

import java.io.IOException;
import java.security.KeyStore;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.UUID;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;

final class CallNotificationDeliverySmoke {
    private static final String DATABASE = "call-notification-delivery-smoke.db";
    private static final String ALIAS = "org.tabula.remus.call-notification-delivery-smoke";

    @SuppressLint("UnspecifiedRegisterReceiverFlag")
    static String run(Context context) {
        String channel = "remus-test-call-delivery-" + UUID.randomUUID();
        NotificationManager manager = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
        CallNotifications notifications = new CallNotifications(context, channel);
        byte[] callId = new byte[16];
        callId[0] = 9;
        String peer = null;
        boolean setupStarted = false;
        BroadcastReceiver receiver = null;
        try {
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            if (ConversationStoreSmoke.databaseFilesExist(context.getDatabasePath(DATABASE)) || keys.containsAlias(ALIAS)) {
                return "Call notification test data already exists";
            }
            setupStarted = true;
            try (RemusConnection alice = new RemusConnection(new Events());
                 RemusConnection bob = new RemusConnection(new Events());
                 ConversationStore store = new ConversationStore(context, DATABASE, ALIAS)) {
                peer = ConversationStore.hex(alice.publicKey());
                TestGateway relay = new TestGateway();
                Map<String, String> contacts = Map.of(peer, "Alice");
                CountDownLatch ended = new CountDownLatch(1);
                AtomicReference<String> endedPeer = new AtomicReference<>();
                AtomicReference<byte[]> endedId = new AtomicReference<>();
                receiver = new BroadcastReceiver() {
                    @Override public void onReceive(Context unused, Intent intent) {
                        endedPeer.set(intent.getStringExtra(CallNotifications.EXTRA_PEER));
                        endedId.set(intent.getByteArrayExtra(CallNotifications.EXTRA_CALL_ID));
                        ended.countDown();
                    }
                };
                IntentFilter filter = new IntentFilter(CallListeningService.ACTION_CALL_ENDED);
                if (Build.VERSION.SDK_INT >= 33) {
                    context.registerReceiver(receiver, filter, CallListeningService.EVENT_PERMISSION, null,
                        Context.RECEIVER_NOT_EXPORTED);
                } else {
                    context.registerReceiver(receiver, filter, CallListeningService.EVENT_PERMISSION, null);
                }
                BackgroundDeliveryListener.State state = new BackgroundDeliveryListener.State() {
                    @Override public boolean running() { return true; }
                    @Override public boolean notificationsAvailable() { return true; }
                    @Override public Map<String, String> contacts() { return contacts; }
                };
                BackgroundDeliveryListener listener = new BackgroundDeliveryListener(context, new Object(), state,
                    contacts, notifications, new MessageNotifications(context));
                MailboxSynchronizer sync = new MailboxSynchronizer(bob, store, relay, listener, System::currentTimeMillis);
                long now = System.currentTimeMillis();
                relay.add(alice, bob.publicKey(), OfflinePayload.call(callId, now), now);
                relay.failNextAck = true;
                try {
                    sync.sync(contacts);
                    return "Call acknowledgement failure was ignored";
                } catch (IOException expected) {
                    if (CallNotificationSmoke.waitForCount(manager, channel, 1).size() != 1) {
                        return "Encrypted call did not produce a notification";
                    }
                }
                sync.sync(contacts);
                if (CallNotificationSmoke.waitForCount(manager, channel, 1).size() != 1) {
                    return "Call retry duplicated the notification";
                }
                byte[] cancelId = callId.clone();
                cancelId[0]++;
                now = System.currentTimeMillis();
                relay.add(alice, bob.publicKey(), OfflinePayload.cancelCall(cancelId, now, callId), now);
                sync.sync(contacts);
                if (!CallNotificationSmoke.waitForCount(manager, channel, 0).isEmpty()) {
                    return "Encrypted cancellation did not dismiss the notification";
                }
                if (!ended.await(5, TimeUnit.SECONDS) || !peer.equals(endedPeer.get())
                        || !Arrays.equals(callId, endedId.get())) {
                    return "Encrypted cancellation did not reach the protected call event receiver";
                }
                byte[] racingId = new byte[16];
                racingId[0] = 12;
                long racingTime = System.currentTimeMillis();
                relay.add(alice, bob.publicKey(), OfflinePayload.call(racingId, racingTime), racingTime);
                CountDownLatch showing = new CountDownLatch(1);
                CountDownLatch release = new CountDownLatch(1);
                CountDownLatch claiming = new CountDownLatch(1);
                AtomicReference<Exception> raceError = new AtomicReference<>();
                MailboxSynchronizer.Listener delayed = new MailboxSynchronizer.Listener() {
                    @Override public void onIncomingCall(String contact, byte[] id, long expires) throws IOException {
                        showing.countDown();
                        try {
                            if (!release.await(5, TimeUnit.SECONDS)) throw new IOException("Call display timed out");
                        } catch (InterruptedException error) {
                            Thread.currentThread().interrupt();
                            throw new IOException("Call display interrupted", error);
                        }
                        listener.onIncomingCall(contact, id, expires);
                    }
                    @Override public void onCallEnded(String contact, byte[] id) throws IOException {
                        listener.onCallEnded(contact, id);
                    }
                    @Override public void onMessage(String contact, long id, String text) throws IOException {
                        listener.onMessage(contact, id, text);
                    }
                    @Override public void onReceipt(String contact) { listener.onReceipt(contact); }
                    @Override public void onRemovedContact() { listener.onRemovedContact(); }
                };
                MailboxSynchronizer racingSync =
                    new MailboxSynchronizer(bob, store, relay, delayed, System::currentTimeMillis);
                Thread display = new Thread(() -> {
                    try {
                        racingSync.sync(contacts);
                    } catch (Exception error) {
                        raceError.compareAndSet(null, error);
                    }
                });
                String caller = peer;
                Thread claim = new Thread(() -> {
                    claiming.countDown();
                    try {
                        synchronized (ConversationStore.CALL_ALERT_LOCK) {
                            long time = System.currentTimeMillis();
                            if (store.claimLiveCall(caller, racingId, time, time + 30_000) == null) {
                                throw new IOException("Could not claim live call");
                            }
                            notifications.cancel(caller, racingId);
                        }
                    } catch (Exception error) {
                        raceError.compareAndSet(null, error);
                    }
                });
                display.start();
                try {
                    if (!showing.await(5, TimeUnit.SECONDS)) return "Call display did not start";
                    claim.start();
                    if (!claiming.await(5, TimeUnit.SECONDS)) return "Live claim did not start";
                    long deadline = android.os.SystemClock.uptimeMillis() + 3000;
                    while (claim.isAlive() && claim.getState() != Thread.State.BLOCKED
                            && android.os.SystemClock.uptimeMillis() < deadline) Thread.sleep(10);
                } finally {
                    release.countDown();
                    display.join(5000);
                    if (claim.isAlive()) claim.join(5000);
                }
                if (display.isAlive() || claim.isAlive() || raceError.get() != null
                        || !CallNotificationSmoke.waitForCount(manager, channel, 0).isEmpty()) {
                    return "Live call and notification race left an alert: " + raceError.get();
                }
                return "PASS: encrypted call notification, acknowledgement retry and cancellation event";
            }
        } catch (Exception error) {
            return "Call notification delivery test failed: " + error;
        } finally {
            if (receiver != null) context.unregisterReceiver(receiver);
            if (peer != null) {
                try {
                    notifications.cancel(peer, callId);
                } catch (IOException error) {
                    throw new AssertionError("Could not clean up call notification", error);
                }
            }
            manager.deleteNotificationChannel(channel);
            if (setupStarted) {
                context.deleteDatabase(DATABASE);
                try {
                    KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
                    keys.load(null);
                    keys.deleteEntry(ALIAS);
                } catch (Exception error) {
                    throw new AssertionError("Could not clean up test key", error);
                }
            }
        }
    }

    private static final class TestGateway implements MailboxSynchronizer.Gateway {
        final Map<String, MailboxTransport.Entry> entries = new LinkedHashMap<>();
        boolean failNextAck;

        void add(RemusConnection sender, byte[] recipient, OfflinePayload payload, long created) throws IOException {
            byte[] plaintext = payload.encode();
            try {
                entries.put(ConversationStore.hex(payload.id), new MailboxTransport.Entry(sender.publicKey(),
                    payload.id.clone(), created, sender.sealOffline(recipient, plaintext)));
            } finally {
                Arrays.fill(plaintext, (byte) 0);
            }
        }
        @Override public void setContacts(List<byte[]> contacts) {}
        @Override public void put(byte[] recipient, byte[] id, byte[] ciphertext) throws IOException {
            throw new IOException("Unexpected outgoing message");
        }
        @Override public List<MailboxTransport.Entry> fetch(MailboxTransport.Entry after) throws IOException {
            if (after != null) throw new IOException("Unexpected extra mailbox page");
            return new ArrayList<>(entries.values());
        }
        @Override public void acknowledge(byte[] sender, byte[] id) throws IOException {
            if (failNextAck) {
                failNextAck = false;
                throw new IOException("Simulated interruption");
            }
            entries.remove(ConversationStore.hex(id));
        }
    }

    private static final class Events implements RemusConnection.Listener {
        @Override public void onConnected() {}
        @Override public void onMessage(String text) {}
        @Override public void onError(String error) {}
        @Override public void onClosed() {}
    }

    private CallNotificationDeliverySmoke() {}
}
