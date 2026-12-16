#!/bin/sh
# Buildroot post-image hook: assemble 3-partition Tarmac SD image (boot + RO SquashFS + /data ext4).
set -eu

BOARD_DIR="$BR2_EXTERNAL_CARFLUXOID_PATH/board/rpi02w"
GENIMAGE_TMP="${BUILD_DIR}/genimage.tmp"
ROOTPATH_TMP=$(mktemp -d)
trap 'rm -rf "$ROOTPATH_TMP"' EXIT

rm -rf "$GENIMAGE_TMP"

# Always refresh boot configs on incremental builds (rpi-firmware only installs them once)
install -m 644 "$BOARD_DIR/config.txt" "$BINARIES_DIR/rpi-firmware/config.txt"
install -m 644 "$BOARD_DIR/cmdline.txt" "$BINARIES_DIR/rpi-firmware/cmdline.txt"

genimage \
 --rootpath "$ROOTPATH_TMP" \
 --tmppath "$GENIMAGE_TMP" \
 --inputpath "$BINARIES_DIR" \
 --outputpath "$BINARIES_DIR" \
 --config "$BOARD_DIR/genimage.cfg"

echo "Tarmac SD image built: $BINARIES_DIR/carfluxoid-os.img"
