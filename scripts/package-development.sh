#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Create a local OCI image layout. This script never logs in or publishes.
set -eu
umask 077
if [ "$#" -ne 5 ]; then
    echo "Usage: $0 PUBLIC_KEY SIGNED_DIR VERSION pr-N-FULL_COMMIT NEW_DIR" >&2
    exit 2
fi
key=$1
candidate=$2
version=$3
head=$4
expected=$(tarmac-release verify-dev "$key" "$candidate" "$version" "$head")
mkdir -- "$5"
out=$(cd -- "$5" && pwd -P)
(
    cd -- "$candidate"
    oras push --oci-layout "$out/layout:build" \
        --artifact-type application/vnd.tarmac.app.v1 \
        --annotation "org.opencontainers.image.source=https://github.com/alextac98/tarmac" \
        --annotation "org.opencontainers.image.revision=${head##*-}" \
        --export-manifest "$out/oci.json" \
        tarmac-app.json:application/json tarmac-app.json.sig:application/octet-stream \
        aa-phone:application/octet-stream catplay-aa-rx:application/octet-stream \
        tarmac-settings:application/octet-stream tarmac-dashboard:application/octet-stream
) >&2
digest="sha256:$(sha256sum "$out/oci.json" | cut -d' ' -f1)"
# Read back the exact local artifact before handing out its reference.
oras pull --oci-layout "$out/layout@$digest" -o "$out/verified" >&2
actual=$(tarmac-release verify-dev "$key" "$out/verified" "$version" "$head")
[ "$expected" = "$actual" ] || { echo 'Local artifact mismatch' >&2; exit 1; }
printf '%s@%s\n' "$head" "$digest"
