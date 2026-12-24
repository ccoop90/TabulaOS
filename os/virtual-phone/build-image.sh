#!/bin/bash
# Export installed ARM64 runtime packages, never homes or development sources.
set -euo pipefail

source_dir=$(cd -- "$(dirname -- "$0")/../.." && pwd)
output=${1:?usage: build-image.sh OUTPUT_DIR SHELL_BINARY [SSH_PUBLIC_KEY]}
binary=${2:?ARM64 shell binary required}
public_key=${3:-}
kernel=$(uname -r)

if [[ $(uname -m) != aarch64 || $(id -u) != 0 ]]; then
    echo "error: run as root in the native ARM64 build VM" >&2
    exit 1
fi
for tool in mkfs.ext4 mount tar chroot qemu-img readelf strip cpio lsinitramfs; do
    command -v "$tool" >/dev/null || { echo "error: missing $tool" >&2; exit 1; }
done
has_rtc_driver() {
    local initrd=$1
    # Uncompressed newc images can be listed directly, avoiding the slow
    # per-header scan in unmkinitramfs. Fall back for compressed/concatenated images.
    cpio -it --quiet < "$initrd" 2>/dev/null | grep 'rtc-pl031\.ko' >/dev/null \
        || lsinitramfs "$initrd" | grep 'rtc-pl031\.ko' >/dev/null
}
if ! has_rtc_driver "/boot/initrd.img-$kernel"; then
    echo "error: initramfs is missing the QEMU ARM RTC driver rtc-pl031" >&2
    exit 1
fi
readelf -h "$binary" | grep -q 'Machine:.*AArch64'
if ! grep -a -q '/usr/local/lib/mobile-os-shell/assets' "$binary"; then
    echo "error: rebuild with MAKEPAD_PACKAGE_DIR=/usr/local/lib/mobile-os-shell/assets cargo build" >&2
    exit 1
fi
for app in Xorg xinit openbox dunst xdotool wmctrl onboard paplay nmcli bluetoothctl mmcli blueman-manager thunar lollypop gnome-maps \
    gnote gnome-calculator gthumb gnome-calls chatty cheese geary epiphany gnome-control-center gnome-calendar gnome-clocks gnome-weather; do
    command -v "$app" >/dev/null || { echo "error: missing app/runtime $app" >&2; exit 1; }
done
[[ -x /usr/bin/paplay ]] || { echo "error: /usr/bin/paplay is missing (pulseaudio-utils)" >&2; exit 1; }
[[ -r /usr/share/sounds/freedesktop/stereo/alarm-clock-elapsed.oga ]] || {
    echo "error: Clock alert sound is missing (sound-theme-freedesktop)" >&2
    exit 1
}
/usr/bin/python3 -c 'import gi; gi.require_version("Gtk", "3.0"); from gi.repository import Gtk' || {
    echo "error: Clock alert presenter requires Python GI and GTK 3" >&2
    exit 1
}
[[ ! -e $output ]] || { echo "error: output exists: $output" >&2; exit 1; }
mkdir -p "$output/rootfs"
output=$(cd "$output" && pwd)
root=$output/rootfs
raw=$output/mobile-os.raw
mounted=false
cleanup() {
    if $mounted; then umount "$root"; fi
}
trap cleanup EXIT
truncate -s 16G "$raw"
mkfs.ext4 -q -F -L mobile-os "$raw"
mount -o loop "$raw" "$root"
mounted=true

# /usr holds packaged programs, libraries, fonts and their license notices.
# /etc is deliberately allowlisted: no SSH keys, passwords, Wi-Fi or app accounts.
system_paths=(usr bin sbin lib)
[[ ! -e /lib64 ]] || system_paths+=(lib64)
tar -C / --exclude=usr/local --exclude=usr/src -cf - "${system_paths[@]}" \
    | tar -C "$root" -xf -
for path in alternatives ld.so.conf ld.so.conf.d ld.so.cache pam.d security \
    dbus-1 fonts X11 xdg gtk-2.0 gtk-3.0 onboard pulse alsa \
    login.defs nsswitch.conf protocols services shells; do
    if [[ -e /etc/$path ]]; then
        mkdir -p "$root/etc"
        cp -a "/etc/$path" "$root/etc/"
    fi
done
mkdir -p "$root"/{dev,proc,sys,run,tmp,home,mnt,media,root,opt,boot} \
    "$root/var/lib/dpkg" "$root/var/log" "$root/var/tmp" "$root/etc/ssl" \
    "$root/etc/systemd/system"
mkdir -p "$root/etc/skel"
chmod 1777 "$root/tmp" "$root/var/tmp"
chmod 700 "$root/root"
cp -a /etc/ssl/certs "$root/etc/ssl/"
cp -a /var/lib/dpkg/. "$root/var/lib/dpkg/"
install -m 0644 /etc/passwd "$root/etc/passwd"
install -m 0644 /etc/group "$root/etc/group"
# Keep package service accounts, but do not carry any interactive build user.
awk -F: '$3 < 1000 || $3 == 65534' "$root/etc/passwd" > "$root/etc/passwd.new"
mv "$root/etc/passwd.new" "$root/etc/passwd"
awk -F: '$3 < 1000 || $3 == 65534' "$root/etc/group" > "$root/etc/group.new"
mv "$root/etc/group.new" "$root/etc/group"
awk -F: '{print $1 ":*:20000:0:99999:7:::"}' "$root/etc/passwd" > "$root/etc/shadow"
chmod 600 "$root/etc/shadow"
chroot "$root" useradd --create-home --comment "Mobile User" --shell /bin/bash mobile
for group in video render input audio tty systemd-journal; do
    if chroot "$root" getent group "$group" >/dev/null; then
        chroot "$root" usermod -aG "$group" mobile
    fi
