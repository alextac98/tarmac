#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Run on the offline signing machine with the previously built maintainer CLI.
set -eu
umask 077
suffix=
if [ "${1:-}" = --development ]; then
    suffix=-dev
    shift
fi
if [ "$#" -ne 4 ]; then
    echo "Usage: $0 RELEASE_DIR VERSION SEQUENCE PRIVATE_KEY" >&2
    echo "       $0 --development RELEASE_DIR VERSION pr-N-FULL_COMMIT PRIVATE_KEY" >&2
    exit 2
fi
dir=$1
manifest="$dir/tarmac-app.json"
sig="$manifest.sig"
[ ! -e "$sig" ] && [ ! -L "$sig" ] || { echo "Signature already exists" >&2; exit 1; }
tarmac-release "inspect$suffix" "$dir" "$2" "$3"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
openssl pkeyutl -sign -rawin -inkey "$4" -in "$manifest" -out "$tmp/signature"
openssl pkey -in "$4" -pubout -out "$tmp/release.pub"
cp "$tmp/signature" "$sig"
if ! tarmac-release "verify$suffix" "$tmp/release.pub" "$dir" "$2" "$3" >&2; then
    rm -f "$sig"
    exit 1
fi
openssl base64 -A -in "$sig"
printf '\n'
