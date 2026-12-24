#!/data/data/com.termux/files/usr/bin/bash
set -euo pipefail

: "${PREFIX:?Run this script from Termux.}"
: "${TMPDIR:?Termux TMPDIR is required.}"

for command in termux-x11 proot-distro xdpyinfo am; do
    command -v "$command" >/dev/null || {
        echo "error: $command is not installed in Termux" >&2
        exit 1
    }
done

if DISPLAY=:1 xdpyinfo >/dev/null 2>&1; then
    echo "error: X11 display :1 is already in use; close that session first" >&2
    exit 1
fi

timezone=$(/system/bin/getprop persist.sys.timezone)
if [ -z "$timezone" ]; then
    echo "error: Android did not provide a timezone" >&2
    exit 1
fi

termux-x11 :1 &
x11_pid=$!
cleanup() {
    kill "$x11_pid" 2>/dev/null || true
    wait "$x11_pid" 2>/dev/null || true
}
trap cleanup EXIT

ready=0
for _ in {1..30}; do
    if DISPLAY=:1 xdpyinfo >/dev/null 2>&1; then
        ready=1
        break
    fi
    if ! kill -0 "$x11_pid" 2>/dev/null; then
        break
    fi
    sleep 1
done
if [ "$ready" -ne 1 ]; then
    echo "error: Termux:X11 did not start display :1" >&2
    exit 1
fi

am start -n com.termux.x11/com.termux.x11.MainActivity
proot-distro login --isolated --shared-tmp \
    --env DISPLAY=:1 \
    --env XDG_RUNTIME_DIR=/tmp/tabulaos-runtime \
    --env MOBILE_OS_RENDERER=auto \
    --env LIBGL_ALWAYS_SOFTWARE=1 \
    --env GALLIUM_DRIVER=softpipe \
    --env "TZ=$timezone" \
    tabulaos -- /bin/sh -c '
        set -e
        umask 077
        mkdir -p "$XDG_RUNTIME_DIR"
        chmod 700 "$XDG_RUNTIME_DIR"
        exec /usr/local/lib/mobile-os-shell/mobile-os-session.sh
    '
