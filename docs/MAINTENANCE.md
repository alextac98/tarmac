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
| No owner page | Verify the hotspot, address and provisioned owner code. If settings failed, go directly to [recovery](https://172.31.0.2/maintenance). A missing owner code disables the HTTPS listener. |
| No hotspot after a storage failure | If the filesystem check cannot repair partition four safely, boot leaves it unmounted. Wi-Fi, HTTPS and projection require credentials on that partition. Preserve the card and inspect it offline. |
| Certificate mismatch | Disconnect. Confirm the device and compare the SHA-256 fingerprint with your saved certificate. Re-provision locally if the device identity was lost. |
| No trusted release key | Rebuild or replace the image with the correct public key. This cannot be changed from the web UI. |
| Maintenance unavailable | End wireless projection, disconnect USB data and check that the radio, USB driver and hotspot are healthy. An unknown state blocks entry. |
| Hotspot disappeared | Wait for the network window to close. Rejoin manually. The page can send cancellation only while connected. If the phone never reconnects, installation stops before the trial. |
| Network or registry error | Check the 2.4 GHz network, password, DHCP, DNS, internet and phone clock. A private or missing package, rate limit or bad signature also leaves the current app in place. |
| Previous version restored | Keep using the committed version. A failed or interrupted candidate is quarantined by digest. Publish a corrected higher version and sequence. |
| Storage full or factory recovery | Preserve the card and inspect partition four offline. Back up private data first. Preserve the update record and selected versions. An invalid record or payload requires local repair or a trusted reimage. |

The current result is available from the signed-in maintenance page and
`/run/tarmac/status.txt`. The last completed attempt is saved in
`/data/tarmac/last-check.json` when storage permits. If key-only SSH was
provisioned, inspect `/var/log/tarmac-supervisor.log`, the service logs and
`readlink /run/tarmac/current` on the hotspot. Logs can include device and
location data. Keep them private. Never share the contents of
`/data/tarmac/station.conf`, the owner code or private key files.

## Radio and access controls

- [The supervisor](../supervisor/src/https.rs) listens on the hotspot address
  over HTTPS. It accepts `tarmac.local` and `172.31.0.2` as separate browser
  origins. The local certificate and owner code are per device. One
  30-minute session uses a Secure, HttpOnly, SameSite=Strict cookie. Writes
  require a matching Origin. The HTTPS handshake and incoming request share
  a 12-second read deadline. The supervisor rebuilds requests to loopback
  settings without passing the cookie. The recovery page remains available
  during app restarts. SSH requires provisioned public keys.
- [The controller](../supervisor/src/controller.rs) saves the maintenance
  SSID as hex and the derived WPA2 key in a root-only file. Treat this key
  as a password. Forgetting the network removes the file. This does not
  guarantee secure erasure on flash. The access point has its own password.
- [The service helper](../os/board/rpi02w/rootfs-overlay/usr/sbin/tarmac-services)
  serializes operations with dashboard requests. The receiver withdraws
  its idle marker before admitting a projection session. Entry requires
  an unattached USB controller, an offline gadget and, when provisioned,
  positive ready and idle markers for the current receiver PID. A separate
  watchdog starts before the receiver is stopped.
- Before association, [nftables](../os/board/rpi02w/rootfs-overlay/etc/tarmac-station.nft)
  blocks inbound connections and forwarding. External traffic is limited
  to IPv4 DHCP, DNS and HTTPS and their replies. SSH and mDNS stop. There is no
  simultaneous hotspot or bridging. [DHCP](../os/board/rpi02w/rootfs-overlay/usr/sbin/tarmac-lease)
  sets a temporary IPv4 address, route and numeric resolver. Station teardown
  removes the client, address, route and resolver before dropping the filter.
- The network worker has an 85-second deadline including association. This
  leaves 35 seconds to restore the hotspot before the watchdog intervenes. The
  watchdog limits station mode to 120 seconds and the overall maintenance
  session to eight minutes. A lost lock, newly attached USB or failed
  restoration can trigger a reboot. Normal boot always starts in hotspot
  mode. A hardware hang or failed SD card can still prevent recovery.

## Physical validation checklist

Use a spare card and disposable credentials on an isolated network. Record
the board, firmware, image checksum and app sequence. Perform this before
promoting a release for vehicle use.

1. Measure cold boot to USB discovery, available RAM and data space. Check
   the US regulatory domain, AP channel, Bluetooth readiness, DHCP, owner
   certificate and key-only SSH. Confirm boot without an uplink. Test
   `https://tarmac.local` and `https://172.31.0.2` with the same certificate.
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
