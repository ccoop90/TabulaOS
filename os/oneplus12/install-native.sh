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

install -D -m 0644 "$SCRIPT_DIR/20-tabula-msm.conf" \
    "$ROOT/etc/X11/xorg.conf.d/20-tabula-msm.conf"
install -D -m 0644 "$SCRIPT_DIR/tabula-network.conf" \
    "$ROOT/etc/NetworkManager/conf.d/90-tabula.conf"
# Keep the name the Wi-Fi driver gives its device.
mkdir -p "$ROOT/etc/udev/rules.d"
ln -sf /dev/null "$ROOT/etc/udev/rules.d/80-net-setup-link.rules"
install -D -m 0755 "$SCRIPT_DIR/autostart.sh" "$LIBRARY/autostart.sh"
install -D -m 0755 "$SCRIPT_DIR/native-session.sh" "$LIBRARY/native-session.sh"
install -D -m 0755 "$SCRIPT_DIR/native-xserver.sh" "$LIBRARY/native-xserver.sh"
install -D -m 0755 "$SCRIPT_DIR/native-hardware.sh" "$LIBRARY/native-hardware.sh"
install -D -m 0644 "$SCRIPT_DIR/native-keyring-prompt.py" "$LIBRARY/native-keyring-prompt.py"
install -D -m 0644 "$SCRIPT_DIR/org.gnome.keyring.SystemPrompter.service" \
    "$ROOT/usr/local/share/dbus-1/services/org.gnome.keyring.SystemPrompter.service"
install -D -m 0755 "$SCRIPT_DIR/native-self-test.py" "$LIBRARY/native-self-test.py"
if [ -n "${QBOOTCTL:-}" ]; then
    install -D -m 0755 "$QBOOTCTL" "$ROOT/usr/local/sbin/qbootctl"
fi
# Sound and the modem need files that are kept outside this repository.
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
"$CC" -s -O2 -Wall -Wextra -o "$LIBRARY/wifi-address" "$SCRIPT_DIR/wifi-address.c"
"$CC" -shared -fPIC -s -O2 -Wall -Wextra -Wa,-I"$SCRIPT_DIR" \
    -o "$LIBRARY/xorg-oneplus12.so" \
    "$SCRIPT_DIR/xorg-oneplus12.c" "$SCRIPT_DIR/boot-animation.c" \
    "$SCRIPT_DIR/display.c" -ldl -lpthread -lm
for name in llvm-oneplus12 wpa-oneplus12; do
    "$CC" -shared -fPIC -s -O2 -Wall -Wextra -o "$LIBRARY/$name.so" "$SCRIPT_DIR/$name.c" -ldl
done
chmod 0644 "$LIBRARY"/*-oneplus12.so
