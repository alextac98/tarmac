# Architecture

Tarmac OS starts a native supervisor and four applications on a Raspberry
Pi Zero 2 W. It retains the CarFluxoid USB driver, Android Auto transport,
patched CatPlay protocols and their existing Unix sockets. The four apps
are updated as a unit. Each read-only OS slot has its own kernel,
device tree, supervisor, recovery page and factory application set.

---

## Components

### 1. Kernel USB Gadget (`bridge-aa/kernel/aa_bulk.c`)
- Registers a USB High-Speed composite gadget (`18d1:2d00`, AOA transport profile 2) on the Raspberry Pi Zero 2 W’s DWC2 peripheral controller (`dtoverlay=dwc2,dr_mode=peripheral`).
- The optional [Subaru profile](IMPREZA.md#opt-in-profile) starts in MTP discovery mode with no storage exposed. The head unit's accessory start request triggers re-enumeration in accessory mode.
- Prequeues 8×4 KiB bulk OUT requests into a 128 KiB kernel FIFO so head-unit transfers never stall while userspace handles TLS/video/audio.
- Tracks per-open USB connection generations so USB resets wake blocked readers cleanly with `-ENODEV`.

### 2. Android Auto Transport (`bridge-aa/src/aa_phone.c`)
- Waits for `usb_online=1`, opens `/dev/aa_bulk`, starts a realtime `SCHED_FIFO` reader thread, and negotiates AA v1.7 + TLS 1.2 (MbedTLS).
- Parses the head unit’s `ServiceDiscoveryResponse` and opens all supported channels:

| AA Channel (Uconnect VP2) | Service | Direction | Purpose |
| :---: | :--- | :---: | :--- |
| `ch=0` | Control | Bi-dir | Version, TLS, Ping/Pong, Audio Focus, Voice Session (`0x11`), ByeBye |
| `ch=1` | VideoSink | Pi → HU | H.264 Annex-B video (`MEDIA_CODEC_CONFIG` + POC type-2 slice rewrite) |
| `ch=2` | InputSource | HU → Pi | Touchscreen & unpacked proto2 steering-wheel/rotary key bindings |
| `ch=3` | MediaSource (Mic) | HU → Pi | 16 kHz mono PCM16 car microphone capture |
| `ch=4` | MediaAudioSink | Pi → HU | 48 kHz stereo PCM16 main audio (`window=4096`, pre-roll + focus FSM) |
| `ch=5` | GuidanceAudioSink | Pi → HU | 16 kHz mono PCM16 navigation/Siri prompts (`GAIN_TRANSIENT_MAY_DUCK`) |
| `ch=7` | SensorSource | HU → Pi | `NIGHT_MODE` (`10`), `LOCATION` (`1`), `SPEED` (`3`) |
| `ch=9` | Bluetooth | HU → Pi | Head unit Bluetooth MAC extracted from SDR (`video.sock.btmac`) |
| `ch=11` | MediaPlaybackStatus | Pi → HU | Playback state (`0x8001`) and NowPlaying track metadata (`0x8003`) |
| If offered | PhoneStatus | Bi-dir | Foreground call state (`0x8001`) and cluster phone button (`0x8002`) |

### 3. Wireless CarPlay Receiver (`bridge-aa/carplay-rx/`)
- Built on the pinned `catplay/` stack with `patches/catplay.patch` (4-worker Tokio runtime, RTP reorder recovery, non-blocking iAP2 flush, isolated iAP2 error handling).
- **`main.rs`**: AirPlay/CarPlay RTSP session, video passthrough to `video.sock`, main & guidance (`AltAudio`, 3:1 48 kHz stereo → 16 kHz mono decimation) audio sinks, HID touch/media/telephony/rotary/Siri forwarding, OEM icon + safe-area viewport negotiation.
- **`gps_iap2.rs`**: iAP2-over-AirPlay session (`GpsIap2Session` + `GpsHub`) converting car GPS & speed into NMEA 0183 (`$GPGGA`, `$GPRMC`, `$PASCD`), syncing UTC clock from `DeviceTimeUpdate`, and subscribing to `NowPlayingUpdate`.
- [Call controls](../bridge-aa/carplay-rx/src/calls.rs) use iAP2 call
  status and a per-call identifier held in memory. A waiting call takes
  priority over an active call. The local input report `0x21 0x80` denotes
  a shared TEL or headset button. By default it toggles media playback
  when iAP2 or CarPlay reports an idle phone. A call reported by either
  source, an open telephony stream, a pending disconnect or an unknown
  iAP2 status blocks the shortcut. Settings stores this preference in
  `phone-play-pause.txt` so older releases can still parse `options.txt`
  after rollback. The receiver releases the same HID device even if a
  call arrives mid-press.
  Cluster call actions use `0x21 0x81` and always stay on the phone path.
  For shared phone actions the receiver sends HID Drop for an active or
  outgoing call and Hook Switch otherwise. Dedicated keys carry their HID
  indices directly. The receiver sends only the foreground state to
  `video.sock.control` as `0x32` followed by clear (0),
  active (1), held (2) or incoming (4). The bridge accepts the cluster
  CALL action only with a call present and never forwards caller details.
  In diagnostic mode the bridge excludes the phone channel from frame
  captures. It disables raw USB capture when a live receiver is configured
  because the USB reader cannot identify individual channels.
- [Microphone capture](../bridge-aa/carplay-rx/src/microphone.rs) feeds CarPlay’s `AudioRecorderControl` only when CarPlay opens recording. The microphone and mono call playback share a [windowed sinc resampler](../bridge-aa/carplay-rx/src/voice.rs). Matching rates pass through unchanged.
- [Session admission](../bridge-aa/carplay-rx/src/maintenance.rs) withdraws
  the idle marker before accepting a session. The supervisor can check the
  current radio PID and block new sessions while parked.
- Invitations and projection sessions wait for `aa-phone` to publish the
  selected canvas, total margins and advertised input grid atomically in
  `video.sock.display`. The USB listener starts earlier. The receiver,
  dashboard and settings use the [same geometry parser](../bridge-aa/carplay-rx/config/src/display.rs).
  Older four-field snapshots have no input grid.
- Automatic touch uses the visible rectangle. The bridge adds half the
  total horizontal and vertical margins once to map into the full canvas.
  A saved calibration for the negotiated geometry takes precedence.
- Android Auto sensor 10 supplies a day/night flag. The bridge publishes
  each change atomically before notifying the receiver. The receiver
  includes the initial choice in `/info` and sends changes only after
  the first video frame. A one-second check catches samples that arrived
  during setup and changes to the owner's theme selection. Unknown readings
  leave the phone's choice alone.

### 4. Projected dashboard

[The Slint dashboard](../dashboard-ui/src/lib.rs) renders to a software
framebuffer and uses FFmpeg to produce aligned menu and waiting H.264
frames. It receives touch reports at `/run/carfluxoid-ui/input.sock` and
handles the projection timer. Maintenance suppresses manual and automatic
starts and supplies a status line. See [display regression tests](IMPREZA.md).
The menu and pairing screen share the selected theme. By default both
follow the radio in Automatic and use dark colors while waiting for a reading.
The **Sunset to sunrise** switch lives in `dashboard-solar.txt` so older
releases can still read `options.txt` after rollback. When enabled, the
[dashboard and diagnostics](../bridge-aa/carplay-rx/config/src/lighting.rs)
calculate solar altitude offline using the vehicle's coordinates and UTC.
The bridge clears `video.sock.gps.json` at session start. Its `ts` records
the Pi's write time and optional `gps_utc` carries the radio's Unix time in
seconds. GPS time advances by the age of the fix, including time spent
receiving the same timestamp (`gps_age_s`). Without a radio timestamp,
the calculation relies on the Pi clock. The date range check cannot
detect a plausible but unsynchronized clock, which can give the wrong colors.
A missing or invalid fix, an unusable clock or a fix older than five
minutes restores the regular theme until
the next valid sample. The receiver continues to use `theme` and the radio
reading for CarPlay.
The rail opens CarPlay from any dashboard page. The CarPlay app opens the
dashboard through RequestUI. Existing custom labels and artwork are kept.
The default app is Tarmac. For Android Auto the bridge sets both the label
and device name during service discovery. A radio may cache its own label.

The dashboard checks the connection flag in `obd.json` because GPS can
update that file without an OBD adapter. Disconnecting closes Performance
and cancels any pending trouble-code confirmation. CPU temperature appears
in Celsius under System. The Python dashboard in the Pi OS tooling is a
legacy fallback.

### 5. Settings and diagnostics

[The settings service](../bridge-aa/carplay-rx/settings/src/web.rs) listens on
`127.0.0.1:80` and serves options, logos, diagnostics, logs and OBD controls.
[Shared configuration](../bridge-aa/carplay-rx/config/src/lib.rs) keeps
validation and projection settings consistent. The [HTTPS supervisor](../supervisor/src/https.rs)
allows hotspot clients to open settings, read or write the app name, logo
and options, reset those preferences, use display controls and read
`/api/display`, `/api/media` and `/api/calibration`. The display summary omits
GPS and Bluetooth identifiers. Full `/diag`, logs, trips, OBD and maintenance
require a [trusted browser or recovery session](MAINTENANCE.md#radio-and-access-controls).
Local dashboard calls stay on loopback.

A [settings worker](../bridge-aa/carplay-rx/settings/src/web/connection.rs)
reads USB counters, service starts and selected fields from recent traces.
It atomically replaces `/data/connection-history.json` on the appliance,
keeping one summary per kernel boot, up to four boots and 96 KiB total.
It samples every five seconds. After two minutes it writes changes at most
once per 15 seconds. Traffic counter changes alone trigger a save at most
once per five minutes. `GET /logs?which=connection` samples again on demand
and includes up to three older boots. Raw logs remain separate. No automatic
upload occurs.

During phone video the AA sender publishes a two-second sample atomically
at `/run/carfluxoid/video.sock.rate`. Leaving projection clears the sample.
The `GET /api/media` endpoint also expires samples older
than five seconds. The Diagnostics tab polls only while visible. Measuring
the encoded stream avoids adding an overlay or re-encoding the phone video.

The receiver sends the primary input format to `video.sock.control` at
stream setup, before opening a recorder. Byte 0 is 0x33 for CarPlay
MainAudio Telephony and 0x31 for other primary streams. Byte 1 identifies
other (0), PCM (1), AAC-LC (2) or Opus (3). Byte 2 holds the channel
count and bytes 3–6 hold the sample rate as a big-endian unsigned integer.
Call and media samples use separate queues. At a switch the bridge drops
only the outgoing queue, so a blocked radio cannot carry music into a
call or cause the first queued speech to be discarded. When the call
player closes, a single 0x34 byte stops capture and restores media mode
even if no new stream opens. A screen-only disconnect leaves an active
call running. Without a video connection, the bridge checks the session
input socket once a second so a receiver crash still stops the microphone.
The bridge ignores acknowledgments that identify an older audio session.

Radios with a separate guidance channel can still play navigation prompts
during calls. On radios that share the media channel, the receiver skips
these prompts during a call to prevent delayed directions after hangup.

The optional `pcm_music` setting removes MainHighAudio Media from the
CarPlay formats and latency lists while keeping MainAudio Media at 48 kHz
stereo PCM. The radio link carries decoded PCM16 either way.

By default CarPlay can use mono Opus at 16 or 24 kHz or mono PCM16 at
16, 24 or 32 kHz for calls. The `pcm_calls` setting restricts both
MainAudio Telephony format masks to PCM on the next connection. It leaves
Siri, guidance, music and standalone AirPlay formats unchanged. Settings
stores it in `pcm-calls.txt` so older releases can still read the strict
`options.txt` after a rollback.

Calls use the 48 kHz stereo Android Auto media sink. The bridge caps the
Pi's 450 ms startup buffer at 40 ms for telephony and requests focus
during the wait. A delayed grant can still cut off early audio. The
receiver asks Opus to conceal gaps of up to 50 ms using the missing
sample count. Longer gaps go through the normal bounded silence path.

For calls, the bridge first opens the microphone with noise and echo
cancellation requested. Skipping the assistant notification may help the
radio keep its volume control on the active media stream. If the radio
rejects the request or sends no valid PCM within 400 ms, the bridge tries
the voice session required by Uconnect VP2. That sequence stops playback
before sending voice START. If the direct request is rejected or the
radio stops capture, the bridge retries the open once in voice mode.
Silent PCM counts as valid input so muting cannot switch volume modes.
Siri uses the voice session immediately. Only sessions that sent START
send voice END. The radio decides how to apply cancellation and volume.

Some radios forward only volume key presses. The receiver sends a release
before repeating the same volume key, even if the next press arrives
within the 50 ms automatic release interval. Radios that handle the knob
locally send no key events for the bridge to forward.

The settings endpoint `POST /api/projection` forwards
session controls as a single byte to the bridge control
socket for `restart-video` (11), `touch-auto` (12), `touch-grid` (13) or
`touch-video` (14). For `touch-visible:<pixels>`, it sends byte 15 followed
by a horizontal adjustment from −100 to +100 encoded with a bias of 100.
This adjustment applies on top of the radio's left margin.

The same endpoint accepts `calibrate-start` (16), `calibrate-cancel` (17)
and `calibrate-clear` (18). The separate `refresh-picture` (19) command
requests a new phone keyframe without resetting playback. A 202 confirms
local delivery. The phone polls
`GET /api/calibration` for progress, display dimensions and whether a
mapping is saved. The dashboard renders one requested target at a time.
The bridge consumes calibration touches locally and drains incoming video
until the underlying screen can resume. It stores the fitted endpoints in
`/data/settings/touch-v1-<canvas>-<margins>-<input>.txt` by atomic rename.
Only the calibration state and mapping mode enter the connection report.
The [parked test](IMPREZA.md#parked-test) covers loading and clearing a fit.

### 6. Boot selection and maintenance

The [Pi boot script](../os/board/rpi02w/boot.cmd) selects a complete OS
slot using redundant U-Boot state. [RAUC integration](../supervisor/src/os.rs)
verifies a board-specific bundle, installs it in the inactive slot and checks
the written bytes before requesting a trial. The new supervisor confirms
the boot only after local health checks. [OS updates](OS_UPDATES.md) describes
the bounded retry and fallback behavior.

[Boot scripts](../os/common/rootfs-overlay/etc/init.d/) mount the
writable data partition and verify the committed generation before USB
discovery. All four application launchers resolve `/run/tarmac/current`.
The [supervisor](../supervisor/src/main.rs) serves owner HTTPS and the
recovery page on `172.31.0.2:443`. The [hotspot script](../os/common/rootfs-overlay/etc/init.d/S30wifi)
starts Avahi after assigning the hotspot address and stops it before the
radio joins a maintenance network. Avahi publishes the IPv4 address as
`tarmac.local` even when the wireless CarPlay receiver is unprovisioned.
The supervisor owns the network transition, the
[signed registry client](../update-registry/src/lib.rs), trial and rollback.
See [remote updates](REMOTE_UPDATES.md) for the transaction and trust model.

---

## IPC Socket Map (`/run/carfluxoid/`)

| Path | Type | Producer → Consumer | Payload |
| :--- | :---: | :--- | :--- |
| `video.sock` | `SOCK_STREAM` | `catplay-aa-rx` → `aa-phone` | `[u32 len][u64 pts_us][Annex-B H.264]` |
| `video.sock.audio` | `SOCK_DGRAM` | `catplay-aa-rx` → `aa-phone` | 48 kHz stereo PCM16 media blocks |
| `video.sock.call` | `SOCK_DGRAM` | `catplay-aa-rx` → `aa-phone` | 48 kHz stereo PCM16 call blocks |
| `video.sock.guidance` | `SOCK_DGRAM` | `catplay-aa-rx` → `aa-phone` | 16 kHz mono PCM16 guidance blocks |
| `video.sock.mic` | `SOCK_DGRAM` | `aa-phone` → `catplay-aa-rx` | `[u32 rate][mono PCM16]` |
| `video.sock.touch` | `SOCK_DGRAM` | `aa-phone` → `catplay-aa-rx` | Touch (`0/1`), keyframe (`0x10`), HID (`0x20..0x25`), Night (`0x26`), GPS (`0x27`), Speed (`0x28`) |
| `video.sock.control` | `SOCK_DGRAM` | `catplay-aa-rx` / `tarmac-dashboard` / `tarmac-settings` → `aa-phone` | Shell, mic and alert events (`1..10`), display recovery (`11..15`), calibration (`16..18`), NowPlaying metadata (`0x30`), primary audio format (`0x31`, `0x33`), call teardown (`0x34`) |
| `video.sock.display` | File | `aa-phone` → receiver, dashboard, settings | `width height margin_w margin_h touch_w touch_h`, with `0 0` for an unknown grid |
| `video.sock.calibration` | File | `aa-phone` → `tarmac-settings` | `state saved` with a 0 or 1 flag |
| `/run/carfluxoid-ui/input.sock` | `SOCK_DGRAM` | `aa-phone` → `tarmac-dashboard` | Five-byte touch or `0xc0`, step (1–3), then canvas width, height and target X, Y as little-endian u16 values |
| `video.sock.{night,btmac,gps,guidance.fmt}` | Files | `aa-phone` → `catplay-aa-rx` / `tarmac-dashboard` | Negotiated head-unit state |
| `session.log`, `session.log.old` | Files | `aa-phone` | Rolling AA protocol trace in RAM |
| `video.sock.{ready,idle}` | Files | `catplay-aa-rx` → supervisor | PID of a ready or idle receiver |
