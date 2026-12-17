#!/bin/sh
# Build Tarmac OS (Buildroot ARM64 A/B SD card image).
set -eu

BR_VER=2025.02.20
BR_SHA=fa79fa606387b3d485a6cfd30eb2302b2cc30775ffb668f2a1269ff4c9674b6b
BR_URL="https://buildroot.org/downloads/buildroot-${BR_VER}.tar.xz"
BR_TAR="/br/dl/buildroot-${BR_VER}.tar.xz"
BR_SRC="/br/src/buildroot-${BR_VER}"
BR_OUT="/br/out"
BOARD=${BOARD:-rpi02w}
case "$BOARD" in *[!a-z0-9-]*) exit 1 ;; esac
CONFIG="/input/os/configs/tarmac_${BOARD}_defconfig"
[ -f "$CONFIG" ] || { echo "Unsupported board $BOARD" >&2; exit 1; }
OUT_DIR="/input/local/os/$BOARD"
export BOARD OS_VERSION="${OS_VERSION:-$(cat /input/VERSION)}"

mkdir -p /br/dl /br/src "$BR_OUT" "$OUT_DIR"

if [ ! -f "$BR_TAR" ] || [ "$(sha256sum "$BR_TAR" | awk '{print $1}')" != "$BR_SHA" ]; then
 echo "Downloading Buildroot ${BR_VER}..."
 curl -fsSL "$BR_URL" -o "$BR_TAR"
fi
actual=$(sha256sum "$BR_TAR" | awk '{print $1}')
[ "$actual" = "$BR_SHA" ] || { echo "Buildroot SHA256 mismatch: $actual" >&2; exit 1; }

if [ ! -d "$BR_SRC" ]; then
 tar -xf "$BR_TAR" -C /br/src
fi

export BR2_DL_DIR=/br/dl
export FORCE_UNSAFE_CONFIGURE=1

sed "s/@BOARD@/$BOARD/g" /input/os/common/buildroot.fragment "$CONFIG" > /br/tarmac_defconfig
make -C "$BR_SRC" O="$BR_OUT" BR2_EXTERNAL=/input/os BR2_DEFCONFIG=/br/tarmac_defconfig defconfig
# The local USB package has a fixed version. Discard its rsync and build
# stamps so a cached Buildroot volume always uses this checkout's driver.
make -C "$BR_OUT" aa-bulk-dirclean
make -C "$BR_OUT" -j"$(nproc)" BR2_PRIMARY_SITE=https://sources.buildroot.net \
 BR2_WGET="wget -nd -t 2 --connect-timeout=10 --read-timeout=30"

# Signed releases live separately under releases/<version>/.
mkdir -p "$OUT_DIR/bundle"
cp "$BR_OUT/images/rootfs.squashfs" "$OUT_DIR/bundle/rootfs.squashfs"
compatible=$(sed -n 's/^compatible=//p' "$BR_OUT/target/etc/rauc/system.conf")
cat > "$OUT_DIR/bundle/manifest.raucm" <<EOF
[update]
compatible=$compatible
version=$OS_VERSION
build=$(cat "$BR_OUT/target/etc/tarmac/version"):$(cat "$BR_OUT/target/etc/tarmac/sequence")

[bundle]
format=verity

[image.rootfs]
filename=rootfs.squashfs
EOF
cp --sparse=never "$BR_OUT/images/tarmac-os.img" "$OUT_DIR/tarmac-os.img"
xz -T0 -6 -c "$BR_OUT/images/tarmac-os.img" > "$OUT_DIR/tarmac-os.img.xz"

(cd "$OUT_DIR" && sha256sum tarmac-os.img tarmac-os.img.xz bundle/rootfs.squashfs bundle/manifest.raucm > SHA256SUMS)
ls -lh "$OUT_DIR/tarmac-os.img" "$OUT_DIR/tarmac-os.img.xz"
