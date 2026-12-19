# Tarmac OS for Raspberry Pi Zero 2 W

The Pi runs ARM64 Linux built with Buildroot 2025.02.20. Docker runs on
the build host. The Pi uses a native supervisor to fetch and verify signed
application and OS updates from GitHub Container Registry. Normal boot
starts the hotspot and never looks for an update.

This is a development image. The radio transition, client isolation, recovery
after physical power cuts and projection still need testing on a Pi. Start on
an isolated bench with stable external power and no vehicle USB data cable.
The radio configuration targets the US.

## Build a trusted image

Use the [development guide](../docs/DEVELOPMENT.md) to set up Docker and
the checkout. The application build uses a Linux ARM64 container. On an
x86-64 host it requires Docker ARM64 emulation. Buildroot itself runs on
the host architecture and builds its own cross compiler. Allow extra disk
space and time on the first run. Run these commands from the repository root.

```sh
make image
make build
make os-image
```

The update channels have independent trust inputs. Install the public
files before building the first card and every successor. Leave a channel's
key out to disable it on development images.

- **OS** — Put one PEM X.509 trust anchor in `local/os/rpi02w/ca.pem`.
  See [OS signing and migration](../docs/OS_UPDATES.md) before flashing.
- **Apps** — Put the Ed25519 public key in `local/raspberrypi/release.pub`
  and the decimal factory sequence in `local/raspberrypi/release.sequence`.
  Use zero for development. See [app releases](../docs/RELEASING.md).
- **Optional PR tests** — Add a distinct Ed25519 public key in
  `local/raspberrypi/development.pub` only on images intended for
  [development app tests](../docs/DEVELOPMENT_UPDATES.md). Keep
  the factory app sequence appropriate for the bundled stable apps.

`BOARD` defaults to `rpi02w`. The OS version defaults to [VERSION](../VERSION)
and can advance independently of the bundled apps. A signed release needs
a stable three-part OS version. The example builds an initial image.

```sh
make os BOARD=rpi02w OS_VERSION=1.0.0
(cd local/os/rpi02w && sha256sum -c SHA256SUMS)
```

The [build hook](common/post-build.sh) checks the five ARM64 binaries
and their direct shared library dependencies, network tools and CA bundle.
The SD image includes the supervisor, four factory apps, the USB module,
assets and boot files. It
contains no owner, projection or signing private keys. Image checksums
detect file damage. Obtain the initial image and release key through a trusted
channel.

## Prepare a card

1. Back up any data you need from the card. Flash
   `local/os/rpi02w/tarmac-os.img.xz` with Raspberry Pi Imager using **Use
   custom**. Skip OS customisation. Flashing replaces all partitions.
2. **The car needs an Android Auto certificate and key to display even the
   dashboard.** For development, run the following on a trusted computer.
   The first command fetches a public reference pair and checks the pinned
   hashes. For your own Android Auto pair, skip that command and pass its
   directory to `--aa-tls` instead.

   ```sh
   make tls
   python3 scripts/provision.py --aa-tls local/tls
   ```

   Copy the **contents** of `local/provision/boot/` to the top level of
   `TARMACBOOT`. Check for `test-cert.pem` and `test-key.pem` alongside
   `wifi-pass.txt`, `owner-code.txt` and `https.pem` before ejecting.
   Keep the owner code, hotspot password and public HTTPS certificate in
   `local/provision/` for this device. Use fresh owner credentials for each Pi.
   Omit `--aa-tls` only for a maintenance setup or a Pi that already has its pair.
3. For wireless CarPlay, also supply your own `certificate.p7b` and
   `identity.pk8`. Add an SSH public key if desired. Eject the card and boot
   the Pi on external power. Keep the USB data port disconnected during setup.
