#!/bin/sh
# Install the matching kernel and peripheral-mode tree inside each OS slot.
set -eu
dst="$1/boot"
mkdir -p "$dst"
install -m 644 "$BINARIES_DIR/Image" "$dst/Image"
fdtoverlay -i "$BINARIES_DIR/bcm2710-rpi-zero-2-w.dtb" -o "$dst/board.dtb" \
 "$BINARIES_DIR/rpi-firmware/overlays/dwc2.dtbo"
usb=$(fdtget "$dst/board.dtb" /__symbols__ usb)
fdtput -t s "$dst/board.dtb" "$usb" dr_mode peripheral
[ "$(fdtget "$dst/board.dtb" "$usb" compatible)" = brcm,bcm2835-usb ]
# Don't ship an image if a Kconfig dependency silently dropped recovery support.
for option in CONFIG_BCM2835_WDT=y CONFIG_WATCHDOG_HANDLE_BOOT_ENABLED=y CONFIG_WATCHDOG_OPEN_TIMEOUT=120; do
 grep -qx "$option" "$BUILD_DIR"/linux-*/.config || { echo "Missing $option" >&2; exit 1; }
done
for option in CONFIG_ENV_IS_IN_MMC CONFIG_SYS_REDUNDAND_ENVIRONMENT CONFIG_CMD_SQUASHFS CONFIG_CMD_FDT CONFIG_CMD_MEMORY CONFIG_ARCH_FIXUP_FDT_MEMORY CONFIG_CMD_SOURCE CONFIG_CMD_FAT CONFIG_WDT_BCM2835 CONFIG_WATCHDOG_AUTOSTART; do
 grep -qx "$option=y" "$BUILD_DIR"/uboot-*/.config || { echo "Missing $option" >&2; exit 1; }
done

BOARD_DIR="$BR2_EXTERNAL_CARFLUXOID_PATH/board/rpi02w"
# Always refresh boot configs on incremental builds (rpi-firmware only installs them once)
install -m 644 "$BOARD_DIR/config.txt" "$BINARIES_DIR/rpi-firmware/config.txt"
install -m 644 "$BOARD_DIR/cmdline.txt" "$BINARIES_DIR/rpi-firmware/cmdline.txt"
