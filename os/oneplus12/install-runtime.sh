#!/bin/sh
set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
ROOT_DIR=$(CDPATH= cd -- "$SCRIPT_DIR/../.." && pwd)
DEST=${1?usage: install-runtime.sh TARGET_ROOT [--check]}
RUNTIME="$DEST/usr/local/lib/mobile-os-shell/runtime"

for file in scripts/native-app-host.py scripts/native-app-open.py scripts/power-key-monitor.py scripts/volume-key-monitor.py scripts/hardware-settings.py scripts/clock-service.py scripts/courier-service.py \
    os/keyboard/Gboard.theme os/keyboard/Gboard.colors \
    os/oneplus12/mobile-os-power-keys.service os/oneplus12/mobile-os-clock.service os/oneplus12/mobile-os-power.rules \
    os/oneplus12/mobile-os-hardware.rules os/oneplus12/mobile-os-open.desktop \
    os/oneplus12/mobileos-mimeapps.list os/oneplus12/mobileos-portals.conf \
    os/oneplus12/org.gnome.Settings.service \
    os/oneplus12/60-mobile-os-webkit-sandbox.conf \
    os/oneplus12/60_mobile-os-apps.gschema.override \
    os/themes/Tabula/gtk-3.0/gtk.css os/themes/Tabula/gtk-3.0/gtk-dark.css \
    os/themes/Tabula/gtk-4.0/gtk.css os/themes/Tabula/gtk-4.0/gtk-dark.css; do
    if [ ! -f "$ROOT_DIR/$file" ]; then
        echo "error: missing runtime asset: $ROOT_DIR/$file" >&2
        exit 1
    fi
done
for file in os/virtual-phone/mobile-os-session.sh os/virtual-phone/set-display-mode.sh os/virtual-phone/openbox.xml os/virtual-phone/dunstrc; do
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
if [ "${2:-}" = "--clock-update" ]; then
    if [ ! -d "$RUNTIME" ]; then
        echo "error: install the base runtime before updating Clock" >&2
        exit 1
    fi
    install -m 0644 "$ROOT_DIR/scripts/clock-service.py" "$RUNTIME/clock-service.py"
    install -D -m 0644 "$SCRIPT_DIR/mobile-os-clock.service" \
        "$DEST/etc/systemd/system/mobile-os-clock.service"
    install -m 0755 "$ROOT_DIR/os/virtual-phone/mobile-os-session.sh" \
        "$DEST/usr/local/lib/mobile-os-shell/mobile-os-session.sh"
    install -m 0755 "$ROOT_DIR/os/virtual-phone/set-display-mode.sh" \
        "$DEST/usr/local/lib/mobile-os-shell/set-display-mode.sh"
    install -m 0644 "$ROOT_DIR/os/virtual-phone/dunstrc" \
        "$DEST/usr/local/lib/mobile-os-shell/dunstrc"
    echo "Clock runtime installed; ensure dunst, pulseaudio-utils and sound-theme-freedesktop are installed,"
    echo "enable mobile-os-clock.service and restart the graphical session."
    exit 0
fi
if [ "${2:-}" = "--app-runtime-update" ]; then
    if [ ! -d "$RUNTIME" ]; then
        echo "error: install the base runtime before updating native apps" >&2
        exit 1
    fi
    install -m 0644 "$ROOT_DIR/scripts/native-app-host.py" "$RUNTIME/native-app-host.py"
    install -m 0644 "$ROOT_DIR/scripts/native-app-open.py" "$RUNTIME/native-app-open.py"
    install -m 0644 "$ROOT_DIR/scripts/power-key-monitor.py" "$RUNTIME/power-key-monitor.py"
    install -m 0644 "$ROOT_DIR/scripts/volume-key-monitor.py" "$RUNTIME/volume-key-monitor.py"
    install -m 0644 "$ROOT_DIR/scripts/hardware-settings.py" "$RUNTIME/hardware-settings.py"
    install -m 0644 "$ROOT_DIR/scripts/clock-service.py" "$RUNTIME/clock-service.py"
    install -m 0644 "$ROOT_DIR/scripts/courier-service.py" "$RUNTIME/courier-service.py"
    install -D -m 0644 "$ROOT_DIR/os/keyboard/Gboard.theme" "$RUNTIME/keyboard/Gboard.theme"
    install -D -m 0644 "$SCRIPT_DIR/60_mobile-os-apps.gschema.override" \
        "$DEST/usr/share/glib-2.0/schemas/60_mobile-os-apps.gschema.override"
    if [ -f "$DEST/usr/share/glib-2.0/schemas/org.gnome.epiphany.gschema.xml" ]; then
        glib-compile-schemas --strict "$DEST/usr/share/glib-2.0/schemas"
    fi
    for version in gtk-3.0 gtk-4.0; do
        install -d -m 0755 "$RUNTIME/themes/Tabula/$version"
        install -m 0644 "$ROOT_DIR/os/themes/Tabula/$version/gtk.css" \
            "$RUNTIME/themes/Tabula/$version/gtk.css"
        install -m 0644 "$ROOT_DIR/os/themes/Tabula/$version/gtk-dark.css" \
            "$RUNTIME/themes/Tabula/$version/gtk-dark.css"
    done
    install -m 0755 "$ROOT_DIR/os/virtual-phone/mobile-os-session.sh" \
        "$DEST/usr/local/lib/mobile-os-shell/mobile-os-session.sh"
    install -m 0755 "$ROOT_DIR/os/virtual-phone/set-display-mode.sh" \
        "$DEST/usr/local/lib/mobile-os-shell/set-display-mode.sh"
    install -m 0644 "$ROOT_DIR/os/virtual-phone/openbox.xml" \
        "$DEST/usr/local/lib/mobile-os-shell/openbox.xml"
    install -m 0644 "$ROOT_DIR/os/virtual-phone/dunstrc" \
        "$DEST/usr/local/lib/mobile-os-shell/dunstrc"
    echo "Native app runtime updated; restart Mobile OS to activate it."
    exit 0