4. Join `Tarmac` with the provisioned hotspot password. Go to
   [https://tarmac.local](https://tarmac.local). If your client cannot
   resolve the name, open [https://172.31.0.2](https://172.31.0.2). Verify its
   certificate against `local/provision/https.crt` before changing settings
   or entering credentials. To display the expected SHA-256 fingerprint,
   use `openssl x509 -in local/provision/https.crt -noout -fingerprint -sha256`.

The hotspot uses `172.31.0.2/24`. DHCP assigns `172.31.0.10` through
`172.31.0.50` and leaves the phone's internet route and DNS unchanged.
The dashboard's **Settings → Phone** page lets you rename Wi-Fi and Bluetooth
independently. Both default to `Tarmac`. The provisioning tool generates a
random eight-character Wi-Fi password using lowercase letters and digits.
For easier typing, add `--readable` to generate one four-letter word followed
by four digits, such as `road4827`. This is easier to guess and affects only
the hotspot password. You can also scan the **Join Wi-Fi** QR code on the
dashboard while parked. Settings open directly. To access logs and updates,
[trust a browser](../README.md#trust-a-phone-for-private-features) from
the dashboard or use the saved owner code for temporary access.

### Wi-Fi modes and local access

| Mode | When it runs | How to connect |
| --- | --- | --- |
| Hotspot | Every boot, including at home and while projecting | Join the Pi's Wi-Fi, then use `https://tarmac.local` or `https://172.31.0.2`. |
| Maintenance client | During an owner-initiated check or install on an update-enabled image | The Pi pauses the hotspot and joins the saved 2.4 GHz WPA2 network for up to two minutes for apps or five for the OS. Rejoin the hotspot when it returns. |

The hotspot advertises `tarmac.local` using multicast DNS (Bonjour) on
`wlan0`. Renaming the hotspot leaves the hostname unchanged. The Pi never
automatically joins a home network on boot or accepts owner connections on
the maintenance network. Saving a network does not connect to it.

**Upgrading from an IP-only image** requires the new base OS and a
certificate covering both addresses. Back up the card first. Restoring
an old identity preserves its original certificate and fingerprint. For
a Pi with its data already restored, run
`python3 scripts/provision.py --name refresh`, copy **only**
`local/refresh/boot/https.pem` to `TARMACBOOT`, and reboot. Verify the new
fingerprint against `local/refresh/https.crt`. This leaves the saved Wi-Fi
password, owner code and Android Auto files in place. A fresh card needs
the full [provisioning steps](#prepare-a-card).

**Moving from an earlier hotspot address** requires a new OS image because
the network services and HTTPS listener live on the read-only partition.
Generate a new certificate with `python3 scripts/provision.py --name refresh`.
To keep the same Pi's passwords, copy its existing `owner-code.txt` and
`wifi-pass.txt` along with **only** the new `local/refresh/boot/https.pem`
to the boot partition. Verify against `local/refresh/https.crt`. If you
restore an older backup, put the new `https.pem` back on the boot partition
before the next startup so the old certificate is replaced.

[The import service](common/rootfs-overlay/etc/init.d/S05data) checks
the FAT partition at each boot. It copies nonempty inputs into private files
on the data partition and deletes successfully imported inputs from FAT.
Re-provisioning a file replaces its saved value. Deletion on flash media
does not securely erase the old bytes. Protect the card and all backups.

| FAT input | Purpose |
| --- | --- |
| `owner-code.txt` | Required to start HTTPS and provide recovery access. Use 20–128 printable ASCII characters without spaces. |
| `wifi-pass.txt` | Hotspot password of 8–63 printable ASCII characters. A missing or inherited shared password triggers generation of a random password. |
| `https.pem` | Device certificate for `tarmac.local` and `172.31.0.2` with its matching private key. Without this file the supervisor generates a self-signed pair on first use. |
| `test-cert.pem`, `test-key.pem` | Required for the car display. The bridge uses an RSA certificate and matching unencrypted key for Android Auto TLS. Keep these separate from the HTTPS identity. |
| `certificate.p7b`, `identity.pk8` | Your iAP2 authentication material. The wireless receiver starts only when both files are present. |
| `authorized_keys` | Optional public keys for root SSH on the hotspot. SSH is disabled without this file and password authentication is disabled. |
| `usb-profile` | Optional USB discovery mode. Copy the [Subaru selector](../profiles/subaru-impreza-rs/usb-profile) to the root of `TARMACBOOT` and reboot. To restore the default, put `direct` on a single line in the same file and reboot. |

The USB selection persists after the boot file disappears. Copy only
`usb-profile` for this change. Resolution, pairing and credentials stay
as configured. See the [parked test procedure](../docs/IMPREZA.md#parked-test).

## Repair missing Android Auto credentials

If the car starts connecting and then reports **Android Auto Unavailable**,
check whether the original provisioning folder included both Android Auto
files. A successful import removes them from the boot volume. Their absence
there after boot is normal. A missing pair can cause `aa-phone` to log
`AA VERSION 1.7 negotiated` followed by a certificate or key error.

For a development card missing the pair, power down the Pi, run `make tls`
on the computer and copy just `local/tls/test-cert.pem` and
`local/tls/test-key.pem` to the top level of `TARMACBOOT`. Eject and restart.
This keeps the Wi-Fi password, owner code and settings. No reflash is needed.
The reference key is public and the certificate expires on February 17, 2027.
Use it only for development.

## Change the hotspot password

1. Power down the Pi and insert the SD card in your computer.
2. Run `python3 scripts/provision.py --wifi-only --readable` for a word and
   four digits, or omit `--readable` for random characters. The tool saves it
   in `local/wifi-change/wifi-pass.txt`. Use `--name` with a fresh directory
   name for subsequent changes. Keep the saved copy private.
3. Copy just `local/wifi-change/boot/wifi-pass.txt` to the top level of
   `TARMACBOOT`. Eject the card, put it back in the Pi and power it on.
4. Join the hotspot with the new password. If your phone keeps using the
   old password, forget the network before reconnecting.

The Pi imports the file on its next boot. This leaves the owner code,
HTTPS certificate and saved maintenance network unchanged. Restoring an
older image or backup can bring back the previous password.

## Update from a phone

On stable external power, disconnect USB data and end projection. Open
[Software updates](https://tarmac.local/maintenance) with a trusted browser
or use the owner code. Save one trusted 2.4 GHz WPA2-Personal network with
internet access. **Check only** and
**Update apps** use the application channel. **Update OS and reboot** uses
the [board-specific RAUC channel](../docs/OS_UPDATES.md). The device has
one radio. It pauses the hotspot, installs a station firewall before association, obtains a temporary IPv4 lease and
checks the stable channel. The hotspot returns after the attempt.

For an install, rejoin the hotspot within two minutes and keep the maintenance
page open through the trial. The supervisor checks the owner connection,
hotspot, app processes, bridge sockets, dashboard frames, settings response
and provisioned receiver. A failed or interrupted trial restores the
committed app. After an OS installation, allow the automatic boot trial
to finish and reopen the page to read the result. [Maintenance safeguards](../docs/MAINTENANCE.md) and the
[update design](../docs/REMOTE_UPDATES.md) cover the recovery tests.

## Backups

With key-only SSH enabled, `make backup` saves device credentials, saved
maintenance network, pairings and settings under `local/os/data-backup.tar.gz`.
Protect it like the card. It excludes apps and the release record. Only use
`make restore` with a trusted backup from the same device. It overwrites
saved credentials and reboots, so keep the corresponding phone certificate
and passwords available. These commands use `root@172.31.0.2` by default.

## Boot and recovery

| SD partition | Size | Contents |
| --- | --- | --- |
| `mmcblk0p1` | 64 MiB | `TARMACBOOT` FAT boot files and credential staging |
| `mmcblk0p2` | 128 MiB | Slot A, read-only SquashFS with kernel, DTB and apps |
| `mmcblk0p3` | 128 MiB | Slot B, initially identical to A |
| `mmcblk0p4` | 512 MiB | `TARMACDATA` persistent ext4 data, credentials, pairings, settings and signed applications |

On the Zero 2 W, [config.txt](board/rpi02w/config.txt) explicitly selects the
firmware device tree and enables the mini UART for U-Boot. Bluetooth uses
PL011. Linux uses the virtual console on `tty1`. If the hotspot is missing
after two minutes on a freshly provisioned card, power down and inspect
`TARMACBOOT`. If all the setup files remain, check the boot files and the
data mount first. If the files are gone, the import ran and the next step
is to inspect Wi-Fi startup in `/data/car-diag.log` on partition four.

After the data check and before USB starts, the supervisor verifies the
committed generation and selects it through `/run/tarmac/current`. The
factory binaries live in `/usr/share/carfluxoid/bin`. Corrupt update state
selects factory recovery and blocks further updates pending repair. A failed
data mount leaves the device without access to saved credentials. Preserve
the card and inspect partition four offline before attempting repair.

The [service helper](common/rootfs-overlay/usr/sbin/tarmac-services)
arms a separate watchdog before pausing the receiver. A stuck station session
or failed recovery can trigger a reboot into offline hotspot mode. Keep power
connected and USB data disconnected until the hotspot is back.

The 4 MiB before the FAT partition includes two CRC-protected U-Boot
environment copies. The [boot script](board/rpi02w/boot.cmd) reads the
selected kernel and device tree from the same slot as the root filesystem.
Only trial boots decrement the retry counter. The Pi firmware, U-Boot and
boot script stay on FAT across releases. Updating them or changing the
partition layout requires a new SD image. See [OS updates](../docs/OS_UPDATES.md)
for rollback limits, release instructions and the board support layout.
