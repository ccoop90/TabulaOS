#!/bin/sh
# The X server command xinit runs on the native OnePlus 12 build.
export LD_PRELOAD=/usr/local/lib/mobile-os-shell/xorg-oneplus12.so
exec /usr/lib/xorg/Xorg "$@"
