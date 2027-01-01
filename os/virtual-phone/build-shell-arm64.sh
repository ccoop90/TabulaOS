#!/bin/bash
# Cross-compile the ARM64 shell on an x86_64 Linux host, linking against the
# provisioned ARM64 build root (see provision-build-root.sh) as the sysroot.
# The binary embeds the packaged asset path expected by build-image.sh.
# Also builds the program that the Remus client talks through, which
# crates/remus-native/install.sh takes: crates/remus-native/target/.
set -euo pipefail

sysroot=${MOBILE_OS_SYSROOT:-$HOME/mobile-os-build/rootfs}
source_dir=$(cd -- "$(dirname -- "$0")/../.." && pwd)

command -v aarch64-linux-gnu-gcc >/dev/null \
    || { echo 'error: install gcc-aarch64-linux-gnu' >&2; exit 1; }
[[ -d $sysroot/usr/lib/aarch64-linux-gnu ]] \
    || { echo "error: ARM64 sysroot missing: $sysroot (run provision-build-root.sh)" >&2; exit 1; }

export MAKEPAD_PACKAGE_DIR=/usr/local/lib/mobile-os-shell/assets
export PKG_CONFIG_ALLOW_CROSS=1
export PKG_CONFIG_SYSROOT_DIR=$sysroot
export PKG_CONFIG_LIBDIR=$sysroot/usr/lib/aarch64-linux-gnu/pkgconfig:$sysroot/usr/lib/pkgconfig:$sysroot/usr/share/pkgconfig
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUSTFLAGS="-C link-arg=--sysroot=$sysroot"
export CC_aarch64_unknown_linux_gnu=aarch64-linux-gnu-gcc
export CFLAGS_aarch64_unknown_linux_gnu="--sysroot=$sysroot"

cd "$source_dir"
cargo build --target aarch64-unknown-linux-gnu --bin mobile-os-shell "$@"
cargo build --target aarch64-unknown-linux-gnu --bin tabula-remus-transport \
    --manifest-path crates/remus-native/Cargo.toml "$@"
