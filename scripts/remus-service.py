#!/usr/bin/python3
"""Remus for the shell: messages, feed posts and calls with saved contacts.

Experimental. It keeps the identity, the contacts and everything that was written in the system's keyring, and
talks to a contact through `tabula-remus-transport` from `crates/remus-native`, which does the cryptography.
Requests and events are one JSON object per line; `src/remus/` is the other side. Nothing of what is written or
of who it is for is logged.
"""

import asyncio
import base64
from collections import Counter, deque
import fcntl
import hmac
import ipaddress
import json
import os
from contextlib import contextmanager
from datetime import datetime
from pathlib import Path
import queue
import random
import re
import secrets
import socket
import ssl
import stat
import struct
import subprocess
import sys
import tempfile
import threading
import time
import zlib

import gi
gi.require_version("Secret", "1")
from gi.repository import Gio, GLib, Secret
if str(Path(__file__).resolve().parent) not in sys.path:
    sys.path.insert(0, str(Path(__file__).resolve().parent))
from remus_call import CallFailure, VoiceCall

MAX_STATE_BYTES = 512 * 1024
# For the message history, the feed and both outboxes.
MAX_HISTORY_BYTES = 256 * 1024
MAX_HISTORY_MESSAGES = 500
MAX_CONTACTS = 500
MAX_MESSAGE_BYTES = 4096
# For our own posts; earlier Linux versions accept no more.
MAX_SOCIAL_TEXT_BYTES = 4000
SOCIAL_RETENTION_MS = 7 * 24 * 60 * 60 * 1000
SOCIAL_CLOCK_SKEW_MS = 30_000
MESSAGE_RETENTION_MS = 24 * 60 * 60 * 1000
RECEIPT_RETENTION_MS = 30 * MESSAGE_RETENTION_MS
RETRY_SECONDS = 15
MAX_ITEMS_UNDER_WAY = 8
CALL_SETUP_SECONDS = 45
# How long a contact is waited for who is called without a connection. It takes a minute until the mailbox is looked into.
CALL_REACH_SECONDS = 90
# When both call each other, one of them waits so long for the call of the other.
CALL_YIELD_MS = 1500
OFFER_INTERVAL_SECONDS = 3
# The relay's mailbox keeps what is left there for a day, as long as we do. Meanwhile an item
# that was never confirmed is left there again, as Android does.
MAILBOX_RETRY_MS = 30 * 60 * 1000
MAILBOX_BATCHES = 16
MAILBOX_CONTACTS = 256
# How often the mailbox is looked into: while there is a conversation, and otherwise.
LIVELY_SECONDS, QUIET_SECONDS = 15, 60
LIVELY_FOR_SECONDS = 5 * 60
UNLOCK_SECONDS = 15
MAX_PAUSE_SECONDS = 15 * 60
# A relay without a mailbox may get one.
NO_MAILBOX_SECONDS, MAX_NO_MAILBOX_SECONDS = 10 * 60, 6 * 60 * 60
# Between attempts to reach a contact through the relay, for a day at most.
MEET_SECONDS, MAX_MEET_SECONDS = 5, 5 * 60
MEET_FOR_MS = MESSAGE_RETENTION_MS
OFFLINE_PAYLOAD_MAGIC = 0x524D5131
OFFLINE_SOCIAL_TYPE = 6
OFFLINE_MESSAGE_TYPE = 1
OFFLINE_CALL_TYPE = 2
OFFLINE_CALL_CANCEL_TYPE = 4
OFFLINE_RECEIPT_TYPE = 3
OFFLINE_READ_TYPE = 5
KEY_V1_PREFIX = "tabula-remus:key:v1:"
KEY_V2_PREFIX = "tabula-remus:key:v2:"
CONTACT_V1_PREFIX = "tabula-remus:contact:v1:"
INVITE_V1_PREFIX = "tabula-remus:invite:v1:"
RING_SOUND = "/usr/share/sounds/freedesktop/stereo/phone-incoming-call.oga"


def parse_shared_key(payload):
    if not isinstance(payload, str):
        raise ValueError("Enter a verified Remus identity code or shared-key payload.")
    value = payload.strip()
    if value.startswith(CONTACT_V1_PREFIX):
        value = value[len(CONTACT_V1_PREFIX):]
    elif value.startswith(KEY_V2_PREFIX):
        value = value[len(KEY_V2_PREFIX):].partition(":")[0]
    elif value.startswith(KEY_V1_PREFIX):
        value = value[len(KEY_V1_PREFIX):]
    elif value.startswith(INVITE_V1_PREFIX):
        value = value[len(INVITE_V1_PREFIX):].partition(":")[0]
    value = value.lower()
    if not re.fullmatch(r"[0-9a-f]{64}", value):
        raise ValueError("Enter a verified Remus identity code or shared-key payload.")
    return value


def shared_key_payload(key):
    key = parse_shared_key(key)
    return KEY_V1_PREFIX + key


def qr_png(payload, scale=8):
    """A picture of the code, in black and white with the quiet edge that readers need."""
    import qrcode
    qr = qrcode.QRCode(border=4, box_size=1)
    qr.add_data(payload)
    qr.make(fit=True)
    matrix = qr.get_matrix()
    width = len(matrix) * scale
    lines = b"".join((b"\0" + bytes(0 if dark else 255 for dark in row for _ in range(scale))) * scale for row in matrix)

    def chunk(name, data):
        return struct.pack(">I", len(data)) + name + data + struct.pack(">I", zlib.crc32(name + data))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, width, 8, 0, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(lines)) + chunk(b"IEND", b""))


def parse_relay(address):
    """The host and the port of a relay."""
    match = re.fullmatch(r"([A-Za-z0-9][A-Za-z0-9.-]{0,252}):([0-9]{1,5})", address.strip())
    if match is None or not 1 <= int(match.group(2)) <= 65535:
        raise ValueError("Enter a valid relay host:port.")
    return match.group(1), int(match.group(2))


class RelayBridge:
    def __init__(self, host, port, on_error):
        runtime = os.environ.get("XDG_RUNTIME_DIR")
        if not runtime:
            raise OSError("XDG_RUNTIME_DIR is required for a private relay connection.")
        self.directory = tempfile.TemporaryDirectory(prefix="remus-relay-", dir=runtime)
        self.path = str(Path(self.directory.name) / "bridge")
        try:
            self.listener = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        except OSError:
            self.directory.cleanup()
            raise
        try:
            self.listener.bind(self.path)
            self.listener.listen(1)
            self.listener.setblocking(False)
        except OSError:
            self.listener.close()
            self.directory.cleanup()
            raise
        self.host = host
        self.port = port
        self.on_error = on_error
        self.stopped = threading.Event()
        self.error = None
        self.reached = False  # the relay, over a connection that is verified
        self.loop = None
        self.task = None
        self.thread = None

    def start(self):
        self.thread = threading.Thread(target=self._run, daemon=True)
        try:
            self.thread.start()
        except RuntimeError:
            self.listener.close()
            self.directory.cleanup()
            raise

    def stop(self, wait=False):
        self.stopped.set()
        if self.loop is not None and self.task is not None:
            try:
                self.loop.call_soon_threadsafe(self.task.cancel)
            except RuntimeError:
                if not self.loop.is_closed():
                    raise
        if wait and self.thread is not None and self.thread.is_alive():
            self.thread.join(timeout=3)
            if self.thread.is_alive():
                print("Relay cleanup did not finish before shutdown.", file=sys.stderr)

    def _run(self):
        try:
            asyncio.run(self._forward())
        except asyncio.CancelledError:
            pass
        except (OSError, ValueError, asyncio.TimeoutError) as error:
            if not self.stopped.is_set():
                self.error = self.error or str(error)
                GLib.idle_add(self.on_error, self.error)
        finally:
            self.listener.close()
            self.directory.cleanup()

    async def _forward(self):
        self.loop = asyncio.get_running_loop()
        self.task = asyncio.current_task()
        if self.stopped.is_set():
            return
        local_socket, _ = await self.loop.sock_accept(self.listener)
        try:
            local_reader, local_writer = await asyncio.open_unix_connection(sock=local_socket)
        except (OSError, ValueError, asyncio.CancelledError):
            local_socket.close()
            raise
        remote_writer = None
        try:
            context = ssl.create_default_context()
            remote_reader, remote_writer = await asyncio.wait_for(
                asyncio.open_connection(self.host, self.port, ssl=context,
                                        server_hostname=self.host, ssl_handshake_timeout=10),
                timeout=15)
            self.reached = True

            async def copy(reader, writer):
                while True:
                    data = await reader.read(65536)
                    if not data:
                        return
                    writer.write(data)
                    await writer.drain()

            tasks = [asyncio.create_task(copy(local_reader, remote_writer)),
                     asyncio.create_task(copy(remote_reader, local_writer))]
            try:
                done, _ = await asyncio.wait(tasks, return_when=asyncio.FIRST_COMPLETED)
                for task in done:
                    task.result()
            finally:
                for task in tasks:
                    task.cancel()
                await asyncio.gather(*tasks, return_exceptions=True)
        except (OSError, ValueError, asyncio.TimeoutError) as error:
            self.error = str(error) or "The relay does not answer."
            raise
        finally:
            local_writer.close()
            if remote_writer is not None:
                remote_writer.close()
                # Waiting for the relay's answer could be interrupted, which would leave the socket open.
                remote_writer.transport.abort()


def printable(text):
    """The text with a space for every control character except tabs and line breaks."""
    return re.sub(r"[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]", " ", text)


def check_text(text, limit=MAX_MESSAGE_BYTES):
    if not text.strip() or len(text.encode("utf-8")) > limit:
        raise ValueError(f"Enter a text of at most {limit} bytes.")


def encode_payload(kind, item_id, timestamp, content):
    """The content is the text of a message or post, or the ID of what a receipt confirms or a call that is given up."""
    if kind in (OFFLINE_RECEIPT_TYPE, OFFLINE_CALL_CANCEL_TYPE):
        data = bytes.fromhex(content)
    elif kind == OFFLINE_CALL_TYPE:
        data = b""
    else:
        check_text(content, MAX_SOCIAL_TEXT_BYTES if kind == OFFLINE_SOCIAL_TYPE else MAX_MESSAGE_BYTES)
        data = content.encode("utf-8")
    return struct.pack(">IB16sQH", OFFLINE_PAYLOAD_MAGIC, kind, bytes.fromhex(item_id),
                       timestamp, len(data)) + data


def decode_payload(plaintext, expected_id):
    """Return the kind, the timestamp and the content as for encode_payload()."""
    try:
        magic, kind, item_id, timestamp, length = struct.unpack(">IB16sQH", plaintext[:31])
        data = plaintext[31:]
        if (magic != OFFLINE_PAYLOAD_MAGIC or item_id.hex() != expected_id or not 0 < timestamp < 2**63
                or length != len(data) or length > MAX_MESSAGE_BYTES or (length == 0) != (kind == OFFLINE_CALL_TYPE)):
            raise ValueError
        if kind == OFFLINE_CALL_TYPE:
            return kind, timestamp, ""
        if kind in (OFFLINE_MESSAGE_TYPE, OFFLINE_SOCIAL_TYPE):
            return kind, timestamp, data.decode("utf-8")
        if kind in (OFFLINE_RECEIPT_TYPE, OFFLINE_READ_TYPE, OFFLINE_CALL_CANCEL_TYPE) and length == 16:
            return kind, timestamp, data.hex()
        raise ValueError
    except (struct.error, ValueError) as error:
        raise ValueError("The contact sent an invalid delivery.") from error


