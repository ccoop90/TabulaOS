#!/bin/sh
# Starts a part of the phone by itself: autostart.sh NAME SECONDS COMMAND NEEDED...
# First it waits for the files that the part needs. A fault while drivers load could
# crash the phone, so a note stays on disk until SECONDS after the start. If the note is
# still there at the next start of the phone, the part is left out of that one and tried
# again at the one after.
set -u
PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
name=$1
settle=$2
start=$3
shift 3
system=${TABULA_AUTOSTART_SYSTEM:-}
limit=${TABULA_AUTOSTART_LIMIT:-120}
state=$system/var/lib/tabula-$name
note=$state/starting

say() { echo "[$(cut -d' ' -f1 /proc/uptime)] tabula-$name: $*"; }

# udev has rules for the new devices, and this start of the phone counts as a good one.
ready() {
    for needed in /run/udev/control "$@"; do
        [ -e "$system$needed" ] || return 1
    done
    [ "${TABULA_PRIMARY:-0}" != 1 ] || [ -e "$system/run/tabula-boot-ok" ]
}

if [ -e "$note" ]; then
    rm -f "$note"
    sync
    say "left out of this start, because the last one ended while this was starting"
    exit 0
fi
waited=0
until ready "$@"; do
    if [ "$waited" -ge "$limit" ]; then
        say "the phone was not ready after $limit seconds"
        exit 1
    fi
    sleep 1
    waited=$((waited + 1))
done
# Switching the phone off or restarting it meanwhile is not a crash. Two signals come then:
# the phone's start program asks every process to end, and xinit hangs up on the session.
# The hang-up must not end this script, or the rm below, before the note is gone. And the
# note goes at once: "wait" lets the request through even while the part cannot be ended,
# as when the modem's processor is just starting.
trap '' HUP
trap 'rm -f "$note"; exit 143' TERM
if ! mkdir -p "$state" || ! touch "$note"; then
    say "could not write $note"
    exit 1
fi
sync
# The part itself can be hung up on as before.
(trap - HUP; exec timeout "$limit" "$start") &
wait $!
result=$?
say "${start##*/} returned $result"
if [ "$result" = 3 ]; then
    say "the kernel reported a fault, so this is left out of the next start"
    exit 3
fi
# Some faults show only a little later.
sleep "$settle" &
wait $!
rm -f "$note"
sync
exit "$result"
