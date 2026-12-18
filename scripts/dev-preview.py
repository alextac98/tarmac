#!/usr/bin/env python3
"""Serve the projected dashboard on loopback with a disposable radio and settings."""
from contextlib import ExitStack
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import re
import runpy
import subprocess
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parents[1]
# Reuse the physics model without starting the desktop window or LAN server.
MultiJetSim = runpy.run_path(str(ROOT / "scripts/obd-sim.py"))["MultiJetSim"]
ASSETS = {
    "/": ("dashboard.html", "text/html"),
    "/dashboard.js": ("dashboard.js", "text/javascript"),
    "/displays.mjs": ("displays.mjs", "text/javascript"),
    "/radios.json": ("radios.json", "application/json"),
}


def validate_display(display):
    # A vehicle name never selects a device profile or a filesystem path.
    if not isinstance(display, list) or not all(type(v) is int for v in display):
        raise ValueError("Expected integer display dimensions")
    width, height, margin_w, margin_h = display
    if not (0 <= margin_w <= width - 320 and width <= 3840
            and 0 <= margin_h <= height - 240 and height <= 2160):
        raise ValueError("Invalid frame or margins")
    return width - margin_w, height - margin_h


class PreviewServer(ThreadingHTTPServer):
    def __init__(self, port):
        self.lock = threading.Lock()
        self.resources = ExitStack()
        self.session = None
        super().__init__(("127.0.0.1", port), Handler)

    def server_close(self):
        super().server_close()
        with self.lock:
            self.resources.close()

    def start(self, session):
        self.session = None
        self.resources.close()
        self.directory = Path(self.resources.enter_context(tempfile.TemporaryDirectory()))
        # Demo settings are independent of the selected display and Pi USB profile.
        (self.directory / "fuel-type.txt").write_text("petrol\n")
        (self.directory / "options.txt").write_text("auto_start=false\n")
        self.sim = None
        # Start on page load so T3 can open the page during the first build.
        self.worker = self.resources.enter_context(subprocess.Popen(
            ["cargo", "run", "--locked", "--manifest-path", "dashboard-ui/Cargo.toml",
             "--features", "browser-preview", "--", "--browser-preview", self.directory],
            cwd=ROOT, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        ))
        self.session = session

    def frame(self, display, night, obd, tap=None, scroll=None):
        path = self.directory
        (path / "video.sock.display").write_text(" ".join(map(str, display)))
        (path / "video.sock.night").write_text("1" if night else "0")
        if obd:
            now = time.monotonic()
            if self.sim is None:
                self.sim = MultiJetSim()
                self.sim.apply_control({"autopilot": True})
                self.last_step = now - 0.08
            sample = self.sim.step(min(now - self.last_step, 0.25))
            self.last_step = now
            (path / "obd.json").write_text(json.dumps(sample))
        elif self.sim is not None:
            self.sim = None
            (path / "obd.json").unlink(missing_ok=True)

        command = f"{tap[0]} {tap[1]}" if tap else ""
        if scroll is not None:
            command = f"scroll {scroll}"
        self.worker.stdin.write((command + "\n").encode())
        self.worker.stdin.flush()
        header = self.worker.stdout.readline()
        if not header:
            raise RuntimeError("Dashboard stopped. Check the build output and reload.")
        page, length = header.decode().split()
        image = self.worker.stdout.read(int(length))
        if len(image) != int(length):
            raise RuntimeError("Incomplete dashboard frame. Reload to restart.")
        return page, image


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def respond(self, kind, data, page=None):
        self.send_response(200)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("X-Frame-Options", "DENY")
        if page:
            self.send_header("X-Dashboard-Page", page)
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        if self.path not in ASSETS:
            return self.send_error(404)
        name, kind = ASSETS[self.path]
        self.respond(kind + "; charset=utf-8", (ROOT / "tooling" / name).read_bytes())

    def do_POST(self):
        if self.path not in ("/start", "/frame"):
            return self.send_error(404)
        # A loopback port forward can change the browser-facing port.
        host = self.headers.get("Host", "")
        if (not re.fullmatch(r"(?:localhost|127\.0\.0\.1|\[::1\])(?::[0-9]{1,5})?", host)
                or self.headers.get("Origin") not in (None, f"http://{host}", f"https://{host}")
                or self.headers.get("Content-Type") != "application/json"
                or self.headers.get("Sec-Fetch-Site", "same-origin") != "same-origin"):
            return self.send_error(403)
        try:
            length = int(self.headers.get("Content-Length", "0"))
            if not 0 < length <= 512:
                return self.send_error(400)
            data = json.loads(self.rfile.read(length))
            session = data["session"]
            display = data["display"]
            visible_w, visible_h = validate_display(display)
            grid = data.get("touchGrid")
            if grid is not None:
                if (not isinstance(grid, list) or len(grid) != 2
                        or not all(type(axis) is int and 2 <= axis <= 65535 for axis in grid)):
                    return self.send_error(400)
                display = display + grid
            night, obd, tap = data["night"], data["obd"], data.get("tap")
            if not isinstance(session, str) or not session:
                return self.send_error(400)
            if type(night) is not bool or type(obd) is not bool:
                return self.send_error(400)
            scroll = data.get("scroll")
            if scroll is not None and (tap is not None or type(scroll) is not int or abs(scroll) > 8192):
                return self.send_error(400)
            if tap is not None:
                if (not isinstance(tap, list) or len(tap) != 2
                        or not all(type(v) is int for v in tap)
                        or not 0 <= tap[0] < visible_w
                        or not 0 <= tap[1] < visible_h):
                    return self.send_error(400)
        except (KeyError, ValueError, TypeError):
            return self.send_error(400)
        try:
            with self.server.lock:
                if self.path == "/start":
                    self.server.start(session)
                # An older tab's telemetry timer must not drive a new session.
                if self.server.session != session:
                    return self.send_error(409, "Preview session ended")
                page, image = self.server.frame(display, night, obd, tap, scroll)
        except (OSError, RuntimeError) as error:
            print(f"Preview error: {error}", flush=True)
            return self.send_error(500, "Dashboard unavailable")
        self.respond("image/png", image, page)


def main():
    with PreviewServer(int(os.environ.get("PORT", "8089"))) as server:
        print(f"Tarmac dashboard available at http://127.0.0.1:{server.server_port}/", flush=True)
        try:
            server.serve_forever()
        except KeyboardInterrupt:
            pass


if __name__ == "__main__":
    main()
