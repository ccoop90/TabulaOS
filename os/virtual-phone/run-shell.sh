#!/bin/sh
set -eu

ROOT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
# Run the most recently built shell: native guest builds (release or debug)
# or an older cross-build. MOBILE_OS_SHELL_BINARY overrides the choice.
BINARY=${MOBILE_OS_SHELL_BINARY:-$(ls -t \
    "$ROOT_DIR/target/release/mobile-os-shell" \
    "$ROOT_DIR/target/debug/mobile-os-shell" \
    "$ROOT_DIR/target/aarch64-unknown-linux-gnu/release/mobile-os-shell" \
    2>/dev/null | head -n 1)}

if [ "$(uname -m)" != aarch64 ]; then
    echo "error: this launcher requires the ARM64 virtual-phone guest" >&2
    exit 1
fi
if [ ! -x "$BINARY" ]; then
    echo "error: no ARM64 shell build found; run cargo build in the guest" >&2
    exit 1
fi
if [ -z "${DISPLAY:-}" ]; then
    echo "error: launch this script from the guest's graphical X11 session" >&2
    exit 1
fi

export LIBGL_ALWAYS_SOFTWARE=1
export GALLIUM_DRIVER=llvmpipe
sh "$ROOT_DIR/os/virtual-phone/set-display-mode.sh"
cd "$ROOT_DIR"
exec "$BINARY"
