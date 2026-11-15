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

case "${1:-}" in
    install)
        [ "$#" = 3 ] || fail "usage: update-userspace.sh install BINARY EXPECTED_SHA256"
        [ -f "$2" ] || fail "binary is missing"
        hash=$(sha256sum "$2" | cut -d ' ' -f 1)
        [ "$hash" = "$3" ] || fail "SHA256 mismatch"
        readelf -h "$2" | grep -q 'Machine:.*AArch64' || fail "expected AArch64 ELF"
        [ -x "$LINK" ] || fail "install initial userspace first"
        if [ -L "$BASE/current" ]; then
            old=$(readlink "$BASE/current")
        else
            initial=$(sha256sum "$LINK" | cut -d ' ' -f 1)
            mkdir -p "$BASE/releases/$initial"
            install -m 0755 "$LINK" "$BASE/releases/$initial/mobile-os-shell"
            old="releases/$initial"
        fi
        target="releases/$hash"
        [ "$old" != "$target" ] || fail "this release is already current"
        mkdir -p "$BASE/$target"
        install -m 0755 "$2" "$BASE/$target/mobile-os-shell"
        [ "$(sha256sum "$BASE/$target/mobile-os-shell" | cut -d ' ' -f 1)" = "$hash" ] ||
            fail "staged release checksum mismatch"
        ;;
    rollback)
        [ "$#" = 1 ] || fail "usage: update-userspace.sh rollback"
        [ -L "$BASE/current" ] && [ -L "$BASE/previous" ] ||
            fail "no previous release is available"
        old=$(readlink "$BASE/current")
        target=$(readlink "$BASE/previous")
        [ -x "$BASE/$target/mobile-os-shell" ] || fail "previous binary is missing"
        expected=${target#releases/}
        [ "$(sha256sum "$BASE/$target/mobile-os-shell" | cut -d ' ' -f 1)" = "$expected" ] ||
            fail "previous release checksum mismatch"
        ;;
    *) fail "usage: update-userspace.sh install BINARY EXPECTED_SHA256 | rollback" ;;
esac

ln -s "$old" "$BASE/previous.next"
mv -Tf "$BASE/previous.next" "$BASE/previous"
ln -s "$target" "$BASE/next"
mv -Tf "$BASE/next" "$BASE/current"
ln -s "$BASE/current/mobile-os-shell" "$LINK.next"
mv -Tf "$LINK.next" "$LINK"
echo "Selected $target. User data and boot partitions were not changed."
echo "Restart with: systemctl restart mobile-os-shell.service"
echo "Verify the UI and journal; if it fails, run update-userspace.sh rollback and restart."
