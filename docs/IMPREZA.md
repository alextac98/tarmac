# US 2024 Subaru Impreza RS

The target is the 11.6-inch portrait head unit and a Raspberry Pi Zero 2 W.

## Tarmac observations

The dashboard displayed normally. Magenta and green stripes appeared when
CarPlay started. Two later boots stalled before Android Auto video setup,
once after changing the resolution and again after resetting settings.
Both logs show direct accessory mode, two successful AOA GET_PROTOCOL
requests (51) and zero bulk bytes in both directions. Neither session
reached the Android Auto version exchange, TLS or resolution selection.

During one stalled boot the phone started at the fallback 800×480 size and
the video socket timed out. The other stall occurred with no phone session.
The receiver now waits for the car to select a display before inviting a
phone or accepting a session. The original striped session's display size
and decoder behavior remain unknown.

With the MTP selector and updated video headers, CarPlay appeared zoomed
in. Returning from the Subaru Home screen to Android Auto produced a black
screen. There is no session trace for that transition. On a later boot the
radio probed the MTP interface twice with GET_PROTOCOL and stopped. Both
replies completed. There was no SEND_STRING (52), ACCESSORY_START (53) or
bulk traffic. The Pi was still waiting for the radio when the log was saved.
This stall occurs before any display settings are negotiated.

After a physical reconnect on a later trial, Android Auto opened the video
and input channels. The radio advertised 800×450 touch alongside 1920×1080
video. If the radio sends positions in the advertised grid, passing them
through unchanged puts Back to menu below the reachable range. This trace
contained no tap positions to confirm the actual units.

The iPhone repeatedly started CarPlay setup. It rejected an early night-mode
command with status 400 and disconnected before the first video frame.
The old status page treated the input socket as proof of a connection.
After Home → Android Auto the radio resumed acknowledging video, even while
the display was black. Each failed phone setup reset the waiting screen's
video channel state. The trace does not establish why the phone disconnected
or what the head unit rendered.

In the next parked test CarPlay appeared at 1920×1080. The input binding
succeeded. Every logged press and release failed validation on the waiting
screen or in CarPlay. The old log combined out-of-grid values and parse
errors, so the cause is uncertain. On the installed image, sending a
simulated Back tap in video pixels reproduced the rejection.

Home held native focus for about ten seconds. The bridge sent a new phone
keyframe 100 ms after focus returned. The radio continued acknowledging
frames while the panel stayed black. On a later attempt the radio withdrew
focus after just 3 ms. The phone, Android Auto and dashboard processes each
started once. The trace has too little information to measure frame rate
during animation.

In the next test, Automatic and Video pixels both landed about half a
visible screen left of the finger at the correct height. Radio touch grid
did not respond. Automatic chose video pixels on the current boot and
grid on the previous boot. The latest report counted 49 delivered and
64 rejected sampled events across modes. It does not include raw positions
or a breakdown of the rejections by mode.

After Home the bridge began a second playback session and sent a phone
frame 396 ms after projected focus returned. The radio acknowledged it
6 ms later. The retained rate samples all followed the last recorded
touch. Every received picture was sent with no recorded time waiting for
radio capacity. These samples do not measure scrolling performance.

The next in-car test confirmed touch worked with the new mapping. CarPlay
initially looked soft and motion seemed slow, then improved. The owner
also reported less detail in music compared with direct CarPlay. These
observations have no matching codec or motion samples yet.

The owner and the other caller both heard a substantial improvement with
direct CarPlay compared with Tarmac. The car's volume controls had little
effect during the Tarmac call. A later photo showed a speaking face and
level 24 while the owner adjusted the knob. The owner heard compressed
speech. The icon suggests the radio was adjusting voice volume while
Tarmac sent the caller over media. We have no matching trace of the
radio channels, microphone mode or iPhone codec.

## Earlier upstream test

The following observations come from a parked, RAM-only session on
December 16, 2026 using CarFluxoidOS v1.4.3.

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
- The original card remained on Auto.

## Opt-in profile

Power down the Pi and copy only [usb-profile](../profiles/subaru-impreza-rs/usb-profile)
to the root of `TARMACBOOT`. Eject the card and boot the Pi. The import
service saves the selector in `/data/settings/usb-profile` and removes the
boot copy. To switch back, repeat with a file named `usb-profile` containing
the single line `direct`. Invalid boot inputs leave the saved choice intact.

