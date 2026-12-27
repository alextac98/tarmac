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
| `ch=4` | MediaAudioSink | Pi → HU | 48 kHz stereo PCM16 main audio (`window=4096`, audio focus and timed media) |
| `ch=5` | GuidanceAudioSink | Pi → HU | 16 kHz mono PCM16 navigation/Siri prompts (`GAIN_TRANSIENT_MAY_DUCK`) |
| `ch=7` | SensorSource | HU → Pi | `NIGHT_MODE` (`10`), `LOCATION` (`1`), `SPEED` (`3`) |
| `ch=9` | Bluetooth | HU → Pi | Head unit Bluetooth MAC extracted from SDR (`video.sock.btmac`) |
| `ch=11` | MediaPlaybackStatus | Pi → HU | Playback state (`0x8001`) and NowPlaying track metadata (`0x8003`) |
| If offered | PhoneStatus | Bi-dir | Foreground call state (`0x8001`) and cluster phone button (`0x8002`) |

### 3. Wireless CarPlay Receiver (`bridge-aa/carplay-rx/`)
- Built on the pinned `catplay/` stack with `patches/catplay.patch` (4-worker Tokio runtime, RTP reorder recovery, non-blocking iAP2 flush, isolated iAP2 error handling).
- [Bluetooth setup](../bridge-aa/carplay-rx/src/bluetooth.rs) starts on
  provisioned devices after the hotspot and DHCP checks. BlueZ starts
  hidden, even after a power cut. The receiver registers its pairing agent
  and both iAP2 profiles before enabling discovery. It can accept a new
  pairing and answer the phone's Wi-Fi request without a USB display.
  Before display negotiation it also makes at most one five-second iAP2
  reconnect attempt to the last bonded and trusted phone. The ordinary
  projection reconnect loop, Bonjour invitations and video session admission
  still wait for the display. Maintenance suppresses discovery and reconnects.
- **`main.rs`**: AirPlay/CarPlay RTSP session, video passthrough to `video.sock`, main & guidance (`AltAudio`, 3:1 48 kHz stereo → 16 kHz mono decimation) audio sinks, HID touch/media/telephony/rotary/Siri forwarding, OEM icon + safe-area viewport negotiation.
- **`gps_iap2.rs`**: iAP2-over-AirPlay session (`GpsIap2Session` + `GpsHub`) converting car GPS & speed into NMEA 0183 (`$GPGGA`, `$GPRMC`, `$PASCD`), syncing UTC clock from `DeviceTimeUpdate`, and subscribing to `NowPlayingUpdate`.
- [Call controls](../bridge-aa/carplay-rx/src/calls.rs) use iAP2 call
  status and a per-call identifier held in memory. A waiting call takes
  priority over an active call. The local reports `0x21 0x80` (TEL or
  headset) and `0x21 0x01` (CALL) both represent the phone button.
  Between calls, a tap toggles playback by default. A long press requests
  the CarPlay Phone app with `requestUI` and `mobilephone:`. The bridge
  sends `0x21 0x82` for an explicit long press and `0x21 0x83` for its
  release. The receiver defers idle taps until release and uses a 600 ms
  threshold for long presses. Until it sees the first release, it treats
  a press with no further event after 1.5 seconds as a tap. Once a phone
  release arrives, the receiver waits for key-up between gestures. After
  five seconds of silence a fresh press can recover from a lost release.
  Hang-up and mute releases use `0x21 0x85` so they cannot finish a phone tap.
  A call reported by iAP2 or CarPlay, an open telephony stream, a pending
  disconnect or an unknown iAP2 status blocks both shortcuts.
  Settings stores the playback preference in
  `phone-play-pause.txt` so older releases can still parse `options.txt`
  after rollback. The receiver checks for an idle phone again before
  acting on a pending press.
  Cluster call actions use `0x21 0x81` and always stay on the phone path.
  The phone button sends HID Hook Switch while ringing. Taps while
  dialing or disconnecting do nothing. Only ENDCALL (`0x21 0x03`)
  sends HID Drop to decline or hang up.
  For a single active call, a tap requests `HoldStatusUpdate` over iAP2
  when the iPhone reports `HoldAvailable`. For a held call, a tap requests
  resume even if hold is unavailable. Both use the call UUID when supplied.
  The receiver waits for `CallStateUpdate` to confirm a change. It sends
  only the foreground state to `video.sock.control` as `0x32` followed
  by clear (0), active (1), held (2) or incoming (4). The bridge accepts
  the cluster CALL action only with a call present and never forwards
  caller details.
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

