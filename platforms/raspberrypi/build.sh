#!/bin/sh
# Build Tarmac ARM64 binaries and Pi OS development files inside an ARM64 Linux container.
set -eu
[ "$(uname -m)" = aarch64 ] || { echo 'ARM64 Linux build environment required' >&2; exit 1; }

out=/input/local/raspberrypi
bundle="$out/update-bundle"
host=/build/pi/mbedtls
mkdir -p "$out" /build/pi

if [ ! -f "$host/Makefile" ];then
 python3 - <<'PREPARE'
from pathlib import Path
import hashlib, json, tarfile, urllib.request
spec = json.loads(Path('/input/tooling/sources.lock.json').read_text())['sources']['mbedtls']
cache = Path('/build/pi/mbedtls.tar.gz')
if not cache.exists() or hashlib.sha256(cache.read_bytes()).hexdigest() != spec['sha256']:
 with urllib.request.urlopen(spec['url'], timeout=120) as response:
  cache.write_bytes(response.read())
assert hashlib.sha256(cache.read_bytes()).hexdigest() == spec['sha256']
dest = Path('/build/pi/mbedtls-extract')
dest.mkdir(exist_ok=True)
with tarfile.open(cache) as archive:
 archive.extractall(dest, filter='data')
next(dest.iterdir()).rename('/build/pi/mbedtls')
PREPARE
fi

pi_cflags='-O3 -mcpu=cortex-a53'
if [ ! -f "$host/.carfluxoid-cflags" ] || [ "$(cat "$host/.carfluxoid-cflags")" != "$pi_cflags" ];then
 make -C "$host" clean
 printf '%s' "$pi_cflags" > "$host/.carfluxoid-cflags"
fi
make -C "$host" -j4 CFLAGS="$pi_cflags" lib

cc $pi_cflags -DSYS_io_pgetevents_time64=SYS_io_pgetevents \
 -I"$host/include" /input/bridge-aa/src/aa_phone.c \
 "$host/library/libmbedtls.a" "$host/library/libmbedx509.a" "$host/library/libmbedcrypto.a" \
 -lpthread -o "$out/aa-phone"

export CARGO_TARGET_DIR=/build/pi/target
export OPENSSL_NO_VENDOR=1
export RUST_FONTCONFIG_DLOPEN=1
CARFLUXOID_VERSION=$(tr -d '\r\n' < /input/VERSION 2>/dev/null || echo dev)
git_rev=$(git -c safe.directory=/input -C /input rev-parse --short HEAD 2>/dev/null || echo local)
CARFLUXOID_BUILD="$(date -u +%Y%m%d-%H%M)-${git_rev}"
export CARFLUXOID_VERSION CARFLUXOID_BUILD
echo "Building Tarmac v${CARFLUXOID_VERSION} (build ${CARFLUXOID_BUILD})"
for pkg in bridge-aa/carplay-rx dashboard-ui supervisor; do
 cargo build --release --locked --manifest-path "/input/$pkg/Cargo.toml"
done
for app in catplay-aa-rx tarmac-dashboard tarmac-settings tarmac-supervisor; do
 install -m 755 "$CARGO_TARGET_DIR/release/$app" "$out/$app"
 strip "$out/$app"
done
strip "$out/aa-phone"
for app in catplay-aa-rx tarmac-dashboard tarmac-settings; do
 "$out/$app" --self-test
done

# A local systemd development install is separate from the signed device channel.
rm -rf "$bundle"
mkdir -p "$bundle"
cd /input/platforms/raspberrypi
cp "$out/aa-phone" "$out/catplay-aa-rx" "$out/tarmac-settings" "$out/tarmac-dashboard" \
 start-radio.sh start-ap-trial.sh dashboard/dashboard.py car-diag.sh \
 carfluxoid-dashboard.service carfluxoid-web.service carfluxoid-car-diag.service \
 install-dashboard.sh /input/tooling/waiting_iphone_config.py "$bundle/"
(cd "$bundle" && sha256sum ./* > SHA256SUMS && sha256sum -c SHA256SUMS)
cd "$out"
sha256sum aa-phone catplay-aa-rx tarmac-settings tarmac-dashboard tarmac-supervisor > SHA256SUMS
ls -lh aa-phone catplay-aa-rx tarmac-settings tarmac-dashboard tarmac-supervisor
