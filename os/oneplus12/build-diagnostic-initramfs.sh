#!/bin/sh
set -eu

if [ "$(uname -s)" != Linux ]; then
    echo "error: build diagnostic initramfs on Linux" >&2
    exit 1
fi
case "$(uname -m)" in
    aarch64) compiler=${CC:-cc} ;;
    x86_64) compiler=${CC:-aarch64-linux-gnu-gcc} ;;
    *) echo "error: supported build hosts are ARM64 and x86_64 Linux" >&2; exit 1 ;;
esac
SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
if [ "$#" -lt 1 ] || [ "$#" -gt 2 ]; then
    echo "usage: sh build-diagnostic-initramfs.sh NEW_OUTPUT_DIRECTORY [--legacy-lz4]" >&2
    exit 1
fi
OUTPUT_DIR=$1
if [ -z "$OUTPUT_DIR" ]; then
    echo "error: output directory must not be empty" >&2
    exit 1
fi
case "${2-}" in
    "") LEGACY_LZ4=0 ;;
    --legacy-lz4) LEGACY_LZ4=1 ;;
    *) echo "error: unknown option '$2'" >&2; exit 1 ;;
esac
for tool in "$compiler" readelf cpio gzip sha256sum; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "error: required tool '$tool' is missing" >&2
        exit 1
    fi
done
if [ "$LEGACY_LZ4" -eq 1 ]; then
    for tool in lz4 cmp; do
        if ! command -v "$tool" >/dev/null 2>&1; then
            echo "error: required tool '$tool' is missing" >&2
            exit 1
        fi
    done
fi
if [ -e "$OUTPUT_DIR" ]; then
    echo "error: output already exists: $OUTPUT_DIR" >&2
    exit 1
fi
mkdir -p "$OUTPUT_DIR/root/dev" "$OUTPUT_DIR/root/proc" "$OUTPUT_DIR/root/sys"
OUTPUT_DIR=$(CDPATH= cd -- "$OUTPUT_DIR" && pwd)
"$compiler" -static -Os -Wall -Wextra -Werror \
    "$SCRIPT_DIR/diagnostic-init.c" -o "$OUTPUT_DIR/root/init"
if ! readelf -h "$OUTPUT_DIR/root/init" | grep -q 'Machine:.*AArch64'; then
    echo "error: diagnostic init must be an AArch64 executable" >&2
    exit 1
fi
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
if [ "$LEGACY_LZ4" -eq 1 ]; then
    lz4 -l -9 -c "$OUTPUT_DIR/initramfs.cpio" > "$OUTPUT_DIR/initramfs.cpio.lz4"
    lz4 -d -c "$OUTPUT_DIR/initramfs.cpio.lz4" > "$OUTPUT_DIR/initramfs.roundtrip.cpio"
    if ! cmp -s "$OUTPUT_DIR/initramfs.cpio" "$OUTPUT_DIR/initramfs.roundtrip.cpio"; then
        echo "error: legacy LZ4 initramfs roundtrip mismatch" >&2
        exit 1
    fi
    rm "$OUTPUT_DIR/initramfs.roundtrip.cpio"
fi
(
    cd "$OUTPUT_DIR"
    sha256sum root/init initramfs.cpio initramfs.cpio.gz > SHA256SUMS
    if [ "$LEGACY_LZ4" -eq 1 ]; then
        sha256sum initramfs.cpio.lz4 >> SHA256SUMS
    fi
)
echo "Built diagnostic initramfs: $OUTPUT_DIR"
echo "Not a phone boot image. No device tree, modules, USB ADB, or rootfs included."
