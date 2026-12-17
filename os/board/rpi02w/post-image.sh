#!/bin/sh
# Buildroot post-image hook: boot, two root slots and persistent ext4.
set -eu

BOARD_DIR="$BR2_EXTERNAL_CARFLUXOID_PATH/board/rpi02w"
GENIMAGE_TMP="${BUILD_DIR}/genimage.tmp"
ROOTPATH_TMP=$(mktemp -d)
trap 'rm -rf "$ROOTPATH_TMP"' EXIT

rm -rf "$GENIMAGE_TMP"

# Always refresh boot configs on incremental builds (rpi-firmware only installs them once)
install -m 644 "$BOARD_DIR/config.txt" "$BINARIES_DIR/rpi-firmware/config.txt"
install -m 644 "$BOARD_DIR/cmdline.txt" "$BINARIES_DIR/rpi-firmware/cmdline.txt"

# Seed both CRC-protected copies with U-Boot's actual compiled defaults.
# No first-boot write is required to enable recovery.
grep -q '^bootcmd=.*boot.scr' "$TARGET_DIR/etc/u-boot-initial-env"
{
 cat "$TARGET_DIR/etc/u-boot-initial-env"
 printf '\nBOOT_ORDER=A B\nBOOT_A_LEFT=3\nBOOT_B_LEFT=3\n'
} > "$ROOTPATH_TMP/default.env"
mkenvimage -r -s 0x4000 -o "$BINARIES_DIR/env.bin" "$ROOTPATH_TMP/default.env"
rm "$ROOTPATH_TMP/default.env"
mkimage -A arm64 -T script -C none -n "Tarmac A/B" -d "$BOARD_DIR/boot.cmd" "$BINARIES_DIR/boot.scr"

genimage \
 --rootpath "$ROOTPATH_TMP" \
 --tmppath "$GENIMAGE_TMP" \
 --inputpath "$BINARIES_DIR" \
 --outputpath "$BINARIES_DIR" \
 --config "$BOARD_DIR/genimage.cfg"

python3 "$BOARD_DIR/check-image.py" "$BINARIES_DIR"
echo "Tarmac SD image built: $BINARIES_DIR/tarmac-os.img"
