#!/bin/sh
# Builds the camera bundle that install-camera.sh installs: the launcher of the Android corner, which runs on
# Tabula, and our programs for the corner, which run on the phone's own Android. It runs on a PC and touches
# no phone.
#
#   build-camera.sh BUNDLE
#
# It needs these, each named by a variable:
#   ANDROID_NDK        Android's NDK (tried with 27.2.12479018)
#   AIDL               the program "aidl" of Android's build tools (tried with 35.0.0)
#   AOSP_INTERFACES    AOSP's hardware/interfaces (tried at the tag android-vts-16.0_r1): the public description
#                      of the camera interface, in the versions that the phone's camera service speaks
#   CAMERA_HEADERS     a folder with system/camera_metadata_tags.h (AOSP's system/media/camera/include)
#   ANDROID_LIBRARIES  the folder system/lib64 of the phone's own Android. Our camera program is linked against
#                      its libbinder_ndk.so and libnativewindow.so, which have more than the NDK's.
#   LINKER_CONFIG      ld.config.txt as the phone's own Android writes it for itself: what its program
#                      /apex/com.android.runtime/bin/linkerconfig --target FOLDER leaves in FOLDER
# and an ARM64 C compiler for Linux (CC; aarch64-linux-gnu-gcc where this computer is not an ARM64 one).
# JOBS is how many compilers run at once (as many as this computer has processors).
set -eu
umask 022
# The same order of files on every computer.
export LC_ALL=C

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
BUNDLE=${1:?usage: build-camera.sh BUNDLE}

stop() { echo "error: $*" >&2; exit 1; }
for name in ANDROID_NDK AIDL AOSP_INTERFACES CAMERA_HEADERS ANDROID_LIBRARIES LINKER_CONFIG; do
    eval "value=\${$name:-}"
    [ -n "$value" ] || stop "$name is not set (the head of this script says what it is)"
    [ -e "$value" ] || stop "$name: there is no $value"
