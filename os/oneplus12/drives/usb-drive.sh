#!/bin/sh
# Opens a drive when it is plugged into the phone's USB socket, in a folder under /media, and closes it.
#   usb-drive add sda1       from udev (87-tabula-drives.rules)
#   usb-drive remove sda1    from udev, when it has been pulled out
#   usb-drive eject FOLDER   from Citadel, through pkexec: writes everything and lets go of the drive
# Only what hangs on USB is touched. The phone's own storage has the same kind of names.
set -u
PATH=/usr/sbin:/usr/bin:/sbin:/bin
system=${TABULA_DRIVES_SYSTEM:-}
media=$system/media
user=${TABULA_USER:-mobile}

say() { echo "tabula-drives: $*" >&2; }
die() { say "$*"; exit 1; }

on_usb() {
    case $1 in '' | *[!a-z0-9]*) return 1 ;; esac
    case $(readlink -f "$system/sys/class/block/$1") in */usb[0-9]*/*) return 0 ;; *) return 1 ;; esac
}
# Where this device is open, as the kernel writes it: a space in it is \040.
places_of() { awk -v device="/dev/$1" '$1 == device { print $2 }' "$system/proc/mounts"; }

case ${1:-} in
add)
    device=${2:-}
    on_usb "$device" || die "$device is not on USB"
    [ -z "$(places_of "$device")" ] || exit 0
    # The drive's own name, without what would be a path, an option or unseen.
    name=$(printf %s "${ID_FS_LABEL:-}" | tr -c 'A-Za-z0-9._-' '_' | sed 's/^[.-]*//' | cut -c1-40)
    name=${name:-USB}
    folder=$media/$name
    number=2
    while [ -e "$folder" ] && ! rmdir "$folder" 2> /dev/null; do
        folder=$media/$name-$number
        number=$((number + 1))
    done
    mkdir -p "$folder"
    safe=nosuid,nodev,noexec
    owner=uid=$(id -u "$user"),gid=$(id -g "$user"),umask=0077
    case ${ID_FS_TYPE:-} in
    vfat) set -- -t vfat -o "$safe,$owner,utf8,flush" ;;
    exfat) set -- -t exfat -o "$safe,$owner" ;;
    ntfs) set -- -t ntfs-3g -o "$safe,$owner" ;;
    ext2 | ext3 | ext4 | f2fs) set -- -t "$ID_FS_TYPE" -o "$safe" ;;
    *)
        rmdir "$folder"
        die "$device holds ${ID_FS_TYPE:-nothing known}, which cannot be opened"
        ;;
    esac
    mount "$@" "$system/dev/$device" "$folder" || {
        rmdir "$folder"
        die "$device could not be opened"
    }
    say "$device is open"
    ;;
remove)
    for folder in $(places_of "${2:-none}"); do
        folder=$(printf %b "$(echo "$folder" | sed 's/\\\([0-7]\)/\\0\1/g')")
        case $folder in "$media"/*) umount -l "$folder" && rmdir "$folder" ;; esac
    done
    ;;
eject)
    folder=${2:-}
    case $folder in "$media"/*) ;; *) die "this is no drive" ;; esac
    device=$(awk -v folder="$folder" '$2 == folder { print $1 }' "$system/proc/mounts" | tail -n 1)
    device=${device#/dev/}
    on_usb "$device" || die "this is no drive on USB"
    sync -f "$folder"
    umount "$folder" || die "a program still uses this drive"
    rmdir "$folder"
    # A stick with several parts is let go when the last one is closed.
    part=$(readlink -f "$system/sys/class/block/$device")
    disk=$part
    [ ! -e "$part/partition" ] || disk=${part%/*}
    for other in "$disk" "$disk"/*/; do
        other=$(basename "$other")
        [ -z "$(places_of "$other")" ] || exit 0
    done
    [ ! -w "$disk/device/delete" ] || echo 1 > "$disk/device/delete"
    ;;
*) die "usage: usb-drive add|remove DEVICE, usb-drive eject FOLDER" ;;
esac
