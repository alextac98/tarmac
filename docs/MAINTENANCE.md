# Parked maintenance and update design

**Design only.** Keep the current dedicated hotspot. No client network,
installer, radio, firewall or release settings have been changed here. Treat
home network access as blocked until the isolation and recovery checks below
pass in a separately authorized lab.

## What the current source does

| Component | Evidence and implications |
| --- | --- |
| Wi-Fi | The Pi Zero 2 W has one 2.4 GHz radio. [S30wifi](../os/board/rpi02w/rootfs-overlay/etc/init.d/S30wifi) starts hostapd on wlan0, flushes addresses and assigns the AP address. [dnsmasq](../os/board/rpi02w/rootfs-overlay/etc/dnsmasq.conf) binds to that interface and omits router and DNS options for phone clients. Restarting this setup could disrupt any station sharing wlan0. |
| Country and channel | [hostapd.conf.in](../os/board/rpi02w/rootfs-overlay/etc/hostapd.conf.in) selects FR and channel 6. A future US image should use US consistently in hostapd, the supplicant and the effective kernel/firmware regulatory domain. Verify permitted channels and power on the actual board. |
| Buildroot | Resolved the [Pi defconfig](../os/configs/carfluxoid_rpi02w_defconfig) using the SHA-256-verified Buildroot 2025.02.20 archive pinned in [os/build.sh](../os/build.sh). Kconfig enables iw, wireless-regdb, hostapd, dnsmasq and Dropbear. `BR2_PACKAGE_WPA_SUPPLICANT`, `BR2_PACKAGE_IPTABLES` and `BR2_PACKAGE_NFTABLES` are unset. Buildroot offers a supplicant with nl80211. The current config provides no configured station service. This check generated only a configuration, without building an image. |
| Administration | [S35web](../os/board/rpi02w/rootfs-overlay/etc/init.d/S35web) starts [the web receiver](../bridge-aa/carplay-rx/src/web.rs) on `0.0.0.0:80`. Its Origin check cannot authenticate an administrator. Logs can contain location and device data. Settings, updates, diagnostics, simulation and vehicle controls share the service. |
| App updates | The HTTP handler checks paths and an archive-supplied SHA-256 list. It can run an uploaded binary self-test and installer. Checksums shipped with the payload provide no independent publisher verification. [The helper](../os/board/rpi02w/rootfs-overlay/usr/sbin/carfluxoid-ota-apply) replaces binaries individually. |
| OS updates | [The OS updater](../os/board/rpi02w/rootfs-overlay/usr/sbin/carfluxoid-os-update) writes the inactive root, verifies readback, updates shared boot files, switches the root argument and clears the application overlay. There is no demonstrated automatic return to a healthy slot after a failed boot. Shared kernel, DTB and overlay state matter even when the previous root is intact. |

To reproduce the configuration check with an already verified Buildroot source
tree, set `BR_SRC` to that tree. The following target generates Kconfig output
only. Use a fresh output directory.

```sh
out=$(mktemp -d)
make -C "$BR_SRC" O="$out" BR2_EXTERNAL="$PWD/os" carfluxoid_rpi02w_defconfig
grep -E 'BR2_PACKAGE_(WPA_SUPPLICANT|WIRELESS_REGDB|IW|HOSTAPD|DNSMASQ|DROPBEAR|IPTABLES|NFTABLES)(=| )' "$out/.config"
```

## Preferred path with the hotspot up

1. Download an independently signed update on a laptop while online. Disconnect
   from the home network before joining the Pi hotspot. Transfer locally only
   after the authentication and signing work below is implemented and tested.
   The Pi needs no client credentials or internet route on this path.
2. Allow maintenance only while parked, with stable power, no active projection
   and explicit operator intent. Keep the AP and recovery service independent
   of the updatable app. Stage first. An OS reboot necessarily interrupts Wi-Fi,
   so verify hotspot return before committing the new slot.
3. If station support becomes useful, check the actual brcmfmac driver,
   firmware, interface combinations and maximum simultaneous channels in an
   isolated lab first. Treat AP plus station as **unverified and typically
   same-channel only**. A router channel change, scan or reconnect can stall
   the hotspot. Test association, DHCP, phone reconnects, latency and sustained
   projection with Bluetooth active. Never bridge, forward or NAT between
   interfaces. Preserve the dedicated AP as the default.
4. If concurrency fails, prefer the offline laptop path. A future optional
   station-only mode would require an explicit parked action, a short local
   timeout and an independent watchdog. Inform the operator the AP pauses.
   Restore AP-only mode on failure, timeout, cancellation or reboot even if
   the network and UI are unreachable. Never trigger it during driving.

## Required before any network expansion

- Restrict management to the AP and trusted local callers, with separate
  loopback access for dashboard requests. Deny inbound station traffic on
  IPv4 and IPv6 before association, including web, SSH, service discovery and
  receiver listeners. Audit DHCP and routing. Use authenticated encrypted
  administration, per-device credentials, explicit maintenance sessions and
  request forgery protection. Keep network secrets outside bundles and logs.
- Pin a release verification public key independently of the package. Keep
  the separate signing key offline. Verify a detached signature over a
  bounded manifest binding hardware target, version, size and complete payload
  digest **before** extraction or execution. Reject wrong targets, stale or
  replayed releases, unexpected files and unsafe archive entries. Use a trusted
  local installer. Define key rotation and an explicit recovery policy.
- Retain a known-good app generation and matched kernel, DTB, overlays, root
  and data format. Switch an app generation atomically. Use a bootloader-backed
  trial slot with a finite attempt counter, watchdog and automatic fallback.
  Commit only after checks of AP association, DHCP, management access, renderer
  and service health. Preserve pairing and settings across either direction.
  Prove rollback survives a failed app, corrupt payload, loss of power at each
  write stage and a failed boot. Include recovery when no network is available.

All radio, media, vehicle and deployment validation remains future work.