done
if [ "$(uname -m)" = aarch64 ]; then CC=${CC:-cc}; else CC=${CC:-aarch64-linux-gnu-gcc}; fi
command -v "$CC" > /dev/null 2>&1 || stop "an ARM64 C compiler is required: $CC"
NDK=$(ls -d "$ANDROID_NDK"/toolchains/llvm/prebuilt/*/bin 2>/dev/null | head -n 1)
[ -x "$NDK/aarch64-linux-android35-clang++" ] || stop "ANDROID_NDK has no compiler for Android 15 on ARM64"
[ -f "$CAMERA_HEADERS/system/camera_metadata_tags.h" ] || stop "CAMERA_HEADERS has no system/camera_metadata_tags.h"
for name in libbinder_ndk.so libnativewindow.so; do
    [ -f "$ANDROID_LIBRARIES/$name" ] || stop "ANDROID_LIBRARIES has no $name"
done
# The versions of each part of the interface that the phone's camera service speaks.
ROOTS="camera/device/aidl/aidl_api/android.hardware.camera.device/2
camera/provider/aidl/aidl_api/android.hardware.camera.provider/2
camera/common/aidl/aidl_api/android.hardware.camera.common/1
camera/metadata/aidl/aidl_api/android.hardware.camera.metadata/2
graphics/common/aidl/aidl_api/android.hardware.graphics.common/6
common/aidl/aidl_api/android.hardware.common/2
common/fmq/aidl/aidl_api/android.hardware.common.fmq/1"
for root in $ROOTS; do
    [ -f "$AOSP_INTERFACES/$root/.hash" ] || stop "AOSP_INTERFACES has no $root"
done
JOBS=${JOBS:-$(nproc 2>/dev/null || echo 2)}

# Everything is built beside the bundle first, so that an error leaves no half of one.
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$WORK/src" "$WORK/include" "$WORK/obj" "$WORK/bundle/bin" "$WORK/bundle/own/bin" "$WORK/bundle/own/lib"

# The C++ code of the interface, made from its description. The description is data: the compiler gets its
# paths and runs in the work folder.
includes=
for root in $ROOTS; do includes="$includes -I $AOSP_INTERFACES/$root"; done
for root in $ROOTS; do
    (cd "$WORK" && find "$AOSP_INTERFACES/$root" -name '*.aidl' -print0 | sort -z |
        xargs -0 "$AIDL" --lang=ndk --structured --stability vintf --version "$(basename "$root")" \
            --hash "$(head -n 1 "$AOSP_INTERFACES/$root/.hash")" --min_sdk_version 31 $includes -o src -h include)
done
(cd "$WORK" && find src -name '*.cpp' | sort > sources)
[ -s "$WORK/sources" ] || stop "aidl made no code"
# No name of a folder of this computer goes into the programs: they come out the same wherever they are built.
PLACES="-ffile-prefix-map=$NDK/../=ndk/ -ffile-prefix-map=$WORK/="
# BINDER_STABILITY_SUPPORT: the objects that the camera service calls back get the mark that lets it
# (include/android/binder_stability.h).
(cd "$WORK" && awk '{ print NR; print }' sources | xargs -n 2 -P "$JOBS" sh -c '
    exec "$0" -std=c++17 -O1 -fPIC $2 -DBINDER_STABILITY_SUPPORT -I include -I "$1" -c "$4" -o "obj/$3.o"' \
    "$NDK/aarch64-linux-android35-clang++" "$SCRIPT_DIR/include" "$PLACES")
[ "$(ls "$WORK/obj" | wc -l)" = "$(wc -l < "$WORK/sources")" ] || stop "a part of the interface did not compile"
(cd "$WORK" && "$NDK/llvm-ar" rcs libcamera-aidl.a obj/*.o)

FLAGS="-O2 -s -Wall -Wextra -Wno-unused-parameter $PLACES -I $SCRIPT_DIR/include -I $CAMERA_HEADERS"
OWN=$WORK/bundle/own
cd "$SCRIPT_DIR"
"$NDK/aarch64-linux-android35-clang" $FLAGS -fPIC -shared -Wl,-soname,libtabula-android.so \
    -o "$OWN/lib/libtabula-android.so" preload.c -llog
"$NDK/aarch64-linux-android35-clang" $FLAGS -Werror -o "$OWN/bin/seal" seal.c
# The phone's own libraries come first, for the parts that the NDK's copies leave out.
"$NDK/aarch64-linux-android35-clang++" -std=c++17 $FLAGS -DBINDER_STABILITY_SUPPORT -Wno-c99-designator \
    -I "$WORK/include" -static-libstdc++ -o "$OWN/bin/tabula-camera" tabula-camera.cpp "$WORK/libcamera-aidl.a" \
    -L "$ANDROID_LIBRARIES" -lbinder_ndk -lnativewindow -llog -Wl,--allow-shlib-undefined
"$CC" -static -s -O2 -Wall -Wextra -Werror -o "$WORK/bundle/bin/tabula-android" tabula-android.c

# Android's programs load our library (own/lib) at their start, so each of the three kinds of program must be
# allowed to load from /own, as which the corner sees the folder "own".
allowed='namespace.default.permitted.paths += /own'
if grep -q -x -F "$allowed" "$LINKER_CONFIG"; then
    cp "$LINKER_CONFIG" "$OWN/ld.config.txt"
else
    sed '/^namespace\.default\.permitted\.paths = /a\
'"$allowed" "$LINKER_CONFIG" > "$OWN/ld.config.txt"
fi
grep -q -x -F "$allowed" "$OWN/ld.config.txt" ||
    stop "LINKER_CONFIG is not what Android's linkerconfig writes (no namespace.default.permitted.paths)"

# Nothing that is in BUNDLE already is removed: these five files are written over the ones of their names.
for name in bin/tabula-android own/bin/tabula-camera own/bin/seal own/lib/libtabula-android.so own/ld.config.txt; do
    mkdir -p "$(dirname "$BUNDLE/$name")"
    cp "$WORK/bundle/$name" "$BUNDLE/$name"
done
echo "Camera bundle built: $BUNDLE"
