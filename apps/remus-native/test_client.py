import importlib.util
import copy
import os
from pathlib import Path
import re
import socket
import subprocess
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


class FakeStore:
    def __init__(self, value):
        self.value = value
        self.saved = {}
        self.messages = {}
        self.posts = []
        self.outbox = []

    def load(self):
        return self.value

    def contacts(self):
        return [{"name": name, "key": key} for key, name in self.saved.items()]

    def save_contact(self, name, key):
        client.IdentityStore._validate_contact(name, key)
        self.saved[key] = name

    def remove_contact(self, key):
        del self.saved[key]

    def history(self, peer):
        return [item.copy() for item in self.messages.get(peer, [])]

    def add_message(self, peer, sent, text):
        self.messages.setdefault(peer, []).append(
            {"peer": peer, "sent": sent, "text": text, "timestamp": 1})

    def social_feed(self):
        return [post.copy() for post in self.posts]

    def add_social(self, author, text, timestamp, _now=None):
        self.posts.append({"author": author, "text": text, "timestamp": timestamp})

    def publish_social(self, author, text, timestamp, outgoing):
        self.add_social(author, text, timestamp)
        self.outbox.extend(item.copy() for item in outgoing)

    def pending_social(self, recipient):
        return [item.copy() for item in self.outbox if item["recipient"] == recipient]

    def acknowledge_social(self, recipient, item_id):
        before = len(self.outbox)
        self.outbox = [
            item for item in self.outbox
            if not (item["recipient"] == recipient and item["id"] == item_id)]
        return len(self.outbox) != before

    def pending_messages(self, _recipient):
        return [], 0

    def acknowledge_message(self, _recipient, _item_id, _kind):
        return False


class MemoryStore(client.IdentityStore):
    def __init__(self, value):
        self.lock = threading.RLock()
        self.state = {"version": 5, "private_key": value, "contacts": [],
                      "history": [], "social_posts": [], "outbox": [],
                      "message_outbox": [], "received_messages": []}

    def _locked(self):
        return self.lock

    def _load_state(self):
        return copy.deepcopy(self.state)

    def _save_state(self, state):
        self.state = copy.deepcopy(state)


class DirectMessagingTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if not Gtk.init_check()[0]:
            raise unittest.SkipTest("GTK display unavailable")
        if not TRANSPORT.is_file():
            raise RuntimeError("Build the native transport before running this test")

    def setUp(self):
        self.first = client.RemusWindow(FakeStore("03" + "00" * 31), str(TRANSPORT))
        self.second = client.RemusWindow(FakeStore("09" + "00" * 31), str(TRANSPORT))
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
    def messages(window):
        buffer = window.messages.get_buffer()
        return buffer.get_text(buffer.get_start_iter(), buffer.get_end_iter(), True)

    def test_direct_chat_and_connection_errors(self):
        first_peer = self.second.identity.get_text()
        second_peer = self.first.identity.get_text()
        self.first.store.save_contact("Alice", first_peer)
        self.second.store.save_contact("Bob", second_peer)
        self.first.refresh_contacts(first_peer)
        self.second.refresh_contacts(second_peer)
        self.first.peer.set_text(first_peer)
        self.second.peer.set_text(second_peer)
        self.first.address.set_text("127.0.0.1:0")
        self.first.listen_button.clicked()
        self.wait_for(lambda: self.first.listening_address is not None)
        self.second.address.set_text(self.first.listening_address)
        self.second.connect_button.clicked()
        self.wait_for(lambda: self.first.connected and self.second.connected)
        self.first.message.set_text("Hello")
        self.first.send_button.clicked()
        self.wait_for(lambda: "Contact: Hello" in self.messages(self.second))
        self.second.message.set_text("Hi")
        self.second.send_button.clicked()
        self.wait_for(lambda: "Contact: Hi" in self.messages(self.first))
        peer = self.second.identity.get_text()
        self.assertEqual([item["text"] for item in self.first.store.history(peer)], ["Hello", "Hi"])
        self.assertEqual([item["sent"] for item in self.first.store.history(peer)], [True, False])
        self.first.messages.get_buffer().set_text("")
        for item in self.first.store.history(peer):
            self.first.append_message("You" if item["sent"] else "Contact", item["text"])
        self.assertEqual(self.messages(self.first), "You: Hello\nContact: Hi\n")
        self.first.feed_button.clicked()
        self.first.post_entry.set_text("Hello, contacts")
        self.first.post_button.clicked()
        self.wait_for(lambda: any(
            post["text"] == "Hello, contacts" for post in self.second.store.social_feed()))
        self.assertIn("You ·", self.first.feed_text.get_buffer().get_text(
            self.first.feed_text.get_buffer().get_start_iter(),
            self.first.feed_text.get_buffer().get_end_iter(), True))
        self.assertIn("Bob ·", self.second.feed_text.get_buffer().get_text(
            self.second.feed_text.get_buffer().get_start_iter(),
            self.second.feed_text.get_buffer().get_end_iter(), True))
        self.first.disconnect_button.clicked()
        self.wait_for(lambda: self.first.process is None and self.second.process is None)

        self.first.peer.set_text("invalid")
        self.first.connect_button.clicked()
        self.assertIn("verified", self.first.status.get_text())
        self.assertIsNone(self.first.process)

        self.first.peer.set_text(first_peer)
        self.first.address.set_text("invalid")
        self.first.connect_button.clicked()
        self.wait_for(lambda: self.first.process is None)
        self.assertIn("invalid", self.first.status.get_text().lower())
        self.assertEqual(self.messages(self.first), "You: Hello\nContact: Hi\n")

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
        store = FakeStore("03" + "00" * 31)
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
        third = client.RemusWindow(FakeStore("11" + "00" * 31), str(TRANSPORT))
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
            self.assertEqual(len(self.first.store.outbox), 2)

            for other in (self.second, third):
                self.first.peer.set_text(other.identity.get_text())
                other.peer.set_text(author)
                self.first.address.set_text("127.0.0.1:0")
                self.first.listen_button.clicked()
                self.wait_for(lambda: self.first.listening_address is not None)
                other.address.set_text(self.first.listening_address)
                other.connect_button.clicked()
                self.wait_for(lambda: any(
                    post["text"] == "Queued while offline" for post in other.store.posts))
                self.wait_for(lambda: not self.first.store.pending_social(other.identity.get_text()))
                self.first.disconnect_button.clicked()
                self.wait_for(lambda: self.first.process is None and other.process is None)
            self.assertEqual(self.first.store.outbox, [])
        finally:
            third.destroy()
            self.pump()

    def test_unacknowledged_delivery_retries_and_reports_errors(self):
        peer = self.second.identity.get_text()
        self.first.contact_names[peer] = "Second"
        self.first.active_peer = peer
        self.first.connected = True
        self.first.delivery_ready = True
        process = object()
        self.first.process = process
        self.first.store.outbox.append(
            {"id": "ab" * 16, "recipient": peer, "ciphertext": "test"})
        try:
            with patch.object(self.first, "write_command") as send:
                self.first.send_pending_social()
                self.first.send_pending_social()
                self.assertEqual(send.call_count, 1)
                self.assertTrue(self.first.retry_pending_social(process))
                self.assertEqual(send.call_count, 2)
            with patch.object(self.first.store, "pending_social", side_effect=OSError("keyring unavailable")):
                self.first.send_pending_social()
                self.assertIn("keyring unavailable", self.first.status.get_text())
        finally:
            self.first.process = None
            self.first.connected = False

    def test_queued_message_delivers_after_connect_and_gets_receipt(self):
        self.first.store = MemoryStore(self.first.store.value)
        self.second.store = MemoryStore(self.second.store.value)
        first_key = self.first.identity.get_text()
        second_key = self.second.identity.get_text()
        self.first.store.save_contact("Second", second_key)
        self.second.store.save_contact("First", first_key)
        self.first.refresh_contacts(second_key)
        self.second.refresh_contacts(first_key)
        self.assertTrue(self.first.queue_button.get_sensitive())
        self.first.message.set_text("queued while disconnected")
        self.first.message.emit("activate")
        self.assertEqual(len(self.first.store.pending_messages(second_key)[0]), 1)
        self.assertIn("You (queued): queued while disconnected", self.messages(self.first))
        self.first.address.set_text("127.0.0.1:0")
        self.first.listen_button.clicked()
        self.wait_for(lambda: self.first.listening_address is not None)
        self.second.address.set_text(self.first.listening_address)
        self.second.connect_button.clicked()
        self.wait_for(lambda: "Contact: queued while disconnected" in self.messages(self.second))
        self.wait_for(lambda: not self.first.store.pending_messages(second_key)[0])
        self.wait_for(lambda: not self.second.store.pending_messages(first_key)[0])
        self.wait_for(lambda: "You (delivered): queued while disconnected" in self.messages(self.first))
        self.assertEqual([item["text"] for item in self.second.store.history(first_key)],
                         ["queued while disconnected"])

    def test_invalid_relay_address_is_reported(self):
        self.first.peer.set_text(self.second.identity.get_text())
        self.first.relay_address.set_text("localhost:0")
        self.first.relay_button.clicked()
        self.assertIsNone(self.first.process)
        self.assertIn("valid relay", self.first.status.get_text())

    def test_call_signaling_and_controls(self):
        class FakeVoiceCall:
            def __init__(self, local, remote, turn, on_description, on_connected,
                         on_failure, test_audio):
                self.description = on_description
                self.connected = on_connected
                self.failure = on_failure
                self.closed = False
                self.muted = False

            def offer(self):
                self.description("offer", "offer-sdp")

            def answer(self, _sdp):
                self.description("answer", "answer-sdp")

            def receive_answer(self, sdp):
                self.received = sdp
                self.connected()

            def set_muted(self, muted):
                self.muted = muted

            def close(self):
                self.closed = True

        self.first.connected = True
        self.first.connection_info = {
            "mode": "direct", "local_address": "127.0.0.1:1000",
            "remote_address": "127.0.0.1:2000",
        }
        self.first.active_peer = self.second.identity.get_text()
        self.first.process = object()
        with patch.object(client, "VoiceCall", FakeVoiceCall), \
                patch.object(self.first, "write_command") as send:
            self.first.start_call(None)
            call = self.first.voice_call
            self.assertTrue(self.first.hangup_button.get_sensitive())
            self.assertEqual(send.call_args.args[0]["kind"], "offer")
            self.first.handle_call_signal({
                "id": self.first.active_call_id, "kind": "answer", "payload": "answer-sdp"})
            self.assertEqual(call.received, "answer-sdp")
            self.first.mute_button.set_active(True)
            self.assertTrue(call.muted)
            self.first.hangup(None)
            self.assertTrue(call.closed)
            self.assertIsNone(self.first.voice_call)
            self.assertEqual(send.call_args.args[0]["kind"], "hangup")

        self.first.connected = True
        with patch.object(client, "VoiceCall", FakeVoiceCall), \
                patch.object(self.first, "write_command") as send:
            def accept_dialog():
                for window in Gtk.Window.list_toplevels():
                    if isinstance(window, Gtk.MessageDialog):
                        window.response(Gtk.ResponseType.YES)
                        return False
                return True
            GLib.idle_add(accept_dialog)
            self.first.handle_call_signal({"id": "ab" * 16, "kind": "offer", "payload": "offer-sdp"})
            self.assertTrue(self.first.voice_call is not None)
            self.assertEqual(send.call_args.args[0]["kind"], "answer")
            self.first.handle_call_signal({"id": "ab" * 16, "kind": "hangup", "payload": ""})
            self.assertIsNone(self.first.voice_call)
        self.first.process = None

    def test_native_to_native_webrtc_audio(self):
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as probe:
            probe.connect(("192.0.2.1", 9))
            address = probe.getsockname()[0]
        first_peer = self.second.identity.get_text()
        second_peer = self.first.identity.get_text()
        self.first.store.save_contact("Alice", first_peer)
        self.second.store.save_contact("Bob", second_peer)
        self.first.refresh_contacts(first_peer)
        self.second.refresh_contacts(second_peer)
        self.first.address.set_text("0.0.0.0:0")
        self.first.listen_button.clicked()
        self.wait_for(lambda: self.first.listening_address is not None)
        port = self.first.listening_address.rsplit(":", 1)[1]
        self.second.address.set_text(f"{address}:{port}")
        self.second.connect_button.clicked()
        self.wait_for(lambda: self.first.connected and self.second.connected)

        def accept_dialog():
            for window in Gtk.Window.list_toplevels():
                if isinstance(window, Gtk.MessageDialog):
                    if "Incoming voice call" in window.props.text:
                        window.response(Gtk.ResponseType.YES)
                        return False
            return True

        with patch.dict(os.environ, {"REMUS_TEST_AUDIO": "1"}):
            GLib.idle_add(accept_dialog)
            self.first.call_button.clicked()
            self.wait_for(lambda: self.first.voice_call is not None
                          and self.second.voice_call is not None)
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
        self.first.store = MemoryStore(self.first.store.value)
        self.second.store = MemoryStore(self.second.store.value)
        first_key = self.first.identity.get_text()
        second_key = self.second.identity.get_text()
        self.first.store.save_contact("Second", second_key)
        self.second.store.save_contact("First", first_key)
        self.first.refresh_contacts(second_key)
        self.second.refresh_contacts(first_key)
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
                    window.store = MemoryStore(window.store.value)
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
                    self.assertIn("Contact: Queued from Android", self.messages(window))
                    self.assertEqual(window.store.pending_messages(peer)[0], [])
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
        self.first.store = MemoryStore(self.first.store.value)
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
            self.assertIn("Contact: Queued from Android", self.messages(self.first))
            self.assertEqual(self.first.store.pending_messages(peer)[0], [])
        finally:
            if instrumentation is not None and instrumentation.poll() is None:
                instrumentation.terminate()
                instrumentation.wait(timeout=10)
            subprocess.run(adb + ["reverse", "--remove", f"tcp:{port}"], check=True, timeout=10)

    def test_history_storage_failure_is_reported(self):
        def fail_save(*_args):
            raise OSError("keyring unavailable")

        self.first.store.add_message = fail_save
        self.first.active_peer = self.second.identity.get_text()
        self.first.append_message("You", "Visible in this session", persist=True)
        self.assertIn("history could not be saved: keyring unavailable",
                      self.first.status.get_text())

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
