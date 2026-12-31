#!/bin/sh
# Installs the OnePlus 12's cameras: Tabula's camera service and what it runs. It loads no
# driver and starts nothing now. The scripts come from this folder. BUNDLE holds what
# build-camera.sh makes, because one file of it belongs to the phone's Android:
#   bin/tabula-android                 the launcher of the Android corner
#   own/bin/tabula-camera, own/bin/seal, own/lib/libtabula-android.so
#                                      our programs for the corner, built for Android
#   own/ld.config.txt                  where Android's programs find their libraries, as the
#                                      phone's Android has written it down for itself
set -eu
umask 022

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
ROOT=${1?usage: install-camera.sh ROOT BUNDLE (ROOT empty for the running system)}
BUNDLE=${2:?usage: install-camera.sh ROOT BUNDLE}
CAMERA="$ROOT/usr/local/lib/tabula-camera"

# Check everything first, so a bad bundle changes nothing.
for name in bin/tabula-android own/bin/tabula-camera own/bin/seal own/lib/libtabula-android.so; do
    if [ ! -s "$BUNDLE/$name" ]; then
        echo "error: the camera bundle has no $name" >&2
        exit 1
    fi
    # ELF, 64-bit, little-endian, AArch64
    if [ "$(od -An -t x1 -N 6 "$BUNDLE/$name" | tr -d ' \n')" != 7f454c460201 ] ||
        [ "$(od -An -t x1 -j 18 -N 2 "$BUNDLE/$name" | tr -d ' \n')" != b700 ]; then
        echo "error: $name in the camera bundle is not an ARM64 file" >&2
        exit 1
    fi
done
if [ ! -s "$BUNDLE/own/ld.config.txt" ]; then
    echo "error: the camera bundle has no own/ld.config.txt" >&2
    exit 1
fi

# Its presence makes the phone start the camera service, so it is gone while the files change.
rm -f "$CAMERA/bin/camera-service"
install -D -m 0755 "$BUNDLE/bin/tabula-android" "$CAMERA/bin/tabula-android"
for name in tabula-camera seal; do
    install -D -m 0755 "$BUNDLE/own/bin/$name" "$CAMERA/own/bin/$name"
done
install -D -m 0644 "$BUNDLE/own/lib/libtabula-android.so" "$CAMERA/own/lib/libtabula-android.so"
install -D -m 0644 "$BUNDLE/own/ld.config.txt" "$CAMERA/own/ld.config.txt"
install -D -m 0644 "$SCRIPT_DIR/corner-start.sh" "$CAMERA/own/start.sh"
install -D -m 0644 "$SCRIPT_DIR/properties" "$CAMERA/own/properties"
install -D -m 0644 "$SCRIPT_DIR/android-files.sha256" "$CAMERA/etc/android-files.sha256"
install -D -m 0755 "$SCRIPT_DIR/camera-steps.sh" "$CAMERA/bin/camera-steps"
install -D -m 0644 "$SCRIPT_DIR/86-tabula-camera.rules" "$ROOT/etc/udev/rules.d/86-tabula-camera.rules"
# Stands for udev's file of the same name, which would open every camera device while its driver loads.
install -D -m 0644 "$SCRIPT_DIR/60-persistent-v4l.rules" "$ROOT/etc/udev/rules.d/60-persistent-v4l.rules"
# udev finds changed rules by itself, but only with the next device and a few seconds late.
if [ -z "$ROOT" ] && command -v udevadm >/dev/null 2>&1; then
    udevadm control --reload || echo "warning: udev was not told to read its rules again" >&2
fi
install -D -m 0755 "$SCRIPT_DIR/camera-service.py" "$CAMERA/bin/camera-service"
echo "Camera files installed; the camera service starts with the phone and loads nothing until Vision asks."
