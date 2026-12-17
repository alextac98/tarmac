#!/bin/sh
# Offline signer. Check identity against the actual image before signing.
set -eu
export PATH="/br/out/host/bin:$PATH"
cd /release
test -s ca.pem
sha256sum -c SHA256SUMS
work=$(mktemp -d /release/.sign.XXXXXXXX)
trap 'rm -rf "$work"' EXIT
mkdir "$work/input" "$work/output"
cp bundle/rootfs.squashfs bundle/manifest.raucm "$work/input/"
image="$work/input/rootfs.squashfs"
metadata() { unsquashfs -cat "$image" "etc/tarmac/$1"; }

version=$(metadata os-version)
printf '%s\n' "$version" | grep -Eq '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$' || {
 echo "Set a stable OS_VERSION before building a release." >&2; exit 1
}
[ "$(metadata board)" = "$BOARD" ]
if unsquashfs -cat "$image" etc/tarmac/bench.raucb >/dev/null 2>&1; then
 echo "Refusing to sign an image containing a preloaded bench update." >&2
 exit 1
fi
[ "$(wc -c < "$image")" -le 134217728 ]
grep -Fxq "compatible=tarmac-$BOARD-ab1" "$work/input/manifest.raucm"
grep -Fxq "version=$version" "$work/input/manifest.raucm"
grep -Fxq "build=$(metadata version):$(metadata sequence)" "$work/input/manifest.raucm"
# Never ship a build with no way to take its successor.
metadata os-ca.pem > "$work/anchor"
openssl x509 -in ca.pem -out "$work/expected"
cmp "$work/anchor" "$work/expected"
mkdir -p releases
[ ! -e "releases/$version" ] || { echo "Already signed OS $version" >&2; exit 1; }
rauc --cert=/signer.crt --key=/signer.key --keyring=/release/ca.pem bundle "$work/input" "$work/output/os.raucb"
rauc --keyring=/release/ca.pem info "$work/output/os.raucb"
date -u +%Y-%m-%dT%H:%M:%SZ > "$work/output/created"
(cd "$work/output" && sha256sum os.raucb created > os.raucb.sha256)
mv -T "$work/output" "releases/$version"
echo "Signed local/os/$BOARD/releases/$version/os.raucb"
