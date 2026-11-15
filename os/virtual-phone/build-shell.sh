#!/bin/sh
set -eu

ROOT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
SYSROOT=${1:?usage: build-shell.sh /path/to/ARM64-guest-sysroot}
SYSROOT=$(CDPATH= cd -- "$SYSROOT" && pwd)
LIB_DIR="$SYSROOT/usr/lib/aarch64-linux-gnu"
case "$SYSROOT" in
    *" "*|*","*)
        echo "error: sysroot path must not contain spaces or commas" >&2
        exit 1
        ;;
esac
for library in libX11.so libXcursor.so libasound.so libpulse.so libssl.so libcrypto.so libxkbcommon.so libwayland-client.so libwayland-egl.so; do
    if [ ! -f "$LIB_DIR/$library" ]; then
        echo "error: target library missing: $LIB_DIR/$library" >&2
        exit 1
    fi
done
if [ ! -d "$LIB_DIR/pulseaudio" ]; then
    echo "error: target PulseAudio runtime directory missing" >&2
    exit 1
fi
for library in lib/aarch64-linux-gnu/libc.so.6 lib/ld-linux-aarch64.so.1 usr/lib/aarch64-linux-gnu/libc_nonshared.a; do
    if [ ! -f "$SYSROOT/$library" ]; then
        echo "error: target C runtime missing: $SYSROOT/$library" >&2
        exit 1
    fi
done

export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUSTFLAGS="-L native=$LIB_DIR -C link-arg=--sysroot=$SYSROOT -C link-arg=-Wl,-rpath-link,$LIB_DIR -C link-arg=-Wl,-rpath-link,$LIB_DIR/pulseaudio"
sh "$ROOT_DIR/os/oneplus12/build-arm64.sh"
