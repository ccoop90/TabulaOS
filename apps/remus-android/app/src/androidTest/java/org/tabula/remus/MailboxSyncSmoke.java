package org.tabula.remus;

import android.content.Context;
import android.net.ConnectivityManager;
import android.net.Network;

import java.io.IOException;
import java.security.KeyStore;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.Comparator;
import java.util.HashMap;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.atomic.AtomicLong;
import java.util.function.LongSupplier;
import javax.net.ssl.SSLSocketFactory;

final class MailboxSyncSmoke {
    private static final String ALICE_DB = "mailbox-sync-alice.db";
    private static final String BOB_DB = "mailbox-sync-bob.db";
    private static final String ALICE_ALIAS = "org.tabula.remus.mailbox-sync-alice";
    private static final String BOB_ALIAS = "org.tabula.remus.mailbox-sync-bob";
    private static final String RESTART_DB = "mailbox-call-restart.db";
    private static final String RESTART_ALIAS = "org.tabula.remus.mailbox-call-restart";

    static String prepareCallRestart(Context context) {
        boolean created = false;
        try {
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            if (ConversationStoreSmoke.databaseFilesExist(context.getDatabasePath(RESTART_DB))
                    || keys.containsAlias(RESTART_ALIAS)) {
                return "Call restart test data already exists";
            }
            created = true;
            byte[] aliceKey = new byte[32];
            byte[] bobKey = new byte[32];
            byte[] callId = new byte[16];
            aliceKey[0] = 3;
            bobKey[0] = 9;
            callId[0] = 99;
            try (RemusConnection alice = new RemusConnection(new Events(), aliceKey);
                 RemusConnection bob = new RemusConnection(new Events(), bobKey);
                 ConversationStore store = new ConversationStore(context, RESTART_DB, RESTART_ALIAS)) {
                MailboxSynchronizer sync =
                    new MailboxSynchronizer(alice, store, null, null, System::currentTimeMillis);
                PendingCallInvitations.INSTANCE.queue(sync, ConversationStore.hex(bob.publicKey()), callId);
            }
            created = false;
            return "PASS: prepared call restart pid=" + android.os.Process.myPid();
        } catch (Exception error) {
            return "Call restart setup failed: " + error;
        } finally {
            if (created) cleanupCallRestart(context);
        }
    }

    static String verifyCallRestart(Context context, int previousPid) {
        try {
            if (previousPid <= 0 || previousPid == android.os.Process.myPid()) {
                return "Call restart test did not start a new process";
            }
            byte[] aliceKey = new byte[32];
            byte[] bobKey = new byte[32];
            byte[] callId = new byte[16];
            aliceKey[0] = 3;
            bobKey[0] = 9;
            callId[0] = 99;
            try (RemusConnection alice = new RemusConnection(new Events(), aliceKey);
                 RemusConnection bob = new RemusConnection(new Events(), bobKey);
                 ConversationStore store = new ConversationStore(context, RESTART_DB, RESTART_ALIAS)) {
                List<ConversationStore.Outgoing> pending = store.pendingOutbox();
                if (pending.size() != 1 || pending.get(0).type != OfflinePayload.CALL
                        || !Arrays.equals(pending.get(0).id, callId)) {
                    return "Queued invitation did not survive process death";
                }
                MailboxSynchronizer sync =
                    new MailboxSynchronizer(alice, store, null, null, System::currentTimeMillis);
                PendingCallInvitations.INSTANCE.recover(sync, store);
                pending = store.pendingOutbox();
                if (pending.size() != 1 || pending.get(0).type != OfflinePayload.CALL_CANCEL) {
                    return "Process restart did not replace the invitation with a cancellation";
                }
                ConversationStore.Outgoing cancel = pending.get(0);
                byte[] plaintext = bob.openOffline(alice.publicKey(), cancel.ciphertext);
                try {
                    OfflinePayload payload = OfflinePayload.decode(plaintext, cancel.id);
                    if (payload.type != OfflinePayload.CALL_CANCEL || !Arrays.equals(payload.reference, callId)) {
                        return "Recovered cancellation does not reference the abandoned call";
                    }
                } finally {
                    Arrays.fill(plaintext, (byte) 0);
                }
            }
            return "PASS: process restart recovers an authenticated call cancellation";
        } catch (Exception error) {
            return "Call restart verification failed: " + error;
        } finally {
            cleanupCallRestart(context);
        }
    }

