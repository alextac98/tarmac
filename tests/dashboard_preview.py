"""Exercise the local browser protocol with the real headless Slint worker."""
from http.client import HTTPConnection
import json
from pathlib import Path
import runpy
import struct
import threading
import time
import unittest

script = Path(__file__).resolve().parents[1] / "scripts/dev-preview.py"
PreviewServer = runpy.run_path(str(script))["PreviewServer"]


class BrowserPreviewTest(unittest.TestCase):
    def setUp(self):
        server = self.server = PreviewServer(0)
        self.addCleanup(server.server_close)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.shutdown)
        self.client = HTTPConnection(*server.server_address, timeout=600)
        self.addCleanup(self.client.close)
        self.client.request("GET", "/radios.json")
        self.catalog = json.loads(self.client.getresponse().read())
        self.radios = {r["id"]: r for r in self.catalog["radios"]}
        self.controls = dict(session="active", display=self.radios["starlink-116"]["modes"][0],
                             night=True, obd=False)

    def frame(self, page, tap=None, start=False, size=(994, 1080), scroll=None):
        data = json.dumps(dict(self.controls, tap=tap, scroll=scroll))
        self.client.request("POST", "/start" if start else "/frame", data,
                            {"Content-Type": "application/json"})
        reply = self.client.getresponse()
        png = reply.read()
        self.assertEqual(reply.status, 200)
        self.assertEqual(reply.getheader("X-Dashboard-Page"), page)
        self.assertTrue(png.startswith(b"\x89PNG\r\n\x1a\n"))
        self.assertEqual(struct.unpack(">II", png[16:24]), size)
        return png

    def test_dashboard(self):
        self.client.request("POST", "/start", "{}", {"Content-Type": "text/plain"})
        self.assertEqual(self.client.getresponse().status, 403)
        self.assertIsNone(self.server.session)
        self.frame("home", start=True)
        self.client.request("POST", "/frame", json.dumps(dict(self.controls, session="old")),
                            {"Content-Type": "application/json"})
        self.assertEqual(self.client.getresponse().status, 409)
        night = self.frame("settings", [809, 984])
        self.controls["night"] = False
        self.assertNotEqual(night, self.frame("settings"))
        self.frame("network", [115, 504])
        self.frame("keyboard", [416, 410])
        self.frame("keyboard", [75, 622])
        self.frame("network", [898, 996])
        saved = self.server.directory / "wifi-name.txt"
        self.assertEqual(saved.read_text().strip(), "Tarmac1")

        self.frame("pairing", [810, 73])
        self.frame("pairing")  # A timer refresh must keep the Back button active.
        self.frame("home", [209, 757])
        self.controls.update(display=self.radios["starlink-116"]["modes"][1], obd=True)
        self.frame("home", size=(616, 480))
        self.frame("perf", [308, 433], size=(616, 480))
        self.frame("home", [41, 35], size=(616, 480))
        self.frame("trip", [81, 433], size=(616, 480))
        self.frame("perf", [310, 442], size=(616, 480))
        self.controls.update(display=[800, 480, 0, 0], obd=False)
        self.frame("trip", size=(800, 480))
        self.frame("home", start=True, size=(800, 480))
        self.assertFalse(saved.exists())
        self.assertFalse((self.server.directory / "wifi-name.txt").exists())

    def test_gauges_shortcut_and_live_readings(self):
        self.controls.update(display=[800, 480, 0, 0])
        def frame(page, tap=None):
            return self.frame(page, tap, size=(800, 480))

        self.frame("home", start=True, size=(800, 480))
        data = self.server.directory / "obd.json"
        marker = self.server.directory / "video.sock.moving"
        data.write_text(json.dumps(dict(connected=False, gps=dict(speed_kmh=33))))
        offline = frame("home")
        frame("display", [400, 430])
        frame("home", [52, 43])
        sample = dict(connected=True, rpm=811, speed_kmh=0, battery_v=14.1,
                      coolant_c=88, fuel_level_pct=64, intake_c=26, g_lon=0, g_lat=0)
        data.write_text(json.dumps(sample))
        self.assertNotEqual(offline, frame("home"))
        idle = frame("perf", [400, 430])
        sample.update(speed_kmh=75, rpm=2510, oil_c=90, gear="3")
        data.write_text(json.dumps(sample))
        live = frame("perf")
        self.assertNotEqual(idle, live)
        sample.update(gear="4", power_hp=102, torque_nm=271, pedal_pct=42)
        data.write_text(json.dumps(sample))
        cluster = frame("perf")
        self.assertNotEqual(live, cluster)  # Sport readings on the same dials.
        self.assertNotEqual(cluster, frame("perf", [470, 108]))  # Records
        frame("perf", [208, 430])  # Switch engine scale.
        self.assertEqual((self.server.directory / "fuel-type.txt").read_text().strip(), "diesel")
        frame("perf", [626, 430])  # Reset performance.
        marker.touch()  # A motion report arrives immediately before the tap.
        frame("perf", [208, 430])
        self.assertEqual((self.server.directory / "fuel-type.txt").read_text().strip(), "diesel")
        marker.unlink()
        frame("perf")
        diagnostics = frame("perf", [656, 108])
        armed = frame("perf", [657, 433])
        self.assertNotEqual(armed, diagnostics)
        data.write_text(json.dumps(dict(sample, transport="sim")))
        simulated = frame("perf")
        self.assertEqual(simulated, frame("perf", [657, 433]))  # No Mode 04 in simulation.
        data.write_text(json.dumps(sample))
        self.assertEqual(diagnostics, frame("perf"))
        self.assertEqual(armed, frame("perf", [657, 433]))  # Requires a fresh confirmation.
        frame("home", [52, 43])
        self.assertNotEqual(diagnostics, frame("perf", [401, 435]))
        frame("perf", [656, 108])
        marker.touch()
        moving = frame("perf")
        self.assertNotEqual(moving, diagnostics)
        self.assertEqual(moving, frame("perf", [656, 108]))  # No diagnostic controls.
        frame("home", [52, 43])
        moving = frame("perf", [400, 430])
        marker.unlink()
        self.assertNotEqual(moving, frame("perf"))
        frame("home", [52, 43])
        frame("settings", [679, 430])
        frame("display", [83, 170])
        frame("home", [52, 43])
        frame("perf", [400, 430])
        data.unlink()
        frame("home")
        frame("display", [400, 430])
        frame("home", [52, 43])
        data.write_text(json.dumps(sample))
        frame("home")
        frame("perf", [400, 430])

    def test_trust_and_forget_in_preview(self):
        self.controls.update(display=[800, 480, 0, 0])
        def frame(page, tap=None):
            return self.frame(page, tap, start=tap is None, size=(800, 480))

        frame("home")
        frame("settings", [669, 432])
        frame("network", [90, 302])
        frame("network", [748, 432])
        frame("consent", [320, 366])
        frame("trust", [591, 425])
        frame("trust", [599, 428])  # Replace the code.
        frame("network", [253, 427])
        frame("forget", [607, 431])
        frame("network", [231, 435])  # Cancel before confirming.
        prompt = frame("forget", [607, 431])
        self.assertNotEqual(prompt, frame("forget", [598, 435]))
        frame("network", [239, 435])
        self.assertFalse((self.server.directory / "trust.sock").exists())

    def test_saved_layout_stays_with_screen(self):
        self.controls.update(display=[800, 480, 0, 0])

        def frame(page, tap=None, size=(800, 480)):
            return self.frame(page, tap, size=size)

        self.frame("home", start=True, size=(800, 480))
        folder = self.server.directory
        options = folder / "options.txt"
        options.write_text("scale_percent=115\nsidebar=bottom\ninset_top=17\n")
        frame("settings", [665, 424])
        frame("settings", [646, 344])
        profile, = folder.glob("layout-v1-*.txt")
        self.assertIn("inset_top=17", profile.read_text())
        custom = frame("layout", [326, 415])
        frame("layout", [547, 186])
        large = frame("layout", [555, 357])
        self.assertNotEqual(custom, large)
        self.assertIn("sidebar=right", profile.read_text())
        self.assertIn("scale_percent=125", profile.read_text())
        self.assertIn("scale_percent=115", options.read_text())
        self.controls.update(display=[800, 480, 184, 0])
        frame("layout", size=(616, 480))
        frame("layout", [317, 210], size=(616, 480))
        self.assertIn("sidebar=right", profile.read_text())
        self.controls.update(display=[800, 480, 0, 0])
        self.assertIn("sidebar=left", options.read_text())
        frame("layout")
        frame("layout", [555, 285])
        self.assertIn("scale_percent=85", profile.read_text())
        self.assertIn("sidebar=right", profile.read_text())
        self.assertIn("scale_percent=115", options.read_text())
        frame("settings", [47, 46])
        frame("profile", [322, 344])
        frame("settings", [196, 431])
        self.assertTrue(profile.exists())
        frame("profile", [322, 344])
        frame("settings", [590, 431])
        self.assertFalse(profile.exists())

    def open_settings(self):
        self.controls.update(display=[800, 480, 0, 0])
        self.frame("home", start=True, size=(800, 480))

        def frame(page, tap=None, scroll=None):
            return self.frame(page, tap, size=(800, 480), scroll=scroll)

        frame("settings", [669, 432])
        return frame

    def test_motion_lock_controls_setup_trips_and_vehicle_tabs(self):
        frame = self.open_settings()
        folder = self.server.directory
        lock = folder / "motion-lock.txt"
        marker = folder / "video.sock.moving"
        frame("system", [94, 428])
        frame("system", scroll=3000)
        frame("system", [666, 226])
        self.assertEqual(lock.read_text(), "false")
        self.assertEqual((folder / "options.txt").read_text(), "auto_start=false\n")

        marker.touch()
        frame("system")
        frame("settings", [94, 113])
        frame("settings", [650, 115])
        self.assertIn("auto_start=true", (folder / "options.txt").read_text())
        frame("home", [52, 44])
        frame("trip", [111, 431])
        frame("trip", [185, 427])
        self.assertTrue((folder / "private-drive").exists())
        frame("home", [52, 44])
        (folder / "obd.json").write_text('{"connected":true,"speed_kmh":45}')
        frame("home")
        frame("perf", [400, 430])
        frame("perf", [470, 108])
        frame("perf", [208, 430])
        self.assertEqual((folder / "fuel-type.txt").read_text().strip(), "diesel")
        frame("home", [52, 44])
        frame("settings", [669, 432])
        frame("system", [94, 428])
        frame("system", scroll=3000)
        frame("home", [666, 226])  # Re-enabling takes effect on this tap.
        self.assertEqual(lock.read_text(), "true")
        self.assertTrue(marker.exists())
        frame("home", [669, 432])

    def test_inline_controls_and_device_summary(self):
        frame = self.open_settings()
        folder = self.server.directory
        options = folder / "options.txt"
        frame("settings", [650, 115])
        self.assertIn("auto_start=true", options.read_text())
        frame("settings", [290, 115])
        self.assertIn("auto_start=false", options.read_text())
        frame("settings", [630, 185])
        self.assertIn("pcm_music=true", options.read_text())
        frame("settings", [490, 185])
        self.assertIn("pcm_music=false", options.read_text())
        frame("settings", [656, 338])
        profile, = folder.glob("layout-v1-*.txt")
        frame("settings", [656, 338])  # The layout is identical, so nothing to discard.
        self.assertFalse(profile.exists())

        top = frame("system", [94, 428])
        self.assertEqual(top, frame("system", scroll=-8192))
        options.write_text("assist_buttons=false\n")
        direct = frame("system")
        self.assertNotEqual(top, direct)
        middle = frame("system", scroll=350)
        self.assertNotEqual(direct, middle)
        bottom = frame("system", scroll=8192)
        self.assertNotEqual(middle, bottom)
        self.assertEqual(bottom, frame("system", scroll=200))
        self.assertEqual(direct, frame("system", scroll=-8192))
        frame("system", [750, 435])
        frame("display", [102, 174])
        frame("touch", [97, 238])
        self.assertEqual(direct, frame("system", [94, 428]))
        frame("home", [54, 45])  # Back exits the whole menu, regardless of tab changes.

    def test_device_touch_grid_tracks_the_display(self):
        self.frame("home", start=True)
        self.frame("settings", [809, 984])
        unknown = self.frame("system", [114, 719])
        self.controls["touchGrid"] = self.radios["starlink-116"]["defaultTouchGrid"]
        self.assertNotEqual(unknown, self.frame("system"))
        self.assertEqual((self.server.directory / "video.sock.display").read_text(),
                         "1920 1080 926 0 800 450")
        del self.controls["touchGrid"]
        self.assertEqual(unknown, self.frame("system"))

    def test_invalid_frame_input(self):
        for data in [{"scroll": True}, {"scroll": 1.5}, {"scroll": -8193},
                     {"scroll": "down"}, {"scroll": 50, "tap": [5, 5]},
                     {"touchGrid": [800]}, {"touchGrid": [800, True]}, {"touchGrid": [0, 65536]}]:
            self.client.request("POST", "/start", json.dumps(dict(self.controls, **data)),
                                {"Content-Type": "application/json"})
            self.assertEqual(self.client.getresponse().status, 400)
        self.assertIsNone(self.server.session)

    def test_carplay_settings_and_reset(self):
        frame = self.open_settings()
        folder = self.server.directory
        options = folder / "options.txt"
        profile = folder / "layout-v1-800-480-0-0-0-0.txt"
        # Read the current phone settings, including non-preset pixel values.
        profile.write_text("inset_top=17\ninset_bottom=197\nsidebar=right\nscale_percent=75\n")
        frame("display", [94, 173])
        initial = frame("display", [748, 432])
        options.write_text("fps=10\nmax_resolution=480\nassist_buttons=false\n")
        self.assertNotEqual(initial, frame("display"))
        frame("display", [523, 176])
        frame("display", [380, 317])
        frame("display", [665, 385])
        for key in ["max_resolution=720", "fps=15", "h264_poc2=0", "assist_buttons=false"]:
            self.assertIn(key, options.read_text())
        frame("display", scroll=800)
        frame("display", [565, 346])
        frame("display", [661, 431])
        self.assertIn("inset_top=18", profile.read_text())
        self.assertIn("inset_bottom=200", profile.read_text())
        frame("display", [260, 346])
        self.assertIn("inset_top=auto", profile.read_text())
        self.assertNotIn("inset", options.read_text())
        frame("settings", [93, 111])
        frame("settings", scroll=340)
        original = options.read_text()
        frame("settings", [661, 202])
        frame("settings", [661, 275])
        frame("settings", [661, 348])
        wheel = folder / "phone-play-pause.txt"
        calls = folder / "pcm-calls.txt"
        voice = folder / "voice-calls.txt"
        self.assertEqual(voice.read_text(), "true")
        self.assertEqual(wheel.read_text(), "false")
        self.assertEqual(calls.read_text(), "true")
        self.assertEqual(original, options.read_text())
        frame("settings", scroll=8192)
        frame("hide-app", [668, 280])
        frame("settings", [234, 429])
        self.assertNotIn("return_button", options.read_text())
        frame("hide-app", [668, 280])
        frame("settings", [617, 429])
        self.assertIn("return_button=false", options.read_text())
        frame("settings", [668, 280])
        self.assertIn("return_button=true", options.read_text())
        app = folder / "app-name.txt"
        app.write_text("Road")
        frame("keyboard", [273, 357])
        frame("keyboard", [56, 163])
        frame("settings", [696, 428])
        self.assertEqual(app.read_text().strip(), "Road1")
        frame("keyboard", [273, 357])
        app.write_text("Updated from phone")
        frame("keyboard", [696, 428])
        self.assertEqual(app.read_text(), "Updated from phone")
        frame("settings", [54, 45])
        upload = (script.parents[1] / "bridge-aa/carplay-rx/assets/car.png").read_bytes()
        (folder / "logo.png").write_bytes(upload)
        frame("icons", [305, 425])
        frame("icons", [305, 193])
        self.assertEqual((folder / "app-icon.txt").read_text(), "day")
        frame("icons", [483, 193])
        self.assertEqual((folder / "app-icon.txt").read_text(), "night")
        frame("icons", [686, 193])
        self.assertEqual((folder / "app-icon.txt").read_text(), "upload")
        self.assertEqual((folder / "logo.png").read_bytes(), upload)
        frame("join", [300, 386])
        frame("web", [463, 426])
        for page in ["join", "icons", "settings"]:
            frame(page, [54, 45])
        frame("system", [100, 429])
        frame("system", scroll=3000)
        frame("reset", [314, 412])
        frame("system", [204, 427])
        self.assertTrue(options.exists() and profile.exists())
        preserved = ["wifi-name.txt", "bluetooth-name.txt", "layout-v1-800-480-0-32-0-0.txt",
                     "touch-v1-800x480-0x0-0x0.txt"]
        for name in preserved + ["logo.png", "dashboard-solar.txt", "dashboard-season.txt", "name.txt"]:
            (folder / name).write_text("fixture")
        frame("reset", [314, 412])
        frame("system", [592, 431])
        for path in [options, profile, app, wheel, calls, voice, folder / "app-icon.txt", folder / "logo.png",
                     folder / "dashboard-solar.txt", folder / "dashboard-season.txt", folder / "name.txt"]:
            self.assertFalse(path.exists(), path.name)
        for name in preserved:
            self.assertEqual((folder / name).read_text(), "fixture")

    def test_subaru_wifi_keyboard_stays_below_network_details(self):
        self.frame("home", start=True)
        self.frame("settings", [809, 984])
        self.frame("system", [115, 689])
        self.frame("system", scroll=3000)
        initial = self.frame("station", [439, 823])
        field = self.frame("keyboard", [251, 434])
        # On the cropped STARLINK display the old stretched keyboard
        # put the first digit here. The selected network now occupies it.
        self.assertEqual(field, self.frame("keyboard", [75, 300]))
        self.assertNotEqual(field, self.frame("keyboard", [75, 622]))
        self.assertEqual(field, self.frame("keyboard", [902, 908]))
        for x in range(75, 810, 95):
            self.frame("keyboard", [x, 622])
        self.assertNotEqual(initial, self.frame("station", [856, 1001]))

    def test_maintenance_wifi_in_preview(self):
        self.controls.update(display=[800, 480, 0, 0])
        self.frame("home", start=True, size=(800, 480))

        def frame(page, tap=None):
            return self.frame(page, tap, size=(800, 480))

        frame("settings", [669, 432])
        frame("system", [95, 429])
        self.frame("system", size=(800, 480), scroll=3000)
        top = frame("station", [331, 295])
        self.assertNotEqual(top, frame("station", [749, 307]))  # More networks
        self.assertEqual(top, frame("station", [697, 45]))  # Scan again
        password = frame("keyboard", [254, 247])  # Pick the first SSID
        first = frame("keyboard", [56, 165])
        frame("keyboard", [701, 423])  # A one-character password is rejected.
        self.assertEqual(password, frame("keyboard", [719, 109]))  # Clear
        self.assertEqual(first, frame("keyboard", [224, 165]))  # Different digit, same mask
        self.assertEqual(first, frame("keyboard", [610, 105]))  # No plaintext in cached frames
        second = frame("keyboard", [55, 165])
        self.assertNotEqual(first, second)
        self.assertEqual(first, frame("keyboard", [724, 370]))  # Backspace
        shifted = frame("keyboard", [80, 367])
        self.assertNotEqual(shifted, first)
        self.assertEqual(second, frame("keyboard", [59, 242]))  # Shift released
        symbols = frame("keyboard", [77, 430])
        self.assertNotEqual(symbols, second)
        for x in [64, 157, 259, 348, 450, 531]:
            frame("keyboard", [x, 169])
        saved = frame("station", [700, 430])
        self.assertNotEqual(saved, top)
        frame("station", [560, 117])  # Retest the saved network
        frame("forget-station", [719, 117])
        frame("station", [204, 426])
        frame("forget-station", [719, 117])
        self.assertEqual(top, frame("station", [604, 429]))
        frame("keyboard", [691, 188])  # Manual entry still works
        frame("keyboard", [701, 423])  # A blank SSID is rejected.
        frame("keyboard", [139, 232])
        frame("keyboard", [701, 423])
        for x in range(56, 650, 75):
            frame("keyboard", [x, 165])
        frame("station", [700, 430])
        frame("keyboard", [255, 248])
        frame("station", [54, 45])
        for name in ["trust.sock", "station.conf", "ssid-name.txt", "password-name.txt"]:
            self.assertFalse((self.server.directory / name).exists())

    def test_touch_and_video_recovery(self):
        frame = self.open_settings()
        folder = self.server.directory
        frame("touch", [90, 239])
        frame("touch", [666, 115])
        self.assertIn("assist_buttons=false", (folder / "options.txt").read_text())
        initial = frame("calibrate", [294, 205])
        first = frame("calibrate", [401, 428])
        second = frame("calibrate", [100, 80])
        third = frame("calibrate", [699, 80])
        self.assertEqual(len({initial, first, second, third}), 4)
        frame("calibrate", [400, 399])
        frame("clear-touch", [195, 430])
        frame("calibrate", [195, 430])
        frame("clear-touch", [195, 430])
        self.assertEqual(initial, frame("calibrate", [598, 433]))
        frame("touch", [54, 45])
        automatic = frame("mapping", [320, 260])
        visible = frame("mapping", [665, 161])
        shifted = frame("mapping", [708, 300])
        self.assertNotEqual(visible, shifted)
        trial = frame("mapping", [381, 432])
        self.assertNotEqual(shifted, trial)
        self.assertEqual(automatic, frame("mapping", [185, 431]))
        frame("mapping", [665, 161])
        frame("mapping", [708, 300])
        frame("mapping", [381, 432])
        self.assertEqual(shifted, frame("mapping", [580, 431]))
        frame("touch", [54, 45])
        frame("help", [98, 365])
        frame("touch", [305, 235])
        frame("help", [98, 365])
        before = frame("picture", [305, 173])
        self.assertNotEqual(before, frame("picture", [291, 127]))
        (folder / "video.sock.resumable").touch()
        frame("picture")
        frame("pairing", [291, 115])
        self.assertFalse((folder / "video.sock.control").exists())
        self.assertFalse(list(folder.glob("touch-v1-*")))

    def test_gps_trip_privacy_motion_and_waiting_help(self):
        self.controls.update(display=[800, 480, 0, 0])
        self.frame("home", start=True, size=(800, 480))

        def frame(page, tap=None):
            return self.frame(page, tap, size=(800, 480))

        folder = self.server.directory
        empty = frame("trip", [105, 428])
        trip = dict(id="one", distance_km=17, duration_s=5400, avg_speed_kmh=36)
        (folder / "obd.json").write_text(json.dumps(dict(connected=False, active_trip=trip)))
        self.assertNotEqual(empty, frame("trip"))
        off = frame("trip")
        self.assertNotEqual(off, frame("trip", [531, 439]))
        frame("trip", [185, 427])
        self.assertTrue((folder / "private-drive").is_file())
        frame("trip", [185, 427])
        self.assertFalse((folder / "private-drive").exists())
        frame("home", [52, 44])
        frame("pairing", [144, 306])
        frame("connection", [570, 409])
        frame("restart", [180, 431])
        marker = folder / "video.sock.moving"
        marker.touch()
        frame("home")
        frame("home", [678, 431])
        frame("trip", [111, 431])
        marker.unlink()
        frame("trip")
        frame("home", [52, 44])
        frame("settings", [678, 431])
        frame("network", [90, 300])
        frame("network", [748, 432])
        frame("consent", [320, 366])
        frame("trust", [591, 425])
        marker.touch()
        frame("home")
        marker.unlink()
        frame("home")

    def test_loopback_forwarding(self):
        def post(host, origin):
            headers = {"Host": host, "Origin": origin, "Content-Type": "application/json"}
            self.client.request("POST", "/frame", json.dumps(self.controls), headers)
            response = self.client.getresponse()
            response.read()
            return response.status

        # A forwarded same-origin request reaches session validation.
        self.assertEqual(post("localhost:9001", "http://localhost:9001"), 409)
        self.assertEqual(post("localhost:9001", "http://localhost:9002"), 403)
        self.assertEqual(post("localhost.example:9001", "http://localhost.example:9001"), 403)
        self.assertIsNone(self.server.session)

    def test_seasonal_backgrounds_follow_calendar_and_preserve_carplay(self):
        self.controls.update(display=[800, 480, 0, 0])

        def frame(page, tap=None):
            return self.frame(page, tap, size=(800, 480))

        # The preview starts on December 17.
        winter = self.frame("home", start=True, size=(800, 480))
        folder = self.server.directory
        options = folder / "options.txt"
        saved = options.read_bytes()
        choice = folder / "dashboard-season.txt"
        self.assertFalse(choice.exists())
        pairing = frame("pairing", [144, 306])
        frame("home", [170, 414])
        frame("display", [400, 430])
        frame("background", [660, 294])
        # Switching Automatic off pins today's scene across a season change.
        clock = folder / "video.sock.clock"
        pinned = frame("background", [730, 115])
        self.assertEqual(choice.read_text(), "winter")
        uptime = Path("/proc/uptime").read_text().split(".")[0]
        clock.write_text(f"1773572880 {uptime}")  # March
        self.assertEqual(frame("background"), pinned)
        frame("background", [730, 115])
        self.assertEqual(choice.read_text(), "auto")
        frame("background", [730, 115])
        self.assertEqual(choice.read_text(), "spring")
        clock.unlink()
        for season, point in [("winter", [150, 230]), ("spring", [550, 230]),
                              ("fall", [550, 390]), ("summer", [150, 390])]:
            frame("background", point)
            self.assertEqual(choice.read_text(), season)
        frame("display", [52, 43])
        summer = frame("home", [52, 43])
        self.assertNotEqual(summer, winter)
        self.assertNotEqual(frame("pairing", [144, 306]), pairing)
        frame("home", [170, 414])
        frame("display", [400, 430])
        frame("background", [300, 294])
        frame("background", [730, 115])
        self.assertEqual(choice.read_text(), "auto")
        frame("display", [52, 43])
        restored = frame("home", [52, 43])
        self.assertNotEqual(restored, summer)
        self.assertEqual(frame("pairing", [144, 306]), pairing)
        frame("home", [170, 414])
        self.controls["night"] = False
        self.assertNotEqual(frame("home"), restored)

        # Phone edits take effect immediately. Compare auto and pinned scenes
        # with the same clock/date so a text change can't mask the wrong art.
        for season, epoch in [("spring", 1773572880), ("summer", 1782043920),
                              ("fall", 1792266120), ("winter", 1797536520)]:
            uptime = Path("/proc/uptime").read_text().split(".")[0]
            clock.write_text(f"{epoch} {uptime}")
            expected = frame("home")
            choice.write_text(season)
            self.assertEqual(frame("home"), expected, season)
            choice.write_text("winter" if season != "winter" else "summer")
            self.assertNotEqual(frame("home"), expected, season)
            choice.write_text("auto")
        self.assertEqual(options.read_bytes(), saved)
        self.assertFalse((folder / "dashboard-solar.txt").exists())
        self.assertFalse((folder / "dashboard-season-date.txt").exists())

    def test_sunset_switch_preserves_carplay_and_updates_pairing(self):
        self.frame("home", start=True)
        night = self.frame("pairing", [440, 778])
        self.controls["night"] = False
        day = self.frame("pairing")
        self.assertNotEqual(day, night)
        self.frame("home", [209, 757])
        self.frame("display", [505, 966])
        self.frame("display", [565, 220])  # Explicit Day for CarPlay.
        options = self.server.directory / "options.txt"
        saved = options.read_text()
        self.assertIn("theme=day", saved)
        solar = self.server.directory / "dashboard-solar.txt"
        waiting = self.frame("display", [820, 304])
        self.assertEqual(solar.read_text(), "true")
        self.assertEqual(options.read_text(), saved)
        fix = self.server.directory / "video.sock.gps.json"

        def position(utc):
            fix.write_text(json.dumps(dict(lat=47.61, lon=-122.33, ts=int(time.time()), gps_utc=utc)))

        # Seattle at midday, then after sunset. The radio stays on Day.
        position(1797540000)
        noon = self.frame("display")
        self.assertNotEqual(waiting, noon)
        position(1797559200)
        self.assertNotEqual(self.frame("display"), noon)
        self.assertEqual(self.frame("pairing", [810, 73]), night)
        position(1797540000)
        self.assertEqual(self.frame("pairing"), day)
        position(1797559200)
        self.assertEqual(self.frame("pairing"), night)
        fix.unlink()
        self.assertEqual(self.frame("pairing"), day)
        self.frame("home", [209, 757])
        self.frame("display", [505, 966])
        position(1797559200)
        self.frame("display", [820, 304])
        self.assertEqual(solar.read_text(), "false")
        self.assertEqual(options.read_text(), saved)
        self.assertEqual(self.frame("pairing", [810, 73]), day)

    def test_radio_and_custom_geometry(self):
        self.controls.update(display=self.radios["uconnect-vp2"]["modes"][0])
        self.frame("home", start=True, size=(800, 448))
        self.frame("settings", [681, 401], size=(800, 448))
        self.controls.update(display=self.catalog["standard"][0])
        self.frame("settings", size=(1280, 720))
        self.controls.update(display=[1024, 600, 0, 0])
        self.frame("settings", size=(1024, 600))
        self.frame("home", [54, 62], size=(1024, 600))
        # A custom display can hide pixels on both axes. Taps are relative
        # to the visible image, even for the waiting screen's Back button.
        self.controls.update(display=[1200, 800, 400, 320])
        self.frame("home", size=(800, 480))
        self.frame("pairing", [142, 304], size=(800, 480))
        self.frame("home", [170, 414], size=(800, 480))
        self.controls.update(display=[1080, 1920, 0, 0])
        self.frame("home", size=(1080, 1920))
        self.controls.update(display=self.radios["starlink-116"]["modes"][0])
        self.frame("home")

    def test_invalid_displays_do_not_start_a_worker(self):
        for display in ("missing", {}, [320], [320, 240, 0], [800, 480, 0, 0, 0],
                        [-1, 480, 0, 0], [800, 2161, 0, 0], [3841, 720, 0, 0],
                        [800.5, 480, 0, 0], [800, 480, 0, False], [800, 480, -1, 0],
                        [800, 480, 481, 0], [800, 480, 0, 241]):
            with self.subTest(display=display):
                self.client.request("POST", "/start", json.dumps(dict(self.controls, display=display)),
                                    {"Content-Type": "application/json"})
                self.assertEqual(self.client.getresponse().status, 400)
        self.assertIsNone(self.server.session)


if __name__ == "__main__":
    unittest.main()
