#!/bin/sh
# Keep each kernel with its own device tree, modules and firmware.
set -eu
dst="$1/boot"
mkdir -p "$dst"
install -m 644 "$BINARIES_DIR/Image" "$dst/Image"
dtb="$dst/board.dtb"
install -m 644 "$BINARIES_DIR/rk3566-radxa-zero-3w.dtb" "$dtb"
[ "$(fdtget "$dtb" / compatible)" = "radxa,zero-3w rockchip,rk3566" ]
[ "$(fdtget "$dtb" /aliases mmc1)" = /mmc@fe2b0000 ]
[ "$(fdtget "$dtb" /aliases mmc2)" = /mmc@fe2c0000 ]
[ "$(fdtget "$dtb" /aliases serial1)" = /serial@fe650000 ]
[ "$(fdtget "$dtb" /usb@fcc00000 status)" = okay ]
fdtput -t s "$dtb" /usb@fcc00000 dr_mode peripheral

# ZERO 3W v1.12 schematic, sheets 9 and 19. Match Radxa's onboard
# antenna selection for the shared Wi-Fi/Bluetooth RF switch. Drive
# RF1_EN (GPIO3_D3) low and leave RF2_EN (GPIO3_D2) pulled high.
bank=$(fdtget "$dtb" /aliases gpio3)
[ "$bank" = /pinctrl/gpio@fe760000 ]
[ "$(fdtget "$dtb" "$bank" compatible)" = rockchip,gpio-bank ]
[ "$(fdtget -t u "$dtb" "$bank" '#gpio-cells')" = 2 ]
antenna="$bank/onboard-antenna-hog"
fdtput -c "$dtb" "$antenna"
fdtput "$dtb" "$antenna" gpio-hog
fdtput -t u "$dtb" "$antenna" gpios 27 0
fdtput "$dtb" "$antenna" output-low
fdtput -t s "$dtb" "$antenna" line-name onboard-antenna

# GPIO0_A0 has no hardware PWM function. Let Linux handle both the PWM
# carrier and the slow fades. Resolve the overlay's phandle at build time.
led=/leds/led-green
[ "$(fdtget "$dtb" /leds compatible)" = gpio-leds ]
[ "$(fdtget -t u "$dtb" "$led" color)" = 2 ]
gpio0=$(fdtget -t u "$dtb" "$(fdtget "$dtb" /aliases gpio0)" phandle)
[ "$(fdtget -t u "$dtb" "$led" gpios)" = "$gpio0 0 0" ]
dtc -I dts -O dtb -o "$BUILD_DIR/status-led.dtbo" "$(dirname "$0")/status-led.dtso"
fdtoverlay -i "$dtb" -o "$dtb" "$BUILD_DIR/status-led.dtbo"
fdtput -d "$dtb" "$led" gpios
fdtput -t u "$dtb" /pwm-status gpios "$gpio0" 0 0
[ "$(fdtget -t u "$dtb" "$led" pwms)" = "$(fdtget -t u "$dtb" /pwm-status phandle) 0 4000000 0" ]

for option in CONFIG_MMC_DW_ROCKCHIP=y CONFIG_PWRSEQ_SIMPLE=y CONFIG_MFD_RK8XX_I2C=y \
 CONFIG_OF_GPIO=y CONFIG_GPIO_ROCKCHIP=y CONFIG_HIGH_RES_TIMERS=y CONFIG_PWM_GPIO=y \
 CONFIG_LEDS_PWM=y CONFIG_LEDS_TRIGGER_PATTERN=y \
 CONFIG_PHY_ROCKCHIP_INNO_USB2=y CONFIG_USB_DWC3_DUAL_ROLE=y CONFIG_USB_LIBCOMPOSITE=m \
 CONFIG_BT_HCIUART_H4=y CONFIG_SERIAL_8250_DW=y CONFIG_DW_WATCHDOG=y \
 CONFIG_WATCHDOG_HANDLE_BOOT_ENABLED=y CONFIG_WATCHDOG_OPEN_TIMEOUT=120; do
 grep -qx "$option" "$BUILD_DIR"/linux-[0-9]*/.config || { echo "Missing $option" >&2; exit 1; }
done
for option in CONFIG_ENV_IS_IN_MMC=y CONFIG_SYS_MMC_ENV_DEV=1 CONFIG_SYS_REDUNDAND_ENVIRONMENT=y \
 CONFIG_ENV_OFFSET=0xe00000 CONFIG_ENV_OFFSET_REDUND=0xf00000 CONFIG_ENV_SIZE=0x4000 \
 CONFIG_CMD_SQUASHFS=y CONFIG_CMD_SAVEENV=y CONFIG_CMD_SETEXPR=y CONFIG_CMD_BOOTI=y \
 CONFIG_CMD_SOURCE=y CONFIG_CMD_FAT=y CONFIG_DESIGNWARE_WATCHDOG=y CONFIG_WATCHDOG_AUTOSTART=y; do
 grep -iqx "$option" "$BUILD_DIR"/uboot-[0-9]*/.config || { echo "Missing $option" >&2; exit 1; }
done
for mod in aa_bulk aic8800_bsp aic8800_fdrv aic8800_btlpm hci_uart; do
 find "$1/lib/modules" -name "$mod.ko*" | grep -q . || { echo "Missing $mod" >&2; exit 1; }
done
test -s "$1/lib/firmware/aic8800_fw/SDIO/aic8800D80/fmacfw_8800d80_u02.bin"
for file in fw_adid_8800d80_u02.bin fw_patch_8800d80_u02.bin fw_patch_8800d80_u02_ext0.bin fw_patch_table_8800d80_u02.bin; do
 test -s "$1/lib/firmware/aic8800_fw/SDIO/aic8800D80/$file"
done
test -x "$1/usr/bin/btattach"
test -x "$1/usr/sbin/tarmac-btattach"
grep -aq 'BT_LINK AUTH_FAILED' "$1/usr/libexec/bluetooth/bluetoothd"
