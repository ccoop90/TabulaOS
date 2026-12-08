#!/bin/bash
# Standalone Mobile OS ARM64 virtual phone; not a Snapdragon hardware emulator.
# Linux equivalent of virtual-phone.ps1 / mobile-os-qemu.ps1.
# Boots the packaged disk directly, without the old Ubuntu desktop/build VM.
# Shut down the guest before checkpoint or restore. SSH is public-key only.
set -euo pipefail

usage() {
    cat >&2 <<'EOF'
usage: virtual-phone.sh [run|check|ssh|checkpoint|restore] [options]

actions:
  run         boot the virtual phone (default)
  check       verify the boot bundle and immutable boot-asset checksums
  ssh         connect with the bundle's private key on 127.0.0.1:SSH_PORT
  checkpoint  create an offline qcow2 snapshot (guest must be shut down)
  restore     apply an offline qcow2 snapshot (guest must be shut down)

options:
  -d DIR    boot bundle directory (default: ~/mobile-os-qemu, or the
            script directory when mobile-os.qcow2 sits beside the script)
  -m MB     guest memory in MB (default: 6144)
  -c CPUS   guest CPU count (default: 4)
  -s PORT   loopback SSH forward port (default: 2224)
  -p PORT   loopback QEMU monitor port (default: 4444)
  -n NAME   checkpoint name (default: baseline)
  -H        headless run (no display window)
EOF
    exit 2
}

script_dir=$(cd -- "$(dirname -- "$0")" && pwd)
if [[ -f $script_dir/mobile-os.qcow2 ]]; then
    dir=$script_dir
else
    dir=$HOME/mobile-os-qemu
fi
memory=6144
cpus=4
ssh_port=2224
monitor_port=4444
checkpoint_name=baseline
headless=false

action=run
if [[ $# -gt 0 && $1 != -* ]]; then
    action=$1
    shift
fi
case $action in run|check|ssh|checkpoint|restore) ;; *) usage ;; esac

while getopts 'd:m:c:s:p:n:H' opt; do
    case $opt in
        d) dir=$OPTARG ;;
        m) memory=$OPTARG ;;
        c) cpus=$OPTARG ;;
        s) ssh_port=$OPTARG ;;
        p) monitor_port=$OPTARG ;;
        n) checkpoint_name=$OPTARG ;;
        H) headless=true ;;
        *) usage ;;
    esac
done
shift $((OPTIND - 1))
[[ $# -eq 0 ]] || usage

for port in "$ssh_port" "$monitor_port"; do
    [[ $port =~ ^[0-9]+$ ]] && ((port >= 1024 && port <= 65535)) \
        || { echo 'error: ports must be between 1024 and 65535' >&2; exit 1; }
done
[[ $ssh_port -ne $monitor_port ]] \
    || { echo 'error: SSH and monitor ports must differ' >&2; exit 1; }
[[ $memory =~ ^[0-9]+$ && $memory -ge 1024 && $cpus =~ ^[0-9]+$ && $cpus -ge 1 ]] \
    || { echo 'error: use at least 1024 MB RAM and one CPU' >&2; exit 1; }

disk=$dir/mobile-os.qcow2

case $action in
    ssh)
        exec ssh -i "$dir/id_ed25519" \
            -o "UserKnownHostsFile=$dir/known_hosts" \
            -o StrictHostKeyChecking=accept-new \
            -p "$ssh_port" mobile@127.0.0.1
        ;;
    checkpoint|restore)
        [[ $checkpoint_name =~ ^[a-zA-Z0-9][a-zA-Z0-9_-]{0,63}$ ]] || {
            echo 'error: checkpoint name must contain only letters, numbers, underscores, and hyphens' >&2
            exit 1
        }
        [[ -f $disk ]] || { echo "error: disk missing: $disk" >&2; exit 1; }
        operation=-c
        [[ $action == restore ]] && operation=-a
        # qemu-img takes the qcow2 write lock itself and fails if the guest
        # still holds it; no separate lock probe is needed.
        qemu-img snapshot "$operation" "$checkpoint_name" "$disk" \
            || { echo 'error: offline snapshot failed; shut down the VM first.' >&2; exit 1; }
        exit 0
        ;;
esac

# run / check: validate the bundle before any boot.
for name in mobile-os.qcow2 kernel.gz initrd.img SHA256SUMS; do
    [[ -f $dir/$name ]] || {
        echo "error: boot bundle file missing: $name. Build it with os/virtual-phone/build-image.sh." >&2
        exit 1
    }
done
# The root disk is writable and changes after boot; verify immutable boot assets.
for name in kernel.gz initrd.img; do
    entry=$(grep -E "^[a-f0-9]{64}  $name\$" "$dir/SHA256SUMS" || true)
    [[ $(printf '%s\n' "$entry" | grep -c .) -eq 1 ]] \
        || { echo "error: missing or duplicate checksum: $name" >&2; exit 1; }
    (cd "$dir" && printf '%s\n' "$entry" | sha256sum --check --quiet --strict -) \
        || { echo "error: checksum mismatch: $name" >&2; exit 1; }
done
if [[ $action == check ]]; then
    echo 'PASS: ARM64 standalone boot bundle and boot-asset checksums.'
    exit 0
fi

command -v qemu-system-aarch64 >/dev/null \
    || { echo 'error: install qemu-system-aarch64 first (package qemu-system-arm)' >&2; exit 1; }
display=gtk,zoom-to-fit=on
$headless && display=none
# Prefer PipeWire (Mint/Ubuntu default), falling back to PulseAudio.
audiodev=pipewire
if ! qemu-system-aarch64 -audiodev help 2>/dev/null | grep -qx pipewire; then
    audiodev=pa
fi
exec qemu-system-aarch64 \
    -name 'Mobile OS ARM64' \
    -machine virt \
    -accel tcg,thread=multi \
    -cpu max \
    -m "$memory" \
    -smp "$cpus" \
    -kernel "$dir/kernel.gz" \
    -initrd "$dir/initrd.img" \
    -append 'root=/dev/vda rw rootwait console=ttyAMA0 net.ifnames=0 quiet' \
    -drive "file=$disk,if=virtio,format=qcow2" \
    -netdev "user,id=n0,hostfwd=tcp:127.0.0.1:$ssh_port-:22" \
    -device virtio-net-pci,netdev=n0 \
    -device virtio-gpu-pci,xres=448,yres=1000 \
    -device qemu-xhci \
    -device usb-tablet \
    -device usb-kbd \
    -audiodev "$audiodev,id=snd0" \
    -device intel-hda \
    -device hda-duplex,audiodev=snd0 \
    -display "$display" \
    -serial "file:$dir/serial.log" \
    -monitor "tcp:127.0.0.1:$monitor_port,server=on,wait=off"
