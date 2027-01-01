import base64
from contextlib import contextmanager, suppress
import importlib.util
import os
from pathlib import Path
import queue
import re
import shutil
import signal
import socket
import ssl
import struct
import subprocess
import tempfile
import threading
import time
import unittest
from unittest.mock import patch

import gi
gi.require_version("GdkPixbuf", "2.0")
from gi.repository import GdkPixbuf, GLib

HERE = Path(__file__).resolve().parent
TRANSPORT = HERE.parent / "crates/remus-native/target/debug/tabula-remus-transport"
spec = importlib.util.spec_from_file_location("tabula_remus", HERE / "remus-service.py")
client = importlib.util.module_from_spec(spec)
spec.loader.exec_module(client)
call_spec = importlib.util.spec_from_file_location("test_remus_call", HERE / "test-remus-call.py")
call_tests = importlib.util.module_from_spec(call_spec)
call_spec.loader.exec_module(call_tests)
needs_gstreamer = call_tests.needs_gstreamer


class Keyring:
    """Takes the place of the system keyring, which no test may touch."""
    COLLECTION_DEFAULT = "default"

    @staticmethod
    def password_lookup_sync(store, _attributes, _cancellable):
        return store.value

    @staticmethod
    def password_store_sync(store, _attributes, _collection, _label, value, _cancellable):
        store.value = value
        return True

    class Service:
        get_sync = staticmethod(lambda *_args: None)

    class ServiceFlags:
        NONE = 0

    class Collection:
        for_alias_sync = staticmethod(lambda *_args: None)

    class CollectionFlags:
        NONE = 0


client.Secret = Keyring


class MemoryStore(client.IdentityStore):
    def __init__(self, value):
        self.schema = self
        self.attributes = None
        self.value = value
        self.lock = threading.RLock()

    def _locked(self):
        return self.lock


