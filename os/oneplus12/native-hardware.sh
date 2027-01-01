#!/bin/sh
# Starts hardware that Android normally starts, using the firmware on the phone.
# It runs after the desktop, so a failure here cannot keep the screen dark.
set -u

say() {
    echo "[$(cut -d' ' -f1 /proc/uptime)] $*"
}

partition() {
    for entry in /sys/class/block/*/uevent; do
        if grep -qx "PARTNAME=$1" "$entry"; then
            entry=${entry%/uevent}
            echo "/dev/${entry##*/}"
            return
        fi
    done
    return 1
}

if [ "${1:-}" = confirm-boot ]; then
    set -e
    grep -qx 'androidboot\.slot_suffix = "_a"' /proc/bootconfig
    test -c /dev/input/tabula-touch
    grep -qx pmic_pwrkey /sys/class/input/event*/device/name
    # qbootctl updates every A/B pair it can see. Expose only the boot pair
    # on this devtmpfs, not the firmware partitions on other UFS disks.
    labels=/dev/disk/by-partlabel
    mkdir -p /dev/disk
    mkdir "$labels"
    for name in boot_a boot_b; do
        device=$(partition "$name")
        test -b "$device"
        ln -s "$device" "$labels/$name"
    done
    test "$(qbootctl -a)" = 'Active slot: _a'
    test "$(qbootctl -b a)" = 'SLOT _a: is marked bootable'
    case "$(qbootctl -n a)" in
        'SLOT _a: is marked successful') ;;
        'SLOT _a: is not marked successful')
            qbootctl -m a
            test "$(qbootctl -n a)" = 'SLOT _a: is marked successful'
            ;;
        *) exit 1 ;;
    esac
    touch /run/tabula-boot-ok
    exit 0
fi

# The two slots can hold different firmware. Use the one that belongs to the
# security software this slot was started with.
slot=$(sed -n 's/.*androidboot.slot_suffix = "\(_[ab]\)".*/\1/p' /proc/bootconfig)
slot=${slot:-_a}
mkdir -p /vendor/firmware_mnt /vendor/dsp
mount -t vfat -o ro,shortname=lower "$(partition "modem$slot")" /vendor/firmware_mnt
mount -t ext4 -o ro "$(partition "dsp$slot")" /vendor/dsp
say "slot $slot, $(ls /vendor/firmware_mnt/image 2>/dev/null | wc -l) firmware files"
# Wi-Fi calibration is specific to this phone model and is kept separately.
search=/sys/module/firmware_class/parameters/path
printf '/odm/etc/wifi,%s' "$(sed 's/,*$//' "$search")" > "$search"

# The clock chip cannot be set, so start_network keeps the difference to the right time.
# A much earlier time means that the chip was reset since then. In a subshell, because a
# damaged file would end this script.
clock_chip=/sys/class/rtc/rtc0/since_epoch
clock_offset=/var/lib/tabula-clock
(
    [ -s "$clock_offset" ] || exit 0
    time=$(($(cat "$clock_chip") + $(cat "$clock_offset")))
    [ "$time" -le "$(($(date +%s) - 3600))" ] || date -s "@$time" > /dev/null
)

# Starts a program again if it ends, but not forever.
keep() {
    for attempt in 1 2 3 4 5; do
        "$@"
        say "$1 ended with $?"
        sleep 5
    done
}

