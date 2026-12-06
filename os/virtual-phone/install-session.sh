#!/bin/sh
set -eu

ROOT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
LAUNCHER="$ROOT_DIR/os/virtual-phone/run-shell.sh"

if [ "$(uname -m)" != aarch64 ] || [ "$(id -u)" -eq 0 ]; then
    echo "error: run as the normal ARM64 guest user, not root" >&2
    exit 1
fi
if [ ! -x "$ROOT_DIR/target/aarch64-unknown-linux-gnu/release/mobile-os-shell" ]; then
    echo "error: deploy the ARM64 shell before installing its autostart entry" >&2
    exit 1
fi
case "$ROOT_DIR" in
    *\"*|*\\*|*\`*|*\$*|*%*)
        echo "error: source directory contains unsupported desktop-entry characters" >&2
        exit 1
        ;;
esac
mkdir -p "$HOME/.config/autostart"
cat > "$HOME/.config/autostart/mobile-os-shell.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Mobile OS ARM64 test shell
Exec=/bin/sh "$LAUNCHER"
Terminal=false
X-GNOME-Autostart-enabled=true
EOF
echo "Installed ARM64 shell autostart for $(id -un)."
echo "This configures only this guest user; no phone partitions are touched."
