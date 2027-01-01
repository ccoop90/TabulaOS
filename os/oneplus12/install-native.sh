#!/bin/sh
# Installs the files that only the native OnePlus 12 boot uses.
set -eu
umask 022

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
ROOT=${1?usage: install-native.sh ROOT (empty for the running system)}
LIBRARY="$ROOT/usr/local/lib/mobile-os-shell"

if [ "$(uname -m)" = aarch64 ]; then
    CC=${CC:-cc}
else
    CC=${CC:-aarch64-linux-gnu-gcc}
fi
if ! command -v "$CC" >/dev/null 2>&1; then
    echo "error: an ARM64 C compiler is required: $CC" >&2
    exit 1
fi

# Compile first, so that an error there changes nothing.
BUILD=$(mktemp -d)
trap 'rm -rf "$BUILD"' EXIT
"$CC" -s -O2 -Wall -Wextra -o "$BUILD/wifi-address" "$SCRIPT_DIR/wifi-address.c"
"$CC" -shared -fPIC -s -O2 -Wall -Wextra -Wa,-I"$SCRIPT_DIR" \
    -o "$BUILD/xorg-oneplus12.so" \
    "$SCRIPT_DIR/xorg-oneplus12.c" "$SCRIPT_DIR/touch-oneplus12.c" \
    "$SCRIPT_DIR/boot-animation.c" "$SCRIPT_DIR/display.c" -ldl -lpthread -lm
for name in llvm-oneplus12 shm-oneplus12 wpa-oneplus12; do
    "$CC" -shared -fPIC -s -O2 -Wall -Wextra -o "$BUILD/$name.so" "$SCRIPT_DIR/$name.c" -ldl
done

# Replaces a file in one step: the running system may be using the old one.
put() { # MODE SOURCE TARGET
    install -D -m "$1" "$2" "$3.new"
    mv -f "$3.new" "$3"
}
put 0644 "$SCRIPT_DIR/20-tabula-msm.conf" "$ROOT/etc/X11/xorg.conf.d/20-tabula-msm.conf"
put 0644 "$SCRIPT_DIR/tabula-network.conf" "$ROOT/etc/NetworkManager/conf.d/90-tabula.conf"
# This start has no systemd-resolved. NetworkManager leaves a link to its file alone.
case "$(readlink "$ROOT/etc/resolv.conf" || :)" in
    */systemd/resolve/*) ln -sf /run/NetworkManager/resolv.conf "$ROOT/etc/resolv.conf" ;;
esac
# Keep the name the Wi-Fi driver gives its device.
mkdir -p "$ROOT/etc/udev/rules.d"
ln -sf /dev/null "$ROOT/etc/udev/rules.d/80-net-setup-link.rules"
put 0755 "$BUILD/wifi-address" "$LIBRARY/wifi-address"
for name in xorg-oneplus12 llvm-oneplus12 shm-oneplus12 wpa-oneplus12; do
    put 0644 "$BUILD/$name.so" "$LIBRARY/$name.so"
done
for name in autostart native-session native-storage native-xserver native-hardware; do
    put 0755 "$SCRIPT_DIR/$name.sh" "$LIBRARY/$name.sh"
done
put 0755 "$SCRIPT_DIR/drives/usb-drive.sh" "$LIBRARY/usb-drive"
put 0644 "$SCRIPT_DIR/drives/87-tabula-drives.rules" "$ROOT/etc/udev/rules.d/87-tabula-drives.rules"
put 0644 "$SCRIPT_DIR/native-keyring-prompt.py" "$LIBRARY/native-keyring-prompt.py"
put 0644 "$SCRIPT_DIR/org.gnome.keyring.SystemPrompter.service" \
    "$ROOT/usr/local/share/dbus-1/services/org.gnome.keyring.SystemPrompter.service"
put 0755 "$SCRIPT_DIR/native-self-test.py" "$LIBRARY/native-self-test.py"
if [ -n "${QBOOTCTL:-}" ]; then
    put 0755 "$QBOOTCTL" "$ROOT/usr/local/sbin/qbootctl"
elif [ ! -x "$ROOT/usr/local/sbin/qbootctl" ]; then
    echo "warning: no qbootctl; without it a persistent start ends in the bootloader;" \
        "set QBOOTCTL to the program" >&2
fi
# These parts of the phone need files that are kept outside this repository.
if [ -n "${TABULA_AUDIO:-}" ]; then
    sh "$SCRIPT_DIR/audio/install-audio.sh" "$ROOT" "$TABULA_AUDIO"
elif [ ! -x "$ROOT/usr/local/lib/tabula-audio/bin/start-audio" ]; then
    echo "warning: no speaker files; set TABULA_AUDIO to the audio bundle for sound" >&2
fi
if [ -n "${TABULA_MODEM:-}" ]; then
    sh "$SCRIPT_DIR/modem/install-modem.sh" "$ROOT" "$TABULA_MODEM"
elif [ ! -x "$ROOT/usr/local/lib/tabula-modem/bin/start-modem" ]; then
    echo "warning: no modem files; set TABULA_MODEM to the modem bundle for calls and texts" >&2
fi
if [ -n "${TABULA_CAMERA:-}" ]; then
    sh "$SCRIPT_DIR/camera/install-camera.sh" "$ROOT" "$TABULA_CAMERA"
elif [ ! -x "$ROOT/usr/local/lib/tabula-camera/bin/camera-service" ]; then
    echo "warning: no camera files; set TABULA_CAMERA to the camera bundle for the cameras" >&2
fi
if [ -n "${TABULA_DEVICES:-}" ]; then
    sh "$SCRIPT_DIR/install-devices.sh" "$ROOT" "$TABULA_DEVICES"
elif [ ! -d "$ROOT/usr/local/lib/tabula-graphics" ]; then
    echo "warning: no device files; set TABULA_DEVICES to the device bundle for the graphics chip," \
        "Bluetooth, sensors and NFC" >&2
fi
