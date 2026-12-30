#!/bin/sh
# Installs what the OnePlus 12 modem needs. It does not start the modem now.
# BUNDLE holds the files that are not in this repository:
#   bin/rmtfs, bin/tqftpserv, bin/data-path, lib/call-states.so  built by build-helpers.sh
#   modules/ipanetm.ko  the data path driver for the phone's exact kernel
set -eu
umask 022

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
ROOT=${1?usage: install-modem.sh ROOT BUNDLE (ROOT empty for the running system)}
BUNDLE=${2:?usage: install-modem.sh ROOT BUNDLE}
MODEM="$ROOT/usr/local/lib/tabula-modem"

# Check everything first, so a bad bundle changes nothing.
for name in bin/rmtfs bin/tqftpserv bin/data-path lib/call-states.so modules/ipanetm.ko; do
    if [ ! -s "$BUNDLE/$name" ]; then
        echo "error: the modem bundle has no $name" >&2
        exit 1
    fi
    # ELF, 64-bit, little-endian, AArch64
    if [ "$(od -An -t x1 -N 6 "$BUNDLE/$name" | tr -d ' \n')" != 7f454c460201 ] ||
        [ "$(od -An -t x1 -j 18 -N 2 "$BUNDLE/$name" | tr -d ' \n')" != b700 ]; then
        echo "error: $name in the modem bundle is not an ARM64 file" >&2
        exit 1
    fi
done

for name in rmtfs tqftpserv data-path; do
    install -D -m 0755 "$BUNDLE/bin/$name" "$MODEM/bin/$name"
done
install -D -m 0644 "$BUNDLE/lib/call-states.so" "$MODEM/lib/call-states.so"
install -D -m 0644 "$BUNDLE/modules/ipanetm.ko" "$MODEM/modules/ipanetm.ko"
for name in qmi.py mobile_data.py; do
    install -D -m 0644 "$SCRIPT_DIR/$name" "$MODEM/bin/$name"
done
install -D -m 0755 "$SCRIPT_DIR/ims-service.py" "$MODEM/bin/ims-service"
install -D -m 0755 "$SCRIPT_DIR/sim-status.py" "$MODEM/bin/sim-status"
install -D -m 0644 "$SCRIPT_DIR/85-tabula-modem.rules" \
    "$ROOT/etc/udev/rules.d/85-tabula-modem.rules"
# Last, because its presence is what makes the phone start the modem.
install -D -m 0755 "$SCRIPT_DIR/start-modem.sh" "$MODEM/bin/start-modem"
echo "Modem files installed; the modem starts with the phone."
