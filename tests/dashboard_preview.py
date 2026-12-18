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

    def frame(self, page, tap=None, start=False, size=(994, 1080)):
        data = json.dumps(dict(self.controls, tap=tap))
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
        night = self.frame("settings", [52, 160])
        self.controls["night"] = False
        self.assertNotEqual(night, self.frame("settings"))
        self.frame("network", [52, 270])
        self.frame("keyboard", [260, 120])
        self.frame("keyboard", [166, 172])
        self.frame("network", [898, 430])
        saved = self.server.directory / "wifi-name.txt"
        self.assertEqual(saved.read_text().strip(), "Tarmac1")

        self.frame("pairing", [52, 1035])
        self.frame("pairing")  # A timer refresh must keep the Back button active.
        self.frame("home", [209, 757])
        self.controls.update(display=self.radios["starlink-116"]["modes"][1], obd=True)
        self.frame("home", size=(616, 480))
        self.frame("perf", [32, 86], size=(616, 480))
        self.controls.update(display=[800, 480, 0, 0], obd=False)
        self.frame("home", size=(800, 480))
        self.frame("home", start=True, size=(800, 480))
        self.assertFalse(saved.exists())
        self.assertFalse((self.server.directory / "wifi-name.txt").exists())

    def test_trust_and_forget_in_preview(self):
        self.controls.update(display=[800, 480, 0, 0])
        def frame(page, tap=None):
            return self.frame(page, tap, start=tap is None, size=(800, 480))

        frame("home")
        frame("network", [42, 216])
        frame("trust", [244, 382])
        frame("trust", [599, 390])  # Replace the code.
        frame("network", [253, 390])
        frame("forget", [607, 385])
        frame("network", [231, 435])  # Cancel before confirming.
        prompt = frame("forget", [607, 385])
        self.assertNotEqual(prompt, frame("forget", [598, 435]))
        frame("network", [239, 435])
        self.assertFalse((self.server.directory / "trust.sock").exists())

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

    def test_sunset_switch_preserves_carplay_and_updates_pairing(self):
        self.frame("home", start=True)
        night = self.frame("pairing", [52, 1035])
        self.controls["night"] = False
        day = self.frame("pairing")
        self.assertNotEqual(day, night)
        self.frame("home", [209, 757])
        self.frame("settings", [52, 160])
        self.frame("settings", [800, 282])  # Explicit Day for CarPlay.
        options = self.server.directory / "options.txt"
        saved = options.read_text()
        self.assertIn("theme=day", saved)
        solar = self.server.directory / "dashboard-solar.txt"
        waiting = self.frame("settings", [412, 282])
        self.assertEqual(solar.read_text(), "true")
        self.assertEqual(options.read_text(), saved)
        fix = self.server.directory / "video.sock.gps.json"

        def position(utc):
            fix.write_text(json.dumps(dict(lat=47.61, lon=-122.33, ts=int(time.time()), gps_utc=utc)))

        # Seattle at midday, then after sunset. The radio stays on Day.
        position(1797540000)
        noon = self.frame("settings")
        self.assertNotEqual(waiting, noon)
        position(1797559200)
        self.assertNotEqual(self.frame("settings"), noon)
        self.assertEqual(self.frame("pairing", [52, 1035]), night)
        position(1797540000)
        self.assertEqual(self.frame("pairing"), day)
        position(1797559200)
        self.assertEqual(self.frame("pairing"), night)
        fix.unlink()
        self.assertEqual(self.frame("pairing"), day)
        self.frame("home", [209, 757])
        self.frame("settings", [52, 160])
        position(1797559200)
        self.frame("settings", [412, 282])
        self.assertEqual(solar.read_text(), "false")
        self.assertEqual(options.read_text(), saved)
        self.assertEqual(self.frame("pairing", [52, 1035]), day)

    def test_radio_and_custom_geometry(self):
        self.controls.update(display=self.radios["uconnect-vp2"]["modes"][0])
        self.frame("home", start=True, size=(800, 448))
        self.frame("settings", [42, 125], size=(800, 448))
        self.controls.update(display=self.catalog["standard"][0])
        self.frame("settings", size=(1280, 720))
        self.controls.update(display=[1024, 600, 0, 0])
        self.frame("settings", size=(1024, 600))
        self.frame("home", [54, 62], size=(1024, 600))
        # A custom display can hide pixels on both axes. Taps are relative
        # to the visible image, even for the waiting screen's Back button.
        self.controls.update(display=[1200, 800, 400, 320])
        self.frame("home", size=(800, 480))
        self.frame("pairing", [42, 440], size=(800, 480))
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
