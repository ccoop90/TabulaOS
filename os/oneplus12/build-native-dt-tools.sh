#!/bin/sh
set -eu
if [ "$(uname -s)" != Linux ] || [ "$(uname -m)" != aarch64 ]; then
    echo "error: build tools on ARM64 Linux" >&2
    exit 1
fi
ROOT=${1:?usage: build-native-dt-tools.sh BUILD_ROOT NEW_OUTPUT}
OUT=${2:?usage: build-native-dt-tools.sh BUILD_ROOT NEW_OUTPUT}
ROOT=$(CDPATH= cd -- "$ROOT" && pwd)
DTC=$ROOT/toolchains/dtc
UFDT=$ROOT/toolchains/libufdt
test "$(git -C "$DTC" rev-parse HEAD)" = 88db315474e5ca22d049893e17e194bd154dfcc4
test "$(git -C "$UFDT" rev-parse HEAD)" = df92216e3fc5f3fe289423a7819bd4a5ed3bd443
test -z "$(git -C "$DTC" status --porcelain)"
test -z "$(git -C "$UFDT" status --porcelain)"
if [ -e "$OUT" ]; then
    echo "error: output already exists: $OUT" >&2
    exit 1
fi
mkdir -p "$OUT/dtc" "$OUT/bin"
OUT=$(CDPATH= cd -- "$OUT" && pwd)
git -C "$DTC" archive --output="$OUT/dtc-source.tar" HEAD
tar -xf "$OUT/dtc-source.tar" -C "$OUT/dtc"
make -C "$OUT/dtc" -j1 NO_PYTHON=1 NO_YAML=1 EXTRA_CFLAGS=-Wno-error=sign-compare \
    dtc fdtget fdtput fdtoverlay fdtoverlaymerge libfdt/libfdt.a
for tool in dtc fdtget fdtput fdtoverlay fdtoverlaymerge; do
    install -m 0755 "$OUT/dtc/$tool" "$OUT/bin/$tool"
done
cc -O2 -Wall -I"$UFDT/include" -I"$UFDT/sysdeps/include" \
    -I"$OUT/dtc/libfdt" \
    "$UFDT/ufdt_overlay.c" "$UFDT/ufdt_convert.c" "$UFDT/ufdt_node.c" \
    "$UFDT/ufdt_node_pool.c" "$UFDT/ufdt_prop_dict.c" \
    "$UFDT/sysdeps/libufdt_sysdeps_posix.c" \
    "$UFDT/tests/src/ufdt_overlay_test_app.c" "$UFDT/tests/src/util.c" \
    "$OUT/dtc/libfdt/libfdt.a" -o "$OUT/bin/ufdt_apply_overlay"
for tool in "$OUT"/bin/*; do
    readelf -h "$tool" | grep -q 'Machine:.*AArch64' || {
        echo "error: non-ARM tool: $tool" >&2
        exit 1
    }
done
(cd "$OUT" && sha256sum bin/* > SHA256SUMS)
echo "Native pinned DT merge tools: $OUT/bin"