class IdentityStore:
    def __init__(self):
        self.schema = Secret.Schema.new(
            "org.tabula.Remus.Identity", Secret.SchemaFlags.NONE,
            {"identity": Secret.SchemaAttributeType.STRING})
        self.attributes = {"identity": "default"}

    def locked(self):
        """Whether reading anything would ask for the password. This itself never asks."""
        service = Secret.Service.get_sync(Secret.ServiceFlags.NONE, None)
        collection = Secret.Collection.for_alias_sync(
            service, Secret.COLLECTION_DEFAULT, Secret.CollectionFlags.NONE, None)
        return collection is not None and collection.get_locked()

    def notes(self):
        """What is known of the way of the messages. Nothing is lost without it, so it has an
        item of its own, which earlier versions leave alone."""
        value = Secret.password_lookup_sync(self.schema, {"identity": "delivery"}, None)
        try:
            notes = json.loads(value) if value else {}
        except ValueError:
            notes = {}
        return notes if isinstance(notes, dict) else {}

    def keep_notes(self, notes):
        if not Secret.password_store_sync(
                self.schema, {"identity": "delivery"}, Secret.COLLECTION_DEFAULT,
                "Tabula Remus delivery", json.dumps(notes), None):
            raise OSError("The secret service did not save how far the messages are.")

    def load(self):
        state = self._load_state()
        return None if state is None else state["private_key"]

    def contacts(self):
        state = self._load_state()
        if state is None:
            raise ValueError("The identity is unavailable; contacts were not changed.")
        return [contact.copy() for contact in state["contacts"]]

    def _load_state(self):
        value = Secret.password_lookup_sync(self.schema, self.attributes, None)
        if value is None:
            # A locked GNOME collection can hide even the existence of its items.
            service = Secret.Service.get_sync(Secret.ServiceFlags.NONE, None)
            collection = Secret.Collection.for_alias_sync(
                service, Secret.COLLECTION_DEFAULT, Secret.CollectionFlags.NONE, None)
            if collection is not None and collection.get_locked():
                count, _ = service.unlock_sync([collection], None)
                if not count:
                    raise OSError("Keyring locked. Unlock it to access your identity.")
                value = Secret.password_lookup_sync(self.schema, self.attributes, None)
        if value is None:
            return None
        if len(value.encode("utf-8")) > MAX_STATE_BYTES:
            raise ValueError("The stored identity data is too large; it was not replaced.")
        if re.fullmatch(r"[0-9a-f]{64}", value):
            return {"version": 5, "private_key": value, "contacts": [],
                    "history": [], "social_posts": [], "outbox": [],
                    "message_outbox": [], "received_messages": []}
        try:
            state = json.loads(value)
        except json.JSONDecodeError as error:
            raise ValueError("The stored identity and contacts are invalid; they were not replaced.") from error
        version = state.get("version") if isinstance(state, dict) else None
        fields = {
            1: {"version", "private_key", "contacts"},
            2: {"version", "private_key", "contacts", "history"},
            3: {"version", "private_key", "contacts", "history", "social_posts"},
            4: {"version", "private_key", "contacts", "history", "social_posts", "outbox"},
            5: {"version", "private_key", "contacts", "history", "social_posts", "outbox",
                "message_outbox", "received_messages"},
        }
        if (type(version) is not int or version not in fields
                or set(state) != fields[version]
                or not isinstance(state["private_key"], str)
                or not re.fullmatch(r"[0-9a-f]{64}", state["private_key"])
                or not isinstance(state["contacts"], list)):
            raise ValueError("The stored identity and contacts are invalid; they were not replaced.")
        if version == 1:
            state = {**state, "version": 2, "history": []}
            version = 2
        if version == 2:
            state = {**state, "version": 3, "social_posts": []}
            version = 3
        if version == 3:
            state = {**state, "version": 4, "outbox": []}
            version = 4
        if version == 4:
            state = {**state, "version": 5, "message_outbox": [], "received_messages": []}
        seen = set()
        for contact in state["contacts"]:
            if not isinstance(contact, dict) or set(contact) != {"name", "key"}:
                raise ValueError("The stored contacts are invalid; they were not replaced.")
            self._validate_contact(contact["name"], contact["key"])
            if contact["key"] in seen:
                raise ValueError("The stored contacts contain duplicate identities.")
            seen.add(contact["key"])
        if not isinstance(state["history"], list) or len(state["history"]) > MAX_HISTORY_MESSAGES:
            raise ValueError("The stored message history is invalid; it was not replaced.")
        for item in state["history"]:
            if (not isinstance(item, dict)
                    or set(item) not in ({"peer", "sent", "text", "timestamp"},
                                         {"peer", "sent", "text", "timestamp", "delivery_id", "delivery"})
                    or not isinstance(item["peer"], str)
                    or not re.fullmatch(r"[0-9a-f]{64}", item["peer"])
                    or type(item["sent"]) is not bool
                    or not isinstance(item["text"], str)
                    or not item["text"]
                    or len(item["text"].encode("utf-8")) > MAX_MESSAGE_BYTES
                    or type(item["timestamp"]) is not int
                    or item["timestamp"] <= 0
                    or ("delivery_id" in item and (
                        not item["sent"] or not isinstance(item["delivery_id"], str)
                        or not re.fullmatch(r"[0-9a-f]{32}", item["delivery_id"])
                        or item["delivery"] not in ("queued", "delivered", "read", "expired")))):
                raise ValueError("The stored message history is invalid; it was not replaced.")
        if len(json.dumps(state["history"], ensure_ascii=True).encode("utf-8")) > MAX_HISTORY_BYTES:
            raise ValueError("The stored message history exceeds its size limit; it was not replaced.")
        if not isinstance(state["social_posts"], list) or len(state["social_posts"]) > MAX_HISTORY_MESSAGES:
            raise ValueError("The stored social feed is invalid; it was not replaced.")
        for post in state["social_posts"]:
            if (not isinstance(post, dict)
                    or set(post) != {"author", "text", "timestamp"}
                    or not isinstance(post["author"], str)
                    or not re.fullmatch(r"[0-9a-f]{64}", post["author"])
                    or not self._valid_post(post["text"])
                    or type(post["timestamp"]) is not int
                    or post["timestamp"] <= 0):
                raise ValueError("The stored social feed is invalid; it was not replaced.")
        if len(json.dumps(state["social_posts"], ensure_ascii=True).encode("utf-8")) > MAX_HISTORY_BYTES:
            raise ValueError("The stored social feed exceeds its size limit; it was not replaced.")
        self._validate_outbox(state["outbox"], seen)
        self._validate_message_queue(state, seen)
        return state

    @staticmethod
    def _oversized(items):
        return len(items) > MAX_HISTORY_MESSAGES or len(json.dumps(items)) > MAX_HISTORY_BYTES

    @staticmethod
    def _validate_outbox(outbox, contacts, *fields):
        """Every item must be sealed for a saved contact and have its own ID."""
        if not isinstance(outbox, list) or IdentityStore._oversized(outbox):
            raise ValueError("The stored outbox is invalid.")
        seen = set()
        for item in outbox:
            if (not isinstance(item, dict)
                    or set(item) != {"id", "recipient", "created", "ciphertext", *fields}
                    or not isinstance(item["id"], str)
                    or not re.fullmatch(r"[0-9a-f]{32}", item["id"])
                    or not isinstance(item["recipient"], str) or item["recipient"] not in contacts
                    or type(item["created"]) is not int or item["created"] <= 0
                    or not isinstance(item["ciphertext"], str)
                    or (item["recipient"], item["id"]) in seen):
                raise ValueError("The stored outbox is invalid.")
            try:
                ciphertext = base64.b64decode(item["ciphertext"], validate=True)
            except ValueError as error:
                raise ValueError("The stored outbox is invalid.") from error
            if (not 96 <= len(ciphertext) <= MAX_MESSAGE_BYTES + 127
                    or base64.b64encode(ciphertext).decode("ascii") != item["ciphertext"]):
                raise ValueError("The stored outbox is invalid.")
            seen.add((item["recipient"], item["id"]))

    @staticmethod
    def _validate_message_queue(state, contacts):
        IdentityStore._validate_outbox(state["message_outbox"], contacts, "kind", "reference")
        for item in state["message_outbox"]:
            if (item["kind"] not in ("message", "receipt")
                    or not isinstance(item["reference"], str)
                    or (item["reference"] != "" if item["kind"] == "message"
                        else not re.fullmatch(r"[0-9a-f]{32}", item["reference"]))):
                raise ValueError("The stored message outbox is invalid.")
        received = state["received_messages"]
        if not isinstance(received, list) or len(received) > MAX_HISTORY_MESSAGES:
            raise ValueError("The stored received-message records are invalid.")
        seen = set()
        for item in received:
            if (not isinstance(item, dict) or set(item) != {"peer", "id", "created"}
                    or not isinstance(item["peer"], str) or item["peer"] not in contacts
                    or not isinstance(item["id"], str) or not re.fullmatch(r"[0-9a-f]{32}", item["id"])
                    or type(item["created"]) is not int or item["created"] <= 0
                    or (item["peer"], item["id"]) in seen):
                raise ValueError("The stored received-message records are invalid.")
            seen.add((item["peer"], item["id"]))

    @staticmethod
    def _validate_contact(name, key):
        if (not isinstance(name, str) or name != name.strip() or not name
                or len(name) > 80 or not name.isprintable()):
            raise ValueError("Enter a contact name of at most 80 printable characters.")
        if not isinstance(key, str) or not re.fullmatch(r"[0-9a-f]{64}", key):
            raise ValueError("Enter a verified 64-character contact identity code.")

    @staticmethod
    def _valid_post(text):
        return (isinstance(text, str) and bool(text.strip()) and printable(text) == text
                and len(text.encode("utf-8")) <= MAX_MESSAGE_BYTES)

    @contextmanager
    def _locked(self):
        runtime = os.environ.get("XDG_RUNTIME_DIR")
        if not runtime:
            raise OSError("XDG_RUNTIME_DIR is required to update Remus data safely.")
        path = Path(runtime) / "tabula-remus-identity.lock"
        flags = os.O_CREAT | os.O_RDWR | os.O_CLOEXEC | os.O_NOFOLLOW
        descriptor = os.open(path, flags, 0o600)
        try:
            info = os.fstat(descriptor)
            if not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o077:
                raise OSError("The identity lock file is not private.")
            fcntl.flock(descriptor, fcntl.LOCK_EX)
            yield
        finally:
            os.close(descriptor)

    def _save_state(self, state):
        while True:
            encoded = json.dumps(state, sort_keys=True, separators=(",", ":"), ensure_ascii=True)
            if len(encoded) <= MAX_STATE_BYTES:
                break
            # Each list has its own limit, but all of them together can still be too much.
            longest, owner = max((state["history"], "peer"), (state["social_posts"], "author"),
                                 key=lambda choice: len(json.dumps(choice[0])))
            if not longest:
                raise OSError("Remus data exceeds the keyring size limit.")
            for _ in range(len(longest) // 10 + 1):
                self._drop_oldest(longest, owner)
        if not Secret.password_store_sync(
                self.schema, self.attributes, Secret.COLLECTION_DEFAULT,
                "Tabula Remus identity and contacts", encoded, None):
            raise OSError("The secret service did not save Remus data.")
        stored = Secret.password_lookup_sync(self.schema, self.attributes, None)
        if stored is None or not hmac.compare_digest(encoded.encode(), stored.encode()):
            raise OSError("The secret service could not verify the saved Remus data.")

    def create(self):
        with self._locked():
            if self.load() is not None:
                raise ValueError("An identity already exists; it was not replaced.")
            self._save_state(
                {"version": 5, "private_key": secrets.token_hex(32), "contacts": [],
                 "history": [], "social_posts": [], "outbox": [],
                 "message_outbox": [], "received_messages": []})

    def save_contact(self, name, key):
        self._validate_contact(name, key)
        with self._locked():
            state = self._load_state()
            if state is None:
                raise ValueError("The identity is unavailable; contacts were not changed.")
            contacts = state["contacts"]
            for contact in contacts:
                if contact["key"] == key:
                    contact["name"] = name
                    break
            else:
                if len(contacts) >= MAX_CONTACTS:
                    raise ValueError(f"Remus can save {MAX_CONTACTS} contacts at most.")
                contacts.append({"name": name, "key": key})
            self._save_state(state)

    def history(self, peer):
        if not isinstance(peer, str) or not re.fullmatch(r"[0-9a-f]{64}", peer):
            raise ValueError("Select a valid contact to load its conversation.")
        state = self._load_state()
        if state is None:
            raise ValueError("The identity is unavailable; message history cannot be loaded.")
        items = [item.copy() for item in state["history"] if item["peer"] == peer]
        for item in items:
            # Saved as expired only with the next change of the queue.
            if (item.get("delivery") == "queued"
                    and item["timestamp"] <= time.time() - MESSAGE_RETENTION_MS / 1000):
                item["delivery"] = "expired"
        return items

    def latest(self):
        """What was last written with each contact."""
        state = self._load_state()
        if state is None:
            return {}
        return {item["peer"]: {"last": item["text"][:200], "at": item["timestamp"], "sent": item["sent"]} for item in state["history"]}

    def add_message(self, peer, sent, text, timestamp=None):
        if not isinstance(peer, str) or not re.fullmatch(r"[0-9a-f]{64}", peer):
            raise ValueError("Message history requires a valid contact identity.")
        if timestamp is None:
            timestamp = int(time.time())
        if type(timestamp) is not int or timestamp <= 0:
            raise ValueError("Message history received an invalid timestamp.")
        with self._locked():
            state = self._load_state()
            if state is None:
                raise ValueError("The identity is unavailable; message history was not saved.")
            self._append_history(state, peer, sent, text, timestamp)
            self._save_state(state)

    @staticmethod
    def _append_history(state, peer, sent, text, timestamp, delivery_id=None):
        if not text or len(text.encode("utf-8")) > MAX_MESSAGE_BYTES:
            raise ValueError("A saved message must have 1 to 4096 bytes.")
        entry = {"peer": peer, "sent": sent, "text": text, "timestamp": timestamp}
        if delivery_id is not None:
            entry.update({"delivery_id": delivery_id, "delivery": "queued"})
        state["history"].append(entry)
        IdentityStore._trim(state["history"], "peer")

    @staticmethod
    def _drop_oldest(items, owner, among=None):
        """Drop the oldest one of whoever fills the most, so that no contact pushes out the others'."""
        among = items if among is None else among
        sizes = Counter()
        for item in among:
            sizes[item[owner]] += len(json.dumps(item))
        most = max(sizes, key=sizes.get)
        items.remove(next(item for item in among if item[owner] == most))

    @staticmethod
    def _trim(items, owner):
        while IdentityStore._oversized(items):
            IdentityStore._drop_oldest(items, owner)

    @staticmethod
    def _make_room(outbox):
        """Drop receipts if needed. A contact that misses one repeats its message and gets another."""
        while IdentityStore._oversized(outbox):
            receipts = [item for item in outbox if item["kind"] == "receipt"]
            if not receipts:
                raise ValueError("Too many messages are waiting for delivery.")
            IdentityStore._drop_oldest(outbox, "recipient", receipts)

    @staticmethod
    def _prune_message_queue(state, now, prune_messages=False):
        expired = [
            item for item in state["message_outbox"]
            if item["kind"] == "message" and item["created"] <= now - MESSAGE_RETENTION_MS]
        if prune_messages:
            for item in expired:
                IdentityStore._mark_message_status(state, item["recipient"], item["id"], "expired")
        state["message_outbox"] = [
            item for item in state["message_outbox"]
            if (item["kind"] == "message"
                and (not prune_messages or item["created"] > now - MESSAGE_RETENTION_MS))
            or (item["kind"] == "receipt" and item["created"] > now - RECEIPT_RETENTION_MS)]
        state["received_messages"] = [
            item for item in state["received_messages"]
            if item["created"] > now - MESSAGE_RETENTION_MS]
        return len(expired) if prune_messages else 0

    @staticmethod
    def _mark_message_status(state, peer, item_id, status):
        for entry in state["history"]:
            if entry["peer"] == peer and entry.get("delivery_id") == item_id:
                entry["delivery"] = status

    def queue_message(self, peer, text, outgoing):
        now = int(time.time() * 1000)
        if outgoing["recipient"] != peer or outgoing["kind"] != "message" or outgoing["reference"] != "":
            raise ValueError("Invalid queued message.")
        if outgoing["created"] > now + SOCIAL_CLOCK_SKEW_MS or outgoing["created"] <= now - MESSAGE_RETENTION_MS:
            raise ValueError("The queued message timestamp is invalid.")
        with self._locked():
            state = self._load_state()
            if state is None:
                raise ValueError("The identity is unavailable; the message was not queued.")
            contacts = {contact["key"] for contact in state["contacts"]}
            expired = self._prune_message_queue(state, now, prune_messages=True)
            state["message_outbox"].append(dict(outgoing))
            self._make_room(state["message_outbox"])
            self._validate_message_queue(state, contacts)
            self._append_history(state, peer, True, text, max(1, outgoing["created"] // 1000),
                                 outgoing["id"])
            self._save_state(state)
            return expired

    def accept_queued_message(self, peer, item_id, text, timestamp, receipt):
        now = int(time.time() * 1000)
        if timestamp <= now - MESSAGE_RETENTION_MS:
            raise ValueError("The queued message is expired.")
        if (receipt["recipient"] != peer or receipt["kind"] != "receipt"
                or receipt["reference"] != item_id):
            raise ValueError("Invalid message receipt.")
        with self._locked():
            state = self._load_state()
            if state is None:
                raise ValueError("The identity is unavailable; the message was not saved.")
            contacts = {contact["key"] for contact in state["contacts"]}
            if any(item["recipient"] == peer and item["reference"] == item_id
                   for item in state["message_outbox"]):
                return False
            self._prune_message_queue(state, now)
            duplicate = any(item["peer"] == peer and item["id"] == item_id
                            for item in state["received_messages"])
            if not duplicate:
                state["received_messages"].append({"peer": peer, "id": item_id, "created": max(now, timestamp)})
                self._trim(state["received_messages"], "peer")
                # The contact's clock may be ahead of ours. Then the message can come again for longer.
                self._append_history(state, peer, False, text, max(1, min(timestamp, now) // 1000))
            state["message_outbox"].append(dict(receipt))
            self._make_room(state["message_outbox"])
            self._validate_message_queue(state, contacts)
            self._save_state(state)
            return not duplicate

    def pending_messages(self, recipient=None):
        """What waits for this contact, or for all of them, and how much has just expired."""
        if recipient is not None and (
                not isinstance(recipient, str) or not re.fullmatch(r"[0-9a-f]{64}", recipient)):
            raise ValueError("Select a saved contact to deliver messages.")
        with self._locked():
            state = self._load_state()
            if state is None:
                raise ValueError("The identity is unavailable; queued messages cannot be loaded.")
            previous = (len(state["message_outbox"]), len(state["received_messages"]))
            expired = self._prune_message_queue(state, int(time.time() * 1000), prune_messages=True)
            if previous != (len(state["message_outbox"]), len(state["received_messages"])):
                self._save_state(state)
            return ([dict(item) for item in state["message_outbox"] if recipient in (None, item["recipient"])],
                    expired)

    def acknowledge_message(self, recipient, item_id, kind):
        if (not isinstance(recipient, str) or not re.fullmatch(r"[0-9a-f]{64}", recipient)
                or not isinstance(item_id, str) or not re.fullmatch(r"[0-9a-f]{32}", item_id)
                or kind not in ("message", "receipt", "read")):
            raise ValueError("Invalid message acknowledgement.")
        with self._locked():
            state = self._load_state()
            if state is None:
                raise ValueError("The identity is unavailable; queued messages were not changed.")
            outbox_kind = "message" if kind == "read" else kind
            retained = [item for item in state["message_outbox"]
                        if not (item["recipient"] == recipient and item["id"] == item_id
                                and item["kind"] == outbox_kind)]
            matching_history = [
                entry for entry in state["history"] if entry["peer"] == recipient
                and entry.get("delivery_id") == item_id]
            target_status = "read" if kind == "read" else "delivered"
            history_changed = kind in ("message", "read") and any(
                entry["delivery"] != target_status
                and not (kind == "message" and entry["delivery"] == "read")
                for entry in matching_history)
            if len(retained) == len(state["message_outbox"]) and not history_changed:
                return False
            state["message_outbox"] = retained
            if history_changed:
                self._mark_message_status(state, recipient, item_id, target_status)
            self._save_state(state)
            return True

    def social_feed(self, now=None):
        if now is None:
            now = int(time.time() * 1000)
        state = self._load_state()
        if state is None:
            raise ValueError("The identity is unavailable; the social feed cannot be loaded.")
        # If our clock was set back, later posts are only hidden until it is right again.
        return sorted((post.copy() for post in self._current_posts(state, now)
                       if post["timestamp"] <= now + SOCIAL_CLOCK_SKEW_MS),
                      key=lambda post: post["timestamp"])

    @staticmethod
    def _current_posts(state, now):
        return [post for post in state["social_posts"] if post["timestamp"] > now - SOCIAL_RETENTION_MS]

    def _append_post(self, state, author, text, timestamp, now):
        if not isinstance(author, str) or not re.fullmatch(r"[0-9a-f]{64}", author):
            raise ValueError("Social posts require a valid identity.")
        if not self._valid_post(text):
            raise ValueError("The social post is empty, too long or not printable.")
        if not now - SOCIAL_RETENTION_MS < timestamp <= now + SOCIAL_CLOCK_SKEW_MS:
            raise ValueError("The post is not from the last seven days; check the clock of this device.")
        state["social_posts"] = self._current_posts(state, now)
        post = {"author": author, "text": text, "timestamp": timestamp}
        if post not in state["social_posts"]:
            state["social_posts"].append(post)
        self._trim(state["social_posts"], "author")

    def add_social(self, author, text, timestamp, now=None):
        with self._locked():
            state = self._load_state()
            if state is None:
                raise ValueError("The identity is unavailable; the social post was not saved.")
            self._append_post(state, author, text, timestamp, now or int(time.time() * 1000))
            self._save_state(state)

    def publish_social(self, author, text, timestamp, outgoing):
        if not outgoing:
            raise ValueError("Add at least one saved contact before posting.")
        now = int(time.time() * 1000)
        with self._locked():
            state = self._load_state()
            if state is None:
                raise ValueError("The identity is unavailable; the social post was not saved.")
            self._append_post(state, author, text, timestamp, now)
            state["outbox"] = [
                item for item in state["outbox"]
                if item["created"] > now - SOCIAL_RETENTION_MS]
            state["outbox"].extend(dict(item) for item in outgoing)
            if self._oversized(state["outbox"]):
                raise OSError("The social outbox is full; queued posts were not changed.")
            self._validate_outbox(state["outbox"], {contact["key"] for contact in state["contacts"]})
            self._save_state(state)

    def pending_social(self, recipient, now=None):
        if not isinstance(recipient, str) or not re.fullmatch(r"[0-9a-f]{64}", recipient):
            raise ValueError("Select a saved contact to deliver social posts.")
        if now is None:
            now = int(time.time() * 1000)
        if type(now) is not int or now <= 0:
            raise ValueError("The social delivery clock is invalid.")
        with self._locked():
            state = self._load_state()
            if state is None:
                raise ValueError("The identity is unavailable; queued posts cannot be loaded.")
            posts = self._current_posts(state, now)
            retained = [
                item for item in state["outbox"] if item["created"] > now - SOCIAL_RETENTION_MS]
            if len(posts) != len(state["social_posts"]) or len(retained) != len(state["outbox"]):
                state["social_posts"], state["outbox"] = posts, retained
                self._save_state(state)
            return [dict(item) for item in retained if item["recipient"] == recipient]

    def acknowledge_social(self, recipient, item_id):
        if (not isinstance(recipient, str) or not re.fullmatch(r"[0-9a-f]{64}", recipient)
                or not isinstance(item_id, str) or not re.fullmatch(r"[0-9a-f]{32}", item_id)):
            raise ValueError("The social delivery acknowledgement is invalid.")
        with self._locked():
            state = self._load_state()
            if state is None:
                raise ValueError("The identity is unavailable; queued posts were not changed.")
            retained = [
                item for item in state["outbox"]
                if not (item["recipient"] == recipient and item["id"] == item_id)]
            if len(retained) == len(state["outbox"]):
                return False
            state["outbox"] = retained
            self._save_state(state)
            return True

    def remove_contact(self, key):
        if not isinstance(key, str) or not re.fullmatch(r"[0-9a-f]{64}", key):
            raise ValueError("Select a saved contact.")
        with self._locked():
            state = self._load_state()
            if state is None:
                raise ValueError("The identity is unavailable; contacts were not changed.")
            contacts = state["contacts"]
            remaining = [contact for contact in contacts if contact["key"] != key]
            if len(remaining) == len(contacts):
                raise ValueError("The selected contact no longer exists.")
            state["contacts"] = remaining
            state["social_posts"] = [
                post for post in state["social_posts"] if post["author"] != key]
            state["outbox"] = [
                item for item in state["outbox"] if item["recipient"] != key]
            state["message_outbox"] = [
                item for item in state["message_outbox"] if item["recipient"] != key]
            state["received_messages"] = [
                item for item in state["received_messages"] if item["peer"] != key]
            self._save_state(state)


def when(at, exact=False):
    """How long ago something was, as briefly as a list needs it."""
    then, now = datetime.fromtimestamp(at), datetime.now()
    clock = f"{then.hour % 12 or 12}:{then.minute:02} {'AM' if then.hour < 12 else 'PM'}"
    days = (now.date() - then.date()).days
    if days == 0:
        return clock
    if 0 < days < 7:
        day = then.strftime("%a")
    else:
        day = f"{then.strftime('%b')} {then.day}" + (f", {then.year}" if then.year != now.year else "")
    return f"{day} {clock}" if exact else day


def own_address():
    """The address that this phone has in its network. Nothing is sent to find it."""
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as probe:
        probe.connect(("192.0.2.1", 9))
        return probe.getsockname()[0]


class NoMailbox(Exception):
    """This relay only connects those who are there."""


class Postbox:
    """The mailbox of the relay, which keeps messages for those who are away.

    It works on a thread of its own, one thing after the other. What is left there is sealed for the contact
    already, so the relay learns no more than who writes to whom. The contacts are told to it only if it has
    a mailbox, because nobody else may leave anything for us there.
    """

    def __init__(self, remus):
        self.remus = remus
        self.relay = None
        self.waits_for_keyring = False
        self.noted = False  # the notes of the last time have been read
        self.left = {}  # when each message that is not confirmed was left at the relay, by its ID
        self.available = None  # whether the relay has a mailbox, once that is known
        self.look_again = 0
        self.without = 0  # how often it had none
        self.named = None  # the contacts that the relay knows of
        self.refused = set()  # contacts who have not named us to the relay
        self.later = {}  # when to try again with them, and how long to wait after that
        self.ignored = set()  # what cannot be read
        self.calls = deque()  # contacts to tell of a call, or that it was given up
        self.failures = 0
        self.lively_until = 0
        self.signal = threading.Event()
        self.saving = threading.Lock()
        self.thread = None
        self.bridge = None

    def condition(self):
        """For the shell: whether messages can wait at the relay."""
        if self.available is None:
            return "unreachable" if self.failures else ""
        return "ready" if self.available else "none"

    def use(self, address):
        try:
            relay = parse_relay(address)
        except ValueError:
            relay = None
        if relay != self.relay:
            self.relay, self.available, self.named = relay, None, None
            self.look_again = self.without = self.failures = 0
            self.refused, self.later = set(), {}
        if self.thread is None:
            self.thread = threading.Thread(target=self.run, daemon=True)
            self.thread.start()
        self.wake()

    def wake(self):
        self.signal.set()

    def lively(self):
        """Somebody is writing, so an answer may come soon."""
        self.lively_until = time.monotonic() + LIVELY_FOR_SECONDS
        self.wake()

    def tell_of_call(self, *call):
        """Leaves word of a call for somebody who is not connected, or that it was given up."""
        if self.available is not False:
            self.calls.append((time.monotonic() + CALL_REACH_SECONDS, *call))
            self.wake()

    def close(self):
        self.wake()
        bridge = self.bridge
        if bridge is not None:
            bridge.stop()
        if self.thread is not None:
            self.thread.join(timeout=5)

    def run(self):
        while not self.remus.closing:
            before = self.condition(), set(self.refused)
            pause = self.round()
            if before != (self.condition(), self.refused):
                GLib.idle_add(self.remus.changed)
            self.signal.wait(pause)
            self.signal.clear()

    def round(self):
        """Does what there is to do, and returns after how many seconds to look again."""
        try:
            if (self.waits_for_keyring or self.remus.identity) and self.remus.store.locked():
                return UNLOCK_SECONDS
            if self.waits_for_keyring:
                self.waits_for_keyring = False
                GLib.idle_add(self.remus.refresh_identity)
                return None
            if not self.remus.identity:
                return None
            if not self.noted:
                self.read_notes()
            contacts = list(self.remus.contact_names)
            if self.relay is None or not contacts and not self.named:
                return None
            if time.monotonic() < self.look_again:
                return self.look_again - time.monotonic()
            self.exchange(self.relay, contacts)
            self.failures = 0
        except NoMailbox:
            self.available = False
            pause = min(NO_MAILBOX_SECONDS * 2 ** min(self.without, 10), MAX_NO_MAILBOX_SECONDS)
            self.without += 1
            self.look_again = time.monotonic() + pause
            return pause
        except (GLib.Error, OSError, ValueError, KeyError, RuntimeError, subprocess.SubprocessError) as error:
            # Without a network this is nothing to tell of. What it says may name the relay, but no contact.
            if not self.failures and not self.remus.closing:
                print(f"mobile-os-shell: Remus: the relay's mailbox: {error}", file=sys.stderr)
            self.failures += 1
            return min(LIVELY_SECONDS * 2 ** min(self.failures - 1, 10), MAX_PAUSE_SECONDS) * random.uniform(0.8, 1.2)
        pause = LIVELY_SECONDS if time.monotonic() < self.lively_until else QUIET_SECONDS
        return pause * random.uniform(0.8, 1.2)

    def read_notes(self):
        notes = self.remus.store.notes()
        left = notes.get("left")
        if isinstance(left, dict) and notes.get("relay") == self.address():
            self.left = {item: at for item, at in left.items() if type(at) is int}
        self.noted = True
        GLib.idle_add(self.remus.notes_loaded, notes.get("meeting"))
        if self.left:
            GLib.idle_add(self.show_looked_at)

    def address(self):
        return "{}:{}".format(*self.relay) if self.relay else ""

    def keep(self):
        """Saves what would be missed after a restart."""
        if not self.noted:
            return

        def save():
            with self.saving:
                try:
                    if not self.remus.store.locked():
                        self.remus.store.keep_notes(
                            {"version": 1, "relay": self.address(), "left": self.left, "meeting": self.remus.meeting})
                except (GLib.Error, OSError, RuntimeError) as error:
                    print(f"mobile-os-shell: Remus: {error}", file=sys.stderr)
        if threading.current_thread() is self.thread:
            save()
        else:
            threading.Thread(target=save).start()

    def ask(self, relay, operation, **fields):
        bridge = self.bridge = RelayBridge(*relay, lambda _message: False)
        bridge.start()
        try:
            event = self.remus.run_transport_action(
                "mailbox", timeout=45, operation=operation, bridge_path=bridge.path, **fields)
        except (OSError, subprocess.SubprocessError) as error:
            raise OSError(bridge.error or str(error)) from error
        finally:
            bridge.stop()
        if event["answer"] == "none":
            if bridge.reached:
                raise NoMailbox
            raise OSError(bridge.error or "The relay cannot be reached.")
        if event["answer"] == "busy":
            raise OSError("The relay has passed on as much as it may for today.")
        return event

    def exchange(self, relay, contacts):
        while self.calls and not self.remus.closing:
            until, peer, kind, item_id, content = self.calls[0]
            if time.monotonic() < until:
                call = self.remus.seal(peer, kind, content, int(time.time() * 1000), item_id)
                self.ask(relay, "put", recipient=peer, id=item_id, ciphertext=base64.b64decode(call["ciphertext"]).hex())
            self.calls.popleft()
        self.collect(relay, contacts)
        self.available = True
        self.without = 0
        named = contacts
        if len(contacts) > MAILBOX_CONTACTS:
            # Those who were written with last are the ones to wait for.
            latest = self.remus.latest
            named = sorted(contacts, key=lambda key: -latest.get(key, {}).get("at", 0))[:MAILBOX_CONTACTS]
        named = sorted(named)
        if named != self.named and not self.remus.closing:
            if self.ask(relay, "contacts", contacts=named)["answer"] != "done":
                raise OSError("The relay cannot take more people.")
            self.named = named
        self.deliver(relay, contacts)

    def collect(self, relay, contacts):
        after = None
        for _ in range(MAILBOX_BATCHES):
            entries = self.ask(relay, "fetch", after=after)["entries"]
            for entry in entries:
                if self.remus.closing:
                    return
                sender, item_id = entry["sender"], entry["id"]
                after = {"created": entry["created"], "sender": sender, "id": item_id}
                if (sender, item_id) in self.ignored:
                    continue
                if sender in contacts:
                    try:
                        item = self.remus.open_item(sender, item_id, entry["ciphertext"])
                    except (OSError, ValueError):
                        # Perhaps a later version can read it. Until then it stays there, for a day at most.
                        self.ignored.add((sender, item_id))
                        continue
                    if item[0] != OFFLINE_MESSAGE_TYPE or item[1] > time.time() * 1000 - MESSAGE_RETENTION_MS:
                        self.remus.take_item(None, sender, item_id, *item)
                    self.refused.discard(sender)
                    self.later.pop(sender, None)
                    self.lively_until = time.monotonic() + LIVELY_FOR_SECONDS
                # It is saved now, or nobody wants it.
                self.ask(relay, "acknowledge", sender=sender, id=item_id)
            if len(entries) < 32:
                return

    def deliver(self, relay, contacts):
        items, expired = self.remus.store.pending_messages()
        waiting = {item["id"] for item in items if item["kind"] == "message"}
        kept = {item_id: at for item_id, at in self.left.items() if item_id in waiting}
        changed = kept != self.left
        self.left = kept
        if expired:
            GLib.idle_add(self.show_looked_at)
        items.sort(key=lambda item: item["kind"] != "receipt")
        now, done = int(time.time() * 1000), set()
        for item in items:
            peer, item_id = item["recipient"], item["id"]
            connected = self.remus.connected and self.remus.contact_version and peer == self.remus.peer
            if (self.remus.closing or connected or peer not in contacts or peer in done
                    or now - MAILBOX_RETRY_MS < self.left.get(item_id, 0) <= now
                    or time.monotonic() < self.later.get(peer, (0, 0))[0]):
                continue
            answer = self.ask(relay, "put", recipient=peer, id=item_id,
                              ciphertext=base64.b64decode(item["ciphertext"]).hex())["answer"]
            if answer in ("not_allowed", "full"):
                done.add(peer)
                pause = min(self.later.get(peer, (0, LIVELY_SECONDS))[1] * 2, MAILBOX_RETRY_MS // 1000)
                self.later[peer] = time.monotonic() + pause, pause
                if answer == "not_allowed":
                    self.refused.add(peer)
                continue
            self.refused.discard(peer)
            self.later.pop(peer, None)
            if item["kind"] == "receipt":
                # If it is lost, the contact sends the message again and gets another.
                self.remus.store.acknowledge_message(peer, item_id, "receipt")
            else:
                self.left = {**self.left, item_id: now}
                changed = True
                GLib.idle_add(self.show_looked_at)
        if changed:
            self.keep()

    def show_looked_at(self):
        """What became of the messages on screen."""
        if not self.remus.closing and self.remus.looks_at is not None:
            self.remus.show_history(self.remus.looks_at)


class Remus:
    """What the client knows and does. Everything that the shell shows is in `state()`.

    It all runs on the main thread, except for what a session's worker does: that one saves what arrives and
    sends what waits, and reports back through the main loop.
    """

    def __init__(self, store=None, transport="tabula-remus-transport", tell=lambda _event: None, notify=lambda _title, _text: None):
        self.store = store if store is not None else IdentityStore()
        self.transport = transport
        self.tell = tell
        self.notify = notify
        self.identity = ""
        self.can_create = False
        self.ready = False  # the identity has been looked for, with or without success
        self.locked = False  # it may be there, but could not be read
        self.status = ""
        self.contact_names = {}
        self.latest = {}  # what was last written with each contact
        self.unread = Counter()
        self.looks_at = None  # the contact whose conversation is on screen
        self.looks_at_feed = False
        self.new_posts = 0
        self.process = None
        self.peer = None  # the contact of the session
        self.relay_bridge = None
        self.connected = False
        self.contact_version = 0  # 0 until the contact announces queued deliveries
        self.deliveries = None
        self.worker = None
        self.command_lock = threading.Lock()
        self.reported_error = False
        self.listening_address = None
        self.connection_info = None
        self.active_call_id = None  # set while a call rings, connects or runs
        self.voice_call = None
        self.postbox = Postbox(self)
        self.meeting = None  # the contact whom the relay shall connect us with, until that is ended
        self.meetings = 0  # attempts since the last connection
        self.meeting_timer = None
        self.next_session = None  # what to begin when the one of now has ended
        self.ringing = None  # the offer of a call that has not been answered yet
        self.calling = None  # whom we call once there is a connection
        self.expected = None  # who called us while there was none
        self.offering = False  # our call has not been answered yet
        self.servers = "", ""
        self.ring = None
        self.muted = False
        self.call_running = False
        self.call_offer = None
        self.call_deadline = None
        self.closing = False
        self.told = None
        self.telling = False

    def state(self):
        session = None
        if self.process is not None:
            session = {"peer": self.peer, "connected": self.connected, "address": self.listening_address,
                       "relay": self.relay_bridge is not None, "again": self.meeting is not None and self.meetings > 1}
        elif self.meeting is not None:
            session = {"peer": self.meeting["peer"], "connected": False, "address": None, "relay": True, "again": True}
        call = None
        if self.active_call_id is not None:
            phase = "ringing" if self.ringing is not None else "running" if self.call_running else "calling"
            call = {"peer": self.peer, "phase": phase, "muted": self.muted}
        elif self.calling is not None:
            call = {"peer": self.calling["peer"], "phase": "calling", "muted": False}
        contacts = []
        for key, name in self.contact_names.items():
            last = self.latest.get(key)
            about = {"last": last["last"], "sent": last["sent"], "at": last["at"], "when": when(last["at"])} if last else {}
            contacts.append({"key": key, "name": name, "unread": self.unread[key],
                             "unlisted": key in self.postbox.refused, **about})
        return {"event": "state", "ready": self.ready, "locked": self.locked, "can_create": self.can_create, "identity": self.identity,
                "code": shared_key_payload(self.identity) if self.identity else "", "status": self.status,
                "contacts": contacts,
                "new_posts": self.new_posts, "session": session, "call": call, "mailbox": self.postbox.condition()}

    def changed(self):
        """Tells the shell the new state once whatever goes on now is done."""
        if not self.telling:
            self.telling = True
            GLib.idle_add(self.tell_state)

    def tell_state(self):
        self.telling = False
        state = self.state()
        if state != self.told and not self.closing:
            self.told = state
            self.tell(state)
        return False

    def say(self, status):
        self.status = status
        self.changed()

    def refresh_identity(self, create=False, quiet=False):
        """Quietly, a locked keyring is not opened: then it goes on when something else has opened it."""
        self.ready = False
        self.say("Saving identity…" if create else "Loading identity…")
        threading.Thread(target=self.load_identity, args=(create, quiet), daemon=True).start()

    def load_identity(self, create, quiet=False):
        try:
            if quiet and self.store.locked():
                GLib.idle_add(self.identity_waits)
                return
            if create:
                self.store.create()
            private = self.store.load()
            if private is None:
                if create:
                    raise OSError("Could not reload the saved identity.")
                GLib.idle_add(self.identity_loaded, "", [], None)
                return
            result = subprocess.run(
                [self.transport], input=json.dumps({"action": "identity", "private_key": private}) + "\n",
                text=True, capture_output=True, timeout=10, check=False)
            event = json.loads(result.stdout.splitlines()[0]) if result.stdout else {}
            if result.returncode != 0 or event.get("event") != "identity":
                raise ValueError(event.get("message", "The native transport could not load the identity."))
            GLib.idle_add(self.identity_loaded, event["public_key"], self.store.contacts(), None)
        except (GLib.Error, OSError, subprocess.SubprocessError, ValueError, KeyError) as error:
            prefix = "Could not create identity: " if create else "Identity unavailable: "
            GLib.idle_add(self.identity_loaded, "", [], prefix + str(error))

    def identity_waits(self):
        self.ready = self.locked = True
        self.postbox.waits_for_keyring = True
        self.postbox.wake()
        self.say("")

    def identity_loaded(self, public_key, contacts, error):
        if self.closing:
            return
        self.postbox.waits_for_keyring = False
        self.ready = True
        self.identity = public_key
        self.can_create = not error and not public_key
        self.locked = bool(error)
        self.populate_contacts(contacts)
        self.say(error or "")
        if public_key:
            self.postbox.wake()

    def notes_loaded(self, meeting):
        """Goes on with the connection that was wanted when Remus ended."""
        if (not self.closing and isinstance(meeting, dict) and set(meeting) == {"peer", "address", "turn", "since"}
                and type(meeting["since"]) is int and self.meeting is None and self.process is None):
            self.meeting, self.meetings = meeting, 1
            self.meet_again()
        elif self.meeting is not None:
            self.postbox.keep()

    def populate_contacts(self, contacts):
        self.contact_names = {contact["key"]: contact["name"] for contact in contacts}
        try:
            self.latest = self.store.latest() if contacts else {}
        except (GLib.Error, OSError, ValueError) as error:
            self.say("Could not load message history: " + str(error))
        self.changed()

    def refresh_contacts(self):
        self.populate_contacts(self.store.contacts())

    def look_at(self, peer=None, feed=False):
        """The shell shows this conversation now, or the feed, or neither."""
        self.looks_at, self.looks_at_feed = peer, feed
        if peer:
            del self.unread[peer]
            self.postbox.lively()
            self.show_history(peer)
        if feed:
            self.new_posts = 0
            self.show_feed()
        self.changed()

    def show_history(self, peer):
        try:
            items = self.store.history(peer)
        except (GLib.Error, OSError, ValueError) as error:
            self.say("Could not load message history: " + str(error))
            return
        self.tell({"event": "history", "peer": peer, "items": [
            {"sent": item["sent"], "text": item["text"], "when": when(item["timestamp"], True), "delivery": self.delivery(item)}
            for item in items]})

    def delivery(self, item):
        """How far a message is. One that the relay keeps for the contact is sent, but not delivered."""
        status = item.get("delivery", "")
        return "sent" if status == "queued" and item["delivery_id"] in self.postbox.left else status

    def show_feed(self):
        try:
            posts = self.store.social_feed()
        except (GLib.Error, OSError, ValueError) as error:
            self.say("Could not load social feed: " + str(error))
            return
        self.tell({"event": "feed", "posts": [
            {"own": post["author"] == self.identity, "name": self.contact_names.get(post["author"], "Former contact"),
             "text": post["text"], "when": when(post["timestamp"] // 1000, True)} for post in posts]})

    def save_contact(self, name, payload):
        try:
            key = parse_shared_key(payload)
            if key == self.identity:
                raise ValueError("Your own identity cannot be saved as a contact.")
            self.store.save_contact(name.strip(), key)
            self.refresh_contacts()
            self.say("")
            self.postbox.wake()
            self.tell({"event": "saved", "peer": key})
        except (GLib.Error, OSError, ValueError) as error:
            self.say("Could not save contact: " + str(error))

    def remove_contact(self, key):
        if self.process is not None and key == self.peer:
            self.say("End the connection with this contact first.")
            return
        if self.meeting is not None and key == self.meeting["peer"]:
            self.stop_meeting()
        try:
            self.store.remove_contact(key)
            self.unread.pop(key, None)
            self.refresh_contacts()
            self.postbox.wake()
            self.say("Contact removed.")
            self.tell({"event": "removed", "peer": key})
        except (GLib.Error, OSError, ValueError) as error:
            self.say("Could not remove contact: " + str(error))

    def post_social(self, text):
        text = printable(text.strip())
        timestamp = int(time.time() * 1000)
        try:
            check_text(text, MAX_SOCIAL_TEXT_BYTES)
            outgoing = [self.seal(recipient, OFFLINE_SOCIAL_TYPE, text, timestamp) for recipient in self.contact_names]
            self.store.publish_social(self.identity, text, timestamp, outgoing)
            self.tell({"event": "posted"})
            self.show_feed()
            away = [key for key in self.contact_names if not (self.connected and key == self.peer)]
            self.say("Every other contact gets your post with the next connection." if len(away) < len(self.contact_names) and away
                     else "Your contacts get your post with the next connection." if away else "")
            self.wake_worker()
        except (GLib.Error, OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
            self.say("Could not share social post: " + str(error))

    def seal(self, recipient, kind, content, created, item_id=None):
        """An item for the outbox that only the recipient can read."""
        item_id = item_id or secrets.token_hex(16)
        payload = encode_payload(kind, item_id, created, content)
        sealed = self.run_transport_action("seal_offline", recipient_key=recipient, plaintext=payload.hex())
        return {"id": item_id, "recipient": recipient, "created": created,
                "ciphertext": base64.b64encode(bytes.fromhex(sealed["ciphertext"])).decode("ascii")}

    def run_transport_action(self, action, timeout=10, **fields):
        private = self.store.load()
        if private is None:
            raise ValueError("The identity is unavailable.")
        request = {"action": action, "private_key": private, **fields}
        result = subprocess.run(
            [self.transport], input=json.dumps(request) + "\n", text=True, capture_output=True,
            timeout=timeout, check=False)
        try:
            events = [json.loads(line) for line in result.stdout.splitlines()]
            event = next((item for item in reversed(events)
                          if item.get("event") != "identity"), {})
        except json.JSONDecodeError as error:
            raise OSError("The native transport returned an invalid response.") from error
        if result.returncode != 0 or event.get("event") not in ("offline_sealed", "offline_opened", "mailbox"):
            raise OSError(event.get("message", "The native transport could not process the item."))
        return event

    def handle_deliveries(self, process, peer, deliveries):
        """Save what arrives and send what waits, in order and without holding up the rest."""
        version = 0
        sent = {}
        while True:
            try:
                event = deliveries.get(timeout=RETRY_SECONDS)
            except queue.Empty:
                event = {}
            if event is None:
                return
            kind = event.get("event")
            if self.closing and kind not in ("sent", "message"):
                continue  # The contact keeps it and sends it again.
            try:
                if kind == "delivery_ready":
                    version = event["version"]
                elif kind in ("sent", "message"):
                    text = printable(event["text"])
                    try:
                        self.store.add_message(peer, kind == "sent", text)
                    finally:
                        GLib.idle_add(self.show_message, process, peer, kind == "sent", text)
                elif kind == "delivery_frame":
                    self.receive_delivery(process, peer, event["frame"], sent)
                elif kind == "social":
                    self.receive_post(process, peer, event["text"], event["timestamp"])
                if version and not self.closing:
                    self.send_pending(process, peer, version, sent)
            except (GLib.Error, OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
                GLib.idle_add(self.report, process, "Could not save or deliver an item: " + str(error))

    def wake_worker(self):
        try:
            if self.deliveries is not None:
                self.deliveries.put_nowait({})
        except queue.Full:
            pass  # It also looks for waiting items after each of those.

    def send_pending(self, process, peer, version, sent):
        """Send receipts, messages and posts, never more than a few without an answer."""
        items, expired = self.store.pending_messages(peer)
        if expired:
            GLib.idle_add(self.history_changed, process, peer,
                          f"{expired} queued message(s) expired before delivery.")
        items.sort(key=lambda item: item["kind"] != "receipt")
        if version >= 8:
            items += self.store.pending_social(peer)
        now = time.monotonic()
        under_way = {item_id for item_id, when in sent.items() if now - when < RETRY_SECONDS}
        # What was never answered comes last, so that it cannot hold up the rest.
        for item in sorted(items, key=lambda item: sent.get(item["id"], 0)):
            if len(under_way) >= MAX_ITEMS_UNDER_WAY:
                break
            if item["id"] not in under_way:
                self.write_command_to(process, {
                    "action": "delivery_item", "id": item["id"], "ciphertext": item["ciphertext"]})
                sent[item["id"]] = now
                under_way.add(item["id"])

    def start_session(self, peer, action, address="", turn_address=""):
        """Connects to a contact: over the relay, or directly as the one who listens or the one who connects."""
        if self.process is not None:
            self.say("There is a connection already. End it first.")
            return
        try:
            private = self.store.load()
            if private is None:
                raise ValueError("Create an identity first.")
            if peer not in self.contact_names:
                raise ValueError("Save this contact before you connect.")
            address = address.strip()
            if action == "relay":
                relay = parse_relay(address)
                if ipaddress.ip_address(turn_address.strip()).version != 4:
                    raise ValueError("Enter a TURN IPv4 address.")
            elif action == "listen":
                # The contact has to be told which address this is, so it is a real one.
                address = address or own_address() + ":0"
            elif action != "connect":
                raise ValueError("There is no such connection.")
            process = subprocess.Popen(
                [self.transport], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                stderr=subprocess.DEVNULL, text=True, bufsize=1)
            self.process = process
            self.peer = peer
            self.listening_address = None
            self.reported_error = False
            self.connection_info = None
            self.deliveries = queue.Queue(maxsize=64)
            self.worker = threading.Thread(
                target=self.handle_deliveries, args=(process, peer, self.deliveries), daemon=True)
            self.worker.start()
            threading.Thread(target=self.read_events, args=(process, self.deliveries), daemon=True).start()
            setup = {"action": action, "private_key": private, "peer_key": peer}
            if action == "relay":
                self.relay_bridge = RelayBridge(
                    *relay, lambda message: self.relay_failed(process, message))
                self.relay_bridge.start()
                setup["bridge_path"] = self.relay_bridge.path
                setup["turn_address"] = turn_address.strip()
            else:
                setup["address"] = address
            setup["call_signals"] = True
            self.write_command(setup)
            self.say("Connecting…" if action != "listen" else "Opening a direct connection…")
        except (GLib.Error, OSError, RuntimeError, ValueError) as error:
            self.reported_error = True
            self.say("Could not start connection: " + str(error))
            if self.relay_bridge is not None:
                self.relay_bridge.stop()
            if self.process is not None and self.process.poll() is None:
                self.stop_process()

    def meet(self, peer, address, turn):
        """Connects through the relay, and again whenever the connection is lost, until that is ended."""
        if self.connected:
            self.say("There is a connection already. End it first.")
            return
        waiting = self.process is not None or self.meeting is not None
        self.stop_meeting()
        self.meeting = {"peer": peer, "address": address, "turn": turn, "since": int(time.time() * 1000)}
        self.meetings = 1
        if waiting and self.process is not None:
            self.stop_process()  # It goes on when that has ended.
        else:
            self.meet_again()

    def meets(self, peer):
        """Whether a connection with this contact was wanted before."""
        return self.meeting is not None and self.meeting["peer"] == peer

    def reach(self, peer, address, turn):
        """As `meet`, but for a call, which is worth the connection with somebody else."""
        if not self.connected:
            return self.meet(peer, address, turn)
        self.stop_meeting()
        self.meeting = {"peer": peer, "address": address, "turn": turn, "since": int(time.time() * 1000)}
        self.meetings = 1
        self.stop_process()  # It goes on when that has ended.

    def meet_again(self):
        self.meeting_timer = None
        if self.closing or self.meeting is None or self.process is not None:
            return False
        if self.meeting["since"] <= time.time() * 1000 - MEET_FOR_MS:
            self.stop_meeting()
            self.changed()
            return False
        try:
            if self.store.locked():
                raise OSError("Keyring locked.")
            self.start_session(self.meeting["peer"], "relay", self.meeting["address"], self.meeting["turn"])
        except (GLib.Error, OSError):
            self.meet_later()
            return False
        if self.process is None:
            self.stop_meeting()  # It cannot work like this, and the status says why.
        else:
            self.postbox.keep()
        return False

    def meet_later(self):
        if self.meeting is not None and self.meeting_timer is None and not self.closing:
            soon = self.meetings <= 0 or self.calling is not None or self.expected is not None
            pause = MEET_SECONDS if soon else min(MEET_SECONDS * 2 ** min(self.meetings - 1, 10), MAX_MEET_SECONDS)
            self.meetings += 1
            self.meeting_timer = GLib.timeout_add(int(pause * random.uniform(800, 1200)), self.meet_again)
            self.changed()

    def stop_meeting(self):
        if self.meeting_timer is not None:
            GLib.source_remove(self.meeting_timer)
            self.meeting_timer = None
        if self.meeting is not None:
            self.meeting = None
            self.postbox.keep()

    def network_changed(self, available):
        """Whatever failed before may work now."""
        if available and not self.closing:
            self.postbox.failures = 0
            self.postbox.wake()
            if self.meeting_timer is not None:
                GLib.source_remove(self.meeting_timer)
                self.meetings = 1
                self.meet_again()

    def relay_failed(self, process, message):
        if not self.closing and process is self.process:
            self.reported_error = True
            self.say("Relay connection failed: " + message)
            self.stop_process()
        return False

    def write_command(self, command):
        self.write_command_to(self.process, command)

    def write_command_to(self, process, command):
        if process is None:
            raise OSError("No active connection.")
        with self.command_lock:
            if process is not self.process or process.stdin is None or process.poll() is not None:
                raise OSError("No active connection.")
            try:
                process.stdin.write(json.dumps(command, ensure_ascii=True) + "\n")
                process.stdin.flush()
            except BrokenPipeError as error:
                raise OSError("The connection ended; reconnect to continue.") from error

    def receive_delivery(self, process, peer, frame, sent):
        _prefix, _version, action, item_id, *ciphertext = frame.split(":")
        if action == "ack":
            sent.pop(item_id, None)
            self.postbox.refused.discard(peer)
            if not self.store.acknowledge_social(peer, item_id):
                self.store.acknowledge_message(peer, item_id, "receipt")
            return
        kind, timestamp, content = self.open_item(peer, item_id, base64.b64decode(ciphertext[0]).hex())
        if kind in (OFFLINE_RECEIPT_TYPE, OFFLINE_READ_TYPE):
            sent.pop(content, None)
        self.take_item(process, peer, item_id, kind, timestamp, content)
        if kind != OFFLINE_MESSAGE_TYPE:  # Its receipt confirms it.
            self.write_command_to(process, {"action": "delivery_ack", "id": item_id})

    def open_item(self, peer, item_id, ciphertext):
        opened = self.run_transport_action("open_offline", sender_key=peer, ciphertext=ciphertext)
        return decode_payload(bytes.fromhex(opened["plaintext"]), item_id)

    def take_item(self, process, peer, item_id, kind, timestamp, content):
        """Save what a contact sent, whichever way it came. It may have come before."""
        if kind == OFFLINE_MESSAGE_TYPE:
            text = printable(content)
            receipt = self.seal(peer, OFFLINE_RECEIPT_TYPE, item_id, int(time.time() * 1000))
            receipt.update(kind="receipt", reference=item_id)
            if self.store.accept_queued_message(peer, item_id, text, timestamp, receipt):
                GLib.idle_add(self.history_changed, process, peer, "", True)
        elif kind == OFFLINE_SOCIAL_TYPE:
            self.receive_post(process, peer, content, timestamp)
        elif kind == OFFLINE_CALL_TYPE:
            GLib.idle_add(self.called, peer, item_id, timestamp)
        elif kind == OFFLINE_CALL_CANCEL_TYPE:
            GLib.idle_add(self.missed, content)
        else:
            if self.store.acknowledge_message(peer, content, "read" if kind == OFFLINE_READ_TYPE else "message"):
                GLib.idle_add(self.history_changed, process, peer, "")

    def called(self, peer, call_id, timestamp):
        """A contact calls while there is no connection. It is made now, and then it rings."""
        now = time.time() * 1000
        if self.closing or timestamp < now - MESSAGE_RETENTION_MS:
            return
        if (timestamp < now - CALL_REACH_SECONDS * 1000 or peer not in self.contact_names or not self.servers[0]
                or self.active_call_id is not None or self.calling is not None and self.calling["peer"] != peer):
            self.tell_missed(peer, timestamp)
            return
        if self.calling is not None or self.connected and self.peer == peer:
            return  # We are on the way to them already.
        self.expected = {"peer": peer, "id": call_id, "at": timestamp, "began": not self.meets(peer)}
        GLib.timeout_add_seconds(CALL_REACH_SECONDS, self.missed, call_id)
        self.reach(peer, *self.servers)

    def missed(self, call_id):
        """The one who called has given up, or was not there any more."""
        if self.closing or self.expected is None or self.expected["id"] != call_id:
            return False
        call, self.expected = self.expected, None
        self.tell_missed(call["peer"], call["at"])
        if call["began"] and not self.connected:
            self.disconnect()
        return False

    def tell_missed(self, peer, timestamp):
        self.notify("Remus", f"{self.contact_names.get(peer, 'A former contact')} tried to call you, "
                             + when(min(timestamp / 1000, time.time()), True))

    def receive_post(self, process, peer, text, timestamp):
        """Save a post, unless there is nothing to show. A post from the future is not accepted yet."""
        text = printable(text)
        if text.strip() and timestamp > time.time() * 1000 - SOCIAL_RETENTION_MS:
            self.store.add_social(peer, text, timestamp)
            GLib.idle_add(self.show_post, process)

    # The worker reports through these. A session that is over has nothing more to say,
    # but what it saved is still shown.

    def report(self, process, message):
        if not self.closing and process is self.process:
            self.say(message)

    def show_message(self, process, peer, own, text):
        if self.closing:
            return
        now = int(time.time())
        self.latest = {**self.latest, peer: {"last": text[:200], "at": now, "sent": own}}
        if peer == self.looks_at:
            # Also if it could not be saved.
            self.tell({"event": "message", "peer": peer, "item": {"sent": own, "text": text, "when": when(now, True), "delivery": ""}})
        if not own:
            self.arrived(peer)
            self.report(process, "")

    def arrived(self, peer):
        if peer != self.looks_at:
            self.unread[peer] += 1
            self.notify("Remus", "New message from " + self.contact_names.get(peer, "a former contact"))
        self.changed()

    def history_changed(self, process, peer, message, new=False):
        if self.closing:
            return
        try:
            self.latest = self.store.latest()
        except (GLib.Error, OSError, ValueError):
            pass  # The conversation itself will say so.
        if peer == self.looks_at:
            self.show_history(peer)
        if new:
            self.arrived(peer)
        self.report(process, message)

    def show_post(self, process):
        if self.closing:
            return
        if self.looks_at_feed:
            self.show_feed()
        else:
            self.new_posts += 1
            self.changed()

    def read_events(self, process, deliveries):
        try:
            with process.stdout:
                for line in process.stdout:
                    event = json.loads(line)
                    if event.get("event") in ("delivery_ready", "delivery_frame", "message", "sent", "social"):
                        deliveries.put(event)
                    GLib.idle_add(self.handle_event, process, event)
        except (OSError, ValueError) as error:
            GLib.idle_add(self.handle_event, process, {"event": "error", "message": str(error)})
        finally:
            code = process.wait()
            try:
                process.stdin.close()
            except OSError as error:
                GLib.idle_add(self.handle_event, process, {"event": "error", "message": str(error)})
            GLib.idle_add(self.session_ended, process, code)
            deliveries.put(None)

    def handle_event(self, process, event):
        if self.closing or process is not self.process:
            return False
        kind = event.get("event")
        if kind == "listening":
            self.listening_address = event["address"]
            self.say("Listening on " + self.listening_address)
        elif kind == "refused":
            self.say(f"Refused a connection from {event['address']} that is not from your "
                     f"contact. Still listening on {self.listening_address}")
        elif kind == "connecting":
            self.say("Waiting for your contact…")
        elif kind == "connected":
            self.connected = True
            self.meetings = 0
            if self.meeting is not None:
                self.meeting["since"] = int(time.time() * 1000)
                self.postbox.keep()
            self.connection_info = event.get("connection")
            self.say("")
            if self.calling is not None and self.calling["peer"] == self.peer:
                # If both call, the other one may be first.
                GLib.timeout_add(CALL_YIELD_MS * (1 if self.identity < self.peer else 2), self.call_now, self.calling["id"])
        elif kind == "call_signal":
            self.handle_call_signal(event)
        elif kind == "delivery_ready":
            self.contact_version = event["version"]
        elif kind in ("error", "send_error", "disconnected"):
            self.reported_error = True
            if self.relay_bridge is not None and self.relay_bridge.error:
                self.say("Relay connection failed: " + self.relay_bridge.error)
            elif self.meeting is not None and not self.connected and self.relay_bridge is not None and self.relay_bridge.reached:
                self.say("Your contact is not there yet. Remus goes on trying.")
            else:
                self.say(event.get("message", "Connection failed."))
        elif kind == "unsupported":
            self.say("The contact requested an unsupported feature: " + event["feature"])
        return False

    def send_message(self, peer, text):
        """Sends a message, or keeps it until the next connection with this contact."""
        try:
            if peer not in self.contact_names:
                raise ValueError("Select a saved contact.")
            if self.connected and peer == self.peer and not self.contact_version:
                # The oldest versions only know live messages, which are not confirmed.
                check_text(text)
                self.write_command({"action": "send", "text": text})
                self.tell({"event": "sent", "peer": peer})
                return
            text = printable(text)
            outgoing = self.seal(peer, OFFLINE_MESSAGE_TYPE, text, int(time.time() * 1000))
            outgoing.update(kind="message", reference="")
            expired = self.store.queue_message(peer, text, outgoing)
        except (GLib.Error, OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
            self.say("Could not send message: " + str(error))
            return
        self.tell({"event": "sent", "peer": peer})
        online = self.connected and peer == self.peer
        status = ("" if online or self.postbox.condition() != "none"
                  else "The message waits for up to 24 hours. Connect to deliver it.")
        if expired:
            status = f"{status} {expired} older waiting message(s) expired.".strip()
        self.history_changed(self.process, peer, status)
        self.wake_worker()
        self.postbox.lively()

    def call(self, peer, address, turn):
        """Calls a contact, whether there is a connection already or not."""
        if self.active_call_id is not None or self.calling is not None or peer not in self.contact_names:
            return
        if self.connected and peer == self.peer:
            self.start_call()
            return
        call_id = secrets.token_hex(16)
        self.calling = {"peer": peer, "id": call_id, "began": not self.meets(peer)}
        self.expected = None
        self.reach(peer, address, turn)
        if self.meeting is None:
            self.calling = None  # The status says why.
        else:
            GLib.timeout_add_seconds(CALL_REACH_SECONDS, self.give_up_call, call_id)
            self.postbox.tell_of_call(peer, OFFLINE_CALL_TYPE, call_id, "")
            if self.postbox.condition() != "ready":
                self.say("Your contact has to be in Remus now, and connect to you or call you too.")
        self.changed()

    def call_now(self, call_id):
        if self.calling is not None and self.calling["id"] == call_id and self.connected and self.calling["peer"] == self.peer:
            self.calling = None
            self.start_call(call_id)
        return False

    def give_up_call(self, call_id, message="Your contact cannot be reached now."):
        if self.closing or self.calling is None or self.calling["id"] != call_id:
            return False
        call, self.calling = self.calling, None
        self.postbox.tell_of_call(call["peer"], OFFLINE_CALL_CANCEL_TYPE, secrets.token_hex(16), call_id)
        if call["began"] and not self.connected:
            self.reported_error = True  # That the connection has ended says less than the message.
            self.disconnect()
        self.say(message)
        return False

    def start_call(self, call_id=None):
        if not self.connected or self.active_call_id is not None:
            return
        call_id = call_id or secrets.token_hex(16)
        try:
            self.voice_call = self.create_voice_call(call_id)
            self.begin_call(call_id)
            self.offering = True
            self.voice_call.offer()
            self.say("")
        except (CallFailure, GLib.Error, OSError, ValueError) as error:
            self.say("Could not start call: " + str(error))

    def begin_call(self, call_id):
        self.active_call_id = call_id
        self.extend_call()
        GLib.timeout_add_seconds(OFFER_INTERVAL_SECONDS, self.watch_call, call_id)
        self.changed()

    def extend_call(self):
        """Give the call time to be answered and then, once more, to connect."""
        self.call_deadline = time.monotonic() + CALL_SETUP_SECONDS

    def watch_call(self, call_id):
        """Until the call is connected, repeat its offer and watch the time."""
        if call_id != self.active_call_id or self.call_deadline is None:
            return False
        if time.monotonic() >= self.call_deadline:
            missed = self.ringing is not None
            self.call_failed(call_id, "It was not connected in time.")
            if missed:
                self.say("You missed a call from your contact.")
                self.notify("Remus", "Missed call from " + self.contact_names.get(self.peer, "a contact"))
            return False
        if self.call_offer is not None:
            self.send_call_signal(call_id, "offer", self.call_offer)
        return True

    def create_voice_call(self, call_id):
        if self.connection_info is None:
            raise ValueError("Connection details are unavailable.")
        mode = self.connection_info.get("mode")
        if mode == "direct":
            local_address = self.connection_info.get("local_address", "")
            if not isinstance(local_address, str):
                raise ValueError("Invalid local connection address.")
            local = local_address.rsplit(":", 1)[0]
            remote_text = self.connection_info.get("remote_address", "")
            if not isinstance(remote_text, str):
                raise ValueError("Invalid remote connection address.")
            remote = remote_text.rsplit(":", 1)[0]
            if ipaddress.ip_address(local).version != 4 or ipaddress.ip_address(remote).version != 4:
                raise ValueError("Direct calls require an IPv4 connection.")
            turn = None
        elif mode == "relay":
            turn = {
                "address": self.connection_info.get("turn_address"),
                "port": self.connection_info.get("turn_port"),
                "username": self.connection_info.get("turn_username"),
                "password": self.connection_info.get("turn_password"),
            }
            if not all(turn.values()):
                raise ValueError("Relay TURN details are unavailable.")
            local = remote = str(turn["address"])
        else:
            raise ValueError("Calling is unavailable on this connection.")
        return VoiceCall(
            local, remote, turn,
            lambda kind, sdp: self.send_call_signal(call_id, kind, sdp),
            lambda: self.call_connected(call_id),
            lambda message: self.call_failed(call_id, message),
            test_audio=os.environ.get("REMUS_TEST_AUDIO") == "1")

    def handle_call_signal(self, event):
        call_id, kind, payload = event["id"], event["kind"], event["payload"]
        if kind == "offer":
            if call_id == self.active_call_id:
                return  # Android repeats its offer until the call is answered.
            # Both have called. One of the two calls is enough, and nobody has to be asked.
            both = self.calling is not None and self.calling["peer"] == self.peer or self.offering and self.identity > self.peer
            if self.active_call_id is not None or self.calling is not None:
                if not both:
                    self.send_call_signal(call_id, "decline", "")
                    return
                self.end_call()
            self.calling = self.expected = None
            self.ringing = payload
            self.begin_call(call_id)
            if both:
                self.answer_call(True)
                return
            ask_screen("wake")
            self.play_ring()
        elif call_id != self.active_call_id:
            return
        elif kind == "answer":
            if self.voice_call is not None:
                self.offering = False
                self.call_offer = None
                self.extend_call()
                self.voice_call.receive_answer(payload)
        else:
            self.end_call()
            self.say("Call ended." if kind == "hangup" else "Call declined.")

    def answer_call(self, yes):
        call_id, payload = self.active_call_id, self.ringing
        if payload is None:
            return
        if not yes:
            self.send_call_signal(call_id, "decline", "")
            self.end_call()
            self.say("Call declined.")
            return
        self.stop_ringing()
        self.extend_call()
        try:
            self.voice_call = self.create_voice_call(call_id)
            self.voice_call.answer(payload)
            self.say("")
        except (CallFailure, GLib.Error, OSError, ValueError) as error:
            self.call_failed(call_id, str(error))

    def play_ring(self):
        """Rings until the call is answered, like Courier."""
        if self.ringing is None or os.environ.get("REMUS_TEST_AUDIO") == "1":
            return
        try:
            self.ring = subprocess.Popen(["paplay", RING_SOUND], stdin=subprocess.DEVNULL,
                                         stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        except OSError as error:
            print(f"mobile-os-shell: Remus: cannot ring: {error}", file=sys.stderr)
            return

        def ended(_pid, status, process):
            process.returncode = status
            if self.ring is process:
                self.ring = None
                if status == 0:
                    self.play_ring()
        GLib.child_watch_add(GLib.PRIORITY_DEFAULT, self.ring.pid, ended, self.ring)

    def stop_ringing(self):
        if self.ringing is not None:
            ask_screen("rest")
        self.ringing = None
        ring, self.ring = self.ring, None
        if ring is not None:
            ring.terminate()

    def send_call_signal(self, call_id, kind, sdp):
        # Android needs the repetitions, an earlier Linux version asks its user again for each one.
        if kind == "offer" and self.contact_version == 8:
            self.call_offer = sdp
        try:
            self.write_command({"action": "call_signal", "id": call_id,
                                "kind": kind, "payload": sdp})
        except OSError as error:
            self.say("Could not reach your contact: " + str(error))

    def call_connected(self, call_id):
        if call_id == self.active_call_id:
            self.call_deadline = None
            self.call_running = True
            self.say("")

    def call_failed(self, call_id, message):
        if call_id == self.active_call_id:
            self.send_call_signal(call_id, "hangup", "")
            self.end_call()
            self.say("Call failed: " + message)

    def hangup(self):
        if self.calling is not None:
            self.give_up_call(self.calling["id"], "Call ended.")
            return
        if self.active_call_id is not None:
            self.send_call_signal(self.active_call_id, "hangup", "")
        self.end_call()
        self.say("Call ended.")

    def end_call(self):
        self.stop_ringing()
        if self.voice_call is not None:
            self.voice_call.close()
        self.voice_call = None
        self.active_call_id = None
        self.call_offer = None
        self.offering = False
        self.call_running = False
        self.muted = False
        self.changed()

    def mute(self, muted):
        if self.voice_call is not None:
            self.muted = muted
            self.voice_call.set_muted(muted)
            self.changed()

    def disconnect(self):
        self.stop_meeting()
        self.changed()
        if self.process is not None:
            self.stop_process()

    def stop_process(self):
        process = self.process
        if process is None:
            return
        if self.relay_bridge is not None:
            self.relay_bridge.stop()
        try:
            process.terminate()
        except ProcessLookupError:
            pass

    def session_ended(self, process, code):
        if self.closing or process is not self.process:
            return False
        if self.relay_bridge is not None:
            self.relay_bridge.stop()
            self.relay_bridge = None
        ended_with = self.peer
        self.process = None
        self.peer = None
        self.connected = False
        self.connection_info = None
        self.contact_version = 0
        self.deliveries = None
        self.listening_address = None
        self.end_call()
        if not self.reported_error:
            self.say("The connection has ended." if code <= 0 else f"Native transport stopped unexpectedly (exit {code}).")
        self.postbox.wake()
        if self.next_session is not None:
            following, self.next_session = self.next_session, None
            self.start_session(*following)
        elif self.meeting is not None and self.meeting["peer"] != ended_with:
            self.meet_again()
        else:
            self.meet_later()
        return False

    def close(self):
        self.closing = True
        if self.meeting_timer is not None:
            GLib.source_remove(self.meeting_timer)
            self.meeting_timer = None
        self.postbox.close()
        self.stop_ringing()
        if self.voice_call is not None:
            self.voice_call.close()
        if self.relay_bridge is not None:
            self.relay_bridge.stop(wait=True)
        if self.process is not None and self.process.poll() is None:
            self.stop_process()
        if self.worker is not None:
            # Live messages that have arrived are not repeated, so they must be saved.
            self.worker.join(timeout=5)

    def take(self, request):
        """A wish of the shell."""
        do, peer = request.get("do"), request.get("peer")
        if do == "load":
            self.refresh_identity(quiet=bool(request.get("quiet")))
        elif do == "servers":
            relay = request.get("relay", "")
            self.servers = relay, request.get("turn", "")
            if self.meeting is not None:
                self.meeting.update(address=relay, turn=request.get("turn", ""))
            self.postbox.use(relay)
        elif do == "zone":
            os.environ["TZ"] = request["zone"]
            time.tzset()
            self.look_at(self.looks_at, self.looks_at_feed)
        elif do == "create":
            self.refresh_identity(create=True)
        elif do == "look":
            self.look_at(peer, bool(request.get("feed")))
        elif do == "save":
            self.save_contact(request.get("name", ""), request.get("code", ""))
        elif do == "remove":
            self.remove_contact(peer)
        elif do == "send":
            self.send_message(peer, request.get("text", ""))
        elif do == "post":
            self.post_social(request.get("text", ""))
        elif do == "relay":
            self.meet(peer, request.get("address", ""), request.get("turn", ""))
        elif do in ("listen", "connect"):
            waits = self.meeting is not None and not self.connected
            if waits:
                self.stop_meeting()
            if waits and self.process is not None:
                self.next_session = peer, do, request.get("address", "")
                self.stop_process()
            else:
                self.start_session(peer, do, request.get("address", ""))
        elif do == "end":
            self.disconnect()
        elif do == "call":
            self.call(peer, request.get("address", ""), request.get("turn", ""))
        elif do == "answer":
            self.answer_call(bool(request.get("yes")))
        elif do == "hangup":
            self.hangup()
        elif do == "mute":
            self.mute(bool(request.get("on")))
        elif do == "picture":
            self.tell({"event": "picture"}, qr_png(shared_key_payload(self.identity))) if self.identity else None
        return False


def ask_screen(what):
    """Asks native-init.c to wake the screen or let it rest: it owns the backlight."""
    try:
        (Path(os.environ.get("XDG_RUNTIME_DIR") or "/nonexistent") / f"tabula-{what}-call").touch(mode=0o600)
    except OSError as error:
        print(f"mobile-os-shell: Remus: cannot ask for the screen: {error}", file=sys.stderr)


def notify(title, text):
    """Without a desktop to show it, nobody misses it."""
    try:
        Gio.bus_get_sync(Gio.BusType.SESSION, None).call(
            "org.freedesktop.Notifications", "/org/freedesktop/Notifications", "org.freedesktop.Notifications", "Notify",
            GLib.Variant("(susssasa{sv}i)", ("Remus", 0, "", title, text, [], {}, -1)), None, Gio.DBusCallFlags.NONE, 5000, None, None)
    except GLib.Error as error:
        print(f"mobile-os-shell: Remus: no notification: {error.message}", file=sys.stderr)


def main():
    lock = threading.Lock()

    def tell(event, data=None):
        with lock:
            if data is not None:
                event = {**event, "bytes": len(data)}
            sys.stdout.buffer.write(json.dumps(event).encode() + b"\n" + (data or b""))
            sys.stdout.buffer.flush()

    remus = Remus(tell=tell, notify=notify)
    loop = GLib.MainLoop()
    network = Gio.NetworkMonitor.get_default()
    network.connect("network-changed", lambda _network, available: remus.network_changed(available))

    def listen():
        for line in sys.stdin:
            try:
                GLib.idle_add(remus.take, json.loads(line))
            except ValueError:
                continue
        GLib.idle_add(loop.quit)

    threading.Thread(target=listen, daemon=True).start()
    loop.run()
    remus.close()
    return 0


if __name__ == "__main__":
    sys.exit(main())
