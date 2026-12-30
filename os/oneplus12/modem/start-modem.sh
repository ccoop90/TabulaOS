#!/bin/sh
# Starts or stops the OnePlus 12 modem: start-modem [start|stop]
# The modem keeps the phone's identity (IMEI) and radio calibration in partitions
# that Android uses too. They are made read-only first, and the storage helper
# runs with -r, so the modem's changes stay in memory and end with it.
# Returns 3 when the kernel reported a fault.
set -u
umask 077
PATH=${TABULA_MODEM_PATH:-}/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
system=${TABULA_MODEM_SYSTEM:-}
files=${TABULA_MODEM_FILES:-/usr/local/lib/tabula-modem}
run=$system/run/tabula-modem
logs=$system/var/log
settle=${TABULA_MODEM_SETTLE:-3}
mark="tabula-modem: start $$"
# What ims-service writes. "The data path to the modem is ready" is another message.
ready="ims: the modem is ready"
again=

say() { echo "[$(cut -d' ' -f1 /proc/uptime)] tabula-modem: $*"; }
die() { say "$*" >&2; exit 1; }

kernel_fault() {
    dmesg | sed -n "/$mark/,\$p" |
        grep -qE 'Oops|BUG:|Unable to handle|CFI failure|Call trace'
}

partition() {
    for entry in "$system"/sys/class/block/*/uevent; do
        grep -qx "PARTNAME=$1" "$entry" || continue
        entry=${entry%/uevent}
        echo "$system/dev/${entry##*/}"
        return
    done
    return 1
}

# The names on the left are the ones rmtfs looks for in its folder.
storage() {
    slot=$(sed -n 's/.*androidboot.slot_suffix = "\(_[ab]\)".*/\1/p' "$system/proc/bootconfig")
    echo "modem_fs1:modemst1 modem_fs2:modemst2 modem_fsg:fsg modem_fsc:fsc" \
        "oem_stanvbk:oplusstanvbk$slot oem_dycnvbk:oplusdycnvbk"
}

protect_storage() {
    for pair in $(storage); do
        device=$(partition "${pair#*:}") || die "partition ${pair#*:} is missing"
        blockdev --setro "$device"
        [ "$(blockdev --getro "$device")" = 1 ] || die "could not write-protect ${pair#*:}"
        ln -sfn "$device" "$run/storage/${pair%%:*}"
    done
}