#### CarPlay media timing

The [media player](../bridge-aa/carplay-rx/src/pcm.rs) owns the playback
clock for MainAudio Media and MainHighAudio Media. It maps the first decoded
frame to the Pi's monotonic clock plus the stream latency from SETUP. It
converts cumulative RTP-derived positions to 48 kHz stereo frames, including
missing intervals. CatPlay's Start event permits playback on this timeline.
The receiver can request radio focus while waiting for Start.

The receiver counts queued frames. Memory is bounded by the negotiated
latency plus 500 ms and at most 512 blocks of up to 20 ms each. At startup
the target is 60 ms plus observed jitter, limited to the negotiated latency.
A shallow queue can wait up to 40 ms past the first deadline for more
samples. This limit also lets short clips drain. During playback a Tokio
task wakes on deadlines, new data and socket writability. After the first
packet, it sends up to 250 ms ahead, capped at the negotiated latency.
This lets the radio play through short USB stalls without adding another
startup delay. The radio's acknowledgement window limits delivery.
If the queue has already evicted samples at Start, the first remaining
block can use that same lead. Otherwise each new packet could displace
the next block before its scheduled send.

The clock tracks the earliest arrival error in five-second windows and
limits drift corrections to 250 ppm. A burst before Start can be intentional
prefill or a delayed first delivery. The receiver has no sender wall clock
to distinguish them. It preserves the opening within the queue budget.
This can retain an offset if the very first delivery was late. Two arrivals
more than 40 ms ahead of the estimated lead can move the timeline earlier.
Playback skips blocks that would overlap time already sent to the radio.

Blocks at least 80 ms overdue expire. To leave time for delivery, the
receiver tracks arrivals from 40 ms late and compares them 100 to 500 ms
apart. Refilling the negotiated reserve clears that history, regardless
of the opening burst. A late Start or a blocked socket can exhaust the
queue and cost samples. If the retained audio is already eligible to
send, its timestamps stay unchanged.

Repeated late arrivals without progress, a rewind or a two-second break
start a fresh buffer. After a timestamp jump the receiver checks when
the first fresh sample can be sent. A large decoder callback can span
several independently scheduled blocks. If the wait exceeds the queue
capacity, playback restarts at the fresh sample and abandons any unsent
audio before the jump. A gap that fits before Start keeps the original
timestamps. If the sender skipped time, that choice can leave audio
behind the picture for the rest of the stream.

A later burst can fill the queue even when the first sample fit. If an
eviction leaves the next block too early to send, the receiver advances
the remaining deadlines just enough to send that block within the radio
lead. Otherwise each new arrival could evict the next block indefinitely.
Neither process can measure when the Subaru emits sound.

Each `video.sock.media` datagram has a one-byte kind, a big-endian u32
stream ID and a big-endian u64 CLOCK_MONOTONIC timestamp in microseconds.
Prepare (0) requests focus after the first samples arrive. Data (1) carries
PCM16 stereo after the 13-byte header. Stop (2) ends the matching stream.
TEARDOWN cancels unsent samples so a call can take over immediately.
An idle radio sink can restart on fresh data from the same phone stream.
The bridge subtracts its Android Auto session start from the timestamp
and strips the header. It obeys the radio's acknowledgement window.
An acknowledgement confirms transport progress only.

