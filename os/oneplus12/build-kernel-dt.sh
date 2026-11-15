#!/bin/sh
set -eu
if [ "$(uname -s)" != Linux ] || [ "$(uname -m)" != aarch64 ]; then
    echo "error: build device trees on ARM64 Linux" >&2
    exit 1
fi
ROOT=${1:?usage: build-kernel-dt.sh BUILD_ROOT NEW_OUTPUT}
OUT=${2:?usage: build-kernel-dt.sh BUILD_ROOT NEW_OUTPUT}
ROOT=$(CDPATH= cd -- "$ROOT" && pwd)
KERNEL=$ROOT/sources/kernel
if [ -e "$OUT" ]; then
    echo "error: output already exists: $OUT" >&2
    exit 1
fi
for tool in make clang ld.lld bison flex; do
    command -v "$tool" >/dev/null 2>&1 || {
        echo "error: missing native build tool: $tool" >&2
        exit 1
    }
done
test "$(git -C "$KERNEL" rev-parse HEAD)" = 311084c0cf6df5ff8f391532aae1f1b076ac2245
test -z "$(git -C "$KERNEL" status --porcelain)"
mkdir -p "$OUT"
OUT=$(CDPATH= cd -- "$OUT" && pwd)
make_dt() {
    make -C "$KERNEL" O="$OUT" ARCH=arm64 LLVM=1 LLVM_IAS=1 \
        CONFIG_OPLUS_DEVICE_DTBS=y CONFIG_WAFFLE_DTB=y "$@"
}
make_dt gki_defconfig
for fragment in vendor/pineapple_GKI.config vendor/oplus/pineapple_GKI.config; do
    "$KERNEL/scripts/kconfig/merge_config.sh" -m -O "$OUT" \
        "$OUT/.config" "$KERNEL/arch/arm64/configs/$fragment"
    make_dt olddefconfig
done
make_dt -j1 dtbs
echo "Kbuild device-tree targets compiled: $OUT"
echo "This does not build or validate an ABI-matched kernel or phone boot image."
