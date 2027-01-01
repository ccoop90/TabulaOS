#!/bin/sh
# Starts the phone's sensors. They belong to the audio processor (ADSP), which reads their settings
# through adsprpcd, a program of Qualcomm that the sound of the phone brings along.
set -u
root=${TABULA_SENSORS_ROOT:-/usr/local/lib/tabula-sensors}
audio=${TABULA_AUDIO_ROOT:-/usr/local/lib/tabula-audio}
system=${TABULA_SENSORS_SYSTEM:-}
state=$system/var/lib/tabula-sensors

say() { echo "tabula-sensors: $*"; }

# The partition with this name. The letters of the disks change from start to start.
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

# The sensors were measured in the factory. The results lie among Android's files, which are only read.
if [ ! -e "$state/sensors/registry/registry" ]; then
    mount=$system/run/tabula-persist
    mkdir -p "$mount" "$state/sensors"
    if device=$(partition persist) && mount -t ext4 -o ro,noload "$device" "$mount"; then
        cp -r "$mount/sensors/registry" "$state/sensors/" || say "could not copy the settings of the factory"
        umount "$mount"
    else
        say "the settings of the factory are missing"
    fi
fi
# Where Qualcomm's program looks for them, and for the settings of this kind of phone.
link() {
    mkdir -p "$(dirname "$system$2")"
    [ -e "$system$2" ] || ln -sfn "$1" "$system$2"
}
link "$root/vendor/sensors" /vendor/etc/sensors
link "$root/odm/sensor" /odm/etc/sensor
link "$state" /mnt/vendor/persist

# The way to the ADSP. The sound would load it later.
[ -d "$system/sys/module/frpc_adsprpc" ] || insmod "$audio/modules/frpc-adsprpc.ko" || exit 1
tries=0
until [ -e "$system/dev/adsprpc-smd-secure" ]; do
    tries=$((tries + 1))
    [ "$tries" -le 30 ] || { say "no way to the audio processor"; exit 1; }
    sleep 0.1
done
ln -sfn /dev/adsprpc-smd-secure "$system/dev/fastrpc-adsp-secure"
if ! pgrep -f 'adsprpcd sensorspd' > /dev/null; then
    LD_LIBRARY_PATH=$audio/lib ADSP_LIBRARY_PATH="$audio/dsp;/vendor/dsp/adsp;/vendor/dsp" \
        setsid "$audio/bin/adsprpcd" sensorspd > "$system/run/tabula-sensorspd.log" 2>&1 < /dev/null &
fi
if ! pgrep -f sensor-service.py > /dev/null; then
    setsid sh -c 'while :; do python3 -B "$0"; sleep 5; done' "$root/bin/sensor-service.py" \
        > "$system/run/tabula-sensor-service.log" 2>&1 < /dev/null &
fi
say "started"
