#!/bin/sh
# Loads the driver of the NFC chip and starts the service that reads tags with it.
set -u
root=${TABULA_NFC_ROOT:-/usr/local/lib/tabula-nfc}
system=${TABULA_NFC_SYSTEM:-}

say() { echo "tabula-nfc: $*"; }

[ -d "$system/sys/module/nxp_nci" ] || insmod "$root/modules/nxp-nci.ko" || { say "the driver did not load"; exit 1; }
tries=0
until [ -e "$system/dev/nq-nci" ]; do
    tries=$((tries + 1))
    [ "$tries" -le 30 ] || { say "the chip did not appear"; exit 1; }
    sleep 0.1
done
if ! pgrep -f nfc-service.py > /dev/null; then
    setsid sh -c 'while :; do python3 -B "$0"; sleep 5; done' "$root/bin/nfc-service.py" \
        > "$system/run/tabula-nfc.log" 2>&1 < /dev/null &
fi
say "started"
