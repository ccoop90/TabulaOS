#!/bin/sh
# Builds the two open-source helpers of the OnePlus 12 modem for ARM64: rmtfs hands
# it its storage, and tqftpserv its files. Ubuntu 24.04 has older versions; with
# those, this modem crashed again and again.
# PACKAGES is a folder with the unpacked ARM64 packages libqrtr1, libqrtr-dev,
# libudev1 and libudev-dev of Ubuntu 24.04. OUTPUT also keeps the sources.
set -eu

PACKAGES=${1:?usage: build-helpers.sh PACKAGES OUTPUT}
OUTPUT=${2:?usage: build-helpers.sh PACKAGES OUTPUT}
CC=${CC:-aarch64-linux-gnu-gcc}
mkdir -p "$OUTPUT/bin" "$OUTPUT/source"
PACKAGES=$(CDPATH= cd -- "$PACKAGES" && pwd)
OUTPUT=$(CDPATH= cd -- "$OUTPUT" && pwd)

# Git checks that the files belong to the commit.
fetch() {
    git init -q "$OUTPUT/source/$1"
    git -C "$OUTPUT/source/$1" fetch -q --depth=1 "https://github.com/linux-msm/$1" "$2"
    git -C "$OUTPUT/source/$1" checkout -q --detach "$2"
}

build() { # the program, then its sources and libraries
    program=$1
    shift
    (cd "$OUTPUT/source/$program" &&
        "$CC" -s -O2 -Wall -I"$PACKAGES/usr/include" -L"$PACKAGES/usr/lib/aarch64-linux-gnu" \
            -Wl,--allow-shlib-undefined -o "$OUTPUT/bin/$program" "$@")
}

fetch rmtfs b30a3eb38f9af283f18dbd3c7755653efc52c094     # 1.3
fetch tqftpserv d46637eb3394177eba8b511353d61a74ba382016 # 1.3 and later fixes
build rmtfs qmi_rmtfs.c qmi_tlv.c rmtfs.c rproc.c sharedmem.c storage.c util.c \
    -lqrtr -ludev -lpthread
build tqftpserv translate.c tqftpserv.c -lqrtr
echo "Built: $OUTPUT/bin/rmtfs $OUTPUT/bin/tqftpserv"
