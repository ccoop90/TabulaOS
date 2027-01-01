#!/bin/sh
# Starts Bluetooth: the kernel's part, the chip with its firmware (bluetooth-chip.py), and BlueZ.
set -u
root=${TABULA_BLUETOOTH_ROOT:-/usr/local/lib/tabula-bluetooth}
system=${TABULA_BLUETOOTH_SYSTEM:-}
user=${TABULA_USER:-mobile}
# Settings keeps a file here for as long as Bluetooth is switched on.
wanted=$system/home/$user/.local/share/mobile-os-shell/bluetooth-on
firmware=$system/run/tabula-bluetooth/firmware
address=$system/vendor/firmware/wlan/qca_cld/kiwi_v2/wlan_mac.bin

say() { echo "tabula-bluetooth: $*"; }
die() { say "$*"; exit 1; }

partition() {
    for entry in "$system"/sys/class/block/*/uevent; do
        if grep -qx "PARTNAME=$1" "$entry"; then
            entry=${entry%/uevent}
            echo "$system/dev/${entry##*/}"
            return
        fi
    done
    return 1
}

while read -r module; do
    name=$(echo "${module%.ko}" | tr - _)
    [ -d "$system/sys/module/$name" ] || insmod "$root/modules/$module" || die "could not load $module"
done < "$root/modules/order"

slot=$(sed -n 's/.*androidboot.slot_suffix = "\(_[ab]\)".*/\1/p' "$system/proc/bootconfig")
mkdir -p "$firmware"
if [ ! -d "$firmware/image" ]; then
    device=$(partition "bluetooth${slot:-_a}") || die "the firmware is missing"
    mount -t vfat -o ro,shortname=lower "$device" "$firmware" || die "could not open the firmware"
fi
if ! pgrep -f bluetooth-chip.py > /dev/null; then
    setsid sh -c 'for attempt in 1 2 3 4 5; do python3 -B "$0" "$1" "$2"; sleep 5; done' \
        "$root/bin/bluetooth-chip.py" "$firmware/image" "$address" \
        > "$system/run/tabula-bluetooth/chip.log" 2>&1 < /dev/null &
fi
tries=0
until [ -e "$system/sys/class/bluetooth/hci0" ]; do
    tries=$((tries + 1))
    [ "$tries" -le 100 ] || die "the chip did not start"
    sleep 0.2
done
# Off until somebody switches it on, so nobody can see the phone.
if ! pgrep -x bluetoothd > /dev/null; then
    setsid sh -c 'while :; do "$0" -n -f "$1"; sleep 5; done' \
        "${TABULA_BLUETOOTHD:-/usr/libexec/bluetooth/bluetoothd}" "$root/main.conf" \
        > "$system/run/tabula-bluetooth/bluez.log" 2>&1 < /dev/null &
fi
if [ -e "$wanted" ]; then
    tries=0
    until timeout 5 bluetoothctl power on > /dev/null 2>&1; do
        tries=$((tries + 1))
        [ "$tries" -le 10 ] || die "could not switch it on"
        sleep 1
    done
fi
say "started"