The raw `video.sock.audio` path keeps `AA_AUDIO_PREROLL` (450 ms on the Pi)
for older builds, Siri and AirPlay. Telephony uses `video.sock.call` or
`video.sock.voice` with a 40 ms cap. Guidance can share the raw path on radios without a dedicated
sink. A shared prompt takes precedence over overlapping media samples.
The bridge allows up to 40 ms for its next packet while prompt audio
remains scheduled on the radio.
The receiver falls back to raw PCM when the bridge lacks the media socket.

For parked calibration, the receiver accepts `AA_MEDIA_OUTPUT_LATENCY_MS`
from 0 to 1000. It sets `outputLatencyMicros` in the two CarPlay media
entries of `/info`. Leave this unset (CatPlay default 0) until a stable
downstream delay is measured. It changes only the value reported to iOS.
Counting SETUP latency here would count the same interval twice.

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

**Seasonal background** uses a separate `dashboard-season.txt` preference
so older receivers can still read `options.txt`. Missing or invalid values
and a settings reset select `auto`. The phone and dashboard can pin
`winter`, `spring`, `summer` or `fall`. The options API returns the
preference, and display diagnostics report the active season.

Automatic mode takes the month from the phone's local clock, then GPS UTC,
then the Pi's UTC clock. A plausible but unsynchronized Pi clock can show
the wrong season until a better time source arrives. In automatic mode
the dashboard saves the calendar date and hemisphere used for the scene
in `dashboard-season-date.txt` only when either changes. Without a usable
date, the seasonal background uses this record or defaults to summer if
it is missing or invalid. A settings reset clears the record. The saved
date never sets the system clock, supplies a time to Home or drives sunset
mode.

Winter starts on December 1, spring on March 1, summer on June 1 and fall
on September 1. Fresh coordinates south of the equator shift this calendar
by six months. As in sunset mode, coordinates expire after five minutes.
The phone date and fresh coordinates are enough to choose the season
even without UTC.
The season selects static day and night artwork and accents
independently of the CarPlay request. A season change refreshes the current
page and cached pairing frame.

Home has one CarPlay action with **This trip** and **Settings** on either
side of the center shortcut. The center shows **Gauges** while a fresh OBD
snapshot reports a connection and **Display** otherwise. A GPS-only trip
keeps Display. The Tarmac app in CarPlay opens Home through RequestUI.
Existing custom labels and artwork are kept. A live phone must deliver
video before the dashboard offers Resume. The bridge clears the streaming
flag while Home is open and keeps the resume flag until the peer disconnects
or a resume attempt times out. Auto-start allows five seconds to opt out
once per display session. Opening a task or selecting **Stay in Tarmac**
consumes the pending launch. Maintenance also suppresses the timer.

When the receiver gets an iAP2 device time update, it writes local time
to a volatile file using the zone and daylight offsets. The UI advances
that value using elapsed Pi uptime for up to a day, so GPS can correct
the system clock without changing Home. Without usable time it shows a
welcome message. Home compares the visible trip summary and clock before
encoding another frame. The cached waiting frame is separate from Home
and keeps both exit targets in the same place as the touch handler.

Settings keeps six sections in a fixed sidebar and scrolls the selected
list. Switching sections replaces the previous one in navigation history.
Editors and confirmation dialogs preserve the list position. Slint handles
drag recognition and inertia from the radio's press, move and release
reports. The daemon coalesces scrolling between video frames. In the browser
preview, a wheel or drag sends a signed distance in visible pixels to the
same list, scaled to the dashboard's logical coordinates.

**Remember this screen** stores only scale, sidebar and insets in a
`layout-v1-<canvas>-<margins>-<input>.txt` file alongside `options.txt`.
Matching geometry selects the profile in the receiver, dashboard and phone
settings. Forgetting it restores the shared layout. It is independent of
touch calibration. A screen match cannot identify a particular car.

