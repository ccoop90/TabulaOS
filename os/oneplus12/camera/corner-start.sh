# Runs inside the Android corner, as /own/start.sh: Android's two service managers and its graphics buffer
# service; with CAMERA=1 also its camera service (started again when it ends, as Android does, TRIES times at
# most). Then our camera program with the given words. Words of the form NAME=VALUE in front are settings:
#   CAMERA=1   start the camera service      TRIES=2   how often
#   WAIT=3     seconds before our program    LIMIT=30  seconds our program may take ("none": as long as it likes)
#   OUT=FILE   our program's output (frames of "stream") goes to FILE
#   FAKE=1     only in an emulated phone: a stand-in for the camera service, if one is there
#              (FAKE_MANAGES=1, FAKE_FAIL_AT=N: see there)
while [ $# -gt 0 ]; do
    case "$1" in
    *=*) export "$1"; shift ;;
    *) break ;;
    esac
done
export TABULA_TELL=${TABULA_TELL:-1}
quiet() { toybox grep --line-buffered -v -E "Key not found|adsprpc|CORE_CFG|VERB\\]|DumpOverriddenSettings"; }
# Puts a name before each line at once. (sed holds every line back until the next one comes, so a program's last words
# were lost when the corner ended.)
label() { awk -v name="$1: " '{ print name $0; fflush() }'; }
servicemanager 2>&1 | label SM &
hwservicemanager 2>&1 | label HW &
toybox sleep 1
/vendor/bin/hw/vendor.qti.hardware.display.allocator-service 2>&1 | label AL &
if [ -n "${FAKE:-}" ]; then
    /data/nativetest64/vendor/fake-camera 2>&1 | label FK &
fi
if [ -n "${CAMERA:-}" ]; then
    (try=1
    while [ $try -le ${TRIES:-2} ]; do
        /vendor/bin/hw/vendor.qti.camera.provider-service_64 2>&1 | quiet | label CP$try
        echo "camera service: ended (start $try)"
        try=$((try + 1))
        toybox sleep 1
    done) &
fi
toybox sleep ${WAIT:-3}
# "timeout" asks our program to stop; it then closes the camera, which switches the camera off. A stream for
# Vision has no limit: it ends when its reader leaves.
if [ "${LIMIT:-30}" = none ]; then limit=; else limit="toybox timeout -k 15 ${LIMIT:-30}"; fi
if [ -n "${OUT:-}" ]; then
    CAMERA_WAIT=${CAMERA_WAIT:-30} $limit /data/nativetest64/vendor/tabula-camera "$@" > "$OUT"
else
    CAMERA_WAIT=${CAMERA_WAIT:-30} $limit /data/nativetest64/vendor/tabula-camera "$@" 2>&1
fi
result=$?
echo "tabula-camera: $result"
# Give the camera service a moment to finish switching off before the corner ends.
if [ -n "${CAMERA:-}${FAKE:-}" ]; then toybox sleep 2; fi
exit $result
