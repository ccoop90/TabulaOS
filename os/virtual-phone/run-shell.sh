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
modes=$(xrandr --query)
if ! printf '%s\n' "$modes" | grep -q '^   448x1000_60.00'; then
    xrandr --newmode 448x1000_60.00 36.75 448 480 520 592 1000 1003 1013 1038 -hsync +vsync
    xrandr --addmode Virtual-1 448x1000_60.00
fi
xrandr --output Virtual-1 --scale 1x1 --mode 448x1000_60.00
cd "$ROOT_DIR"
exec "$BINARY"