    private static void cleanupCallRestart(Context context) {
        context.deleteDatabase(RESTART_DB);
        try {
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            keys.deleteEntry(RESTART_ALIAS);
        } catch (Exception error) {
            throw new AssertionError("Could not clean up call restart key", error);
        }
    }

    static String run(Context context) {
        return run(context, null, 0, null);
    }

    static String runLive(Context context, String host, int port, String certificate) {
        try {
            return run(context, host, port, RelaySmoke.testTls(certificate).getSocketFactory());
        } catch (Exception error) {
            return "Mailbox TLS test setup failed: " + error;
        }
    }

    private static String run(Context context, String host, int port, SSLSocketFactory factory) {
        boolean setupStarted = false;
        try {
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            if (ConversationStoreSmoke.databaseFilesExist(context.getDatabasePath(ALICE_DB))
                    || ConversationStoreSmoke.databaseFilesExist(context.getDatabasePath(BOB_DB))
                    || keys.containsAlias(ALICE_ALIAS) || keys.containsAlias(BOB_ALIAS)) {
                return "Mailbox test data already exists; refusing to overwrite it";
            }
            setupStarted = true;
            byte[] alicePrivate = new byte[32];
            byte[] bobPrivate = new byte[32];
            alicePrivate[0] = 3;
            bobPrivate[0] = 9;
            try (RemusConnection alice = new RemusConnection(new Events(), alicePrivate);
                 RemusConnection bob = new RemusConnection(new Events(), bobPrivate)) {
                String aliceKey = ConversationStore.hex(alice.publicKey());
                String bobKey = ConversationStore.hex(bob.publicKey());
                Map<String, String> aliceContacts = Map.of(bobKey, "Bob");
                Map<String, String> bobContacts = Map.of(aliceKey, "Alice");
                FakeRelay relay = factory == null ? new FakeRelay() : null;
                Network network = factory == null ? null
                    : ((ConnectivityManager) context.getSystemService(Context.CONNECTIVITY_SERVICE)).getActiveNetwork();
                if (factory != null && network == null) return "No active test network";
                UnreliableGateway aliceClient = new UnreliableGateway(relay == null
                    ? MailboxTransport.gateway(network, alice, host, port, factory) : relay.client(alice.publicKey()));
                UnreliableGateway bobClient = new UnreliableGateway(relay == null
                    ? MailboxTransport.gateway(network, bob, host, port, factory) : relay.client(bob.publicKey()));
                Listener aliceListener = new Listener();
                Listener bobListener = new Listener();
                AtomicLong offset = new AtomicLong();
                LongSupplier now = () -> System.currentTimeMillis() + offset.get();
                try (ConversationStore aliceStore = new ConversationStore(context, ALICE_DB, ALICE_ALIAS)) {
                    MailboxSynchronizer sync = new MailboxSynchronizer(alice, aliceStore, aliceClient, aliceListener, now);
                    sync.queueMessage(bobKey, "queued while offline");
                    try {
                        sync.sync(aliceContacts);
                        return "Sender was accepted before recipient authorized them";
                    } catch (IOException expected) {
                        if (aliceStore.pendingOutbox().size() != 1) return "Offline message was lost";
                        if (aliceClient.puts != 1) return "A failed outgoing message was retried in the same sync";
                    }
                }
                try (ConversationStore aliceStore = new ConversationStore(context, ALICE_DB, ALICE_ALIAS);
                     ConversationStore bobStore = new ConversationStore(context, BOB_DB, BOB_ALIAS)) {
                    MailboxSynchronizer aliceSync = new MailboxSynchronizer(alice, aliceStore, aliceClient, aliceListener, now);
                    MailboxSynchronizer bobSync = new MailboxSynchronizer(bob, bobStore, bobClient, bobListener, now);
                    bobSync.syncCalls(bobContacts);
                    aliceSync.syncCalls(aliceContacts);
                    if (!bobClient.fetch(null).isEmpty() || aliceStore.pendingOutbox().size() != 1) {
                        return "Call-only sync submitted an outgoing message";
                    }
                    offset.addAndGet(MailboxSynchronizer.MESSAGE_RETRY_MS);
                    aliceSync.sync(aliceContacts);
                    offset.addAndGet(-MailboxSynchronizer.MESSAGE_RETRY_MS);
                    if (bobClient.fetch(null).size() != 1 || aliceStore.pendingOutbox().size() != 1) {
                        return "Message was not durably queued for the offline recipient";
                    }
                    bobSync.syncCalls(Collections.emptyMap());
                    if (bobClient.fetch(null).size() != 1) {
                        return "Call-only sync acknowledged a removed contact's message";
                    }
                    bobSync.syncCalls(bobContacts);
                    byte[] callOnlyId = new byte[16];
                    callOnlyId[0] = 49;
                    aliceSync.sendCallEvent(aliceSync.prepareCallInvitation(bobKey, callOnlyId));
                    bobSync.syncCalls(bobContacts);
                    if (bobListener.calls != 1 || !Arrays.equals(bobListener.lastCall, callOnlyId)
                            || bobListener.messages != 0 || bobClient.fetch(null).size() != 1
                            || !bobStore.load(aliceKey, Long.MAX_VALUE).entries.isEmpty()
                            || !bobStore.pendingOutbox().isEmpty()) {
                        return "Call-only sync changed message delivery or failed to ring";
                    }
                    aliceSync.queueCallCancellation(bobKey, callOnlyId);
                    aliceClient.failNextPutAfterStore = true;
                    try {
                        aliceSync.syncCalls(aliceContacts);
                        return "Ambiguous call cancellation failure was ignored";
                    } catch (IOException expected) {
                        if (aliceStore.pendingOutbox().size() != 2 || bobClient.fetch(null).size() != 2) {
                            return "Call cancellation was lost after an ambiguous relay response";
                        }
                    }
                    try (ConversationStore reopened = new ConversationStore(context, ALICE_DB, ALICE_ALIAS)) {
                        MailboxSynchronizer retry = new MailboxSynchronizer(alice, reopened, aliceClient,
                            aliceListener, now);
                        retry.syncCalls(aliceContacts);
                    }
                    if (aliceStore.pendingOutbox().size() != 1 || bobClient.fetch(null).size() != 2) {
                        return "Call cancellation retry was duplicated or not cleared";
                    }
                    bobSync.syncCalls(bobContacts);
                    if (bobListener.endedCalls != 1 || bobClient.fetch(null).size() != 1) {
                        return "Call-only sync lost cancellation or acknowledged a message";
                    }
                    byte[] expiredCancelId = new byte[16];
                    expiredCancelId[0] = 48;
                    aliceSync.queueCallCancellation(bobKey, expiredCancelId);
                    int putsBeforeExpiry = aliceClient.puts;
                    offset.addAndGet(30L * 24 * 60 * 60 * 1000);
                    aliceSync.syncCalls(aliceContacts);
                    offset.addAndGet(-30L * 24 * 60 * 60 * 1000);
                    if (aliceStore.pendingOutbox().size() != 1 || aliceClient.puts != putsBeforeExpiry) {
                        return "Expired call cancellation was not cleared safely";
                    }
                    bobListener.calls = 0;
                    bobListener.endedCalls = 0;
                    bobClient.failNextAck = true;
                    try {
                        bobSync.sync(bobContacts);
                        return "Simulated acknowledgement failure was ignored";
                    } catch (IOException expected) {
                        if (bobListener.messages != 1 || bobStore.load(aliceKey, Long.MAX_VALUE).entries.size() != 1) {
                            return "Incoming message was not saved before acknowledgement";
                        }
                    }
                    aliceSync.syncCalls(aliceContacts);
                    if (aliceListener.receipts != 0 || aliceStore.pendingOutbox().size() != 1
                            || aliceClient.fetch(null).size() != 1) {
                        return "Call-only sync consumed a delivery receipt";
                    }
                    MailboxTransport.Entry lostReceipt = aliceClient.fetch(null).get(0);
                    aliceClient.acknowledge(lostReceipt.sender, lostReceipt.id);
                    aliceSync.sync(aliceContacts);
                    if (aliceStore.pendingOutbox().size() != 1 || aliceListener.receipts != 0) {
                        return "Sender lost its unconfirmed message after a receipt was lost";
                    }
                    bobSync.sync(bobContacts);
                    if (bobListener.messages != 1 || bobStore.load(aliceKey, Long.MAX_VALUE).entries.size() != 1
                            || !bobClient.fetch(null).isEmpty()) {
                        return "Retry duplicated or failed to acknowledge the incoming message";
                    }
                    aliceSync.sync(aliceContacts);
                    if (!aliceStore.pendingOutbox().isEmpty() || aliceListener.receipts != 1) {
                        return "Message retry did not replace the lost delivery receipt";
                    }
                    aliceSync.queueMessage(bobKey, "notification retry");
                    aliceSync.sync(aliceContacts);
                    bobListener.failMessages = true;
                    try {
                        bobSync.sync(bobContacts);
                        return "Notification failure was ignored";
                    } catch (IOException expected) {
                        if (bobListener.messages != 1 || !bobClient.fetch(null).isEmpty()
                                || bobStore.nextNotification(aliceKey) == null) {
                            return "Notification failure lost the saved message or pending notification";
                        }
                    }
                    bobListener.failMessages = false;
                    bobClient.failSetContacts = true;
                    try {
                        bobSync.sync(bobContacts);
                        return "Simulated offline relay was ignored";
                    } catch (IOException expected) {
                        if (bobListener.messages != 2 || bobListener.acceptedId != bobListener.failedId
                                || bobStore.nextNotification(aliceKey) != null) {
                            return "Pending notification was not retried offline with the same identifier";
                        }
                    }
                    bobClient.failSetContacts = false;
                    offset.set(0);
                    byte[] queuedCallId = new byte[16];
                    queuedCallId[0] = 45;
                    aliceSync.queueCallInvitation(bobKey, queuedCallId);
                    aliceClient.failNextPutAfterStore = true;
                    try {
                        aliceSync.syncCalls(aliceContacts);
                        return "Ambiguous call invitation failure was ignored";
                    } catch (IOException expected) {
                        if (aliceStore.pendingOutbox().stream().noneMatch(item ->
                                item.type == OfflinePayload.CALL && Arrays.equals(item.id, queuedCallId))
                                || bobClient.fetch(null).size() != 1) {
                            return "Call invitation was not retained after an ambiguous relay response";
                        }
                    }
                    try (ConversationStore reopened = new ConversationStore(context, ALICE_DB, ALICE_ALIAS)) {
                        new MailboxSynchronizer(alice, reopened, aliceClient, aliceListener, now)
                            .syncCalls(aliceContacts);
                    }
                    bobSync.syncCalls(bobContacts);
                    if (bobListener.calls != 1 || !Arrays.equals(bobListener.lastCall, queuedCallId)) {
                        return "Queued invitation did not survive restart and ring";
                    }
                    aliceSync.syncCalls(aliceContacts);
                    bobSync.syncCalls(bobContacts);
                    if (bobListener.calls != 1) return "Invitation retry rang twice";
                    aliceSync.queueCallCancellation(bobKey, queuedCallId);
                    if (aliceStore.pendingOutbox().stream().anyMatch(item ->
                            item.type == OfflinePayload.CALL && Arrays.equals(item.id, queuedCallId))) {
                        return "Cancellation did not atomically remove the queued invitation";
                    }
                    aliceSync.syncCalls(aliceContacts);
                    bobSync.syncCalls(bobContacts);
                    if (bobListener.endedCalls != 1 || !Arrays.equals(bobListener.lastCall, queuedCallId)) {
                        return "Queued invitation cancellation was not delivered";
                    }
                    byte[] expiredQueuedId = new byte[16];
                    expiredQueuedId[0] = 46;
                    aliceSync.queueCallInvitation(bobKey, expiredQueuedId);
                    int putsBeforeCallExpiry = aliceClient.puts;
                    offset.addAndGet(45_000);
                    aliceSync.syncCalls(aliceContacts);
                    offset.addAndGet(-45_000);
                    if (aliceClient.puts != putsBeforeCallExpiry
                            || aliceStore.pendingOutbox().stream().anyMatch(item ->
                                item.type == OfflinePayload.CALL && Arrays.equals(item.id, expiredQueuedId))) {
                        return "Expired queued invitation was sent or retained";
                    }
                    byte[] cancelledFirstId = new byte[16];
                    cancelledFirstId[0] = 47;
                    MailboxSynchronizer.CallEvent inFlight = aliceSync.prepareCallInvitation(bobKey, cancelledFirstId);
                    aliceSync.queueCallInvitation(bobKey, cancelledFirstId);
                    aliceSync.queueCallCancellation(bobKey, cancelledFirstId);
                    aliceSync.syncCalls(aliceContacts);
                    Thread.sleep(5);
                    aliceSync.sendCallEvent(inFlight);
                    bobSync.syncCalls(bobContacts);
                    if (bobListener.calls != 1 || bobListener.endedCalls != 2) {
                        return "An invitation arriving after its cancellation rang";
                    }
                    PendingCallInvitations owner = new PendingCallInvitations();
                    byte[] abandonedId = new byte[16];
                    abandonedId[0] = 44;
                    owner.queue(aliceSync, bobKey, abandonedId);
                    try {
                        owner.cancel(aliceSync, aliceKey, abandonedId);
                        return "Wrong contact cancelled a caller's invitation";
                    } catch (IOException expected) {
                        // The original invitation must remain owned and sendable.
                    }
                    owner.recover(aliceSync, aliceStore);
                    aliceSync.syncCalls(aliceContacts);
                    bobSync.syncCalls(bobContacts);
                    if (bobListener.calls != 2 || !Arrays.equals(bobListener.lastCall, abandonedId)) {
                        return "Recovery cancelled an invitation owned by a live caller";
                    }
                    PendingCallInvitations restarted = new PendingCallInvitations();
                    try (ConversationStore reopened = new ConversationStore(context, ALICE_DB, ALICE_ALIAS)) {
                        MailboxSynchronizer retry =
                            new MailboxSynchronizer(alice, reopened, aliceClient, aliceListener, now);
                        restarted.recover(retry, reopened);
                        restarted.recover(retry, reopened);
                        List<ConversationStore.Outgoing> pending = reopened.pendingOutbox();
                        if (pending.stream().anyMatch(item -> item.type == OfflinePayload.CALL)
                                || pending.stream().filter(item -> item.type == OfflinePayload.CALL_CANCEL).count() != 1) {
                            return "Restart did not replace an abandoned invitation with one cancellation";
                        }
                        aliceClient.failNextPutAfterStore = true;
                        try {
                            retry.syncCalls(aliceContacts);
                            return "Ambiguous recovered cancellation failure was ignored";
                        } catch (IOException expected) {
                            if (reopened.pendingOutbox().stream()
                                    .noneMatch(item -> item.type == OfflinePayload.CALL_CANCEL)) {
                                return "Recovered cancellation was lost during submission";
                            }
                        }
                        retry.syncCalls(aliceContacts);
                    }
                    bobSync.syncCalls(bobContacts);
                    if (bobListener.endedCalls != 3 || !Arrays.equals(bobListener.lastCall, abandonedId)
                            || aliceStore.pendingOutbox().stream()
                                .anyMatch(item -> item.type == OfflinePayload.CALL_CANCEL)) {
                        return "Abandoned call was not cancelled after restart";
                    }
                    byte[] completedId = new byte[16];
                    completedId[0] = 43;
                    owner.queue(aliceSync, bobKey, completedId);
                    owner.finish(aliceStore, bobKey, completedId);
                    restarted.recover(aliceSync, aliceStore);
                    if (aliceStore.pendingOutbox().stream().anyMatch(item ->
                            item.type == OfflinePayload.CALL || item.type == OfflinePayload.CALL_CANCEL)) {
                        return "A completed call was recovered as abandoned";
                    }
                    byte[] cancelledByCaller = new byte[16];
                    cancelledByCaller[0] = 42;
                    owner.queue(aliceSync, bobKey, cancelledByCaller);
                    owner.cancel(aliceSync, bobKey, cancelledByCaller);
                    restarted.recover(aliceSync, aliceStore);
                    if (aliceStore.pendingOutbox().stream().anyMatch(item -> item.type == OfflinePayload.CALL)
                            || aliceStore.pendingOutbox().stream()
                                .filter(item -> item.type == OfflinePayload.CALL_CANCEL).count() != 1) {
                        return "Caller cancellation was not durable or was duplicated";
                    }
                    aliceSync.syncCalls(aliceContacts);
                    bobSync.syncCalls(bobContacts);
                    bobListener.calls = 0;
                    bobListener.endedCalls = 0;
                    byte[] callId = new byte[16];
                    callId[0] = 50;
                    MailboxSynchronizer.CallEvent invite = aliceSync.prepareCallInvitation(bobKey, callId);
                    aliceSync.sendCallEvent(invite);
                    aliceSync.sendCallEvent(invite);
                    bobClient.failNextAck = true;
                    try {
                        bobSync.sync(bobContacts);
                        return "Call acknowledgement failure was ignored";
                    } catch (IOException expected) {
                        if (bobListener.calls != 1 || !Arrays.equals(bobListener.lastCall, callId)) {
                            return "Incoming call was not delivered before acknowledgement retry: "
                                + expected + ", cause=" + expected.getCause() + ", calls=" + bobListener.calls;
                        }
                    }
                    bobSync.sync(bobContacts);
                    if (bobListener.calls != 1) return "Call replay rang twice";
                    aliceSync.sendCallEvent(aliceSync.prepareCallCancellation(bobKey, callId));
                    bobSync.sync(bobContacts);
                    if (bobListener.endedCalls != 1 || !Arrays.equals(bobListener.lastCall, callId)) {
                        return "Call cancellation was not delivered";
                    }
                    byte[] earlyId = callId.clone();
                    earlyId[0]++;
                    aliceSync.sendCallEvent(aliceSync.prepareCallCancellation(bobKey, earlyId));
                    Thread.sleep(5);
                    aliceSync.sendCallEvent(aliceSync.prepareCallInvitation(bobKey, earlyId));
                    bobSync.sync(bobContacts);
                    if (bobListener.calls != 1 || bobListener.endedCalls != 2) {
                        return "Out-of-order cancellation allowed a call to ring";
                    }
                    byte[] staleId = callId.clone();
                    staleId[0] += 2;
                    MailboxSynchronizer.CallEvent stale = aliceSync.prepareCallInvitation(bobKey, staleId);
                    aliceSync.sendCallEvent(stale);
                    offset.addAndGet(45_000);
                    try {
                        aliceSync.sendCallEvent(stale);
                        return "Expired invitation was submitted";
                    } catch (IOException expected) {
                        bobSync.sync(bobContacts);
                        if (bobListener.calls != 1) return "Expired invitation rang";
                    }
                    offset.set(0);
                    byte[] retryId = callId.clone();
                    retryId[0] += 3;
                    aliceSync.sendCallEvent(aliceSync.prepareCallInvitation(bobKey, retryId));
                    bobListener.failCalls = true;
                    try {
                        bobSync.sync(bobContacts);
                        return "Call notification failure was ignored";
                    } catch (IOException expected) {
                        if (bobListener.calls != 1 || bobStore.nextCallAlert(aliceKey, now.getAsLong(), true) == null) {
                            return "Failed call alert was not retained";
                        }
                    }
                    bobListener.failCalls = false;
                    bobClient.failSetContacts = true;
                    try {
                        bobSync.sync(bobContacts);
                        return "Simulated offline relay was ignored";
                    } catch (IOException expected) {
                        if (bobListener.calls != 1) return "Pending call rang without checking cancellation";
                    }
                    bobClient.failSetContacts = false;
                    bobSync.sync(bobContacts);
                    if (bobListener.calls != 2 || !Arrays.equals(bobListener.lastCall, retryId)) {
                        return "Call alert was not retried";
                    }
                    offset.addAndGet(45_000);
                    bobClient.failSetContacts = true;
                    try {
                        bobSync.sync(bobContacts);
                        return "Simulated offline relay was ignored";
                    } catch (IOException expected) {
                        if (bobListener.endedCalls != 3 || !Arrays.equals(bobListener.lastCall, retryId)) {
                            return "Expired call alert was not ended offline";
                        }
                    }
                    bobClient.failSetContacts = false;
                    offset.set(0);
                    byte[] futureId = callId.clone();
                    futureId[0] += 4;
                    MailboxSynchronizer futureAlice = new MailboxSynchronizer(alice, aliceStore, aliceClient,
                        aliceListener, () -> now.getAsLong() + 29_000);
                    futureAlice.sendCallEvent(futureAlice.prepareCallInvitation(bobKey, futureId));
                    bobSync.sync(bobContacts);
                    if (bobListener.calls != 3 || bobListener.lastExpires > now.getAsLong() + 45_000) {
                        return "Clock skew extended the incoming call timeout";
                    }
                    futureAlice.sendCallEvent(futureAlice.prepareCallCancellation(bobKey, futureId));
                    bobSync.sync(bobContacts);
                    byte[] invalid = new byte[96];
                    for (int i = 0; i < 32; i++) {
                        byte[] badId = new byte[16];
                        badId[0] = (byte) 0xff;
                        badId[1] = (byte) i;
                        aliceClient.put(bob.publicKey(), badId, invalid);
                    }
                    Thread.sleep(5);
                    aliceSync.queueMessage(bobKey, "after invalid records");
                    aliceSync.sync(aliceContacts);
                    try {
                        bobSync.sync(bobContacts);
                        return "Invalid mailbox records were not reported";
                    } catch (IOException expected) {
                        if (bobListener.messages != 3 || bobStore.load(aliceKey, Long.MAX_VALUE).entries.size() != 3
                                || bobClient.fetch(null).size() != 32) {
                            return "Invalid records blocked a later message or were discarded";
                        }
                    }
                    try {
                        bobSync.sync(bobContacts);
                        return "Invalid mailbox records were not retained for retry";
                    } catch (IOException expected) {
                        if (bobListener.messages != 3) return "Mailbox retry duplicated a later message";
                    }
                    bobClient.reverseNextPage = true;
                    try {
                        bobSync.sync(bobContacts);
                        return "Out-of-order mailbox page was accepted";
                    } catch (IOException expected) {
                        if (!"Mailbox records are out of order".equals(expected.getMessage())) {
                            return "Unexpected out-of-order page failure: " + expected;
                        }
                    }
                    if (relay != null) {
                        for (int i = 0; i < 32; i++) {
                            byte[] badId = new byte[16];
                            badId[0] = (byte) 0xff;
                            badId[1] = (byte) i;
                            bobClient.acknowledge(alice.publicKey(), badId);
                        }
                        try (RemusConnection other = new RemusConnection(new Events())) {
                            Map<String, String> manyContacts = Map.of(aliceKey, "Alice",
                                ConversationStore.hex(other.publicKey()), "Other");
                            bobSync.syncCalls(manyContacts);
                            FakeRelay.Client otherClient = relay.client(other.publicKey());
                            for (int i = 0; i < 511; i++) {
                                byte[] id = new byte[16];
                                java.nio.ByteBuffer.wrap(id).putInt(i);
                                RemusConnection sender = i % 2 == 0 ? other : alice;
                                byte[] plaintext = OfflinePayload.message(id, now.getAsLong(), "queued").encode();
                                try {
                                    byte[] encrypted = sender.sealOffline(bob.publicKey(), plaintext);
                                    if (sender == alice) aliceClient.put(bob.publicKey(), id, encrypted);
                                    else otherClient.put(bob.publicKey(), id, encrypted);
                                } finally {
                                    Arrays.fill(plaintext, (byte) 0);
                                }
                            }
                            byte[] lastCallId = new byte[16];
                            lastCallId[0] = 100;
                            aliceSync.sendCallEvent(aliceSync.prepareCallInvitation(bobKey, lastCallId));
                            int previousCalls = bobListener.calls;
                            int previousMessages = bobListener.messages;
                            bobSync.syncCalls(manyContacts);
                            if (bobListener.calls != previousCalls + 1
                                    || !Arrays.equals(bobListener.lastCall, lastCallId)
                                    || bobListener.messages != previousMessages) {
                                return "Call behind a full mailbox was not delivered without consuming messages";
                            }
                        }
                    }
                }
            }
            return "PASS: offline queue, restart, delivery, authenticated receipt and acknowledgement retry";
        } catch (Exception error) {
            android.util.Log.e("MailboxSyncSmoke", "Mailbox synchronization test failed", error);
            return "Mailbox synchronization test failed: " + error;
        } finally {
            if (setupStarted) {
                context.deleteDatabase(ALICE_DB);
                context.deleteDatabase(BOB_DB);
                try {
                    KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
                    keys.load(null);
                    keys.deleteEntry(ALICE_ALIAS);
                    keys.deleteEntry(BOB_ALIAS);
                } catch (Exception error) {
                    throw new AssertionError("Could not clean up mailbox test keys", error);
                }
            }
        }
    }

