#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Exercise real TLS, authentication, verification, exec and reboot selection.
set -euo pipefail
cd "$(dirname "$0")/.."
cache="$PWD/local/dev/receiver"
mkdir -p "$cache"
src=$(mktemp -d "$PWD/local/dev/rehearsal.XXXXXXXX")
trap 'rm -rf -- "$src"' EXIT
mkdir "$src"/{supervisor,update-registry}
cp -r supervisor/{Cargo.*,src,assets} "$src/supervisor/"
cp -r update-registry/{Cargo.*,src} "$src/update-registry/"
image=tarmac-receiver:dev
docker build -q -t "$image" - < tooling/receiver.Dockerfile
build=(docker run --rm --user "$(id -u):$(id -g)" --cap-drop ALL
       --security-opt no-new-privileges --read-only --tmpfs /tmp:exec
       -v "$src:/input:ro,Z" -v "$cache:/cache:Z" -e CARGO_BUILD_JOBS="${JOBS:-4}")
"${build[@]}" "$image" cargo fetch --locked --manifest-path supervisor/Cargo.toml
"${build[@]}" --network none "$image" cargo build --frozen --manifest-path supervisor/Cargo.toml
# Rehearse the current settings and report endpoints even with a warm cache.
settings="$cache/target/debug/tarmac-settings"
if [[ ! -x "$settings" ]] || [[ -n $(find bridge-aa/carplay-rx/{settings,config,assets} -type f -newer "$settings" -print -quit) ]]; then
    scripts/dev-receiver.sh
fi
cp "$cache"/target/debug/{tarmac-supervisor,tarmac-settings} scripts/provision.py tests/update_rehearsal.py "$src/"
chmod 755 "$src"
# NET_ADMIN only sets the AP IP on this container's isolated loopback.
# No clock capability, host ports, devices or writable host mounts.
# Supply the mDNS result here to exercise real TLS name checks without a radio.
docker run --rm --network none --add-host tarmac.local:172.31.0.2 --cap-drop ALL --cap-add NET_ADMIN \
    --cap-add NET_BIND_SERVICE --cap-add SETUID --cap-add SETGID \
    --security-opt no-new-privileges -v "$src:/input:ro,Z" "$image" \
    python3 -B -u update_rehearsal.py
