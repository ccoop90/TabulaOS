#!/bin/sh
# Starts the speaker with the phone. A fault while its drivers load could crash
# the phone, so a note is kept on disk meanwhile. If the note is still there at
# the next start, sound is left out of that start and tried again at the one after.
set -u
PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
state=${TABULA_AUDIO_STATE:-/var/lib/tabula-audio}
start=${TABULA_AUDIO_START:-/usr/local/lib/tabula-audio/bin/start-audio}
limit=${TABULA_AUDIO_WAIT:-120}
settle=${TABULA_AUDIO_SETTLE:-20}
root=${TABULA_AUDIO_SYSTEM:-}
note=$state/starting

say() { echo "[$(cut -d' ' -f1 /proc/uptime)] tabula-audio: $*"; }

# The ADSP runs, udev can hide the raw card from PulseAudio, and this start of
# the phone already counts as a good one.
ready() {
    [ -e "$root/sys/class/power_supply/battery/capacity" ] &&
        [ -d "$root/sys/bus/gprbus" ] &&
        [ -e "$root/run/udev/control" ] &&
        { [ "${TABULA_PRIMARY:-0}" != 1 ] || [ -e "$root/run/tabula-boot-ok" ]; }
}

if [ -e "$note" ]; then
    rm -f "$note"
    sync
    say "left out of this start, because the last one ended while sound was starting"
    exit 0
fi
waited=0
until ready; do
    if [ "$waited" -ge "$limit" ]; then
        say "the phone was not ready for sound after $limit seconds"
        exit 1
    fi
    sleep 1
    waited=$((waited + 1))
done
if ! touch "$note"; then
    say "could not write $note"
    exit 1
fi
sync
"$start"
result=$?
say "start-audio returned $result"
# Some faults show only a little later.
sleep "$settle"
if [ "$result" = 3 ]; then
    say "the kernel reported a fault, so sound is left out of the next start"
else
    rm -f "$note"
    sync
fi
exit "$result"
