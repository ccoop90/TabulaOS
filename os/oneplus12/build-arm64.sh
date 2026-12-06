#!/bin/sh
set -eu

ROOT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
TARGET=aarch64-unknown-linux-gnu
if [ "$(uname -s)" != Linux ] || [ "$(uname -m)" != aarch64 ]; then
    echo "error: build inside the ARM64 Linux environment" >&2
    exit 1
fi

if ! command -v cargo >/dev/null 2>&1; then
    echo "error: cargo is required" >&2
    exit 1
fi

if ! command -v rustup >/dev/null 2>&1; then
    echo "error: rustup is required to install the AArch64 Rust target" >&2
    exit 1
fi

if ! command -v cc >/dev/null 2>&1; then
    echo "error: install the native C compiler first" >&2
    exit 1
fi

if ! rustup target list --installed | grep -qx "$TARGET"; then
    echo "error: Rust target $TARGET is not installed" >&2
    echo "hint: rustup target add $TARGET" >&2
    exit 1
fi

cd "$ROOT_DIR"
CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=cc \
    MAKEPAD_PACKAGE_DIR=/usr/local/lib/mobile-os-shell/assets \
    cargo build --release --target "$TARGET" --bin mobile-os-shell

echo "Built: $ROOT_DIR/target/$TARGET/release/mobile-os-shell"
