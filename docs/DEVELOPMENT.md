# Tarmac development

Use a Linux checkout of Tarmac. All commands below run from its root.
The local checks and demos work without hardware or projection credentials.
Only the optional [head unit USB mode](#browser-head-unit) uses a real board.

| Command | T3 action | What runs |
| --- | --- | --- |
| `./scripts/dev doctor` | Check dependencies | Linux headers, PTY, compilers, FFmpeg/libx264, Docker/Buildx and a disposable patch check |
| `./scripts/dev preview` | Dashboard preview | Interactive Slint dashboard in the browser with temporary settings and optional OBD data |
| `./scripts/dev head-unit` | Terminal | H.264 video and touch through the Android Auto bridge, with a simulated USB link |
| `./scripts/dev test` | Host tests | Dashboard and preview, supervisor, registry, maintenance helpers, C protocol suite, MTP and Android Auto TLS over PTYs |
| `./scripts/dev updates` | Terminal | Locked Rust supervisor and registry tests with disposable signatures |
| `./scripts/dev rehearsal` | Terminal | Isolated HTTPS owner session, simulated registry, signed install, failed startup, supervisor restart and offline boot |
| `./scripts/dev screenshots` | Dashboard screenshots | Software rendering to `local/dev/screenshots/` without X11, Wayland or a GPU |
| `./scripts/dev receiver` | Receiver + HTTP tests | Native-architecture Docker build, Rust receiver tests, isolated HTTP and OEM icon integration |
| **`./scripts/dev all`** | **All local checks** | Host tests, screenshots, receiver and update rehearsal in sequence |

T3 Code actions are manual project settings. If a new project has no actions,
run the commands in its terminal or add the ones you use from the table.
Run them in the worktree containing your edits. [AGENTS.md](../AGENTS.md)
lists the checks to start with for each part of Tarmac.

## Browser head unit

Use a Linux computer in place of the car radio. The computer acts as an
Android Auto head unit. It offers a display, receives the same H.264 video
the radio would receive and forwards the video over a local WebSocket.
The browser decodes it with WebCodecs and sends presses, drags, releases
and the day/night signal back through the bridge. The board still handles
Bluetooth, Wi-Fi and CarPlay with your iPhone. No firmware change or
network connection between the computer and board is needed.

### Try it without hardware

Run `./scripts/dev head-unit` and open the printed loopback URL in a
Chromium browser with H.264 support. The first run needs internet, the
[host build tools](#first-run) and Python with `venv` and pip. It installs
the pinned WebSocket and USB packages under `local/dev/head-unit/`.
Use `PORT=0 ./scripts/dev head-unit` for an available port.

The demo runs the C bridge and Slint dashboard on the computer with a
temporary certificate, settings directory and pseudo-terminal. Try
**Settings**, change **Night** to **Day**, then tap **Open CarPlay** and
**Back to menu**. The demo cannot pair a phone. **Disconnect** discards
the session and lets you pick another display. For the 11.6-inch Subaru,
choose **994 × 1080** to see the centered crop of a 1920 × 1080 frame.
Use **Full screen** to hide the controls and Esc to return.

### Connect a board and iPhone

1. On the bench, use a [provisioned board](SD_CARDS.md#enable-projection).
   The board needs its Android Auto certificate and key for dashboard
   video, plus its CarPlay identity for the iPhone. Keep a copy of the
   **public** Android Auto certificate on the computer. The web server
   never needs any private key from the board.
2. Connect the board’s USB data port to the Linux computer with a data
   cable. Install libusb 1.0 and give your user access to the Tarmac USB
   device. The default accessory ID is `18d1:2d00`. The Subaru profile
   starts at `18d1:4ee1` and needs access to both IDs. The server checks
   the Tarmac descriptors before requesting accessory mode. These IDs
   are shared with Android phones, so scope any USB permissions to Tarmac.
3. Run `./scripts/dev head-unit --usb /path/to/test-cert.pem`. This mode
   only needs Python, the two Python packages installed by the command
   and libusb. Open the complete URL from the terminal, select a radio
   and click **Connect over USB**. One tab can control the device at a time.
4. Tap **Open CarPlay**. On the iPhone enable Bluetooth and Wi-Fi, select
   Tarmac in Bluetooth settings and allow CarPlay. Tap the Tarmac app in
   CarPlay to return to the dashboard. Disconnect before changing layouts.
   If the server exits unexpectedly and the board stops responding,
   reconnect the data cable and try again.
   Stop the server with Ctrl+C when finished.

Keep the USB URL private. Its fragment contains a random access token valid
for this server run. The server binds to loopback, checks the browser origin
and keeps video in memory. The real display can show notifications and
trust codes. Touches can change the phone and saved board settings. USB
mode reports the visible pixel dimensions as its touch grid. For example,
the Subaru browser uses 994 × 1080 so it won't load the physical radio's
800 × 450 calibration or layout profile. A radio with the same frame,
crop and touch grid as the browser will share those settings. Avoid
calibrating touch in the browser.

This is an experimental video and touch bench. There is no audio,
microphone or vehicle telemetry channel. The host suite checks encrypted
video handoff and phone touch reports on a simulated link. After building
the demo, run `local/dev/head-unit/bin/python tests/head_unit.py -v` for
WebSocket and simulated USB discovery checks. USB enumeration on the board,
wireless pairing, physical radio behavior and [parked checks](IMPREZA.md#parked-test)
still need hardware.

## Interactive dashboard

Use T3 Code's **Browser** panel for the Linux dashboard. The **Device**
panel runs Android and iOS apps. The preview needs Python 3, Cargo, Rust
and a C linker. You can skip Docker, CatPlay and `./scripts/dev doctor`
for this workflow.

1. Run **Dashboard preview** in the active worktree. If the action is
   missing, run `./scripts/dev preview` in the terminal and open the URL it
   prints. To save it as a T3 Code action, use that command, set the preview
   URL to [http://127.0.0.1:8089/](http://127.0.0.1:8089/) and enable
   automatic opening of the preview.
2. Wait for the first page load to build the dashboard. The toolbar is HTML.
   The touchscreen below it is one canvas. Click directly on its controls
   to exercise the Slint renderer and touch handler. In Settings, use the
   wheel, drag the list or tap the arrows to scroll.
3. After Rust, Slint or browser changes, reload the tab or click **Restart**.
   This resets temporary dashboard settings and keeps saved display choices.
   After changing the Python server, restart the command too. Stop a terminal
   preview with Ctrl+C.

**Sharing a worktree or testing another branch?** Each server supports one
active dashboard. Opening a second tab on the same URL ends the first session.
Use `PORT=0 ./scripts/dev preview` for an independent session and open the
printed URL in Browser. This also works when port 8089 is busy. Use a fixed
port such as `PORT=8091` to reuse the same saved displays between runs.
If you forward the port, open it through `localhost`, `127.0.0.1` or
`[::1]`. The browser-facing port can differ from the server's port.

### Browser smoke test

Use a fresh port if you want to leave existing radio overrides untouched.
Run the steps that exercise your change.

1. In **Car / radio**, search for `2024 Subaru`. Expect one STARLINK 11.6″
   result shared by several models. Select it. Under **Resolution**, choose
   **Radio default** then **Apply**. The footer should show a 1920 × 1080
   frame with 994 × 1080 visible. **Settings → Device** should also show
   the radio’s measured 800 × 450 touch grid. Return to Home.
2. Open **Settings → Phone** and edit
   **Hotspot name** with the on-screen keyboard.
   Tap **Save**. Check that the new name appears and that clicking the
   dashboard doesn't highlight the whole frame.
3. In **Resolution**, paste `1024x600` into **Frame width** and click
   **Apply**. The Phone section should stay open with 1024 × 600 visible.
   Select the same radio through `2024 Outback`. It should keep that size.
4. Click **Restart**. Reopen Phone and check that the hotspot name
   reset while the size persisted. Under **Resolution**, restore
   **Radio default** and click **Apply**. Tap
   **Open CarPlay** and then **Back to menu**. Check that you return home even
   with the cropped frame.
5. Enable **OBD demo**. Check that Home replaces **Display** with **Gauges**.
   Open it and watch the needles, estimated gear, G-force and throttle.
   Open **Records**, go back to Home and tap **Gauges** again. Expect the
   live dials. Disable the demo. Check that Home returns with **Display**.
   Repeat from **This trip → Vehicle gauges** and expect to return to
   **This trip** when you switch off the demo.
6. Under **Settings → CarPlay**, enable **Remember this screen**. Choose
   **Sidebar & control size → Right** and **125%**. Go back, open
   **Display**, scroll to **Screen edges** and
   raise the top edge by 1 px. Switch to a different display size. Check
   that the previous choices return when you switch back.
7. Change frame rate under **Display**. Scroll to **CarPlay app** in
   **CarPlay**. Drag across a switch and verify it stays unchanged. Open
   **Touch**, test the three calibration targets, then choose **Manual mapping →
   Visible area**. Change the offset and tap **Test mapping**. Leave it
   alone for 15 seconds, then check that the old selection returns. The
   demo simulates these choices without remapping input or saving a fit.
8. In **Device**, check **Visible display** for the current geometry,
   touch settings and layout. Scroll down to **Maintenance Wi-Fi**.
   Choose a demo network. Try a short sample password, then enter eight
   or more characters including a symbol. Check that the password stays
   masked. Tap **Test & save**. Verify that the confirmation for forgetting
   the network names the saved network.
   The demo simulates a successful test and keeps only the selected network
   name and status in memory. Try **Enter manually** too. **Reset settings** clears this display's saved layout
   and CarPlay preferences while preserving network settings.

To have an agent run a specific check in T3 Code, name the panel and the
interaction in your request. For example, “Use the T3 Browser in a separate
preview session. Test CarPlay and Back to menu at 1024 × 600 and on the
cropped STARLINK display. Report the visible sizes and where each tap lands.”

### Choose a display

Open **Car / radio** and search for a model, model year or radio. A radio
appears once even if it matches several cars. For example, `2024 Outback`
and `2024 Impreza` both find the 11.6-inch Subaru STARLINK layout. If a year
and model have several equipment options, choose the radio fitted to the car.

The preview starts with a generic 1280 × 720 frame. **Sample** means that
the catalog has no measured Android Auto layout for this family. Verify the
frame and margins on the actual radio before relying on a match.

- **Resolution** opens the current layout. Choose a starting layout or
  edit the frame width (320–3840) and height (240–2160). Paste a size like
  `1024x600` in either frame field to use that exact visible area.
- For a cropped display, enter the **total** hidden pixels across each
  pair of edges. For example, 1920 × 1080 with 926 horizontal and 0 vertical
  pixels hidden leaves 994 × 1080 visible. Taps include the offset to the
  full frame. **Clear margins** uses the entire frame.
- **Apply** keeps the current dashboard page. The browser remembers the
  chosen layout per radio, across vehicles and reloads. **Radio default**
  followed by **Apply** clears that override.
- For an unlisted radio, choose **New custom display**. Check **Save as
  a radio in this browser** and enter one name plus any comma-separated car
  names. Reopen **Resolution** to update or remove it. Saved displays are
  local to the browser profile and origin, including the port. A different
  port has its own library. Reload resets the app's temporary settings.
- Switch **Night** and **Day** with the dashboard theme set to **Auto**.
  Enable **OBD demo** and open **Gauges** on Home for readings and diagnostics.
  The simulator lets you inspect parked controls even while its speed changes.
  **CarPlay** opens the waiting screen. Tap **Back to menu** to return.

The server listens on loopback. It runs the dashboard's software renderer
and touch handler in dry-run mode with temporary demo settings. Search terms
and vehicle names stay in the browser. The Wi-Fi QR code contains sample text.
Phone pairing, USB, projection video, audio and physical touch calibration
still require hardware.

### Add a shared radio

The [preview catalog](../tooling/radios.json) is offline and independent of
the Pi's USB selector. Add a car to the existing radio's `cars` list as
`["Make Model Trim", firstYear, lastYear]` or `["Make Model"]` if years
are unknown. The same vehicle can appear under multiple radios. Include
year or trim information when a model changes equipment.

Give a new radio a stable `id`, a display `name` and a `cars` list. Add
`modes` only for known layouts, default first. Each mode follows the four
fields of `video.sock.display` in order, frame width, frame height, total
horizontal margin and total vertical margin. If the radio reports a touch
grid for its default mode, include `defaultTouchGrid` as [width, height].
Other modes show “Not reported”. Use `note` to name the source.
If a radio revision reports different margins at the same frame size,
give it a separate entry. Identical pixel dimensions alone do not establish
that two radios are the same. Without modes the editor offers the shared
full-frame samples. Run `node --test tests/dashboard_displays.mjs` with
Node 18+ for catalog checks. The host suite includes them when available.

**Scope of the built-in examples**

- [Impreza RS observations](IMPREZA.md#earlier-upstream-test) supply the
  1080p and 480p Subaru margins. U.S. 2024 press kits list STARLINK 11.6-inch
  Multimedia Plus equipment for the [Impreza](https://media.subaru.com/newsrelease.do?id=1996&mid=138),
  [Crosstrek](https://media.subaru.com/newsrelease.do?id=2051&mid=156),
  [Ascent](https://media.subaru.com/newsrelease.do?id=2067&mid=260),
  [Outback](https://media.subaru.com/newsrelease.do?id=2159&mid=147) and
  [WRX](https://media.subaru.com/newsrelease.do?id=2230&mid=173).
  Only the Impreza RS has a measurement here.
- The Fiat Tipo Uconnect VP2 layout uses the existing
  [simulator](../scripts/obd-sim.py) with 32 total hidden rows.
- The U.S. [Hyundai](https://update.hyundai.com/US/EN/updateNoticeView/software-version),
  [Kia](https://update.kia.com/US/EN/updateNoticeView/software-version) and
  [Genesis](https://update.genesis.com/US/EN/updateNoticeView/software-version)
  software lists supply model-year examples by software family through
  2026. These entries use sample frames. A family match does not establish
  an identical physical unit, wired Android Auto support or vehicle testing.

## Focused dashboard tests

The two preview tests run independently of a live Browser tab. Run either
from the repository root.

| Command | What it checks |
| --- | --- |
| `node --test tests/dashboard_displays.mjs` | Model, trim and year search, shared radios, saved displays across tabs and margin calculations (Node 18+) |
| `python3 tests/dashboard_preview.py` | A private loopback server and real Slint worker, including taps, page changes, PNG dimensions and temporary settings |

Both run in [CI](../.github/workflows/ci.yml). The **Host tests** action
runs the Python check and adds the Node checks when Node 18+ is installed.
Python unittest discovery alone misses both. To reuse the preview's Cargo
cache for just the Slint tests, run
`CARGO_TARGET_DIR="$PWD/local/dev/target" CARGO_PROFILE_DEV_DEBUG=0 python3 tests/dashboard_preview.py`.

Neither test drives the HTML toolbar. Use the
[browser smoke test](#browser-smoke-test) for the picker, focus and saved
overrides. For a visual review, run **Dashboard screenshots** and inspect
the affected PNGs in `local/dev/screenshots/`. The command renders images
without comparing them to a baseline.

### Phone settings interactions

With Playwright and its Chromium browser available, run
`node --test tests/phone_settings.cjs`. This optional check loads the
production page and stylesheet against simulated responses. It covers
narrow screens, conflicting edits, trust expiry, recovery commands, radio
names, trip links, a local parking download, the development build code
and offline return controls. The receiver tests and
update rehearsal exercise the actual services separately.

To keep browser test packages outside tracked files, install them locally.

```sh
npm install --prefix local/dev/phone playwright
local/dev/phone/node_modules/.bin/playwright install chromium
NODE_PATH="$PWD/local/dev/phone/node_modules" node --test tests/phone_settings.cjs
```

## First run

The host loop needs Bash, Linux userspace headers, a C compiler and linker,
GNU Make, pkg-config, OpenSSL 3 and its development headers, Python 3.12+ (or 3.11 with the tarfile data filter), Cargo and Rust.
Fedora x86_64 with GCC 15 and Rust 1.98.1 is the reference host. Use FFmpeg
with libx264 for video encoding. The receiver needs Git, GNU tar, Docker Engine
and Buildx with a local daemon. D-Bus, Opus and OpenSSL development packages
for it live inside the image.

For the full local suite, initialize the recorded CatPlay revision before
the receiver check. Host tests and screenshots also work without the submodule.

```sh
git submodule update --init -- catplay
./scripts/dev doctor
./scripts/dev all
```

Initial downloads include public Cargo dependencies, the Mbed TLS source,
the pinned Rust image and Debian snapshot packages. The protocol harness reads
only the Mbed TLS entry of `tooling/sources.lock.json`, verifies SHA-256 before
unpacking, and reuses the extracted source. All Cargo lockfiles are enforced.
Use `JOBS=2 ./scripts/dev all` to reduce memory pressure (default 4).
Run one command at a time per worktree. Allow at least 6 GB of disk space for build caches. A quota-limited tmpfs can fill during the receiver build.

## Isolation and limitations

- C binaries, per-target warning logs, Mbed TLS, the native Cargo target and
  receiver cache and rehearsal inputs are under ignored `local/dev/`. Normal host Cargo registry and
  Docker caches are also used. Preserve unrelated files under `local/`.
- The [Android Auto handshake test](../bridge-aa/tests/test_aa_tls.py) uses
  a disposable RSA pair by default. It checks failure without the certificate,
  TLS 1.2, encrypted service discovery and the video channel request. To test
  a prepared boot folder after building the host bridge, run
  `AA_PHONE_TEST_COMMAND=local/dev/aa-phone AA_TEST_TLS_DIR=local/provision/boot python3 bridge-aa/tests/test_aa_tls.py -v`.
  This simulates the display on a pseudo-terminal. Physical USB discovery
  and the car's certificate acceptance still require a parked test.
- Receiver inputs come from selected source paths, the gitlink at HEAD and
  `patches/catplay.patch`. The script archives that commit, applies the patch in
  a temporary directory and removes it on exit. Edits inside the CatPlay working
  tree are intentionally excluded. The image build receives only the Dockerfile.
- Cargo fetch runs before the isolated build. Compile and test run with frozen
  dependencies, a read-only source mount, the invoking UID/GID, no capabilities,
  no external network and no published ports. HTTP requests stay on container
  loopback. Upstream C and CatPlay warnings remain visible in compiler logs.
- The [update rehearsal](../scripts/dev-update-rehearsal.sh) runs a fresh
  Linux Docker container with no external network or writable host mounts.
  It has permission to set the hotspot address on its own loopback and
  change user IDs for downloader and self-test processes. A clock stub
  avoids changing host time. The real supervisor and settings service use
  disposable credentials, simulated radio and OCI replies, and small test
  executables for the other three apps. See [the integration test](../tests/update_rehearsal.py).
- These checks build host binaries. They do not build the Pi ARM64 release,
  kernel module or Buildroot image, sign a real release, exercise a USB device,
  establish a CarPlay session or test a radio. Keep release and device work separate.

## Provenance

This fork starts from Aymène's [CarFluxoid](https://github.com/aymene69/CarFluxoid)
v1.4.3 (`9bab5c3df993d38d2e7b815db963b9ebb29cc47e`). Keep the upstream
[GPLv3 license](../LICENSE), [bridge license](../bridge-aa/LICENSE) and
GPL-2.0 tags on the Linux module and AOA header. Upstream specifies GPL-3.0-or-later
for the main project. [CatPlay](https://github.com/catplay-labs/catplay) is a
separate submodule at `471b0114ad2344cca9cb1d775e318a6ab175547a`. Its assembly
includes Cryptogams and OpenSSL notices. No repository-wide CatPlay license
file was apparent at that pin. This repository references the upstream commit
and retains the original CarFluxoid patch. Verify redistribution rights for
CatPlay and other dependencies before distributing a combined build. See the
[license summary](../README.md#credits-and-licensing) for the four MIT-licensed
tools and the Inter font license.

## Compatibility

Tarmac tracks its own [version](../VERSION). The hotspot and Bluetooth names
default to `Tarmac`. Saved names take precedence. Android Auto discovery
and the USB and MTP manufacturer and product names also identify Tarmac.
The original device serial strings, local paths, service names and build
variables remain stable for compatibility. The [Tarmac OS guide](../os/README.md)
covers the Buildroot image, including the supervisor and signed update path.
The [ARM64 OS rehearsal](OS_UPDATES.md#rehearse-locally-before-publication)
uses a built image and a signed test bundle to exercise RAUC under QEMU.
The [Pi OS systemd guide](INSTALL.md) is for development only. The
[release guide](RELEASING.md) describes offline signing and stable promotion.

## Verification on Fedora x86_64

A local clone with no bench files passed the host suite and screenshot command
before submodule initialization. The full dependency check diagnosed the missing
gitlink checkout. After local initialization at the pin, the full suite passed
and Git reported a clean tree. Use disk-backed storage. A trial on Fedora's
quota-limited temporary filesystem ran out of space during the receiver build.

Host checks exercise the Python helpers, Rust dashboard, supervisor,
registry, ten C programs and two live MTP integrations. The receiver tests
cover radio admission, configuration, loopback HTTP and OEM icons.
The screenshot command renders all four seasonal backgrounds by day and
night, plus the background picker on wide and tall displays. The interactive
preview starts on December 17, so it opens in winter. The screenshots
also cover Impreza layouts, phone access, recovery, trip controls, gauges
and static waiting frames.
The Wi-Fi QR in the dry-run preview encodes sample text only.
The command also renders three static pairing frames without touch controls.
To update the USB fallback artwork, install Pillow and run the following
with the existing H.264 files in place. The encoder preserves their CarPlay
SPS and PPS and checks that each result decodes as two frames.

```sh
./scripts/dev screenshots
cp local/dev/screenshots/attente-*.png assets/waiting/
python3 scripts/encode-waiting-screens.py
```

The projected Slint dashboard and web controls use English. Visual readouts
use US units while sensor packets, stored telemetry, the simulator API and
the labeled acceleration intervals keep their original units. Raw device logs
and the legacy `description_fr` diagnostic field can still contain French.
The receiver also supplies `description_en`. The older Python dashboard is
a separate implementation covered by the original host tests.

See the [Impreza observations and profile](IMPREZA.md) and
[maintenance checks](MAINTENANCE.md) for validation boundaries.

## Update validation on Linux

See [testing a signed development build](DEVELOPMENT_UPDATES.md) for the
current app trial procedure, local checks and separate Pi validation.

The development build was checked on 2026-12-16. These results describe
that checkout and local test fixtures. No Tarmac release was published.

- `./scripts/dev all` passed, including the isolated HTTPS owner flow.
  Killing the supervisor during download stopped its worker. A failed
  application start or a second interruption during trial restored the
  committed version. The recovery page also worked with settings offline.
- A disposable x86-64 KVM guest used the production transaction and boot
  selector with two signed fixture generations, simulated service calls
  and a 256 MiB ext4 disk. All 31 interruption and disk-full cases selected
  a complete generation and preserved a settings marker. The full-disk
  trial kept booting the committed version with the record still pending.
- Docker cross-compilation produced the four ARM64 applications and
  supervisor. A Buildroot image with the Pi kernel and USB module was built
  and checked. In ARM64 user-mode emulation, the extracted root filesystem
  ran the app self-tests, USB wait path, settings health endpoint and both
  800 × 480 H.264 screens. In a disposable copy with a lab release key,
  the boot selector accepted the signed application and fell back to factory
  recovery after a binary was deliberately modified.
- Anonymous public GHCR reads and a local ORAS release rehearsal exercised
  registry transport and packaging separately. The hosted workflow, live
  Tarmac channel, hardware and [parked trials](MAINTENANCE.md#physical-validation-checklist)
  still need validation.
