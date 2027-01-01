#!/bin/sh
# Installs what the OnePlus 12 needs for its graphics chip, Bluetooth, sensors and NFC. Starts nothing now.
# BUNDLE holds the files that are not in this repository:
#   graphics/lib, graphics/share  built by graphics/build-mesa.sh
#   graphics/modules/msm_kgsl.ko, graphics/firmware  the chip's driver for the phone's exact kernel, its programs
#   bluetooth/modules  the modules named below, of the phone's own kernel build
#   sensors/vendor, sensors/odm  Android's /vendor/etc/sensors and /odm/etc/sensor
#   nfc/modules/nxp-nci.ko
# A part that the bundle does not have is left out.
set -eu
umask 022

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
ROOT=${1?usage: install-devices.sh ROOT BUNDLE (ROOT empty for the running system)}
BUNDLE=${2:?usage: install-devices.sh ROOT BUNDLE}
LIBRARY="$ROOT/usr/local/lib"
BLUETOOTH_MODULES="bluetooth.ko btbcm.ko btqca.ko hci_uart.ko rfcomm.ko hidp.ko"
GRAPHICS_LIBRARIES="libEGL_mesa.so.0 libgbm.so.1 libvulkan_freedreno.so gbm/dri_gbm.so"
GRAPHICS_FIRMWARE="gmu_gen70900.bin gen70900_sqe.fw gen70900_aqe.fw gen70900_zap.mbn"

has() { [ -d "$BUNDLE/$1" ]; }
need() {
    [ -s "$BUNDLE/$1" ] || { echo "error: the device bundle has no $1" >&2; exit 1; }
}
need_arm64() {
    need "$1"
    # ELF, 64-bit, little-endian, AArch64
    if [ "$(od -An -t x1 -N 6 "$BUNDLE/$1" | tr -d ' \n')" != 7f454c460201 ] ||
        [ "$(od -An -t x1 -j 18 -N 2 "$BUNDLE/$1" | tr -d ' \n')" != b700 ]; then
        echo "error: $1 in the device bundle is not an ARM64 file" >&2
        exit 1
    fi
}

# Check everything first, so a bad bundle changes nothing.
if has graphics; then
    need_arm64 graphics/modules/msm_kgsl.ko
    for name in $GRAPHICS_LIBRARIES; do need_arm64 "graphics/lib/$name"; done
    gallium=$(cd "$BUNDLE/graphics/lib" && ls libgallium-*.so)
    need_arm64 "graphics/lib/$gallium"
    for name in $GRAPHICS_FIRMWARE; do need "graphics/firmware/$name"; done
    need graphics/share/glvnd/egl_vendor.d/50_mesa.json
    need graphics/share/vulkan/icd.d/freedreno_icd.json
fi
if has bluetooth; then
    for name in $BLUETOOTH_MODULES; do need_arm64 "bluetooth/modules/$name"; done
fi
if has nfc; then need_arm64 nfc/modules/nxp-nci.ko; fi
if has sensors; then
    for name in vendor/sensors odm/sensor; do
        [ -n "$(ls "$BUNDLE/sensors/$name")" ] || { echo "error: the device bundle has no sensors/$name" >&2; exit 1; }
    done
fi

# Replaces a file in one step: a running program may be using the old one.
put() { # MODE SOURCE TARGET
    install -D -p -m "$1" "$2" "$3.new"
    mv -f "$3.new" "$3"
}
tree() { # SOURCE TARGET
    (cd "$1" && find . -type f) | while read -r name; do put 0644 "$1/$name" "$2/${name#./}"; done
}
# The program that starts a part comes last, because its presence is what makes the phone start it.
if has graphics; then
    for name in $GRAPHICS_LIBRARIES "$gallium"; do
        put 0644 "$BUNDLE/graphics/lib/$name" "$LIBRARY/tabula-graphics/lib/$name"
    done
    tree "$BUNDLE/graphics/share" "$LIBRARY/tabula-graphics/share"
    for name in $GRAPHICS_FIRMWARE; do
        put 0644 "$BUNDLE/graphics/firmware/$name" "$LIBRARY/tabula-graphics/firmware/$name"
    done
    put 0644 "$BUNDLE/graphics/modules/msm_kgsl.ko" "$LIBRARY/tabula-graphics/modules/msm_kgsl.ko"
    put 0755 "$SCRIPT_DIR/graphics/start-graphics.sh" "$LIBRARY/tabula-graphics/bin/start-graphics"
fi
if has bluetooth; then
    for name in $BLUETOOTH_MODULES; do
        put 0644 "$BUNDLE/bluetooth/modules/$name" "$LIBRARY/tabula-bluetooth/modules/$name"
    done
    printf '%s\n' $BLUETOOTH_MODULES > "$LIBRARY/tabula-bluetooth/modules/order"
    put 0644 "$SCRIPT_DIR/bluetooth/main.conf" "$LIBRARY/tabula-bluetooth/main.conf"
    put 0755 "$SCRIPT_DIR/bluetooth/bluetooth-chip.py" "$LIBRARY/tabula-bluetooth/bin/bluetooth-chip.py"
    put 0755 "$SCRIPT_DIR/bluetooth/start-bluetooth.sh" "$LIBRARY/tabula-bluetooth/bin/start-bluetooth"
fi
if has sensors; then
    # With their dates: Qualcomm's program reads its settings again when they seem newer.
    tree "$BUNDLE/sensors/vendor" "$LIBRARY/tabula-sensors/vendor"
    tree "$BUNDLE/sensors/odm" "$LIBRARY/tabula-sensors/odm"
    put 0644 "$SCRIPT_DIR/sensors/sensor_link.py" "$LIBRARY/tabula-sensors/bin/sensor_link.py"
    put 0755 "$SCRIPT_DIR/sensors/sensor-service.py" "$LIBRARY/tabula-sensors/bin/sensor-service.py"
    put 0755 "$SCRIPT_DIR/sensors/start-sensors.sh" "$LIBRARY/tabula-sensors/bin/start-sensors"
fi
if has nfc; then
    put 0644 "$BUNDLE/nfc/modules/nxp-nci.ko" "$LIBRARY/tabula-nfc/modules/nxp-nci.ko"
    put 0755 "$SCRIPT_DIR/nfc/nfc-service.py" "$LIBRARY/tabula-nfc/bin/nfc-service.py"
    put 0755 "$SCRIPT_DIR/nfc/start-nfc.sh" "$LIBRARY/tabula-nfc/bin/start-nfc"
fi
echo "Device files installed; the devices start with the phone."
