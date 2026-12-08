#!/bin/bash
# Tests for the Linux virtual-phone launcher (scripts/virtual-phone.sh).
set -euo pipefail

script_dir=$(cd -- "$(dirname -- "$0")" && pwd)
launcher=$script_dir/virtual-phone.sh
bash -n "$launcher"

for tool in qemu-img qemu-io sha256sum; do
    command -v "$tool" >/dev/null || { echo "error: missing $tool" >&2; exit 1; }
done

dir=$(mktemp -d /tmp/virtual-phone-test-XXXXXX)
holder_pid=
cleanup() {
    [[ -z $holder_pid ]] || kill "$holder_pid" 2>/dev/null || true
    rm -rf "$dir"
}
trap cleanup EXIT

disk=$dir/mobile-os.qcow2
qemu-img create -q -f qcow2 "$disk" 16M
qemu-io -f qcow2 -c 'write -P 0x11 0 4096' "$disk" >/dev/null

"$launcher" checkpoint -d "$dir" -n test
qemu-io -f qcow2 -c 'write -P 0x22 0 4096' "$disk" >/dev/null
"$launcher" restore -d "$dir" -n test
qemu-io -f qcow2 -c 'read -P 0x11 0 4096' "$disk" >/dev/null \
    || { echo 'FAIL: checkpoint did not restore original disk contents' >&2; exit 1; }

# A guest-held write lock must reject offline snapshots.
coproc holder { qemu-io -f qcow2 "$disk" >/dev/null 2>&1; }
holder_pid=$holder_PID
sleep 0.5
if "$launcher" restore -d "$dir" -n test 2>/dev/null; then
    echo 'FAIL: launcher accepted a locked disk' >&2
    exit 1
fi
exec {holder[1]}>&-
wait "$holder_pid" 2>/dev/null || true
holder_pid=

if "$launcher" checkpoint -d "$dir" -n '../invalid' 2>/dev/null; then
    echo 'FAIL: invalid checkpoint name was accepted' >&2
    exit 1
fi

# Boot-asset verification: valid bundle passes, tampering fails.
printf 'kernel' > "$dir/kernel.gz"
printf 'initrd' > "$dir/initrd.img"
(cd "$dir" && sha256sum kernel.gz initrd.img mobile-os.qcow2 > SHA256SUMS)
"$launcher" check -d "$dir" >/dev/null
printf 'tampered' > "$dir/kernel.gz"
if "$launcher" check -d "$dir" >/dev/null 2>&1; then
    echo 'FAIL: tampered kernel.gz was accepted' >&2
    exit 1
fi

printf 'kernel' > "$dir/kernel.gz"
mkdir "$dir/bin"
cat > "$dir/bin/qemu-system-aarch64" <<'EOF'
#!/bin/sh
if [ "$1" = "-audiodev" ] && [ "$2" = "help" ]; then
    echo pipewire
else
    printf '%s\n' "$@" > "$QEMU_LOG"
fi
EOF
chmod +x "$dir/bin/qemu-system-aarch64"
export PATH="$dir/bin:$PATH" QEMU_LOG="$dir/qemu.log"
"$launcher" run -d "$dir"
grep -qx 'gtk,zoom-to-fit=on' "$QEMU_LOG" \
    || { echo 'FAIL: graphical display must scale to fit' >&2; exit 1; }
"$launcher" run -H -d "$dir"
grep -qx 'none' "$QEMU_LOG" \
    || { echo 'FAIL: headless display must remain disabled' >&2; exit 1; }

if "$launcher" run -d "$dir" -s 4444 -p 4444 2>/dev/null; then
    echo 'FAIL: equal SSH/monitor ports were accepted' >&2
    exit 1
fi

echo 'PASS: launcher syntax, checkpoint/restore data integrity, locked disk, invalid-name, checksum and port validation.'