fi
if [ -e "$RUNTIME" ]; then
    echo "error: runtime already exists; move it aside before replacing: $RUNTIME" >&2
    exit 1
fi
install -d -m 0755 "$RUNTIME"
install -m 0644 "$ROOT_DIR/scripts/native-app-host.py" "$RUNTIME/native-app-host.py"
install -m 0644 "$ROOT_DIR/scripts/native-app-open.py" "$RUNTIME/native-app-open.py"
for version in gtk-3.0 gtk-4.0; do
    install -d -m 0755 "$RUNTIME/themes/Tabula/$version"
    install -m 0644 "$ROOT_DIR/os/themes/Tabula/$version/gtk.css" "$RUNTIME/themes/Tabula/$version/gtk.css"
    install -m 0644 "$ROOT_DIR/os/themes/Tabula/$version/gtk-dark.css" "$RUNTIME/themes/Tabula/$version/gtk-dark.css"
done
install -D -m 0644 "$SCRIPT_DIR/mobile-os-open.desktop" \
    "$DEST/usr/share/applications/mobile-os-open.desktop"
install -D -m 0644 "$SCRIPT_DIR/mobileos-mimeapps.list" \
    "$DEST/etc/xdg/mobileos-mimeapps.list"
install -D -m 0644 "$SCRIPT_DIR/mobileos-portals.conf" \
    "$DEST/etc/xdg/xdg-desktop-portal/mobileos-portals.conf"
install -D -m 0644 "$SCRIPT_DIR/org.gnome.Settings.service" \
    "$DEST/usr/local/share/dbus-1/services/org.gnome.Settings.service"
install -D -m 0644 "$SCRIPT_DIR/60-mobile-os-webkit-sandbox.conf" \
    "$DEST/etc/sysctl.d/60-mobile-os-webkit-sandbox.conf"
# Callers compile schemas inside the target so Web skips a redundant first-run prompt.
install -D -m 0644 "$SCRIPT_DIR/60_mobile-os-apps.gschema.override" \
    "$DEST/usr/share/glib-2.0/schemas/60_mobile-os-apps.gschema.override"
install -m 0644 "$ROOT_DIR/scripts/power-key-monitor.py" "$RUNTIME/power-key-monitor.py"
install -m 0644 "$ROOT_DIR/scripts/volume-key-monitor.py" "$RUNTIME/volume-key-monitor.py"
install -m 0644 "$ROOT_DIR/scripts/hardware-settings.py" "$RUNTIME/hardware-settings.py"
install -m 0644 "$ROOT_DIR/scripts/clock-service.py" "$RUNTIME/clock-service.py"
install -m 0644 "$ROOT_DIR/scripts/courier-service.py" "$RUNTIME/courier-service.py"
install -D -m 0644 "$ROOT_DIR/os/keyboard/Gboard.theme" "$RUNTIME/keyboard/Gboard.theme"
install -m 0644 "$ROOT_DIR/os/keyboard/Gboard.colors" "$RUNTIME/keyboard/Gboard.colors"
install -D -m 0644 "$SCRIPT_DIR/mobile-os-power-keys.service" \
    "$DEST/etc/systemd/system/mobile-os-power-keys.service"
install -D -m 0644 "$SCRIPT_DIR/mobile-os-clock.service" \
    "$DEST/etc/systemd/system/mobile-os-clock.service"
install -D -m 0644 "$SCRIPT_DIR/mobile-os-power.rules" \
    "$DEST/etc/polkit-1/rules.d/50-mobile-os-power.rules"
install -D -m 0644 "$SCRIPT_DIR/mobile-os-hardware.rules" \
    "$DEST/etc/polkit-1/rules.d/50-mobile-os-hardware.rules"
install -m 0755 "$ROOT_DIR/os/virtual-phone/mobile-os-session.sh" \
    "$DEST/usr/local/lib/mobile-os-shell/mobile-os-session.sh"
install -m 0755 "$ROOT_DIR/os/virtual-phone/set-display-mode.sh" \
    "$DEST/usr/local/lib/mobile-os-shell/set-display-mode.sh"
install -m 0644 "$ROOT_DIR/os/virtual-phone/openbox.xml" \
    "$DEST/usr/local/lib/mobile-os-shell/openbox.xml"
install -m 0644 "$ROOT_DIR/os/virtual-phone/dunstrc" \
    "$DEST/usr/local/lib/mobile-os-shell/dunstrc"
install -d -m 0755 "$DEST/usr/local/lib/mobile-os-shell/assets/makepad_widgets"
cp -a "$ROOT_DIR/makepad/widgets/resources" \
    "$DEST/usr/local/lib/mobile-os-shell/assets/makepad_widgets/"
