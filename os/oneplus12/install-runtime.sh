#!/bin/sh
# Installs what the shell needs besides its own program, or replaces it on a system that
# has it already. TARGET_ROOT is empty for the running system.
set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
ROOT_DIR=$(CDPATH= cd -- "$SCRIPT_DIR/../.." && pwd)
DEST=${1?usage: install-runtime.sh TARGET_ROOT [--packages | --check | --app-runtime-update]}
LIBRARY="$DEST/usr/local/lib/mobile-os-shell"
RUNTIME="$LIBRARY/runtime"

packages() { # that the session, the shell, its helpers and its apps need, on Debian and Ubuntu
    cat << EOF
xserver-xorg xinit xauth x11-utils x11-xserver-utils openbox dunst wmctrl xdotool
libx11-6 libxcursor1 libxi6 libxkbcommon0 libwayland-client0 libwayland-egl1
dbus polkitd binutils xdg-utils xdg-desktop-portal xdg-desktop-portal-gtk
network-manager modemmanager bluez blueman pulseaudio pulseaudio-utils sound-theme-freedesktop
python3-gi python3-qrcode libglib2.0-bin gir1.2-gtk-3.0
onboard onboard-data at-spi2-core gir1.2-atspi-2.0 gnome-keyring gir1.2-gcr-3 gir1.2-secret-1
gir1.2-gstreamer-1.0 gir1.2-gst-plugins-base-1.0 gir1.2-gst-plugins-bad-1.0
gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-plugins-bad
gstreamer1.0-plugins-ugly gstreamer1.0-libav gstreamer1.0-libcamera gstreamer1.0-nice
evolution-data-server gir1.2-ebook-1.2 gir1.2-ebookcontacts-1.2 gir1.2-edataserver-1.2
gnome-online-accounts gnome-control-center gnome-calendar gnome-clocks gnome-weather
gnome-maps gnome-calculator gnote thunar epiphany-browser
evince libreoffice libreoffice-gtk3 mousepad vlc xarchiver
EOF
}

files() { # each with its mode and its place
    for name in native-app-host native-app-open power-key-monitor volume-key-monitor \
        hardware-settings clock-service courier-service vision-service; do
        echo "0644 scripts/$name.py $RUNTIME/$name.py"
    done
    for name in Gboard.theme Gboard.colors; do
        echo "0644 os/keyboard/$name $RUNTIME/keyboard/$name"
    done
    for name in gtk-3.0/gtk.css gtk-3.0/gtk-dark.css gtk-4.0/gtk.css gtk-4.0/gtk-dark.css; do
        echo "0644 os/themes/Tabula/$name $RUNTIME/themes/Tabula/$name"
    done
    cat << EOF
0755 os/virtual-phone/mobile-os-session.sh $LIBRARY/mobile-os-session.sh
0755 os/virtual-phone/set-display-mode.sh $LIBRARY/set-display-mode.sh
0644 os/virtual-phone/openbox.xml $LIBRARY/openbox.xml
0644 os/virtual-phone/dunstrc $LIBRARY/dunstrc
0644 os/oneplus12/mobile-os-open.desktop $DEST/usr/share/applications/mobile-os-open.desktop
0644 os/oneplus12/mobileos-mimeapps.list $DEST/etc/xdg/mobileos-mimeapps.list
0644 os/oneplus12/mobileos-portals.conf $DEST/etc/xdg/xdg-desktop-portal/mobileos-portals.conf
0644 os/oneplus12/org.gnome.Settings.service $DEST/usr/local/share/dbus-1/services/org.gnome.Settings.service
0644 os/oneplus12/60-mobile-os-webkit-sandbox.conf $DEST/etc/sysctl.d/60-mobile-os-webkit-sandbox.conf
0644 os/oneplus12/60_mobile-os-apps.gschema.override $DEST/usr/share/glib-2.0/schemas/60_mobile-os-apps.gschema.override
0644 os/oneplus12/mobile-os-power-keys.service $DEST/etc/systemd/system/mobile-os-power-keys.service
0644 os/oneplus12/mobile-os-clock.service $DEST/etc/systemd/system/mobile-os-clock.service
0644 os/oneplus12/mobile-os-power.rules $DEST/etc/polkit-1/rules.d/50-mobile-os-power.rules
0644 os/oneplus12/mobile-os-hardware.rules $DEST/etc/polkit-1/rules.d/50-mobile-os-hardware.rules
EOF
}

if [ "${2:-}" = --packages ]; then
    packages
    exit 0
fi
# Check everything first, so that a missing file changes nothing.
files | while read -r mode source target; do
    if [ ! -f "$ROOT_DIR/$source" ]; then
        echo "error: missing runtime asset: $ROOT_DIR/$source" >&2
        exit 1
    fi
done
if [ ! -d "$ROOT_DIR/makepad/widgets/resources" ]; then
    echo "error: missing Makepad runtime resources" >&2
    exit 1
fi
case ${2:-} in
    --check) exit 0 ;;
    --app-runtime-update)
        if [ ! -d "$RUNTIME" ]; then
            echo "error: install the base runtime before updating native apps" >&2
            exit 1
        fi
        ;;
    "")
        if [ -e "$RUNTIME" ]; then
            echo "error: runtime already exists; move it aside before replacing: $RUNTIME" >&2
            exit 1
        fi
        ;;
    *)
        echo "error: unknown option: $2" >&2
        exit 1
        ;;
esac

# Every file is complete before it replaces another one, even if this is interrupted.
files | while read -r mode source target; do
    install -D -m "$mode" "$ROOT_DIR/$source" "$target.new"
    mv -f "$target.new" "$target"
done
install -d -m 0755 "$LIBRARY/assets/makepad_widgets"
cp -a "$ROOT_DIR/makepad/widgets/resources" "$LIBRARY/assets/makepad_widgets/"

# A new system compiles its schemas itself, once all of its programs are there.
if [ -n "${2:-}" ]; then
    if [ -f "$DEST/usr/share/glib-2.0/schemas/org.gnome.epiphany.gschema.xml" ]; then
        glib-compile-schemas --strict "$DEST/usr/share/glib-2.0/schemas"
    fi
    echo "Native app runtime updated; restart Mobile OS to activate it."
    echo "The option --packages lists the packages that it needs."
fi
