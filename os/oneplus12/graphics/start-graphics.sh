#!/bin/sh
# Loads the driver of the graphics chip, before the desktop starts. Succeeds if the chip can draw.
#   start-graphics          loads it
#   start-graphics settled  says that the desktop runs well with it
# A fault of the driver would crash the phone at every start. So a note stays on disk until the
# desktop has settled. If it is still there at the next start, the processor draws for that one,
# and the chip is tried again at the one after.
set -u
root=${TABULA_GRAPHICS_ROOT:-/usr/local/lib/tabula-graphics}
system=${TABULA_GRAPHICS_SYSTEM:-}
state=$system/var/lib/tabula-graphics
note=$state/starting

say() { echo "tabula-graphics: $*"; }

if [ "${1:-}" = settled ]; then
    rm -f "$note"
    exit 0
fi
if [ -e "$note" ]; then
    rm -f "$note"
    sync
    say "left out of this start, because the last one ended while this was starting"
    exit 1
fi
if ! mkdir -p "$state" || ! touch "$note"; then
    say "could not write $note"
    exit 1
fi
sync
# The kernel looks for the chip's own programs here.
for firmware in "$root"/firmware/*; do
    target=$system/vendor/firmware/${firmware##*/}
    cmp -s "$firmware" "$target" || cp "$firmware" "$target" || say "could not copy ${firmware##*/}"
done
[ -d "$system/sys/module/msm_kgsl" ] || insmod "$root/modules/msm_kgsl.ko" || {
    settled=$?
    rm -f "$note"
    say "the driver did not load ($settled)"
    exit 1
}
tries=0
until [ -e "$system/dev/kgsl-3d0" ]; do
    tries=$((tries + 1))
    if [ "$tries" -gt 30 ]; then
        rm -f "$note"
        say "the graphics chip did not appear"
        exit 1
    fi
    sleep 0.1
done
# For programs of the phone user: the chip, and the memory that it shares with others.
for device in "$system/dev/kgsl-3d0" "$system/dev/dma_heap/system"; do
    chgrp "${TABULA_GRAPHICS_GROUP:-video}" "$device" && chmod 0660 "$device"
done
say "ready: $(cat "$system/sys/class/kgsl/kgsl-3d0/gpu_model" 2> /dev/null)"
