#!/bin/sh
set -eu

if [ "$(uname -s)" != Linux ] || [ "$(uname -m)" != aarch64 ]; then
    echo "error: build diagnostic initramfs on ARM64 Linux" >&2
    exit 1
fi
SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
OUTPUT_DIR=${1:?usage: sh build-diagnostic-initramfs.sh NEW_OUTPUT_DIRECTORY}
for tool in cc readelf cpio gzip sha256sum; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "error: required tool '$tool' is missing" >&2
        exit 1
    fi
done
if [ -e "$OUTPUT_DIR" ]; then
    echo "error: output already exists: $OUTPUT_DIR" >&2
    exit 1
fi
mkdir -p "$OUTPUT_DIR/root/dev" "$OUTPUT_DIR/root/proc" "$OUTPUT_DIR/root/sys"
OUTPUT_DIR=$(CDPATH= cd -- "$OUTPUT_DIR" && pwd)
cc -static -Os -Wall -Wextra -Werror \
    "$SCRIPT_DIR/diagnostic-init.c" -o "$OUTPUT_DIR/root/init"
readelf -h "$OUTPUT_DIR/root/init" | grep -q 'Machine:.*AArch64'
if readelf -l "$OUTPUT_DIR/root/init" | grep -q INTERP; then
    echo "error: diagnostic init must not require a dynamic loader" >&2
    exit 1
fi
chmod 0755 "$OUTPUT_DIR/root/init"
(
    cd "$OUTPUT_DIR/root"
    printf '%s\n' . dev proc sys init |
        cpio --create --format=newc --owner=0:0 > "$OUTPUT_DIR/initramfs.cpio"
)
gzip -n -c "$OUTPUT_DIR/initramfs.cpio" > "$OUTPUT_DIR/initramfs.cpio.gz"
(
    cd "$OUTPUT_DIR"
    sha256sum root/init initramfs.cpio initramfs.cpio.gz > SHA256SUMS
)
echo "Built diagnostic initramfs: $OUTPUT_DIR"
echo "Not a phone boot image. No device tree, modules, USB ADB, or rootfs included."
