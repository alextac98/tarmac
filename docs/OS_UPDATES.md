# Tarmac OS field updates

Owners use [Software updates](https://tarmac.local/maintenance) on the
Tarmac hotspot. Follow the [phone instructions](REMOTE_UPDATES.md). The
operator steps below enroll a card, sign an OS release and publish it.
Only the Raspberry Pi Zero 2 W (`rpi02w`) is supported today.

## Enroll an existing Pi

**Back up first.** Earlier cards need one new image. Their boot partition,
bootloader state and root partitions cannot safely be converted by the
app updater. Keep the original card intact and try a spare card first.

1. With key-only SSH configured, join the old hotspot and run `make backup`.
   Check `tar -tzf local/os/data-backup.tar.gz`. Secure the archive, owner
   code, hotspot password and HTTPS fingerprint together. Without SSH,
   preserve the original card and copy the private data offline. A backup
   excludes installed app generations, update state and release counters.
2. Build a [trusted card](../os/README.md#build-a-trusted-image) with the
   intended public keys, current app version and sequence. Keep the OS
   version at or above the version already deployed. Follow the
   [card preparation steps](../os/README.md#prepare-a-card). Include
   `authorized_keys` if you plan to restore over SSH.
3. Boot on external power with USB data disconnected. Join the new hotspot.
   On the same Pi, `make restore` restores the saved data and reboots.
   Verify the SSH host key when switching cards. Expect the saved credentials,
   pairing state and HTTPS fingerprint after restoring. A card provisioned
   from scratch needs no restore.
4. Sign in and check the OS version and slot A. Confirm that the saved
   settings and both update controls are available if both keys are present
   and a maintenance network is configured. Keep the original card until
   the [bench checks](#bench-acceptance) pass.

## Prepare signing keys

Use a dedicated offline OS signing identity. Tarmac accepts one PEM X.509
anchor at `local/os/rpi02w/ca.pem`. The app Ed25519 key and the HTTPS
identity have separate jobs. For a fleet, keep a CA offline and issue
directly signed release certificates with digital signature usage. Track
expiry and renew the signer before it expires. The device validates the
certificate chain against the time supplied by the authenticated phone.

For an isolated rehearsal, this creates a self-signed signer in a **fresh
private directory outside the checkout** on encrypted storage. The unattended
signer expects a readable PEM key. Keep an offline backup and never put
the private key on a Pi, in the build tree or in CI.

```sh
umask 077
openssl req -new -x509 -newkey rsa:3072 -sha256 -nodes -days 30 \
  -subj '/CN=Tarmac OS rehearsal/' \
  -keyout signer.key -out signer.crt
```

Transfer only the public trust anchor to the builder. For the self-signed
example this is `signer.crt`. Use the same anchor in the initial image and
its upgrades. A development card without the anchor cannot enroll over
the network. This release path assumes a fixed root of trust. Losing that
key or letting the trust root expire can require reimaging the fleet.

## Build and sign

Use a reviewed checkout. Complete the [application build](../os/README.md#build-a-trusted-image)
including the app public key and factory sequence for the software being
shipped. The OS version is independent of the application [VERSION](../VERSION).
For example, upgrade a card running OS 1.0.0 to 1.0.1.

```sh
mkdir -p local/os/rpi02w
cp /trusted/public/os-ca.pem local/os/rpi02w/ca.pem
make build
make os-image
make os BOARD=rpi02w OS_VERSION=1.0.1
(cd local/os/rpi02w && sha256sum -c SHA256SUMS)
```

The output includes a full SD image and an unsigned `bundle/` directory.
Use a clean per-board Buildroot volume for release builds when changing the
toolchain, package selection or kernel configuration. Record source revision,
build inputs and image checksums. The checksums detect corruption. Review
provenance independently before signing.

Use a trusted offline host with the Docker build image and the board's
prepared Buildroot host tools in `tarmac-br-rpi02w`. A disconnected builder
can do this after the build. If using a separate machine, also transfer the
reviewed output directory and corresponding trusted build tools. Connect
the signing volume only for this step.

```sh
make os-bundle BOARD=rpi02w CERT=/offline/signer.crt KEY=/offline/signer.key
(cd local/os/rpi02w/releases/1.0.1 && sha256sum -c os.raucb.sha256)
```

The [signer](../os/bundle.sh) runs with container networking disabled.
It checks the image metadata and embedded anchor, signs a RAUC verity
bundle, then verifies it. Keep the versioned release directory. Rebuilding
the SD image leaves signed releases intact. Never reuse an OS version.

## Rehearse locally before publication

Use disposable credentials and the same test trust anchor for both builds.
Keep the newer signed bundle, then rebuild the lab card with an earlier OS
version and a compatible app version and sequence. The older build writes
the working SD image and unsigned bundle inputs, so archive any outputs
you want to keep first. For a realistic upgrade, use the previous release's
trusted A/B card image at `local/os/rpi02w/tarmac-os.img`.

```sh
# Example after signing 1.0.1 with a lab key
make os BOARD=rpi02w OS_VERSION=1.0.0
scripts/rehearse-os.sh local/os/rpi02w/releases/1.0.1/os.raucb
```

The [rehearsal](../tests/os_rehearsal.py) uses Docker and the existing Pi
Buildroot volume. The first run installs QEMU in a test image and compiles
a separate ARM64 kernel for the installation phase. The guest runs without
network access on a temporary copy of the card. It interrupts a real RAUC
write, checks the boot counters, tries corrupted bytes and installs the
valid bundle through owner HTTPS.

The next phase boots the card's U-Boot and slot kernels on QEMU's Pi 3 A+
model. One copy goes through two unconfirmed boots and falls back to A.
Another confirms B through RAUC and boots B again with all attempts intact.
The test supplies firmware device tree settings, uses a serial shell and
disables the watchdog on the scratch copy because QEMU resets immediately
on watchdog configuration. Registry responses, hardware health and radio
operations use fixtures. [Boot decision tests](../tests/test_os_boot.py)
also run with `python3 -m unittest discover -s tests`. Still perform the
[physical checks](#bench-acceptance) before field use.

## Try a signed update without publishing

To test a physical Pi using only its own hotspot, sign the newer OS first.
Then include that exact bundle in an older bench image. Use the same test
anchor for both. For example, after signing 1.0.1, run from the project root

```sh
make os BOARD=rpi02w OS_VERSION=1.0.0 BENCH_BUNDLE=local/os/rpi02w/releases/1.0.1/os.raucb
scripts/rehearse-os.sh local/os/rpi02w/releases/1.0.1/os.raucb
```

The bundle and the base system must fit together in a 128 MiB slot.
Flash and provision the resulting card. With USB data disconnected, start
on external power, join Tarmac, verify the HTTPS fingerprint and sign in
at [Software updates](https://tarmac.local/maintenance). Confirm the
starting version and slot A, then choose **Install bench update and reboot**.
Stay on the hotspot until reboot. Rejoin, reopen maintenance and wait for
OS confirmation in slot B. Sign in again if you used the owner code.

The initial read-only image supplies the signed bundle in place of the
network download. Owner authorization, the connection challenge, signature
checks, slot readback and boot trial still run. There is no browser upload
or automatic installation. After a successful update, the new system uses
the normal registry channel. A regular build clears the preload, and the
signer refuses to distribute a system containing a bench bundle. Test the
Wi-Fi transition and registry separately before deployment.

## Publish a tested release

Complete [distribution review](RELEASING.md#one-time-setup) for the entire
image, including firmware, CatPlay, corresponding sources and licenses.
Use an online host with the matching public anchor, versioned release
directory, Docker image and host tools. Install ORAS 1.5.0 and build the
[maintainer CLI](RELEASING.md#one-time-setup). Authenticate ORAS to GHCR
with permission to write the package. Keep the private signing key offline.
Run only one publisher for a board at a time.

```sh
cargo build --locked --release --manifest-path update-registry/Cargo.toml --bin tarmac-release
export PATH="$PWD/update-registry/target/release:$PATH"
oras login ghcr.io
BOARD=rpi02w scripts/publish-os.sh 1.0.1
```

This command publishes to **ghcr.io/alextac98/tarmac-os-rpi02w**. The
[publisher](../scripts/publish-os.sh) checks the checksum, RAUC signature,
version and board. It pushes a candidate with one `os.raucb` layer, pulls
the exact OCI digest through the device's anonymous registry client and
compares the bytes. It checks for version reuse and downgrades before
tagging the version and then `stable`. If the package starts private,
review visibility and make it public, then rerun with the same signed
files. The Pi has no GitHub credentials. A candidate may remain after a
failed verification. Owners only see `stable`.

The candidate needs a currently valid signing chain. To compare versions
after signer renewal, the publisher verifies the previous stable signature
under the same trust anchor without checking certificate dates. It never
uses this exception for a candidate or a device installation.

## Installation and rollback

- The owner starts the operation while parked, on external power and with
  USB data disconnected. The Pi uses the saved network only to fetch a
  single, size-limited bundle. It restores the AP and waits for the
  authenticated browser before touching the inactive slot.
  The 260-second download deadline includes up to 48 seconds to join Wi-Fi.
  Allow over 2.2 Mbit/s for a 55 MiB bundle or 5.3 Mbit/s for the 132 MiB
  limit, plus overhead. An interrupted download restarts from the beginning.
- The [supervisor](../supervisor/src/os.rs) checks the mounted root and
  rejects a mounted destination. RAUC verifies the signature. The signed
  manifest must target `tarmac-rpi02w-ab1` and contain one verity-protected
  root image without hooks or custom handlers. The OS version must advance.
  The app version and sequence must each meet or exceed the installed values.
  Do not ship an OS containing older apps than those already published.
- [RAUC](../os/board/rpi02w/rootfs-overlay/etc/rauc/system.conf) marks the
  destination unbootable before writing. Automatic activation is disabled.
  The supervisor reads back the image, checks SHA-256, clears only the
  replaced slot's app overrides, persists a receipt and requests activation.
  The device reboots. Cancellation ends before slot writing begins.
  A failed installer also triggers a reboot to clean up its mounts. The
  page reports an incomplete installation even after power loss. If the
  write or activation stopped before the boot order changed, retry the
  same release.
- [U-Boot](../os/board/rpi02w/boot.cmd) loads the kernel and DTB from the
  selected SquashFS. A counter of 3 means committed. On a trial it saves
  2 → 1 or 1 → 0 before loading. At 0 it skips the slot. Normal starts
  never spend retries. A failed save skips the trial and preserves the
  receipt for the next start on external power. A boot watchdog and
  an independent user-space deadline cover failures before confirmation.
- The new supervisor checks the slot and receipt, app processes, sockets,
  dashboard frames, idle USB, Bluetooth, hotspot, local settings and owner
  HTTPS. Two successful health checks precede RAUC mark-good. The browser
  can reconnect after reboot. Once retries are exhausted, U-Boot returns to
  the previous slot. With an intact receipt, the page reports the restored
  OS and the device refuses the failed version and older releases. Publish
  a higher corrected version.
- An unconfirmed trial blocks both update controls even if its receipt is
  lost. Without the receipt, fallback still works, but the supervisor cannot
  identify the failed version. The page may offer a retry. If two trials
  already failed, check the card and release before trying again. If the
  receipt is unreadable or recovery cannot be recorded, the verified app still runs.
  Check free space, `/data/tarmac/os-pending.json` and the boot counters
  before repairing storage or boot state. Restart on external power.
- Credentials, settings and pairings are shared. App overrides live under
  `/data/tarmac/app-A` and `app-B`. Shared data changes must remain readable
  by the preceding OS. A rollback does not reverse data migrations. The
  FAT firmware, boot script, U-Boot and partition table stay fixed. A/B
  recovery cannot repair shared boot files, an unreadable SD card or a
  release that passes health checks and fails later. Bundle authentication
  provides no secure boot guarantee against physical card modification.

## Bench acceptance

Use expendable cards, test credentials and an isolated release channel for
destructive tests. Never move the public stable tag to exercise a fault.
For a private bench, point the test build's fixed package in the
[registry client](../update-registry/src/oci.rs) at a separate public test
package containing only redistributable data, or use a lab registry fixture.

1. Follow the [radio and projection checklist](MAINTENANCE.md#physical-validation-checklist).
   Capture versions, `cat /proc/cmdline`, `rauc status` and
   `fw_printenv BOOT_ORDER BOOT_A_LEFT BOOT_B_LEFT` over provisioned SSH.
   Check stable boot after several ordinary power cycles.
   Measure the core clock and projection latency under sustained load.
   Initializing the mini UART for U-Boot can constrain the Pi's core clock.
2. Install A → B and B → A from a phone. Verify the current slot, app
   generation, Bluetooth address, saved pairings, USB discovery, certificates
   and owner result after each boot. Confirm app updates still work.
3. Try unsigned, damaged, wrong-board, stale and oversized releases. Drop
   Wi-Fi and close the browser before rejoining. Verify the running slot
   remains usable and the hotspot recovers.
4. Interrupt power during download, inactive-slot write, activation and
   trial. Test a broken kernel, missing owner service and failed health
   check. Verify two bounded trials, fallback to the previous working
   generation, the failed-version block and recovery with a newer bundle.
   Keep USB data disconnected until the trial is resolved. Starting in the
   car with a pending trial can consume a retry when USB is already active.
   Confirm the hardware watchdog resets a hung trial on a real Pi.

## Adding another board

[Shared Buildroot settings](../os/common/buildroot.fragment), common Linux
requirements and the [service overlay](../os/common/rootfs-overlay/) live
under `os/common`. A new BSP supplies `os/configs/tarmac_<board>_defconfig`
and `os/board/<board>/` with kernel and firmware selection, device tree,
USB and radio setup, bootloader and environment layout, RAUC slots, and
image hooks. Use a distinct board identifier, compatible string, output
directory and registry package. Validate the app ABI, slot sizes, watchdog,
USB peripheral mode and radio behavior before enabling updates. The
[Radxa ZERO 3W](../os/board/radxa-zero3w/README.md) has an experimental
microSD target pending hardware validation. Orange Pi boards still need
their own BSPs and testing.
