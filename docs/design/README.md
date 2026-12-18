# Tarmac dashboard redesign

This is the original design proposal. See [the driver guide](../../README.md#using-the-dashboard)
for the implemented controls and [architecture notes](../ARCHITECTURE.md#4-projected-dashboard)
for signal, storage and privacy details. The production dashboard says Open
CarPlay until it can confirm a resumable session. Wi-Fi and Bluetooth names can be changed in the car or
from a trusted browser. Private drive pauses trip recording only, and the phone
downloads a parking note on request.

![The implemented Settings menu on the dashboard and phone](settings.png)

*The Slint renderer and phone page with simulated device data.*

**Ship a quiet home screen, a single Settings menu, and a way to recover from the phone.** On a normal drive, a returning driver should reach CarPlay without touching Tarmac. On a bad day, they should know which step failed and what to do next.

[Open the interactive concept](tarmac.html) locally in a browser. It runs offline with sample data. The controls below the dashboard simulate eight scenarios and three visible screen sizes. Reset restarts the selected scenario. Nothing connects to a car or changes a device.

## Three ways to try it

1. **Make it easier to read.** In Connected, open **Settings → CarPlay → Layout**. Switch the sidebar to the right and choose Large. The example changes immediately. The real layout would change on the next connection. Resume CarPlay, then tap Tarmac to return.
2. **Keep the dashboard dark and the gauges bright.** Open **Display**, select Day, then enable Sunset to sunrise. In the evening example, Tarmac switches to Night while the CarPlay request stays Day. Switch to No GPS fix and try again to see the fallback.
3. **Recover without touching the radio.** Choose Black screen. This opens the phone view. Try restarting video, then choose Still black. Tarmac asks what the driver can see because the radio can acknowledge frames while its panel remains black.

## What changes

The previous dashboard presented CarPlay twice, repeated rail items as tiles and put a Display shortcut on a page called CarPlay Settings. Connecting an adapter changes the menu and replaces the shortcuts. Preparing a phone can mean three different things, from Bluetooth pairing to granting access to location history.

| Today | Proposed experience | Why |
| --- | --- | --- |
| Home, a navigation rail, shortcuts and a status footer | A clock, connection status, one primary action and three stable targets | The driver can learn where to reach. No version, device temperature, URLs or restart icon on Home. |
| Start, an unlabeled restart and Waiting for video | Pair iPhone, Start CarPlay or Resume CarPlay, based on what Tarmac knows | Describe the next action. Explain the wait and always provide an exit. |
| Settings, Network, System and the phone’s long Diagnostics page | Five settings groups shared by both surfaces | The same task keeps its name wherever it starts. |
| Perf appears and disappears with an adapter | This trip stays in place. Vehicle gauges appear inside it when available. | GPS-only drivers get a useful feature. Nobody loses their shortcuts. |
| A racing cluster, a trip page and a maintenance console with different styling | One type scale, one control style and one navigation pattern | Keep detailed readings for enthusiasts, with everyday driving as the default. |

## A drive from start to finish

**First connection.** Show Pair iPhone when the device is known to be new. Use the configured Bluetooth name in one instruction. Keep Wi-Fi on and accept the CarPlay prompt on the phone. No hotspot QR or trust request belongs in this flow. After the first successful session, offer automatic start for future drives. Preserve existing preferences and the Subaru profile’s manual start.

**Everyday start.** With auto-start enabled, show a short opportunity to **Stay in Tarmac**. Any deliberate dashboard action cancels the pending launch for this radio connection. The prototype uses five seconds. Compare that with the existing two seconds before changing the default. Start preparing the receiver immediately. Never add a timer to an explicit tap.

**Connected.** Give the iPhone the whole display. Its Tarmac app opens Home. One tap resumes from ordinary dashboard pages. Do not draw a dock on phone video. Keep an alternative way back if someone disables or customizes the Tarmac app icon. Keep the factory radio’s own Home control available.

**No phone or stalled connection.** Keep the dashboard useful. After Start, offer Back and Can’t connect. Show the next check for the last confirmed stage, such as “Turn on Wi-Fi and Bluetooth” or “Allow CarPlay on your iPhone.” A setup socket alone cannot establish that the driver saw CarPlay. Offer a deliberate retry without clearing pairings. Put disruptive restarts behind an explanation.

**While driving.** Keep CarPlay and a read-only trip available. Leave controls in place and mark setup actions When parked. If motion starts during setup, cancel pending trust codes, calibration and destructive confirmations. Return to the last safe view. Never switch into a setup task at a stoplight. Treat stale, conflicting or missing speed as unknown. Zero speed cannot establish Park. Require an explicit parked action for sensitive tasks and honor the underlying service checks. Validate this policy with real signals before shipping it.

**At a stop.** Show a small trip summary on the next visit to Tarmac. No modal over the map and no assumption that the Pi stays powered after ignition off. Keep history and routes in a trusted browser. An optional timer on This trip can suggest a stretch on a longer drive. It measures elapsed trip time, so it needs a reliable trip boundary.

## One settings map

The car handles short, reversible choices. The local phone site handles typing, detailed inspection and actions a driver may need when the car screen is unusable. Both use the same grouping and values. A shortcut opens the same destination as its Settings entry.

| Settings group | On the car | More on the phone |
| --- | --- | --- |
| **CarPlay** | Start automatically, Layout, Music quality | Exact size, frame rate, resolution cap, insets, decoder compatibility, assisted touch, return icon, logo and name |
| **Display** | Auto, Day, Night and the dashboard-only solar schedule. Show the effective mode and the CarPlay request separately. | Same controls, radio reading, source and fallback reason. Link to touch recovery. |
| **Phone access** | Pair an iPhone when disconnected. Join Wi-Fi, open settings, trust a browser or revoke access. | Rename hotspot or Bluetooth, forget this browser, review access and manage privacy. Keep a parked rename fallback on the display until the phone supports it. |
| **Troubleshooting** | Pick a symptom and see one next step. Connection, picture, touch or music. | Refresh picture, restart video, calibrate, inspect live audio and video, retrieve a connection report, then raw logs if needed |
| **About & updates** | Version, visible area, GPS availability, CPU temperature and maintenance status | Build, slot, service details, separate app and OS update flows, reset and recovery |

**This trip** is a separate destination. Show elapsed time, distance and average speed only when supported. A connected OBD adapter adds readings such as coolant, battery, fuel level and RPM. Use an unavailable state for missing readings. Keep unvalidated fuel range and economy estimates off the default Subaru screen. Move detailed sport gauges, acceleration history, fuel type, trouble-code tools and test alerts to an optional parked vehicle section. Require confirmation to clear codes. Preserve the critical alert path and return to the previous screen. Routine notices never interrupt directions.

**Feedback follows the setting.** Avoid a global Save and Restart button. Preview a choice locally, persist it, then acknowledge where it takes effect. For example, theme applies now, layout and music apply on the next connection, and a resolution cap or a renamed hotspot applies on the next boot. On write failure, restore the prior choice and explain what went wrong. Never silently reset a custom value. Map the three size presets to 85%, 100% and 125%. Preserve 75%, 115% and 150% as exact phone choices and display them as Custom on the car. The map example illustrates relative sizing. iOS controls the final layout.

### Phone access and recovery

- **Separate pairing, settings and trust.** Bluetooth pairs for CarPlay. An ordinary Wi-Fi code joins the hotspot. A settings link opens the local website. Only an explicit trust flow should issue a one-use private access code. Show one code at a time, explain what it grants, expire trust after two minutes and invalidate it on exit or replacement. Revoking browser access leaves Wi-Fi and CarPlay intact.
- **Keep phone tasks reachable.** A public deep link should open the requested section once connected. Keep credentials out of that link. Offer the numeric HTTPS fallback when local names fail, retain certificate verification and preserve the owner-code recovery flow. Never require a successful tap on the radio to fix bad touch mapping.
- **Make the recovery choice precise.** If the picture is soft, request a fresh frame during active projection. If it stays black after returning from the factory radio, keep Android Auto open and try restarting video once. If taps miss, begin calibration on the phone. Report that the command was sent, then ask whether it worked. A trusted browser can download a report if it did not.
- **Preserve access boundaries.** Today nearby hotspot clients can edit common settings and use display recovery. Trips, location, logs, vehicle diagnostics and maintenance require trust or recovery access. A new menu cannot impose a permission. Enforce any changes at the supervisor. Keep the recovery page functional with the settings service offline.
- **Keep updates parked.** Offer instructions and status in the car. Start checks and installs on the phone with stable external power and USB data disconnected. Explain the temporary hotspot loss, how to rejoin, and what happens after a failed trial. Block projection during maintenance and do not auto-launch when it finishes. See the [update flow](../REMOTE_UPDATES.md).

## What I’d build next

| Priority | Feature | Value and constraint |
| --- | --- | --- |
| Launch | **Stay in Tarmac** for one drive | A driver can use the dashboard without changing tomorrow’s startup behavior. Reuse the existing per-display-session cancellation. |
| Launch | **Trip without accessories** | Give everyone with usable radio GPS a distance and time view. The recorder already runs independently of OBD. Check stale fixes and trip splitting at traffic lights before promising reliable totals. |
| Launch | **Preview a larger layout** | Show a labeled example of size and sidebar changes before a reconnect. Keep exact settings on the phone. This needs no rendering of live phone video. |
| Next | **Remember this screen** | Save size, sidebar and insets per display, alongside a known-good configuration and one-tap restore on the phone. Ask before applying a new profile. Two cars can share the same display geometry. |
| Next | **Private drive** | Offer a visible way to pause route recording for a borrowed car. Start it before moving and resume at the next session. Enforce it in the recorder and every relevant log or export path. Define exactly what remains visible to a trusted user. |
| Experiment | **Where I parked** | While still connected and parked, save a fresh position, time and optional garage level to the trusted phone. Make the saved card work after the Pi loses power. Show location age, offer manual entry in garages and require consent before sharing with Maps. |
| Experiment | **Break reminders** | Test the quiet reminder shown in This trip. If drivers rarely return to Tarmac, omit it. Never interrupt navigation to promote it. |

I would defer a media launcher, an independent navigation stack and a home-screen widget editor. The iPhone already handles media and navigation. Making the bridge trustworthy when a phone is absent or projection fails is the better first investment.

## Visual and interaction rules

- **The landscape belongs to Home.** The road leads into the scene while the clock and action stay on a quiet background. Use the Tarmac road mark, Inter, dark blue surfaces and mint for primary actions. In Day, use light surfaces and dark teal. On task screens, use a plain canvas, a short title, aligned controls and a consistent Back position. The scenery carries no status information.
- **Design around the visible rectangle.** At 800 × 480, use a horizontal dock. The smaller Subaru offer leaves 616 × 480. The larger one hides 926 columns and leaves 994 × 1080. Stack the dock labels and stretch the main action on the taller display. Retain side margins in the transport and apply the existing touch offset once. Never lay out against the full 1920-pixel width.
- **Make touch forgiving.** Start with 56 logical pixels for primary hit areas and 20 for main labels on the 800-wide canvas. Measure the physical size and reach on the installed radio. Prefer whole-row targets. Give every icon a label or an unambiguous direction. No swipes, long presses, precision sliders or color-only states are required.
- **Fail gracefully.** Show the clock and date only with reliable local time. Use a connection prompt when time or time zone is unknown. Reject stale readings, show unavailable data explicitly and keep the last usable layout during a restart. Keep a non-interactive fallback frame for a missing dashboard process.

## How to get there

**1. Reorganize the existing UI first.** Split [the Slint file](../../dashboard-ui/ui/dashboard.slint) into a shell, shared controls and task screens. Preserve the software renderer, touch mapping, H.264 handoff and existing option keys. Use cached day and night illustrations at the required size. Render on changes and clock boundaries. Measure encode time, memory and input latency on the Zero 2 W against today’s dashboard. Keep this HTML as a separate design model.

**2. Connect the states.** Give [the dashboard controller](../../dashboard-ui/src/state.rs) a small, explicit set of session states. The [bridge](../../bridge-aa/src/aa_phone.c) clears its streaming marker when the dashboard opens, and a touch socket can exist before any picture arrives. Publish a distinct indication that a live session has delivered video and can resume. Clear it on teardown. Until then, say Open CarPlay when uncertain. The current waiting frame is cached. Extra waiting actions or changing copy need matching bridge input and frame handling. Preserve the fallback and calibration paths.

Read active summaries from the [trip recorder](../../bridge-aa/carplay-rx/settings/src/obd.rs) without exposing coordinates on Home. Separate GPS trip refresh from OBD connection state in [the UI loop](../../dashboard-ui/src/lib.rs). The recorder can currently close a GPS-only trip after 20 seconds of inactivity. Test urban stops and lost signals before choosing whether to join short segments. Keep units in storage unchanged.

**3. Match the phone.** Regroup [the settings page](../../bridge-aa/carplay-rx/assets/settings.html) around the same task names, add section links, and keep one source for each option. Coordinate updates from the phone and car so a stale form cannot overwrite newer changes. Retain the [supervisor’s authorization checks](../../supervisor/src/https.rs). Renaming radios from a phone, driving restrictions, profiles and private drives all need implementation beyond styling.

### Launch tests

Run the [dashboard checks](../DEVELOPMENT.md#focused-dashboard-tests) with revised navigation expectations. Add simulated cases for returning from projection, canceled auto-start, absent OBD, stale GPS, maintenance, movement during setup, expired codes and rollback of failed changes. Check long device names and both themes. Run receiver and supervisor tests for their respective changes.

Then repeat the [parked Subaru checks](../IMPREZA.md#parked-test). Verify projection return, all four edges of the visible area, daylight glare, night brightness, calibration, reconnects, audio and recovery from a blank screen. Test safe recovery on the phone with the car display completely unavailable.

Before launch, give five first-time users an uncoached parked trial. Aim for at least four to pair an iPhone, change the layout and find touch recovery without help. Everyone should be able to leave a waiting screen in one tap. Nobody should need to trust a browser just to pair, or accidentally grant private access. These are proposed acceptance criteria. No usability or in-car results are claimed.
