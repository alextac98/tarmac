#!/usr/bin/env bash
# SPDX-License-Identifier: MIT
# Test the receiver on the host architecture, isolated from devices and host services.
set -euo pipefail
cd "$(dirname "$0")/.."
pin=$(git rev-parse HEAD:catplay)
if [[ ! -e catplay/.git ]] || ! git -C catplay cat-file -e "$pin^{commit}" 2>/dev/null; then
    echo "Missing CatPlay $pin. Run git submodule update --init -- catplay in a clean checkout." >&2
    exit 1
fi
cache="$PWD/local/dev/receiver"
mkdir -p "$cache"
src=$(mktemp -d "$PWD/local/dev/input.XXXXXXXX")
trap 'rm -rf -- "$src"' EXIT

# Use the gitlink, never the potentially modified submodule working tree.
mkdir "$src/catplay"
git -C catplay archive "$pin" | tar -x -C "$src/catplay"
GIT_CEILING_DIRECTORIES="$src" git -C "$src/catplay" apply "$PWD/patches/catplay.patch"
echo "CatPlay $pin patched in a disposable copy"
docker info >/dev/null
if [[ ${1:-} == --check ]]; then exit 0; fi

# Include local edits, but keep Git metadata, credentials, bench data and release outputs out.
git ls-files -z --cached --others --exclude-standard -- \
    'bridge-aa/carplay-rx/*/Cargo.toml' \
    'bridge-aa/carplay-rx/*.rs' 'bridge-aa/carplay-rx/Cargo.*' 'bridge-aa/carplay-rx/assets/*.html' \
    'bridge-aa/carplay-rx/assets/*.png' supervisor/assets/owner.css bridge-aa/tests/test_web.py profiles/subaru-impreza-rs/options.txt |
    while IFS= read -r -d '' path; do
        if [[ -f "$path" ]]; then printf '%s\0' "$path"; fi
    done | tar --null -T - -cf - | tar -C "$src" -xf -
image=tarmac-receiver:dev
docker build -q -t "$image" - < tooling/receiver.Dockerfile
run=(docker run --rm --user "$(id -u):$(id -g)" --cap-drop ALL
     --security-opt no-new-privileges --read-only --tmpfs /tmp:exec
     -e CARFLUXOID_VERSION="$(cat VERSION)" -e CARFLUXOID_BUILD=local
     -v "$src:/input:ro,Z" -v "$cache:/cache:Z" -e CARGO_BUILD_JOBS="${JOBS:-4}")
manifest=bridge-aa/carplay-rx/Cargo.toml
# Only dependency retrieval needs egress. Run build scripts and the HTTP integration
# on isolated loopback, with no host port, devices or host Cargo home mounted.
"${run[@]}" "$image" sh -ec '
    cargo fetch --locked --manifest-path "$1" --target "$(rustc -vV | sed -n "s/^host: //p")"
' sh "$manifest"
"${run[@]}" --network none "$image" sh -ec '
    cargo test --frozen --manifest-path "$1"
    cargo build --frozen --manifest-path "$1"
    "$CARGO_TARGET_DIR/debug/catplay-aa-rx" --self-test
    "$CARGO_TARGET_DIR/debug/tarmac-settings" --self-test
    export AA_WEB_TEST_COMMAND="$CARGO_TARGET_DIR/debug/tarmac-settings"
    export AA_OEM_INFO_TEST_COMMAND="$CARGO_TARGET_DIR/debug/catplay-aa-rx --oem-info"
    python3 -B bridge-aa/tests/test_web.py
' sh "$manifest"
