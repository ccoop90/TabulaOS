package org.tabula.remus;

import android.content.ContentValues;
import android.content.Context;
import android.database.Cursor;
import android.database.sqlite.SQLiteDatabase;

import java.io.File;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.security.GeneralSecurityException;
import java.security.KeyStore;
import java.util.Arrays;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicReference;

final class ConversationStoreSmoke {
    private static final String DATABASE = "conversation-smoke.db";
    private static final String ALIAS = "org.tabula.remus.conversation-smoke";

    static String run(Context context) {
        File database = context.getDatabasePath(DATABASE);
        try {
            KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
            keys.load(null);
            if (databaseFilesExist(database) || keys.containsAlias(ALIAS)) {
                return "Conversation test data already exists; refusing to overwrite it";
            }
            try {
                String first = "12".repeat(32);
                String second = "34".repeat(32);
                String third = "56".repeat(32);
                String legacy = "78".repeat(32);
                byte[] outgoingId = new byte[16];
                byte[] legacyId = new byte[16];
                legacyId[0] = 31;
                long queuedAt = System.currentTimeMillis();
                byte[] incomingId = new byte[16];
                incomingId[0] = 1;
                byte[] receiptId = new byte[16];
                receiptId[0] = 10;
                byte[] secondReceiptId = new byte[16];
                secondReceiptId[0] = 11;
                byte[] callId = new byte[16];
                callId[0] = 20;
                byte[] cancelId = new byte[16];
                cancelId[0] = 21;
                byte[] earlyCallId = new byte[16];
                earlyCallId[0] = 22;
                byte[] earlyCancelId = new byte[16];
                earlyCancelId[0] = 23;
                byte[] ciphertext = new byte[120];
                Arrays.fill(ciphertext, (byte) 7);
                try (ConversationStore store = new ConversationStore(context, DATABASE, ALIAS)) {
                    store.queueCallInvitation(third, callId, 100, ciphertext);
                    store.queueCallInvitation(third, earlyCallId, 100, ciphertext);
                    try {
                        store.queueCallCancellation(third, callId, earlyCallId, 100, ciphertext);
                        return "Duplicate cancellation ID was accepted";
                    } catch (android.database.sqlite.SQLiteConstraintException expected) {
                        if (store.pendingOutbox().size() != 2) {
                            return "Failed cancellation removed its invitation";
                        }
                    }
                    try {
                        store.queueCallCancellation(second, callId, cancelId, 100, ciphertext);
                        return "Wrong contact cancelled a queued invitation";
                    } catch (IOException expected) {
                        if (store.pendingOutbox().size() != 2) {
                            return "Wrong-contact cancellation changed the outbox";
                        }
                    }
                    store.finishedCallInvitation(earlyCallId);
                    store.queueCallCancellation(third, callId, cancelId, 100, ciphertext);
                    if (store.pendingOutbox().size() != 1
                            || store.pendingOutbox().get(0).type != OfflinePayload.CALL_CANCEL) {
                        return "Call cancellation was not stored in a new encrypted outbox";
                    }
                    try {
                        store.submittedReceipt(cancelId);
                        return "Call cancellation was cleared as a receipt";
                    } catch (IOException expected) {
                        if (store.pendingOutbox().size() != 1) return "Wrong-type acknowledgement removed a call";
                    }
                    store.submittedCallCancellation(cancelId);
                }
                if (!context.deleteDatabase(DATABASE)) return "Could not reset call cancellation test database";
                keys.deleteEntry(ALIAS);
                try (ConversationStore store = new ConversationStore(context, DATABASE, ALIAS)) {
                    for (int i = 0; i < 51; i++) store.append(first, i % 2 == 0, "message-" + i);
                    store.append(second, false, "private test marker");
                    SQLiteDatabase old = store.getWritableDatabase();
                    old.execSQL("DROP TABLE outbox");
                    old.execSQL("DROP TABLE received");
                    old.execSQL("DROP TABLE pending_notifications");
                    old.execSQL("DROP TABLE call_alerts");
                    old.execSQL("DROP TABLE pending_receipts");
                    old.execSQL("DROP TABLE message_delivery");
                    old.execSQL("DROP TABLE incoming_ids");
                    old.execSQL("DROP TABLE outbox_attempts");
                    old.execSQL("DROP TABLE unread_messages");
                    old.setVersion(1);
                }
                try (ConversationStore store = new ConversationStore(context, DATABASE, ALIAS)) {
                    SQLiteDatabase upgraded = store.getWritableDatabase();
                    upgraded.execSQL("DROP TABLE pending_notifications");
                    upgraded.execSQL("DROP TABLE call_alerts");
                    upgraded.execSQL("DROP TABLE pending_receipts");
                    upgraded.execSQL("DROP TABLE message_delivery");
                    upgraded.execSQL("DROP TABLE incoming_ids");
                    upgraded.execSQL("DROP TABLE outbox_attempts");
                    upgraded.execSQL("DROP TABLE unread_messages");
                    upgraded.setVersion(2);
                }
                try (ConversationStore store = new ConversationStore(context, DATABASE, ALIAS)) {
                    SQLiteDatabase upgraded = store.getWritableDatabase();
                    upgraded.execSQL("DROP TABLE call_alerts");
                    upgraded.execSQL("DROP TABLE pending_receipts");
                    upgraded.execSQL("DROP TABLE message_delivery");
                    upgraded.execSQL("DROP TABLE incoming_ids");
                    upgraded.execSQL("DROP TABLE outbox_attempts");
                    upgraded.execSQL("DROP TABLE unread_messages");
                    upgraded.setVersion(3);
                }
                try (ConversationStore store = new ConversationStore(context, DATABASE, ALIAS)) {
                    SQLiteDatabase upgraded = store.getWritableDatabase();
                    upgraded.execSQL("DROP TABLE pending_receipts");
                    upgraded.execSQL("DROP TABLE message_delivery");
                    upgraded.execSQL("DROP TABLE incoming_ids");
                    upgraded.execSQL("DROP TABLE outbox_attempts");
                    upgraded.execSQL("DROP TABLE unread_messages");
                    upgraded.setVersion(4);
                }
                try (ConversationStore store = new ConversationStore(context, DATABASE, ALIAS)) {
                    SQLiteDatabase upgraded = store.getWritableDatabase();
                    store.queueMessage(legacy, legacyId, queuedAt, ciphertext, "legacy queued");
                    upgraded.execSQL("DROP TABLE message_delivery");
                    upgraded.execSQL("DROP TABLE incoming_ids");
                    upgraded.execSQL("DROP TABLE outbox_attempts");
                    upgraded.execSQL("DROP TABLE unread_messages");
                    upgraded.setVersion(5);
                }
                try (ConversationStore store = new ConversationStore(context, DATABASE, ALIAS)) {
                    SQLiteDatabase upgraded = store.getWritableDatabase();
                    ConversationStore.Entry legacyEntry = store.latest(legacy);
                    if (legacyEntry.delivery != ConversationStore.Entry.LIVE || store.pendingOutbox().size() != 1) {
                        return "Version 5 migration changed legacy queue or inferred its status";
                    }
                    byte[] legacyReceipt = new byte[16];
                    legacyReceipt[0] = 32;
                    store.acceptReceipt(legacy, legacyReceipt, legacyId);
                    if (store.latest(legacy).delivery != ConversationStore.Entry.LIVE) {
                        return "Legacy receipt was incorrectly associated with history";
                    }
                    upgraded.execSQL("DROP TABLE message_delivery");
                    upgraded.execSQL("CREATE TABLE message_delivery (message_id INTEGER PRIMARY KEY NOT NULL, outbox_id TEXT UNIQUE NOT NULL)");
                    upgraded.execSQL("INSERT INTO message_delivery(message_id, outbox_id) VALUES (?, ?)",
                        new Object[]{legacyEntry.id, ConversationStore.hex(legacyId)});
                    upgraded.execSQL("DROP TABLE incoming_ids");
                    upgraded.execSQL("DROP TABLE outbox_attempts");
                    upgraded.execSQL("DROP TABLE unread_messages");
                    upgraded.setVersion(6);
                }
                try (ConversationStore store = new ConversationStore(context, DATABASE, ALIAS)) {
                    if (store.latest(legacy).delivery != ConversationStore.Entry.UNKNOWN) {
                        return "Version 6 migration inferred an unconfirmed delivery";
                    }
                    store.queueMessage(third, outgoingId, queuedAt, ciphertext, "queued private message");
                    rewindReadSchema(store.getWritableDatabase(), 7);
                }
                try (ConversationStore store = new ConversationStore(context, DATABASE, ALIAS)) {
                    if (store.getWritableDatabase().getVersion() != 12
                            || store.latest(legacy).delivery != ConversationStore.Entry.UNKNOWN
                            || store.latest(third).delivery != ConversationStore.Entry.QUEUED
                            || store.pendingOutbox().size() != 1) {
                        return "Version 7 migration changed queued messages or delivery state";
                    }
                    rewindReadSchema(store.getWritableDatabase(), 8);
                }
                try (ConversationStore store = new ConversationStore(context, DATABASE, ALIAS)) {
                    if (store.latest(legacy).delivery != ConversationStore.Entry.UNKNOWN
                            || store.latest(third).delivery != ConversationStore.Entry.QUEUED
                            || store.pendingOutbox().size() != 1) {
                        return "Version 8 migration changed queued messages or delivery state";
                    }
                    store.getWritableDatabase().execSQL("DROP TABLE outbox_attempts");
                    store.getWritableDatabase().execSQL("DROP TABLE unread_messages");
                    store.getWritableDatabase().setVersion(9);
                }
                try (ConversationStore store = new ConversationStore(context, DATABASE, ALIAS)) {
                    if (store.latest(third).delivery != ConversationStore.Entry.QUEUED
                            || store.pendingOutbox().size() != 1) {
                        return "Version 9 migration changed queued messages";
                    }
                    store.getWritableDatabase().execSQL("DROP TABLE unread_messages");
                    store.getWritableDatabase().setVersion(10);
                }
                try (ConversationStore store = new ConversationStore(context, DATABASE, ALIAS)) {
                    if (store.unreadCount(first) != 0 || store.latest(third).delivery != ConversationStore.Entry.QUEUED) {
                        return "Version 10 migration inferred unread state or changed history";
                    }
                    String unreadPeer = "ab".repeat(32);
                    store.append(unreadPeer, false, "live incoming");
                    store.append(unreadPeer, true, "live outgoing");
                    if (store.unreadCount(unreadPeer) != 1) return "Live unread count is incorrect";
                    ConversationStore.Page displayed = store.load(unreadPeer, Long.MAX_VALUE);
                    store.append(unreadPeer, false, "arrived after display");
                    store.markDisplayedRead(unreadPeer, displayed.entries);
                    if (store.unreadCount(unreadPeer) != 1) return "Unread update cleared an undisplayed message";
                    store.acceptCall(third, callId, callId, 1000, false, 100);
                    ConversationStore.CallAlert ring = store.nextCallAlert(third, 100, true);
                    if (ring == null || ring.state != ConversationStore.CallAlert.RING
                            || !Arrays.equals(ring.id, callId)) return "Incoming call was not queued";
                    if (store.activeCall(third, callId, 100) == null
                            || store.activeCall(second, callId, 100) != null
                            || store.activeCall(third, callId, 1000) != null) {
                        return "Incoming call lookup accepted the wrong contact or an expired call";
                    }
                    store.callAlertHandled(third, ring);
                    if (store.activeCall(third, callId, 100) == null) return "Displayed call was not active";
                    store.acceptCall(third, cancelId, callId, 1000, true, 100);
                    if (store.activeCall(third, callId, 100) != null) return "Cancelled call remained active";
                    store.acceptCall(third, earlyCancelId, earlyCallId, 1000, true, 100);
                    store.acceptCall(third, earlyCallId, earlyCallId, 1000, false, 100);
                    if (!store.acceptMessage(third, incomingId, "received once", receiptId, 123, ciphertext)
                            || store.acceptMessage(third, incomingId, "duplicate", secondReceiptId, 123, ciphertext)
                            || store.pendingOutbox().size() != 2) {
                        return "Incoming replay was not deduplicated";
                    }
                    if (store.unreadCount(third) != 1) return "Queued message unread count is incorrect";
                    ConversationStore.Entry received = store.latest(third);
                    store.markDisplayedRead(second, java.util.Collections.singletonList(received));
                    if (store.unreadCount(third) != 1) return "Wrong contact cleared an unread message";
                    store.markDisplayedRead(third, java.util.Collections.singletonList(received));
                    if (store.unreadCount(third) != 0) return "Displayed message remained unread";
                    byte[] rollbackId = incomingId.clone();
                    rollbackId[0] = 2;
                    try {
                        store.acceptMessage(third, rollbackId, "must roll back", secondReceiptId, 123, new byte[1]);
                        return "Invalid incoming message was accepted";
                    } catch (IOException expected) {
                        if (!store.acceptMessage(third, rollbackId, "after rollback", secondReceiptId, 123, ciphertext)) {
                            return "Failed incoming message left a replay marker";
                        }
                    }
                    if (store.unreadCount(third) != 1) return "Unread state did not survive rollback";
                    try {
                        store.queueMessage(third, outgoingId, 123, ciphertext, "duplicate queue");
                        return "Duplicate outbox ID was accepted";
                    } catch (android.database.sqlite.SQLiteConstraintException expected) {
                        if (store.load(third, Long.MAX_VALUE).entries.size() != 3) {
                            return "Failed outbox transaction changed history";
                        }
                    }
                }
                String rawDatabase = new String(Files.readAllBytes(database.toPath()), StandardCharsets.ISO_8859_1);
                if (rawDatabase.contains("private test marker") || rawDatabase.contains("received once")) {
                    return "Conversation or notification plaintext appeared in the database";
                }
                try (ConversationStore store = new ConversationStore(context, DATABASE, ALIAS)) {
                    if (store.load(third, Long.MAX_VALUE).entries.get(0).delivery != ConversationStore.Entry.QUEUED) {
                        return "Queued delivery state did not survive reopening";
                    }
                    ConversationStore.CallAlert ended = store.nextCallAlert(third, 100, true);
                    if (ended == null || ended.state != ConversationStore.CallAlert.END
                            || !Arrays.equals(ended.id, callId)) return "Call cancellation did not survive reopening";
                    store.callAlertHandled(third, ended);
                    ended = store.nextCallAlert(third, 100, true);
                    if (ended == null || ended.state != ConversationStore.CallAlert.END
                            || !Arrays.equals(ended.id, earlyCallId)) return "Out-of-order cancellation was lost";
                    store.callAlertHandled(third, ended);
                    store.acceptCall(third, earlyCallId, earlyCallId, 1000, false, 100);
                    if (store.nextCallAlert(third, 100, true) != null) return "Cancelled call rang on replay";
                    byte[] claimId = new byte[16];
                    claimId[0] = 24;
                    store.acceptCall(third, claimId, claimId, 1000, false, 100);
                    if (store.claimCall(second, claimId, 100) != null
                            || store.claimCall(third, claimId, 1000) != null
                            || store.claimCall(third, callId, 100) != null) {
                        return "Wrong-contact, expired, or cancelled call was claimed";
                    }
                    CountDownLatch startClaims = new CountDownLatch(1);
                    AtomicInteger claimed = new AtomicInteger();
                    AtomicReference<Exception> claimError = new AtomicReference<>();
                    Runnable claim = () -> {
                        try {
                            startClaims.await();
                            if (store.claimCall(third, claimId, 100) != null) claimed.incrementAndGet();
                        } catch (Exception error) {
                            claimError.set(error);
                        }
                    };
                    Thread firstClaim = new Thread(claim);
                    Thread secondClaim = new Thread(claim);
                    firstClaim.start();
                    secondClaim.start();
                    startClaims.countDown();
                    firstClaim.join();
                    secondClaim.join();
                    if (claimError.get() != null || claimed.get() != 1
                            || store.activeCall(third, claimId, 100) != null) {
                        return "Call was not claimed exactly once: " + claimError.get();
                    }
                    try (ConversationStore reopened = new ConversationStore(context, DATABASE, ALIAS)) {
                        if (reopened.claimCall(third, claimId, 100) != null) {
                            return "Claimed call became available after reopening";
                        }
                    }
                    if (store.nextCallAlert(third, 100, true) != null) return "Claimed call rang again";
                    byte[] claimCancelId = new byte[16];
                    claimCancelId[0] = 25;
                    store.acceptCall(third, claimCancelId, claimId, 1000, true, 100);
                    ended = store.nextCallAlert(third, 100, true);
                    if (ended == null || ended.state != ConversationStore.CallAlert.END
                            || !Arrays.equals(ended.id, claimId)) return "Claimed call cancellation was lost";
                    store.callAlertHandled(third, ended);
                    byte[] liveId = new byte[16];
                    liveId[0] = 26;
                    if (store.claimLiveCall(third, liveId, 100, 1000) == null
                            || store.claimLiveCall(third, liveId, 100, 1000) != null
                            || store.claimLiveCall(third, earlyCallId, 100, 1000) != null) {
                        return "Live call was not claimed exactly once or a cancelled call was claimed";
                    }
                    try (ConversationStore reopened = new ConversationStore(context, DATABASE, ALIAS)) {
                        reopened.acceptCall(third, liveId, liveId, 1000, false, 100);
                        if (reopened.nextCallAlert(third, 100, true) != null) {
                            return "A late mailbox invitation rang after the live offer";
                        }
                    }
                    byte[] liveCancelId = new byte[16];
                    liveCancelId[0] = 27;
                    store.acceptCall(third, liveCancelId, liveId, 1000, true, 100);
                    ended = store.nextCallAlert(third, 100, true);
                    if (ended == null || ended.state != ConversationStore.CallAlert.END
                            || !Arrays.equals(ended.id, liveId)) return "Live call cancellation was lost";
                    store.callAlertHandled(third, ended);
                    byte[] alertFirstId = new byte[16];
                    alertFirstId[0] = 28;
                    store.acceptCall(third, alertFirstId, alertFirstId, 500, false, 100);
                    ConversationStore.CallAlert claimedAlert = store.claimLiveCall(third, alertFirstId, 100, 1000);
                    if (claimedAlert == null || claimedAlert.expires != 500
                            || store.nextCallAlert(third, 100, true) != null) {
                        return "Live offer did not claim the existing alert with its original expiry";
                    }
                    java.util.List<ConversationStore.Outgoing> pending = store.pendingOutbox();
                    if (pending.size() != 3 || !pending.get(0).recipient.equals(third)
                            || pending.get(0).created != queuedAt || !Arrays.equals(pending.get(0).id, outgoingId)
                            || !Arrays.equals(pending.get(0).ciphertext, ciphertext)
                            || pending.get(0).type != OfflinePayload.MESSAGE
                            || pending.get(1).type != OfflinePayload.RECEIPT
                            || store.acceptMessage(third, incomingId, "replayed after restart", receiptId, 123, ciphertext)) {
                        return "Outbox or incoming replay markers did not survive reopening";
                    }
                    ConversationStore.Entry notification = store.nextNotification(third);
                    if (notification == null || !notification.text.equals("received once")
                            || store.nextNotification(second) != null) {
                        return "Incoming notification was not saved for its contact";
                    }
                    store.notificationDisplayed(notification.id);
                    ConversationStore.Entry next = store.nextNotification(third);
                    if (next == null || !next.text.equals("after rollback") || next.id == notification.id) {
                        return "Notification acknowledgement removed the wrong message";
                    }
                    store.notificationDisplayed(next.id);
                    if (store.nextNotification(third) != null) return "Displayed notification was not removed";
                    SQLiteDatabase checkDb = store.getWritableDatabase();
                    byte[] encrypted;
                    String outboxKey = "00".repeat(16);
                    try (Cursor cursor = checkDb.rawQuery("SELECT data FROM outbox WHERE id = ?", new String[]{outboxKey})) {
                        if (!cursor.moveToFirst()) return "Could not find outbox entry";
                        encrypted = cursor.getBlob(0);
                    }
                    byte[] modified = encrypted.clone();
                    modified[modified.length - 1] ^= 1;
                    ContentValues altered = new ContentValues();
                    altered.put("data", modified);
                    checkDb.update("outbox", altered, "id = ?", new String[]{outboxKey});
                    try {
                        store.pendingOutbox();
                        return "Tampered outbox entry was accepted";
                    } catch (GeneralSecurityException expected) {
                        altered.put("data", encrypted);
                        checkDb.update("outbox", altered, "id = ?", new String[]{outboxKey});
                    }
                    byte[] confirmationId = new byte[16];
                    confirmationId[0] = 12;
                    ConversationStore.Outgoing retry = store.pendingOutbox().stream()
                        .filter(item -> Arrays.equals(item.id, outgoingId)).findFirst().orElseThrow();
                    if (!store.claimMessageAttempt(retry, queuedAt)
                            || store.claimMessageAttempt(retry, queuedAt + 1_799_999L)) {
                        return "Message retry interval was not enforced";
                    }
                    try (ConversationStore reopened = new ConversationStore(context, DATABASE, ALIAS)) {
                        if (!reopened.claimMessageAttempt(retry, queuedAt + 1_800_000L)
                                || reopened.claimMessageAttempt(retry, queuedAt + 1_800_000L)) {
                            return "Message retry interval was not persisted";
                        }
                    }
                    if (MailboxSynchronizer.messageExpired(queuedAt, queuedAt + 86_399_999L)
                            || !MailboxSynchronizer.messageExpired(queuedAt, queuedAt + 86_400_000L)) {
                        return "Message expiry boundary is incorrect";
                    }
                    try {
                        store.acceptReceipt(second, confirmationId, outgoingId);
                        return "Wrong contact acknowledged an outbox message";
                    } catch (IOException expected) {
                        if (store.load(third, Long.MAX_VALUE).entries.get(0).delivery != ConversationStore.Entry.QUEUED) {
                            return "Wrong-contact receipt changed delivery state";
                        }
                        try {
                            store.acceptReceipt(third, confirmationId, receiptId);
                            return "Receipt acknowledged another receipt";
                        } catch (IOException expectedAgain) {
                            // The failed transaction must not consume this receipt ID.
                        }
                        if (!store.acceptReceipt(third, confirmationId, outgoingId)
                                || store.acceptReceipt(third, confirmationId, outgoingId)) {
                            return "Delivery receipt was not authenticated and deduplicated";
                        }
                    }
                    ConversationStore.Entry delivered = store.load(third, Long.MAX_VALUE).entries.get(0);
                    if (delivered.delivery != ConversationStore.Entry.DELIVERED) {
                        return "Authenticated receipt did not mark the outgoing message delivered";
                    }
                    try (ConversationStore reopened = new ConversationStore(context, DATABASE, ALIAS)) {
                        if (reopened.load(third, Long.MAX_VALUE).entries.get(0).delivery
                                != ConversationStore.Entry.DELIVERED) {
                            return "Delivery state did not survive reopening";
                        }
                    }
                    byte[] readId = new byte[16];
                    readId[0] = 97;
                    try {
                        store.acceptRead(second, readId, outgoingId);
                        return "Wrong contact marked a message as read";
                    } catch (IOException expected) {
                        if (store.load(third, Long.MAX_VALUE).entries.get(0).delivery
                                != ConversationStore.Entry.DELIVERED) {
                            return "Wrong-contact read receipt changed message state";
                        }
                    }
                    store.acceptRead(third, readId, outgoingId);
                    store.acceptRead(third, readId, outgoingId);
                    try (ConversationStore reopened = new ConversationStore(context, DATABASE, ALIAS)) {
                        if (reopened.load(third, Long.MAX_VALUE).entries.get(0).delivery
                                != ConversationStore.Entry.READ) {
                            return "Authenticated read state did not survive reopening";
                        }
                    }
                    store.submittedReceipt(receiptId);
                    store.submittedReceipt(secondReceiptId);
                    if (!store.pendingOutbox().isEmpty()) return "Acknowledged outbox item remains";
                    byte[] replacementReceiptId = new byte[16];
                    replacementReceiptId[0] = 13;
                    if (store.acceptMessage(third, incomingId, "retry", replacementReceiptId, 124, ciphertext)
                            || store.pendingOutbox().size() != 1
                            || store.nextNotification(third) != null
                            || store.load(third, Long.MAX_VALUE).entries.size() != 3) {
                        return "Lost receipt retry duplicated a message or notification";
                    }
                    try (ConversationStore reopened = new ConversationStore(context, DATABASE, ALIAS)) {
                        if (reopened.acceptMessage(third, incomingId, "retry again", receiptId, 125, ciphertext)
                                || reopened.pendingOutbox().size() != 1) {
                            return "Unsent replacement receipts accumulated after reopening";
                        }
                    }
                    store.submittedReceipt(replacementReceiptId);
                    ConversationStore.Page latest = store.load(first, Long.MAX_VALUE);
                    if (latest.entries.size() != 50 || !latest.hasOlder
                            || !latest.entries.get(0).text.equals("message-1")
                            || !latest.entries.get(49).text.equals("message-50")
                            || !latest.entries.get(49).own) {
                        return "Latest conversation page did not survive reopening";
                    }
                    ConversationStore.Page older = store.load(first, latest.oldest);
                    if (older.entries.size() != 1 || older.hasOlder
                            || !older.entries.get(0).text.equals("message-0")) {
                        return "Older conversation page was incorrect";
                    }
                    ConversationStore.Page other = store.load(second, Long.MAX_VALUE);
                    if (other.entries.size() != 1 || other.entries.get(0).own
                            || !other.entries.get(0).text.equals("private test marker")) {
                        return "Conversations were not isolated";
                    }
                    String maximum = "\u00e9".repeat(2048);
                    store.append(second, true, maximum);
                    if (!store.load(second, Long.MAX_VALUE).entries.get(1).text.equals(maximum)) {
                        return "Maximum-length UTF-8 message did not round-trip";
                    }
                    try {
                        store.append(second, true, maximum + "x");
                        return "Oversized message was accepted";
                    } catch (IOException expected) {
                        if (store.load(second, Long.MAX_VALUE).entries.size() != 2) {
                            return "Oversized message changed the conversation";
                        }
                    }
                    byte[] expiredId = new byte[16];
                    expiredId[0] = 30;
                    store.queueMessage(second, expiredId, 0, ciphertext, "expired");
                    if (store.latest(second).delivery != ConversationStore.Entry.EXPIRED) {
                        return "Expired message was not distinguished from a pending message";
                    }
                    SQLiteDatabase db = store.getWritableDatabase();
                    db.delete("outbox", "id = ?", new String[]{ConversationStore.hex(expiredId)});
                    if (store.latest(second).delivery != ConversationStore.Entry.UNKNOWN) {
                        return "Missing outbox item was incorrectly marked delivered";
                    }
                    byte[] data;
                    try (Cursor cursor = db.rawQuery("SELECT data FROM messages WHERE id = 1", null)) {
                        if (!cursor.moveToFirst()) return "Could not find test message";
                        data = cursor.getBlob(0);
                    }
                    data[data.length - 1] ^= 1;
                    ContentValues replacement = new ContentValues();
                    replacement.put("data", data);
                    db.update("messages", replacement, "id = 1", null);
                    try {
                        store.load(first, latest.oldest);
                        return "Tampered conversation was accepted";
                    } catch (GeneralSecurityException expected) {
                        // Authentication must fail without replacing the stored data.
                    }
                }
                byte[] original = Files.readAllBytes(database.toPath());
                keys.deleteEntry(ALIAS);
                try (ConversationStore store = new ConversationStore(context, DATABASE, ALIAS)) {
                    try {
                        store.load(second, Long.MAX_VALUE);
                        return "Conversation opened without its device key";
                    } catch (GeneralSecurityException expected) {
                        if (keys.containsAlias(ALIAS)
                                || !Arrays.equals(original, Files.readAllBytes(database.toPath()))) {
                            return "Missing key unexpectedly replaced conversation data";
                        }
                    }
                    try {
                        store.append(second, true, "must not replace history");
                        return "Message was saved without the original key";
                    } catch (GeneralSecurityException expected) {
                        if (keys.containsAlias(ALIAS)) return "Missing key was silently replaced";
                    }
                }
                if (!context.deleteDatabase(DATABASE)) return "Could not reset the test database";
                try (ConversationStore store = new ConversationStore(context, DATABASE, ALIAS)) {
                    store.append(second, true, "original history");
                }
                if (!context.deleteDatabase(DATABASE)) return "Could not simulate missing history";
                try (ConversationStore store = new ConversationStore(context, DATABASE, ALIAS)) {
                    try {
                        store.load(second, Long.MAX_VALUE);
                        return "Missing conversation history was treated as empty";
                    } catch (GeneralSecurityException expected) {
                        // The remaining key indicates that history previously existed.
                    }
                    try {
                        store.append(second, true, "must not replace history");
                        return "Missing history was silently replaced";
                    } catch (GeneralSecurityException expected) {
                        if (database.exists()) return "Missing history was recreated";
                    }
                }
                keys.deleteEntry(ALIAS);
                CountDownLatch start = new CountDownLatch(1);
                CountDownLatch done = new CountDownLatch(8);
                AtomicReference<Throwable> failure = new AtomicReference<>();
                for (int i = 0; i < 8; i++) {
                    int number = i;
                    new Thread(() -> {
                        try (ConversationStore store = new ConversationStore(context, DATABASE, ALIAS)) {
                            start.await();
                            store.append(first, true, "concurrent-" + number);
                        } catch (Exception error) {
                            failure.compareAndSet(null, error);
                        } finally {
                            done.countDown();
                        }
                    }).start();
                }
                start.countDown();
                if (!done.await(30, TimeUnit.SECONDS) || failure.get() != null) {
                    return "Concurrent conversation writes failed: " + failure.get();
                }
                try (ConversationStore store = new ConversationStore(context, DATABASE, ALIAS)) {
                    if (store.load(first, Long.MAX_VALUE).entries.size() != 8) {
                        return "Concurrent conversation writes lost messages";
                    }
                }
                return "PASS: encrypted history, durable outbox, replay protection, paging and tamper checks";
            } finally {
                context.deleteDatabase(DATABASE);
                keys.deleteEntry(ALIAS);
            }
        } catch (Exception error) {
            return "Conversation store test failed: " + error;
        }
    }

    private static void rewindReadSchema(SQLiteDatabase db, int version) {
        db.execSQL("DROP TABLE incoming_ids");
        db.execSQL("DROP TABLE outbox_attempts");
        db.execSQL("DROP TABLE unread_messages");
        db.execSQL("ALTER TABLE message_delivery RENAME TO new_message_delivery");
        db.execSQL("CREATE TABLE message_delivery (message_id INTEGER PRIMARY KEY NOT NULL, "
            + "outbox_id TEXT UNIQUE NOT NULL, delivered INTEGER NOT NULL DEFAULT 0)");
        db.execSQL("INSERT INTO message_delivery(message_id, outbox_id, delivered) "
            + "SELECT message_id, outbox_id, delivered FROM new_message_delivery");
        db.execSQL("DROP TABLE new_message_delivery");
        db.setVersion(version);
    }

    static boolean databaseFilesExist(File database) {
        return database.exists() || new File(database.getPath() + "-journal").exists()
            || new File(database.getPath() + "-wal").exists()
            || new File(database.getPath() + "-shm").exists();
    }

    private ConversationStoreSmoke() {}
}
