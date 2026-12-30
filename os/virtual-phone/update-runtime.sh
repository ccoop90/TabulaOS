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
sh "$ROOT/os/oneplus12/install-runtime.sh" "" --check
for asset in os/oneplus12/update-userspace.sh os/virtual-phone/mobile-os-session.service; do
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
    $(sh "$ROOT/os/oneplus12/install-runtime.sh" "" --packages)
sh "$ROOT/os/oneplus12/update-userspace.sh" install "$1" "$2"
# Preserve configured display names; repair the original nameless image account.
case "$(getent passwd mobile | cut -d: -f5 | cut -d, -f1)" in
    ""|Unknown) usermod --comment "Mobile User" mobile ;;
esac
sh "$ROOT/os/oneplus12/install-runtime.sh" "" --app-runtime-update
sysctl --load=/etc/sysctl.d/60-mobile-os-webkit-sandbox.conf
install -m 0644 "$ROOT/os/virtual-phone/mobile-os-session.service" \
    /etc/systemd/system/mobile-os-session.service
install -D -m 0755 "$ROOT/os/oneplus12/update-userspace.sh" /usr/local/sbin/mobile-os-update
systemctl daemon-reload
systemctl enable --now mobile-os-clock.service
mkdir -p /etc/NetworkManager/conf.d
if [ ! -f /etc/NetworkManager/NetworkManager.conf ]; then
    printf '[main]\nplugins=keyfile\n' > /etc/NetworkManager/NetworkManager.conf
fi
printf '[keyfile]\nunmanaged-devices=none\n' \
    > /etc/NetworkManager/conf.d/10-globally-managed-devices.conf
systemctl disable systemd-networkd.service systemd-networkd.socket
systemctl enable NetworkManager.service bluetooth.service ModemManager.service
echo "Runtime updated. Reboot, then verify Settings; binary rollback is available with mobile-os-update rollback."
