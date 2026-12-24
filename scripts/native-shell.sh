#!/bin/bash
# Fast desktop testing; ARM64 compatibility is checked separately.
set -euo pipefail

root=$(cd -- "$(dirname -- "$0")/.." && pwd)
action=${1:-run}
if [[ $# -gt 1 || $action != run && $action != check ]]; then
    echo 'usage: native-shell.sh [run|check]' >&2
    exit 2
fi
[[ -n ${DISPLAY:-} ]] || {
    echo 'error: native testing requires a graphical X11 display' >&2
    exit 1
}
for tool in cargo dbus-run-session python3 wmctrl xdotool; do
    command -v "$tool" >/dev/null || {
        echo "error: missing native testing dependency: $tool" >&2
        exit 1
    }
done
python3 -c 'import gi; gi.require_version("Atspi", "2.0"); gi.require_version("Gtk", "3.0"); from gi.repository import Atspi, Gtk'
if [[ $action == check ]]; then
    echo 'PASS: native X11 testing prerequisites (app packages checked when launched).'
    exit 0
fi

cd "$root"
cargo build --bin mobile-os-shell
profile=${MOBILE_OS_NATIVE_PROFILE:-${XDG_DATA_HOME:-$HOME/.local/share}/tabulaos-native-test}
mkdir -p "$profile"/{config,data,cache,state}
export MOBILE_OS_DATA_DIR="$profile/data/mobile-os-shell"
export XDG_CONFIG_HOME="$profile/config"
export XDG_DATA_HOME="$profile/data"
export XDG_CACHE_HOME="$profile/cache"
export XDG_STATE_HOME="$profile/state"
export MOBILE_OS_NATIVE_APP_HOST="$root/scripts/native-app-host.py"
echo "Native desktop test data: $profile"
echo 'Not a sandbox: hardware and power controls affect this host.'
exec dbus-run-session -- "$root/target/debug/mobile-os-shell"