The `subaru-impreza-rs` selector uses the fixed module arguments
`pre_accessory=1 legacy_mtp=1 aoa_protocol=2 mtp_probe_retry=1 mtp_fallback_ms=12000`
and exports `AA_MTP_DISCOVERY=1` and `AA_VIDEO_RESUME_IN_PLACE=1` to
aa-phone. A missing or unknown saved selector uses direct accessory
discovery and leaves both variables absent. The selector
takes effect at module load. Restarting a service alone does not change
parameters on an already loaded module.

The first successful GET_PROTOCOL reply starts a 12-second timer, even
before the radio configures the USB interface. A reset or disconnect clears
the timer. Further probes on the same connection do not extend it.
If the radio has sent no identification, start
request or bulk data, the Pi disconnects for one second and presents the MTP
interface again. A second probed but silent handshake gets another 12 seconds
before the Pi switches to direct accessory mode. There are no further retries.
The radio still has to initiate Android Auto. A radio that never probes the
Pi or begins identification and stops will not trigger this recovery.

`fuel-type.txt` selects the existing gasoline dashboard preset. The upstream
diesel-derived fuel and range estimates are not validated for the Impreza.
`options.txt` contains the known fallback, with one setting per line. The cap
is a preference when 480 is offered. The other settings enable touch, disable
assist buttons and disable auto-start. The USB import leaves both settings
files unchanged.
Inspect both choices locally with no service actions.

```sh
usb=os/common/rootfs-overlay/etc/init.d/S15usb
sh "$usb" profile profiles/subaru-impreza-rs/usb-profile
sh "$usb" profile /dev/null
```

`./scripts/dev test` replays 1,835,008 source checks for request 52, covers
all request types for the empty URI, tests both profile paths, and checks
synthetic video offers with the two observed margins. The [AOA test](../bridge-aa/tests/aoa.c)
adapts the bench matrix to include the actual GPL-2.0 header. The receiver
HTTP suite also loads the literal profile options. These tests need no bench
files, USB module binary, real connection logs or private data.

## Parked test

Leave the resolution on Auto for the first trial and keep the phone's
Bluetooth and Wi-Fi enabled. Let the head unit finish starting, connect the
Pi to the wired Android Auto port and open Android Auto if prompted. Allow
about 40 seconds for discovery.

