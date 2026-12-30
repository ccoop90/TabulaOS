#!/bin/bash
# Provision the ARM64 Ubuntu noble build root used to produce the virtual-phone
# boot bundle on a Linux x86_64 host. Requires root, debootstrap and
# qemu-user-static with fix-binary (F) binfmt registration.
# The resulting directory is the "ARM64 build guest" filesystem: build-image.sh
# runs inside it (chroot) and exports its installed packages into the image.
set -euo pipefail

root=${1:?usage: provision-build-root.sh TARGET_DIR}
mirror=${2:-http://ports.ubuntu.com/ubuntu-ports}
source_dir=$(cd -- "$(dirname -- "$0")/../.." && pwd)

[[ $(id -u) == 0 ]] || { echo 'error: run as root' >&2; exit 1; }
command -v debootstrap >/dev/null || { echo 'error: install debootstrap' >&2; exit 1; }
grep -qs 'flags:.*F' /proc/sys/fs/binfmt_misc/qemu-aarch64 \
    || { echo 'error: qemu-user-static fix-binary binfmt for aarch64 is required' >&2; exit 1; }
[[ ! -e $root ]] || { echo "error: target exists: $root" >&2; exit 1; }

mkdir -p "$root"
root=$(cd "$root" && pwd)

mounted=()
cleanup() {
    local m
    for ((m = ${#mounted[@]} - 1; m >= 0; m--)); do
        umount "${mounted[m]}" 2>/dev/null || umount -l "${mounted[m]}" || true
    done
    rm -f "$root/usr/sbin/policy-rc.d"
}
trap cleanup EXIT

debootstrap --arch=arm64 noble "$root" "$mirror"

cat > "$root/etc/apt/sources.list" <<EOF
deb $mirror noble main universe
deb $mirror noble-updates main universe
deb $mirror noble-security main universe
EOF

# No services may start inside the chroot during package configuration.
printf '#!/bin/sh\nexit 101\n' > "$root/usr/sbin/policy-rc.d"
chmod +x "$root/usr/sbin/policy-rc.d"

for fs in proc sys dev dev/pts; do
    mount --bind "/$fs" "$root/$fs"
    mounted+=("$root/$fs")
done

run() { DEBIAN_FRONTEND=noninteractive LC_ALL=C.UTF-8 chroot "$root" "$@"; }

run apt-get update
# Core system, kernel and image-export tools.
run apt-get install -y \
    systemd systemd-sysv systemd-resolved systemd-timesyncd udev dbus \
    dbus-user-session polkitd sudo locales tzdata ca-certificates \
    linux-image-virtual initramfs-tools \
    e2fsprogs qemu-utils binutils pigz mount tar
# QEMU's ARM virt RTC driver is in the extra modules package. Include it in
# the initramfs so the guest clock is correct before HTTPS clients start.
kernels=("$root"/boot/vmlinuz-*)
[[ ${#kernels[@]} -eq 1 && -f ${kernels[0]} ]] \
    || { echo 'error: build root must contain exactly one kernel' >&2; exit 1; }
kernel_release=${kernels[0]##*/vmlinuz-}
run apt-get install -y "linux-modules-extra-$kernel_release"
printf 'rtc-pl031\n' >> "$root/etc/initramfs-tools/modules"
run update-initramfs -u -k "$kernel_release"
# The session, the shell and its apps.
run apt-get install -y \
    $(sh "$source_dir/os/oneplus12/install-runtime.sh" "" --packages) \
    python3-gi-cairo openssh-server openssh-client
# Build tools and development libraries; these also serve as the
# cross-compilation sysroot for building the shell on the host.
run apt-get install -y \
    build-essential pkg-config curl git \
    libx11-dev libxcursor-dev libgl1-mesa-dev libegl1-mesa-dev \
    libpulse-dev libasound2-dev libssl-dev \
    libwayland-dev wayland-protocols libxkbcommon-dev
run apt-get clean

sed -i 's/^# *en_US.UTF-8 UTF-8/en_US.UTF-8 UTF-8/' "$root/etc/locale.gen"
run locale-gen
printf 'LANG=en_US.UTF-8\n' > "$root/etc/default/locale"

echo "ARM64 build root ready: $root"
