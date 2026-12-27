#!/bin/sh
# Started by xinit, as root, on the native OnePlus 12 build. Only the X server
# needs root, so the desktop itself runs as the unprivileged phone user.
set -eu

library=/usr/local/lib/mobile-os-shell
runtime=/run/user/1000
# The panel is 1440x3168. Three pixels per layout unit matches the Termux build.
scale=3

xhost '+si:localuser:#1000' >/dev/null

if [ ! -S /run/dbus/system_bus_socket ]; then
    mkdir -p /run/dbus
    [ -s /etc/machine-id ] || dbus-uuidgen > /etc/machine-id
    dbus-daemon --system --fork
fi

backlight=/sys/class/backlight/panel0-backlight
if [ -w "$backlight/brightness" ]; then
    echo $(($(cat "$backlight/max_brightness") * 35 / 100)) > "$backlight/brightness"
fi

sed "s/^\[global\]/&\n    scale = $scale/" "$library/dunstrc" > "$runtime/dunstrc"
chmod 0644 "$runtime/dunstrc"

install -d -o mobile -g mobile /var/log/tabula-apps

if [ -n "${TABULA_SELF_TEST:-}" ]; then
    python3 "$library/native-self-test.py" > /var/log/tabula-self-test.log 2>&1 &
fi

if [ "${TABULA_PRIMARY:-0}" = 1 ]; then
    (
        timeout 60 xdotool search --sync --onlyvisible --class '^mobile-os-shell$' >/dev/null &&
            sleep 3 &&
            xdotool search --onlyvisible --class '^mobile-os-shell$' >/dev/null &&
            "$library/native-hardware.sh" confirm-boot ||
            echo "error: could not confirm the native boot" >&2
    ) &
fi

# Every toolkit has its own setting for the display scale. GSK_RENDERER avoids
# Mesa's software renderer, which leaves part of a resized window undrawn here.
cd /home/mobile
exec setpriv --reuid=mobile --regid=mobile --init-groups \
    env HOME=/home/mobile USER=mobile LOGNAME=mobile \
    XDG_RUNTIME_DIR="$runtime" XDG_SESSION_TYPE=x11 \
    ${TABULA_TZ:+TZ="$TABULA_TZ"} \
    MAKEPAD_DPI_FACTOR="$scale" GDK_SCALE="$scale" QT_SCALE_FACTOR="$scale" \
    GSK_RENDERER=cairo \
    MOBILE_OS_RENDERER=software \
    MOBILE_OS_DUNST_CONFIG="$runtime/dunstrc" \
    MOBILE_OS_APP_LOG_DIR=/var/log/tabula-apps \
    LD_PRELOAD="$library/llvm-oneplus12.so" \
    MOBILE_OS_NATIVE_APP_HOST="$library/runtime/native-app-host.py" \
    "$library/mobile-os-session.sh"
