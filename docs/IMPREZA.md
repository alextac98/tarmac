# US 2024 Subaru Impreza RS

The target is the 11.6-inch portrait head unit and a Raspberry Pi Zero 2 W.
The observations below come from a parked, RAM-only session on December 16,
2026, using CarFluxoidOS v1.4.3. They predate this fork's source changes.

## What was observed

- Direct discovery initially failed. Four AOA SEND_STRING requests had an
  empty optional URI (vendor OUT 0x40, request 52, value 0, index 4, length 0).
  The stock validator rejected them. With a temporary adapted module the head
  unit sent ACCESSORY_START (53), switched from MTP and negotiated Android Auto
  1.7 and TLS 1.2. A later stock reconnect also worked. The exact cause of
  every connection failure and cold-boot reliability are still unknown.
- Auto selected 1920×1080 with 926×0 **total** margins. Slint attempted
  4608×2592 in a 1920×1080 buffer. The temporary 480 cap selected 800×480
  with 184×0 total margins. Both dashboard streams were produced, and the
  user confirmed video and basic taps while parked.
- The original card remains on Auto. No persistent installation, portrait
  fit in the car, phone pairing, Maps dragging or in-car results for new code
  have been established.

## Opt-in profile

[The profile directory](../profiles/subaru-impreza-rs/) models three files in
the Buildroot settings directory. `usb-profile` selects the fixed module
arguments `pre_accessory=1 legacy_mtp=1 aoa_protocol=2` and exports
`AA_MTP_DISCOVERY=1` to aa-phone. A missing or unknown selector preserves
direct accessory discovery and leaves that variable absent. The selector
takes effect at module load. Restarting a service alone does not change
parameters on an already loaded module.

`fuel-type.txt` selects the existing gasoline dashboard preset. The upstream
diesel-derived fuel and range estimates are not validated for the Impreza.
`options.txt` contains the known fallback, with one setting per line. The cap
is a preference when 480 is offered. The other settings enable touch, disable
assist buttons and disable auto-start. The profile is separate from installed
settings and the upstream systemd units. Nothing copies it to a device.
Inspect both choices locally with no service actions.

```sh
usb=os/board/rpi02w/rootfs-overlay/etc/init.d/S15usb
sh "$usb" profile profiles/subaru-impreza-rs/usb-profile
sh "$usb" profile /dev/null
```

`./scripts/dev test` replays 1,835,008 source checks for request 52, covers
all request types for the empty URI, tests both profile paths, and checks
synthetic video offers with the two observed margins. The [AOA test](../bridge-aa/tests/aoa.c)
adapts the bench matrix to include the actual GPL-2.0 header. The receiver
HTTP suite also loads the literal profile options. These tests need no bench
files, USB module binary, real connection logs or private data.

## Display regression

The old renderer reproduced the exact 4608×2592 panic on Linux. Slint 1.19.1
converts a physical size into logical units immediately. Publish the scale
first, then the physical dimensions, and let the window resize beyond its
preferred 800×480. Both screens use the same scale and the same snapshot of
the negotiated margins. AA touch coordinates already include those margins.
The 480 and 1080 offers leave 616 and 994 physical pixels visible across the
center, respectively. Symmetric cropping is a working assumption.

The Rust regression renders menu and waiting frames, checks both black borders
and the full center column, encodes both screens against the three H.264
references, and dispatches five-byte press, move and release reports through
Slint. It tests the System button, the waiting screen's Back button and taps
outside the visible area. Headless PNGs include the two recorded Subaru sizes
and a synthetic 720p view. Local rendering does not establish Pi performance
or the exact position of the car's physical crop.
