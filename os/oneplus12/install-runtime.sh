#!/bin/sh
set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
ROOT_DIR=$(CDPATH= cd -- "$SCRIPT_DIR/../.." && pwd)
DEST=${1?usage: install-runtime.sh TARGET_ROOT [--check]}
RUNTIME="$DEST/usr/local/lib/mobile-os-shell/runtime"

for file in scripts/native-app-host.py scripts/native-app-open.py scripts/power-key-monitor.py scripts/hardware-settings.py \
    os/keyboard/Gboard.theme os/keyboard/Gboard.colors \
    os/oneplus12/mobile-os-power-keys.service os/oneplus12/mobile-os-power.rules \
    os/oneplus12/mobile-os-hardware.rules os/oneplus12/mobile-os-open.desktop \
    os/oneplus12/mobileos-mimeapps.list os/oneplus12/mobileos-portals.conf \
    os/oneplus12/org.gnome.Contacts.service os/oneplus12/org.gnome.Settings.service \
    os/oneplus12/60-mobile-os-webkit-sandbox.conf \
    os/oneplus12/60_mobile-os-apps.gschema.override; do
    if [ ! -f "$ROOT_DIR/$file" ]; then
        echo "error: missing runtime asset: $ROOT_DIR/$file" >&2
        exit 1
    fi
done
for file in os/virtual-phone/mobile-os-session.sh os/virtual-phone/openbox.xml; do
    if [ ! -f "$ROOT_DIR/$file" ]; then
        echo "error: missing session asset: $ROOT_DIR/$file" >&2
        exit 1
    fi
done
if [ ! -d "$ROOT_DIR/makepad/widgets/resources" ]; then
    echo "error: missing Makepad runtime resources" >&2
    exit 1
fi
if [ "${2:-}" = "--check" ]; then
    exit 0
fi
if [ -e "$RUNTIME" ]; then
    echo "error: runtime already exists; move it aside before replacing: $RUNTIME" >&2
    exit 1
fi
install -d -m 0755 "$RUNTIME"
install -m 0644 "$ROOT_DIR/scripts/native-app-host.py" "$RUNTIME/native-app-host.py"
install -m 0644 "$ROOT_DIR/scripts/native-app-open.py" "$RUNTIME/native-app-open.py"
install -D -m 0644 "$SCRIPT_DIR/mobile-os-open.desktop" \
    "$DEST/usr/share/applications/mobile-os-open.desktop"
install -D -m 0644 "$SCRIPT_DIR/mobileos-mimeapps.list" \
    "$DEST/etc/xdg/mobileos-mimeapps.list"
install -D -m 0644 "$SCRIPT_DIR/mobileos-portals.conf" \
    "$DEST/etc/xdg/xdg-desktop-portal/mobileos-portals.conf"
install -D -m 0644 "$SCRIPT_DIR/org.gnome.Contacts.service" \
    "$DEST/usr/local/share/dbus-1/services/org.gnome.Contacts.service"
install -D -m 0644 "$SCRIPT_DIR/org.gnome.Settings.service" \
    "$DEST/usr/local/share/dbus-1/services/org.gnome.Settings.service"
install -D -m 0644 "$SCRIPT_DIR/60-mobile-os-webkit-sandbox.conf" \
    "$DEST/etc/sysctl.d/60-mobile-os-webkit-sandbox.conf"
# Callers compile schemas inside the target so Contacts and Web skip redundant first-run prompts.
install -D -m 0644 "$SCRIPT_DIR/60_mobile-os-apps.gschema.override" \
    "$DEST/usr/share/glib-2.0/schemas/60_mobile-os-apps.gschema.override"
install -m 0644 "$ROOT_DIR/scripts/power-key-monitor.py" "$RUNTIME/power-key-monitor.py"
install -m 0644 "$ROOT_DIR/scripts/hardware-settings.py" "$RUNTIME/hardware-settings.py"
install -D -m 0644 "$ROOT_DIR/os/keyboard/Gboard.theme" "$RUNTIME/keyboard/Gboard.theme"
install -m 0644 "$ROOT_DIR/os/keyboard/Gboard.colors" "$RUNTIME/keyboard/Gboard.colors"
install -D -m 0644 "$SCRIPT_DIR/mobile-os-power-keys.service" \
    "$DEST/etc/systemd/system/mobile-os-power-keys.service"
install -D -m 0644 "$SCRIPT_DIR/mobile-os-power.rules" \
    "$DEST/etc/polkit-1/rules.d/50-mobile-os-power.rules"
install -D -m 0644 "$SCRIPT_DIR/mobile-os-hardware.rules" \
    "$DEST/etc/polkit-1/rules.d/50-mobile-os-hardware.rules"
install -m 0755 "$ROOT_DIR/os/virtual-phone/mobile-os-session.sh" \
    "$DEST/usr/local/lib/mobile-os-shell/mobile-os-session.sh"
install -m 0644 "$ROOT_DIR/os/virtual-phone/openbox.xml" \
    "$DEST/usr/local/lib/mobile-os-shell/openbox.xml"
install -d -m 0755 "$DEST/usr/local/lib/mobile-os-shell/assets/makepad_widgets"
cp -a "$ROOT_DIR/makepad/widgets/resources" \
    "$DEST/usr/local/lib/mobile-os-shell/assets/makepad_widgets/"
