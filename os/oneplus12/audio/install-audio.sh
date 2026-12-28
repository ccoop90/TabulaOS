#!/bin/sh
# Installs the OnePlus 12 speaker. The scripts come from this folder. The kernel
# modules, DSP plug-ins, calibration and built programs come from BUNDLE, because
# parts of them belong to the phone's maker and cannot be in this repository.
set -eu
umask 022

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
ROOT=${1?usage: install-audio.sh ROOT BUNDLE (ROOT empty for the running system)}
BUNDLE=${2:?usage: install-audio.sh ROOT BUNDLE}
AUDIO="$ROOT/usr/local/lib/tabula-audio"
PROGRAMS="adsprpcd tabula-speaker"
LIBRARIES="libadsp_default_listener.so.1 libadsprpc.so.1 libagm.so libar-acdb.so
    libar-gpr.so libar-gsl.so libar-osal.so libar-util.so libsndcardparser.so libtinyalsa.so"
PLUGINS="capi_v3_oprec.so libktveffect.so libtfadsp_sb4_0_rx.so libtfadsp_sb4_0_tx.so
    nlc_bgth_v1_5.so"
SETTINGS="acdb/acdb_cal.acdb acdb/Audio_Parameter_Version.txt card-defs.xml tfa98xx.cnt"

need() {
    if [ ! -f "$BUNDLE/$1" ] || [ ! -s "$BUNDLE/$1" ]; then
        echo "error: the audio bundle has no $1" >&2
        exit 1
    fi
}

need_arm64() {
    need "$1"
    # ELF, 64-bit, little-endian, AArch64
    if [ "$(od -An -t x1 -N 6 "$BUNDLE/$1" | tr -d ' \n')" != 7f454c460201 ] ||
        [ "$(od -An -t x1 -j 18 -N 2 "$BUNDLE/$1" | tr -d ' \n')" != b700 ]; then
        echo "error: $1 in the audio bundle is not an ARM64 file" >&2
        exit 1
    fi
}

# Check everything first, so a bad bundle changes nothing.
need modules/order
modules=
while read -r module; do
    case $module in
        ''|*/*|*[!A-Za-z0-9_.-]*) echo "error: bad name in modules/order: $module" >&2; exit 1 ;;
    esac
    need_arm64 "modules/$module"
    modules="$modules $module"
done < "$BUNDLE/modules/order"
for name in $PROGRAMS; do need_arm64 "bin/$name"; done
for name in $LIBRARIES; do need_arm64 "lib/$name"; done
for name in $PLUGINS; do need "dsp/$name"; done
for name in $SETTINGS; do need "etc/$name"; done

for name in $modules order; do
    install -D -m 0644 "$BUNDLE/modules/$name" "$AUDIO/modules/$name"
done
for name in $PROGRAMS; do install -D -m 0755 "$BUNDLE/bin/$name" "$AUDIO/bin/$name"; done
for name in $LIBRARIES; do install -D -m 0755 "$BUNDLE/lib/$name" "$AUDIO/lib/$name"; done
for name in $PLUGINS; do install -D -m 0644 "$BUNDLE/dsp/$name" "$AUDIO/dsp/$name"; done
for name in $SETTINGS; do install -D -m 0644 "$BUNDLE/etc/$name" "$AUDIO/etc/$name"; done
# The audio libraries were built to look here.
for name in acdb/acdb_cal.acdb acdb/Audio_Parameter_Version.txt card-defs.xml; do
    install -D -m 0644 "$BUNDLE/etc/$name" "$ROOT/etc/tabula-audio/$name"
done
mkdir -p "$ROOT/usr/lib"
ln -sfn /usr/local/lib/tabula-audio "$ROOT/usr/lib/tabula-audio"

install -D -m 0644 "$SCRIPT_DIR/89-tabula-audio.rules" \
    "$ROOT/etc/udev/rules.d/89-tabula-audio.rules"
install -D -m 0644 "$SCRIPT_DIR/tabula-audio.pa" \
    "$ROOT/etc/pulse/default.pa.d/tabula-audio.pa"
# Holds the remembered volume mark and calibration changes; keep what is there.
mkdir -p "$ROOT/var/lib/tabula-audio"
[ -e "$ROOT/var/lib/tabula-audio/acdb_cal.acdbdelta" ] ||
    : > "$ROOT/var/lib/tabula-audio/acdb_cal.acdbdelta"
install -D -m 0755 "$SCRIPT_DIR/start-audio.sh" "$AUDIO/bin/start-audio"
# Last, because its presence is what makes the phone start sound.
install -D -m 0755 "$SCRIPT_DIR/autostart-audio.sh" "$AUDIO/bin/autostart-audio"
echo "Speaker files installed; sound starts with the phone."