The phone, dashboard and receiver read the same validated options, including
the active screen profile. The dashboard writes each change immediately and
checks for external edits once per second. The phone merges modified fields
with fresh options at save time. Each phone save carries the original layout
ID so the service can reject a display change during an upload. The
dashboard rechecks names before saving a keyboard entry. Both reset
paths use the same list of preferences.
`app-icon.txt` selects the stock, Day, Night or uploaded icon. The last
upload remains in `logo.png` across preset changes. A new upload clears
the preset and becomes active. CarPlay receives three scaled PNGs on reconnect.

The settings worker can update `obd.json` from GPS without an OBD adapter.
The dashboard tracks performance and checks alerts in the background,
including while Home is unchanged or CarPlay is visible. The file's inode
and modification time identify a reading so a redraw cannot count it twice.
**This trip** uses a recent active summary. Both gauge shortcuts open the
live dials. The speedometer uses the top-level OBD speed in the same sample
as the tachometer. Three consecutive missed speed or RPM readings clear
the affected instrument and the gear estimate. Simulated readings expire
after 15 seconds and never enter the trip recorder. The simulator has its
own performance records. It disables code reads and clears, and only
explicit test alerts can interrupt the screen. A gap in speed resets
acceleration timing and skips the comparison used to score harsh driving.
Gear is estimated from speed and RPM. The receiver's
low-speed neutral fallback displays as a dash. The G-force plot uses reported
acceleration when present and otherwise derives longitudinal acceleration
from successive speed readings. The instruments stay available during motion.
Disconnecting the adapter or losing fresh readings returns to the preceding
screen. A break reminder is tied to the current trip ID and stays in Tarmac.
The recorder can end a GPS-only trip after 20 seconds of inactivity,
including at a long stop.

**Motion lock** defaults to on. Positive vehicle or connected OBD speed,
or GPS at 2 km/h or more, closes dashboard setup, cancels touch recovery,
drops a pending trust session, hides trip controls, returns vehicle tabs
to the dials, cancels trouble-code confirmation and stops the OBD simulator.
The bridge checks radio speed and fresh location reports directly, so
Bluetooth discovery cannot interrupt the GPS motion check. GPS movement
expires after 12 seconds without a new fix. A positive radio speed holds
until the radio reports a stop or the session ends. Zero or missing speed
cannot establish that the car is in Park.

The dashboard, settings worker and bridge check the same device-wide
`motion-lock.txt` beside `options.txt`. Only the exact bytes `false` disable
these restrictions. Reset removes the file. Motion reports, speed readings
and trip recording remain independent of the preference. The phone reads
`motion_lock` with the other options and writes it through the private
`PUT /api/motion-lock` route. Update admission and browser trust still apply.
The Python dashboard in the Pi OS tooling remains a separate legacy fallback.

**Private drive** sets a volatile marker for this boot. The recorder drops
the in-memory trip and skips new checkpoints while the marker exists.
It leaves earlier checkpoints, live location, GPS forwarding and diagnostic
logs available. **Where I parked** calls private `GET /api/parking` on
request. The service returns coordinates and age or JSON null, rejecting
invalid positions and fixes older than 12 seconds including file age.
The browser creates the optional text download locally.

### 5. Settings and diagnostics

