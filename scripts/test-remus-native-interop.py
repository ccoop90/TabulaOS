#!/usr/bin/env python3
"""Exercise the native transport against an already-installed emulator test app."""
import argparse
import base64
import json
import queue
import re
import struct
import subprocess
import threading
import time

# What the transport reports about queued deliveries, whenever it happens.
PROGRESS = ("delivery_ready", "delivery_sent", "delivery_ack_sent")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--adb", required=True)
    parser.add_argument("--serial", required=True)
    parser.add_argument("--transport", required=True)
    args = parser.parse_args()
    if not re.fullmatch(r"emulator-[0-9]+", args.serial):
        parser.error("an isolated emulator serial is required")
    adb = [args.adb, "-s", args.serial]
    device = subprocess.run(adb + ["shell", "getprop", "ro.kernel.qemu"], text=True,
                            capture_output=True, check=True, timeout=10)
    if device.stdout.strip() != "1":
        raise RuntimeError("The target is not an Android emulator")

    alice = "03" + "00" * 31
    bob = "09" + "00" * 31
    post_id = "ab" * 16

    def transport(action, private_key, **fields):
        result = subprocess.run(
            [args.transport],
            input=json.dumps({"action": action, "private_key": private_key, **fields}) + "\n",
            text=True, capture_output=True, check=True, timeout=10)
        return json.loads(result.stdout.splitlines()[-1])

    bob_public = transport("identity", bob)["public_key"]
    native = subprocess.Popen([args.transport], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                              text=True, bufsize=1)
    events = queue.Queue()

    def read_output():
        with native.stdout:
            for line in native.stdout:
                events.put(json.loads(line))

    thread = threading.Thread(target=read_output, daemon=True)
    thread.start()

    def expect(name):
        deadline = time.monotonic() + 20
        while True:
            event = events.get(timeout=max(0.01, deadline - time.monotonic()))
            kind = event.get("event")
            if kind in PROGRESS:
                continue
            if kind == "delivery_frame":
                handle_delivery(event)
                continue
            if kind != name:
                raise RuntimeError(f"Expected {name}, received {event}")
            return event

    delivered = False
    acknowledged = False

    def handle_delivery(event):
        nonlocal delivered, acknowledged
        frame = event.get("frame", "")
        if frame == "\0tabula-remus-delivery:1:ack:" + post_id:
            acknowledged = True
            return
        parts = frame.split(":")
        if (len(parts) != 5 or parts[:3] != ["\0tabula-remus-delivery", "1", "item"]
                or not re.fullmatch(r"[0-9a-f]{32}", parts[3])):
            raise RuntimeError(f"Invalid queued delivery frame: {event}")
        ciphertext = base64.b64decode(parts[4], validate=True)
        opened = transport("open_offline", alice, sender_key=bob_public, ciphertext=ciphertext.hex())
        plaintext = bytes.fromhex(opened["plaintext"])
        if len(plaintext) < 31:
            raise RuntimeError("Queued Android post is truncated")
        magic, kind, item_id, timestamp, length = struct.unpack(">IB16sQH", plaintext[:31])
        text = plaintext[31:].decode("utf-8")
        if (magic != 0x524D5131 or kind != 6 or item_id.hex() != parts[3]
                or length != len(plaintext) - 31 or not timestamp
                or text != "Queued from Android contacts"):
            raise RuntimeError("Queued Android post did not match its authenticated payload")
        native.stdin.write(json.dumps({"action": "delivery_ack", "id": parts[3]}) + "\n")
        native.stdin.flush()
        delivered = True

    port = None
    instrumentation = None
    try:
        native.stdin.write(json.dumps({"action": "listen", "private_key": alice,
                                       "peer_key": bob_public, "address": "127.0.0.1:0"}) + "\n")
        native.stdin.flush()
        expect("identity")
        address = expect("listening")["address"]
        host_port = int(address.rsplit(":", 1)[1])
        reverse = subprocess.run(adb + ["reverse", "tcp:0", f"tcp:{host_port}"],
                                 capture_output=True, text=True, check=True, timeout=10)
        port = int(reverse.stdout.strip())
        instrumentation = subprocess.Popen(
            adb + ["shell", "am", "instrument", "-w", "-e", "native_interop_port", str(port),
                   "org.tabula.remus.test/org.tabula.remus.CallSmokeRunner"],
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        expect("connected")
        if expect("message").get("text") != "Hello from Android":
            raise RuntimeError("Unexpected Android message")
        native.stdin.write(json.dumps({"action": "send", "text": "Hello from Linux"}) + "\n")
        native.stdin.flush()
        expect("sent")
        text = b"Queued from Linux contacts"
        payload = struct.pack(">IB16sQH", 0x524D5131, 6, bytes.fromhex(post_id),
                              int(time.time() * 1000), len(text)) + text
        sealed = transport("seal_offline", alice, recipient_key=bob_public, plaintext=payload.hex())
        native.stdin.write(json.dumps({
            "action": "delivery_item", "id": post_id,
            "ciphertext": base64.b64encode(bytes.fromhex(sealed["ciphertext"])).decode()
        }) + "\n")
        native.stdin.flush()
        while not (delivered and acknowledged):
            event = events.get(timeout=20)
            if event.get("event") == "delivery_frame":
                handle_delivery(event)
            elif event.get("event") not in PROGRESS:
                raise RuntimeError(f"Unexpected social exchange event: {event}")
        output, error = instrumentation.communicate(timeout=30)
        if instrumentation.returncode != 0 or "result=PASS:" not in output:
            raise RuntimeError(f"Android interoperability failed: {output} {error}")
        print("PASS: native backend and Android exchanged live messages and authenticated queued social posts")
    finally:
        if instrumentation is not None and instrumentation.poll() is None:
            instrumentation.kill()
            instrumentation.wait()
        if native.poll() is None:
            native.terminate()
        native.wait(timeout=10)
        native.stdin.close()
        thread.join(timeout=10)
        if port is not None:
            subprocess.run(adb + ["reverse", "--remove", f"tcp:{port}"],
                           check=True, timeout=10)


if __name__ == "__main__":
    main()
