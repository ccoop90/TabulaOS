#!/bin/sh
# The steps that bring up the OnePlus 12's cameras. The camera service (camera-service.py) runs them, as root.
#
# Only Android's driver and Android's camera service know this phone's cameras. Both are used as the phone's
# own Android has them, read from slot B and never written. The drivers are loaded into Tabula's kernel, which
# is the same as Android's. The camera service runs in a sealed corner (tabula-android.c) beside our own
# camera program (tabula-camera.cpp), which writes the frames into a pipe.
#
#   camera-steps check      attach Android's partitions, compare the files that this relies on with the list
#                           of the ones it was tried with, and try from inside whether the corner is sealed
#   camera-steps drivers    load the four camera drivers; they stay until the phone restarts
#   camera-steps corner     run the camera service and our program in the corner until the input ends, or
#                           until this is asked to end (TERM). The input is our program's: a line
#                           "stream NAME WIDTHxHEIGHT PIPE" for each camera that is wanted, one after the
#                           other, with PIPE as the corner sees it, under its /data. The output is our
#                           program's too: "ready", and "off N" for each camera when it is closed again.
#                           What this step itself says goes to the error output.
#   camera-steps look       between two cameras in a corner that stays: see that the camera devices are
#                           still root's alone, and whether the kernel has reported a fault since the
#                           corner started
#   camera-steps release    detach Android's partitions
#
# Ends with 0 when the step is done, with 3 when the kernel reported a fault, with 4 when the drivers were
# left out because the phone restarted while they loaded last time, with 5 when Android's files are not the
# tried ones, with 6 while the stabilizer check that the camera driver runs at its start has not ended, with
# 7 while another part of the phone is still starting, and with 1 for anything else. What it prints goes to
# the service's log.
set -u
# The tests put stand-ins in front, and a folder in place of the phone's own.
PATH=${TABULA_CAMERA_PATH:-}/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
S=${TABULA_CAMERA_SYSTEM:-}
LIB=${TABULA_CAMERA_LIBRARY:-/usr/local/lib/tabula-camera}
A=$LIB/bin/tabula-android
OWN=$LIB/own
# Both are memory: a restart of the phone removes them. The first holds our logs and the corner's own
# versions of files; under the second the launcher attaches Android.
T=$S/run/tabula-camera
M=$S/run/tabula-android
STATE=$S/var/lib/tabula-camera
CONFIGURATION=odm/etc/camera/CameraHWConfiguration.config

say() { echo "camera: $*"; }
mkdir -p $T/log && chmod 700 $T/log || { say "no folder for the logs"; exit 1; }

# The kernel's lines since "$mark" (all of the last ones, if the mark has scrolled away).
since() {
    dmesg > $T/log/kernel.tmp
    if grep -q -F "$mark" $T/log/kernel.tmp; then
        sed -n "/$mark/,\$p" $T/log/kernel.tmp
    else
        tail -n 3000 $T/log/kernel.tmp
    fi
    rm -f $T/log/kernel.tmp
}
fault() { since | grep -q -E 'Oops|BUG:|Unable to handle|CFI failure|Call trace'; }
# Lines of the camera drivers and of faults only; nothing of the network or the modem.
ours() {
    since | grep -v -F "$mark" | awk '/CAM_[A-Z]+:|Oops|BUG:|Unable to handle|Call trace|CFI failure/ { print; next }
        { low = tolower($0) }
        low ~ /synx|ipclite|smmu_proxy|camera|firmware/ &&
            low !~ /wlan|cnss|wifi|ssid|qca|cfg80211|rmnet|ipa|qmi|modem/ { print }'
}
after_fault() {
    since | sed -n '/Oops\|BUG:\|Unable to handle\|CFI failure/,$p' |
        grep -v -i -E 'wlan|cnss|wifi|ssid|qca|cfg80211|rmnet|qmi|modem' | cut -c1-200 | head -60
}