[The settings service](../bridge-aa/carplay-rx/settings/src/web.rs) listens on
`127.0.0.1:80` and serves options, logos, diagnostics, logs and OBD controls.
[Shared configuration](../bridge-aa/carplay-rx/config/src/lib.rs) keeps
validation and projection settings consistent. The [HTTPS supervisor](../supervisor/src/https.rs)
allows hotspot clients to open settings, read or write the app name, logo
and options, reset those preferences, use display controls and read
`/api/display`, `/api/media` and `/api/calibration`. The display summary omits
GPS and Bluetooth identifiers. Full `/diag`, radio names, parking coordinates, logs, trips, OBD and maintenance
require a [trusted browser or recovery session](MAINTENANCE.md#radio-and-access-controls).
Local dashboard OBD requests stay on loopback. A compatible supervisor
accepts maintenance Wi-Fi operations on the private dashboard socket.
`N` reads only the configured flag, `W` carries a one-byte length and
bounded JSON body, and `D` forgets the network. `I` returns names, signal
strength and test state. On the Radxa, `A` starts a scan, `T` tests the
saved network and `J` tests a candidate using the same packet as `W`.
The [Wi-Fi worker](../supervisor/src/wifi.rs) holds the maintenance lock
while the helper uses a temporary client. Network keys stay private and
scan results stay out of the update journal. All writes use the same
validation and key derivation as the trusted phone form. Only the phone
form can reveal a password. The dashboard always masks it before encoding
frames and discards the draft on exit, when Motion lock engages or on
loss of the display.
Update checks and installs still require the trusted browser and
disconnected USB data.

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
than five seconds. Troubleshooting polls media only on a visible symptom page. Measuring
the encoded stream avoids adding an overlay or re-encoding the phone video.

The receiver sends the primary input format to `video.sock.control` at
stream setup, before opening a recorder. Byte 0 is 0x33 for CarPlay
MainAudio Telephony on media, 0x35 for telephony on the speech channel
and 0x31 for other primary streams. Byte 1 identifies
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

The receiver skips navigation prompts while a call owns their channel.
It drains the prompt ring and discards queued prompts on a switch to
prevent delayed directions after hangup. With calls on media, a separate
guidance channel remains available for prompts.

The optional `pcm_music` setting removes MainHighAudio Media from the
CarPlay formats and latency lists while keeping MainAudio Media at 48 kHz
stereo PCM. The radio link carries decoded PCM16 either way.

By default CarPlay can use mono Opus at 16 or 24 kHz or mono PCM16 at
16, 24 or 32 kHz for calls. The `pcm_calls` setting restricts both
MainAudio Telephony format masks to PCM on the next connection. It leaves
Siri, guidance, music and standalone AirPlay formats unchanged. Settings
stores it in `pcm-calls.txt` so older releases can still read the strict
`options.txt` after a rollback.

At the start of every CarPlay call, the receiver checks for a valid
`video.sock.guidance.fmt` and tries to connect to `video.sock.voice`.
The bridge binds that socket only after configuring the speech sink.
If either check fails, the receiver uses the 48 kHz stereo Android Auto
media sink. It converts caller audio directly to the selected PCM rate
and channel count. The route does not affect the phone's codec negotiation
or microphone.

On the voice route the bridge stops any current prompt and requests
transient focus. A guidance-only grant permits speech playback. If the
radio grants only media or fails to grant speech within 500 ms, the
bridge switches to the configured media sink for the rest of the call.
It expands the same speech samples to 48 kHz stereo and waits for media
focus before sending them. The receiver continues to skip prompts.

Each voice datagram starts with an eight-byte big-endian monotonic
timestamp in microseconds. To keep up with short acknowledgment windows,
the bridge combines up to 40 ms of already queued PCM and discards blocks
more than 150 ms old. The call uses the selected sink's acknowledgment
window. Session IDs span both sinks so delayed prompt acknowledgments
cannot advance the call. Hangup releases temporary focus. The next music
stream needs a media grant. `AA_CALL_AUDIO` records playback levels and
transport counters separately from `AA_MIC_STATS`.

On either route the bridge caps the Pi's 450 ms startup buffer at 40 ms
for telephony and requests focus by the start of that wait. A delayed
grant can still cut off early audio. The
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

The dashboard requests a temporary mapping with three bytes. The first
is 20, followed by the mode (0 automatic, 1 radio grid, 2 video pixels,
3 visible area) and the biased horizontal adjustment. The bridge retains
the previous mode and trim until Keep (21), Undo (22) or a 15-second
deadline. Engaging Motion lock or losing the active menu restores the
previous values.
A phone override supersedes a trial. A kept override lasts until Android
Auto reconnects. A drag keeps the transform captured on its initial press.

The same endpoint accepts `calibrate-start` (16), `calibrate-cancel` (17)
and `calibrate-clear` (18). The separate `refresh-picture` (19) command
requests a new phone keyframe without resetting playback. From the menu,
**Refresh & resume** uses the normal resume event (5), which already
requests a keyframe when a live phone is present. A 202 confirms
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
| `video.sock.media` | `SOCK_DGRAM` | `catplay-aa-rx` → `aa-phone` | Timed CarPlay media, prepare and stop |
| `video.sock.audio` | `SOCK_DGRAM` | `catplay-aa-rx` → `aa-phone` | 48 kHz stereo PCM16 blocks |
| `video.sock.call` | `SOCK_DGRAM` | `catplay-aa-rx` → `aa-phone` | 48 kHz stereo PCM16 call blocks |
| `video.sock.voice` | `SOCK_DGRAM` | `catplay-aa-rx` → `aa-phone` | Monotonic enqueue time and call PCM16 in the negotiated speech format |
| `video.sock.guidance` | `SOCK_DGRAM` | `catplay-aa-rx` → `aa-phone` | Prompt PCM16 in the negotiated speech format |
| `video.sock.mic` | `SOCK_DGRAM` | `aa-phone` → `catplay-aa-rx` | `[u32 rate][mono PCM16]` |
| `video.sock.touch` | `SOCK_DGRAM` | `aa-phone` → `catplay-aa-rx` | Touch (`0/1`), keyframe (`0x10`), HID (`0x20..0x25`), Night (`0x26`), GPS (`0x27`), Speed (`0x28`) |
| `video.sock.control` | `SOCK_DGRAM` | `catplay-aa-rx` / `tarmac-dashboard` / `tarmac-settings` → `aa-phone` | Shell, mic and alert events (`1..10`), display recovery (`11..15`), calibration (`16..18`), refresh picture (`19`), mapping test (`20..22`), NowPlaying metadata (`0x30`), primary audio format (`0x31`, `0x33`, `0x35`), phone state (`0x32`), call teardown (`0x34`) |
| `video.sock.display` | File | `aa-phone` → receiver, dashboard, settings | `width height margin_w margin_h touch_w touch_h`, with `0 0` for an unknown grid |
| `video.sock.resumable` | Marker | `aa-phone` → dashboard | The current peer has delivered video |
| `video.sock.moving` | Marker | `aa-phone` → dashboard | Radio speed or fresh GPS reports movement |
| `video.sock.vehicle-moving` | Marker | settings → dashboard and `aa-phone` | Live or simulated motion, refreshed with `obd.json` and valid for 12 seconds even when the simulator shows a stop |
| `video.sock.clock` | File | receiver → dashboard | Local wall time and Pi uptime in seconds at receipt |
| `private-drive` | Marker | dashboard → settings worker | Pause trip recording for this boot |
| `video.sock.touch-map` | File | `aa-phone` → dashboard | Mode, signed trim and trial flag for the active radio session |
| `video.sock.calibration` | File | `aa-phone` → dashboard and settings | `state saved` with a 0 or 1 flag |
| `/run/carfluxoid-ui/input.sock` | `SOCK_DGRAM` | `aa-phone` → `tarmac-dashboard` | Five-byte touch or `0xc0`, step (1–3), then canvas width, height and target X, Y as little-endian u16 values |
| `video.sock.{night,btmac,gps,guidance.fmt}` | Files | `aa-phone` → `catplay-aa-rx` / `tarmac-dashboard` | Negotiated head-unit state |
| `session.log`, `session.log.old` | Files | `aa-phone` | Rolling AA protocol trace in RAM |
| `video.sock.{ready,idle}` | Files | `catplay-aa-rx` → supervisor | PID of a ready or idle receiver |
