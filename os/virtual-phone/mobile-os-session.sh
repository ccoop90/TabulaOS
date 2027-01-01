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

# The time zone that was chosen in Settings, if there is one.
kept="${MOBILE_OS_DATA_DIR:-${XDG_DATA_HOME:-${HOME:-}/.local/share}/mobile-os-shell}/time-zone"
zone=
[ ! -f "$kept" ] || read -r zone < "$kept" || :
case $zone in
    '' | /* | *..* | *[!A-Za-z0-9_+/-]*) ;;
    *) [ ! -f "/usr/share/zoneinfo/$zone" ] || export TZ="$zone" ;;
esac

# The log may lie on a full storage, and that must not end anything here.
complain() { echo "error: $*" >&2 || :; }

# For what the desktop can do without: if it fails, that is only reported.
try() { "$@" || complain "$1 failed"; }

if [ "${MOBILE_OS_VIRTUAL_PHONE:-0}" = 1 ]; then
    try /usr/local/lib/mobile-os-shell/set-display-mode.sh
fi

try dbus-update-activation-environment DISPLAY XAUTHORITY XDG_CURRENT_DESKTOP \
    XDG_DATA_DIRS XDG_CONFIG_DIRS

if command -v pulseaudio >/dev/null 2>&1; then
    try pulseaudio --start --exit-idle-time=-1
fi

if command -v gnome-keyring-daemon >/dev/null 2>&1; then
    keyring_environment=$(gnome-keyring-daemon --start --components=secrets 2>/dev/null || :)
    if [ -n "$keyring_environment" ]; then
        eval "$keyring_environment"
        try dbus-update-activation-environment GNOME_KEYRING_CONTROL
    fi
fi

try xset s off
try xset -dpms

# Runs a part of the desktop, and starts it again whenever it fails. The pause before that grows each
# time, and is short again for a part that has run for ten minutes.
keep_running() {
    pause=1
    # What has just been started can miss the first signal.
    trap 'kill "${!:-}" 2>/dev/null || :; sleep 0.1; kill "${!:-}" 2>/dev/null || :; exit' TERM
    while read -r began _ < /proc/uptime; "$@" & ! wait "$!"; do
        read -r ended _ < /proc/uptime
        [ $((${ended%.*} - ${began%.*})) -lt 600 ] || pause=1
        complain "starting this again: $*"
        sleep "$pause" & wait "$!" || :
        [ "$pause" -ge 300 ] || pause=$((pause * 2))
    done
}
parts=
start() {
    keep_running "$@" &
    parts="$parts $!"
}
runtime=/usr/local/lib/mobile-os-shell/runtime
start openbox --config-file /usr/local/lib/mobile-os-shell/openbox.xml
if command -v dunst >/dev/null 2>&1; then
    start dunst -conf "${MOBILE_OS_DUNST_CONFIG:-/usr/local/lib/mobile-os-shell/dunstrc}"
else
    complain "dunst is missing; application notifications are unavailable"
fi
# See native-storage.sh: the desktop has begun without the user's files.
tell_missing() {
    gdbus wait --session --timeout 30 org.freedesktop.Notifications &&
        gdbus call --session --dest org.freedesktop.Notifications --object-path /org/freedesktop/Notifications \
            --method org.freedesktop.Notifications.Notify -- Tabula 0 '' 'Your files are not attached' \
            'The large storage could not be opened. Nothing was deleted. Restart the phone before you set anything up again.' \
            '[]' '{"urgency": <byte 2>}' 0 > /dev/null
}
[ ! -e /run/tabula-home-missing ] || try tell_missing &
start /usr/bin/python3 "$runtime/clock-service.py" present
# With systemd, mobile-os-clock.service does this.
[ "$(cat /proc/1/comm)" = systemd ] || start /usr/bin/python3 "$runtime/clock-service.py" run
start /usr/bin/python3 "$runtime/volume-key-monitor.py"
trap 'kill $parts 2>/dev/null || :' EXIT HUP INT TERM

(
    for attempt in $(seq 1 300); do
        window=$(xdotool search --onlyvisible --class '^mobile-os-shell$' 2>/dev/null || true)
        if [ -n "$window" ]; then
            wmctrl -ir "$window" -b add,fullscreen
            exit
        fi
        sleep 1
    done
    complain "Mobile OS window did not appear"
) &

/usr/local/bin/mobile-os-shell
# Not reached if the shell crashed. native-init.c counts crashes.
[ -z "${TABULA_SHELL_ENDED:-}" ] || : > "$TABULA_SHELL_ENDED"
