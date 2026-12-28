#!/bin/sh
set -eu

if [ "$(id -u)" != 0 ] || [ "$(uname -m)" != aarch64 ]; then
    echo "error: run as root inside the ARM64 Mobile OS VM" >&2
    exit 1
fi
if ! grep -qx 'ID=mobile-os' /etc/os-release; then
    echo "error: expected the standalone Mobile OS image" >&2
    exit 1
fi
if [ "$#" != 2 ]; then
    echo "usage: update-runtime.sh ARM64_BINARY EXPECTED_SHA256" >&2
    exit 1
fi
ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
if [ ! -f "$1" ] || [ "$(sha256sum "$1" | cut -d ' ' -f 1)" != "$2" ]; then
    echo "error: missing binary or SHA256 mismatch" >&2
    exit 1
fi
if ! readelf -h "$1" | grep -q 'Machine:.*AArch64'; then
    echo "error: expected an ARM64 binary" >&2
    exit 1
fi
for asset in scripts/native-app-host.py scripts/native-app-open.py scripts/hardware-settings.py scripts/clock-service.py scripts/courier-service.py scripts/volume-key-monitor.py \
    os/oneplus12/mobile-os-clock.service \
    os/oneplus12/mobile-os-open.desktop os/oneplus12/mobileos-mimeapps.list \
    os/oneplus12/mobileos-portals.conf \
    os/oneplus12/org.gnome.Settings.service \
    os/oneplus12/60-mobile-os-webkit-sandbox.conf \
    os/oneplus12/60_mobile-os-apps.gschema.override \
    os/oneplus12/mobile-os-hardware.rules os/oneplus12/update-userspace.sh \
    os/virtual-phone/mobile-os-session.sh os/virtual-phone/set-display-mode.sh \
    os/virtual-phone/mobile-os-session.service os/virtual-phone/dunstrc \
    os/themes/Tabula/gtk-3.0/gtk.css os/themes/Tabula/gtk-3.0/gtk-dark.css \
    os/themes/Tabula/gtk-4.0/gtk.css os/themes/Tabula/gtk-4.0/gtk-dark.css; do
    if [ ! -f "$ROOT/$asset" ]; then
        echo "error: missing runtime asset: $asset" >&2
        exit 1
    fi
done

mkdir -p /etc/apt/apt.conf.d /etc/apt/preferences.d
if grep -qx 'deb https://ports.ubuntu.com/ubuntu-ports noble main universe' /etc/apt/sources.list; then
    if [ ! -f /usr/share/keyrings/ubuntu-archive-keyring.gpg ]; then
        echo "error: Ubuntu archive signing key is missing" >&2
        exit 1
    fi
    sed -i 's|^deb https://ports.ubuntu.com/ubuntu-ports noble main universe$|deb [signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] https://ports.ubuntu.com/ubuntu-ports noble main universe|' /etc/apt/sources.list
fi
apt-get update
DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
    network-manager bluez modemmanager blueman dunst pulseaudio pulseaudio-utils sound-theme-freedesktop \
    python3-gi python3-qrcode gir1.2-gtk-3.0 gir1.2-gstreamer-1.0 gir1.2-gst-plugins-bad-1.0 \
    gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-plugins-bad \
    epiphany-browser gnome-online-accounts gnome-control-center gnome-keyring gnome-calendar gnome-clocks gnome-weather \
    callaudiod evolution-data-server gir1.2-ebook-1.2 gir1.2-ebookcontacts-1.2 gir1.2-edataserver-1.2 libxi6 \
    xdg-utils xdg-desktop-portal xdg-desktop-portal-gtk
sh "$ROOT/os/oneplus12/update-userspace.sh" install "$1" "$2"
# Preserve configured display names; repair the original nameless image account.
case "$(getent passwd mobile | cut -d: -f5 | cut -d, -f1)" in
    ""|Unknown) usermod --comment "Mobile User" mobile ;;
esac
install -m 0644 "$ROOT/scripts/native-app-host.py" \
    /usr/local/lib/mobile-os-shell/runtime/native-app-host.py
install -m 0644 "$ROOT/scripts/native-app-open.py" \
    /usr/local/lib/mobile-os-shell/runtime/native-app-open.py
