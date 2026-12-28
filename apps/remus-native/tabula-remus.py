#!/usr/bin/python3
"""Experimental native Remus client for live messages and feed posts."""

import asyncio
import base64
import fcntl
from datetime import datetime
import hmac
import ipaddress
import json
import os
from contextlib import contextmanager
from pathlib import Path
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

import gi
gi.require_version("Gtk", "3.0")
gi.require_version("Secret", "1")
gi.require_version("GdkPixbuf", "2.0")
from gi.repository import GdkPixbuf, GLib, Gtk, Pango, Secret
if str(Path(__file__).resolve().parent) not in sys.path:
    sys.path.insert(0, str(Path(__file__).resolve().parent))
from voice_call import CallFailure, VoiceCall

MAX_STATE_BYTES = 512 * 1024
MAX_HISTORY_BYTES = 256 * 1024
MAX_HISTORY_MESSAGES = 500
MAX_MESSAGE_BYTES = 4096
MAX_SOCIAL_TEXT_BYTES = 4000
SOCIAL_RETENTION_MS = 7 * 24 * 60 * 60 * 1000
SOCIAL_CLOCK_SKEW_MS = 30_000
MESSAGE_RETENTION_MS = 24 * 60 * 60 * 1000
RECEIPT_RETENTION_MS = 30 * MESSAGE_RETENTION_MS
MAX_OUTBOX_BYTES = 256 * 1024
MAX_OUTBOX_ENTRIES = 500
MAX_OFFLINE_CIPHERTEXT_BYTES = MAX_SOCIAL_TEXT_BYTES + 127
OFFLINE_PAYLOAD_MAGIC = 0x524D5131
OFFLINE_SOCIAL_TYPE = 6
OFFLINE_MESSAGE_TYPE = 1
OFFLINE_RECEIPT_TYPE = 3
OFFLINE_READ_TYPE = 5
KEY_V1_PREFIX = "tabula-remus:key:v1:"
KEY_V2_PREFIX = "tabula-remus:key:v2:"
CONTACT_V1_PREFIX = "tabula-remus:contact:v1:"
INVITE_V1_PREFIX = "tabula-remus:invite:v1:"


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


def render_qr_pixbuf(payload, scale=7):
    try:
        import qrcode
    except ImportError as error:
        raise OSError("QR sharing requires the python3-qrcode package.") from error
    qr = qrcode.QRCode(border=4, box_size=1)
    qr.add_data(payload)
    qr.make(fit=True)
    matrix = qr.get_matrix()
    logical_size = len(matrix)
    width = height = logical_size * scale
    pixels = bytearray(width * height * 3)
    for y, row in enumerate(matrix):
        for x, dark in enumerate(row):
            color = b"\x00\x00\x00" if dark else b"\xff\xff\xff"
            for pixel_y in range(scale):
                offset = ((y * scale + pixel_y) * width + x * scale) * 3
                pixels[offset:offset + scale * 3] = color * scale
    return GdkPixbuf.Pixbuf.new_from_bytes(
        GLib.Bytes.new(bytes(pixels)), GdkPixbuf.Colorspace.RGB, False, 8,
        width, height, width * 3)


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
            self.error = str(error)
            raise
        finally:
            local_writer.close()
            if remote_writer is not None:
                remote_writer.close()
            await local_writer.wait_closed()
            if remote_writer is not None:
                await asyncio.wait_for(remote_writer.wait_closed(), timeout=2)


def encode_message_payload(item_id, timestamp, body, kind):
    if not isinstance(item_id, str) or not re.fullmatch(r"[0-9a-f]{32}", item_id):
        raise ValueError("Invalid delivery ID.")
    if type(timestamp) is not int or not 0 < timestamp < 2**63:
        raise ValueError("Invalid delivery timestamp.")
    if kind == OFFLINE_MESSAGE_TYPE:
        if not isinstance(body, str) or not body or "\0" in body:
            raise ValueError("Enter a nonempty message.")
        data = body.encode("utf-8")
        if len(data) > MAX_MESSAGE_BYTES:
            raise ValueError("Message exceeds 4096 UTF-8 bytes.")
    elif kind == OFFLINE_RECEIPT_TYPE:
        if not isinstance(body, str) or not re.fullmatch(r"[0-9a-f]{32}", body):
            raise ValueError("Invalid receipt reference.")
        data = bytes.fromhex(body)
    else:
        raise ValueError("Invalid message delivery type.")
    return struct.pack(">IB16sQH", OFFLINE_PAYLOAD_MAGIC, kind, bytes.fromhex(item_id),
                       timestamp, len(data)) + data


def decode_message_payload(plaintext, expected_id):
    try:
        if not 31 <= len(plaintext) <= 31 + MAX_MESSAGE_BYTES:
            raise ValueError
        magic, kind, item_id, timestamp, length = struct.unpack(">IB16sQH", plaintext[:31])
        body = plaintext[31:]
        if (magic != OFFLINE_PAYLOAD_MAGIC or item_id.hex() != expected_id
                or not 0 < timestamp < 2**63 or length != len(body)):
            raise ValueError
        if kind == OFFLINE_MESSAGE_TYPE:
            text = body.decode("utf-8", errors="strict")
            if not text or "\0" in text:
                raise ValueError
            return kind, timestamp, text
        if kind in (OFFLINE_RECEIPT_TYPE, OFFLINE_READ_TYPE) and len(body) == 16:
            return kind, timestamp, body.hex()
        raise ValueError
    except (UnicodeDecodeError, struct.error, ValueError) as error:
        raise ValueError("The contact sent an invalid message delivery.") from error


def encode_social_payload(item_id, timestamp, text):
    item_key = bytes.fromhex(item_id)
    body = text.encode("utf-8")
    if len(item_key) != 16 or not 0 < timestamp < 2**64:
        raise ValueError("The social delivery metadata is invalid.")
    if not IdentityStore._valid_social_text(text) or not text.strip() or len(body) > MAX_SOCIAL_TEXT_BYTES:
        raise ValueError("The social post must be nonempty and at most 4000 printable UTF-8 bytes.")
    return struct.pack(">IB16sQH", OFFLINE_PAYLOAD_MAGIC, OFFLINE_SOCIAL_TYPE,
                       item_key, timestamp, len(body)) + body


def decode_social_payload(plaintext, expected_id):
    try:
        if not 31 <= len(plaintext) <= 31 + MAX_SOCIAL_TEXT_BYTES:
            raise ValueError
        magic, kind, item_id, timestamp, length = struct.unpack(">IB16sQH", plaintext[:31])
        body = plaintext[31:]
        if (magic != OFFLINE_PAYLOAD_MAGIC or kind != OFFLINE_SOCIAL_TYPE
                or item_id.hex() != expected_id or length != len(body) or timestamp == 0):
            raise ValueError
        text = body.decode("utf-8", errors="strict")
    except (UnicodeDecodeError, struct.error, ValueError) as error:
        raise ValueError("The contact sent an invalid offline social post.") from error
    if not IdentityStore._valid_social_text(text) or not text.strip():
        raise ValueError("The contact sent an invalid offline social post.")
    return timestamp, text


