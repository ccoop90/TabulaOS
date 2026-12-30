#!/usr/bin/env python3
"""Repack an unsigned Android boot-v4 diagnostic image without writing to a device."""

import argparse
import hashlib
import json
from pathlib import Path
import struct

ANDROID_MAGIC = b"ANDROID!"


def align(value, page):
    return (value + page - 1) // page * page


def header(path):
    data = path.read_bytes()
    if len(data) < 1584 or data[:8] != ANDROID_MAGIC:
        raise ValueError(f"Not an Android boot image: {path}")
    kernel, ramdisk = struct.unpack_from("<II", data, 8)
    header_size, header_version = struct.unpack_from("<I", data, 20)[0], struct.unpack_from("<I", data, 40)[0]
    if header_size != 1584 or header_version != 4:
        raise ValueError(f"Expected a boot-v4 1584-byte header: {path}")
    return data, kernel, ramdisk


def reference_layout(path):
    data, kernel, ramdisk = header(path)
    return {
        "kernel_bytes": kernel,
        "ramdisk_bytes": ramdisk,
        "has_embedded_dtb": data.find(b"\xd0\x0d\xfe\xed") >= 0,
        "android_boot_header_v4": data[40:44] == struct.pack("<I", 4),
    }


def repack(reference, payload, output, kind, page=4096):
    data, old_kernel, old_ramdisk = header(reference)
    if kind == "kernel":
        offset = page
        old_size = old_kernel
    elif kind == "ramdisk":
        offset = page
        old_size = old_ramdisk
    else:
        raise ValueError(f"Unsupported payload kind: {kind}")
    payload_data = payload.read_bytes()
    if not payload_data:
        raise ValueError(f"Empty {kind}: {payload}")
    if offset + align(old_size, page) > len(data):
        raise ValueError(f"Reference {kind} payload exceeds the image.")
    if offset + align(len(payload_data), page) > len(data):
        raise ValueError(f"{kind} payload does not fit in the reference partition image.")
    start = offset
    end = offset + align(old_size, page)
    data = bytearray(data)
    data[start:end] = b"\0" * (end - start)
    payload_end = start + align(len(payload_data), page)
    data[start:payload_end] = payload_data + b"\0" * (payload_end - start - len(payload_data))
    struct.pack_into("<I", data, 8 if kind == "kernel" else 12, len(payload_data))
    # The rest is the old signature. Its footer holds the old size, to which
    # "avbtool erase_footer" would cut a larger payload.
    del data[payload_end:]
    output.write_bytes(data)
    return {
        "kind": kind,
        "reference": str(reference),
        "payload": str(payload),
        "bytes": len(payload_data),
        "sha256": hashlib.sha256(payload_data).hexdigest(),
        "partition_image": str(output),
        "partition_sha256": hashlib.sha256(data).hexdigest(),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--boot", type=Path, required=True)
    parser.add_argument("--init-boot", type=Path, required=True)
    parser.add_argument("--kernel", type=Path, required=True)
    parser.add_argument("--ramdisk", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if args.output.exists():
        raise ValueError(f"Output must not already exist: {args.output}")
    args.output.mkdir(parents=True)
    boot = repack(args.boot, args.kernel, args.output / "boot.img", "kernel")
    init_boot = repack(
        args.init_boot, args.ramdisk, args.output / "init_boot.img", "ramdisk"
    )
    manifest = {
        "mode": "unsigned diagnostic candidate; do not flash or install",
        "format": "Android boot-v4",
        "reference_boot": reference_layout(args.boot),
        "reference_init_boot": reference_layout(args.init_boot),
        "boot": boot,
        "init_boot": init_boot,
    }
    (args.output / "candidate.json").write_text(
        json.dumps(manifest, indent=2) + "\n"
    )
    print(
        f"Created unsigned candidate in {args.output}; "
        "the handset remains unmodified."
    )


if __name__ == "__main__":
    main()