for version in gtk-3.0 gtk-4.0; do
    install -d -m 0755 "/usr/local/lib/mobile-os-shell/runtime/themes/Tabula/$version"
    install -m 0644 "$ROOT/os/themes/Tabula/$version/gtk.css" \
        "/usr/local/lib/mobile-os-shell/runtime/themes/Tabula/$version/gtk.css"
    install -m 0644 "$ROOT/os/themes/Tabula/$version/gtk-dark.css" \
        "/usr/local/lib/mobile-os-shell/runtime/themes/Tabula/$version/gtk-dark.css"
done
install -D -m 0644 "$ROOT/os/oneplus12/mobile-os-open.desktop" \
    /usr/share/applications/mobile-os-open.desktop
install -D -m 0644 "$ROOT/os/oneplus12/mobileos-mimeapps.list" \
    /etc/xdg/mobileos-mimeapps.list
install -D -m 0644 "$ROOT/os/oneplus12/mobileos-portals.conf" \
    /etc/xdg/xdg-desktop-portal/mobileos-portals.conf
install -D -m 0644 "$ROOT/os/oneplus12/org.gnome.Settings.service" \
    /usr/local/share/dbus-1/services/org.gnome.Settings.service
install -D -m 0644 "$ROOT/os/oneplus12/60-mobile-os-webkit-sandbox.conf" \
    /etc/sysctl.d/60-mobile-os-webkit-sandbox.conf
sysctl --load=/etc/sysctl.d/60-mobile-os-webkit-sandbox.conf
install -D -m 0644 "$ROOT/os/oneplus12/60_mobile-os-apps.gschema.override" \
    /usr/share/glib-2.0/schemas/60_mobile-os-apps.gschema.override
glib-compile-schemas /usr/share/glib-2.0/schemas
install -m 0644 "$ROOT/scripts/hardware-settings.py" \
    /usr/local/lib/mobile-os-shell/runtime/hardware-settings.py
install -m 0644 "$ROOT/scripts/clock-service.py" \
    /usr/local/lib/mobile-os-shell/runtime/clock-service.py
install -m 0644 "$ROOT/scripts/volume-key-monitor.py" \
    /usr/local/lib/mobile-os-shell/runtime/volume-key-monitor.py
install -m 0644 "$ROOT/scripts/courier-service.py" \
    /usr/local/lib/mobile-os-shell/runtime/courier-service.py
install -m 0644 "$ROOT/os/oneplus12/mobile-os-clock.service" \
    /etc/systemd/system/mobile-os-clock.service
systemctl daemon-reload
systemctl enable --now mobile-os-clock.service
install -m 0644 "$ROOT/os/oneplus12/mobile-os-hardware.rules" \
    /etc/polkit-1/rules.d/50-mobile-os-hardware.rules
install -m 0755 "$ROOT/os/virtual-phone/mobile-os-session.sh" \
    /usr/local/lib/mobile-os-shell/mobile-os-session.sh
install -m 0755 "$ROOT/os/virtual-phone/set-display-mode.sh" \
    /usr/local/lib/mobile-os-shell/set-display-mode.sh
install -m 0644 "$ROOT/os/virtual-phone/mobile-os-session.service" \
    /etc/systemd/system/mobile-os-session.service
systemctl daemon-reload
install -m 0644 "$ROOT/os/virtual-phone/dunstrc" \
    /usr/local/lib/mobile-os-shell/dunstrc
install -D -m 0755 "$ROOT/os/oneplus12/update-userspace.sh" /usr/local/sbin/mobile-os-update
mkdir -p /etc/NetworkManager/conf.d
if [ ! -f /etc/NetworkManager/NetworkManager.conf ]; then
    printf '[main]\nplugins=keyfile\n' > /etc/NetworkManager/NetworkManager.conf
fi
printf '[keyfile]\nunmanaged-devices=none\n' \
    > /etc/NetworkManager/conf.d/10-globally-managed-devices.conf
systemctl disable systemd-networkd.service systemd-networkd.socket
systemctl enable NetworkManager.service bluetooth.service ModemManager.service
echo "Runtime updated. Reboot, then verify Settings; binary rollback is available with mobile-os-update rollback."
