import base64
import importlib.util
import json
import os
from pathlib import Path
import time
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("tabula_remus", HERE / "remus-service.py")
client = importlib.util.module_from_spec(spec)
spec.loader.exec_module(client)


class PayloadTest(unittest.TestCase):
    def test_payloads_round_trip_and_check_item_id_and_length(self):
        item_id = "ab" * 16
        timestamp = 1_800_000_000_000
        for kind, content in ((client.OFFLINE_SOCIAL_TYPE, "queued post"),
                              (client.OFFLINE_MESSAGE_TYPE, "Hello"),
                              (client.OFFLINE_RECEIPT_TYPE, "cd" * 16)):
            payload = client.encode_payload(kind, item_id, timestamp, content)
            self.assertEqual(client.decode_payload(payload, item_id), (kind, timestamp, content))
            for invalid, expected_id in ((payload, "cd" * 16), (payload[:-1], item_id), (payload[:20], item_id)):
                with self.assertRaises(ValueError):
                    client.decode_payload(invalid, expected_id)
        for text in ("", " \n", "x" * (client.MAX_MESSAGE_BYTES + 1)):
            with self.assertRaises(ValueError):
                client.encode_payload(client.OFFLINE_MESSAGE_TYPE, item_id, timestamp, text)


class IdentityTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if os.environ.get("REMUS_TEST_SECRET_SERVICE") != "1":
            raise unittest.SkipTest("Needs REMUS_TEST_SECRET_SERVICE=1 and a Secret Service of its own, never the real keyring")

    def test_identity_survives_reload_and_is_not_replaced(self):
        store = client.IdentityStore()
        if os.environ.get("REMUS_TEST_EXPECT_EXISTING") == "1":
            self.assertIsNotNone(store.load())
            self.assertEqual(store.contacts(), [{"name": "Alice", "key": "12" * 32}])
            self.assertEqual([item["text"] for item in store.history("12" * 32)],
                             ["Hello Alice", "Hello back"])
            self.assertEqual([post["text"] for post in store.social_feed(now=1_800_000_000_000)],
                             ["Alice's post"])
            return
        self.assertIsNone(store.load())
        with self.assertRaises(ValueError):
            store.contacts()
        with self.assertRaises(ValueError):
            store.save_contact("Alice", "12" * 32)
        self.assertIsNone(store.load())
        store.create()
        original = store.load()
        self.assertRegex(original, r"^[0-9a-f]{64}$")
        self.assertEqual(original, client.IdentityStore().load())
        with self.assertRaises(ValueError):
            client.IdentityStore().create()
        self.assertEqual(original, store.load())
        key = "12" * 32
        self.assertTrue(client.Secret.password_store_sync(
            store.schema, store.attributes, client.Secret.COLLECTION_DEFAULT,
            "Legacy identity", original, None))
        self.assertEqual(store.contacts(), [])
        store.save_contact("Alice", key)
        self.assertEqual(client.IdentityStore().load(), original)
        self.assertEqual(client.IdentityStore().contacts(), [{"name": "Alice", "key": key}])
        legacy_history = json.dumps({
            "version": 2,
            "private_key": original,
            "contacts": [{"name": "Alice", "key": key}],
            "history": [{"peer": key, "sent": True, "text": "Legacy message", "timestamp": 10}],
        })
        self.assertTrue(client.Secret.password_store_sync(
            store.schema, store.attributes, client.Secret.COLLECTION_DEFAULT,
            "Legacy history record", legacy_history, None))
        store.save_contact("Alice", key)
        self.assertEqual([item["text"] for item in store.history(key)], ["Legacy message"])
        migrated = store._load_state()
        migrated["history"] = []
        store._save_state(migrated)

        store.save_contact("Alice renamed", key)
        self.assertEqual(store.contacts(), [{"name": "Alice renamed", "key": key}])
        for name, invalid_key in [("", key), ("Alice\nBob", key), ("A" * 81, key), ("Bob", "invalid")]:
            with self.assertRaises(ValueError):
                store.save_contact(name, invalid_key)
        self.assertEqual(store.contacts(), [{"name": "Alice renamed", "key": key}])
        store.save_contact("Bob", "34" * 32)
        queued_at = int(time.time() * 1000)
        ciphertext = base64.b64encode(bytes(range(96))).decode("ascii")
        store.publish_social("56" * 32, "queued for contacts", queued_at, [
            {"id": "a1" * 16, "recipient": key, "created": queued_at, "ciphertext": ciphertext},
            {"id": "b2" * 16, "recipient": "34" * 32, "created": queued_at, "ciphertext": ciphertext},
        ])
        self.assertEqual(len(store.pending_social(key)), 1)
        self.assertEqual(len(store.pending_social("34" * 32)), 1)
        with self.assertRaises(ValueError):
            store.publish_social("56" * 32, "duplicate item", queued_at, [
                {"id": "b2" * 16, "recipient": "34" * 32,
                 "created": queued_at, "ciphertext": ciphertext},
            ])
        self.assertEqual(len(store.pending_social("34" * 32)), 1)
        self.assertTrue(store.acknowledge_social(key, "a1" * 16))
        self.assertFalse(store.acknowledge_social(key, "a1" * 16))
        self.assertEqual(store.pending_social(key), [])
        store.remove_contact("34" * 32)
        self.assertEqual(store.pending_social("34" * 32), [])
        with self.assertRaises(ValueError):
            store.remove_contact("34" * 32)
        store.save_contact("Alice", key)
        self.assertEqual(store.load(), original)
        message = {"id": "d4" * 16, "recipient": key, "created": queued_at,
                   "ciphertext": ciphertext, "kind": "message", "reference": ""}
        store.queue_message(key, "queued message", message)
        self.assertEqual(client.IdentityStore().pending_messages(key), ([message], 0))
        self.assertFalse(store.acknowledge_message("34" * 32, message["id"], "message"))
        receipt = {"id": "e5" * 16, "recipient": key, "created": queued_at,
                   "ciphertext": ciphertext, "kind": "receipt", "reference": "f6" * 16}
        self.assertTrue(store.accept_queued_message(key, receipt["reference"], "incoming", queued_at, receipt))
        self.assertFalse(store.accept_queued_message(key, receipt["reference"], "incoming", queued_at, receipt))
        self.assertEqual(len([item for item in store.history(key) if item["text"] == "incoming"]), 1)
        self.assertTrue(store.acknowledge_message(key, receipt["id"], "receipt"))
        self.assertFalse(store.accept_queued_message(key, receipt["reference"], "incoming", queued_at, receipt))
        self.assertTrue(store.acknowledge_message(key, receipt["id"], "receipt"))
        self.assertTrue(store.acknowledge_message(key, message["id"], "message"))
        self.assertEqual(store.history(key)[0]["delivery"], "delivered")
        self.assertTrue(store.acknowledge_message(key, message["id"], "read"))
        self.assertFalse(store.acknowledge_message(key, message["id"], "read"))
        self.assertEqual(store.history(key)[0]["delivery"], "read")
        expiring = {**message, "id": "a7" * 16}
        store.queue_message(key, "expires", expiring)
        with patch.object(client.time, "time",
                          return_value=(queued_at + client.MESSAGE_RETENTION_MS) / 1000):
            self.assertEqual(store.pending_messages(key), ([], 1))
            self.assertEqual(store.pending_messages(key), ([], 0))
        self.assertEqual(store.history(key)[-1]["delivery"], "expired")
        self.assertTrue(store.acknowledge_message(key, expiring["id"], "message"))
        self.assertEqual(store.history(key)[-1]["delivery"], "delivered")
        self.assertTrue(store.acknowledge_message(key, expiring["id"], kind="read"))
        self.assertFalse(store.acknowledge_message(key, expiring["id"], "message"))
        self.assertEqual(store.history(key)[-1]["delivery"], "read")
        bounded = store._load_state()
        bounded["history"] = []
        bounded["received_messages"] = []
        store._save_state(bounded)
        bounded = store._load_state()
        post = {"author": key, "text": "x" * client.MAX_SOCIAL_TEXT_BYTES, "timestamp": queued_at}
        while (len(json.dumps(bounded["social_posts"] + [post], ensure_ascii=True).encode("utf-8"))
               <= client.MAX_HISTORY_BYTES):
            bounded["social_posts"].append(post.copy())
        store._save_state(bounded)
        store.publish_social("56" * 32, "y" * client.MAX_SOCIAL_TEXT_BYTES, queued_at, [
            {"id": "c3" * 16, "recipient": key, "created": queued_at, "ciphertext": ciphertext},
        ])
        self.assertLessEqual(
            len(json.dumps(store._load_state()["social_posts"], ensure_ascii=True).encode("utf-8")),
            client.MAX_HISTORY_BYTES)
        bounded = store._load_state()
        bounded["social_posts"] = []
        bounded["outbox"] = []
        store._save_state(bounded)
        store.add_social(key, "Alice's post", timestamp=1_800_000_000_000, now=1_800_000_000_000)
        store.add_social(key, "Alice's post", timestamp=1_800_000_000_000, now=1_800_000_000_000)
        self.assertEqual(len(store.social_feed(now=1_800_000_000_000)), 1)
        with self.assertRaises(ValueError):
            store.add_social(key, "expired", timestamp=1_000,
                             now=1_000 + client.SOCIAL_RETENTION_MS)
        with self.assertRaises(ValueError):
            store.add_social(key, "future", timestamp=40_000, now=1_000)
        store.add_social(key, "two-line\npost", timestamp=1_800_000_000_000,
                         now=1_800_000_000_000)
        with self.assertRaises(ValueError):
            store.add_social(key, "non-printable\x00post", timestamp=1_001, now=1_001)
        bounded = store._load_state()
        bounded["social_posts"].append(
            {"author": key, "text": "old post",
             "timestamp": 1_800_000_000_000 - client.SOCIAL_RETENTION_MS})
        store._save_state(bounded)
        self.assertEqual([post["text"] for post in store.social_feed(now=1_800_000_000_000)],
                         ["Alice's post", "two-line\npost"])

        store.add_message(key, True, "Hello Alice", timestamp=100)
        store.add_message(key, False, "Hello back", timestamp=101)
        self.assertEqual([item["text"] for item in store.history(key)], ["Hello Alice", "Hello back"])
        self.assertEqual(store.history("56" * 32), [])
        with self.assertRaises(ValueError):
            store.add_message(key, True, "x" * (client.MAX_MESSAGE_BYTES + 1), timestamp=102)
        self.assertEqual(len(store.history(key)), 2)

        bounded = store._load_state()
        bounded["history"] = [
            {"peer": key, "sent": True, "text": f"Message {index}", "timestamp": index + 1}
            for index in range(client.MAX_HISTORY_MESSAGES)
        ]
        store._save_state(bounded)
        store.add_message(key, False, "Newest message", timestamp=1000)
        retained = store.history(key)
        self.assertEqual(len(retained), client.MAX_HISTORY_MESSAGES)
        self.assertEqual(retained[0]["text"], "Message 1")
        self.assertEqual(retained[-1]["text"], "Newest message")

        bounded["history"] = []
        store._save_state(bounded)
        store.add_message(key, True, "Hello Alice", timestamp=1001)
        store.add_message(key, False, "Hello back", timestamp=1002)
        self.assertEqual([item["text"] for item in store.history(key)], ["Hello Alice", "Hello back"])
        valid = client.Secret.password_lookup_sync(store.schema, store.attributes, None)
        corrupted = json.dumps({"version": 1, "private_key": original,
                                "contacts": [{"name": "Alice", "key": key}] * 2})
        try:
            self.assertTrue(client.Secret.password_store_sync(
                store.schema, store.attributes, client.Secret.COLLECTION_DEFAULT,
                "Corrupt test record", corrupted, None))
            with self.assertRaises(ValueError):
                store.save_contact("Bob", "34" * 32)
            with self.assertRaises(ValueError):
                store.create()
            self.assertEqual(client.Secret.password_lookup_sync(
                store.schema, store.attributes, None), corrupted)
            with self.assertRaises(ValueError):
                store.add_message(key, True, "Must not overwrite corrupt data", timestamp=1001)
        finally:
            self.assertTrue(client.Secret.password_store_sync(
                store.schema, store.attributes, client.Secret.COLLECTION_DEFAULT,
                "Restored test record", valid, None))

    def test_z_reading_quietly_never_opens_a_locked_keyring(self):
        """The last one, because nobody is there to unlock it again."""
        store = client.IdentityStore()
        self.assertFalse(store.locked())
        notes = {"version": 1, "left": {"ab" * 16: 5}, "relay": "localhost:1", "meeting": None}
        before = store.load()
        store.keep_notes(notes)
        self.assertEqual(store.notes(), notes)
        self.assertEqual(store.load(), before)  # It is an item of its own.
        secret = client.Secret
        service = secret.Service.get_sync(secret.ServiceFlags.NONE, None)
        collection = secret.Collection.for_alias_sync(
            service, secret.COLLECTION_DEFAULT, secret.CollectionFlags.NONE, None)
        service.lock_sync([collection], None)
        self.assertTrue(store.locked())


if __name__ == "__main__":
    unittest.main()
