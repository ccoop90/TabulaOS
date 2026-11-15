#!/bin/sh
set -eu

if [ -z "${DBUS_SESSION_BUS_ADDRESS:-}" ]; then
    exec dbus-run-session -- "$0"
fi

export LIBGL_ALWAYS_SOFTWARE=1
export GALLIUM_DRIVER=llvmpipe
export PATH=/usr/local/bin:/usr/bin:/bin
export XDG_CURRENT_DESKTOP=MobileOS:GNOME
export GTK_THEME=Adwaita:dark
export BROWSER='/usr/bin/python3 /usr/local/lib/mobile-os-shell/runtime/native-app-open.py'
unset WAYLAND_DISPLAY

dbus-update-activation-environment DISPLAY XAUTHORITY XDG_CURRENT_DESKTOP \
    XDG_DATA_DIRS XDG_CONFIG_DIRS

if command -v pulseaudio >/dev/null 2>&1; then
    pulseaudio --start --exit-idle-time=-1
fi

xset s off
xset -dpms
openbox --config-file /usr/local/lib/mobile-os-shell/openbox.xml &
wm_pid=$!
cleanup() {
    kill "$wm_pid" 2>/dev/null || true
}
trap cleanup EXIT HUP INT TERM

(
    for attempt in $(seq 1 300); do
        window=$(xdotool search --onlyvisible --class '^mobile-os-shell$' 2>/dev/null || true)
        if [ -n "$window" ]; then
            wmctrl -ir "$window" -b add,fullscreen
            exit
        fi
        sleep 1
    done
    echo "error: Mobile OS window did not appear" >&2
) &

/usr/local/bin/mobile-os-shell
