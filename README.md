# Tarmac

Tarmac is a Raspberry Pi dashboard and wireless CarPlay bridge for cars with
a wired Android Auto port. A Pi Zero 2 W connects to the factory display over
USB and hosts the phone connection over Bluetooth and Wi-Fi.

This fork of [CarFluxoid OS v1.4.3](https://github.com/aymene69/CarFluxoid/tree/9bab5c3df993d38d2e7b815db963b9ebb29cc47e)
targets the US 2024 Subaru Impreza RS with the 11.6-inch portrait display.

![Tarmac Home with Resume CarPlay, This trip, Display and Settings](docs/dashboard.png)

*Headless 800 × 480 preview with sample data. The car applies its own display margins.*

## Install on a microSD card

[Flash the image for your board](docs/SD_CARDS.md) directly with Raspberry
Pi Imager. On first boot Tarmac creates a 10-character Wi-Fi password.
Scan the QR under **Settings → Phone → Settings on your phone**, or read
`TARMAC-WIFI.txt` on the boot volume and delete the note. To choose your
own password, put `wifi-pass.txt` there before boot. The car display and
CarPlay require [separate projection credentials](docs/SD_CARDS.md#enable-projection).

**The first SD release is pending.** Version 0.1.0 ships as source only.
For now, use the [local build instructions](os/README.md) or see the
[factory release process](docs/RELEASING.md#factory-sd-releases).
Use a spare card. Flashing replaces existing data.

## Development status

An [experimental Radxa ZERO 3W image](os/board/radxa-zero3w/README.md)
adds a 5 GHz phone hotspot and a 2.4 GHz Wi-Fi client for bench testing.
The Raspberry Pi Zero 2 W remains the default.

- **Dashboard** — English controls and US units, with a responsive layout for
  narrow viewports. Tests render at 800 × 480, 1280 × 720 and 1920 × 1080,
  switch sizes, and check touch coordinates against the visible screen.
- **Subaru discovery** — Copy the [USB selector](profiles/subaru-impreza-rs/usb-profile)
  to the root of `TARMACBOOT` to start with MTP discovery and retry a stalled
  USB handshake once. Other installations default to direct accessory mode.
- **Vehicle testing** — CarPlay connected on the Subaru at 1920 × 1080.
  Earlier in-car tests confirmed automatic touch mapping on the previous UI. The redesigned dashboard still needs a parked test.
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
updates, park and open **Settings → Phone → Trust a browser** on
the car screen. Join the hotspot, choose **Show trust code** and scan the
code with your phone's camera. It works once and expires in two minutes.
Leaving the screen cancels it. The two codes under **Settings on your
phone** let you join Wi-Fi and open settings without granting private access.

Return using the same browser and address. The browser remembers access
across reboots for up to a year. To remove access, choose **Phone access → Forget this browser** on the phone or
**Settings → Phone → Revoke browser access** in the car.
This leaves Wi-Fi and CarPlay pairing intact.

If the car screen is unavailable, choose **Phone access → Trust this phone → Use the
owner code instead** on the phone. Enter the code you supplied in `owner-code.txt`.
You can [set a recovery code](docs/SD_CARDS.md#join-the-hotspot) at any time.
This temporary session lasts 30 minutes or until reboot.

### Using the dashboard

The dashboard and phone share [five settings groups](docs/design/settings.png).
While parked, you can change every CarPlay preference from either screen.
Use the phone for uploading artwork, downloading files and installing software.

**Start or resume CarPlay.** Tap **Open CarPlay**. On your iPhone, keep
Wi-Fi and Bluetooth on, select Tarmac in Bluetooth settings and allow
CarPlay. If pairing stalls, choose **Can’t connect?** or **Back to menu**.
Tap the Tarmac app in CarPlay to open Home, then **Resume CarPlay** to
return. The clock appears once your phone provides local time.

**Find a setting.** Open **Settings** to see CarPlay controls right away.
Pick another section on the left. Swipe the list or tap the arrows on the
right. Tap a switch row or a choice to save it. Back from an editor returns
to the same spot. Back from any section leaves Settings.

**Check the current setup.** In **Settings → Device**, scroll through
**Visible display** to see the video frame, crop, touch grid, mapping,
trim, calibration and assisted touch. The same card shows the requested
CarPlay layout, video limits, appearance, audio, app, names and trip
preferences. Scroll farther for device status, maintenance and reset.

**Choose how it starts.** Under **Settings → CarPlay** you can start
automatically when the radio connects. Tap **Stay in Tarmac** during the
five-second delay to skip automatic start this time. The Subaru profile
starts manually.

**Fit CarPlay to your screen.** In **CarPlay → Sidebar & control size** choose
the sidebar position and preview any of six control sizes from 75% to 150%.
If buttons are clipped, open **Display → Screen edges** to adjust the top
and bottom by one or ten pixels. Auto uses the radio margins. **Remember
this screen** saves sidebar, size and edges separately for displays with
different dimensions, margins or touch grids. Turning it off asks for
confirmation if the saved layout differs from the shared one.

**Tune video and touch.** In **Display**, scroll down to choose a
maximum resolution, frame rate and Uconnect compatibility. Resolution
and compatibility changes require an adapter restart. Reconnect CarPlay
to apply the frame rate, layout or **Touch → Assisted touch**.

**Customize the CarPlay app.** Scroll to **CarPlay app** in **CarPlay**, then
edit the name, choose Tarmac, Day, Night or a previously uploaded icon,
or hide the shortcut. **Use your own image** opens phone setup. Choosing
a built-in icon keeps your upload. If you hide the shortcut, restore it
from the phone's CarPlay settings and reconnect.

**Motion lock** is on by default. When Tarmac detects movement, it closes
Settings and limits trip controls, vehicle tabs, touch setup and the OBD
simulator. Tarmac uses speed readings and cannot verify that the car is in Park.

To keep those controls available for a passenger, turn off **Settings →
Device → Motion lock** while parked. If a speed reading keeps Settings
locked, open **About & updates → Motion lock** in a trusted phone browser
and tap **Save changes**. The choice applies immediately and survives
restarts. Leave setup to a passenger while driving. The simulator replaces
live gauges with test readings, so use it only while parked.

**Restore defaults.** Under **Settings → Device → Reset settings**, confirm
to turn Motion lock back on and reset CarPlay, theme, app name, artwork
and this display's saved layout.
Pairings, trusted browsers, network names, maintenance Wi-Fi, calibration,
other display profiles and trips stay saved.

**Rename the adapter.** Open **Settings → Phone** on the dashboard or
**Phone access → Wi-Fi & Bluetooth names** in a trusted browser. Edit
the hotspot or Bluetooth name. Names change on the next boot.
If you change the hotspot name, rejoin it with your existing password.

**Use This trip.** Time, distance and average speed work with usable vehicle
GPS and speed. **Break reminder** shows a quiet reminder in Tarmac only.

**Open the gauges.** When an OBD-II adapter connects, **Gauges** replaces
**Display** in the middle of Home. Tap it for the speedometer, tachometer
and live engine readings. **This trip → Vehicle gauges** also works while
parked. If the adapter disconnects, Tarmac returns to the screen you came
from and restores the Display shortcut.

**Est. gear** uses road speed and engine RPM. The arrows suggest a shift.
The estimate can be wrong, especially with an automatic or CVT. A dash
means no usable reading. Check the car’s own instruments for the actual
gear. The cluster also shows G-force, estimated power and torque, throttle,
fuel, coolant and battery voltage. If oil temperature is unavailable,
**Intake** appears when the adapter reports it.

With Motion lock on, the dials stay visible while moving and the tabs
give way to the trip summary and clock. **Records** has peak speed and G-force,
acceleration times, the engine type selector and performance reset. These
records update in memory even during Private drive. They clear when you
reset performance or restart Tarmac.

**Control what gets saved.** Choose **This trip → Private drive** before
moving to pause new trip recording until you resume it or restart the Pi.
Earlier checkpoints remain. CarPlay, live GPS and diagnostic logs still work.
In a trusted browser, **Phone access** lets you download recorded routes
as GPX. **Where I parked** saves a text file with an optional GPS position
and a note such as a garage level. Download it before powering off the Pi.

**Adjust the display.** Open **Settings → Display**. When OBD-II is
disconnected, you can also use **Display** on Home. **Auto** follows
the radio's day/night signal. **Day** and **Night** override it.
**Sunset to sunrise** uses vehicle GPS and time offline to switch the
dashboard and pairing screen independently of the CarPlay request.
While waiting for a fix, Tarmac uses the selected theme. The radio
controls backlight brightness.

**Seasonal background** in **Settings → Display** changes Home and This trip
automatically. The same road winds up to a cabin through snow and Christmas
lights in December, spring blossoms in March, a green meadow in June and
fall colors in September. A recent GPS fix south of the equator shifts
the schedule by six months. With a current date and no GPS fix, Tarmac
uses the northern schedule.

If Tarmac starts without a date, it uses the last known date and hemisphere
for the background. With no saved date, it starts in summer. Home shows
**Welcome** until your phone supplies local time.

Tap a scene to keep it all year, or turn on **Follow the seasons** to
restore automatic changes. You can also choose a background from your
phone. Each scene follows your existing day and night settings. CarPlay
keeps its own appearance.

**Recover while parked.** On the dashboard, open **Settings → Touch**
and try **Calibrate touch** if taps miss. **Manual mapping** lets
you test a different coordinate system or shift taps left or right. If you
cannot reach **Keep mapping**, wait 15 seconds for the old mapping to
return. For a blurry picture, open **Help → Blank or blurry screen**
and choose **Refresh & resume** while your phone is connected. **Restart video** briefly interrupts the picture.

If the screen is blank or hard to tap, join the hotspot on your phone and
open **Troubleshooting**. Keep Android Auto open.

- **Taps miss their target** opens touch calibration. Try Automatic first.
  If taps miss, tap the center of each ring once. Tarmac remembers the
  calibration for that display setup.
- **Picture is soft or black** offers **Refresh picture** for blur and
  **Restart video** if the screen stays black. Scroll for several seconds
  to check live frame rates. Radio acknowledgments confirm delivery only.
- **Music cuts out** shows live stream details. Under **CarPlay → Music
  quality**, Automatic lets the iPhone choose AAC or PCM. To compare, try
  uncompressed music, save, reconnect and play the same track at the same
  volume. Check **Phone audio** and restore Automatic if playback stutters.

**Prepare for updates.** In **Settings → Device → Maintenance Wi-Fi**, add,
replace or forget a trusted 2.4 GHz WPA2 network. On the Radxa ZERO 3W,
tap a nearby network, enter its password and choose **Test & save**.
Tarmac checks the connection, saves it on success and disconnects.
The phone hotspot stays up. **Enter manually** saves a network for later.
On the Pi, Tarmac connects only during maintenance. On older OS images
without this menu, use a trusted browser to set up the network.

CarPlay calls automatically use the radio’s voice volume when available.
Tarmac pauses spoken directions while calls use the voice channel and
falls back to media if the radio can't play the call there. Start low
on your first call because the radio may remember a separate voice level.
If the caller sounds muffled or the volume controls have little effect,
[check the call audio and volume](docs/IMPREZA.md#checking-call-audio-and-volume)
while parked.

## Signed updates from your phone

After a [one-time A/B image install](os/README.md), park, use stable external
power and disconnect USB data. Join **Tarmac**, open
[Software updates](https://tarmac.local/maintenance) and save a 2.4 GHz
WPA2 network with internet access if you haven't already. Rejoin Tarmac when the hotspot returns.

- **Update apps** replaces the four bridge applications together. The
  supervisor stays up and restores the previous set if the trial fails.
- **Update OS and reboot** installs a signed RAUC bundle in the other slot.
  The kernel, device tree, USB driver, supervisor and apps move together.
  Leave power connected through the boot checks. Rejoin the hotspot to see
  which OS and slot are running. U-Boot allows two attempts before fallback.
- Images with a separate development key also offer
  [**Test a development build**](docs/DEVELOPMENT_UPDATES.md). Paste the
  code for a signed PR build and return to stable offline or by rebooting.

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

**Use a computer as the head unit.** Run `./scripts/dev head-unit` for a
local H.264 demo, or connect a provisioned Tarmac board by USB and run
`./scripts/dev head-unit --usb /path/to/test-cert.pem`. Open the printed
URL in a browser with H.264 WebCodecs support. In USB mode you can tap
**Open CarPlay** and pair an iPhone with the board to see its projection
without a car. This experimental [bench setup](docs/DEVELOPMENT.md#browser-head-unit)
supports video and touch. The demo stops at the pairing screen.

Use `./scripts/dev test` for host tests or `./scripts/dev screenshots`
to render PNGs under `local/dev/screenshots/`. These commands work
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
