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
local names. Verify the [device certificate](os/README.md#prepare-a-card).
Anyone on the hotspot can change CarPlay settings, customize the app,
view live display and audio statistics, and calibrate touch. These work
without a code, even when CarPlay is disconnected. If your Pi still asks
for a code on the settings page, the new access controls require a Tarmac
OS update. An app-only update keeps the old sign-in flow.

### Trust a phone for private features

To see location data, trips or logs, use vehicle diagnostics or install
updates, park and open **Network → Trust a phone** on the car screen.
While connected to the hotspot, scan the QR code with your phone's camera.
It works once and expires in two minutes. The regular **Settings** QR code
just opens settings.

Return using the same browser and address. The browser remembers access
across reboots for up to a year. To remove access, choose **Forget this
browser** on the phone or **Network → Forget trusted phones** in the car.
This leaves Wi-Fi and CarPlay pairing intact.

If the car screen is unavailable, choose **Trust this phone → Use the
owner code instead** on the phone. Enter the code from card preparation.
This temporary session lasts 30 minutes or until reboot.

### Using the dashboard

The Pi uses a saved Wi-Fi network only during a parked update check or
installation. It returns to hotspot mode afterward. The settings page is
available only on the hotspot.

Try **Automatic** touch mapping first. If taps miss their targets, park
and keep Android Auto open. From your
phone choose **Diagnostics → Calibrate touch**. Tap the center of each
ring on the car screen. Tarmac saves the result for that display setup
and uses it for the dashboard, pairing screen and CarPlay.

**Theme → Automatic** follows the radio's day/night signal. **Day** and
**Night** override it. Tarmac uses this choice for its screens and for
the appearance it requests from CarPlay.

To keep the gauges and screen bright while Tarmac switches colors, turn on
**Settings → Sunset to sunrise** on the dashboard. You can also enable it
under **Display and controls** on your phone and save. This optional
schedule uses vehicle GPS and time offline. It changes only the dashboard
and pairing screen. They fall back to **Theme** while waiting for a fix.
Check **System → Display theme** or **Diagnostics → Live status** on
your phone to see which mode is in use.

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

If call quality is poor, [check the call format and volume controls](docs/IMPREZA.md#checking-call-audio-and-volume)
while parked. **Settings → Phone calls** lets you try uncompressed audio
in both directions between Tarmac and the iPhone. Save and reconnect
CarPlay after each change.

## Signed updates from your phone

After a [one-time A/B image install](os/README.md), park, use stable external
power and disconnect USB data. Join **Tarmac**, open
[Software updates](https://tarmac.local/maintenance) and save a 2.4 GHz
WPA2 network with internet access. Rejoin Tarmac when the hotspot returns.

- **Update apps** replaces the four bridge applications together. The
  supervisor stays up and restores the previous set if the trial fails.
- **Update OS and reboot** installs a signed RAUC bundle in the other slot.
  The kernel, device tree, USB driver, supervisor and apps move together.
  Leave power connected through the boot checks. Rejoin the hotspot to see
  which OS and slot are running. U-Boot allows two attempts before fallback.

**Release status** — [Tarmac 0.1.0](https://github.com/alextac98/tarmac/releases/tag/tarmac-v0.1.0)
ships as source code. To try it, [preview the dashboard on Linux](#try-it-on-linux)
or [build a Pi image](os/README.md). The phone updater uses separate signed
app and OS packages. Neither channel has a public update yet.

[Phone instructions](docs/REMOTE_UPDATES.md) · [Recovery](docs/MAINTENANCE.md) ·
[Publish apps](docs/RELEASING.md) · [Build and publish the OS](docs/OS_UPDATES.md)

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
