#!/bin/sh
# Attaches the partition "tabula_home" as /home, where the phone has one. The system itself is small and lies
# inside Android's "super"; what the user keeps belongs on this larger one.
#
# native-session.sh runs this as root before the desktop. Without the partition, /home stays where it was.
# The partition's label tells its state: TABULA_NEW is an empty one, which gets everything that is in /home
# first, and TABULA_HOME is in use. Home must be there 90 seconds after the session began, so nothing here
# may take long.
set -eu

missing=/run/tabula-home-missing   # mobile-os-session.sh tells the user
moved=/home/.moved                 # on the small storage, once /home lies on the large one

say() { echo "storage: $*" || :; }

partition() {
    for entry in /sys/class/block/*/uevent; do
        if grep -qx "PARTNAME=$1" "$entry"; then
            entry=${entry%/uevent}
            echo "/dev/${entry##*/}"
            return
        fi
    done
    return 1
}

give_up() {
    say "$*"
    [ ! -e "$moved" ] || : > "$missing"
    exit 1
}

label() { blkid -p -s LABEL -o value "$1" 2>/dev/null || :; }

# Names, sizes, owners, rights and times of all files, without the folder that every ext4 has.
list() (
    cd "$1" && find . \( -path ./lost+found -o -path ./.moved \) -prune -o -path . -o \
        \( -type d -printf '%m %U %G %P\n' -o -printf '%y %s %m %U %G %T@ %P %l\n' \) | LC_ALL=C sort
)

take_over() {
    new=/run/tabula-home-new
    mkdir -p "$new"
    mount -t ext4 -o noatime "$1" "$new" || return 1
    complete=
    # Another try begins from the beginning. Only an unused partition is emptied here.
    if find "$new" -mindepth 1 -maxdepth 1 ! -name lost+found -exec rm -rf {} + &&
        timeout 45 cp -a /home/. "$new/" && rm -f "$new/.moved" && sync -f "$new" &&
        [ "$(list /home)" = "$(list "$new")" ]; then
        complete=yes
    fi
    umount "$new" || return 1
    [ -n "$complete" ] && e2label "$1" TABULA_HOME && : > "$moved"
}

device=$(partition tabula_home) || {
    [ ! -e "$moved" ] || give_up "the partition for /home is gone"
    exit 0
}
case "$(label "$device")" in
    TABULA_NEW | TABULA_HOME) ;;
    *) give_up "$device is not prepared for /home" ;;
esac
checked=0
timeout 30 e2fsck -p "$device" || checked=$?
[ "$checked" -lt 4 ] || give_up "$device needs a repair by hand, its check ended with $checked"
if [ "$(label "$device")" = TABULA_NEW ]; then
    take_over "$device" || give_up "/home could not be moved to $device"
    say "/home was moved to $device"
fi
mount -t ext4 -o noatime,nosuid,nodev,discard,errors=remount-ro "$device" /home ||
    give_up "$device could not be attached"
say "$device is /home"