# Whether a launcher runs: that is a corner, since every process of ours in and around one has its name. One
# that has ended and only waits to be collected does not count.
launcher_runs() {
    for each in $(grep -l -x tabula-android $S/proc/[0-9]*/comm 2>/dev/null); do
        case $(cut -d' ' -f3 "${each%comm}stat" 2>/dev/null) in Z|X|'') ;; *) return 0 ;; esac
    done
    return 1
}

attach() {
    super=${TABULA_CAMERA_SUPER:-}
    [ -n "$super" ] || for each in $S/sys/class/block/*/uevent; do
        grep -q -x PARTNAME=super "$each" && super=$S/dev/$(basename "$(dirname "$each")")
    done
    [ -e "$super" ] || { say "no super partition"; return 1; }
    "$A" mount "$super" > /dev/null || { say "could not attach Android's partitions"; return 1; }
}

# The devices that the camera drivers add: all of these kinds but the ones that were there before them.
nodes() { ls $S/dev/video* $S/dev/media* $S/dev/v4l-subdev* $S/dev/synx_device 2>/dev/null; }
# They belong to root alone. Android's camera service gets its own copies in the corner. Outside it, no
# program of the phone's user (which is in the group "video") is to open them: GStreamer opens every
# /dev/video* that it may open when it looks for cameras and encoders. udev gives each of them to that group
# a moment after it has appeared, and would again whenever it is asked to go through the devices, unless
# the rule that is installed with this (86-tabula-camera.rules) keeps it from that. So this waits until udev
# has nothing left to do, and it runs after every driver and before every use of a camera. It counts in
# "opened" how many it found open to others, and says which device or control file still is, if one is.
opened=0
only_root() {
    udevadm settle --timeout=10 > /dev/null 2>&1
    for node in $(nodes); do
        grep -q -x -F "$node" $T/log/nodes.before 2>/dev/null && continue
        [ "$(stat -c %a "$node")" = 600 ] || opened=$((opened + 1))
        chown 0:0 "$node"
        chmod 600 "$node"
        [ "$(stat -c %a "$node")" = 600 ] || { say "$node is still open to other programs"; return 1; }
    done
    control_files
}

# The camera driver also puts control files into /proc, and it lets every program write them: through
# OIS/OISControl anything could write into the memory of a stabilizer. Android keeps its programs from
# them with SELinux, which Tabula does not have. Here they become root's alone, and the corner does not
# have them at all.
control_files() {
    for each in $S/proc/OIS $S/proc/OIS/* $S/proc/cam_kern_fb; do
        [ -e "$each" ] || continue
        chmod go-rwx "$each"
        case $(stat -c %a "$each") in
            *00) ;;
            *) say "$each is still open to every program"; return 1 ;;
        esac
    done
}

# udev runs a helper on every new video device (v4l_id, from its rules file 60-persistent-v4l.rules), and
# the helper opens the device to ask what it can do. The camera driver does not bear that while it loads:
# it puts the device of its image processor into /dev a few milliseconds before it is ready behind it, and
# an opening in that gap stops the kernel (cam_icp_subdev_open), which restarts the phone. So Tabula's file
# of the same name, which is installed with this, switches udev's own off, and no driver is loaded while
# a rules file that udev reads still runs the helper. This names such files. udev reads these folders in
# this order, and a file stands for every file of its name in a later folder.
helper_rules() {
    seen=
    for folder in etc run usr/local/lib usr/lib lib; do
        for file in $S/$folder/udev/rules.d/*.rules; do
            # Only a file is taken to stand for its name, or a link to one or to the null device, which is
            # the usual way to switch a name off.
            [ -f "$file" ] || [ -c "$file" ] || continue
            name=${file##*/}
            case " $seen " in *" $name "*) continue ;; esac
            seen="$seen $name"
            if grep -v -E '^[[:space:]]*#' "$file" | grep -q v4l_id; then echo "$file"; fi
        done
    done
}

