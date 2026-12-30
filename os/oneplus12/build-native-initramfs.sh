#!/bin/sh
set -eu

ROOT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
SOURCE="$ROOT_DIR/os/oneplus12/native-init.c"
OUT=${1:?usage: build-native-initramfs.sh NEW_OUTPUT}
if [ -e "$OUT" ]; then
    echo "error: output already exists: $OUT" >&2
    exit 1
fi
mkdir -p "$OUT/root"
"${CROSS_COMPILE:-aarch64-linux-gnu-}gcc" -static -s -O2 -Wall -Wextra \
    -o "$OUT/root/init" "$SOURCE"
mkdir -p "$OUT/root/dev" "$OUT/root/proc" "$OUT/root/sys" "$OUT/root/newroot" \
    "$OUT/root/sbin"
"${CROSS_COMPILE:-aarch64-linux-gnu-}gcc" -static -s -O2 -Wall -Wextra \
    -Wa,-I"$ROOT_DIR/os/oneplus12" -o "$OUT/root/sbin/tabula-splash" \
    "$ROOT_DIR/os/oneplus12/boot-splash.c" "$ROOT_DIR/os/oneplus12/boot-animation.c" \
    "$ROOT_DIR/os/oneplus12/display.c" -lm
# The panel's Iris display chip loads its firmware when the panel first starts.
# Those files are proprietary: copy them from the phone's own /odm/firmware.
if [ -n "${FIRMWARE_DIR:-}" ]; then
    mkdir -p "$OUT/root/lib/firmware"
    cp "$FIRMWARE_DIR"/*.fw "$OUT/root/lib/firmware/"
fi
if [ -n "${MODULES_OUT:-}" ]; then
    mkdir -p "$OUT/root/lib/modules"
    for name in \
        qcom-cpufreq-hw sched-walt minidump qcom_ipc_logging clk-qcom gdsc-regulator \
        debug-regulator proxy-consumer crm pinctrl-msm pinctrl-pineapple \
        qcom_hwspinlock smem qcom-scm socinfo buildvariant oplusboot \
        oplus_bsp_boot_projectinfo device_info debug_symbol mem_buf_dev \
        gh_dbl gh_msgq gh_mem_notifier gh_rm_drv gh_arm_drv qcom_dma_heaps \
        secure_buffer msm_dma_iommu_mapping hwkm tmecom-intf crypto-qti \
        ufshcd-crypto-qti phy-qcom-ufs phy-qcom-ufs-qmp-v4-pineapple ufs_qcom
    do
        module=$(find "$MODULES_OUT" -type f -name "$name.ko" -print -quit)
        if [ -z "$module" ]; then
            echo "error: UFS dependency is missing: $name" >&2
            exit 1
        fi
        install -m 0644 "$module" "$OUT/root/lib/modules/$name.ko"
    done
    if [ -n "${DISPLAY_COMPAT_MODULE:-}" ]; then
        install -m 0644 "$DISPLAY_COMPAT_MODULE" \
            "$OUT/root/lib/modules/tabula-display-compat.ko"
    fi
fi
# Not in one pipe with lz4, which would hide that cpio could not read a file.
(
    cd "$OUT/root"
    find . -print0 | sort -z | cpio --null -o --format=newc
) > "$OUT/initramfs.cpio"
lz4 -l -c "$OUT/initramfs.cpio" > "$OUT/initramfs.cpio.lz4"
rm "$OUT/initramfs.cpio"
sha256sum "$OUT/root/init" "$OUT/initramfs.cpio.lz4" > "$OUT/SHA256SUMS"
file "$OUT/root/init" "$OUT/initramfs.cpio.lz4"
echo "Built native initramfs: $OUT"