class IdentityStore:
    def __init__(self):
        self.schema = Secret.Schema.new(
            "org.tabula.Remus.Identity", Secret.SchemaFlags.NONE,
            {"identity": Secret.SchemaAttributeType.STRING})
        self.attributes = {"identity": "default"}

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
                or not isinstance(state["contacts"], list)
                or len(state["contacts"]) > MAX_HISTORY_MESSAGES):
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
                    or not IdentityStore._valid_social_text(post["text"])
                    or len(post["text"].encode("utf-8")) > MAX_SOCIAL_TEXT_BYTES
                    or type(post["timestamp"]) is not int
                    or post["timestamp"] <= 0):
                raise ValueError("The stored social feed is invalid; it was not replaced.")
        if len(json.dumps(state["social_posts"], ensure_ascii=True).encode("utf-8")) > MAX_HISTORY_BYTES:
            raise ValueError("The stored social feed exceeds its size limit; it was not replaced.")
        if not isinstance(state["outbox"], list) or len(state["outbox"]) > MAX_OUTBOX_ENTRIES:
            raise ValueError("The stored social outbox is invalid; it was not replaced.")
        outgoing_ids = set()
        for item in state["outbox"]:
            if (not isinstance(item, dict)
                    or set(item) != {"id", "recipient", "created", "ciphertext"}
                    or not isinstance(item["id"], str)
                    or not re.fullmatch(r"[0-9a-f]{32}", item["id"])
                    or not isinstance(item["recipient"], str)
                    or item["recipient"] not in seen
                    or type(item["created"]) is not int
                    or item["created"] <= 0
                    or not isinstance(item["ciphertext"], str)):
                raise ValueError("The stored social outbox is invalid; it was not replaced.")
            try:
                ciphertext = base64.b64decode(item["ciphertext"], validate=True)
            except (ValueError, base64.binascii.Error) as error:
                raise ValueError("The stored social outbox is invalid; it was not replaced.") from error
            if (not 96 <= len(ciphertext) <= MAX_OFFLINE_CIPHERTEXT_BYTES
                    or base64.b64encode(ciphertext).decode("ascii") != item["ciphertext"]):
                raise ValueError("The stored social outbox is invalid; it was not replaced.")
            marker = (item["recipient"], item["id"])
            if marker in outgoing_ids:
                raise ValueError("The stored social outbox contains duplicate items.")
            outgoing_ids.add(marker)
        if len(json.dumps(state["outbox"], ensure_ascii=True).encode("utf-8")) > MAX_OUTBOX_BYTES:
            raise ValueError("The stored social outbox exceeds its size limit; it was not replaced.")
        self._validate_message_queue(state, seen)
        return state

    @staticmethod
    def _validate_message_queue(state, contacts):
        outbox = state["message_outbox"]
        received = state["received_messages"]
        if (not isinstance(outbox, list) or len(outbox) > MAX_OUTBOX_ENTRIES
                or not isinstance(received, list) or len(received) > MAX_HISTORY_MESSAGES):
            raise ValueError("The stored message delivery data is invalid.")
        seen = set()
        for item in outbox:
            if (not isinstance(item, dict)
                    or set(item) != {"id", "recipient", "created", "ciphertext", "kind", "reference"}
                    or not isinstance(item["id"], str)
                    or not re.fullmatch(r"[0-9a-f]{32}", item["id"])
                    or not isinstance(item["recipient"], str) or item["recipient"] not in contacts
                    or type(item["created"]) is not int or item["created"] <= 0
                    or item["kind"] not in ("message", "receipt")
                    or not isinstance(item["reference"], str)
                    or (item["reference"] != "" if item["kind"] == "message"
                        else not re.fullmatch(r"[0-9a-f]{32}", item["reference"]))
                    or not isinstance(item["ciphertext"], str)):
                raise ValueError("The stored message outbox is invalid.")
            try:
                ciphertext = base64.b64decode(item["ciphertext"], validate=True)
            except (ValueError, base64.binascii.Error) as error:
                raise ValueError("The stored message outbox is invalid.") from error
            if (not 96 <= len(ciphertext) <= MAX_MESSAGE_BYTES + 127
                    or base64.b64encode(ciphertext).decode("ascii") != item["ciphertext"]
                    or (item["recipient"], item["id"]) in seen):
                raise ValueError("The stored message outbox is invalid.")
            seen.add((item["recipient"], item["id"]))
        seen.clear()
        for item in received:
            if (not isinstance(item, dict) or set(item) != {"peer", "id", "created"}
                    or not isinstance(item["peer"], str) or item["peer"] not in contacts
                    or not isinstance(item["id"], str) or not re.fullmatch(r"[0-9a-f]{32}", item["id"])
                    or type(item["created"]) is not int or item["created"] <= 0
                    or (item["peer"], item["id"]) in seen):
                raise ValueError("The stored received-message records are invalid.")
            seen.add((item["peer"], item["id"]))
        if len(json.dumps(outbox, ensure_ascii=True).encode("utf-8")) > MAX_OUTBOX_BYTES:
            raise ValueError("The stored message outbox exceeds its size limit.")

    @staticmethod
    def _validate_contact(name, key):
        if (not isinstance(name, str) or name != name.strip() or not name
                or len(name) > 80 or not name.isprintable()):
            raise ValueError("Enter a contact name of at most 80 printable characters.")
        if not isinstance(key, str) or not re.fullmatch(r"[0-9a-f]{64}", key):
            raise ValueError("Enter a verified 64-character contact identity code.")

    @staticmethod
    def _valid_social_text(text):
        return (isinstance(text, str) and bool(text)
                and all(character.isprintable() or character in "\r\n\t" for character in text))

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
        encoded = json.dumps(state, sort_keys=True, separators=(",", ":"), ensure_ascii=True)
        if len(encoded.encode("utf-8")) > MAX_STATE_BYTES:
            raise OSError("Remus data exceeds the keyring size limit.")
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
                contacts.append({"name": name, "key": key})
            self._save_state(state)

    def history(self, peer):
        if not isinstance(peer, str) or not re.fullmatch(r"[0-9a-f]{64}", peer):
            raise ValueError("Select a valid contact to load its conversation.")
        state = self._load_state()
        if state is None:
            raise ValueError("The identity is unavailable; message history cannot be loaded.")
        return [item.copy() for item in state["history"] if item["peer"] == peer]

    def add_message(self, peer, sent, text, timestamp=None):
        if not isinstance(peer, str) or not re.fullmatch(r"[0-9a-f]{64}", peer):
            raise ValueError("Message history requires a valid contact identity.")
        if type(sent) is not bool or not isinstance(text, str) or not text:
            raise ValueError("Message history received an invalid message.")
        if len(text.encode("utf-8")) > MAX_MESSAGE_BYTES:
            raise ValueError("Message exceeds the 4096-byte history limit.")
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
        entry = {"peer": peer, "sent": sent, "text": text, "timestamp": timestamp}
        if delivery_id is not None:
            entry.update({"delivery_id": delivery_id, "delivery": "queued"})
        state["history"].append(entry)
        while (len(state["history"]) > MAX_HISTORY_MESSAGES
               or len(json.dumps(state["history"], ensure_ascii=True).encode("utf-8"))
               > MAX_HISTORY_BYTES):
            state["history"].pop(0)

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
        encode_message_payload(outgoing["id"], outgoing["created"], text, OFFLINE_MESSAGE_TYPE)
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
            self._validate_message_queue(state, contacts)
            self._append_history(state, peer, True, text, max(1, outgoing["created"] // 1000),
                                 outgoing["id"])
            self._save_state(state)
            return expired

    def accept_queued_message(self, peer, item_id, text, timestamp, receipt):
        now = int(time.time() * 1000)
        encode_message_payload(item_id, timestamp, text, OFFLINE_MESSAGE_TYPE)
        if timestamp > now + SOCIAL_CLOCK_SKEW_MS or timestamp <= now - MESSAGE_RETENTION_MS:
            raise ValueError("The queued message is expired or has an invalid timestamp.")
        if (receipt["recipient"] != peer or receipt["kind"] != "receipt"
                or receipt["reference"] != item_id):
            raise ValueError("Invalid message receipt.")
        with self._locked():
            state = self._load_state()
            if state is None:
                raise ValueError("The identity is unavailable; the message was not saved.")
            contacts = {contact["key"] for contact in state["contacts"]}
            self._prune_message_queue(state, now)
            duplicate = any(item["peer"] == peer and item["id"] == item_id
                            for item in state["received_messages"])
            if not duplicate:
                state["received_messages"].append({"peer": peer, "id": item_id, "created": now})
                self._append_history(state, peer, False, text, max(1, timestamp // 1000))
            if not any(item["recipient"] == peer and item["kind"] == "receipt"
                       and item["reference"] == item_id for item in state["message_outbox"]):
                state["message_outbox"].append(dict(receipt))
            self._validate_message_queue(state, contacts)
            self._save_state(state)
            return not duplicate

    def pending_messages(self, recipient):
        if not isinstance(recipient, str) or not re.fullmatch(r"[0-9a-f]{64}", recipient):
            raise ValueError("Select a saved contact to deliver messages.")
        with self._locked():
            state = self._load_state()
            if state is None:
                raise ValueError("The identity is unavailable; queued messages cannot be loaded.")
            previous = (len(state["message_outbox"]), len(state["received_messages"]))
            expired = self._prune_message_queue(state, int(time.time() * 1000), prune_messages=True)
            if previous != (len(state["message_outbox"]), len(state["received_messages"])):
                self._save_state(state)
            return ([dict(item) for item in state["message_outbox"] if item["recipient"] == recipient],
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

    @staticmethod
    def _prune_social(posts, now):
        earliest = now - SOCIAL_RETENTION_MS
        latest = now + SOCIAL_CLOCK_SKEW_MS
        return [post for post in posts
                if earliest < post["timestamp"] <= latest][-MAX_HISTORY_MESSAGES:]

    def social_feed(self, now=None):
        if now is None:
            now = int(time.time() * 1000)
        if type(now) is not int or now <= 0:
            raise ValueError("The social feed clock is invalid.")
        with self._locked():
            state = self._load_state()
            if state is None:
                raise ValueError("The identity is unavailable; the social feed cannot be loaded.")
            posts = self._prune_social(state["social_posts"], now)
            if posts != state["social_posts"]:
                state["social_posts"] = posts
                self._save_state(state)
            return [post.copy() for post in sorted(posts, key=lambda item: item["timestamp"])]

    def add_social(self, author, text, timestamp=None, now=None):
        if not isinstance(author, str) or not re.fullmatch(r"[0-9a-f]{64}", author):
            raise ValueError("Social posts require a valid contact identity.")
        if (not IdentityStore._valid_social_text(text) or not text.strip()
                or len(text.encode("utf-8")) > MAX_SOCIAL_TEXT_BYTES):
            raise ValueError("Enter a nonempty social post of at most 4000 printable UTF-8 bytes.")
        if timestamp is None:
            timestamp = int(time.time() * 1000)
        if now is None:
            now = int(time.time() * 1000)
        if type(timestamp) is not int or type(now) is not int or now <= 0:
            raise ValueError("The social post timestamp is invalid.")
        if timestamp <= now - SOCIAL_RETENTION_MS or timestamp > now + SOCIAL_CLOCK_SKEW_MS:
            raise ValueError("The social post is expired or has an invalid future timestamp.")
        with self._locked():
            state = self._load_state()
            if state is None:
                raise ValueError("The identity is unavailable; the social post was not saved.")
            posts = self._prune_social(state["social_posts"], now)
            new_post = {"author": author, "text": text, "timestamp": timestamp}
            if new_post not in posts:
                posts.append(new_post)
            while (len(posts) > MAX_HISTORY_MESSAGES
                   or len(json.dumps(posts, ensure_ascii=True).encode("utf-8")) > MAX_HISTORY_BYTES):
                posts.pop(0)
            state["social_posts"] = posts
            self._save_state(state)

    def publish_social(self, author, text, timestamp, outgoing):
        if not isinstance(author, str) or not re.fullmatch(r"[0-9a-f]{64}", author):
            raise ValueError("Social posts require a valid identity.")
        if (not IdentityStore._valid_social_text(text) or not text.strip()
                or len(text.encode("utf-8")) > MAX_SOCIAL_TEXT_BYTES):
            raise ValueError("Enter a nonempty social post of at most 4000 printable UTF-8 bytes.")
        now = int(time.time() * 1000)
        if (type(timestamp) is not int or now <= 0 or timestamp <= now - SOCIAL_RETENTION_MS
                or timestamp > now + SOCIAL_CLOCK_SKEW_MS):
            raise ValueError("The social post timestamp is invalid or expired.")
        if not isinstance(outgoing, list) or not outgoing or len(outgoing) > MAX_HISTORY_MESSAGES:
            raise ValueError("Add at least one saved contact before posting.")
        with self._locked():
            state = self._load_state()
            if state is None:
                raise ValueError("The identity is unavailable; the social post was not saved.")
            contacts = {contact["key"] for contact in state["contacts"]}
            seen = {(item["recipient"], item["id"]) for item in state["outbox"]}
            for item in outgoing:
                if (not isinstance(item, dict)
                        or set(item) != {"id", "recipient", "created", "ciphertext"}
                        or not isinstance(item["id"], str)
                        or not re.fullmatch(r"[0-9a-f]{32}", item["id"])
                        or not isinstance(item["recipient"], str)
                        or item["recipient"] not in contacts
                        or item["recipient"] == author
                        or type(item["created"]) is not int
                        or item["created"] != timestamp
                        or not isinstance(item["ciphertext"], str)):
                    raise ValueError("The social delivery snapshot is invalid.")
                try:
                    ciphertext = base64.b64decode(item["ciphertext"], validate=True)
                except (ValueError, base64.binascii.Error) as error:
                    raise ValueError("The social delivery ciphertext is invalid.") from error
                if (not 96 <= len(ciphertext) <= MAX_OFFLINE_CIPHERTEXT_BYTES
                        or base64.b64encode(ciphertext).decode("ascii") != item["ciphertext"]):
                    raise ValueError("The social delivery ciphertext is invalid.")
                marker = (item["recipient"], item["id"])
                if marker in seen:
                    raise ValueError("The social delivery snapshot contains duplicates.")
                seen.add(marker)
            posts = self._prune_social(state["social_posts"], now)
            post = {"author": author, "text": text, "timestamp": timestamp}
            if post not in posts:
                posts.append(post)
            while (len(posts) > MAX_HISTORY_MESSAGES
                   or len(json.dumps(posts, ensure_ascii=True).encode("utf-8")) > MAX_HISTORY_BYTES):
                posts.pop(0)
            state["social_posts"] = posts
            state["outbox"] = [
                item for item in state["outbox"]
                if item["created"] > now - SOCIAL_RETENTION_MS]
            state["outbox"].extend(dict(item) for item in outgoing)
            if len(state["outbox"]) > MAX_OUTBOX_ENTRIES:
                raise OSError("The social outbox is full; queued posts were not changed.")
            if len(json.dumps(state["outbox"], ensure_ascii=True).encode("utf-8")) > MAX_OUTBOX_BYTES:
                raise OSError("The social outbox is full; queued posts were not changed.")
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
            contacts = {contact["key"] for contact in state["contacts"]}
            retained = [
                item for item in state["outbox"]
                if item["recipient"] in contacts and item["created"] > now - SOCIAL_RETENTION_MS]
            if retained != state["outbox"]:
                state["outbox"] = retained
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


class RemusWindow(Gtk.Window):
    def __init__(self, store=None, transport="tabula-remus-transport"):
        super().__init__(title="Remus")
        self.store = store if store is not None else IdentityStore()
        self.transport = transport
        self.process = None
        self.relay_bridge = None
        self.connected = False
        self.delivery_ready = False
        self.sent_delivery_ids = set()
        self.delivery_retry_source = None
        self.command_lock = threading.Lock()
        self.can_create = False
        self.reported_error = False
        self.listening_address = None
        self.active_peer = None
        self.connection_info = None
        self.voice_call = None
        self.active_call_id = None
        self.outgoing_call = False
        self.active_view = "contacts"
        self.contact_names = {}
        self.destroying = False
        self.set_default_size(420, 720)
        self.connect("destroy", self.on_destroy)
        icon = Path(__file__).resolve().with_name("remus-logo.png")
        if icon.is_file():
            try:
                self.set_icon_from_file(str(icon))
            except GLib.Error as error:
                print(f"Could not load Remus icon: {error}", file=sys.stderr)

        self.set_name("remus")
        style = Gtk.CssProvider()
        style.load_from_data(b"""
            #remus, #remus viewport, #remus textview text {
                background-color: #101114; color: #eceae4;
            }
            #remus button, #remus entry {
                background-image: none; background-color: #17191e; color: #eceae4;
                text-shadow: none; box-shadow: none; border: 1px solid #2e323b;
                min-height: 44px; padding: 0 8px;
            }
            #remus entry:focus { border-color: #d49a42; }
            #remus button:hover { background-color: #2e323b; }
            #remus button.primary { background-color: #d49a42; color: #101114; font-weight: bold; }
            #remus button:disabled { background-color: #17191e; color: #5a606d; }
            #remus .secondary, #remus button.settings { color: #a3a8b3; font-size: 12px; }
            #remus .title { font-weight: bold; }
            #remus button.settings, #remus button.tab {
                background-color: transparent; border: none; border-radius: 0;
                border-bottom: 3px solid transparent;
            }
            #remus button.tab { font-size: 23px; font-weight: bold; color: #a3a8b3; }
            #remus button.selected { color: #eceae4; border-bottom-color: #d49a42; }
        """)
        Gtk.StyleContext.add_provider_for_screen(
            self.get_screen(), style, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION)
        self.connect("destroy", lambda window: Gtk.StyleContext.remove_provider_for_screen(
            window.get_screen(), style))
        root = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8, margin=12)
        self.add(root)
        header = Gtk.Box(spacing=8)
        title = Gtk.Label(label="REMUS", xalign=0, hexpand=True)
        title.get_style_context().add_class("title")
        title.get_style_context().add_class("secondary")
        header.pack_start(title, True, True, 0)
        self.settings_button = Gtk.Button(label="Settings")
        self.settings_button.get_style_context().add_class("settings")
        header.pack_end(self.settings_button, False, False, 0)
        root.pack_start(header, False, False, 0)
        self.status = Gtk.Label(label="Loading identity…", xalign=0, wrap=True)
        self.status.get_style_context().add_class("secondary")
        root.pack_start(self.status, False, False, 0)
        notice = Gtk.Label(
            label=("Experimental text and seven-day contact feed. Verify identity codes in person. "
                   "Queued items are sent while connected. The relay can see connection metadata and contact "
                   "identities. Calls require an active connection and background delivery is unavailable. "
                   "Do not use for sensitive messages."),
            xalign=0, wrap=True)
        tabs = Gtk.ScrolledWindow()
        tabs.set_policy(Gtk.PolicyType.AUTOMATIC, Gtk.PolicyType.NEVER)
        views = Gtk.Box(spacing=4)
        tabs.add(views)
        root.pack_start(tabs, False, False, 0)
        self.contacts_button = Gtk.Button(label="contacts")
        self.chat_button = Gtk.Button(label="messages")
        self.calls_button = Gtk.Button(label="calls")
        self.feed_button = Gtk.Button(label="social")
        self.tabs = {"chat": self.chat_button, "calls": self.calls_button,
                     "contacts": self.contacts_button, "feed": self.feed_button,
                     "settings": self.settings_button}
        for view, button in self.tabs.items():
            button.connect("clicked", self.show_view, view)
            if view != "settings":
                button.get_style_context().add_class("tab")
                views.pack_start(button, False, False, 0)
        self.selected_contact = Gtk.Label(label="No contact selected", xalign=0,
                                          ellipsize=Pango.EllipsizeMode.END)
        self.selected_contact.get_style_context().add_class("secondary")
        root.pack_start(self.selected_contact, False, False, 0)
        self.view_stack = Gtk.Stack(vexpand=True)
        root.pack_start(self.view_stack, True, True, 0)
        self.contacts_panel = self._page(self.view_stack, "contacts")
        self.chat_panel = self._page(self.view_stack, "chat")
        self.calls_panel = self._page(self.view_stack, "calls")
        self.feed_panel = self._page(self.view_stack, "feed")
        self.settings_panel = self._page(self.view_stack, "settings")
        self.settings_panel.pack_start(notice, False, False, 0)

        self.contacts_panel.pack_start(Gtk.Label(label="Your identity code", xalign=0),
                                       False, False, 0)
        self.identity = Gtk.Entry(editable=False)
        self.contacts_panel.pack_start(self.identity, False, False, 0)
        sharing = Gtk.Box(spacing=8)
        self.copy_identity_button = Gtk.Button(label="COPY KEY")
        self.share_identity_button = Gtk.Button(label="SHOW QR")
        self.copy_identity_button.connect("clicked", self.copy_identity)
        self.share_identity_button.connect("clicked", self.show_identity_qr)
        sharing.pack_start(self.copy_identity_button, True, True, 0)
        sharing.pack_start(self.share_identity_button, True, True, 0)
        self.contacts_panel.pack_start(sharing, False, False, 0)
        self.create_button = Gtk.Button(label="CREATE IDENTITY")
        self.create_button.connect("clicked", self.create_identity)
        self.contacts_panel.pack_start(self.create_button, False, False, 0)
        self.retry_button = Gtk.Button(label="Retry identity lookup", no_show_all=True)
        self.retry_button.connect("clicked", lambda _button: self.refresh_identity())
        self.contacts_panel.pack_start(self.retry_button, False, False, 0)
        saved = Gtk.Box(spacing=8)
        self.saved_contacts = Gtk.ComboBoxText(hexpand=True)
        self.saved_contacts.get_cells()[0].set_property("ellipsize", Pango.EllipsizeMode.END)
        self.saved_contacts.connect("changed", self.select_contact)
        self.remove_button = Gtk.Button(label="REMOVE")
        self.remove_button.connect("clicked", self.remove_contact)
        saved.pack_start(self.saved_contacts, True, True, 0)
        saved.pack_start(self.remove_button, False, False, 0)
        self.contacts_panel.pack_start(saved, False, False, 0)
        contact = Gtk.Box(spacing=8)
        self.contact_name = Gtk.Entry(placeholder_text="Contact name", hexpand=True)
        self.save_button = Gtk.Button(label="SAVE")
        self.save_button.connect("clicked", self.save_contact)
        contact.pack_start(self.contact_name, True, True, 0)
        contact.pack_start(self.save_button, False, False, 0)
        self.contacts_panel.pack_start(contact, False, False, 0)
        self.peer = Gtk.Entry(placeholder_text="Verified contact identity code")
        self.contacts_panel.pack_start(self.peer, False, False, 0)
        self.address = Gtk.Entry(placeholder_text="IPv4 address:port")
        self.settings_panel.pack_start(self.address, False, False, 0)
        self.settings_panel.pack_start(Gtk.Label(
            label="Listen on your local address, or connect to your contact's address.",
            xalign=0, wrap=True), False, False, 0)
        actions = Gtk.Box(spacing=8)
        self.listen_button = Gtk.Button(label="LISTEN")
        self.connect_button = Gtk.Button(label="CONNECT")
        self.disconnect_button = Gtk.Button(label="END", sensitive=False)
        self.listen_button.connect("clicked", self.start_session, "listen")
        self.connect_button.connect("clicked", self.start_session, "connect")
        self.disconnect_button.connect("clicked", self.disconnect)
        for button in (self.listen_button, self.connect_button, self.disconnect_button):
            actions.pack_start(button, True, True, 0)
        self.settings_panel.pack_start(actions, False, False, 0)
        call_actions = Gtk.Box(spacing=8)
        self.call_button = Gtk.Button(label="CALL", sensitive=False)
        self.hangup_button = Gtk.Button(label="HANG UP", sensitive=False)
        self.mute_button = Gtk.ToggleButton(label="MUTE", sensitive=False)
        self.call_button.connect("clicked", self.start_call)
        self.hangup_button.connect("clicked", self.hangup)
        self.mute_button.connect("toggled", self.toggle_mute)
        for button in (self.call_button, self.hangup_button, self.mute_button):
            call_actions.pack_start(button, True, True, 0)
        self.calls_panel.pack_start(call_actions, False, False, 0)
        relay = Gtk.Box(spacing=8)
        self.relay_address = Gtk.Entry(
            text="relay.tabulaconnect.com:41415", placeholder_text="Relay host:port", hexpand=True)
        self.relay_button = Gtk.Button(label="RELAY")
        self.relay_button.connect("clicked", self.start_session, "relay")
        relay.pack_start(self.relay_address, True, True, 0)
        relay.pack_start(self.relay_button, False, False, 0)
        self.settings_panel.pack_start(relay, False, False, 0)
        self.turn_address = Gtk.Entry(
            text="146.190.70.31", placeholder_text="TURN IPv4 address")
        self.settings_panel.pack_start(self.turn_address, False, False, 0)
        scroll = Gtk.ScrolledWindow(vexpand=True)
        self.messages = Gtk.TextView(editable=False, cursor_visible=False, wrap_mode=Gtk.WrapMode.WORD_CHAR)
        scroll.add(self.messages)
        self.chat_panel.pack_start(scroll, True, True, 0)
        composer = Gtk.Box(spacing=8)
        self.message = Gtk.Entry(placeholder_text="Message", hexpand=True, sensitive=False, width_chars=6)
        self.send_button = Gtk.Button(label="SEND", sensitive=False)
        self.queue_button = Gtk.Button(label="QUEUE", sensitive=False)
        self.message.connect("activate", self.send_message)
        self.send_button.connect("clicked", self.send_message)
        self.queue_button.connect("clicked", self.queue_message)
        composer.pack_start(self.message, True, True, 0)
        composer.pack_start(self.send_button, False, False, 0)
        composer.pack_start(self.queue_button, False, False, 0)
        self.chat_panel.pack_start(composer, False, False, 0)
        feed_scroll = Gtk.ScrolledWindow(vexpand=True)
        self.feed_text = Gtk.TextView(editable=False, cursor_visible=False, wrap_mode=Gtk.WrapMode.WORD_CHAR)
        feed_scroll.add(self.feed_text)
        self.feed_panel.pack_start(feed_scroll, True, True, 0)
        post_composer = Gtk.Box(spacing=8)
        self.post_entry = Gtk.Entry(placeholder_text="Share with saved contacts", hexpand=True)
        self.post_button = Gtk.Button(label="POST")
        self.post_entry.connect("activate", self.post_social)
        self.post_button.connect("clicked", self.post_social)
        post_composer.pack_start(self.post_entry, True, True, 0)
        post_composer.pack_start(self.post_button, False, False, 0)
        self.feed_panel.pack_start(post_composer, False, False, 0)
        for button in (self.create_button, self.retry_button, self.save_button,
                       self.send_button, self.call_button, self.post_button):
            button.get_style_context().add_class("primary")
        self.create_button.set_no_show_all(True)
        self.set_session_controls(False)
        self.show_view(self.contacts_button, "contacts")
        self.refresh_identity()

    @staticmethod
    def _page(stack, name):
        page_scroll = Gtk.ScrolledWindow(hexpand=True, vexpand=True)
        page_scroll.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)
        page = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6, margin=4)
        page_scroll.add(page)
        stack.add_named(page_scroll, name)
        return page

    def refresh_identity(self, create=False):
        self.status.set_text("Saving identity…" if create else "Loading identity…")
        self.retry_button.hide()
        self.create_button.hide()
        self.view_stack.set_sensitive(False)
        threading.Thread(target=self.load_identity, args=(create,), daemon=True).start()

    def load_identity(self, create):
        try:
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

    def identity_loaded(self, public_key, contacts, error):
        if self.destroying:
            return
        self.view_stack.set_sensitive(True)
        self.identity.set_text(public_key)
        self.can_create = not error and not public_key
        self.create_button.set_visible(self.can_create)
        self.retry_button.set_visible(bool(error))
        self.populate_contacts(contacts, "")
        if error:
            self.status.set_text(error)
        elif public_key:
            self.status.set_text("Verify identity codes in person before connecting.")
            if self.active_view == "feed":
                self.refresh_feed()
        else:
            self.status.set_text("No identity found. Create one to begin.")

    def create_identity(self, _button):
        dialog = Gtk.MessageDialog(
            transient_for=self, modal=True, message_type=Gtk.MessageType.QUESTION,
            buttons=Gtk.ButtonsType.OK_CANCEL, text="Create a new identity?")
        dialog.format_secondary_text(
            "Keep your system keyring available. If an old identity is missing, creating a new one "
            "will not restore your previous contacts.")
        dialog.connect("response", self.confirm_create)
        dialog.show_all()

    def confirm_create(self, dialog, response):
        dialog.destroy()
        if response == Gtk.ResponseType.OK:
            self.refresh_identity(create=True)

    def copy_identity(self, _button):
        key = self.identity.get_text()
        if not key:
            self.status.set_text("Create an identity before sharing it.")
            return
        clipboard = Gtk.Clipboard.get_default(self.get_display())
        clipboard.set_text(shared_key_payload(key), -1)
        clipboard.store()
        self.status.set_text("Remus public-key payload copied.")

    def show_identity_qr(self, _button):
        try:
            payload = shared_key_payload(self.identity.get_text())
            image = Gtk.Image.new_from_pixbuf(render_qr_pixbuf(payload))
            image.set_tooltip_text(payload)
            code = Gtk.Entry(text=payload, editable=False)
            content = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8, margin=8)
            content.pack_start(image, False, False, 0)
            content.pack_start(code, False, False, 0)
            dialog = Gtk.Dialog(
                title="Share Remus identity", transient_for=self, modal=True,
                destroy_with_parent=True)
            dialog.get_content_area().add(content)
            dialog.add_button("COPY", Gtk.ResponseType.APPLY)
            dialog.add_button("CLOSE", Gtk.ResponseType.CLOSE)
            while True:
                dialog.show_all()
                if dialog.run() != Gtk.ResponseType.APPLY:
                    break
                self.copy_identity(None)
            dialog.destroy()
        except (OSError, ValueError) as error:
            self.status.set_text("Could not share public key: " + str(error))

    def refresh_contacts(self, selected=""):
        self.populate_contacts(self.store.contacts(), selected)

    def populate_contacts(self, contacts, selected):
        self.contact_names = {contact["key"]: contact["name"] for contact in contacts}
        self.saved_contacts.remove_all()
        self.saved_contacts.append("", "Choose a saved contact")
        for contact in contacts:
            self.saved_contacts.append(contact["key"], contact["name"])
        self.saved_contacts.set_active_id(selected)
        self.set_session_controls(self.process is not None)

    def show_view(self, _button, view):
        self.active_view = view
        for name, button in self.tabs.items():
            context = button.get_style_context()
            if name == view:
                context.add_class("selected")
            else:
                context.remove_class("selected")
        self.view_stack.set_visible_child_name(view)
        if view == "feed" and self.view_stack.get_sensitive():
            self.refresh_feed()

    def refresh_feed(self):
        try:
            posts = self.store.social_feed()
            lines = []
            for post in posts:
                author = "You" if post["author"] == self.identity.get_text() else self.contact_names.get(
                    post["author"], "Former contact")
                created = datetime.fromtimestamp(post["timestamp"] / 1000).strftime("%b %d %H:%M")
                lines.append(f"{author} · {created}\n{post['text']}\n")
            text = "\n".join(lines) if lines else "No posts from your contacts in the last seven days."
            self.feed_text.get_buffer().set_text(text)
            self.status.set_text("Feed shows saved posts from you and saved contacts. Posts expire after seven days.")
        except (GLib.Error, OSError, ValueError, OverflowError) as error:
            self.status.set_text("Could not load social feed: " + str(error))

    def post_social(self, _button):
        text = self.post_entry.get_text().strip()
        timestamp = int(time.time() * 1000)
        try:
            recipients = list(self.contact_names)
            if not recipients:
                raise ValueError("Add at least one saved contact before posting.")
            outgoing = []
            for recipient in recipients:
                item_id = secrets.token_hex(16)
                payload = encode_social_payload(item_id, timestamp, text)
                sealed = self.run_transport_action(
                    "seal_offline", recipient_key=recipient, plaintext=payload.hex())
                ciphertext = bytes.fromhex(sealed["ciphertext"])
                outgoing.append({
                    "id": item_id,
                    "recipient": recipient,
                    "created": timestamp,
                    "ciphertext": base64.b64encode(ciphertext).decode("ascii"),
                })
            self.store.publish_social(self.identity.get_text(), text, timestamp, outgoing)
            self.post_entry.set_text("")
            self.refresh_feed()
            self.status.set_text(
                f"Post queued for {len(recipients)} saved contact(s); delivery starts on connection.")
            if self.connected and self.delivery_ready:
                self.send_pending_social()
        except (GLib.Error, OSError, ValueError, subprocess.SubprocessError) as error:
            self.status.set_text("Could not share social post: " + str(error))

    def run_transport_action(self, action, **fields):
        private = self.store.load()
        if private is None:
            raise ValueError("The identity is unavailable.")
        request = {"action": action, "private_key": private, **fields}
        result = subprocess.run(
            [self.transport], input=json.dumps(request) + "\n", text=True, capture_output=True,
            timeout=10, check=False)
        try:
            events = [json.loads(line) for line in result.stdout.splitlines()]
            event = next((item for item in reversed(events)
                          if item.get("event") != "identity"), {})
        except json.JSONDecodeError as error:
            raise OSError("The native transport returned an invalid response.") from error
        if result.returncode != 0 or event.get("event") not in ("offline_sealed", "offline_opened"):
            raise OSError(event.get("message", "The native transport could not process the social post."))
        return event

    def send_pending_social(self):
        peer = self.active_peer
        if not self.connected or not self.delivery_ready or peer not in self.contact_names:
            return
        try:
            for item in self.store.pending_social(peer)[:8]:
                if item["id"] in self.sent_delivery_ids:
                    continue
                self.write_command({
                    "action": "delivery_item", "id": item["id"], "ciphertext": item["ciphertext"]})
                self.sent_delivery_ids.add(item["id"])
        except (GLib.Error, OSError, ValueError) as error:
            self.status.set_text("Could not send queued feed posts: " + str(error))

    def retry_pending_social(self, process):
        if process is not self.process or not self.connected:
            self.delivery_retry_source = None
            return False
        self.sent_delivery_ids.clear()
        self.send_pending_social()
        self.send_pending_messages()
        return True

    def send_pending_messages(self):
        peer = self.active_peer
        if not self.connected or not self.delivery_ready or peer not in self.contact_names:
            return
        try:
            sent = 0
            items, expired = self.store.pending_messages(peer)
            if expired:
                self.show_history(peer)
                self.status.set_text(f"{expired} queued message(s) expired before delivery.")
            items = sorted(items, key=lambda item: item["kind"] != "receipt")
            for item in items:
                if item["id"] in self.sent_delivery_ids:
                    continue
                self.write_command({
                    "action": "delivery_item", "id": item["id"], "ciphertext": item["ciphertext"]})
                self.sent_delivery_ids.add(item["id"])
                sent += 1
                if sent == 8:
                    break
        except (GLib.Error, OSError, ValueError) as error:
            self.status.set_text("Could not send queued messages: " + str(error))

    def select_contact(self, selector):
        if self.destroying:
            return
        key = selector.get_active_id()
        self.selected_contact.set_text(self.contact_names.get(key, "No contact selected"))
        if key and key in self.contact_names:
            self.contact_name.set_text(self.contact_names[key])
            self.peer.set_text(key)
        if self.process is None:
            self.messages.get_buffer().set_text("")
            if key and key in self.contact_names:
                try:
                    self.show_history(key)
                except (GLib.Error, OSError, ValueError) as error:
                    self.status.set_text("Could not load message history: " + str(error))
            self.set_session_controls(False)

    def save_contact(self, _button):
        try:
            name = self.contact_name.get_text().strip()
            key = parse_shared_key(self.peer.get_text())
            if key and key == self.identity.get_text():
                raise ValueError("Your own identity cannot be saved as a contact.")
            self.store.save_contact(name, key)
            self.refresh_contacts(key)
            self.status.set_text("Contact saved. Verify their identity code before connecting.")
        except (GLib.Error, OSError, ValueError) as error:
            self.status.set_text("Could not save contact: " + str(error))

    def remove_contact(self, _button):
        key = self.saved_contacts.get_active_id()
        if not key:
            self.status.set_text("Select a saved contact to remove.")
            return
        dialog = Gtk.MessageDialog(
            transient_for=self, modal=True, message_type=Gtk.MessageType.QUESTION,
            buttons=Gtk.ButtonsType.OK_CANCEL,
            text="Remove contact " + self.contact_names[key] + "?")
        response = dialog.run()
        dialog.destroy()
        if response != Gtk.ResponseType.OK:
            return
        try:
            self.store.remove_contact(key)
            self.refresh_contacts()
            self.contact_name.set_text("")
            self.peer.set_text("")
            self.status.set_text("Contact removed.")
        except (GLib.Error, OSError, ValueError) as error:
            self.status.set_text("Could not remove contact: " + str(error))

    def start_session(self, _button, action):
        if self.process is not None:
            return
        try:
            private = self.store.load()
            if private is None:
                raise ValueError("Create an identity first.")
            peer = parse_shared_key(self.peer.get_text())
            address = self.address.get_text().strip()
            if action == "relay":
                relay_address = self.relay_address.get_text().strip()
                match = re.fullmatch(r"([A-Za-z0-9][A-Za-z0-9.-]{0,252}):([0-9]{1,5})", relay_address)
                if match is None or not 1 <= int(match.group(2)) <= 65535:
                    raise ValueError("Enter a valid relay host:port.")
                relay_host, relay_port = match.group(1), int(match.group(2))
                turn_address = self.turn_address.get_text().strip()
                if ipaddress.ip_address(turn_address).version != 4:
                    raise ValueError("Enter a TURN IPv4 address.")
            process = subprocess.Popen(
                [self.transport], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                stderr=subprocess.DEVNULL, text=True, bufsize=1)
            self.process = process
            self.listening_address = None
            self.reported_error = False
            self.delivery_ready = False
            self.sent_delivery_ids.clear()
            self.active_peer = peer
            self.connection_info = None
            self.show_history(peer)
            self.set_session_controls(True)
            threading.Thread(target=self.read_events, args=(process,), daemon=True).start()
            setup = {"action": action, "private_key": private, "peer_key": peer}
            if action == "relay":
                self.relay_bridge = RelayBridge(
                    relay_host, relay_port, lambda message: self.relay_failed(process, message))
                self.relay_bridge.start()
                setup["bridge_path"] = self.relay_bridge.path
                setup["turn_address"] = turn_address
            else:
                setup["address"] = address
            setup["call_signals"] = True
            self.write_command(setup)
            self.status.set_text("Starting relay connection…" if action == "relay"
                                 else "Starting direct connection…")
        except (GLib.Error, OSError, RuntimeError, ValueError) as error:
            self.reported_error = True
            self.status.set_text("Could not start connection: " + str(error))
            if self.relay_bridge is not None:
                self.relay_bridge.stop()
            if self.process is not None and self.process.poll() is None:
                self.stop_process()

    def relay_failed(self, process, message):
        if not self.destroying and process is self.process:
            self.reported_error = True
            self.status.set_text("Relay connection failed: " + message)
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

    def process_delivery_frame(self, process, peer, frame):
        try:
            if peer not in self.contact_names:
                raise ValueError("Ignored a queued post from an identity not saved as a contact.")
            if not isinstance(frame, str) or not frame.startswith("\0tabula-remus-delivery:1:"):
                raise ValueError("The contact sent an invalid social delivery frame.")
            body = frame[len("\0tabula-remus-delivery:1:"):]
            parts = body.split(":")
            if len(parts) == 2 and parts[0] == "ack" and re.fullmatch(r"[0-9a-f]{32}", parts[1]):
                acknowledged = self.store.acknowledge_social(peer, parts[1])
                acknowledged_receipt = self.store.acknowledge_message(peer, parts[1], "receipt")
                acknowledged = acknowledged or acknowledged_receipt
                GLib.idle_add(self.delivery_acknowledged, process, parts[1], acknowledged)
                return
            if (len(parts) != 3 or parts[0] != "item"
                    or not re.fullmatch(r"[0-9a-f]{32}", parts[1])):
                raise ValueError("The contact sent an invalid social delivery frame.")
            ciphertext = base64.b64decode(parts[2], validate=True)
            opened = self.run_transport_action(
                "open_offline", sender_key=peer, ciphertext=ciphertext.hex())
            plaintext = bytes.fromhex(opened["plaintext"])
            if len(plaintext) >= 5 and plaintext[4] in (
                    OFFLINE_MESSAGE_TYPE, OFFLINE_RECEIPT_TYPE, OFFLINE_READ_TYPE):
                kind, timestamp, content = decode_message_payload(plaintext, parts[1])
                now = int(time.time() * 1000)
                if timestamp > now + SOCIAL_CLOCK_SKEW_MS:
                    raise ValueError("The contact's message timestamp is invalid.")
                if kind in (OFFLINE_RECEIPT_TYPE, OFFLINE_READ_TYPE):
                    acknowledged = self.store.acknowledge_message(
                        peer, content, "read" if kind == OFFLINE_READ_TYPE else "message")
                    self.write_command_to(process, {"action": "delivery_ack", "id": parts[1]})
                    GLib.idle_add(self.delivery_acknowledged, process, content, acknowledged)
                    return
                receipt_id = secrets.token_hex(16)
                receipt_payload = encode_message_payload(
                    receipt_id, now, parts[1], OFFLINE_RECEIPT_TYPE)
                sealed = self.run_transport_action(
                    "seal_offline", recipient_key=peer, plaintext=receipt_payload.hex())
                receipt = {
                    "id": receipt_id, "recipient": peer, "created": now,
                    "ciphertext": base64.b64encode(bytes.fromhex(sealed["ciphertext"])).decode("ascii"),
                    "kind": "receipt", "reference": parts[1],
                }
                inserted = self.store.accept_queued_message(peer, parts[1], content, timestamp, receipt)
                GLib.idle_add(self.queued_message_received, process, peer, content, inserted)
                return
            timestamp, text = decode_social_payload(plaintext, parts[1])
            now = int(time.time() * 1000)
            if timestamp > now + SOCIAL_CLOCK_SKEW_MS:
                raise ValueError("The contact's social post timestamp is invalid.")
            expired = timestamp <= now - SOCIAL_RETENTION_MS
            if not expired:
                self.store.add_social(peer, text, timestamp, now)
            self.write_command_to(process, {"action": "delivery_ack", "id": parts[1]})
            GLib.idle_add(self.delivery_received, process, parts[1], expired)
        except (GLib.Error, OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
            GLib.idle_add(self.delivery_failed, process, str(error))

    def delivery_acknowledged(self, process, item_id, acknowledged):
        if self.destroying or process is not self.process:
            return False
        self.sent_delivery_ids.discard(item_id)
        if acknowledged:
            try:
                self.show_history(self.active_peer)
            except (GLib.Error, OSError, ValueError) as error:
                self.status.set_text("Could not load message history: " + str(error))
                return False
            self.status.set_text("A saved contact acknowledged a queued item.")
            self.send_pending_social()
            self.send_pending_messages()
        return False

    def queued_message_received(self, process, peer, text, inserted):
        if self.destroying or process is not self.process:
            return False
        if inserted and peer == self.active_peer:
            self.append_message("Contact", text)
        self.status.set_text("Queued message saved." if inserted else "Duplicate message acknowledged.")
        self.send_pending_messages()
        return False

    def delivery_received(self, process, item_id, expired):
        if self.destroying or process is not self.process:
            return False
        if expired:
            self.status.set_text("An expired feed post was discarded and acknowledged.")
        else:
            self.refresh_feed()
            self.status.set_text("A queued feed post was saved from the connected contact.")
        return False

    def delivery_failed(self, process, message):
        if not self.destroying and process is self.process:
            self.status.set_text("Could not process queued feed post: " + message)
        return False

    def read_events(self, process):
        try:
            with process.stdout:
                for line in process.stdout:
                    event = json.loads(line)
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

    def handle_event(self, process, event):
        if self.destroying or process is not self.process:
            return False
        kind = event.get("event")
        if kind == "listening":
            self.listening_address = event["address"]
            self.status.set_text("Listening on " + self.listening_address)
        elif kind == "connecting":
            self.status.set_text("Connecting…")
        elif kind == "connected":
            self.connected = True
            self.connection_info = event.get("connection")
            self.message.set_sensitive(True)
            self.send_button.set_sensitive(True)
            self.set_session_controls(True)
            self.status.set_text("Connected. Recent messages are stored in the system keyring.")
        elif kind == "call_signal":
            self.handle_call_signal(event)
        elif kind == "delivery_ready":
            self.delivery_ready = True
            self.send_pending_social()
            self.send_pending_messages()
            if self.delivery_retry_source is None:
                self.delivery_retry_source = GLib.timeout_add_seconds(
                    15, self.retry_pending_social, process)
        elif kind == "delivery_frame":
            threading.Thread(
                target=self.process_delivery_frame,
                args=(process, self.active_peer, event.get("frame")),
                daemon=True).start()
        elif kind in ("sent", "message"):
            self.append_message("You" if kind == "sent" else "Contact", event["text"], persist=True)
            if kind == "sent" and self.message.get_text() == event["text"]:
                self.message.set_text("")
        elif kind == "social_sent":
            self.status.set_text("Post delivered live to the connected contact.")
        elif kind == "social":
            if self.active_peer not in self.contact_names:
                self.status.set_text("Ignored a feed post from an identity not saved as a contact.")
            else:
                try:
                    self.store.add_social(
                        self.active_peer, event["text"], event["timestamp"])
                    self.refresh_feed()
                except (GLib.Error, OSError, ValueError, KeyError) as error:
                    self.status.set_text("Could not save contact's post: " + str(error))
        elif kind in ("error", "send_error", "disconnected"):
            self.reported_error = True
            if self.relay_bridge is not None and self.relay_bridge.error:
                self.status.set_text("Relay connection failed: " + self.relay_bridge.error)
            else:
                self.status.set_text(event.get("message", "Connection failed."))
        elif kind == "unsupported":
            self.status.set_text("The contact requested an unsupported feature: " + event["feature"])
        return False

    def append_message(self, author, text, persist=False):
        buffer = self.messages.get_buffer()
        buffer.insert(buffer.get_end_iter(), author + ": " + text + "\n")
        if persist and self.active_peer is not None:
            try:
                self.store.add_message(self.active_peer, author == "You", text)
            except (GLib.Error, OSError, ValueError) as error:
                self.status.set_text("Message displayed but history could not be saved: " + str(error))

    def show_history(self, peer):
        items = self.store.history(peer)
        self.messages.get_buffer().set_text("")
        for item in items:
            author = "You" if item["sent"] else "Contact"
            if item.get("delivery"):
                author += " (" + item["delivery"] + ")"
            self.append_message(author, item["text"])

    def send_message(self, _button):
        if not self.connected:
            if self.queue_button.get_sensitive():
                self.queue_message(_button)
            return
        try:
            self.write_command({"action": "send", "text": self.message.get_text()})
        except OSError as error:
            self.status.set_text("Could not send message: " + str(error))

    def start_call(self, _button):
        if not self.connected or self.voice_call is not None:
            return
        try:
            call_id = secrets.token_hex(16)
            call = self.create_voice_call(call_id, outgoing=True)
            self.voice_call = call
            self.active_call_id = call_id
            self.outgoing_call = True
            call.offer()
            self.set_call_controls()
            self.status.set_text("Calling…")
        except (CallFailure, GLib.Error, OSError, ValueError) as error:
            self.status.set_text("Could not start call: " + str(error))

    def create_voice_call(self, call_id, outgoing):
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
        call_id = event.get("id")
        kind = event.get("kind")
        payload = event.get("payload", "")
        try:
            if kind == "offer":
                if self.voice_call is not None or self.outgoing_call:
                    self.write_command({"action": "call_signal", "id": call_id,
                                        "kind": "decline", "payload": ""})
                    return
                dialog = Gtk.MessageDialog(
                    transient_for=self, modal=True, message_type=Gtk.MessageType.QUESTION,
                    buttons=Gtk.ButtonsType.YES_NO, text="Incoming voice call",
                    secondary_text="Answer the encrypted call?")
                response = dialog.run()
                dialog.destroy()
                if response != Gtk.ResponseType.YES:
                    self.write_command({"action": "call_signal", "id": call_id,
                                        "kind": "decline", "payload": ""})
                    return
                call = self.create_voice_call(call_id, outgoing=False)
                self.voice_call = call
                self.active_call_id = call_id
                self.outgoing_call = False
                call.answer(payload)
            elif call_id != self.active_call_id or self.voice_call is None:
                return
            elif kind == "answer":
                self.voice_call.receive_answer(payload)
                self.status.set_text("Connecting call audio…")
            elif kind in ("decline", "hangup"):
                self.end_call()
                self.status.set_text("Call ended." if kind == "hangup" else "Call declined.")
            self.set_call_controls()
        except (CallFailure, GLib.Error, OSError, ValueError) as error:
            self.call_failed(call_id, str(error))

    def send_call_signal(self, call_id, kind, sdp):
        try:
            self.write_command({"action": "call_signal", "id": call_id,
                                "kind": kind, "payload": sdp})
        except OSError as error:
            self.call_failed(call_id, str(error))

    def call_connected(self, call_id):
        if call_id == self.active_call_id and self.voice_call is not None:
            self.status.set_text("Call connected.")

    def call_failed(self, call_id, message):
        if call_id == self.active_call_id or self.active_call_id is None:
            try:
                if self.process is not None and call_id is not None:
                    self.write_command({"action": "call_signal", "id": call_id,
                                        "kind": "hangup", "payload": ""})
            except OSError:
                pass
            self.end_call()
            self.status.set_text("Call failed: " + message)

    def hangup(self, _button):
        if self.active_call_id is not None:
            try:
                self.write_command({"action": "call_signal", "id": self.active_call_id,
                                    "kind": "hangup", "payload": ""})
            except OSError:
                pass
        self.end_call()
        self.status.set_text("Call ended.")

    def end_call(self):
        if self.voice_call is not None:
            self.voice_call.close()
        self.voice_call = None
        self.active_call_id = None
        self.outgoing_call = False
        self.mute_button.set_active(False)
        self.set_call_controls()

    def toggle_mute(self, _button):
        if self.voice_call is not None:
            self.voice_call.set_muted(self.mute_button.get_active())

    def set_call_controls(self):
        self.call_button.set_sensitive(self.connected and self.voice_call is None)
        self.hangup_button.set_sensitive(self.voice_call is not None)
        self.mute_button.set_sensitive(self.voice_call is not None)

    def queue_message(self, _button):
        peer = self.active_peer if self.process is not None else self.saved_contacts.get_active_id()
        text = self.message.get_text()
        try:
            if peer not in self.contact_names:
                raise ValueError("Select a saved contact.")
            item_id = secrets.token_hex(16)
            now = int(time.time() * 1000)
            payload = encode_message_payload(item_id, now, text, OFFLINE_MESSAGE_TYPE)
            sealed = self.run_transport_action(
                "seal_offline", recipient_key=peer, plaintext=payload.hex())
            outgoing = {
                "id": item_id, "recipient": peer, "created": now,
                "ciphertext": base64.b64encode(bytes.fromhex(sealed["ciphertext"])).decode("ascii"),
                "kind": "message", "reference": "",
            }
            expired = self.store.queue_message(peer, text, outgoing)
            self.message.set_text("")
            try:
                self.show_history(peer)
            except (GLib.Error, OSError, ValueError) as error:
                self.status.set_text("Message queued but history could not be loaded: " + str(error))
                self.send_pending_messages()
                return
            if expired:
                self.status.set_text(f"Message queued; {expired} older queued message(s) expired.")
            else:
                self.status.set_text("Message queued for up to 24 hours; connect to deliver it.")
            self.send_pending_messages()
        except (GLib.Error, OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
            self.status.set_text("Could not queue message: " + str(error))

    def disconnect(self, _button):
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

    def set_session_controls(self, active):
        available = not active and bool(self.identity.get_text())
        self.listen_button.set_sensitive(available)
        self.connect_button.set_sensitive(available)
        self.relay_button.set_sensitive(available)
        self.create_button.set_sensitive(not active and self.can_create)
        self.disconnect_button.set_sensitive(active)
        self.saved_contacts.set_sensitive(available and bool(self.contact_names))
        self.contact_name.set_sensitive(not active)
        self.save_button.set_sensitive(available)
        self.remove_button.set_sensitive(available and bool(self.saved_contacts.get_active_id()))
        self.peer.set_sensitive(not active)
        self.address.set_sensitive(not active)
        self.call_button.set_sensitive(self.connected and self.voice_call is None)
        self.relay_address.set_sensitive(not active)
        self.turn_address.set_sensitive(not active)
        selected = self.active_peer if active else self.saved_contacts.get_active_id()
        can_queue = bool(self.identity.get_text() and selected in self.contact_names)
        self.message.set_sensitive(self.connected or can_queue)
        self.queue_button.set_sensitive(can_queue)
        can_post = bool(self.identity.get_text() and self.contact_names)
        self.post_entry.set_sensitive(can_post)
        self.post_button.set_sensitive(can_post)
        self.copy_identity_button.set_sensitive(bool(self.identity.get_text()))
        self.share_identity_button.set_sensitive(bool(self.identity.get_text()))

    def session_ended(self, process, code):
        if self.destroying or process is not self.process:
            return False
        if self.relay_bridge is not None:
            self.relay_bridge.stop()
            self.relay_bridge = None
        self.process = None
        self.connected = False
        self.connection_info = None
        self.end_call()
        self.delivery_ready = False
        if self.delivery_retry_source is not None:
            GLib.source_remove(self.delivery_retry_source)
            self.delivery_retry_source = None
        self.sent_delivery_ids.clear()
        self.active_peer = None
        self.post_entry.set_sensitive(False)
        self.post_button.set_sensitive(False)
        self.message.set_sensitive(False)
        self.send_button.set_sensitive(False)
        self.set_session_controls(False)
        self.copy_identity_button.set_sensitive(bool(self.identity.get_text()))
        self.share_identity_button.set_sensitive(bool(self.identity.get_text()))
        if code == 0 and not self.reported_error:
            self.status.set_text("Disconnected.")
        elif code < 0 and not self.reported_error:
            self.status.set_text("Connection stopped.")
        elif not self.reported_error:
            self.status.set_text("Native transport stopped unexpectedly (exit " + str(code) + ").")
        return False

    def on_destroy(self, _window):
        self.destroying = True
        if self.delivery_retry_source is not None:
            GLib.source_remove(self.delivery_retry_source)
            self.delivery_retry_source = None
        if self.relay_bridge is not None:
            self.relay_bridge.stop(wait=True)
        if self.process is not None and self.process.poll() is None:
            self.stop_process()
        if Gtk.main_level():
            Gtk.main_quit()


def main():
    if sys.argv[1:] == ["--version"]:
        return subprocess.call(["tabula-remus-transport", "--version"])
    if len(sys.argv) != 1:
        print("usage: tabula-remus [--version]", file=sys.stderr)
        return 2
    window = RemusWindow()
    window.show_all()
    Gtk.main()
    return 0


if __name__ == "__main__":
    sys.exit(main())
