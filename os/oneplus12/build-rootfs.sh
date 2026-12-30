#!/bin/sh
set -eu

if [ "$(uname -s)" != Linux ] || [ "$(uname -m)" != aarch64 ]; then
    echo "error: build the phone rootfs on ARM64 Linux" >&2
    exit 1
fi
ROOT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
TARGET=aarch64-unknown-linux-gnu
SUITE=${DEBIAN_SUITE:-trixie}
OUTPUT_DIR=${1:-"$ROOT_DIR/out/oneplus12"}
OUTPUT_DIR=$(mkdir -p "$OUTPUT_DIR" && CDPATH= cd -- "$OUTPUT_DIR" && pwd)
ROOTFS_DIR="$OUTPUT_DIR/rootfs"
ARCHIVE="$OUTPUT_DIR/mobile-os-oneplus12-rootfs.tar.gz"

if [ "$(id -u)" -ne 0 ]; then
    echo "error: run this rootfs builder as root (for example, with sudo)" >&2
    exit 1
fi

if [ ! -x "$ROOT_DIR/target/$TARGET/release/mobile-os-shell" ]; then
    echo "error: build the ARM64 shell first with os/oneplus12/build-arm64.sh" >&2
    exit 1
fi
for tool in debootstrap chroot tar pigz systemctl readelf mount umount mountpoint; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "error: required tool '$tool' is missing" >&2
        exit 1
    fi
done
sh "$SCRIPT_DIR/install-runtime.sh" "$ROOTFS_DIR" --check

if [ -e "$ROOTFS_DIR" ] || [ -e "$ARCHIVE" ]; then
    echo "error: output already exists; move it aside before rebuilding:" >&2
    echo "  $ROOTFS_DIR" >&2
    echo "  $ARCHIVE" >&2
    exit 1
fi

mkdir -p "$ROOTFS_DIR"
debootstrap --arch=arm64 --variant=minbase --include=ca-certificates --foreign "$SUITE" \
    "$ROOTFS_DIR" https://deb.debian.org/debian

POLICY="$ROOTFS_DIR/usr/sbin/policy-rc.d"
printf '#!/bin/sh\nexit 101\n' > "$POLICY"
chmod 0755 "$POLICY"
cleanup() {
    cleanup_status=0
    for path in "$ROOTFS_DIR/dev/pts" "$ROOTFS_DIR/dev" "$ROOTFS_DIR/sys" "$ROOTFS_DIR/proc"; do
        if mountpoint -q "$path"; then
            umount "$path" || cleanup_status=1
        fi
    done
    rm -f "$POLICY" || cleanup_status=1
    return "$cleanup_status"
}
trap 'status=$?; cleanup || status=1; exit "$status"' EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM
mkdir -p "$ROOTFS_DIR/proc" "$ROOTFS_DIR/sys" "$ROOTFS_DIR/dev/pts"
mount_rootfs_pseudofs() {
    if ! mountpoint -q "$ROOTFS_DIR/proc"; then
        mount -t proc proc "$ROOTFS_DIR/proc"
    fi
    if ! mountpoint -q "$ROOTFS_DIR/sys"; then
        mount -t sysfs sysfs "$ROOTFS_DIR/sys"
    fi
    if ! mountpoint -q "$ROOTFS_DIR/dev"; then
        mount --bind /dev "$ROOTFS_DIR/dev"
    fi
    if ! mountpoint -q "$ROOTFS_DIR/dev/pts"; then
        mount --bind /dev/pts "$ROOTFS_DIR/dev/pts"
    fi
}
mount_rootfs_pseudofs
cp -L /etc/resolv.conf "$ROOTFS_DIR/etc/resolv.conf"
chroot "$ROOTFS_DIR" /debootstrap/debootstrap --second-stage
# Debootstrap may unmount these filesystems during its second-stage cleanup.
mount_rootfs_pseudofs

cat > "$ROOTFS_DIR/etc/apt/sources.list" <<EOF
deb https://deb.debian.org/debian $SUITE main
deb https://deb.debian.org/debian $SUITE-updates main
deb https://security.debian.org/debian-security $SUITE-security main
EOF

chroot "$ROOTFS_DIR" apt-get update
case "$SUITE" in
    bookworm)
        ABI_PACKAGES="libasound2 libssl3"
        ;;
    *)
        ABI_PACKAGES="libasound2t64 libssl3t64"
        ;;
