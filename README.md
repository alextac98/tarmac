# Tarmac

Tarmac is a Raspberry Pi dashboard and wireless CarPlay bridge for cars with
a wired Android Auto port. A Pi Zero 2 W connects to the factory display over
USB and hosts the phone connection over Bluetooth and Wi-Fi.

This fork of [CarFluxoid OS v1.4.3](https://github.com/aymene69/CarFluxoid/tree/9bab5c3df993d38d2e7b815db963b9ebb29cc47e)
targets the US 2024 Subaru Impreza RS with the 11.6-inch portrait display.

![Tarmac home screen without an OBD adapter, with CarPlay and settings shortcuts](docs/dashboard.png)

*Headless 800 × 480 preview with sample data. The car applies its own display margins.*

## Development status

- **Dashboard** — English controls and US units, with a responsive layout for
  narrow viewports. Tests render at 800 × 480, 1280 × 720 and 1920 × 1080,
  switch sizes, and check touch coordinates against the visible screen.
- **Subaru discovery** — Copy the [USB selector](profiles/subaru-impreza-rs/usb-profile)
  to the root of `TARMACBOOT` to start with MTP discovery and retry a stalled
  USB handshake once. Other installations default to direct accessory mode.
- **Vehicle testing** — CarPlay connected on the Subaru at 1920 × 1080.
  The latest in-car test confirmed that automatic touch mapping works.
  Picture clarity, scrolling and music quality need further testing.
  See the [parked test](docs/IMPREZA.md#parked-test) for measurements.

## Connecting to Tarmac

The Pi starts its own **Tarmac** Wi-Fi hotspot on every boot. Join it and
open [https://tarmac.local](https://tarmac.local) or use
[https://172.31.0.2](https://172.31.0.2) if your phone cannot resolve
local names. Verify the [device certificate](os/README.md#prepare-a-card)
before entering your owner code.

The Pi uses a saved Wi-Fi network only during a parked update check or
installation. It returns to hotspot mode afterward. The settings page is
available only on the hotspot.

Try **Automatic** touch mapping first. If taps miss their targets, park
and keep Android Auto open. From your
phone choose **Diagnostics → Calibrate touch**. Tap the center of each
ring on the car screen. Tarmac saves the result for that display setup
and uses it for the dashboard, pairing screen and CarPlay.

**Theme → Automatic** follows the day/night signal from Android Auto.
Check **Diagnostics → Live status → Radio day/night** to see the signal.
If the radio reports the wrong mode, choose **Day** or **Night** and save.
Tarmac updates its screens and requests the new appearance from CarPlay.

Tap **Tarmac** in CarPlay to open the dashboard. The pinned **CarPlay**
button takes you back. Performance, trips and vehicle diagnostics appear
when an OBD adapter connects. Find CPU temperature in °C under **System**.

While parked, open **Diagnostics → Live video & audio** on the phone.
Scroll on the car display for several seconds to measure video in motion.
The counters show incoming, sent and acknowledged pictures. The display
may show fewer frames. If text stays blurry, try **Display recovery →
Refresh picture** to request a new full frame without restarting video.

The default music setting lets the iPhone choose AAC or PCM. To compare,
play the same downloaded track at the same volume, enable **Settings →
Music → Offer only uncompressed music (PCM)**, save and reconnect CarPlay.
Check **Phone audio** to see what the phone actually sent. Turn the option
off and reconnect if audio stops or video becomes less smooth.

## Signed app updates

After a [one-time Tarmac OS install](os/README.md), park, use stable external
power and disconnect USB data. Join the **Tarmac** hotspot and open
[Software updates](https://tarmac.local/maintenance) on your phone.
Choose **Check only** or **Update to latest stable**. The Pi briefly leaves its hotspot to fetch
a signed release from GitHub Container Registry, then restores the hotspot
before trying the new version. Rejoin it and keep the page open during the
health check. An interrupted or failed trial returns to the committed app.

Docker builds four native ARM64 applications. An independent supervisor and
recovery page stay on the read-only OS. Ordinary driving stays offline.
The kernel, USB driver and OS still require a trusted image replacement.

**Development build.** No Tarmac release has been published. Images without
a pinned release key refuse downloads. Hardware validation and review of
CatPlay distribution rights are still outstanding.

[Update from a phone](docs/REMOTE_UPDATES.md) · [Recovery and bench tests](docs/MAINTENANCE.md) ·
[Sign and publish a release](docs/RELEASING.md)

## Try it on Linux

To try the dashboard in **T3 Code**, run **Dashboard preview** in the
active worktree and use the **Browser** panel. For a fresh checkout with
Python 3, Cargo, Rust and a C linker, run the preview directly.

```sh
git clone https://github.com/alextac98/tarmac.git
cd tarmac
./scripts/dev preview
```

Open [the local preview](http://127.0.0.1:8089/). Click or tap the real Slint
controls, search for a car or radio, or save a custom display with its
own frame size and margins. Enable **OBD demo** for live sample data.
Reload to rebuild after editing. Follow the
[T3 Code walkthrough](docs/DEVELOPMENT.md#interactive-dashboard) to check
touch input and layout changes.

Use `./scripts/dev test` for host tests or `./scripts/dev screenshots`
to render PNGs under `local/dev/screenshots/`. All three commands work
without Docker or the CatPlay submodule. For `./scripts/dev all`, including
the receiver and update rehearsal, follow [First run](docs/DEVELOPMENT.md#first-run).
No local check needs a Pi, car, SD card or Apple credentials.

[AGENTS.md](AGENTS.md) maps changes to tests. [CLAUDE.md](CLAUDE.md)
imports the same instructions for Claude Code.

[Architecture](docs/ARCHITECTURE.md) · [Subaru profile](docs/IMPREZA.md) ·
[Development guide](docs/DEVELOPMENT.md) · [Maintenance safeguards](docs/MAINTENANCE.md)

## Credits and licensing

Tarmac builds on [Aymène's CarFluxoid](https://github.com/aymene69/CarFluxoid).
The original Git history and license notices are retained. This project is
independent of the [Tarmac app for Android](https://github.com/Altair571/tarmac).

- The application and bridge use [GPL-3.0-or-later](LICENSE). See also the
  [bridge license](bridge-aa/LICENSE).
- The Linux module and AOA header use [GPL-2.0-only](LICENSES/GPL-2.0-only.txt).
- The standalone development tools [dev](scripts/dev),
  [dev-protocol.py](scripts/dev-protocol.py), [dev-receiver.sh](scripts/dev-receiver.sh)
  and [receiver.Dockerfile](tooling/receiver.Dockerfile) are [MIT licensed](LICENSES/MIT.txt).
  That license covers those four files only.
- [Inter](https://github.com/rsms/inter) is distributed under the
  [SIL Open Font License 1.1](dashboard-ui/ui/fonts/OFL.txt).
  [CatPlay](https://github.com/catplay-labs/catplay) is a separate submodule.
  See the [dependency notes](docs/DEVELOPMENT.md#provenance) before distributing builds.