# Makes the corner's own versions of files of Android in $T/instead, from the attached partitions. The
# launcher lays each over the file of the same path, in the corner only ("run --instead FOLDER"). Slot B
# itself is never written.
#
# The phone maker's camera configuration says which kind of face detection Android's camera service uses
# for an app that is not the maker's own: the plain kind, which the phone's processor does itself, for
# camera 1 (the front camera), and for every other camera a kind that runs on the compute processor. Tabula
# leaves that processor off and the corner cannot reach it, so the camera service would end itself at the
# first frame of a back camera ("BITML init failed, fatal!"). Here every camera gets the plain kind.
instead() {
    I=$T/instead
    rm -rf $I
    mkdir -p $I/odm/etc/camera && chmod 700 $I || return 1
    sed '/^\[3rduseSWfd\]/,/^\[/ s/^\([[:space:]]*cameraid[[:space:]]*=\).*/\1 0; 1; 2; 3; 4; 5;/' \
        $M/$CONFIGURATION > $I/$CONFIGURATION
    if [ "$(grep -c '^[[:space:]]*cameraid[[:space:]]*= 0; 1; 2; 3; 4; 5;$' $I/$CONFIGURATION)" != 1 ] ||
       [ "$(wc -l < $I/$CONFIGURATION)" != "$(wc -l < $M/$CONFIGURATION)" ]; then
        say "Android's camera configuration is not as expected (no list of cameras for the plain face detection)"
        return 1
    fi
    INSTEAD="--instead $I"
}

case ${1:-} in
check)
    attach || exit 1
    # Drivers and programs of another Android than the tried one are not loaded and not run.
    if ! (cd $M && sha256sum -c "$LIB/etc/android-files.sha256") > $T/log/files.log 2>&1; then
        say "files of this phone's Android are not the ones that the camera was tried with:"
        grep -v ': OK$' $T/log/files.log | cut -c1-200 | head -8
        exit 5
    fi
    say "all $(grep -c . "$LIB/etc/android-files.sha256") files of Android are the tried ones"
    if ! timeout -k 5 30 "$A" run "$OWN" /data/nativetest64/vendor/seal > $T/log/seal.log 2>&1 ||
            ! grep -q -x "seal: holds" $T/log/seal.log; then
        grep -E "NOT REFUSED|VISIBLE|BROKEN|tabula-android:" $T/log/seal.log | cut -c1-200 | head -20
        say "the corner is not sealed"
        exit 1
    fi
    say "the corner is sealed"
    instead || exit 1
    # The corner must see its own version of the configuration, and must not be able to change it.
    seen=$(timeout -k 5 30 "$A" run $INSTEAD "$OWN" /system/bin/sh -c \
        "grep -c -F '0; 1; 2; 3; 4; 5;' /$CONFIGURATION; echo x >> /$CONFIGURATION && echo WRITTEN" 2>&1)
    if ! echo "$seen" | grep -q -x 1 || echo "$seen" | grep -q WRITTEN; then
        echo "$seen" | cut -c1-200 | head -8
        say "the corner does not have its own version of Android's camera configuration"
        exit 1
    fi
    say "the corner has its own version of Android's camera configuration"
    ;;