Leave touch on **Automatic**. While parked, try controls on the left,
center and right of the visible screen. If the taps line up, skip calibration.
If they miss, keep Android Auto open. Try **Settings → Touch →
Calibrate touch** on the dashboard. If you cannot
reach a dashboard button or CarPlay has already opened, visit
[Tarmac](https://tarmac.local) on your phone and choose **Troubleshooting →
Taps miss their target → Calibrate touch**.
Tap the center of each ring on the car screen once, lifting your finger
between targets. The order is upper left, upper right, then lower center.
Wait for **Calibration saved** on either screen. It takes effect immediately.

**Cancel calibration**, leaving projection, reported movement, or a
30-second timeout on any ring preserves the previous calibration. If
the taps are inconsistent, start again. **Clear calibration** removes
only the mapping for the current display setup and restores automatic
mapping from the video margins.

If anything fails, leave the Pi powered if possible. While parked, join the
Tarmac hotspot, open `https://tarmac.local` or `https://172.31.0.2` in a
[trusted browser](../README.md#trust-a-phone-for-private-features) and choose
**Troubleshooting → CarPlay won’t connect → Download report**. No preview is needed. Save
`tarmac-connection.txt` and note what was visible and which button you
pressed. If you already unplugged, download it after the next boot.

The report includes a live reading and saved summaries from up to three
previous boots. It samples every five seconds and saves changes at most
every 15 seconds after the first two minutes. Sudden power loss can miss
the last events. Raw snapshots are separate and can contain location,
device addresses and packet data. Review them before sharing.

The **Bluetooth setup** line in the connection report records up to 24
recent steps. `BT_PAIR_ACCEPTED` means the adapter accepted confirmation.
`BT_PAIRED` means BlueZ observed pairing. `BT_IAP2_CONNECTED` marks the
accessory connection. `BT_WIFI_REQUEST` and `BT_WIFI_REPLY_QUEUED` indicate
the iPhone asked for Wi-Fi details and the receiver queued its reply.
Check `Hotspot stations` and `with_dhcp_lease` separately. These count all
current clients and how many match a DHCP lease, so test with one phone
to distinguish a successful join from a stalled handoff.

On the Radxa, **Bluetooth Classic (BlueZ)** lists up to 12 recent link
events, including failed attempts that never reached the pairing agent.
`CONNECT_FAILED` and `AUTH_FAILED` report Linux Bluetooth management
status bytes. `DISCONNECTED` uses the management disconnect reason codes.
The trace covers all Classic peers and is separate from the receiver log.
The [green LED](../os/board/radxa-zero3w/README.md#green-status-led)
breathes every five seconds while waiting for a phone. It glows dimly
during a connection, startup or maintenance.

1. Check `USB online`, `accessory`, the recent discovery steps and the
   byte counters. `MTP_SWITCHED_TO_ACCESSORY` can also follow the timed
   fallback. If both counters stay at zero, check the raw boot snapshot
   for AOA request 53, `retrying MTP once` or `compatibility fallback to
   accessory` to distinguish the paths.
2. Check for `VERSION_REQUEST`, `TLS_OK` and `VIDEO_DISPLAY` with the
   selected dimensions and total margins.
3. On the waiting screen, try **Back to menu**. On this radio, expect
   `AA_TOUCH_DISPLAY input=800x450 canvas=1920x1080` on Auto. Look for
   `AA_TOUCH` press and release events with `target=waiting valid=1 sent=1`,
   then `CARPLAY_WAIT_CANCELLED` and `DASHBOARD_VISIBLE`. The bridge logs
   delivery status without recording normal tap positions. Expect
   `map=visible` on a fresh setup. If you calibrated, look for
   `AA_CALIBRATION state=saved saved=1`, then `map=calibrated` on taps.
   After reconnecting, check for `state=loaded saved=1`. In **Settings →
   Device**, verify the visible size, reported touch grid, mapping and
   calibration under **Visible display**. To compare mappings, choose
   **Touch → Manual mapping**. Wait 15 seconds if you cannot
   reach **Undo**. The phone also offers **Adjust touch manually**. **Visible area** adds the left margin and
   optional trim, **Video pixels** passes coordinates through, and
   **Radio touch grid** scales both axes from the advertised dimensions.
   **Automatic** restores the saved mapping or the visible area. Manual
   overrides expire on reconnect.
4. Start CarPlay again. On the phone, **About & updates → Live status**
   distinguishes setup from streaming.
   Check the Receiver section for `CP_INIT`, `CP_RECORD`, `CP_SCREEN_OPEN`
   and `CP_VIDEO_FIRST_FRAME`. Look for `CARPLAY_FIRST_FRAME` in the Android
   Auto section to confirm the bridge sent a keyframe. Check the picture,
   both edges and sidebar taps on the actual display. If setup loops, look
   for `CP_RTSP_REJECT`, `CP_RTSP_TEARDOWN`, `CP_RTSP_END` and `CP_SESSION_END`.
5. Try Home → Android Auto while waiting and again while streaming. Look
   for `VIDEO_STOP`, `VIDEO_RESUME_PENDING`, then `VIDEO_START` with a new
   session number. A live phone should supply a fresh keyframe
   (`VIDEO_RESUME_IDR`). Verify touch after both transitions.
   `VIDEO_FOCUS_FRAME` measures time from focus to the first picture sent.
   `VIDEO_FOCUS_ACK` measures time from that send to a positive video
   acknowledgment. `VIDEO_ACK_STALL` means the video window stayed full
   for two seconds. An acknowledgment alone cannot confirm a visible picture.
   If the screen stays black, leave Android Auto open and select
   **Troubleshooting → Picture is soft or black → Restart video** once. This requests
   fresh video setup. If the radio stays silent for a second, the bridge
   restarts with the previous channel settings. It never requests focus
   from Home.
6. Open **Troubleshooting → Music cuts out → Live video & audio** on the phone. While parked,
   scroll a list continuously for at least six seconds. Repeat after a
   minute and download the report. If a static map stays soft, try
   **Display recovery → Refresh picture** to request a keyframe. The
   bridge continues forwarding video even if the iPhone ignores it.
   `CP_DISPLAY max_fps` gives the requested limit. The Subaru offered
   30 fps for each of the three recorded resolutions. For each
   `VIDEO_RATE` sample, divide the frame counts by `ms / 1000` to estimate
   frames per second. `phone` counts complete frames read from the phone
   relay, `sent` counts submitted pictures and `acked` counts pictures
   acknowledged in the interval. Acknowledgments can cross intervals.
   `full_ms` measures time blocked by the radio's outstanding-frame limit.
   The report keeps the first interval in the available log, the busiest
   interval and the latest eight. Divide `bytes × 8` by `ms × 1000` for
   incoming Mbit/s, including H.264 headers. Use the same motion for
   comparisons. Scene complexity changes bitrate too.
   Static screens may send very few frames. These measurements cannot
   establish the refresh rate of the physical display.
7. With **Sunset to sunrise** off and **Theme → Automatic** selected, compare **About & updates → Live
   status → Radio day/night** with the radio's appearance while parked.
   Check **CarPlay theme request** and the screen after a change. The radio
   decides when to change its signal. You can also save **Day** and
   **Night** in turn to test the display independently, then restore
   **Automatic**. The report shows `AA_NIGHT_MODE` and the receiver's
   `CP_NIGHT_MODE` choices during setup (`phase=info`) and live changes
   (`phase=live`). These record what Tarmac requested, without confirming
   what the iPhone rendered.

### Steering-wheel calls

While parked, start a track in CarPlay. With no call in progress, tap the
shared phone button once to pause and again to resume. This is on by
default. For phone controls only, turn off **Settings → CarPlay → Phone calls → Use the
phone button for play/pause between calls**, save and reconnect CarPlay.
The shortcut requires an idle signal from the iPhone. If call status is
unknown, the key keeps its phone function.

While parked with CarPlay open, have someone call you. Try a short press
to answer, then press the end button once the call connects. If the car
sends one shared phone key, use a short press for both. Avoid holding
the button to decline a call. Some radios send a short press before the
long press, which could answer and then hang up. Between calls that
first press could toggle playback. Check the on-screen CarPlay controls
as well if a wheel button fails.

Confirm a single press answers without immediately hanging up. Check
that music stays paused while the call rings, connects or is on hold.
Once the call has ended, try the playback shortcut again. If the radio
shows a call, check that it clears on disconnect and that Tarmac sends
no caller name or number to the cluster.

The Subaru input offer recorded here includes the shared phone key
(`TEL`, 0x10004) without separate answer and end codes. The offer alone
cannot tell us which physical buttons the radio passes through. Download
the connection report soon after testing and note which button you tried.

- `AA_CALL_OFFER` lists the available inputs. `cluster=1` means the radio
  also offers a phone status channel. Check for `AA_CALL_CHANNEL ready=1`.
- `AA_CALL_KEY` records a press the bridge received. `forwarded=1` means
  it reached the local receiver socket. If no press appears, the radio
  may be handling that button itself.
- `CP_CALL_SUBSCRIBE sent=1` means Tarmac requested call updates.
  `CP_CALL_PLAY_PAUSE` records a playback toggle. `CP_CALL_HID` records
  a phone command. Button 1 is the hook switch and 3 is hang-up.
  `tracked=1` means the iPhone supplied details about a current call.
  Look for `tracked=1` on the press that answers a ringing call. Check
  the phone to confirm the action took effect.

### Checking call audio and volume

While parked, start with **Use voice volume for calls** and **Offer only
uncompressed call audio (PCM)** off under **Settings → CarPlay → Phone
calls**. Use direct CarPlay as a reference if needed. Keep
the caller, phone, fan speed and seating position the same. Take turns
speaking, then talk over each other briefly. Check for echo, missing
syllables, delay or distortion on each end. While the other person
speaks, start low and turn the radio knob up a few steps and back down.
Try the steering-wheel buttons separately. Note whether the radio shows
phone, assistant or media volume. Return the knob to a low level before
hanging up and check the level when music resumes. Note any brief
switch to the radio's own audio source.

If the speaking face appears and the caller's level barely changes,
turn on **Use voice volume for calls**. Save and repeat the call without
changing the PCM setting. Start low because the radio may remember a
different level for voice. Listen for an actual change in the caller's
volume, even if the icon stays the same. On radios with a separate speech
channel, Tarmac skips spoken directions during these calls. A 16 kHz
speech channel may sound less clear than the media channel. Turn the
option off for the next call if you lose audio or prefer the original
sound. Check that directions and music work again after hangup.

On a trusted phone, use **Diagnostics → Download report** soon after
hanging up. The connection report includes counters and levels without
voice samples or caller details.

- Look for `CP_AUDIO route=call` and read `codec` and `hz` on that line.
  `AUDIO_START` with `call=1 preroll_ms=40` shows the bridge's startup buffer.
  Other parts of the connection add delay too.
- `AA_CALL_AUDIO` describes the caller's audio going **to the speakers**.
  Check this first. `sink=voice` with a nonzero block count confirms
  speech playback. `sink=media` means the option was off, the speech
  channel wasn't ready or the radio didn't grant speech focus. In that
  last case the report also shows `fallback=1`. Check `hz` and
  `channels` for the radio format. `blocks` counts packets sent, `peak`
  is the highest sample magnitude and `clipped` counts samples at the
  16-bit limits. `underflows` counts radio reports of running out of
  audio and `stalls` counts acknowledgment timeouts. On the speech path,
  `max_wait_ms` measures the longest queue delay and `late` counts
  blocks discarded after 150 ms. Counters reset for each call stream
  and when switching from speech to media.
- In `AA_MIC_STATS`, `rate` is the radio's microphone sample rate.
  `voice=0` means direct capture. With `voice=1` the bridge also
  requested a voice session for capture. This is independent of the
  caller's playback route. Check `frames` for incoming microphone
  blocks and `dropped` for failures forwarding
  them to the receiver. `max_gap_ms` is the longest interval between
  blocks. `clipped` counts samples at either limit of 16-bit PCM.
- `AA_VOLUME_KEYS` reports which keys the radio offered. The recorded
  [Subaru input offer](../bridge-aa/tests/car_controls.c) has
  `up=0 down=0`. In this case the radio likely adjusts volume locally.
  On radios that send key presses, `AA_VOLUME_PRESS` with `forwarded=1`
  means the event reached the local CarPlay receiver socket. The bridge
  cannot measure speaker loudness.

If quality is still poor and the report shows `codec=opus`, you can try
**Settings → CarPlay → Phone calls → Offer only uncompressed call audio (PCM)**.
Save, reconnect CarPlay and repeat the call. Compare both ends and check
for `codec=pcm` in the new report. Turn the option off and reconnect if
either side goes silent or the sound gets worse. If the original call
already used PCM, skip this test. The option only changes the link between
the iPhone and Tarmac. It cannot restore detail lost at the microphone
or over the phone network.

### Comparing music quality

Keep the display settings and listening volume fixed. Play the same
downloaded track on direct CarPlay and then with Tarmac. Note the codec,
rate and channel count under **Troubleshooting → Music cuts out → Live video & audio** during
music. If the input is AAC, save **CarPlay → Music quality → Offer only
uncompressed music (PCM)** and reconnect CarPlay. Confirm that the phone
actually switched. Repeat the scrolling test with music playing.

PCM at 48 kHz, 16 bits and two channels uses 1.536 Mbit/s before network
overhead. It avoids an extra lossy encoder when the phone accepts it.
It cannot restore detail already lost in the source track. Some wireless
phones may still select AAC or fail to play music. Disable the option and
reconnect if needed. Navigation prompts and calls have separate formats.

### Checking startup cutouts and audio delay

While parked, compare the same downloaded video on direct CarPlay and
Tarmac. Choose a clip with a visible clap or similar sharp sound. Play it
on the iPhone soon after a cold boot and repeat once the system settles.
Keep the phone, app and codec fixed. A second device recording the phone
screen and the speakers together can measure the offset. Check the first
cue, a cue after any skip, and another several minutes later. Repeat after
a pause, a track change, a seek and a call. Listen for a clipped first
sound and note whether navigation prompts play through to the end.

Use **Diagnostics → Download report** soon after a cutout. Note whether
the beginning was missing or playback started normally and then went
silent. Compare these events around that time.

- `CP_AUDIO route=music timed=1` selects the media clock. `requested_ms`
  is the latency negotiated with the phone. `CP_AUDIO_START` and
  `CP_AUDIO_PLAYOUT` show queued sample duration at the start signal and
  first send. `jitter_ms` estimates variation in packet arrival time.
- `AUDIO_START` records the actual time between the bridge receiving a
  prepare message and sending audio (`waited_ms`) and time spent waiting
  for radio permission (`focus_ms`) for timed media.
- `AUDIO_PCM_GAP` samples delivery gaps. `late_us=0` means the next block
  still arrived on time. `max_loop_gap_us` shows the longest interval
  between bridge checks. `AUDIO_UNDERFLOW` means the radio ran out of audio.
- `CP_AUDIO_REBUFFER` marks a break in the source timeline. An
  `AUDIO_STOP reason=focus_lost` means the radio withdrew permission.
  `AUDIO_CLOCK_RESYNC` applies to the legacy raw path.
- If audio goes silent, check for repeated `CP_AUDIO_DROP` events after
  `CP_AUDIO_REBUFFER` with `queued_ms` stuck near `requested_ms` plus 500.
  For persistent lag, check whether `CP_AUDIO_PLAYOUT` shows much more
  queued audio than the phone requested. Include the report with the
  approximate time of the skip.

A consistent offset across runs is a candidate for
[output latency calibration](ARCHITECTURE.md#carplay-media-timing).
Check whether iOS and the player respond to the reported value before
using it. An offset that changes after a skip or grows over time needs
a timing investigation. The report alone cannot measure speaker delay.

In the report, `CP_AUDIO` describes the selected stream. `CP_AUDIO_GAP`
records holes or overflows in the receiver timeline and `CP_AUDIO_DROP`
records queue overflow or expired blocks. These events are sampled at
powers of two. `AUDIO_STATS discarded` includes blocks received while
waiting for the radio to grant focus. An `AUDIO_ACK_STALL` indicates that the radio stopped
acknowledging audio while its window was full.

### Keeping the gauges bright with dark dashboard colors

While parked after dark, turn the brightness wheel all the way up. Open
Tarmac's **Display** page and turn on **Sunset to sunrise**. Leave **Theme**
on **Auto** to keep CarPlay following the radio. On the phone, **About & updates
→ Live status** can now show **Dashboard theme** as **night (sunset to
sunrise)** while **Radio day/night** and **CarPlay theme request** stay
on day. Check the pairing screen and return to the dashboard. Both should
use the same colors. The switch leaves the Subaru's backlight controls alone.

If **Display → Tarmac** says **Waiting for GPS and time**, the
dashboard uses the regular theme until a usable vehicle fix arrives.
Check **Vehicle GPS** in a [trusted browser](../README.md#trust-a-phone-for-private-features).
To follow the radio again, turn
**Sunset to sunrise** off.

### If the display stays bright after dark

The radio sends a display preference over Android Auto. The older
**Headlights** label on the System screen can be misleading. Use **Radio
day/night** in the phone diagnostics to check the original reading.

While parked after dark with the headlights on, move the instrument panel
brightness wheel down from its maximum position. Check **Settings → General
→ Display → Brightness Dial** on the Subaru. With this setting on, the
wheel also controls the center display. With it off, the center display has
its own brightness setting. The [2024 Impreza Owner's Manual](https://www.subaru.com/owners/vehicle-resources.html?model=2024-IMP)
describes the maximum setting and automatic dimming on pages 151–152 and
the center display controls on pages 194 and 203.

The manual does not specify how those controls affect Android Auto sensor
10. If the Subaru dims and **Radio day/night** stays on day, save
**Theme → Night** in Tarmac. If the requested mode is night and CarPlay
stays bright, check CarPlay's own **Settings → Appearance** and save a
connection report before disconnecting.

## Display regression

The old renderer reproduced the exact 4608×2592 panic on Linux. Slint 1.19.1
converts a physical size into logical units immediately. Publish the scale
first, then the physical dimensions, and let the window resize beyond its
preferred 800×480. Both screens use the same scale and the same snapshot of
the negotiated margins. In grid mode the bridge maps both endpoints to the
full video frame. Missing or invalid grid sizes fall back to video pixels.
The report gives a 1920×1080 canvas, 926×0 total margins and an 800×450
advertised input grid. That leaves 1920 − 926 = 994 visible columns.
Assuming a centered image puts the left edge at 926 ÷ 2 = 463. A radio
that measures X from that edge would explain the displacement. The report
omits tap positions, so it cannot confirm the radio's coordinate origin.

Google's [Desktop Head Unit](https://developer.android.com/training/cars/testing/dhu#video-configuration)
2.1 returned coordinates relative to the visible rectangle for 45 synthetic
taps across five configurations. With the Subaru's video margins it
returned (497, 540) for the full frame's center at (960, 540). The emulator
advertised a 994×1080 grid. The Subaru advertises 800×450. A subsequent
in-car test confirmed that applying the visible-area offset worked.

Automatic uses a saved calibration when available. Otherwise it adds
half the total margin on each axis to the visible pixel coordinates.
It applies the same rule on all vehicles. The
[calibration code](../bridge-aa/src/touch_calibration.h) places the top
targets one eighth of the visible width from each side. All three targets
sit one sixth of the visible height from their nearest horizontal edge.
These fractions keep the targets apart and within reach of a fingertip.
The top pair measures X scale and offset. Their average height and the
bottom target measure Y scale and offset. The bottom X and the difference
in top heights check whether the taps line up. The bridge maps raw input
directly to the target pixels and keeps that mapping through release.

Each combination of canvas, total margins and advertised input grid
has its own saved calibration. Two vehicles advertising identical sizes
share a mapping. Recalibrate if they send different coordinates.

For phones that negotiate `ViewAreas`, the receiver keeps the full video
and touch canvas and rounds the view inward to even pixel boundaries.
`CP_VIEW_AREA` should report 992×1080 at x=464 for this 1080p offer and
616×480 at x=92 for 480p. At 100% scale the visible width defaults to
160 mm. The panel width has yet to be measured.

If two sessions with a horizontal view area reach RECORD and end before
relaying any video, `CP_LAYOUT_FALLBACK` selects the previous full-width
layout on the next attempt. The result can look zoomed. This choice lasts
until the receiver restarts or the negotiated geometry changes. Initial
night mode is supplied in `/info`. Live changes wait for the first frame.

The Rust regression renders menu and waiting frames, checks both black borders
and the full center column, encodes both screens against the three H.264
references, and dispatches five-byte press, move and release reports through
Slint. It tests the System button, the waiting screen's Back button and taps
outside the visible area. It also forces a menu refresh between pressing
and releasing Back. Recreating the waiting screen during that refresh used
to lose the release. Keeping the button alive lets Slint finish the tap.
Headless PNGs include the two recorded Subaru sizes and a synthetic 720p
view. Pi performance and the physical crop still need a parked test.

The [transport test](../bridge-aa/tests/test_aa_tls.py) simulates a head unit
over an encrypted session and switches from a dashboard picture to a
synthetic phone keyframe. A separate ARM64 replay with a decoder retaining
the first H.264 parameter sets failed with the old 720p and 1080p menus.
Matching the dashboard parameters to the phone stream after picture order
conversion allowed both frames to decode at 480p, 720p and 1080p. The HD
phone headers are modeled on the 480p capture.

The test covers leaving projection with one or four frames awaiting
acknowledgment. In the four-frame case a fifth picture is queued when the
radio switches to Home. On return the radio grants focus without answering
a second video setup. The queued picture must never reach the decoder.
The Subaru profile keeps the configured channel, stops video playback on
focus loss and waits for 200 ms of uninterrupted projected focus before
starting a fresh playback session. It clears outstanding frames, ignores
stale session acknowledgments, resends decoder configuration and requests
a keyframe. If the phone stays
silent for four seconds, the bridge displays the waiting screen and can
resume from a later keyframe. Other profiles retain the second setup.

The waiting-screen test also injects failed setup notifications and an empty
video stream while a frame is outstanding. These must leave the decoder
configuration and acknowledgment window intact. In Automatic without
a saved calibration, simulated taps
at (52, 410) and (209, 757) map to System at (515, 410) and Back at
(672, 757). The ARM64 replay exercises the actual Back button and decodes
the returned video. Additional tests cover calibration during live video,
rejected and canceled runs, clearing a saved mapping, a 3 ms focus reversal
and manual restart with and without a setup reply.

A local ARM64 replay used the timing of 93 failed setup notifications and
one Home round trip from the Subaru trace. The original build sent 96
H.264 configuration messages. The first fix sent three, one each for the
menu, the waiting screen and the return from Home. FFmpeg decoded both
streams, so this result confirms the redundant messages are gone. The
new playback restart, physical touch mapping and motion smoothness still
need a parked trial.
