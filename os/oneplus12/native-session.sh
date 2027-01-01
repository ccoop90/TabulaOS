#!/bin/sh
# Started by xinit, as root, on the native OnePlus 12 build. Only the X server
# needs root, so the desktop itself runs as the unprivileged phone user.
set -eu

library=/usr/local/lib/mobile-os-shell
runtime=/run/user/1000
# The panel is 1440x3168. Three pixels per layout unit matches the Termux build.
scale=3

xhost '+si:localuser:#1000' >/dev/null

# The log may take nothing more, and that must not end anything here.
complain() { echo "error: $*" >&2 || :; }

# For what the desktop can do without: if it fails, that is only reported.
try() { "$@" || complain "$1 failed"; }

# Programs may end when they cannot write to their log, which native-init.c has just begun anew.
# With some space of its own, that does not happen when the storage is full.
try fallocate --keep-size --length 1M /var/log/direct-xinit.log

# What the user keeps can lie on a partition of its own.
try "$library/native-storage.sh" >&2

start_system_bus() {
    mkdir -p /run/dbus
    [ -s /etc/machine-id ] || dbus-uuidgen > /etc/machine-id
    dbus-daemon --system --fork
}
[ -S /run/dbus/system_bus_socket ] || try start_system_bus

# In a subshell, because a value that is no number would end this script.
light_screen() (
    backlight=/sys/class/backlight/panel0-backlight
    [ ! -w "$backlight/brightness" ] ||
        echo $(($(cat "$backlight/max_brightness") * 35 / 100)) > "$backlight/brightness"
)
try light_screen
# For the brightness slider, which runs as the phone user.
for brightness in /sys/class/backlight/*/brightness; do
    [ ! -e "$brightness" ] || { try chgrp video "$brightness"; try chmod 0664 "$brightness"; }
done

configure_notifications() {
    sed "s/^\[global\]/&\n    scale = $scale/" "$library/dunstrc" > "$runtime/dunstrc" &&
        chmod 0644 "$runtime/dunstrc"
}
try configure_notifications

# The volume keys are read by the phone user. The touchscreen stays private to root.
for device in /sys/class/input/event*; do
    case "$(cat "$device/device/name" 2>/dev/null)" in
        gpio-keys|pmic_pwrkey|pmic_resin)
            chgrp input "/dev/input/${device##*/}" && chmod 0640 "/dev/input/${device##*/}" ||
                complain "could not open the volume keys to the phone user"
            ;;
        *haptics*) # The keyboard lets the phone tick under a key.
            chgrp input "/dev/input/${device##*/}" && chmod 0660 "/dev/input/${device##*/}" ||
                complain "could not open the vibration motor to the phone user"
            ;;
    esac
done

if [ -n "${TABULA_SELF_TEST:-}" ]; then
    python3 "$library/native-self-test.py" > /var/log/tabula-self-test.log 2>&1 &
fi

if [ "${TABULA_PRIMARY:-0}" = 1 ]; then
    (
        timeout 60 xdotool search --sync --onlyvisible --class '^mobile-os-shell$' >/dev/null &&
            sleep 3 &&
            xdotool search --onlyvisible --class '^mobile-os-shell$' >/dev/null &&
            "$library/native-hardware.sh" confirm-boot ||
            complain "could not confirm the native boot"
    ) &
fi

# One display pipe needs 8.9 ms to send a picture. The panel allows 9.0 ms at 90 Hz
# but only 7.3 ms at 60 and 120 Hz, where it can overtake the picture and tear it.
# The boot animation has the display first, and ignores a change of rate.
(
    timeout 60 xdotool search --sync --onlyvisible --class '^mobile-os-shell$' >/dev/null &&
        sleep 10 && timeout 15 xrandr --output DSI-1 --mode 1440x3168x90cmd ||
        complain "the screen stays at 60 Hz"
) &

# The cameras start when Vision first asks for one. Until then their service only listens:
# it loads no driver and runs nothing.
camera=/usr/local/lib/tabula-camera/bin/camera-service
[ ! -x "$camera" ] || "$camera" > /var/log/tabula-camera.log 2>&1 &

# These parts load drivers, so they come last and one after the other: a crash then
# shows which of them caused it. Calls come before the comforts. Sound also needs Home's PulseAudio.
autostart() { # its name, how long a crash counts as its fault, its program, what it needs
    [ ! -x "$3" ] || "$library/autostart.sh" "$@" > "/var/log/tabula-$1.log" 2>&1 || :
}
(
    timeout 60 xdotool search --sync --onlyvisible --class '^mobile-os-shell$' >/dev/null || :
    autostart audio 20 /usr/local/lib/tabula-audio/bin/start-audio \
        /sys/class/power_supply/battery/capacity /sys/bus/gprbus
    autostart modem 60 /usr/local/lib/tabula-modem/bin/start-modem /sys/module/ipam
    autostart bluetooth 10 /usr/local/lib/tabula-bluetooth/bin/start-bluetooth /dev/btpower
    autostart nfc 10 /usr/local/lib/tabula-nfc/bin/start-nfc
) &

# The graphics chip, if its driver loads, draws the shell. Without it the processor does.
graphics=/usr/local/lib/tabula-graphics
if [ -x "$graphics/bin/start-graphics" ] &&
    "$graphics/bin/start-graphics" > /var/log/tabula-graphics.log 2>&1; then
    (
        timeout 60 xdotool search --sync --onlyvisible --class '^mobile-os-shell$' > /dev/null &&
            sleep 20 && "$graphics/bin/start-graphics" settled
    ) &
else
    graphics=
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
    MOBILE_OS_RENDERER=software ${graphics:+TABULA_GRAPHICS="$graphics"} \
    MOBILE_OS_DUNST_CONFIG="$runtime/dunstrc" \
    LD_PRELOAD="$library/llvm-oneplus12.so:$library/shm-oneplus12.so" \
    "$library/mobile-os-session.sh"
