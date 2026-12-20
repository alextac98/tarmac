# Flash a Tarmac microSD card

Use a **spare card**. Writing a disk image erases the card, including
pairings and settings. For an existing device, use [signed updates](REMOTE_UPDATES.md)
or [add only your CarPlay identity](../os/README.md#save-a-carplay-identity-once).

## Choose an image

Download the matching `.img.xz` from [GitHub Releases](https://github.com/alextac98/tarmac/releases).
This is a compressed, bootable SD disk image with the board's bootloader,
two OS slots and a data partition. The original 0.1.0 release is source only.
Until the first SD release, use a [local build](../os/README.md#build-a-trusted-image).

| Board | File | Phone hotspot |
| --- | --- | --- |
| Raspberry Pi Zero 2 W | `tarmac-rpi02w-X.Y.Z.img.xz` | 2.4 GHz |
| Radxa ZERO 3W with AIC8800D80 | `tarmac-radxa-zero3w-X.Y.Z.img.xz` | 5 GHz, [experimental](../os/board/radxa-zero3w/README.md) |

Check the Radxa revision before flashing. The older AP6212 board, ZERO 3E
and Orange Pi need different images. The radio settings target the US.

1. Compare the file's SHA-256 with the release's `SHA256SUMS`. On a Mac
   you can type `shasum -a 256 ` in Terminal and drag the downloaded file
   into the window before pressing Return.
2. In Raspberry Pi Imager, choose **Use custom**, select the `.img.xz`,
   select the spare card and skip OS customisation. Let verification finish.
3. For an automatic Wi-Fi setup, the card is ready to boot. To supply
   your own password or projection files, reinsert the card and use the
   **TARMACBOOT** volume. macOS may also report unreadable Linux partitions.
   Choose **Ignore**. Never initialise them.
4. Eject the card, insert it in the board and boot on stable external
   power with car data disconnected. On Radxa use the USB 2.0 OTG Type-C
   port. The USB 3.0 port is host-only.

## Join the hotspot

On first boot Tarmac generates a **10-character random Wi-Fi password**
and saves it on the data partition. It stays the same across reboots
and normal updates.

- **With the car display**, open **Settings → Phone → Settings on your phone**
  and scan the Wi-Fi QR code.
- **Without a display**, wait for the **Tarmac** network to appear, power
  down and read `TARMAC-WIFI.txt` on **TARMACBOOT** using your computer.
  Save the password privately and delete the note. Eject the card and
  boot again. Deleting or editing the note has no effect on the password.
- **To choose or reset the password**, put one line of 8–63 printable ASCII
  characters in `wifi-pass.txt` on **TARMACBOOT** before any boot. The
  board imports a valid file and removes it and the old note. Supplied
  passwords are never copied back to the boot volume. If the note is
  missing and you cannot scan the QR code, use this method.

The note contains the generated Wi-Fi password in clear text. Anyone
with it can join the network and change shared settings. Protect the card.
If you would prefer no note, supply `wifi-pass.txt` before first boot.

Open <https://tarmac.local> or <https://172.31.0.2>. The board automatically
creates a device HTTPS keypair and separate private owner code. Neither
goes in the Wi-Fi note. To grant private access, [trust a browser](../README.md#trust-a-phone-for-private-features)
from the parked dashboard. For recovery without a screen, supply your own
`owner-code.txt` with 20–128 random printable ASCII characters without spaces.
For a known certificate fingerprint before first connection, [prepare an
HTTPS identity](../os/README.md#prepare-a-card) and copy only `https.pem`.
Verify the certificate before entering the owner code.

## Enable projection

The hotspot and HTTPS work on a freshly flashed card. The public image
contains **no projection credentials**. Copy the files you are authorised
to use to the top level of **TARMACBOOT** before any boot.

| Feature | Files |
| --- | --- |
| Wired Android Auto, including the car dashboard | `test-cert.pem` and `test-key.pem` |
| Wireless CarPlay | `certificate.p7b` and `identity.pk8` |
| Optional root SSH for bench tests | An OpenSSH public key named `authorized_keys` |
| Optional Impreza RS USB discovery | [usb-profile](../profiles/subaru-impreza-rs/usb-profile) |

Leave `boot.scr` in place. Tarmac moves imported files to private storage
and removes the boot copies. Flash storage can retain deleted bytes.
Keep your originals secure. You can add or replace these files later
without reflashing or changing the hotspot password.

## Set up an iPhone before the car display connects

With the CarPlay identity installed, you can try pairing on external
power with the car data cable disconnected. Leave Wi-Fi and Bluetooth
enabled on the iPhone. Open **Settings → General → CarPlay**, select
**Tarmac** when it appears and approve the prompts. If the iPhone requests
the hotspot details, Tarmac can respond over Bluetooth before Android Auto
starts. The car display is still required for projection.

Try [the settings page](https://172.31.0.2) after pairing. iOS decides
whether to join and stay on the network. If it doesn't join, use the
[saved password](#join-the-hotspot). A Bluetooth pairing alone doesn't
establish a Wi-Fi connection.

On the Radxa, wait for the green LED to start slowly brightening and
fading before pairing. It glows dimly during a connection. To disable it,
leave an empty file named `led-off` on **TARMACBOOT**. See the
[status LED guide](../os/board/radxa-zero3w/README.md#green-status-led).
