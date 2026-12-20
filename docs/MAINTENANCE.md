# Parked maintenance and recovery

Use the [phone instructions](REMOTE_UPDATES.md) for a normal update and the
[OS guide](../os/README.md) for initial enrollment. Keep the data cable
disconnected and use stable external power until the hotspot and running
version have been checked. Parking and power are owner confirmations.
The Pi cannot independently establish either condition.

## What to do if an update fails

| Symptom | Response |
| --- | --- |
| `tarmac.local` does not resolve | Rejoin the Tarmac hotspot and try [the IP address](https://172.31.0.2). During a check or installation the hotspot temporarily disappears. Older images require the [OS and certificate upgrade](../os/README.md#wi-fi-modes-and-local-access). |
| No owner page | Verify the [hotspot password](SD_CARDS.md#join-the-hotspot) and address. If settings failed, go directly to [recovery](https://172.31.0.2/maintenance). The board generates a private owner code on first boot. Supply `owner-code.txt` for a known recovery code. |
| No hotspot after a storage failure | If the filesystem check cannot repair partition four safely, boot leaves it unmounted. Wi-Fi, HTTPS and projection require credentials on that partition. Preserve the card and inspect it offline. |
| Certificate mismatch | Disconnect. Confirm the device and compare the SHA-256 fingerprint with your saved certificate. Re-provision locally if the device identity was lost. |
| OS controls missing | Save a maintenance network. Check for an A/B image, a trusted OS certificate and an intact update record. Initial enrollment requires a [trusted image](OS_UPDATES.md#enroll-an-existing-pi). |
| No trusted app key | Use a signed OS release or trusted image containing the correct Ed25519 public key. |
| Development test active | End projection and disconnect USB data. Choose **Return to stable** on the hotspot or reboot safely. [Development builds](DEVELOPMENT_UPDATES.md) require a separate OS-installed key. |
| OS verification failed | Check the phone clock and signing certificate. A wrong board, altered signature or older OS or bundled app is refused. |
| OS did not complete | Keep power connected through two attempts and fallback. Sign in to check the slot and version. Ship a higher corrected release. If neither slot boots, preserve the card and restore onto a spare. |
| Maintenance unavailable | End wireless projection, disconnect USB data and check that the radio, USB driver and hotspot are healthy. An unknown state blocks entry. |
| Wi-Fi cleanup incomplete | Restart Tarmac while parked. Until the temporary client is cleaned up, Tarmac blocks further setup, projection and updates. The previously saved network is unchanged. |
| Hotspot disappeared | Wait for the network window to close. Rejoin manually. The page can send cancellation only while connected. If the phone never reconnects, installation stops before the trial. |
| Network or registry error | Check the 2.4 GHz network, password, DHCP, DNS, internet and phone clock. A private or missing package, rate limit or bad signature also leaves the current app in place. |
| Previous version restored | Keep using the committed version. A failed or interrupted candidate is quarantined by digest. Publish a corrected higher version and sequence. |
| Storage full or factory recovery | Preserve the card and inspect partition four offline. Back up private data first. Preserve the update record and selected versions. An invalid record or payload requires local repair or a trusted reimage. |

The current result is available from the signed-in maintenance page and
`/run/tarmac/status.txt`. The OS result persists in
`/data/tarmac/os-result`. The last completed app attempt is saved in
`/data/tarmac/last-check.json` when storage permits. If key-only SSH was
provisioned, inspect `/var/log/tarmac-supervisor.log`, the service logs and
`readlink /run/tarmac/current` on the hotspot. Logs can include device and
location data. Keep them private. Never share the contents of
`/data/tarmac/station.conf`, the owner code or private key files.

## Radio and access controls

The Pi switches its single interface between modes. The experimental
[Radxa ZERO 3W](../os/board/radxa-zero3w/README.md) keeps the hotspot and
its SSH and mDNS services on `wlan0`. A [separate firewall configuration](../os/board/radxa-zero3w/rootfs-overlay/etc/tarmac-station.nft)
isolates the temporary `sta0` client on that board.

- [The supervisor](../supervisor/src/https.rs) listens on the hotspot address
  over HTTPS. It accepts `tarmac.local` and `172.31.0.2` as separate browser
  origins. Settings, calibration and live display statistics are available
  to anyone on the hotspot. Private diagnostics, vehicle operations and
  maintenance require [trusted access](../README.md#trust-a-phone-for-private-features).
  Both trusted and temporary browser cookies use Secure, HttpOnly and
  SameSite=Strict. Writes require a matching Origin. The HTTPS handshake
  and incoming request share a 12-second read deadline. The supervisor rebuilds requests to loopback
  settings without passing the cookie. The recovery page remains available
  during app restarts. SSH requires provisioned public keys.
- The [pairing service](../supervisor/src/https/trust.rs) accepts commands
  on `/run/tarmac/trust.sock` inside a root-only directory. The dashboard
  requests a random, single-use code and keeps the connection open while
  showing it. Closing the screen or losing the connection cancels the code.
  It also expires after two minutes or when replaced. The browser removes
  the code from the URL fragment and submits it over HTTPS. Only digests
  of the last 16 browser tokens persist in `/data/tarmac/trusted-browsers.json`.
  Browsers expire the cookie after a year. The Pi has no battery-backed
  clock and retains each digest until revocation or eviction. Changing
  the provisioned owner code invalidates saved tokens. A recovery sign-in lasts 30 minutes or until
  the supervisor restarts. Forgetting all phones also ends recovery and
  cancels any outstanding QR code.
- **Settings → Device → Maintenance Wi-Fi** uses the same private socket
  to scan, test, save or forget a network. Only the dashboard and authorized
  browsers can see the saved name and scan results. Scan results expire
  after two minutes. Older supervisors may offer only manual entry or
  require the trusted phone form. The dashboard cannot start an update.
- On the Radxa, end CarPlay or AirPlay before scanning or testing. You can
  keep the parked dashboard connected over USB. Choosing a nearby network
  and pressing **Test & save** runs
  a short test on the isolated client while the phone hotspot remains up.
  Tarmac checks WPA2 association, DHCP, a default route and a resolver.
  The saved network changes only after a successful test and teardown.
  Internet access and captive portals are outside this test. **Test saved**
  repeats it. Manual entry saves without testing. The Pi uses manual entry
  to avoid losing the phone hotspot during setup.
- [The controller](../supervisor/src/controller.rs) saves the maintenance
  SSID as hex and the derived WPA2 key in a root-only file. Treat this key
  as a password. Forgetting the network removes the file. This does not
  guarantee secure erasure on flash. The access point has its own password.
- [The service helper](../os/common/rootfs-overlay/usr/sbin/tarmac-services)
  serializes operations with dashboard requests. The receiver withdraws
  its idle marker before admitting a projection session. A scan or test
  prevents a new session until the client disconnects. Update entry requires
  an unattached USB controller, an offline gadget and, when provisioned,
  positive ready and idle markers for the current receiver PID. A separate
  watchdog starts before the receiver is stopped.
- Before association, [nftables](../os/common/rootfs-overlay/etc/tarmac-station.nft)
  blocks inbound connections and forwarding. External traffic is limited
  to IPv4 DHCP, DNS and HTTPS and their replies. On the Pi, SSH, mDNS and the hotspot stop. Neither board
  bridges the two networks. [DHCP](../os/common/rootfs-overlay/usr/sbin/tarmac-lease)
  sets a temporary IPv4 address, route and numeric resolver. Station teardown
  removes the client, address, route and resolver before dropping the filter.
- The app network worker has an 85-second deadline including association. This
  leaves 35 seconds to restore the hotspot before the watchdog intervenes. The
  watchdog limits station mode to 120 seconds and the overall maintenance
  session to eight minutes. For the larger OS download these limits are 260
  seconds for the network worker, five minutes for station mode and 14
  minutes overall. A lost lock, newly attached USB or failed
  restoration can trigger a reboot. Normal boot always starts in hotspot
  mode. A hardware hang or failed SD card can still prevent recovery.

## Physical validation checklist

Use a spare card and disposable credentials on an isolated network. Record
the board, firmware, image checksum and app sequence. Perform this before
promoting a release for vehicle use. Include the [OS boot and power-cut
checks](OS_UPDATES.md#bench-acceptance) when testing a new system image.

1. Measure cold boot to USB discovery, available RAM and data space. Check
   the US regulatory domain, AP channel, Bluetooth readiness, DHCP, owner
   certificate and key-only SSH. Confirm boot without an uplink. Test
   `https://tarmac.local` and `https://172.31.0.2` with the same certificate.
   On the parked display, verify a new browser can change the theme but
   cannot read logs. Scan **Settings → Phone → Trust a browser → Show trust code** and check logs after
   reboot. Check that another browser cannot reuse the code and that
   **Revoke browser access** revokes access without breaking CarPlay.
2. Use **Check only** first. Verify no unsolicited station-side access over
   IPv4 or IPv6, including when the maintenance LAN uses the AP subnet.
   Exercise bad Wi-Fi credentials, no DHCP, DNS failure, loss of internet,
   process death and timeouts. Confirm the phone can rejoin, resolve
   `tarmac.local` again and open recovery.
3. Try competing dashboard starts and projection requests. Confirm refusal
   with USB data attached or a receiver session active. Confirm maintenance
   never starts automatically.
4. On a lab release, exercise a successful update, a failing service,
   cancellation, a disconnected phone, a full disk and power cuts during
   staging, trial, commit and rollback. Verify a single complete generation
   after each boot, with pairing and settings preserved.
5. Only after bench checks, validate parked USB discovery, dashboard touch,
   phone pairing, projection and reconnect with the [Subaru profile](IMPREZA.md).

Linux tests and emulation cover software paths. They cannot establish radio
timing, physical SD durability, power behavior or head-unit compatibility.