fingerprint() {
    for link in "$run"/storage/*; do sha256sum < "$link"; done
}

# Each helper leads its own process group, so that quit also ends its children.
helper() { # its name, then its command
    name=$1
    shift
    setsid "$@" > "$logs/tabula-$name.log" 2>&1 < /dev/null &
    echo $! > "$run/$name.pid"
}

running() {
    [ -s "$run/$1.pid" ] && kill -0 "$(cat "$run/$1.pid")" 2> /dev/null
}

quit() {
    running "$1" && kill -TERM "-$(cat "$run/$1.pid")"
    tries=0
    while running "$1" && [ "$tries" -lt 50 ]; do
        sleep 0.1
        tries=$((tries + 1))
    done
    : > "$run/$1.pid"
}

# The kernel restarts a crashed modem. One that keeps crashing is switched off.
watch_for_crashes() {
    count=0
    stdbuf -oL dmesg -W | while read -r line; do
        case $line in
            *"remoteproc-mss: fatal error"*|*"remoteproc-mss: watchdog"*) ;;
            *) continue ;;
        esac
        now=$(date +%s)
        if [ "$count" = 0 ] || [ $((now - began)) -ge 600 ]; then
            count=0
            began=$now
        fi
        count=$((count + 1))
        say "the modem crashed ($count)"
        if [ "$count" -ge 3 ]; then
            say "that was three times in ten minutes, so it is switched off"
            echo stop > "$modem/state"
            count=0
        fi
    done
}

# Without ModemManager the phone has no calls, texts or data, so it starts again
# whenever it ends. One that D-Bus started would lack the library.
keep_modem_manager() {
    while :; do
        pkill -TERM -x ModemManager
        tries=0
        while pgrep -x ModemManager > /dev/null && [ "$tries" -lt 50 ]; do
            sleep 0.1
            tries=$((tries + 1))
        done
        say "starting ModemManager"
        LD_PRELOAD="$files/lib/call-states.so" ModemManager
        say "ModemManager ended ($?)"
        sleep 1
    done
}

# ModemManager looks for modems only when it starts, so it has to end once when the
# kernel restarted the modem. The first line is from the modem's first start.
watch_for_returns() {
    tail -n +1 -f "$logs/tabula-ims.log" | grep --line-buffered "$ready" | {
        read -r line
        while read -r line; do
            sleep "$settle"
            say "the modem is back"
            pkill -TERM -x ModemManager
        done
    }
}

# This driver has to be there before the modem starts. Its interface, rmnet_ipa0,
# goes away whenever the modem stops, and comes back by itself after a new start.
load_data_path() {
    insmod "$files/modules/ipanetm.ko" || die "could not load ipanetm.ko"
    tries=0
    until [ -e "$system/sys/class/net/rmnet_ipa0" ]; do
        tries=$((tries + 1))
        [ "$tries" -le "${TABULA_MODEM_WAIT:-100}" ] || die "the data path did not appear"
        sleep 0.1
    done
    if kernel_fault; then
        say "the kernel reported a fault after ipanetm.ko" >&2
        exit 3
    fi
}

# Now and then the modem comes up with the card read, but without taking the SIM into use.
# It stays that way: no network, and ModemManager says that the SIM is missing.
# sim-status returns 2 for this and for nothing else.
sim_left_out() {
    found=$(timeout "$((${TABULA_MODEM_WAIT:-300} / 10))" "$files/bin/sim-status" 10 2>&1)
    result=$?
    say "SIM: ${found:-no answer ($result)}"
    [ "$result" = 2 ]
}

start() {
    [ "$(cat "$modem/state")" = offline ] || die "the modem already runs"
    mkdir -p "$run/storage" "$system/var/lib/tqftpserv"
    protect_storage
    fingerprint > "$run/fingerprint"
    for device in "$system"/sys/class/uio/uio*; do
        grep -q rmtfs "$device/name" 2> /dev/null || continue
        ln -sfn "$system/dev/${device##*/}" "$system/dev/qcom_rmtfs_uio1"
    done
    [ -e "$system/dev/qcom_rmtfs_uio1" ] || die "the memory shared with the modem is missing"
    ln -sfn /vendor/firmware_mnt/image/modem_pr "$system/lib/firmware/modem_pr"

    udevadm control --reload
    echo "$mark" > "$system/dev/kmsg"
    [ -d "$system/sys/module/ipanetm" ] || load_data_path

    helper rmtfs "$files/bin/rmtfs" -r -o "$run/storage"
    helper tqftpserv "$files/bin/tqftpserv"
    helper ims "$files/bin/ims-service"
    sleep "$settle"
    for name in rmtfs tqftpserv ims; do
        running "$name" || { stop; die "$name ended; see tabula-$name.log"; }
    done
    helper modem-watch sh "$0" watch
    say "starting the modem"
    echo enabled > "$modem/recovery"
    sync
    echo start > "$modem/state" || { stop; die "the modem did not start"; }
    tries=0
    until grep -q "$ready" "$logs/tabula-ims.log"; do
        tries=$((tries + 1))
        [ "$tries" -le "${TABULA_MODEM_WAIT:-600}" ] || { stop; die "the modem gave no sign of life"; }
        sleep 0.1
    done
    sleep "$settle"
    # A new start has cured a SIM that was left out, so there is one, once.
    if sim_left_out; then
        if [ -z "$again" ]; then
            again=1
            say "the modem starts once more, because it left the SIM out"
            stop
            sleep "$settle"
            start
            return
        fi
        say "the modem left the SIM out again, and stays as it is"
    fi

    # ModemManager wants a modem to have a network interface. It must not touch the
    # real one, so this stands in for it.
    ip link add modem-none type dummy
    udevadm trigger --action=add "$system/sys/class/net/modem-none"
    udevadm settle --timeout=5
    quit modem-manager
    helper modem-manager sh "$0" manager
    if kernel_fault; then
        say "the modem runs, but the kernel reported a fault" >&2
        exit 3
    fi
    say "the modem runs"
}

stop() {
    # The IMS service goes first, so that open connections end properly.
    quit ims
    quit modem-watch
    if [ "$(cat "$modem/state")" != offline ]; then
        echo stop > "$modem/state" || say "the modem did not stop" >&2
    fi
    ip link delete modem-none 2> /dev/null
    quit rmtfs
    quit tqftpserv
    if [ -s "$run/fingerprint" ]; then
        fingerprint | cmp -s - "$run/fingerprint" ||
            die "WARNING: the phone's identity partitions changed while the modem ran"
        say "stopped; the phone's identity partitions are unchanged"
    fi
}

for modem in "$system"/sys/class/remoteproc/*; do
    case "$(cat "$modem/name" 2> /dev/null)" in *-mss) break ;; esac
    modem=
done
[ -n "$modem" ] || die "no modem found"
case ${1:-start} in
    start) start ;;
    stop) stop ;;
    watch) watch_for_returns & watch_for_crashes ;;
    manager) keep_modem_manager ;;
    *) die "usage: start-modem [start|stop]" ;;
esac
