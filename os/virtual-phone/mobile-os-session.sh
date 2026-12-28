#!/bin/sh
set -eu

if [ -z "${DBUS_SESSION_BUS_ADDRESS:-}" ]; then
    exec dbus-run-session -- "$0"
fi

case "${MOBILE_OS_RENDERER:-software}" in
    software)
        export LIBGL_ALWAYS_SOFTWARE=1
        export GALLIUM_DRIVER=llvmpipe
        ;;
    auto) ;;
    *)
        echo "error: MOBILE_OS_RENDERER must be software or auto" >&2
        exit 1
        ;;
esac

export PATH=/usr/local/bin:/usr/bin:/bin
export XDG_CURRENT_DESKTOP=MobileOS:GNOME
export GTK_THEME=Adwaita:dark
export BROWSER='/usr/bin/python3 /usr/local/lib/mobile-os-shell/runtime/native-app-open.py'
unset WAYLAND_DISPLAY

if [ "${MOBILE_OS_VIRTUAL_PHONE:-0}" = 1 ]; then
    /usr/local/lib/mobile-os-shell/set-display-mode.sh
fi

dbus-update-activation-environment DISPLAY XAUTHORITY XDG_CURRENT_DESKTOP \
    XDG_DATA_DIRS XDG_CONFIG_DIRS

if command -v pulseaudio >/dev/null 2>&1; then
    pulseaudio --start --exit-idle-time=-1
fi

if command -v gnome-keyring-daemon >/dev/null 2>&1; then
    keyring_environment=$(gnome-keyring-daemon --start --components=secrets 2>/dev/null || :)
    if [ -n "$keyring_environment" ]; then
        eval "$keyring_environment"
        dbus-update-activation-environment GNOME_KEYRING_CONTROL
    fi
fi

xset s off
xset -dpms
openbox --config-file /usr/local/lib/mobile-os-shell/openbox.xml &
wm_pid=$!
if command -v dunst >/dev/null 2>&1; then
    dunst -conf "${MOBILE_OS_DUNST_CONFIG:-/usr/local/lib/mobile-os-shell/dunstrc}" &
    notification_pid=$!
else
    echo "error: dunst is missing; application notifications are unavailable" >&2
    notification_pid=
fi
/usr/bin/python3 /usr/local/lib/mobile-os-shell/runtime/clock-service.py present &
clock_presenter_pid=$!
/usr/bin/python3 /usr/local/lib/mobile-os-shell/runtime/volume-key-monitor.py &
volume_keys_pid=$!
cleanup() {
    kill "$clock_presenter_pid" 2>/dev/null || true
    kill "$volume_keys_pid" 2>/dev/null || true
    if [ -n "$notification_pid" ]; then
        kill "$notification_pid" 2>/dev/null || true
    fi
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