    private static final class Events implements RemusConnection.Listener {
        @Override public void onConnected() {}
        @Override public void onMessage(String text) {}
        @Override public void onError(String error) {}
        @Override public void onClosed() {}
    }

    private static final class Listener implements MailboxSynchronizer.Listener {
        int messages;
        int receipts;
        boolean failMessages;
        long failedId;
        long acceptedId;
        int calls;
        int endedCalls;
        byte[] lastCall;
        boolean failCalls;
        long lastExpires;
        @Override public void onMessage(String peer, long messageId, String text) throws IOException {
            if (failMessages) {
                if (failedId != 0 && failedId != messageId) throw new AssertionError("Notification ID changed");
                failedId = messageId;
                throw new IOException("Simulated notification failure");
            }
            acceptedId = messageId;
            messages++;
        }
        @Override public void onReceipt(String peer) { receipts++; }
        @Override public void onRemovedContact() { throw new AssertionError("Unexpected removed contact"); }
        @Override public void onIncomingCall(String peer, byte[] callId, long expires) throws IOException {
            if (failCalls) throw new IOException("Simulated call notification failure");
            calls++;
            lastCall = callId.clone();
            lastExpires = expires;
        }
        @Override public void onCallEnded(String peer, byte[] callId) {
            endedCalls++;
            lastCall = callId.clone();
        }
    }

