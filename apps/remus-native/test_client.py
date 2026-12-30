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
gi.require_version("Gtk", "3.0")
from gi.repository import GLib, Gtk

HERE = Path(__file__).resolve().parent
TRANSPORT = HERE.parents[1] / "crates/remus-native/target/debug/tabula-remus-transport"
spec = importlib.util.spec_from_file_location("tabula_remus", HERE / "tabula-remus.py")
client = importlib.util.module_from_spec(spec)
spec.loader.exec_module(client)
from test_voice_call import needs_gstreamer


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
                # The window stops it when it ends the session and again when the session has ended.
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


class DirectMessagingTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if not Gtk.init_check()[0]:
            raise unittest.SkipTest("GTK display unavailable")
        if not TRANSPORT.is_file():
            raise RuntimeError("Build the native transport before running this test")

    def setUp(self):
        self.first = client.RemusWindow(MemoryStore("03" + "00" * 31), str(TRANSPORT))
        self.second = client.RemusWindow(MemoryStore("09" + "00" * 31), str(TRANSPORT))
        self.first.show_all()
        self.second.show_all()
        self.wait_for(lambda: self.first.identity.get_text() and self.second.identity.get_text())

    def tearDown(self):
        self.first.destroy()
        self.second.destroy()
        self.pump()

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
        self.fail(f"Timed out: {self.first.status.get_text()}; {self.second.status.get_text()}")

    @staticmethod
    def shown(view):
        buffer = view.get_buffer()
        return buffer.get_text(buffer.get_start_iter(), buffer.get_end_iter(), True)

    def messages(self, window):
        return self.shown(window.messages)

    def feed(self, window):
        return self.shown(window.feed_text)

    def save_contacts(self):
        """Make the windows contacts of each other and return their keys."""
        first_key = self.first.identity.get_text()
        second_key = self.second.identity.get_text()
        self.first.store.save_contact("Second", second_key)
        self.second.store.save_contact("First", first_key)
        self.first.refresh_contacts(second_key)
        self.second.refresh_contacts(first_key)
        return first_key, second_key

    def listen(self, host="127.0.0.1"):
        self.first.address.set_text(host + ":0")
        self.first.listen_button.clicked()
        self.wait_for(lambda: self.first.listening_address is not None)
        self.second.address.set_text(self.first.listening_address)

    def connect_windows(self, host="127.0.0.1"):
        """Connect them and wait until each knows what the other supports."""
        self.listen(host)
        self.second.connect_button.clicked()
        self.wait_for(lambda: self.first.contact_version == self.second.contact_version == 8)

    def test_direct_chat_and_connection_errors(self):
        second_peer, first_peer = self.save_contacts()
        self.connect_windows()
        self.first.message.set_text("Hello")
        self.first.send_button.clicked()
        self.wait_for(lambda: "Contact: Hello" in self.messages(self.second))
        self.second.message.set_text("Hi")
        self.second.send_button.clicked()
        self.wait_for(lambda: "Contact: Hi" in self.messages(self.first))
        self.wait_for(lambda: self.messages(self.first) == "You (delivered): Hello\nContact: Hi\n")
        self.wait_for(lambda: self.messages(self.second) == "Contact: Hello\nYou (delivered): Hi\n")
        self.first.feed_button.clicked()
        self.first.post_entry.set_text("Hello, contacts")
        self.first.post_button.clicked()
        self.wait_for(lambda: any(
            post["text"] == "Hello, contacts" for post in self.second.store.social_feed()))
        self.wait_for(lambda: "First ·" in self.feed(self.second))
        self.assertIn("You ·", self.feed(self.first))
        self.wait_for(lambda: not self.first.store.pending_social(first_peer))
        self.first.disconnect_button.clicked()
        self.wait_for(lambda: self.first.process is None and self.second.process is None)
        self.assertEqual(self.first.status.get_text(), "Connection stopped.")
        self.assertEqual(self.second.status.get_text(), "The other side ended the connection.")

        self.first.peer.set_text("invalid")
        self.first.connect_button.clicked()
        self.assertIn("verified", self.first.status.get_text())
        self.assertIsNone(self.first.process)

        self.first.peer.set_text(first_peer)
        self.first.address.set_text("invalid")
        self.first.connect_button.clicked()
        self.wait_for(lambda: self.first.process is None)
        self.assertIn("invalid", self.first.status.get_text().lower())
        self.assertEqual(self.messages(self.first), "You (delivered): Hello\nContact: Hi\n")

    def test_saving_selecting_and_removing_a_contact(self):
        key = self.second.identity.get_text()
        self.first.contact_name.set_text("Alice")
        self.first.peer.set_text(key)
        self.first.save_button.clicked()
        self.assertEqual(self.first.saved_contacts.get_active_id(), key)
        self.first.peer.set_text("")
        self.first.contact_name.set_text("")
        self.first.saved_contacts.set_active_id("")
        self.first.saved_contacts.set_active_id(key)
        self.assertEqual(self.first.peer.get_text(), key)
        self.assertEqual(self.first.contact_name.get_text(), "Alice")

        def confirm_removal():
            for window in Gtk.Window.list_toplevels():
                if isinstance(window, Gtk.MessageDialog):
                    window.response(Gtk.ResponseType.OK)
                    return False
            return True

        GLib.idle_add(confirm_removal)
        self.first.remove_button.clicked()
        self.assertEqual(self.first.store.contacts(), [])
        self.first.peer.set_text("")
        self.first.contact_name.set_text("Self")
        self.first.peer.set_text(self.first.identity.get_text())
        self.first.save_button.clicked()
        self.assertIn("own identity", self.first.status.get_text())
        self.assertEqual(self.first.store.contacts(), [])

    def test_public_key_payloads_and_qr_share(self):
        key = self.second.identity.get_text()
        self.assertEqual(client.parse_shared_key(key), key)
        for payload in (
                "tabula-remus:key:v1:" + key,
                "tabula-remus:key:v2:" + key + ":192.168.1.10",
                "tabula-remus:contact:v1:" + key,
                "tabula-remus:invite:v1:" + key + ":tabula-remus:setup:v1:data"):
            self.assertEqual(client.parse_shared_key(payload), key)
        with self.assertRaises(ValueError):
            client.parse_shared_key("tabula-remus:key:v1:invalid")

        self.first.contact_name.set_text("Shared key")
        self.first.peer.set_text("tabula-remus:key:v1:" + key)
        self.first.save_button.clicked()
        self.assertIn({"name": "Shared key", "key": key}, self.first.store.contacts())
        self.assertEqual(
            client.shared_key_payload(self.first.identity.get_text()),
            "tabula-remus:key:v1:" + self.first.identity.get_text())
        pixbuf = client.render_qr_pixbuf(
            client.shared_key_payload(self.first.identity.get_text()), scale=2)
        self.assertGreater(pixbuf.get_width(), 80)
        self.assertEqual(pixbuf.get_bits_per_sample(), 8)

        def close_dialog():
            for window in Gtk.Window.list_toplevels():
                if isinstance(window, Gtk.Dialog):
                    window.response(Gtk.ResponseType.CLOSE)
                    return False
            return True

        GLib.idle_add(close_dialog)
        self.first.show_identity_qr(None)

    def test_phone_sized_window(self):
        key = self.second.identity.get_text()
        self.first.store.save_contact("W" * 80, key)
        self.first.refresh_contacts(key)
        self.pump()
        self.assertLessEqual(self.first.get_preferred_width()[0], 360)
        self.assertLessEqual(self.first.get_preferred_height()[0], 640)
        self.assertEqual(self.first.view_stack.get_visible_child_name(), "contacts")
        self.first.chat_button.clicked()
        self.assertEqual(self.first.view_stack.get_visible_child_name(), "chat")
        self.first.calls_button.clicked()
        self.assertEqual(self.first.view_stack.get_visible_child_name(), "calls")
        self.first.feed_button.clicked()
        self.assertEqual(self.first.view_stack.get_visible_child_name(), "feed")
        self.first.settings_button.clicked()
        self.assertEqual(self.first.view_stack.get_visible_child_name(), "settings")

    def test_cancelled_keyring_can_be_retried_without_offering_a_new_identity(self):
        store = MemoryStore("03" + "00" * 31)
        with patch.object(store, "load", side_effect=OSError("Keyring locked")):
            window = client.RemusWindow(store, str(TRANSPORT))
            self.addCleanup(window.destroy)
            window.show_all()
            self.wait_for(lambda: window.retry_button.get_visible())
            self.assertFalse(window.create_button.get_visible())
            self.assertFalse(window.save_button.get_sensitive())
            self.assertIn("Keyring locked", window.status.get_text())
        window.retry_button.clicked()
        self.wait_for(lambda: window.identity.get_text())
        self.assertEqual(window.identity.get_text(), self.first.identity.get_text())
        self.assertFalse(window.retry_button.get_visible())

    def test_post_offline_fans_out_on_separate_connections(self):
        third = client.RemusWindow(MemoryStore("11" + "00" * 31), str(TRANSPORT))
        third.show_all()
        try:
            self.wait_for(lambda: third.identity.get_text())
            self.assertFalse(self.first.post_button.get_sensitive())
            author = self.first.identity.get_text()
            second = self.second.identity.get_text()
            third_key = third.identity.get_text()
            self.first.store.save_contact("Second", second)
            self.first.store.save_contact("Third", third_key)
            self.second.store.save_contact("Author", author)
            third.store.save_contact("Author", author)
            self.first.refresh_contacts()
            self.second.refresh_contacts()
            third.refresh_contacts()
            self.assertTrue(self.first.post_button.get_sensitive())
            self.first.post_entry.set_text("Queued while offline")
            self.first.post_button.clicked()
            for other in (self.second, third):
                key = other.identity.get_text()
                self.assertEqual(len(self.first.store.pending_social(key)), 1)
                self.first.peer.set_text(key)
                other.peer.set_text(author)
                self.first.address.set_text("127.0.0.1:0")
                self.first.listen_button.clicked()
                self.wait_for(lambda: self.first.listening_address is not None)
                other.address.set_text(self.first.listening_address)
                other.connect_button.clicked()
                self.wait_for(lambda: any(
                    post["text"] == "Queued while offline" for post in other.store.social_feed()))
                self.wait_for(lambda: not self.first.store.pending_social(key))
                self.first.disconnect_button.clicked()
                self.wait_for(lambda: self.first.process is None and other.process is None)
        finally:
            third.destroy()
            self.pump()

    def test_unacknowledged_delivery_retries_and_reports_errors(self):
        _, peer = self.save_contacts()
        for number in range(10):
            self.first.message.set_text(f"Message {number}")
            self.first.queue_button.clicked()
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
            self.assertIn("You: Shown although it is not saved", self.messages(self.first))
            self.assertIn("keyring unavailable", self.first.status.get_text())
        finally:
            self.first.process = None

    def test_queued_message_delivers_after_connect_and_gets_receipt(self):
        first_key, second_key = self.save_contacts()
        self.assertTrue(self.first.queue_button.get_sensitive())
        self.first.message.set_text("queued while disconnected")
        self.first.message.emit("activate")
        self.assertEqual(len(self.first.store.pending_messages(second_key)[0]), 1)
        self.assertIn("You (queued): queued while disconnected", self.messages(self.first))
        self.connect_windows()
        self.wait_for(lambda: "Contact: queued while disconnected" in self.messages(self.second))
        self.wait_for(lambda: not self.first.store.pending_messages(second_key)[0])
        self.wait_for(lambda: not self.second.store.pending_messages(first_key)[0])
        self.wait_for(lambda: "You (delivered): queued while disconnected" in self.messages(self.first))
        self.assertEqual([item["text"] for item in self.second.store.history(first_key)],
                         ["queued while disconnected"])

    def test_queued_messages_arrive_in_order_and_the_window_saves_nothing(self):
        first_key, _ = self.save_contacts()
        texts = [f"Message {number}" for number in range(20)]
        for text in texts:
            self.first.message.set_text(text)
            self.first.queue_button.clicked()
        threads = set()
        save = self.second.store._save_state

        def save_state(state):
            threads.add(threading.current_thread())
            save(state)

        with patch.object(self.second.store, "_save_state", save_state):
            self.connect_windows()
            self.wait_for(lambda: len(self.second.store.history(first_key)) == len(texts))
        self.assertEqual([item["text"] for item in self.second.store.history(first_key)], texts)
        self.assertNotIn(threading.main_thread(), threads)
        self.wait_for(lambda: self.messages(self.second) == "".join(f"Contact: {text}\n" for text in texts))

    def test_newest_message_is_visible(self):
        _, second_key = self.save_contacts()
        for number in range(100):
            self.first.store.add_message(second_key, False, f"Message {number}")
        self.first.chat_button.clicked()
        self.first.message.set_text("Newest")
        self.first.queue_button.clicked()
        scroll = self.first.messages.props.vadjustment
        self.wait_for(lambda: scroll.get_upper() > 1000
                      and scroll.get_value() == scroll.get_upper() - scroll.get_page_size())

    def test_message_to_a_silent_contact_is_delivered_later(self):
        self.save_contacts()
        self.connect_windows()
        self.second.process.send_signal(signal.SIGSTOP)
        self.first.message.set_text("Are you there?")
        self.first.send_button.clicked()
        self.second.process.kill()
        self.wait_for(lambda: self.first.process is None and self.second.process is None)
        self.assertEqual(self.messages(self.first), "You (queued): Are you there?\n")
        self.connect_windows()
        self.wait_for(lambda: self.messages(self.second) == "Contact: Are you there?\n")
        self.wait_for(lambda: self.messages(self.first) == "You (delivered): Are you there?\n")

    def test_closing_the_window_keeps_live_messages(self):
        first_key, _ = self.save_contacts()
        self.connect_windows()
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
                time.sleep(0.01)  # The window handles no events in this time.
            self.second.destroy()
        self.assertEqual([item["text"] for item in self.second.store.history(first_key)], texts)

    def test_connected_contact_is_shown_and_answered(self):
        _, second_key = self.save_contacts()
        self.first.store.save_contact("Other", "12" * 32)
        self.first.refresh_contacts("12" * 32)
        self.first.peer.set_text(second_key)
        self.connect_windows()
        self.assertEqual(self.first.selected_contact.get_text(), "Second")
        self.first.message.set_text("Only for you")
        self.first.queue_button.clicked()
        self.wait_for(lambda: "Contact: Only for you" in self.messages(self.second))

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
        self.connect_windows()
        self.wait_for(lambda: not self.second.store.pending_social(first_key))
        self.assertEqual({post["text"] for post in self.first.store.social_feed()},
                         {"x" * 4096, family, "a b"})

    def test_text_cannot_pass_for_another_message(self):
        self.save_contacts()
        self.connect_windows()
        self.second.write_command({"action": "send", "text": "Hi\0\nYou: Agreed"})
        self.wait_for(lambda: self.messages(self.first) == "Contact: Hi \nYou: Agreed\n")
        buffer = self.first.messages.get_buffer()
        self.assertNotEqual(buffer.get_start_iter().get_tags(), buffer.get_iter_at_line(1).get_tags())

    def test_long_text_is_refused_and_the_session_goes_on(self):
        self.save_contacts()
        self.connect_windows()
        self.first.message.set_text("x" * 5000)
        self.first.send_button.clicked()
        self.assertIn("at most 4096 bytes", self.first.status.get_text())
        with patch.object(self.first, "contact_version", 0):  # The oldest clients get live messages.
            self.first.send_button.clicked()
            self.assertIn("at most 4096 bytes", self.first.status.get_text())
        self.assertEqual(self.first.message.get_text(), "x" * 5000)
        self.first.message.set_text("Short")
        self.first.send_button.clicked()
        self.wait_for(lambda: self.messages(self.second) == "Contact: Short\n")

    def test_stranger_does_not_end_listening(self):
        self.save_contacts()
        self.listen()
        host, port = self.first.listening_address.split(":")
        socket.create_connection((host, port)).close()
        self.wait_for(lambda: f"Refused a connection from {host}:" in self.first.status.get_text())
        self.second.connect_button.clicked()
        self.wait_for(lambda: self.first.connected and self.second.connected)

    def test_invalid_connections_are_reported(self):
        self.first.peer.set_text(self.second.identity.get_text())
        self.first.relay_button.clicked()
        self.assertIsNone(self.first.process)
        self.assertIn("Save this contact before you connect.", self.first.status.get_text())
        self.save_contacts()
        self.first.relay_address.set_text("localhost:0")
        self.first.relay_button.clicked()
        self.assertIsNone(self.first.process)
        self.assertIn("valid relay", self.first.status.get_text())

    @contextmanager
    def call_session(self, version=8):
        """A session of the first window without a transport; gives the call signals that it sends."""
        self.save_contacts()
        self.first.process = object()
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
            self.first.start_call(None)
            call, call_id = self.first.voice_call, self.first.active_call_id
            self.assertTrue(self.first.hangup_button.get_sensitive())
            self.first.handle_call_signal({"id": call_id, "kind": "answer", "payload": "answer-sdp"})
            self.assertEqual(call.received, "answer-sdp")
            call.connected()
            self.assertEqual(self.first.status.get_text(), "Call connected.")
            self.assertFalse(self.first.watch_call(call_id))
            self.first.mute_button.set_active(True)
            self.assertTrue(call.muted)
            self.first.hangup(None)
            self.assertTrue(call.closed)
            self.assertIsNone(self.first.voice_call)
            self.assertEqual(signals, [(call_id, "offer"), (call_id, "hangup")])

            call_id = "ab" * 16
            self.first.handle_call_signal({"id": call_id, "kind": "offer", "payload": "offer-sdp"})
            self.first.call_question.response(Gtk.ResponseType.YES)
            self.assertIsNotNone(self.first.voice_call)
            self.assertEqual(signals[2:], [(call_id, "answer")])
            self.first.handle_call_signal({"id": call_id, "kind": "hangup", "payload": ""})
            self.assertIsNone(self.first.voice_call)

    def test_incoming_call_rings_once_until_the_contact_hangs_up(self):
        with self.call_session() as signals:
            offer = {"id": "ab" * 16, "kind": "offer", "payload": "offer-sdp"}
            self.first.handle_call_signal(offer)
            question = self.first.call_question
            self.assertEqual(question.props.text, "Incoming voice call from Second")
            self.first.handle_call_signal(offer)  # Android repeats it.
            self.assertIs(self.first.call_question, question)
            self.first.handle_call_signal({**offer, "id": "cd" * 16})
            self.assertEqual(signals, [("cd" * 16, "decline")])
            self.first.handle_call_signal({"id": "ab" * 16, "kind": "hangup", "payload": ""})
            self.assertIsNone(self.first.call_question)
            self.assertEqual(self.first.status.get_text(), "Call ended.")

            self.first.handle_call_signal(offer)
            self.first.session_ended(self.first.process, 0)
            self.assertIsNone(self.first.call_question)
            self.assertIsNone(self.first.active_call_id)

    def test_calls_end_after_a_while_without_an_answer(self):
        with self.call_session() as signals:
            self.first.start_call(None)
            call, call_id = self.first.voice_call, self.first.active_call_id
            self.assertTrue(self.first.watch_call(call_id))
            self.first.call_deadline = 0
            self.assertFalse(self.first.watch_call(call_id))
            self.assertTrue(call.closed)
            self.assertEqual(signals, [(call_id, "offer"), (call_id, "offer"), (call_id, "hangup")])
            self.assertIn("not connected in time", self.first.status.get_text())

            self.first.handle_call_signal({"id": "ab" * 16, "kind": "offer", "payload": "offer-sdp"})
            self.first.call_deadline = 0
            self.first.watch_call("ab" * 16)
            self.assertIsNone(self.first.call_question)
            self.assertEqual(self.first.status.get_text(), "You missed a call from your contact.")

    def test_earlier_linux_versions_get_an_offer_once(self):
        with self.call_session(version=9) as signals:
            self.first.start_call(None)
            self.assertTrue(self.first.watch_call(self.first.active_call_id))
            self.assertEqual(signals, [(self.first.active_call_id, "offer")])

    @needs_gstreamer
    def test_native_to_native_webrtc_audio(self):
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as probe:
            probe.connect(("192.0.2.1", 9))
            address = probe.getsockname()[0]
        self.save_contacts()
        self.connect_windows(address)
        with patch.dict(os.environ, {"REMUS_TEST_AUDIO": "1"}):
            self.first.call_button.clicked()
            self.wait_for(lambda: self.second.call_question is not None)
            self.second.call_question.response(Gtk.ResponseType.YES)
            self.wait_for(lambda: self.first.status.get_text() == "Call connected."
                          and self.second.status.get_text() == "Call connected.")
            self.first.hangup_button.clicked()
            self.wait_for(lambda: self.first.voice_call is None and self.second.voice_call is None)

    @unittest.skipUnless(os.environ.get("REMUS_TEST_RELAY_PORT")
                         and os.environ.get("REMUS_TEST_RELAY_CA"),
                         "isolated relay not selected")
    def test_local_relay_tls_and_queued_messages(self):
        port = os.environ["REMUS_TEST_RELAY_PORT"]
        ca_file = os.environ["REMUS_TEST_RELAY_CA"]
        _, second_key = self.save_contacts()
        self.first.relay_address.set_text(f"localhost:{port}")
        self.second.relay_address.set_text(f"localhost:{port}")

        self.first.relay_button.clicked()
        rejected_bridge = self.first.relay_bridge
        self.wait_for(lambda: self.first.process is None)
        self.assertIn("certificate", self.first.status.get_text().lower())
        self.wait_for(lambda: not Path(rejected_bridge.path).exists())

        context_factory = client.ssl.create_default_context
        with patch.object(client.ssl, "create_default_context",
                          side_effect=lambda: context_factory(cafile=ca_file)):
            self.first.relay_address.set_text(f"127.0.0.1:{port}")
            self.first.relay_button.clicked()
            rejected_bridge = self.first.relay_bridge
            self.wait_for(lambda: self.first.process is None)
            self.assertIn("certificate", self.first.status.get_text().lower())
            self.wait_for(lambda: not Path(rejected_bridge.path).exists())
            self.first.relay_address.set_text(f"localhost:{port}")
            self.first.relay_button.clicked()
            cancelled_bridge = self.first.relay_bridge
            self.wait_for(lambda: "Connecting" in self.first.status.get_text())
            self.first.disconnect_button.clicked()
            self.wait_for(lambda: self.first.process is None)
            self.wait_for(lambda: not Path(cancelled_bridge.path).exists())
            self.first.message.set_text("Queued through relay")
            self.first.queue_button.clicked()
            self.first.post_entry.set_text("Feed through relay")
            self.first.post_button.clicked()
            self.first.relay_button.clicked()
            self.second.relay_button.clicked()
            first_bridge = self.first.relay_bridge
            second_bridge = self.second.relay_bridge
            self.wait_for(lambda: self.first.connected and self.second.connected)
            self.wait_for(lambda: "Contact: Queued through relay" in self.messages(self.second))
            self.wait_for(lambda: "You (delivered): Queued through relay" in self.messages(self.first))
            self.wait_for(lambda: any(
                post["text"] == "Feed through relay" for post in self.second.store.social_feed()))
            self.wait_for(lambda: not self.first.store.pending_social(second_key))
            self.second.message.set_text("Reply through relay")
            self.second.send_button.clicked()
            self.wait_for(lambda: "Contact: Reply through relay" in self.messages(self.first))
            self.first.disconnect_button.clicked()
            self.wait_for(lambda: self.first.process is None and self.second.process is None)
            self.wait_for(lambda: not Path(first_bridge.path).exists()
                          and not Path(second_bridge.path).exists())
            self.first.relay_button.clicked()
            closing_bridge = self.first.relay_bridge
            self.first.destroy()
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
                for window, other, reversed_roles in ((self.first, self.second, False),
                                                      (self.second, self.first, True)):
                    peer = other.identity.get_text()
                    window.store.save_contact("Android", peer)
                    window.refresh_contacts(peer)
                    window.message.set_text("Queued from Linux")
                    window.queue_button.clicked()
                    window.relay_address.set_text(f"localhost:{relay_port}")
                    window.relay_button.clicked()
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
                    self.wait_for(lambda: "Contact: Queued from Android" in self.messages(window))
                    self.wait_for(lambda: not window.store.pending_messages(peer)[0])
                    self.wait_for(lambda: window.process is None)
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
        peer = self.second.identity.get_text()
        self.first.store.save_contact("Android", peer)
        self.first.refresh_contacts(peer)
        self.first.message.set_text("Queued from Linux")
        self.first.queue_button.clicked()
        self.assertEqual(len(self.first.store.pending_messages(peer)[0]), 1)
        self.first.address.set_text("127.0.0.1:0")
        self.first.listen_button.clicked()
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
            self.wait_for(lambda: "Contact: Queued from Android" in self.messages(self.first))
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
