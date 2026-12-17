# Updating Tarmac from GitHub

Tarmac OS on a Pi Zero 2 W can fetch a signed application directly from
`ghcr.io/alextac98/tarmac-app:stable`. You start a check or installation
from your phone. The Pi handles the download, verification, trial and
recovery. There is no SSH deployment or file upload after initial setup.

**Development status.** The software is implemented. There is no public
Tarmac release yet. A development image built without a release public key
keeps updates disabled. Test on an isolated bench before using it in a car.

## Once per device

Follow the [Tarmac OS guide](../os/README.md) to build or obtain a trusted
SD image containing the supervisor and the publisher's Ed25519 public key.
Existing cards need a one-time trusted installation. Save anything you need
before flashing. The previous web uploader cannot bootstrap trust.

Follow the [card preparation steps](../os/README.md#prepare-a-card) to
include the Android Auto certificate and key for the car display. Running
`python3 scripts/provision.py` alone prepares Wi-Fi and maintenance access.
Keep the owner code,
hotspot password and HTTPS certificate with the device record. The owner
code authenticates the person using the page. The separate release key
authenticates software from the publisher.

## From your phone

1. Park, end projection and disconnect the USB **data** cable. Power the Pi
   from a stable supply through its power port. Leave it powered throughout.
2. Join the Pi hotspot, normally `Tarmac`. Open
   [Software updates](https://tarmac.local/maintenance) or use the
   [IP address](https://172.31.0.2/maintenance) if Bonjour is unavailable.
   Use the same address throughout the update. Compare the device
   certificate fingerprint with your saved certificate before entering the
   owner code. Stop if it differs. Sign in again if your session has expired.
3. Save one trusted 2.4 GHz WPA2-Personal network with internet access. A
   guest network without a captive portal works. Check your phone's date
   and time. The Pi uses it for HTTPS certificate validation.
4. Confirm parking and stable power. **Check only** verifies the stable
   release metadata. **Update to latest stable** checks again and installs a
   newer compatible release in one operation. You can install without a
   separate check.
5. Leave the page open. The Pi has one Wi-Fi radio, so the hotspot disappears
   for up to about two minutes. Rejoin it when it returns. For an installation,
   reconnect within two minutes and keep the page in the foreground through
   the trial. Reopen the maintenance URL if your browser stopped polling.
6. Wait for the result and check the running version. You can forget the
   saved network and sign out. Reconnect USB data only after maintenance ends.

The Pi never scans for updates during normal boot or driving. It cannot use
the phone's cellular data through its own hotspot. If the phone hosts the
maintenance network, it must be able to provide 2.4 GHz service while
disconnected from the Pi, then rejoin the Pi for the trial.

## What changes together

Docker builds native ARM64 executables on the build host. The
[release workflow](../.github/workflows/release.yml) packages four executables
as OCI layers, plus a manifest and its detached Ed25519 signature. The
[release guide](RELEASING.md) covers offline signing, package visibility,
testing and promotion. GitHub Releases can carry notes. The device only
reads the registry. It needs neither a container runtime nor a GitHub account.

| In the signed application | Role |
| --- | --- |
| `aa-phone` | USB Android Auto transport |
| `catplay-aa-rx` | Wireless phone receiver |
| `tarmac-dashboard` | Projected Slint dashboard |
| `tarmac-settings` | Loopback settings, diagnostics and OBD service |

The [supervisor](../supervisor/src/main.rs), recovery page, network helpers,
release key, boot files, kernel, USB driver, assets and runtime libraries
remain on the base image. Upgrading them or rotating the key requires a
trusted image replacement. Full OS updates need independent boot files,
limited boot attempts and tested bootloader rollback first. The spare root
partition is reserved. The old unsigned app and OS installers are removed.

## How the device verifies a release

1. The [registry client](../update-registry/src/oci.rs) gets a short-lived
   anonymous token for the fixed public package. It reads the stable tag once,
   verifies the OCI manifest digest and requires six named layers. All blob
   requests use immutable digests from that snapshot.
2. An [unprivileged curl process](../update-registry/src/transport.rs) uses
   the system CA bundle and TLS 1.2 or newer. Redirects are bounded and
   limited to the registry and GitHub package CDN. The token is stripped
   on redirect. Only the parent can write staging files.
3. The [verifier](../update-registry/src/lib.rs) checks the signature before
   parsing the signed JSON. It requires the Tarmac product, stable channel,
   `rpi02w`, `aarch64`, base ABI 1, a stable version, a positive release
   sequence and all four filenames, lengths and SHA-256 digests. Both the
   version and sequence must advance past the factory and committed values.
   An identical release is a no-op. A quarantined release is refused.
4. Before writing payloads the device checks the 256 MiB data partition for
   space, including a 16 MiB reserve. It rechecks all bytes on disk before
   granting execute permission. There is no archive extraction, downloaded
   shell installer or arbitrary URL input.

## Activation and recovery

The [transaction](../supervisor/src/update.rs) and [boot selector](../supervisor/src/store.rs)
share one record at `/data/tarmac/state.json`. It tracks the committed,
previous and pending releases and the last failed manifest hash. Each
replacement writes a temporary file, syncs it, renames it and syncs the
directory. Signed apps live under `/data/tarmac/apps/<manifest-sha256>`.

1. Restore the hotspot, verify and flush the staged generation, then require
   a fresh authenticated browser response. Run the three Rust application
   self-tests with reduced privileges. Reverify the rollback target.
2. Record the pending release before stopping any app for the switch.
   Atomically replace the temporary `/run/tarmac/current` link and launch
   the four services from the same directory. The receiver runs only when
   the owner has provisioned its identity.
3. During a trial of up to 60 seconds, require the correct processes and
   restart counts, fresh bridge and dashboard sockets, both H.264 screens,
   a responsive settings endpoint, a healthy hotspot, idle USB, receiver
   readiness where provisioned, and a second fresh browser response.
   Only then commit the version and sequence and retain the old generation.
4. On failure return to the committed set. A supervisor restart reconciles
   an interrupted session. A cold boot verifies the committed generation
   before USB starts, even if the card is too full to clear a pending record.
   An unreadable record or invalid committed generation selects immutable
   factory recovery and blocks new installs. Settings, identity, pairings,
   projection credentials and the Subaru profile are outside app directories.

See [maintenance and recovery](MAINTENANCE.md) for the failure cases, network
isolation and physical tests that still need a Pi.