    private static final class FakeRelay {
        private final Map<String, Set<String>> authorized = new HashMap<>();
        private final Map<String, LinkedHashMap<String, MailboxTransport.Entry>> mailboxes = new HashMap<>();
        private long created = System.currentTimeMillis();
        private final Comparator<MailboxTransport.Entry> order = Comparator
            .comparingLong((MailboxTransport.Entry entry) -> entry.created)
            .thenComparing(entry -> ConversationStore.hex(entry.sender))
            .thenComparing(entry -> ConversationStore.hex(entry.id));

        Client client(byte[] key) { return new Client(key); }
        final class Client implements MailboxSynchronizer.Gateway {
            final byte[] key;
            Client(byte[] key) { this.key = key.clone(); }

            @Override public void setContacts(List<byte[]> contacts) {
                Set<String> allowed = new HashSet<>();
                for (byte[] contact : contacts) allowed.add(ConversationStore.hex(contact));
                authorized.put(ConversationStore.hex(key), allowed);
            }

            @Override public void put(byte[] recipient, byte[] id, byte[] ciphertext) throws IOException {
                String to = ConversationStore.hex(recipient);
                String from = ConversationStore.hex(key);
                if (!authorized.getOrDefault(to, Set.of()).contains(from)) throw new IOException("Not authorized");
                LinkedHashMap<String, MailboxTransport.Entry> mailbox = mailboxes.computeIfAbsent(to, ignored -> new LinkedHashMap<>());
                String item = from + ConversationStore.hex(id);
                MailboxTransport.Entry previous = mailbox.get(item);
                if (previous != null && !Arrays.equals(previous.ciphertext, ciphertext)) throw new IOException("ID conflict");
                if (previous == null) mailbox.put(item,
                    new MailboxTransport.Entry(key.clone(), id.clone(), ++created, ciphertext.clone()));
            }

