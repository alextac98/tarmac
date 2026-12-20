# Updating Tarmac from GitHub

Your phone starts updates. The Pi downloads from a fixed public GitHub
Container Registry package, verifies the release and runs a trial. After
initial enrollment the phone needs only a browser.

| Action | Stable package | What restarts |
| --- | --- | --- |
| Check only, Update apps | `ghcr.io/alextac98/tarmac-app:stable` | Only the apps on installation |
| Update OS and reboot | `ghcr.io/alextac98/tarmac-os-rpi02w:stable` | The entire Pi |

**Testing a PR?** A [development-enabled OS](DEVELOPMENT_UPDATES.md)
adds a separate control for one signed app build. Normal checks and app
updates stay on stable. Return to stable offline or by rebooting.

**Release status** — Tarmac 0.1.0 is a source release. The phone updater
cannot install GitHub source archives. Neither registry channel has a
public update yet. Validate a [locally built image](../os/README.md)
on an isolated bench before using it in a car.

## Once per device

Follow the [Tarmac OS guide](../os/README.md) to install a trusted A/B
image with the publisher's OS certificate and optional app verification
key. [Back up and migrate](OS_UPDATES.md#enroll-an-existing-pi) older cards
before flashing. The old software cannot establish the new boot layout.

Follow the [card preparation steps](../os/README.md#prepare-a-card) to
include the Android Auto certificate and key for the car display. The board
can [generate Wi-Fi and HTTPS credentials](SD_CARDS.md#join-the-hotspot)
on first boot. The optional `python3 scripts/provision.py` command prepares
credentials on a computer and
includes a [saved CarPlay identity](../os/README.md#save-a-carplay-identity-once) when available.
Keep the recovery owner code, hotspot password and HTTPS certificate
with the device record. While parked with the display connected, you can
[trust your browser](../README.md#trust-a-phone-for-private-features) once
before disconnecting USB data. If your dashboard shows **Settings → Device →
Maintenance Wi-Fi**, you can save the network there before you
disconnect. On a Radxa ZERO 3W, end CarPlay or AirPlay first.
Select a nearby 2.4 GHz WPA2 network
on the car display or in **Software updates** on a trusted phone. Tap
**Test & save** to verify association and an IP lease. The phone hotspot
stays on, and the test disconnects automatically. A failed test leaves the
previous network in place. **Enter manually** saves without a test, which
also works when the network is out of range.

The OS certificate and app public key
authenticate software from the publisher.

## From your phone

1. Park, end projection and disconnect the USB **data** cable. Power the Pi
   from a stable supply through its power port. Leave it powered throughout.
2. Join the Pi hotspot, normally `Tarmac`. Open
   [Software updates](https://tarmac.local/maintenance) or use the
   [IP address](https://172.31.0.2/maintenance) if Bonjour is unavailable.
   Use the same address throughout the update. Compare the device
   certificate fingerprint with your saved certificate. Stop if it differs.
   A trusted browser opens maintenance directly. Otherwise choose
   **Use the owner code instead** for 30 minutes of access.
3. Save one trusted 2.4 GHz WPA2-Personal network with internet access. A
   guest network without a captive portal works. Check your phone's date
   and time. The Pi uses it for HTTPS certificate validation.
4. Confirm parking and stable power. Choose **Check only** for app metadata,
   **Update apps** to install the latest compatible app release, or
   **Update OS and reboot** to fetch the board's complete system release.
   There is no separate OS check. The device verifies the downloaded bundle
   before writing anything to the other slot.
5. Leave the page open. The single radio pauses the hotspot for up to about
   two minutes for apps or five for the OS. Rejoin Tarmac promptly. The
   page must respond within two minutes after verification to continue an
   install. Reopen the same URL if your browser stopped polling.
6. Keep the page in the foreground through an app trial. For the OS, wait
   through the reboot and automatic health checks, then rejoin Tarmac and
   reopen maintenance. Temporary access needs a new sign-in after reboot.
   Check the result, running version and slot. Keep power
   connected and USB data disconnected until the trial ends.

The Pi never scans for updates during normal boot or driving. It cannot use
the phone's cellular data through its own hotspot. If the phone hosts the
maintenance network, it must be able to provide 2.4 GHz service while
disconnected from the Pi, then rejoin the Pi for the trial.

## Application updates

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
app key, kernel, USB driver, assets and libraries move together in a
[signed OS update](OS_UPDATES.md). The shared Pi boot files stay fixed.

### How the device verifies a stable app release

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
4. Before writing payloads the device checks the 512 MiB data partition for
   space, including a 16 MiB reserve. It rechecks all bytes on disk before
   granting execute permission. There is no archive extraction, downloaded
   shell installer or arbitrary URL input.

### App activation and recovery

The [transaction](../supervisor/src/update.rs) and [boot selector](../supervisor/src/store.rs)
share one record at `/data/tarmac/app-<slot>/state.json`. It tracks the committed,
previous and pending releases and the last failed manifest hash. Each
replacement writes a temporary file, syncs it, renames it and syncs the
directory. Signed apps live under `/data/tarmac/app-<slot>/apps/<manifest-sha256>`.

1. Restore the hotspot, verify and flush the staged generation, then require
   a fresh authenticated browser response. Run the three Rust application
   self-tests with reduced privileges. Reverify the rollback target and
   recheck idle USB, the hotspot and the maintenance watchdog before
   starting either a stable or a development trial.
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