class StoreTest(unittest.TestCase):
    CONTACT, OTHER = "12" * 32, "34" * 32

    def setUp(self):
        self.store = MemoryStore("03" + "00" * 31)
        self.store.save_contact("Contact", self.CONTACT)
        self.store.save_contact("Other", self.OTHER)
        self.now = int(time.time() * 1000)

    def item(self, recipient, kind, reference=""):
        return {"id": client.secrets.token_hex(16), "recipient": recipient, "created": self.now,
                "ciphertext": base64.b64encode(bytes(96)).decode(), "kind": kind, "reference": reference}

    def test_full_lists_do_not_stop_new_messages(self):
        """Neither many messages in a day nor a contact that never confirms receipts."""
        ids = [f"{number:032x}" for number in range(500)]
        state = self.store._load_state()
        state["received_messages"] = [
            {"peer": self.CONTACT, "id": item_id, "created": self.now} for item_id in ids]
        state["message_outbox"] = [self.item(self.CONTACT, "receipt", item_id) for item_id in ids]
        self.store._save_state(state)
        self.assertTrue(self.store.accept_queued_message(
            self.OTHER, "ab" * 16, "Hello", self.now, self.item(self.OTHER, "receipt", "ab" * 16)))
        self.store.queue_message(self.OTHER, "Hi", self.item(self.OTHER, "message"))
        self.assertEqual([item["text"] for item in self.store.history(self.OTHER)], ["Hello", "Hi"])
        self.assertEqual([item["kind"] for item in self.store.pending_messages(self.OTHER)[0]],
                         ["receipt", "message"])

    def test_no_contact_can_push_out_what_others_wrote(self):
        for texts in (["x"] * 520, ["x" * 4000] * 80):
            with self.subTest(size=len(texts[0])):
                self.setUp()
                state = self.store._load_state()
                for number in range(200):
                    self.store._append_history(state, self.OTHER, False, f"Hello {number}", self.now // 1000)
                    state["received_messages"].append(
                        {"peer": self.OTHER, "id": f"{number:032x}", "created": self.now})
                self.store._append_post(state, self.OTHER, "Hello", self.now, self.now)
                for number, text in enumerate(texts):
                    self.store._append_history(state, self.CONTACT, False, text, self.now // 1000)
                    self.store._append_post(state, self.CONTACT, f"{number}{text}"[:4000], self.now, self.now)
                self.store._save_state(state)
                self.assertTrue(self.store.accept_queued_message(
                    self.CONTACT, "ab" * 16, "The last", self.now, self.item(self.CONTACT, "receipt", "ab" * 16)))
                self.assertEqual([item["text"] for item in self.store.history(self.OTHER)],
                                 [f"Hello {number}" for number in range(200)])
                self.assertEqual(self.store.history(self.CONTACT)[-1]["text"], "The last")
                self.assertIn("Hello", [post["text"] for post in self.store.social_feed()])

    def test_oldest_texts_go_when_the_keyring_is_full(self):
        with patch.object(client, "MAX_STATE_BYTES", 20_000):
            self.store.add_social(self.CONTACT, "Post", self.now)
            for number in range(10):
                self.store.add_message(self.CONTACT, False, str(number) + "x" * 4000)
        texts = [item["text"][0] for item in self.store.history(self.CONTACT)]
        self.assertEqual(texts, list("0123456789")[-len(texts):])
        self.assertEqual(len(self.store.social_feed()), 1)

    def test_contact_limit_does_not_lock_the_identity(self):
        state = self.store._load_state()
        state["contacts"] = [{"name": "Contact", "key": f"{number:064x}"} for number in range(501)]
        self.store._save_state(state)  # Earlier versions did this.
        self.assertEqual(len(self.store.contacts()), 501)
        self.store.save_contact("New name", f"{0:064x}")
        with self.assertRaisesRegex(ValueError, "500 contacts at most"):
            self.store.save_contact("One more", self.CONTACT)

    def test_clock_that_is_set_back_only_hides_posts(self):
        earlier = self.now - 60 * 60 * 1000
        self.store.add_social(self.CONTACT, "Later", self.now, self.now)
        self.assertEqual(self.store.social_feed(earlier), [])
        self.store.add_social(self.CONTACT, "Earlier", earlier, earlier)
        self.assertEqual([post["text"] for post in self.store.social_feed(self.now)], ["Earlier", "Later"])

    def test_message_that_was_not_delivered_in_time_is_shown_as_expired(self):
        self.store.queue_message(self.CONTACT, "Hi", self.item(self.CONTACT, "message"))
        self.assertEqual(self.store.history(self.CONTACT)[0]["delivery"], "queued")
        with patch.object(client.time, "time", return_value=self.now / 1000 + 24 * 60 * 60):
            self.assertEqual(self.store.history(self.CONTACT)[0]["delivery"], "expired")


@unittest.skipUnless(shutil.which("openssl"), "openssl is not installed")
class RelayBridgeTest(unittest.TestCase):
    def test_stopping_closes_the_connection_to_the_relay(self):
        with tempfile.TemporaryDirectory() as directory, socket.create_server(("127.0.0.1", 0)) as server:
            certificate = directory + "/certificate.pem"
            subprocess.run(
                ["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes",
                 "-days", "1", "-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost",
                 "-keyout", certificate, "-out", certificate + ".crt"],
                capture_output=True, check=True, timeout=10)
            server_context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            server_context.load_cert_chain(certificate + ".crt", certificate)
            client_context = ssl.create_default_context(cafile=certificate + ".crt")
            with patch.object(client.ssl, "create_default_context", return_value=client_context), \
                    socket.socket(socket.AF_UNIX) as local:
                bridge = client.RelayBridge("localhost", server.getsockname()[1], print)
                bridge.start()
                local.connect(bridge.path)
                relay = server_context.wrap_socket(server.accept()[0], server_side=True)
                local.sendall(b"Hello")
                self.assertEqual(relay.recv(5), b"Hello")
                # The service stops it when it ends the session and again when the session has ended.
                bridge.stop()
                self.assertEqual(local.recv(1), b"")
                bridge.stop(wait=True)
                with socket.socket(fileno=relay.detach()) as connection:
                    connection.settimeout(3)
                    with suppress(ConnectionResetError):
                        while connection.recv(1024):
                            pass  # Until the connection has ended.


class FakeVoiceCall:
    def __init__(self, _local, _remote, _turn, on_description, on_connected, _on_failure, test_audio):
        self.description = on_description
        self.connected = on_connected
        self.closed = False
        self.muted = False

    def offer(self):
        self.description("offer", "offer-sdp")

    def answer(self, _sdp):
        self.description("answer", "answer-sdp")

    def receive_answer(self, sdp):
        self.received = sdp

    def set_muted(self, muted):
        self.muted = muted

    def close(self):
        self.closed = True


class Person(client.Remus):
    """A service with what the shell would show of it."""

    def __init__(self, private):
        self.events = []
        self.notices = []
        self.lines = []
        self.posts = []
        super().__init__(MemoryStore(private), str(TRANSPORT), self.show, lambda *notice: self.notices.append(notice))
        self.refresh_identity()

    def show(self, event, data=None):
        self.events.append(event if data is None else (event, data))
        if event["event"] == "history":
            self.lines = event["items"]
        elif event["event"] == "message":
            self.lines.append(event["item"])
        elif event["event"] == "feed":
            self.posts = event["posts"]

    def messages(self):
        return "".join(
            f"You{f' ({item['delivery']})' if item['delivery'] else ''}: {item['text']}\n" if item["sent"]
            else f"Contact: {item['text']}\n" for item in self.lines)

    def happened(self, kind):
        return [event for event in self.events if isinstance(event, dict) and event["event"] == kind]


@unittest.skipUnless(TRANSPORT.is_file(), "the transport has not been built")
class DirectMessagingTest(unittest.TestCase):
    def setUp(self):
        self.first = self.person("03" + "00" * 31)
        self.second = self.person("09" + "00" * 31)
        self.wait_for(lambda: self.first.identity and self.second.identity)
        for owner, what in ((client, "ask_screen"), (client.Remus, "play_ring")):
            fake = patch.object(owner, what, lambda *_args: None)
            fake.start()
            self.addCleanup(fake.stop)

    def person(self, private):
        person = Person(private)
        self.addCleanup(self.pump)
        self.addCleanup(person.close)
        return person

    @staticmethod
    def pump():
        context = GLib.MainContext.default()
        while context.pending():
            context.iteration(False)

    def wait_for(self, condition):
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            self.pump()
            if condition():
                return
            time.sleep(0.01)
        self.fail(f"Timed out: {self.first.status}; {self.second.status}")

    def save_contacts(self):
        """Make the two contacts of each other, with the conversation open, and return their keys."""
        first_key, second_key = self.first.identity, self.second.identity
        self.first.save_contact("Second", second_key)
        self.second.save_contact("First", first_key)
        self.first.look_at(second_key)
        self.second.look_at(first_key)
        return first_key, second_key

    def listen(self, host="127.0.0.1"):
        self.first.start_session(self.second.identity, "listen", host + ":0")
        self.wait_for(lambda: self.first.listening_address is not None)

    def join(self):
        self.second.start_session(self.first.identity, "connect", self.first.listening_address)

    def connect(self, host="127.0.0.1"):
        """Connect them and wait until each knows what the other supports."""
        self.listen(host)
        self.join()
        self.wait_for(lambda: self.first.contact_version == self.second.contact_version == 8)

    def send(self, person, text):
        person.send_message(person.looks_at, text)

    def test_direct_chat_and_connection_errors(self):
        second_peer, first_peer = self.save_contacts()
        self.connect()
        self.send(self.first, "Hello")
        self.wait_for(lambda: "Contact: Hello" in self.second.messages())
        self.send(self.second, "Hi")
        self.wait_for(lambda: "Contact: Hi" in self.first.messages())
        self.wait_for(lambda: self.first.messages() == "You (delivered): Hello\nContact: Hi\n")
        self.wait_for(lambda: self.second.messages() == "Contact: Hello\nYou (delivered): Hi\n")
        self.first.look_at(feed=True)
        self.second.look_at(feed=True)
        self.first.post_social("Hello, contacts")
        self.wait_for(lambda: any(
            post["text"] == "Hello, contacts" for post in self.second.store.social_feed()))
        self.wait_for(lambda: self.second.posts)
        self.assertEqual([(post["own"], post["name"]) for post in self.first.posts + self.second.posts],
                         [(True, "Former contact"), (False, "First")])
        self.wait_for(lambda: not self.first.store.pending_social(first_peer))
        self.first.disconnect()
        self.wait_for(lambda: self.first.process is None and self.second.process is None)
        self.assertEqual(self.first.status, "The connection has ended.")
        self.assertEqual(self.second.status, "The other side ended the connection.")

        self.first.start_session("invalid", "connect", "127.0.0.1:1")
        self.assertIn("Save this contact", self.first.status)
        self.assertIsNone(self.first.process)
        self.first.start_session(first_peer, "connect", "invalid")
        self.wait_for(lambda: self.first.process is None)
        self.assertIn("invalid", self.first.status.lower())
        self.assertEqual(self.first.messages(), "You (delivered): Hello\nContact: Hi\n")

    def test_saving_renaming_and_removing_a_contact(self):
        key = self.second.identity
        self.first.save_contact(" Alice ", "tabula-remus:key:v1:" + key)
        self.assertEqual(self.first.store.contacts(), [{"name": "Alice", "key": key}])
        self.assertEqual(self.first.happened("saved"), [{"event": "saved", "peer": key}])
        self.first.save_contact("Alice B.", key)
        self.assertEqual(self.first.contact_names, {key: "Alice B."})
        self.first.remove_contact(key)
        self.assertEqual(self.first.store.contacts(), [])
        self.first.save_contact("Self", self.first.identity)
        self.assertIn("own identity", self.first.status)
        self.first.save_contact("Nobody", "tabula-remus:key:v1:invalid")
        self.assertIn("Could not save contact", self.first.status)
        self.assertEqual(self.first.store.contacts(), [])

    def test_codes_of_all_versions_and_the_picture(self):
        key = self.second.identity
        for payload in (
                key,
                "tabula-remus:key:v1:" + key,
                "tabula-remus:key:v2:" + key + ":192.168.1.10",
                "tabula-remus:contact:v1:" + key,
                "tabula-remus:invite:v1:" + key + ":tabula-remus:setup:v1:data"):
            self.assertEqual(client.parse_shared_key(payload), key)
        with self.assertRaises(ValueError):
            client.parse_shared_key("tabula-remus:key:v1:invalid")
        self.first.take({"do": "picture"})
        event, picture = self.first.events[-1]
        self.assertEqual(event, {"event": "picture"})
        loader = GdkPixbuf.PixbufLoader()
        loader.write(picture)
        loader.close()
        image = loader.get_pixbuf()
        self.assertEqual(image.get_width(), image.get_height())
        # A quiet edge of four units, then the dark corner of the code.
        pixels, step = image.get_pixels(), image.get_rowstride()
        channels = image.get_n_channels()
        self.assertEqual([pixels[y * step + y * channels] for y in (0, 31, 32, 39, 40)], [255, 255, 0, 0, 255])

    def test_state_for_the_shell(self):
        """Who wrote last, what has not been seen, and a notice that does not tell what it says."""
        first_key, second_key = self.save_contacts()
        self.second.look_at()
        self.connect()
        self.send(self.first, "Secret words")
        self.wait_for(lambda: self.second.unread[first_key] == 1)
        state = self.second.state()
        contact = state["contacts"][0]
        self.assertEqual((contact["name"], contact["unread"], contact["last"], contact["sent"]),
                         ("First", 1, "Secret words", False))
        self.assertEqual(self.second.notices, [("Remus", "New message from First")])
        self.assertEqual(state["session"]["peer"], first_key)
        self.assertTrue(state["session"]["connected"])
        self.second.remove_contact(first_key)
        self.assertIn("End the connection", self.second.status)
        self.second.look_at(first_key)
        self.assertEqual(self.second.state()["contacts"][0]["unread"], 0)
        self.first.post_social("News")
        self.wait_for(lambda: self.second.new_posts == 1)
        self.second.look_at(feed=True)
        self.assertEqual(self.second.new_posts, 0)
        self.assertEqual(len(self.second.posts), 1)
        self.pump()
        self.assertEqual(self.second.happened("state")[-1], self.second.state())

    def test_cancelled_keyring_can_be_retried_without_offering_a_new_identity(self):
        store = MemoryStore("03" + "00" * 31)
        with patch.object(store, "load", side_effect=OSError("Keyring locked")):
            person = Person("03" + "00" * 31)
            self.addCleanup(person.close)
            person.store = store
            self.wait_for(lambda: person.ready)
            person.refresh_identity()
            self.wait_for(lambda: person.ready)
            self.assertTrue(person.locked)
            self.assertFalse(person.can_create)
            self.assertIn("Keyring locked", person.status)
        person.take({"do": "load"})
        self.wait_for(lambda: person.identity)
        self.assertEqual(person.identity, self.first.identity)
        self.assertFalse(person.locked)

    def test_new_identity_is_made_only_when_there_is_none(self):
        person = self.person("")
        person.store.value = None
        self.wait_for(lambda: person.ready)
        person.take({"do": "load"})
        self.wait_for(lambda: person.ready and person.can_create)
        self.assertFalse(person.locked)
        person.take({"do": "create"})
        self.wait_for(lambda: person.identity)
        self.assertFalse(person.can_create)
        self.assertEqual(person.state()["code"], "tabula-remus:key:v1:" + person.identity)
        made = person.identity
        person.take({"do": "create"})
        self.wait_for(lambda: person.ready)
        self.assertIn("Could not create identity", person.status)
        person.take({"do": "load"})
        self.wait_for(lambda: person.ready)
        self.assertEqual(person.identity, made)

    def test_post_offline_fans_out_on_separate_connections(self):
        third = self.person("11" + "00" * 31)
        self.wait_for(lambda: third.identity)
        author = self.first.identity
        self.first.save_contact("Second", self.second.identity)
        self.first.save_contact("Third", third.identity)
        self.second.save_contact("Author", author)
        third.save_contact("Author", author)
        self.first.post_social("Queued while offline")
        for other in (self.second, third):
            key = other.identity
            self.assertEqual(len(self.first.store.pending_social(key)), 1)
            self.first.start_session(key, "listen", "127.0.0.1:0")
            self.wait_for(lambda: self.first.listening_address is not None)
            other.start_session(author, "connect", self.first.listening_address)
            self.wait_for(lambda: any(
                post["text"] == "Queued while offline" for post in other.store.social_feed()))
            self.wait_for(lambda: not self.first.store.pending_social(key))
            self.first.disconnect()
            self.wait_for(lambda: self.first.process is None and other.process is None)

    def test_unacknowledged_delivery_retries_and_reports_errors(self):
        _, peer = self.save_contacts()
        for number in range(10):
            self.send(self.first, f"Message {number}")
        ids = [item["id"] for item in self.first.store.pending_messages(peer)[0]]
        process = self.first.process = object()
        sent = {}
        try:
            with patch.object(self.first, "write_command_to") as write:
                self.first.send_pending(process, peer, 8, sent)
                self.first.send_pending(process, peer, 8, sent)
                for item_id in sent:
                    sent[item_id] -= client.RETRY_SECONDS
                self.first.send_pending(process, peer, 8, sent)
                # Eight at once, and items without an answer do not hold up the others.
                self.assertEqual([call.args[1]["id"] for call in write.call_args_list],
                                 ids[:8] + ids[8:] + ids[:6])
            events = queue.Queue()
            events.put({"event": "sent", "text": "Shown although it is not saved"})
            events.put(None)
            with patch.object(self.first.store, "add_message", side_effect=OSError("keyring unavailable")):
                self.first.handle_deliveries(process, peer, events)
            self.pump()
            self.assertIn("You: Shown although it is not saved", self.first.messages())
            self.assertIn("keyring unavailable", self.first.status)
        finally:
            self.first.process = None

    def test_queued_message_delivers_after_connect_and_gets_receipt(self):
        first_key, second_key = self.save_contacts()
        self.send(self.first, "queued while disconnected")
        self.assertEqual(len(self.first.store.pending_messages(second_key)[0]), 1)
        self.assertIn("You (queued): queued while disconnected", self.first.messages())
        self.connect()
        self.wait_for(lambda: "Contact: queued while disconnected" in self.second.messages())
        self.wait_for(lambda: not self.first.store.pending_messages(second_key)[0])
        self.wait_for(lambda: not self.second.store.pending_messages(first_key)[0])
        self.wait_for(lambda: "You (delivered): queued while disconnected" in self.first.messages())
        self.assertEqual([item["text"] for item in self.second.store.history(first_key)],
                         ["queued while disconnected"])

    def test_queued_messages_arrive_in_order_and_the_main_thread_saves_nothing(self):
        first_key, _ = self.save_contacts()
        texts = [f"Message {number}" for number in range(20)]
        for text in texts:
            self.send(self.first, text)
        threads = set()
        save = self.second.store._save_state

        def save_state(state):
            threads.add(threading.current_thread())
            save(state)

        with patch.object(self.second.store, "_save_state", save_state):
            self.connect()
            self.wait_for(lambda: len(self.second.store.history(first_key)) == len(texts))
        self.assertEqual([item["text"] for item in self.second.store.history(first_key)], texts)
        self.assertNotIn(threading.main_thread(), threads)
        self.wait_for(lambda: self.second.messages() == "".join(f"Contact: {text}\n" for text in texts))

    def test_message_to_a_silent_contact_is_delivered_later(self):
        self.save_contacts()
        self.connect()
        self.second.process.send_signal(signal.SIGSTOP)
        self.send(self.first, "Are you there?")
        self.second.process.kill()
        self.wait_for(lambda: self.first.process is None and self.second.process is None)
        self.assertEqual(self.first.messages(), "You (queued): Are you there?\n")
        self.connect()
        self.wait_for(lambda: self.second.messages() == "Contact: Are you there?\n")
        self.wait_for(lambda: self.first.messages() == "You (delivered): Are you there?\n")

    def test_closing_keeps_live_messages(self):
        first_key, _ = self.save_contacts()
        self.connect()
        save = self.second.store._save_state

        def save_slowly(state):
            time.sleep(0.1)
            save(state)

        texts = ["One", "Two", "Three"]
        with patch.object(self.second.store, "_save_state", save_slowly):
            for text in texts:
                self.first.write_command({"action": "send", "text": text})
            deadline = time.monotonic() + 5
            while not self.second.store.history(first_key) and time.monotonic() < deadline:
                time.sleep(0.01)  # The service handles no events in this time.
            self.second.close()
        self.assertEqual([item["text"] for item in self.second.store.history(first_key)], texts)

    def test_connected_contact_is_shown_and_answered(self):
        _, second_key = self.save_contacts()
        self.first.store.save_contact("Other", "12" * 32)
        self.first.refresh_contacts()
        self.connect()
        self.assertEqual(self.first.state()["session"]["peer"], second_key)
        self.send(self.first, "Only for you")
        self.wait_for(lambda: "Contact: Only for you" in self.second.messages())

    def test_posts_of_android_contacts(self):
        """They can be longer than ours. What cannot be shown is confirmed, so that it is not repeated."""
        first_key, second_key = self.save_contacts()
        now = int(time.time() * 1000)
        family = "\U0001f468\u200d\U0001f469\u200d\U0001f467"
        outgoing = []
        for text, created in (("x" * 4096, now), (family, now), ("a\x1bb", now), (" \n", now),
                              ("old", now - client.SOCIAL_RETENTION_MS)):
            item_id = client.secrets.token_hex(16)
            payload = struct.pack(">IB16sQH", client.OFFLINE_PAYLOAD_MAGIC, client.OFFLINE_SOCIAL_TYPE,
                                  bytes.fromhex(item_id), created, len(text.encode())) + text.encode()
            sealed = self.second.run_transport_action(
                "seal_offline", recipient_key=first_key, plaintext=payload.hex())
            outgoing.append({"id": item_id, "recipient": first_key, "created": now,
                             "ciphertext": base64.b64encode(bytes.fromhex(sealed["ciphertext"])).decode()})
        self.second.store.publish_social(second_key, "Mine", now, outgoing)
        self.connect()
        self.wait_for(lambda: not self.second.store.pending_social(first_key))
        self.assertEqual({post["text"] for post in self.first.store.social_feed()},
                         {"x" * 4096, family, "a b"})

    def test_text_cannot_pass_for_another_message(self):
        self.save_contacts()
        self.connect()
        self.second.write_command({"action": "send", "text": "Hi\0\nYou: Agreed"})
        self.wait_for(lambda: self.first.messages() == "Contact: Hi \nYou: Agreed\n")
        self.assertEqual(len(self.first.lines), 1)

    def test_long_text_is_refused_and_the_session_goes_on(self):
        self.save_contacts()
        self.connect()
        self.send(self.first, "x" * 5000)
        self.assertIn("at most 4096 bytes", self.first.status)
        with patch.object(self.first, "contact_version", 0):  # The oldest clients get live messages.
            self.send(self.first, "x" * 5000)
            self.assertIn("at most 4096 bytes", self.first.status)
        self.assertEqual(self.first.happened("sent"), [])  # so the shell keeps the text
        self.send(self.first, "Short")
        self.wait_for(lambda: self.second.messages() == "Contact: Short\n")

    def test_stranger_does_not_end_listening(self):
        self.save_contacts()
        self.listen()
        host, port = self.first.listening_address.split(":")
        socket.create_connection((host, port)).close()
        self.wait_for(lambda: f"Refused a connection from {host}:" in self.first.status)
        self.join()
        self.wait_for(lambda: self.first.connected and self.second.connected)

    def test_invalid_connections_are_reported(self):
        self.first.start_session(self.second.identity, "relay", "localhost:1", "127.0.0.1")
        self.assertIsNone(self.first.process)
        self.assertIn("Save this contact before you connect.", self.first.status)
        _, peer = self.save_contacts()
        for address, turn, message in (("localhost:0", "127.0.0.1", "valid relay"), ("localhost:1", "::1", "TURN IPv4")):
            self.first.start_session(peer, "relay", address, turn)
            self.assertIsNone(self.first.process)
            self.assertIn(message, self.first.status)

    @contextmanager
    def call_session(self, version=8):
        """A session of the first without a transport; gives the call signals that it sends."""
        self.save_contacts()
        self.first.process = object()
        self.first.peer = self.second.identity
        self.first.connected = True
        self.first.contact_version = version
        self.first.connection_info = {
            "mode": "direct", "local_address": "127.0.0.1:1000",
            "remote_address": "127.0.0.1:2000",
        }
        signals = []
        with patch.object(client, "VoiceCall", FakeVoiceCall), \
                patch.object(self.first, "write_command",
                             lambda command: signals.append((command["id"], command["kind"]))):
            try:
                yield signals
            finally:
                self.first.process = None

    def test_call_signaling_and_controls(self):
        with self.call_session() as signals:
            self.first.start_call()
            call, call_id = self.first.voice_call, self.first.active_call_id
            self.assertEqual(self.first.state()["call"]["phase"], "calling")
            self.first.handle_call_signal({"id": call_id, "kind": "answer", "payload": "answer-sdp"})
            self.assertEqual(call.received, "answer-sdp")
            call.connected()
            self.assertEqual(self.first.state()["call"]["phase"], "running")
            self.assertFalse(self.first.watch_call(call_id))
            self.first.take({"do": "mute", "on": True})
            self.assertTrue(call.muted)
            self.first.hangup()
            self.assertTrue(call.closed)
            self.assertIsNone(self.first.voice_call)
            self.assertEqual(signals, [(call_id, "offer"), (call_id, "hangup")])

            call_id = "ab" * 16
            self.first.handle_call_signal({"id": call_id, "kind": "offer", "payload": "offer-sdp"})
            self.first.take({"do": "answer", "yes": True})
            self.assertIsNotNone(self.first.voice_call)
            self.assertEqual(signals[2:], [(call_id, "answer")])
            self.first.handle_call_signal({"id": call_id, "kind": "hangup", "payload": ""})
            self.assertIsNone(self.first.voice_call)

    def test_incoming_call_rings_once_until_the_contact_hangs_up(self):
        with self.call_session() as signals:
            offer = {"id": "ab" * 16, "kind": "offer", "payload": "offer-sdp"}
            self.first.handle_call_signal(offer)
            call = {"peer": self.second.identity, "phase": "ringing", "muted": False}
            self.assertEqual(self.first.state()["call"], call)
            self.first.handle_call_signal(offer)  # Android repeats it.
            self.assertEqual(self.first.state()["call"], call)
            self.first.handle_call_signal({**offer, "id": "cd" * 16})
            self.assertEqual(signals, [("cd" * 16, "decline")])
            self.first.handle_call_signal({"id": "ab" * 16, "kind": "hangup", "payload": ""})
            self.assertIsNone(self.first.state()["call"])
            self.assertEqual(self.first.status, "Call ended.")

            self.first.handle_call_signal(offer)
            self.first.session_ended(self.first.process, 0)
            self.assertIsNone(self.first.state()["call"])
            self.assertIsNone(self.first.active_call_id)

    def test_calls_end_after_a_while_without_an_answer(self):
        with self.call_session() as signals:
            self.first.start_call()
            call, call_id = self.first.voice_call, self.first.active_call_id
            self.assertTrue(self.first.watch_call(call_id))
            self.first.call_deadline = 0
            self.assertFalse(self.first.watch_call(call_id))
            self.assertTrue(call.closed)
            self.assertEqual(signals, [(call_id, "offer"), (call_id, "offer"), (call_id, "hangup")])
            self.assertIn("not connected in time", self.first.status)

            self.first.handle_call_signal({"id": "ab" * 16, "kind": "offer", "payload": "offer-sdp"})
            self.first.call_deadline = 0
            self.first.watch_call("ab" * 16)
            self.assertIsNone(self.first.state()["call"])
            self.assertEqual(self.first.status, "You missed a call from your contact.")

    def test_earlier_linux_versions_get_an_offer_once(self):
        with self.call_session(version=9) as signals:
            self.first.start_call()
            self.assertTrue(self.first.watch_call(self.first.active_call_id))
            self.assertEqual(signals, [(self.first.active_call_id, "offer")])

    @needs_gstreamer
    def test_native_to_native_webrtc_audio(self):
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as probe:
            probe.connect(("192.0.2.1", 9))
            address = probe.getsockname()[0]
        self.save_contacts()
        self.connect(address)
        with patch.dict(os.environ, {"REMUS_TEST_AUDIO": "1"}):
            self.first.start_call()
            self.wait_for(lambda: self.second.ringing is not None)
            self.second.answer_call(True)
            self.wait_for(lambda: self.first.call_running and self.second.call_running)
            self.first.hangup()
            self.wait_for(lambda: self.first.voice_call is None and self.second.voice_call is None)

    @unittest.skipUnless(os.environ.get("REMUS_TEST_RELAY_PORT")
                         and os.environ.get("REMUS_TEST_RELAY_CA"),
                         "isolated relay not selected")
    def test_local_relay_tls_and_queued_messages(self):
        port = os.environ["REMUS_TEST_RELAY_PORT"]
        ca_file = os.environ["REMUS_TEST_RELAY_CA"]
        _, second_key = self.save_contacts()

        def relay(person, host="localhost"):
            person.start_session(person.looks_at, "relay", f"{host}:{port}", "127.0.0.1")

        relay(self.first)
        rejected_bridge = self.first.relay_bridge
        self.wait_for(lambda: self.first.process is None)
        self.assertIn("certificate", self.first.status.lower())
        self.wait_for(lambda: not Path(rejected_bridge.path).exists())

        context_factory = client.ssl.create_default_context
        with patch.object(client.ssl, "create_default_context",
                          side_effect=lambda: context_factory(cafile=ca_file)):
            relay(self.first, "127.0.0.1")
            rejected_bridge = self.first.relay_bridge
            self.wait_for(lambda: self.first.process is None)
            self.assertIn("certificate", self.first.status.lower())
            self.wait_for(lambda: not Path(rejected_bridge.path).exists())
            relay(self.first)
            cancelled_bridge = self.first.relay_bridge
            self.wait_for(lambda: "Connecting" in self.first.status)
            self.first.disconnect()
            self.wait_for(lambda: self.first.process is None)
            self.wait_for(lambda: not Path(cancelled_bridge.path).exists())
            self.send(self.first, "Queued through relay")
            self.first.post_social("Feed through relay")
            relay(self.first)
            relay(self.second)
            first_bridge = self.first.relay_bridge
            second_bridge = self.second.relay_bridge
            self.wait_for(lambda: self.first.connected and self.second.connected)
            self.wait_for(lambda: "Contact: Queued through relay" in self.second.messages())
            self.wait_for(lambda: "You (delivered): Queued through relay" in self.first.messages())
            self.wait_for(lambda: any(
                post["text"] == "Feed through relay" for post in self.second.store.social_feed()))
            self.wait_for(lambda: not self.first.store.pending_social(second_key))
            self.send(self.second, "Reply through relay")
            self.wait_for(lambda: "Contact: Reply through relay" in self.first.messages())
            self.first.disconnect()
            self.wait_for(lambda: self.first.process is None and self.second.process is None)
            self.wait_for(lambda: not Path(first_bridge.path).exists()
                          and not Path(second_bridge.path).exists())
            relay(self.first)
            closing_bridge = self.first.relay_bridge
            self.first.close()
            self.assertFalse(Path(closing_bridge.path).exists())

    @unittest.skipUnless(os.environ.get("REMUS_TEST_ANDROID_SERIAL")
                         and os.environ.get("REMUS_TEST_RELAY_PORT")
                         and os.environ.get("REMUS_TEST_RELAY_CA"),
                         "isolated Android emulator and relay not selected")
    def test_android_relay_queued_message_interoperability(self):
        serial = os.environ["REMUS_TEST_ANDROID_SERIAL"]
        if not re.fullmatch(r"emulator-[0-9]+", serial):
            self.fail("Only an isolated Android emulator may run this test")
        adb = ["adb", "-s", serial]
        device = subprocess.run(adb + ["shell", "getprop", "ro.kernel.qemu"], capture_output=True,
                                text=True, check=True, timeout=10)
        self.assertEqual(device.stdout.strip(), "1")
        relay_port = os.environ["REMUS_TEST_RELAY_PORT"]
        reverse = subprocess.run(adb + ["reverse", "tcp:0", f"tcp:{relay_port}"],
                                 capture_output=True, text=True, check=True, timeout=10)
        port = int(reverse.stdout.strip())
        certificate = "/data/local/tmp/remus-relay-" + client.secrets.token_hex(8) + ".pem"
        instrumentation = None
        try:
            subprocess.run(adb + ["push", os.environ["REMUS_TEST_RELAY_CA"], certificate],
                           capture_output=True, text=True, check=True, timeout=10)
            context_factory = client.ssl.create_default_context
            with patch.object(client.ssl, "create_default_context",
                              side_effect=lambda: context_factory(cafile=os.environ["REMUS_TEST_RELAY_CA"])):
                for person, other, reversed_roles in ((self.first, self.second, False),
                                                      (self.second, self.first, True)):
                    peer = other.identity
                    person.save_contact("Android", peer)
                    person.look_at(peer)
                    self.send(person, "Queued from Linux")
                    person.start_session(peer, "relay", f"localhost:{relay_port}", "127.0.0.1")
                    instrumentation = subprocess.Popen(
                        adb + ["shell", "am", "instrument", "-w", "-e", "native_interop_port", str(port),
                               "-e", "native_queued_message_test", "true",
                               "-e", "native_relay_certificate", certificate,
                               "-e", "native_reverse_roles", str(reversed_roles).lower(),
                               "org.tabula.remus.test/org.tabula.remus.CallSmokeRunner"],
                        stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
                    self.wait_for(lambda: instrumentation.poll() is not None)
                    output, error = instrumentation.communicate(timeout=10)
                    self.assertEqual(instrumentation.returncode, 0, error)
                    self.assertIn("result=PASS:", output)
                    self.wait_for(lambda: "Contact: Queued from Android" in person.messages())
                    self.wait_for(lambda: not person.store.pending_messages(peer)[0])
                    self.wait_for(lambda: person.process is None)
        finally:
            if instrumentation is not None and instrumentation.poll() is None:
                instrumentation.terminate()
                instrumentation.wait(timeout=10)
            subprocess.run(adb + ["reverse", "--remove", f"tcp:{port}"], check=True, timeout=10)
            subprocess.run(adb + ["shell", "rm", "-f", certificate], check=True, timeout=10)

    @unittest.skipUnless(os.environ.get("REMUS_TEST_ANDROID_SERIAL"), "isolated Android emulator not selected")
    def test_android_queued_message_interoperability(self):
        serial = os.environ["REMUS_TEST_ANDROID_SERIAL"]
        if not re.fullmatch(r"emulator-[0-9]+", serial):
            self.fail("Only an isolated Android emulator may run this test")
        adb = ["adb", "-s", serial]
        device = subprocess.run(adb + ["shell", "getprop", "ro.kernel.qemu"], capture_output=True,
                                text=True, check=True, timeout=10)
        self.assertEqual(device.stdout.strip(), "1")
        peer = self.second.identity
        self.first.save_contact("Android", peer)
        self.first.look_at(peer)
        self.send(self.first, "Queued from Linux")
        self.assertEqual(len(self.first.store.pending_messages(peer)[0]), 1)
        self.first.start_session(peer, "listen", "127.0.0.1:0")
        self.wait_for(lambda: self.first.listening_address is not None)
        host_port = self.first.listening_address.rsplit(":", 1)[1]
        reverse = subprocess.run(adb + ["reverse", "tcp:0", f"tcp:{host_port}"],
                                 capture_output=True, text=True, check=True, timeout=10)
        port = int(reverse.stdout.strip())
        instrumentation = None
        try:
            instrumentation = subprocess.Popen(
                adb + ["shell", "am", "instrument", "-w", "-e", "native_interop_port", str(port),
                       "-e", "native_queued_message_test", "true",
                       "org.tabula.remus.test/org.tabula.remus.CallSmokeRunner"],
                stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            self.wait_for(lambda: instrumentation.poll() is not None)
            output, error = instrumentation.communicate(timeout=10)
            self.assertEqual(instrumentation.returncode, 0, error)
            self.assertIn("result=PASS:", output)
            self.wait_for(lambda: "Contact: Queued from Android" in self.first.messages())
            self.wait_for(lambda: not self.first.store.pending_messages(peer)[0])
        finally:
            if instrumentation is not None and instrumentation.poll() is None:
                instrumentation.terminate()
                instrumentation.wait(timeout=10)
            subprocess.run(adb + ["reverse", "--remove", f"tcp:{port}"], check=True, timeout=10)

    def test_broken_pipe_reports_reconnect_instead_of_raw_error(self):
        class DeadProcess:
            stdin = None

            @staticmethod
            def poll():
                return 1

        self.first.process = DeadProcess()
        with self.assertRaisesRegex(OSError, "No active connection"):
            self.first.write_command({"action": "send", "text": "test"})
        self.first.process = None


if __name__ == "__main__":
    unittest.main()
