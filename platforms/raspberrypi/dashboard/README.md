# Tarmac dashboard for Raspberry Pi

Android Auto starts on the Tarmac menu. **Start CarPlay** activates the
hotspot if needed, starts the wireless receiver and shows connection
instructions. Select **Tarmac** in the iPhone's Bluetooth settings unless
you have set a custom name. **Back to menu** returns to the dashboard.
The car tile in CarPlay also opens the menu, as does disconnecting the phone.
Tap the radio tile to request the head unit's native display. The head unit
decides whether to accept that request.

Use **Settings** to change the CarPlay bar position, appearance and frame
rate. **Restart CarPlay** restarts the wireless receiver while Android Auto
stays connected. **Network** lets you rename the hotspot and Bluetooth device.
Both default to `Tarmac`. The Wi-Fi name applies on the next hotspot activation
and the Bluetooth name on the next receiver start. Use 1–32 ASCII letters,
numbers, spaces, dots, underscores or hyphens, starting with a letter or number.

Use the [Pi OS settings tunnel](../../../docs/INSTALL.md#7-settings-and-diagnostics) to upload the logo. The receiver supplies 120, 180 and 256 px PNGs in the CarPlay manufacturer artwork array. After saving, use **Restart CarPlay** to open a new session that advertises the new artwork. `journalctl -u carfluxoid-radio | grep CP_OEM_ARTWORK` reports whether the receiver loaded the custom file or used the bundled one, with a digest prefix and the advertised sizes.

If the car tile still shows the previous image, open **Settings → General → CarPlay** on the iPhone, select Tarmac or your saved device name, and tap **Forget This Car**. Pair the device again and accept CarPlay. [Apple’s guide to pairing CarPlay again](https://support.apple.com/105109)

The USB bridge subscribes to the controls the head unit advertises and Tarmac can relay. To check the connection, try the controls with CarPlay open, then run `sudo grep -E 'AA_INPUT_BINDING_STATUS|AA_BUTTON|AA_AXIS' /run/carfluxoid/session.log` before unplugging the Pi. `status=0` confirms the subscription and `forwarded=1` confirms delivery to the local CarPlay receiver socket. For directional and rotary controls in the Google DHU, set both `touch = true` and `controller = true` in its configuration. The DHU's `focus nav` command only reports focus, and its `keycode navigation` and `keycode media` app shortcuts have no CarPlay mapping.

The Pi service renders a new frame when the contents or negotiated resolution change. Those frames reuse the H.264 configuration of the known waiting assets. Touch events reach the dashboard only while it is displayed. When resuming CarPlay the bridge requests a new IDR before sending dependent pictures. Installations without a configured dashboard keep their original connection screen and native return path.

The default renderer uses Rust, Slint and FFmpeg. The Python and Pillow
implementation is a legacy fallback. When **Start CarPlay automatically**
is enabled, touching a menu control during the two-second startup delay
cancels automatic projection for that session.
