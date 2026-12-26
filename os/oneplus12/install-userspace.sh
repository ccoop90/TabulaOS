#!/bin/sh
set -eu

if [ "$(id -u)" -ne 0 ]; then
    echo "error: run this installer as root on the target Linux system" >&2
    exit 1
fi

if [ "${MOBILE_OS_INSTALL_CONFIRM:-}" != "1" ]; then
    echo "This installs packages and enables a kiosk shell on this system." >&2
    echo "It does not install a phone kernel or create a boot image." >&2
    echo "After reviewing the script, rerun with MOBILE_OS_INSTALL_CONFIRM=1." >&2
    exit 1
fi

if [ "$(uname -m)" != "aarch64" ]; then
    echo "error: this installer must run on native 64-bit ARM Linux" >&2
    exit 1
fi

if [ ! -f /etc/debian_version ] || ! command -v systemctl >/dev/null 2>&1; then
    echo "error: expected a Debian-based system using systemd" >&2
    exit 1
fi

if [ "$#" -ne 1 ] || [ ! -f "$1" ]; then
    echo "usage: MOBILE_OS_INSTALL_CONFIRM=1 $0 /path/to/mobile-os-shell" >&2
    exit 1
fi

validate_aarch64_elf() {
    binary=$1
    elf_magic=$(od -An -t x1 -N 4 "$binary" | tr -d '[:space:]')
    elf_class=$(od -An -t u1 -j 4 -N 1 "$binary" | tr -d '[:space:]')
    elf_data=$(od -An -t u1 -j 5 -N 1 "$binary" | tr -d '[:space:]')
    elf_machine=$(od -An -t u2 -j 18 -N 2 "$binary" | tr -d '[:space:]')
    if [ "$elf_magic" != "7f454c46" ] || [ "$elf_class" != "2" ] \
        || [ "$elf_data" != "1" ] || [ "$elf_machine" != "183" ]; then
        echo "error: $binary must be a little-endian AArch64 ELF executable" >&2
        exit 1
    fi
}

SHELL_BINARY=$(CDPATH= cd -- "$(dirname -- "$1")" && pwd)/$(basename -- "$1")
validate_aarch64_elf "$SHELL_BINARY"

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
sh "$SCRIPT_DIR/install-runtime.sh" "" --check

select_abi_packages() {
    ABI_PACKAGES=
    for base in libasound2 libatk1.0-0 libatk-bridge2.0-0 libcups2; do
        selected=
        for package in "${base}t64" "$base"; do
            if ! policy=$(LC_ALL=C apt-cache policy "$package"); then
                echo "error: unable to inspect package $package" >&2
                return 1
            fi
            candidate=$(printf '%s\n' "$policy" | sed -n 's/^  Candidate: //p')
            if [ -n "$candidate" ] && [ "$candidate" != "(none)" ]; then
                selected=$package
                break
            fi
        done
        if [ -z "$selected" ]; then
            echo "error: no installable ABI package found for $base" >&2
            return 1
        fi
        ABI_PACKAGES="$ABI_PACKAGES $selected"
    done
}

apt-get update
select_abi_packages
DEBIAN_FRONTEND=noninteractive apt-get install -y \
    binutils \
    bluez \
    dbus \
    network-manager \
    modemmanager \
    xserver-xorg xinit xauth openbox dunst pulseaudio pulseaudio-utils sound-theme-freedesktop blueman \
    libdrm-tests \
    systemd-resolved \
    util-linux
DEBIAN_FRONTEND=noninteractive apt-get install -y \
    python3-gi python3-dbus python3-qrcode libglib2.0-bin gir1.2-gtk-3.0 gir1.2-atspi-2.0 gir1.2-gstreamer-1.0 \
    gir1.2-gst-plugins-bad-1.0 gstreamer1.0-plugins-base gstreamer1.0-plugins-good \
    gstreamer1.0-plugins-bad at-spi2-core dbus-x11 polkitd \
    wmctrl xdotool x11-utils onboard onboard-data mousepad evince ristretto vlc xarchiver libreoffice libreoffice-gtk3 \
    geary epiphany-browser gnome-online-accounts gnome-control-center gnome-keyring gnome-calendar gnome-clocks gnome-weather \
    xdg-utils xdg-desktop-portal xdg-desktop-portal-gtk \
    thunar lollypop gnome-maps gnote gnome-calculator gthumb \
    gnome-calls chatty cheese \
    evolution-data-server libfolks-eds26 gnome-contacts \
    libnss3 libnspr4 libgbm1 libx11-6 libxi6 \
    libxcomposite1 libxdamage1 libxrandr2 libxkbcommon0 $ABI_PACKAGES

if [ ! -x /usr/bin/xinit ]; then
    echo "error: expected the X11 session launcher at /usr/bin/xinit" >&2
    exit 1
fi

if ! getent passwd mobile >/dev/null 2>&1; then
    useradd --create-home --comment "Mobile User" --shell /bin/sh mobile
fi
# Geary 44 requires a nonempty login display name to construct its account form.
case "$(getent passwd mobile | cut -d: -f5 | cut -d, -f1)" in
    ""|Unknown) usermod --comment "Mobile User" mobile ;;
esac

supplementary_groups=
for group in video render input audio; do
    if getent group "$group" >/dev/null 2>&1; then
        if [ -n "$supplementary_groups" ]; then
            supplementary_groups=$supplementary_groups,$group
        else
            supplementary_groups=$group
        fi
    fi
done
if [ -n "$supplementary_groups" ]; then
    usermod --append --groups "$supplementary_groups" mobile
fi

sh "$SCRIPT_DIR/install-runtime.sh" ""
glib-compile-schemas /usr/share/glib-2.0/schemas
install -D -m 0755 "$SHELL_BINARY" /usr/local/bin/mobile-os-shell
install -D -m 0755 "$SCRIPT_DIR/update-userspace.sh" /usr/local/sbin/mobile-os-update
install -D -m 0644 "$SCRIPT_DIR/mobile-os-shell.service" \
    /etc/systemd/system/mobile-os-shell.service
install -D -m 0755 "$SCRIPT_DIR/tabula-native-stage" \
    /usr/local/sbin/tabula-native-stage
install -D -m 0644 "$SCRIPT_DIR/tabula-native-stage.service" \
    /etc/systemd/system/tabula-native-stage.service
install -D -m 0644 "$SCRIPT_DIR/tabula-display-diag.service" \
    /etc/systemd/system/tabula-display-diag.service
install -D -m 0644 "$SCRIPT_DIR/Xwrapper.config" \
    /etc/X11/Xwrapper.config
install -D -m 0644 "$SCRIPT_DIR/20-tabula-msm.conf" \
    /etc/X11/xorg.conf.d/20-tabula-msm.conf

systemctl enable dbus.service
if [ -f /usr/lib/systemd/system/iwd.service ] || [ -f /lib/systemd/system/iwd.service ]; then
    systemctl disable iwd.service
fi
systemctl enable NetworkManager.service
systemctl enable bluetooth.service
systemctl enable ModemManager.service
systemctl enable systemd-resolved.service
systemctl enable mobile-os-shell.service
systemctl enable tabula-native-stage.service
systemctl enable tabula-display-diag.service
systemctl enable mobile-os-power-keys.service
systemctl enable mobile-os-clock.service
systemctl set-default graphical.target

echo "Linux userspace integration installed."
echo "Reboot to start the kiosk session. No kernel or boot partitions were changed."
echo "Hardware, firmware, and service support still need validation on the device."