drivers)
    mark="tabula-camera drivers $(date +%s)"
    echo "$mark" >> $S/dev/kmsg
    note=$STATE/starting
    # Loads the drivers that are not loaded yet and waits for the stabilizer check. Returns what the step
    # ends with.
    load() {
        if [ $loaded_before = 0 ]; then
            # Once for each start of the phone: a try that ended early has left its devices behind.
            [ -e $T/log/nodes.before ] || nodes > $T/log/nodes.before
            "$A" firmware $(ls $M/vendor/firmware | grep -E '^CAMERA_ICP') > /dev/null ||
                { say "the kernel was not told where the cameras' firmware is"; return 1; }
            for name in ipclite synx-driver smmu_proxy_dlkm camera; do
                [ ! -d $S/sys/module/$(echo $name | tr - _) ] || continue
                "$A" drivers $name > /dev/null || { say "$name did not load"; ours | tail -20; return 1; }
                # It has found its parts when this returns. A moment for what it does beside that.
                sleep 0.2
                only_root > /dev/null
                if fault; then say "the kernel reported a fault after $name"; after_fault; return 3; fi
            done
        fi
        # When the camera driver starts, it compares the firmware of the tele camera's stabilizer with its own
        # copy, as it does at every start of Android, and rewrites it only if the two differ. That must not be
        # interrupted, and no camera is used before it has ended. The kernel's log tells: twenty seconds for
        # the check to appear there, and forty in all for its end, which comes at once when nothing is
        # rewritten. After that the user is told to wait and not to restart the phone, and the next try looks
        # again. Drivers that were loaded long ago may have no line left in the log.
        started=0
        for wait in $(seq 1 40); do
            dmesg > $T/log/kernel.now
            grep -q 'exit update_ois_firmware' $T/log/kernel.now && { started=2; break; }
            grep -q -E 'ois download fw thread|update_ois_firmware' $T/log/kernel.now && started=1
            [ $started = 0 ] && { [ $loaded_before = 1 ] || [ $wait -ge 20 ]; } && break
            sleep 1
        done
        rm -f $T/log/kernel.now
        if [ $started = 1 ]; then
            say "THE STABILIZER CHECK HAS NOT ENDED. Do not restart the phone; look with: dmesg | grep -i ois"
            return 6
        fi
        if [ $loaded_before = 1 ]; then
            [ -e $S/dev/video0 ] || { say "the drivers are loaded, but there are no camera devices"; return 1; }
            only_root || return 1
            [ $opened = 0 ] || say "devices found open to other programs again and closed: $opened"
            say "the drivers were loaded before"
            return 0
        fi
        only_root || return 1
        ours > $T/log/drivers.log
        grep -i -E 'fw_ver|no need to update|update ois fw' $T/log/drivers.log | cut -c1-200 | head -8
        if [ $started = 2 ]; then
            say "the stabilizer check has ended"
        else
            say "the stabilizer check did not start (no line of it in the kernel's log)"
        fi
        if fault; then say "the kernel reported a fault"; after_fault; return 3; fi
        [ -e $S/dev/video0 ] || { say "the drivers loaded, but there are no camera devices"; return 1; }
        say "the drivers are loaded: $(nodes | grep -c -v -x -F -f $T/log/nodes.before) new devices," \
            "$(wc -l < $T/log/drivers.log) lines of theirs in the kernel's log;" \
            "found open to other programs and closed: $opened"
    }
    if [ -d $S/sys/module/camera ]; then
        loaded_before=1
    else
        loaded_before=0
        [ -f $M/vendor_dlkm/lib/modules/camera.ko ] || { say "Android's partitions are not attached"; exit 1; }
        helper=$(helper_rules)
        if [ -n "$helper" ]; then
            say "udev would open the camera devices while their driver loads, which can restart the phone:" \
                "v4l_id in" $helper
            say "nothing is loaded (Tabula's 60-persistent-v4l.rules in /etc/udev/rules.d switches that off)"
            exit 1
        fi
        # A driver that fails can restart the phone. A note stays on disk while the drivers load and a little
        # longer. If it is still there at the next try, the phone has restarted meanwhile: that try is left
        # out, and the one after it loads them again.
        if [ -e "$note" ]; then
            rm -f "$note"
            sync
            say "left out this time, because the phone restarted while the drivers loaded last time"
            exit 4
        fi
        # Every other driver that the camera driver needs has to be there already.
        missing=
        for name in $(grep -E '(^|/)camera\.ko:' $M/vendor_dlkm/lib/modules/modules.dep | cut -d: -f2); do
            name=$(basename "$name" .ko | tr - _)
            case $name in synx_driver|ipclite|smmu_proxy_dlkm) continue ;; esac
            [ -d $S/sys/module/$name ] || missing="$missing $name"
        done
        [ -z "$missing" ] || { say "drivers that are not loaded:$missing"; exit 1; }
        # Sound and the modem start by themselves after the phone, one after the other, and each keeps such a
        # note while it does (autostart.sh): a crash is put down to the part whose note is on disk. So the
        # cameras wait until no other part is starting. In the phone's first five minutes two looks a second
        # apart must both say so, since the first part may just have finished and the second not begun.
        others() { ls $S/var/lib/tabula-*/starting 2>/dev/null | grep -v -x -F "$note"; }
        looks=2
        [ "$(cut -d. -f1 $S/proc/uptime 2>/dev/null || echo 0)" -lt 300 ] || looks=1
        quiet=0
        for wait in $(seq 1 150); do
            if [ -n "$(others)" ]; then quiet=0; else quiet=$((quiet + 1)); fi
            [ $quiet -lt $looks ] || break
            sleep 1
        done
        [ $quiet -ge $looks ] || { say "another part of the phone is still starting:" $(others); exit 7; }
        # Switching the phone off or restarting it meanwhile is not a crash. The phone's start program then
        # asks every process to end and gives it two seconds: the note goes at once, also while a driver
        # loads, which cannot be interrupted. That is why the work is done beside this, which only waits. A
        # hang-up, as the session's when it ends, stops nothing here.
        trap '' HUP
        trap 'rm -f "$note"; exit 143' TERM
        if ! mkdir -p "$STATE" || ! touch "$note"; then say "could not write $note"; exit 1; fi
        sync &
        wait $!
    fi
    (trap - TERM; load) &
    wait $!
    result=$?
    if [ $result = 0 ]; then
        # Some faults show only a little later, with the first use of a camera: the note stays twenty seconds
        # more. That holds for one that an earlier try left too, when it gave up waiting for the stabilizer
        # check.
        [ ! -e "$note" ] ||
            (trap '' HUP; trap 'rm -f "$note"; exit 0' TERM; sleep 20 & wait $!; rm -f "$note"; sync) > /dev/null 2>&1 &
    elif [ $loaded_before = 0 ] && [ $result != 3 ] && [ $result != 6 ]; then
        # After a fault of the kernel, and while the stabilizer check has not ended, the note stays: if the
        # phone restarts now, its next start leaves the cameras out once.
        rm -f "$note"
    fi
    exit $result
    ;;