# The charger and battery are managed by the audio processor (ADSP).
start_battery() {
    # Ubuntu's pd-mapper looks only in updates/ when, as here, the firmware
    # name has no folder. Without it, the kernel never sees the audio service.
    mkdir -p /usr/lib/firmware/updates
    for list in /vendor/firmware_mnt/image/*.jsn; do
        ln -sf "$list" /usr/lib/firmware/updates/
    done
    keep pd-mapper &
    for processor in /sys/class/remoteproc/*; do
        case "$(cat "$processor/name")" in
            *adsp) adsp=$processor ;;
        esac
    done
    say "starting ${adsp:-no ADSP found}"
    [ -n "${adsp:-}" ] || return
    echo 1 > /sys/kernel/boot_adsp/boot || echo start > "$adsp/state"
    for attempt in $(seq 1 30); do
        [ -e /sys/class/power_supply/battery/capacity ] && break
        sleep 1
    done
    # The ADSP looks for its sensors once, soon after its start, and needs their settings for that.
    sensors=/usr/local/lib/tabula-sensors/bin/start-sensors
    [ ! -x "$sensors" ] || "$sensors"
    # Lets the USB socket take drives and headsets, and feed them.
    usb=/sys/devices/virtual/oplus_chg/usb/otg_switch
    [ ! -w "$usb" ] || echo 1 > "$usb"
    say "ADSP $(cat "$adsp/state"); battery $(cat /sys/class/power_supply/battery/capacity 2>&1)% $(cat /sys/class/power_supply/battery/status 2>&1)"
    ls /sys/class/power_supply
}

start_wifi() {
    modules=/usr/lib/tabula-wifi
    [ -f "$modules/order" ] || return
    /usr/local/lib/mobile-os-shell/wifi-address \
        /vendor/firmware/wlan/qca_cld/kiwi_v2/wlan_mac.bin &
    while read -r name; do
        insmod "$modules/$name" || say "could not load $name"
    done < "$modules/order"
    say "finished loading Wi-Fi drivers"
    [ -e /sys/kernel/cnss/fs_ready ] && echo 1 > /sys/kernel/cnss/fs_ready
    for attempt in $(seq 1 20); do
        [ -e /dev/wlan ] && break
        sleep 1
    done
    [ -e /dev/wlan ] && echo ON > /dev/wlan
    for attempt in $(seq 1 30); do
        [ -e /sys/class/net/wlan0 ] && break
        sleep 1
    done
    say "Wi-Fi device: $(ls /sys/class/net | grep '^wl' || echo missing)"
    if [ ! -e /sys/class/net/wlan0 ]; then
        mount -t debugfs debugfs /sys/kernel/debug 2>/dev/null
        # Reading this never ends, because it waits for more.
        timeout 3 cat /sys/kernel/debug/ipc_logging/cnss/log > /var/log/wifi-driver.log
    fi
}

start_network() {
    # NetworkManager ignores devices until udev has announced them.
    /usr/lib/systemd/systemd-udevd --daemon
    udevadm trigger --action=add --subsystem-match=net
    udevadm settle --timeout=10
    mkdir -p /run/wpa_supplicant
    # There is no system log yet. These name the networks, so only root may read them.
    install -m 0600 /dev/null /var/log/wpa_supplicant.log
    install -m 0600 /dev/null /var/log/network-manager.log
    LD_PRELOAD=/usr/local/lib/mobile-os-shell/wpa-oneplus12.so \
        wpa_supplicant -B -u -f /var/log/wpa_supplicant.log -O "DIR=/run/wpa_supplicant GROUP=netdev"
    keep NetworkManager --debug >> /var/log/network-manager.log 2>&1 &
    for attempt in $(seq 1 40); do
        [ "$(nmcli -t -f STATE general 2>/dev/null)" = connected ] && break
        sleep 1
    done
    say "network manager: $(nmcli -t -f STATE general 2>&1); Wi-Fi $(nmcli -t -f DEVICE,STATE device 2>/dev/null | grep '^wl' || echo missing)"
    if command -v chronyd > /dev/null; then
        chronyd || say "could not start chronyd"
        # Once the time is right to a second, and every day after that.
        while chronyc waitsync 0 1 0 30 > /dev/null 2>&1; do
            echo $(($(date +%s) - $(cat "$clock_chip"))) > "$clock_offset.new" &&
                mv "$clock_offset.new" "$clock_offset"
            sleep 86400
        done &
    fi
}

start_battery
start_wifi
start_network
