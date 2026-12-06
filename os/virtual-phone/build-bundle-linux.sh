#!/bin/bash
# Produce the virtual-phone boot bundle on a Linux x86_64 host by running
# build-image.sh inside the provisioned ARM64 build root (qemu-user binfmt).
# The build root satisfies build-image.sh's native-aarch64 and installed-app
# requirements; QEMU_UNAME makes uname -r match the build root's kernel.
set -euo pipefail

build_root=${1:?usage: build-bundle-linux.sh BUILD_ROOT OUTPUT_DIR SHELL_BINARY [SSH_PUBLIC_KEY]}
output=${2:?output directory required}
binary=${3:?ARM64 shell binary required}
public_key=${4:-}

[[ $(id -u) == 0 ]] || { echo 'error: run as root' >&2; exit 1; }
source_dir=$(cd -- "$(dirname -- "$0")/../.." && pwd)
build_root=$(cd -- "$build_root" && pwd)
[[ -x $build_root/usr/bin/uname ]] || { echo "error: not a build root: $build_root" >&2; exit 1; }
[[ -f $binary ]] || { echo "error: missing shell binary: $binary" >&2; exit 1; }
[[ ! -e $output ]] || { echo "error: output exists: $output" >&2; exit 1; }
grep -qs 'flags:.*F' /proc/sys/fs/binfmt_misc/qemu-aarch64 \
    || { echo 'error: qemu-user-static fix-binary binfmt for aarch64 is required' >&2; exit 1; }

kernels=("$build_root"/boot/vmlinuz-*)
[[ ${#kernels[@]} -eq 1 && -f ${kernels[0]} ]] \
    || { echo 'error: build root must contain exactly one kernel' >&2; exit 1; }
kernel_release=${kernels[0]##*/vmlinuz-}

mkdir -p "$output"
output=$(cd -- "$output" && pwd)

mounted=()
cleanup() {
    local m
    for ((m = ${#mounted[@]} - 1; m >= 0; m--)); do
        umount "${mounted[m]}" 2>/dev/null || umount -l "${mounted[m]}" || true
    done
    rmdir "$build_root/src" "$build_root/out" 2>/dev/null || true
}
trap cleanup EXIT

mkdir -p "$build_root/src" "$build_root/out"
for fs in proc sys dev dev/pts; do
    mount --bind "/$fs" "$build_root/$fs"
    mounted+=("$build_root/$fs")
done
mount --bind -o ro "$source_dir" "$build_root/src"
mounted+=("$build_root/src")
mount --bind "$output" "$build_root/out"
mounted+=("$build_root/out")

binary_tmp=$build_root/tmp/mobile-os-shell.build
cp "$binary" "$binary_tmp"
key_args=()
if [[ -n $public_key ]]; then
    cp "$public_key" "$build_root/tmp/bundle-key.pub"
    key_args=(/tmp/bundle-key.pub)
fi

QEMU_UNAME=$kernel_release LC_ALL=C.UTF-8 chroot "$build_root" \
    bash /src/os/virtual-phone/build-image.sh /out/bundle /tmp/mobile-os-shell.build "${key_args[@]}"

rm -f "$binary_tmp" "$build_root/tmp/bundle-key.pub"
echo "Bundle exported: $output/bundle"
