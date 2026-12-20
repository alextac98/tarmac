# Tarmac on Radxa ZERO 3W

This experimental microSD image targets the RK3566 **Wi-Fi 6 version with
AIC8800D80**. Check the [board revisions and schematics](https://docs.radxa.com/en/zero/zero3/download).
The older AP6212 version only has 2.4 GHz. Images for the Pi, ZERO 3E and
Orange Pi use different hardware.

The phone connects to `wlan0` on US channel 36 (5180 MHz, 20 MHz width).
The optional `sta0` client uses US channels 1–11. Both interfaces share the
SDIO radio. The [Radxa driver](https://github.com/radxa-pkg/aic8800/tree/d0b8883ce132d1d80b81ba1677a62ddf1f1d2cd9/src/SDIO/driver_fw/driver/aic8800)
advertises multi-channel concurrency. Firmware behavior and projection
latency still need testing on the board.

This image selects the **onboard antenna** for both Bluetooth and Wi-Fi.
The [v1.12 schematic](https://dl.radxa.com/zero3/docs/hw/3w/radxa_zero_3w_v1.12_schematic.pdf)
shows the switch on sheets 9 and 19. The slot device tree holds GPIO3_D3
low and leaves GPIO3_D2 pulled high, matching [Radxa's board configuration](https://github.com/radxa/kernel/blob/linux-5.10-gen-rkr4.1/arch/arm64/boot/dts/rockchip/rk3566-radxa-zero3.dts).
The [external antenna](https://docs.radxa.com/en/zero/zero3/accessories/zero3w-antenna)
connector needs a different switch setting. Keep the antenna end of the
board clear of metal during the parked test.

## Bluetooth startup

The SDIO driver loads the AIC8800D80 firmware. Once `wlan0` is present,
Tarmac starts BlueZ's `btattach` on UART1 at 1,500,000 baud with H4 and
RTS/CTS. Linux then sends HCI Reset before querying controller features.
If the firmware loads late, the supervisor retries attachment every two
seconds. On a normal boot, the hotspot waits for the interface in the
background. On an OS trial, startup allows up to 60 seconds for the
adapter before starting the hotspot and the supervisor. This keeps
the first receiver launch inside the trial health checks. Pairing
starts once the hotspot and its DHCP service are ready. Keep the helper
running for the lifetime of the adapter. Restarting
`S25bluetooth` stops BlueZ first, then reattaches the UART.

The earlier raw `hciattach` sequence skipped the reset. An iPhone could
see Tarmac but pairing timed out before CarPlay started. To check pairing
at a desk, power the board with the CarPlay identity installed, wait for
the green LED to fade in and out, and select **Settings → General →
CarPlay → Tarmac** on the phone. Projection requires a wired Android Auto
port in the car.

## Build and prepare the card

For a release with prebuilt images, follow the
[direct flashing guide](../../../docs/SD_CARDS.md) with the Radxa image.
Include an SSH public key as `authorized_keys` for the dual-band test below.
For a source build, follow the steps in this section.

Use the [ARM64 build prerequisites](../../README.md#build-a-trusted-image)
from the repository root. The five app executables are shared across boards.
For wireless CarPlay, [save your identity once](../../README.md#save-a-carplay-identity-once)
on the build computer. This also works across new checkouts.

```sh
make image
make build
make os-image
make os BOARD=radxa-zero3w
(cd local/os/radxa-zero3w && sha256sum -c SHA256SUMS)
```

1. If the build printed a private CarPlay image path, verify it with
   `(cd local/private/radxa-zero3w && sha256sum -c SHA256SUMS)` and flash
   `local/private/radxa-zero3w/tarmac-os-carplay.img.xz`. Otherwise flash
   `local/os/radxa-zero3w/tarmac-os.img.xz`. Use a **spare microSD**
   card. This erases the card. Leave any onboard eMMC untouched. If it
   contains another bootloader, verify which medium actually booted.
2. For a Wi-Fi test, boot directly. The board generates its Wi-Fi password
   and HTTPS identity. To choose a password, add `wifi-pass.txt` to
   `TARMACBOOT` before boot. For the dual-band test, also add a public SSH
   key as `authorized_keys` for the extended SSH test and a private recovery
   code as `owner-code.txt`.
   To know the HTTPS fingerprint in advance, use the
   [optional provisioning tool](../../README.md#optional-credentials-prepared-on-a-computer).
   Leave `boot.scr` in place. Add [projection credentials](../../../docs/SD_CARDS.md#enable-projection)
   before testing with the car and an iPhone.
3. Start with stable external power on the USB 2.0 OTG Type-C port, with
   car data disconnected. This same port handles the Android Auto gadget.
   The USB 3.0 port is host-only. The debug header uses 3.3 V UART2 at
   1500000 baud, 8N1.
4. [Join **Tarmac**](../../../docs/SD_CARDS.md#join-the-hotspot). For
   the dual-band test, verify the certificate at <https://172.31.0.2>
   against your saved public certificate. Use the owner code to
   save a trusted WPA2-Personal network in **Software updates**. Use a
   network whose IPv4 subnet does not overlap `172.31.0.0/24`. Choose a
   nearby network and **Test & save** to check association and DHCP. The
   client disconnects when the test ends. **Enter manually** skips the test.

## Green status LED

The green LED glows dimly once Tarmac mounts its data partition. When
pairing is available and no phone is connected, it brightens and fades
once every five seconds. It returns to a steady dim glow during a live
Bluetooth accessory connection (iAP2), CarPlay or AirPlay. After a
disconnect it resumes breathing when pairing is available again.

The steady glow also covers startup, maintenance and cards without a
CarPlay identity. Joining the settings hotspot alone leaves the pairing
signal unchanged. Use the connection report to check for a phone session.

Linux uses software PWM at 250 Hz on GPIO0_A0. The steady level is 2/255.
The fade peaks at 255/255 during the day and 128/255 when the radio or
dashboard reports night, or the dashboard has no lighting information.
These numbers describe duty cycle. Perceived brightness varies.

To keep it dark, leave an empty file named `led-off` on **TARMACBOOT**.
Remove it to restore the light on the next boot. The bootloader may light
the LED briefly before Linux starts.

If the iPhone reports a pairing failure, save a [connection report](../../../docs/IMPREZA.md#parked-test)
before restarting. Use the [dashboard QR code](../../../docs/SD_CARDS.md#join-the-hotspot)
to get to the settings page even if Bluetooth failed.

## Test both bands

For a short test, park and end CarPlay or AirPlay. The USB dashboard can
stay connected. Choose **Test saved** under **Settings → Device →
Maintenance Wi-Fi** on the car display or **Test saved network** in
**Software updates** on a trusted phone. Check that the phone stays on
the 5 GHz hotspot and that the test reports a lease.

For an extended test on a laptop joined to the hotspot, run the foreground test in an SSH
terminal. It uses the saved network and works on unsigned development images.

```sh
ssh -t root@172.31.0.2 tarmac-services dual-wifi
```

Wait for the client lease message. In a second session, run `iw dev`,
`iw dev sta0 link` and `ip -4 route`. Expect an AP on 5180 MHz, an
associated client between 2412 and 2462 MHz, and a default route on
`sta0`. Check that HTTPS and SSH remain reachable from the phone side
only. The firewall permits client DHCP, DNS and HTTPS, blocks unsolicited
inbound connections on the client and disables forwarding. The phone keeps
its own internet route.

The command keeps the receiver and USB bridge running. Compare music and
touch latency with and without a client download during a parked test.
Press **Ctrl-C** to remove the client. Check that `sta0` disappears and
that the phone remains connected. Also test with the upstream network
absent. A rejected virtual interface, association failure or channel change
should end the test and restore the AP. Reboot to recover from a stuck
driver. Normal boot never joins the saved network.

While the test runs, it holds the maintenance lock. End it before changing
network settings or installing updates. Signed OS maintenance still
requires idle projection and disconnected USB data. It uses the same
client interface while keeping the hotspot up.

## Boot and recovery

Rockchip's BootROM reads the combined loader at sector 64. The two U-Boot
environments start at 14 and 15 MiB. The FAT partition starts at 16 MiB.
U-Boot uses `mmc 1` and Linux uses `/dev/mmcblk1` for microSD. Partitions
2 and 3 are 128 MiB read-only OS slots, each with its own kernel and device
tree. Partition 4 holds persistent data. The update identity is
`tarmac-radxa-zero3w-ab1`. The OS trust anchor, if used, belongs in
`local/os/radxa-zero3w/ca.pem`. App-only releases currently target the Pi,
so this image ignores its app signing key and sequence. Keep OS updates
disabled until the [physical recovery and watchdog
checks](../../../docs/OS_UPDATES.md#bench-acceptance) pass on hardware.
