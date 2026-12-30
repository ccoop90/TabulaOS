#!/bin/sh
# Builds the kernel that TabulaOS runs on the OnePlus 12, on an x86-64 Linux PC.
#
#   sh os/oneplus12/build-kernel.sh KERNEL_SOURCES NEW_OUTPUT [--configure-only] [MAKE_TARGET...]
#
# KERNEL_SOURCES is the phone's LineageOS kernel at the revision that prepare-port.py names;
# "fetch-sources.py BUILD_ROOT" puts it in BUILD_ROOT/sources/kernel, with the device trees
# beside it. NEW_OUTPUT must not exist yet: everything is written there, nothing into the
# sources. Without targets it builds "Image modules"; add "dtbs" for the device trees.
#
# The configuration is that of the phone's LineageOS kernel (gki_defconfig and the two
# pineapple fragments) with diagnostic-kernel.config on top. Those changes only add functions,
# so the driver modules that LineageOS ships for the phone still load.
#
# Needed in PATH, besides make, a host C compiler, bc, perl and python3:
#   - Android clang r563880c (clang 21.0.0) with its ld.lld and llvm tools, the compiler of
#     the phone's own kernel;
#   - pahole 1.25, which writes the type records that the prebuilt modules are checked against;
#   - flex, bison and m4.
# The host programs of the build also need the headers of libelf and OpenSSL.
# Tools that are unpacked from packages and not installed are found with
# BISON_PKGDATADIR (bison's share/bison), M4, C_INCLUDE_PATH and LIBRARY_PATH (libelf).
set -eu

usage() {
    echo "usage: sh build-kernel.sh KERNEL_SOURCES NEW_OUTPUT [--configure-only] [MAKE_TARGET...]" >&2
    exit 2
}

[ $# -ge 2 ] || usage
HERE=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
SOURCES=$(CDPATH= cd -- "$1" && pwd)
OUTPUT=$2
shift 2
CONFIGURE_ONLY=
if [ "${1:-}" = --configure-only ]; then
    CONFIGURE_ONLY=1
    shift
fi
case "${1:-}" in -*) usage ;; esac
[ $# -gt 0 ] || set -- Image modules

if [ "$(uname -s)" != Linux ] || [ "$(uname -m)" != x86_64 ]; then
    echo "error: this is the recipe for an x86-64 Linux PC" >&2
    exit 1
fi
if [ ! -f "$SOURCES/arch/arm64/configs/vendor/oplus/pineapple_GKI.config" ]; then
    echo "error: not the phone's kernel sources: $SOURCES" >&2
    exit 1
fi
if [ -e "$OUTPUT" ]; then
    echo "error: output already exists: $OUTPUT" >&2
    exit 1
fi
for tool in make clang ld.lld llvm-nm llvm-objcopy flex bison m4 pahole bc perl python3; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "error: required tool '$tool' is missing" >&2
        exit 1
    fi
done
COMPILER=$(clang --version | head -n 1)
case "$COMPILER" in
    *"based on r563880c"*) ;;
    *)
        echo "error: clang is not Android clang r563880c: $COMPILER" >&2
        exit 1
        ;;
esac
if [ "$(pahole --version)" != v1.25 ]; then
    echo "error: pahole is not version 1.25: $(pahole --version)" >&2
    exit 1
fi

mkdir -p "$OUTPUT"
OUTPUT=$(CDPATH= cd -- "$OUTPUT" && pwd)
make_kernel() {
    make -C "$SOURCES" O="$OUTPUT" ARCH=arm64 LLVM=1 LLVM_IAS=1 \
        CONFIG_OPLUS_DEVICE_DTBS=y CONFIG_WAFFLE_DTB=y "$@"
}

make_kernel gki_defconfig
for fragment in "$SOURCES/arch/arm64/configs/vendor/pineapple_GKI.config" \
    "$SOURCES/arch/arm64/configs/vendor/oplus/pineapple_GKI.config" \
    "$HERE/diagnostic-kernel.config"; do
    "$SOURCES/scripts/kconfig/merge_config.sh" -m -O "$OUTPUT" "$OUTPUT/.config" "$fragment"
    make_kernel olddefconfig
done
# A setting that the configuration dropped would only show on the phone: as modules that do
# not load, or as a system that does not start.
for setting in CONFIG_MODVERSIONS=y CONFIG_DEBUG_INFO_BTF=y; do
    if ! grep -qx "$setting" "$OUTPUT/.config"; then
        echo "error: the configuration lacks $setting" >&2
        exit 1
    fi
done
tr -d '\r' < "$HERE/diagnostic-kernel.config" | while IFS= read -r setting; do
    case "$setting" in
        CONFIG_*=*)
            grep -qxF -- "$setting" "$OUTPUT/.config" && continue
            ;;
        "# CONFIG_"*" is not set")
            name=${setting#"# "}
            grep -q "^${name%" is not set"}=" "$OUTPUT/.config" || continue
            ;;
        *) continue ;;
    esac
    echo "error: the configuration does not follow: $setting" >&2
    exit 1
done
sha256sum "$OUTPUT/.config"
if [ -n "$CONFIGURE_ONLY" ]; then
    echo "Configured: $OUTPUT"
    exit 0
fi

make_kernel -j"$(nproc)" "$@"
echo "Kernel release: $(cat "$OUTPUT/include/config/kernel.release")"
if [ -f "$OUTPUT/arch/arm64/boot/Image" ]; then
    sha256sum "$OUTPUT/arch/arm64/boot/Image"
fi
echo "Built: $OUTPUT"