            @Override public List<MailboxTransport.Entry> fetch(MailboxTransport.Entry after) {
                List<MailboxTransport.Entry> entries = new ArrayList<>(
                    mailboxes.getOrDefault(ConversationStore.hex(key), new LinkedHashMap<>()).values());
                entries.sort(order);
                List<MailboxTransport.Entry> result = new ArrayList<>();
                for (MailboxTransport.Entry entry : entries) {
                    if (after == null || order.compare(entry, after) > 0) result.add(entry);
                    if (result.size() == 32) break;
                }
                return result;
            }

            @Override public void acknowledge(byte[] sender, byte[] id) throws IOException {
                LinkedHashMap<String, MailboxTransport.Entry> mailbox = mailboxes.get(ConversationStore.hex(key));
                if (mailbox != null) mailbox.remove(ConversationStore.hex(sender) + ConversationStore.hex(id));
            }
        }
    }

    private static final class UnreliableGateway implements MailboxSynchronizer.Gateway {
        final MailboxSynchronizer.Gateway delegate;
        boolean failNextAck;
        boolean failSetContacts;
        boolean failNextPutAfterStore;
        boolean reverseNextPage;
        int puts;

        UnreliableGateway(MailboxSynchronizer.Gateway delegate) { this.delegate = delegate; }
        @Override public void setContacts(List<byte[]> contacts) throws IOException {
            if (failSetContacts) throw new IOException("Simulated offline relay");
            delegate.setContacts(contacts);
        }
        @Override public void put(byte[] recipient, byte[] id, byte[] ciphertext) throws IOException {
            puts++;
            delegate.put(recipient, id, ciphertext);
            if (failNextPutAfterStore) {
                failNextPutAfterStore = false;
                throw new IOException("Simulated lost relay response");
            }
        }
        @Override public List<MailboxTransport.Entry> fetch(MailboxTransport.Entry after) throws IOException {
            List<MailboxTransport.Entry> entries = delegate.fetch(after);
            if (reverseNextPage) {
                reverseNextPage = false;
                Collections.reverse(entries);
            }
            return entries;
        }
        @Override public void acknowledge(byte[] sender, byte[] id) throws IOException {
            if (failNextAck) {
                failNextAck = false;
                throw new IOException("Simulated network interruption");
            }
            delegate.acknowledge(sender, id);
        }
    }

    private MailboxSyncSmoke() {}
}
