#!/bin/sh
# Installs the program that connects Remus. Its service and its screens belong to the shell.
set -eu

if [ "$#" -ne 2 ]; then
    echo "usage: sh install.sh PREFIX NATIVE_TRANSPORT_BINARY" >&2
    exit 2
fi

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
VERSION_FILE="$SCRIPT_DIR/../../REMUS_VERSION"
if [ ! -x "$2" ]; then
    echo "error: native transport binary is missing or not executable" >&2
    exit 1
fi
expected=$(cat "$VERSION_FILE")
actual=$("$2" --version)
if [ -z "$expected" ] || [ "$actual" != "$expected" ]; then
    echo "error: native transport version does not match REMUS_VERSION" >&2
    exit 1
fi
install -D -m 0755 "$2" "$1/bin/tabula-remus-transport"
echo "Installed the transport of Remus $actual in $1/bin."