done
chroot "$root" passwd -l mobile

install -D -m 0755 "$binary" "$root/usr/local/bin/mobile-os-shell"
strip --strip-debug "$root/usr/local/bin/mobile-os-shell"
mkdir -p "$root/usr/local/lib/mobile-os-shell/assets/makepad_widgets"
cp -a "$source_dir/makepad/widgets/resources" \
    "$root/usr/local/lib/mobile-os-shell/assets/makepad_widgets/"
sh "$source_dir/os/oneplus12/install-runtime.sh" "$root"
install -m 0755 "$source_dir/os/virtual-phone/mobile-os-session.sh" \
    "$root/usr/local/lib/mobile-os-shell/mobile-os-session.sh"
install -m 0644 "$source_dir/os/virtual-phone/openbox.xml" \
    "$root/usr/local/lib/mobile-os-shell/openbox.xml"
install -m 0644 "$source_dir/os/virtual-phone/mobile-os-session.service" \
    "$root/etc/systemd/system/mobile-os-session.service"
for app in mobile-os-shell; do
    readelf -h "$root/usr/local/bin/$app" 2>/dev/null | grep -q 'Machine:.*AArch64' \
        || readelf -h "$root$(readlink "$root/usr/local/bin/$app")" | grep -q 'Machine:.*AArch64'
done

cat > "$root/etc/os-release" <<'EOF'
NAME="Mobile OS"
PRETTY_NAME="Mobile OS ARM64"
ID=mobile-os
ID_LIKE=ubuntu
VERSION_ID="0.1"
EOF
printf 'mobile-os\n' > "$root/etc/hostname"
printf '127.0.0.1 localhost\n127.0.1.1 mobile-os\n::1 localhost\n' > "$root/etc/hosts"
printf '/dev/vda / ext4 defaults 0 1\n' > "$root/etc/fstab"
ln -s /usr/share/zoneinfo/UTC "$root/etc/localtime"
printf 'allowed_users=anybody\nneeds_root_rights=yes\n' > "$root/etc/X11/Xwrapper.config"
mkdir -p "$root/etc/NetworkManager/conf.d" "$root/etc/apt/apt.conf.d" \
    "$root/etc/apt/preferences.d" "$root/var/lib/dbus"
printf '[main]\nplugins=keyfile\n' > "$root/etc/NetworkManager/NetworkManager.conf"
printf '[keyfile]\nunmanaged-devices=none\n' \
    > "$root/etc/NetworkManager/conf.d/10-globally-managed-devices.conf"
ln -s /run/systemd/resolve/stub-resolv.conf "$root/etc/resolv.conf"
printf 'deb [signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] https://ports.ubuntu.com/ubuntu-ports noble main universe\n' > "$root/etc/apt/sources.list"
printf 'deb [signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] https://ports.ubuntu.com/ubuntu-ports noble-updates main universe\ndeb [signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] https://ports.ubuntu.com/ubuntu-ports noble-security main universe\n' >> "$root/etc/apt/sources.list"
: > "$root/etc/machine-id"
ln -s /etc/machine-id "$root/var/lib/dbus/machine-id"
# Only enable the dedicated session, not copied desktop/autologin configuration.
find "$root/etc/systemd/system" -type l -delete
for service in lightdm.service display-manager.service snapd.service snapd.socket \
    mobile-os-shell.service getty@tty1.service; do
    ln -s /dev/null "$root/etc/systemd/system/$service"
done
systemctl --root="$root" enable mobile-os-clock.service mobile-os-session.service NetworkManager.service \
    bluetooth.service ModemManager.service systemd-resolved.service systemd-timesyncd.service
systemctl --root="$root" set-default graphical.target

if [[ -n $public_key ]]; then
    ssh-keygen -l -f "$public_key" >/dev/null
    install -d -m 0700 "$root/home/mobile/.ssh"
    install -m 0600 "$public_key" "$root/home/mobile/.ssh/authorized_keys"
    chroot "$root" chown -R mobile:mobile /home/mobile/.ssh
    mkdir -p "$root/etc/ssh/sshd_config.d"
    cat > "$root/etc/ssh/sshd_config" <<'EOF'
Include /etc/ssh/sshd_config.d/*.conf
PasswordAuthentication no
KbdInteractiveAuthentication no
PermitRootLogin no
UsePAM yes
AllowUsers mobile
Subsystem sftp /usr/lib/openssh/sftp-server
EOF
    mkdir -p "$root/etc/systemd/system/ssh.service.d"
    printf '[Service]\nExecStartPre=\nExecStartPre=/usr/bin/ssh-keygen -A\nExecStartPre=/usr/sbin/sshd -t\n' \
        > "$root/etc/systemd/system/ssh.service.d/hostkeys.conf"
    systemctl --root="$root" enable ssh.service
fi
cp -L "/boot/vmlinuz-$kernel" "$output/kernel.gz"
cp -L "/boot/initrd.img-$kernel" "$output/initrd.img"
cat > "$output/build-info.txt" <<EOF
Mobile OS ARM64 standalone QEMU image
Kernel: $kernel
Build: $(date -u +%FT%TZ)
Base runtime: $(. /etc/os-release; echo "$PRETTY_NAME")
No desktop session, cloud-init seed, homes or development checkout are required.
Mobile user passwords are locked. Optional SSH uses only the supplied public key.
EOF
sync
umount "$root"
mounted=false
rmdir "$root"
qemu-img convert -f raw -O qcow2 "$raw" "$output/mobile-os.qcow2"
qemu-img check "$output/mobile-os.qcow2"
rm "$raw"
(cd "$output"; sha256sum kernel.gz initrd.img mobile-os.qcow2 > SHA256SUMS)
echo "Boot bundle ready: $output"
