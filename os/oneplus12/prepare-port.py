"""Read-only OnePlus 12 inventory; never roots, reboots, boots, or flashes."""

import argparse
import hashlib
import json
from pathlib import Path
import struct
import subprocess
import sys

SOURCE_REVISIONS = {
    "android_kernel_oneplus_sm8650": "311084c0cf6df5ff8f391532aae1f1b076ac2245",
    "android_kernel_oneplus_sm8650-devicetrees": "ac4deaf4f4e02fd17360be0acd6d5aa834736b5c",
    "android_kernel_oneplus_sm8650-modules": "ddaac3ea905c2bb9bea7452779d9f4653b78d4b6",
    "android_device_oneplus_sm8650-common": "e84caeb25a6fc45a458558a23c1927b1c3c03c8c",
    "android_device_oneplus_waffle": "bcaf432d36d97b2d42d131a34477966dd0f33b6d",
}
PROPERTIES = (
    "ro.product.model", "ro.board.platform", "ro.lineage.version",
    "sys.boot_completed", "ro.boot.slot_suffix", "ro.boot.prjname",
    "ro.boot.vbmeta.device_state", "ro.boot.flash.locked",
)


def adb_read(adb, *args):
    result = subprocess.run(
        [adb, *args], capture_output=True, text=True, timeout=30, check=True
    )
    return result.stdout.strip()


def device_inventory(adb):
    if adb_read(adb, "get-state") != "device":
        raise ValueError("An authorized, booted Android ADB connection is required.")
    properties = {key: adb_read(adb, "shell", "getprop", key) for key in PROPERTIES}
    if properties["ro.product.model"] != "CPH2583":
        raise ValueError("Expected the selected CPH2583 handset; refusing another target.")
    if properties["ro.board.platform"] != "pineapple":
        raise ValueError("Expected the SM8650 pineapple platform.")
    if properties["sys.boot_completed"] != "1":
        raise ValueError("Android has not completed boot; inventory is not a baseline.")
    if properties["ro.boot.prjname"] != "22877":
        raise ValueError("Project does not match the selected 22877 device tree.")
    missing = [key for key, value in properties.items() if not value]
    return {
        "properties": {key: value or None for key, value in properties.items()},
        "warnings": [
            f"{key} is unavailable to non-root ADB; do not infer bootloader state."
            for key in missing
        ],
        "kernel_release": adb_read(adb, "shell", "uname", "-r"),
        "machine": adb_read(adb, "shell", "uname", "-m"),
        # Only charge fields are retained, not the complete service dump.
        "battery": [
            line.strip() for line in adb_read(adb, "shell", "dumpsys", "battery").splitlines()
            if line.strip().split(":", 1)[0] in
            ("level", "scale", "status", "AC powered", "USB powered", "Wireless powered")
        ],
    }


def artifact(path, kind):
    path = Path(path)
    size = path.stat().st_size
    with path.open("rb") as stream:
        header = stream.read(64)
        if kind == "dt":
            if len(header) < 40 or struct.unpack(">I", header[:4])[0] != 0xD00DFEED:
                raise ValueError(f"Not a flattened device tree: {path}")
            if struct.unpack(">I", header[4:8])[0] != size:
                raise ValueError(f"Device-tree size mismatch: {path}")
        elif kind == "elf":
            if (len(header) < 64 or header[:6] != b"\x7fELF\x02\x01"
                    or struct.unpack("<H", header[18:20])[0] != 183):
                raise ValueError(f"Expected a little-endian ARM64 ELF: {path}")
        stream.seek(0)
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    return {"path": str(path.resolve()), "bytes": size, "sha256": digest}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--adb", default="adb")
    parser.add_argument("--dtb", type=Path)
    parser.add_argument("--dtbo", type=Path)
    parser.add_argument("--shell", type=Path)
    parser.add_argument("--output", type=Path, help="New JSON report; existing files are refused.")
    args = parser.parse_args()
    try:
        report = {
            "mode": "read-only preparation; not a boot authorization",
            "device": device_inventory(args.adb),
            "source_revisions": SOURCE_REVISIONS,
            "artifacts": {
                name: artifact(path, kind)
                for name, path, kind in
                (("reference_dtb", args.dtb, "dt"), ("reference_dtbo", args.dtbo, "dt"),
                 ("shell", args.shell, "elf"))
                if path is not None
            },
            "handset_boot_ready": False,
            "required_gates": [
                "Reconstruct pinned kernel, device trees and modules on an ARM64 build host.",
                "Reproduce board-id-0 techpack base merge and validate selected overlay dependencies.",
                "Compare DTB 2 / DTBO 23 selection (project 22877) against reference images.",
                "Validate matched kernel/module ABI, firmware and early USB/display/storage drivers.",
                "Package and inspect boot-v4/init_boot/vendor_boot split and bootconfig.",
                "Establish a reversible storage/boot plan preserving the working LineageOS baseline.",
                "Obtain separate approval before a handset boot experiment or partition write.",
            ],
        }
        text = json.dumps(report, indent=2) + "\n"
        if args.output:
            with args.output.open("x", encoding="utf-8") as stream:
                stream.write(text)
        else:
            print(text, end="")
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(f"Port preparation failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