corner)
    # The input and the output are our program's, which the corner alone gets. What is said here goes to the
    # other output, which is the service's log too.
    exec 3<&0 4>&1 1>&2
    [ $# = 1 ] || { say "usage: camera-steps corner"; exit 1; }
    [ -e $S/dev/video0 ] || { say "the camera drivers are not loaded"; exit 1; }
    only_root || exit 1
    [ $opened = 0 ] || say "devices found open to other programs again and closed: $opened"
    if launcher_runs; then say "a corner is running already"; exit 1; fi
    # Asked to end, this asks our program in the corner, which then closes its camera in order and leaves, so
    # that the corner ends by itself. A corner that is still there ten seconds later is ended from here. Either
    # way this still says what happened. Asked before the corner has started, it starts none.
    #
    # A second request can come at any moment while the first one is dealt with, as when the phone is switched
    # off: its start program asks, and so does the camera service. The shell (dash) then gives the command that
    # is just ending the exit status from before the first request. So "stop" and "ask" decide nothing by an
    # exit status, as "[ ... ] ||" would: they use "case", which has none.
    asked=
    corner=
    watch=
    # Our program is known by its first word. Its name is no help: Android's libraries give its first thread a
    # name of theirs.
    ask_our_program() {
        for each in $(grep -l -a -z -x /data/nativetest64/vendor/tabula-camera $S/proc/[0-9]*/cmdline 2>/dev/null); do
            each=${each%/cmdline}
            kill -TERM "${each##*/}" 2>/dev/null
        done
    }
    ask() {
        # Once is enough.
        case $watch in
            "")
                # More than once only for our program, which may just be starting.
                (for round in 1 2 3 4 5; do ask_our_program; sleep 2; done; kill $corner 2>/dev/null) \
                    > /dev/null 2>&1 3<&- 4>&- &
                watch=$!
                ;;
        esac
    }
    stop() {
        # What comes after the first request changes nothing.
        trap : TERM INT HUP
        asked=" (asked to end)"
        case $corner in
            "") ;;
            *) ask ;;
        esac
    }
    trap stop TERM INT HUP
    attach || exit 1
    instead || exit 1
    # The logs of the last corners stay, in memory. They hold thousands of lines of Android's camera service.
    ls -t $T/log/corner-*.log 2>/dev/null | tail -n +8 | while read -r old; do rm -f "$old" "${old%.log}.kernel"; done
    name=corner-$(date +%H%M%S)
    mark="tabula-camera $name $$"
    echo "$mark" >> $S/dev/kmsg
    # For the looks between two cameras.
    echo "$mark" > $T/log/mark
    [ -z "$asked" ] || { say "asked to end before the corner started"; exit 1; }
    # Android's camera service is ready some seconds after its start, and our program waits for it and
    # then stays, for one camera after the other: the service ends itself when its caller leaves, and is not
    # started again. The corner has no time limit.
    "$A" run $INSTEAD "$OWN" /system/bin/sh /own/start.sh ${TABULA_CAMERA_CORNER:-CAMERA=1 TRIES=1} WAIT=1 \
        CAMERA_WAIT=60 LIMIT=none serve <&3 3>&4 4>&- > $T/log/$name.log 2>&1 &
    corner=$!
    # Only the corner has our program's input and output from here on, so that its answers end when it does.
    exec 3<&- 4>&-
    [ -z "$asked" ] || ask
    wait $corner
    result=$?
    while kill -0 $corner 2>/dev/null; do wait $corner; result=$?; done
    # From here on nothing keeps this from saying what happened.
    trap : TERM INT HUP
    [ -z "$watch" ] || kill $watch 2>/dev/null
    ours > $T/log/$name.kernel
    # Our program's lines; of Android's services only how much they said.
    grep -v -E "^(SM|HW|AL|FK|CP[0-9]*): " $T/log/$name.log | grep -v -i serialno | cut -c1-300 | tail -n 30
    theirs=$(grep -c -E '^CP[0-9]*: ' $T/log/$name.log)
    crashes=$(grep -E '^CP[0-9]*: ' $T/log/$name.log | grep -c -E 'CRASH|SIGSEGV|SIGABRT|Fatal signal')
    say "the corner ended with $result$asked; Android's camera service said $theirs lines, $crashes of a crash;" \
        "the kernel $(wc -l < $T/log/$name.kernel) of the camera drivers; log: $T/log/$name.log"
    if fault; then say "the kernel reported a fault"; after_fault; exit 3; fi
    exit $result
    ;;
look)
    [ -e $S/dev/video0 ] || { say "the camera drivers are not loaded"; exit 1; }
    mark=$(cat $T/log/mark 2>/dev/null)
    [ -n "$mark" ] || { say "no corner has run"; exit 1; }
    only_root || exit 1
    [ $opened = 0 ] || say "devices found open to other programs again and closed: $opened"
    if fault; then say "the kernel reported a fault"; after_fault; exit 3; fi
    ;;
release)
    "$A" release || exit 1
    ;;
*)
    echo "usage: camera-steps check | drivers | corner | look | release" >&2
    exit 2
    ;;
esac
