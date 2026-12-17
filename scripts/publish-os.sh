#!/usr/bin/env bash
# Publish only on explicit invocation. Keep signing keys off the publisher.
set -euo pipefail
cd "$(dirname "$0")/.."
board=${BOARD:-rpi02w}
version=${1:-}
[[ $# == 1 && $board =~ ^[a-z0-9-]+$ && -f os/configs/tarmac_${board}_defconfig &&
   $version =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]] || {
    echo 'Usage: BOARD=rpi02w scripts/publish-os.sh X.Y.Z' >&2
    exit 1
}
base="$PWD/local/os/$board"
release="$base/releases/$version"
package="ghcr.io/alextac98/tarmac-os-$board"
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT

# Parse only literal fields in authenticated metadata. Never source shell output.
verify() {
    docker run --rm --network none -v "tarmac-br-$board:/br:ro" \
        -v "$base/ca.pem:/ca.pem:ro" -v "$1:/os.raucb:ro" \
        "${OS_IMAGE:-tarmac-os-build:2025.02.20}" \
        sh -eu -c '
            export PATH=/br/out/host/bin:$PATH
            if [ "$1" = prior ]; then
                # Only the version comparison may outlive its signing leaf.
                rauc --keyring=/ca.pem info --no-check-time --output-format=shell /os.raucb
                exit
            fi
            rauc --keyring=/ca.pem info --output-format=shell /os.raucb
            # Host RAUC lacks json-2 and shell output omits custom handlers.
            # Check the signed verity manifest itself before pushing any bytes.
            rauc --keyring=/ca.pem extract-signature /os.raucb /tmp/cms
            openssl cms -verify -binary -inform DER -in /tmp/cms -CAfile /ca.pem \
                -purpose any -out /tmp/manifest
            grep "^[[:space:]]*\\[" /tmp/manifest > /tmp/groups
            printf "%s\\n" "[update]" "[bundle]" "[image.rootfs]" | cmp /tmp/groups -
        ' verify "${2:-candidate}" > "$tmp/info"
    grep -Fxq "RAUC_MF_COMPATIBLE='tarmac-$board-ab1'" "$tmp/info"
    grep -Fxq "RAUC_MF_FORMAT='verity'" "$tmp/info"
    grep -Fxq "RAUC_MF_IMAGES='1'" "$tmp/info"
    grep -Fxq "RAUC_IMAGE_NAME_0='rootfs.squashfs'" "$tmp/info"
    grep -Fxq "RAUC_IMAGE_CLASS_0='rootfs'" "$tmp/info"
    grep -Fxq "RAUC_MF_HOOKS=''" "$tmp/info"
    grep -Fxq "RAUC_IMAGE_HOOKS_0=''" "$tmp/info"
    grep -Fxq "RAUC_IMAGE_ARTIFACT_0=''" "$tmp/info"
    grep -Fxq "RAUC_IMAGE_VARIANT_0=''" "$tmp/info"
    sed -nE "s/^RAUC_MF_VERSION='([0-9]+\\.[0-9]+\\.[0-9]+)'$/\\1/p" "$tmp/info" > "$tmp/version"
    [[ -s "$tmp/version" ]]
}

test -s "$base/ca.pem"
command -v tarmac-release >/dev/null
(cd "$release" && sha256sum -c os.raucb.sha256)
verify "$release/os.raucb"
[[ $(cat "$tmp/version") == "$version" ]]
hash=$(sha256sum "$release/os.raucb" | cut -d' ' -f1)
(
    cd "$release"
    # Use the original signing time so retries are idempotent.
    created=$(cat created)
    [[ $created =~ ^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z$ ]]
    oras push "$package:candidate-$hash" --artifact-type application/vnd.tarmac.os.v1 \
        --annotation "org.opencontainers.image.created=$created" \
        --annotation "org.opencontainers.image.source=https://github.com/alextac98/tarmac" \
        --export-manifest "$tmp/oci.json" os.raucb:application/octet-stream
)
digest="sha256:$(sha256sum "$tmp/oci.json" | cut -d' ' -f1)"
tarmac-release pull-os "$board" "$digest" "$tmp/verified"
cmp "$tmp/verified/os.raucb" "$release/os.raucb"
oras repo tags "$package" > "$tmp/tags"
if grep -Fxq "$version" "$tmp/tags"; then
    [[ $(oras resolve "$package:$version") == "$digest" ]] || {
        echo "Refusing to replace OS $version" >&2; exit 1
    }
fi
if grep -Fxq stable "$tmp/tags"; then
    current=$(oras resolve "$package:stable")
    if [[ $current != "$digest" ]]; then
        tarmac-release pull-os "$board" "$current" "$tmp/prior"
        verify "$tmp/prior/os.raucb" prior
        prior=$(cat "$tmp/version")
        [[ $prior != "$version" && $(printf '%s\n' "$prior" "$version" | sort -V | tail -1) == "$version" ]] || {
            echo "OS version must advance from $prior" >&2; exit 1
        }
    fi
fi
oras tag "$package@$digest" "$version"
oras tag "$package@$digest" stable
[[ $(oras resolve "$package:stable") == "$digest" ]]
echo "Published $package:$version ($digest)"