esac
# native-hardware.sh sets the clock with chrony. The battery, the sound and the modem need
# pd-mapper, and with it comes libqrtr1 for the modem's helpers.
chroot "$ROOTFS_DIR" env DEBIAN_FRONTEND=noninteractive apt-get install -y \
    $(sh "$SCRIPT_DIR/install-runtime.sh" "" --packages) \
    systemd-sysv udev kmod util-linux dbus-x11 chrony protection-domain-mapper $ABI_PACKAGES

sh "$SCRIPT_DIR/install-runtime.sh" "$ROOTFS_DIR"
chroot "$ROOTFS_DIR" glib-compile-schemas /usr/share/glib-2.0/schemas
install -D -m 0755 "$ROOT_DIR/target/$TARGET/release/mobile-os-shell" \
    "$ROOTFS_DIR/usr/local/bin/mobile-os-shell"
install -D -m 0755 "$SCRIPT_DIR/update-userspace.sh" \
    "$ROOTFS_DIR/usr/local/sbin/mobile-os-update"
install -D -m 0644 "$SCRIPT_DIR/mobile-os-shell.service" \
    "$ROOTFS_DIR/etc/systemd/system/mobile-os-shell.service"
install -D -m 0644 "$SCRIPT_DIR/Xwrapper.config" \
    "$ROOTFS_DIR/etc/X11/Xwrapper.config"
sh "$SCRIPT_DIR/install-native.sh" "$ROOTFS_DIR"

if [ ! -x "$ROOTFS_DIR/lib/ld-linux-aarch64.so.1" ]; then
    echo "error: rootfs lacks the AArch64 dynamic loader" >&2
    exit 1
fi
chroot "$ROOTFS_DIR" /lib/ld-linux-aarch64.so.1 --verify /usr/local/bin/mobile-os-shell
chroot "$ROOTFS_DIR" /lib/ld-linux-aarch64.so.1 --list /usr/local/bin/mobile-os-shell \
    > "$OUTPUT_DIR/shell-library-check.txt"

chroot "$ROOTFS_DIR" useradd --uid 1000 --create-home --comment "Mobile User" --shell /bin/sh mobile
for group in video render input audio; do
    if chroot "$ROOTFS_DIR" getent group "$group" >/dev/null 2>&1; then
        chroot "$ROOTFS_DIR" usermod --append --groups "$group" mobile
    fi
done

systemctl --root="$ROOTFS_DIR" enable dbus.service
systemctl --root="$ROOTFS_DIR" enable NetworkManager.service
systemctl --root="$ROOTFS_DIR" enable bluetooth.service
systemctl --root="$ROOTFS_DIR" enable ModemManager.service
systemctl --root="$ROOTFS_DIR" enable mobile-os-shell.service
systemctl --root="$ROOTFS_DIR" enable mobile-os-power-keys.service
systemctl --root="$ROOTFS_DIR" enable mobile-os-clock.service
systemctl --root="$ROOTFS_DIR" set-default graphical.target

printf '%s\n' 'mobile-os-oneplus12' > "$ROOTFS_DIR/etc/hostname"
cat > "$ROOTFS_DIR/etc/hosts" <<'EOF'
127.0.0.1 localhost
127.0.1.1 mobile-os-oneplus12
::1 localhost ip6-localhost ip6-loopback
EOF

rm -f "$ROOTFS_DIR/etc/machine-id"
touch "$ROOTFS_DIR/etc/machine-id"
rm -f "$ROOTFS_DIR/var/lib/dbus/machine-id"
mkdir -p "$ROOTFS_DIR/var/lib/dbus"
ln -s /etc/machine-id "$ROOTFS_DIR/var/lib/dbus/machine-id"
chroot "$ROOTFS_DIR" apt-get clean
find "$ROOTFS_DIR/var/lib/apt/lists" -mindepth 1 -maxdepth 1 -type f -delete
cleanup
trap - EXIT HUP INT TERM
tar --numeric-owner -C "$ROOTFS_DIR" --use-compress-program="pigz -p 8" -cf "$ARCHIVE" .

echo "Built ARM64 Debian root filesystem:"
echo "  $ARCHIVE"
echo "This is a rootfs archive, not a boot image. No phone partitions were changed."
