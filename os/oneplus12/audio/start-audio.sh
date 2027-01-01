#!/bin/sh
# Loads the OnePlus 12 sound drivers and starts the helper that hands the
# speaker-protection code to the ADSP. Safe to run twice. It stops at the first
# driver that fails or makes the kernel complain, and returns 3 for the latter.
set -u
root=${TABULA_AUDIO_ROOT:-/usr/local/lib/tabula-audio}
bus=/sys/bus/gprbus
user=${TABULA_USER:-mobile}
sink=tabula_speaker
mark="tabula-audio: start $$"

say() { echo "tabula-audio: $*"; }
die() { say "$*" >&2; exit 1; }

kernel_fault() {
    dmesg | sed -n "/$mark/,\$p" |
        grep -qE 'Oops|BUG:|Unable to handle|CFI failure|Call trace'
}

# audio_pkt marks itself "not ready" when it is paired with its device while it
# is still loading, which happens when the ADSP already runs. Unpairing it later
# also removes the route for the ADSP's replies until the next start of the
# phone. So load it with automatic pairing off, then pair it once.
load_audio_pkt() {
    echo 0 > "$bus/drivers_autoprobe" || return 1
    insmod "$1"
    result=$?
    echo 1 > "$bus/drivers_autoprobe"
    [ "$result" = 0 ] || return "$result"
    for device in "$bus"/devices/gprsvc:audio-pkt:*; do
        [ -e "$device" ] || return 1
        [ -e "$device/driver" ] ||
            echo "${device##*/}" > "$bus/drivers/audio-pkt/bind" || return 1
    done
}

[ -d "$bus" ] || die "the ADSP link is not available"
echo "$mark" > /dev/kmsg

# The amplifier driver reads its settings when the sound card appears.
cmp -s "$root/etc/tfa98xx.cnt" /lib/firmware/tfa98xx.cnt ||
    cp "$root/etc/tfa98xx.cnt" /lib/firmware/tfa98xx.cnt ||
    die "could not install the amplifier settings"

while read -r module; do
    name=$(echo "${module%.ko}" | tr - _)
    [ -d "/sys/module/$name" ] && continue
    case $name in
    audio_pkt_dlkm) load_audio_pkt "$root/modules/$module" ;;
    *) insmod "$root/modules/$module" ;;
    esac || die "could not load $module"
    if kernel_fault; then
        say "the kernel reported a fault after $module" >&2
        exit 3
    fi
done < "$root/modules/order"

tries=0
until [ -e /proc/asound/card0 ]; do
    tries=$((tries + 1))
    [ "$tries" -le 50 ] || die "the sound card did not appear"
    sleep 0.2
done

# Only the secure device node may attach to the ADSP's audio process.
ln -sfn /dev/adsprpc-smd-secure /dev/fastrpc-adsp-secure
# The sensors have an adsprpcd of their own.
if ! pgrep -f 'adsprpcd audiopd' > /dev/null; then
    LD_LIBRARY_PATH=$root/lib \
    ADSP_LIBRARY_PATH="$root/dsp;/vendor/dsp/adsp;/vendor/dsp" \
        setsid "$root/bin/adsprpcd" audiopd > /run/tabula-adsprpcd.log 2>&1 < /dev/null &
fi

# Apps play to PulseAudio, which writes to this pipe. tabula-speaker reads it and
# keeps the speaker chain, with its protection, up only while there is sound. Over
# the socket "call", Courier has it carry the sound of phone calls. Over the socket
# "microphone", Vision gets what the microphones hear while it records a video.
run=/run/tabula-audio
pipe=$run/speaker
mkdir -p "$run"
[ -p "$pipe" ] || mkfifo "$pipe" || die "could not create the speaker pipe"
chown "$user" "$pipe" && chmod 0600 "$pipe"
if ! pgrep -f "tabula-speaker --fifo" > /dev/null; then
    setsid sh -c 'while :; do
            nice -n -11 "$0" --fifo "$1" --calls "$2" --microphone "$3"; sleep 2
        done' "$root/bin/tabula-speaker" "$pipe" "$run/call" "$run/microphone" \
        > /run/tabula-speaker.log 2>&1 < /dev/null &
fi

# PulseAudio may already run, and may have made a dead output from the raw card.
udevadm control --reload 2> /dev/null
udevadm trigger --action=change /sys/class/sound/card0 2> /dev/null
udevadm settle --timeout=5 2> /dev/null
cat > "$run/pulse.pa" <<END
load-module module-pipe-sink file=$pipe sink_name=$sink format=s16le rate=48000 channels=2 sink_properties=device.description=Speaker
END
pulse() {
    runuser -u "$user" -- env HOME="/home/$user" \
        XDG_RUNTIME_DIR="/run/user/$(id -u "$user")" timeout 10 pactl "$@"
}
if pulse info > /dev/null 2>&1; then
    # Only the output made from the phone's own card. A USB headset keeps its own.
    pulse list short modules | grep 'module-alsa-card.*spf_core_platform' |
        while read -r id rest; do pulse unload-module "$id"; done
    pulse list short sinks | grep -q "$sink" ||
        pulse load-module module-pipe-sink "file=$pipe" "sink_name=$sink" format=s16le \
            rate=48000 channels=2 sink_properties=device.description=Speaker > /dev/null ||
        die "PulseAudio refused the speaker"
    # Start at a moderate volume once. PulseAudio remembers later changes.
    if [ ! -e /var/lib/tabula-audio/volume-set ]; then
        pulse set-sink-volume "$sink" 40% && touch /var/lib/tabula-audio/volume-set
    fi
fi
say "ready: $(sed -n 1p /proc/asound/cards)"
