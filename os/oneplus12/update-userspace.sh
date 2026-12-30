#!/bin/sh
set -eu

fail() { echo "error: $*" >&2; exit 1; }
[ "$(id -u)" = 0 ] || fail "run as root on the Linux target"
[ -f /etc/debian_version ] ||
    { grep -qx 'ID=mobile-os' /etc/os-release && command -v dpkg >/dev/null 2>&1; } ||
    fail "expected Debian-based Linux or the standalone Mobile OS image, not Android"
for tool in flock sha256sum readelf install readlink; do
    command -v "$tool" >/dev/null 2>&1 || fail "required tool '$tool' is missing"
done
BASE=/usr/local/lib/mobile-os-shell
LINK=/usr/local/bin/mobile-os-shell
mkdir -p "$BASE/releases"
exec 9>"$BASE/update.lock"
flock -n 9 || fail "another update is running"
trap 'rm -f "$BASE/next" "$BASE/previous.next" "$LINK.next"' EXIT

# Makes a release the current one, and the one before it the previous one.
select_release() {
    old=$(readlink "$BASE/current" || :)
    if [ -n "$old" ] && [ "$old" != "$1" ]; then
        ln -s "$old" "$BASE/previous.next"
        mv -Tf "$BASE/previous.next" "$BASE/previous"
    fi
    ln -s "$1" "$BASE/next"
    mv -Tf "$BASE/next" "$BASE/current"
    ln -s "$BASE/current/mobile-os-shell" "$LINK.next"
    mv -Tf "$LINK.next" "$LINK"
}

# The other installers put a plain file in place of the link. That is the current release.
adopt_plain_file() {
    [ -f "$LINK" ] && [ "$(readlink "$LINK" || :)" != "$BASE/current/mobile-os-shell" ] ||
        return 0
    present=$(sha256sum "$LINK" | cut -d ' ' -f 1)
    mkdir -p "$BASE/releases/$present"
    install -m 0755 "$LINK" "$BASE/releases/$present/mobile-os-shell"
    select_release "releases/$present"
}

case "${1:-}" in
    install)
        [ "$#" = 3 ] || fail "usage: update-userspace.sh install BINARY EXPECTED_SHA256"
        [ -f "$2" ] || fail "binary is missing"
        hash=$(sha256sum "$2" | cut -d ' ' -f 1)
        [ "$hash" = "$3" ] || fail "SHA256 mismatch"
        readelf -h "$2" | grep -q 'Machine:.*AArch64' || fail "expected AArch64 ELF"
        [ -x "$LINK" ] || fail "install initial userspace first"
        adopt_plain_file
        target="releases/$hash"
        [ "$(readlink "$BASE/current")" != "$target" ] || fail "this release is already current"
        mkdir -p "$BASE/$target"
        install -m 0755 "$2" "$BASE/$target/mobile-os-shell"
        [ "$(sha256sum "$BASE/$target/mobile-os-shell" | cut -d ' ' -f 1)" = "$hash" ] ||
            fail "staged release checksum mismatch"
        ;;
    rollback)
        [ "$#" = 1 ] || fail "usage: update-userspace.sh rollback"
        [ -L "$BASE/current" ] || fail "no previous release is available"
        adopt_plain_file
        [ -L "$BASE/previous" ] || fail "no previous release is available"
        target=$(readlink "$BASE/previous")
        [ -x "$BASE/$target/mobile-os-shell" ] || fail "previous binary is missing"
        expected=${target#releases/}
        [ "$(sha256sum "$BASE/$target/mobile-os-shell" | cut -d ' ' -f 1)" = "$expected" ] ||
            fail "previous release checksum mismatch"
        ;;
    *) fail "usage: update-userspace.sh install BINARY EXPECTED_SHA256 | rollback" ;;
esac

# Written to disk first, or a power cut could leave a link to an empty file.
sync
select_release "$target"
for release in "$BASE"/releases/*; do
    case releases/${release##*/} in
        "$(readlink "$BASE/current")"|"$(readlink "$BASE/previous")") ;;
        *) rm -rf "$release" ;;
    esac
done
echo "Selected $target. User data and boot partitions were not changed."
echo "Restart the phone to use it. If Home then fails, run mobile-os-update rollback and restart."
