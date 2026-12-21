#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Serve one local browser as the display for a Tarmac board or a test bridge."""
import argparse
from contextlib import ExitStack, contextmanager, suppress
import json
import os
from pathlib import Path
import re
import secrets
import signal
import socket
import ssl
import subprocess
import sys
import threading

from websockets.exceptions import ConnectionClosed
from websockets.protocol import State
from websockets.sync.server import serve

TOOLS = Path(__file__).resolve().parents[1] / "tooling"
sys.path.insert(0, str(TOOLS))
from head_unit import BUILD, ROOT, RESOLUTIONS, demo
from tarmac_usb import DeviceError, connected


def layouts():
    catalog = json.loads((TOOLS / "radios.json").read_text())
    for mode in catalog["standard"]:
        if tuple(mode[:2]) in RESOLUTIONS:
            yield dict(name="Full frame", mode=mode, grid=None)
    for radio in catalog["radios"]:
        for index, mode in enumerate(radio.get("modes", [])):
            if tuple(mode[:2]) in RESOLUTIONS:
                grid = radio.get("defaultTouchGrid") if index == 0 else None
                yield dict(name=radio["name"], mode=mode, grid=grid)


@contextmanager
def projection(certificate, layout, night):
    with ExitStack() as resources:
        if certificate:
            radio = resources.enter_context(connected(certificate))
        else:
            radio, directory = resources.enter_context(demo())
        radio.connect(layout["mode"], layout["grid"], night)
        try:
            dashboard = None
            if not certificate:
                # Wait for discovery so the first Slint frame fits the radio.
                dashboard = resources.enter_context(subprocess.Popen(
                    [BUILD / "target/debug/tarmac-dashboard", "--head-unit-preview", directory.relative_to(ROOT)],
                    cwd=ROOT))
                resources.callback(dashboard.terminate)
            yield radio, dashboard
        finally:
            with suppress(OSError, ValueError):
                radio.disconnect()


class HeadUnit:
    def __init__(self, certificate):
        self.certificate = certificate
        self.layouts = list(layouts())
        if certificate:
            # Calibration and layout profiles are keyed by canvas, crop and
            # touch grid. The browser sends visible pixels, even on a Subaru
            # where the physical radio advertises an 800 x 450 touch grid.
            for layout in self.layouts:
                w, h, x, y = layout["mode"]
                layout["grid"] = [w - x, h - y]
        self.lock = threading.Lock()
        self.stopping = threading.Event()
        self.token = secrets.token_urlsafe(24) if certificate else ""

    def request(self, connection, request):
        host = request.headers.get("Host", "")
        if not re.fullmatch(r"(?:127\.0\.0\.1|localhost|\[::1\])(?::[0-9]{1,5})?", host):
            return connection.respond(403, "Use the loopback URL.")
        if request.path == "/project":
            if request.headers.get("Origin") not in (f"http://{host}", f"https://{host}"):
                return connection.respond(403, "Same-origin connection required.")
            return None
        if request.path == "/":
            kind, body = "text/html", (TOOLS / "head-unit.html").read_text()
        elif request.path == "/head-unit.js":
            kind, body = "text/javascript", (TOOLS / "head-unit.js").read_text()
        elif request.path == "/layouts.json":
            kind, body = "application/json", json.dumps(dict(usb=bool(self.certificate), layouts=self.layouts))
        else:
            return connection.respond(404, "Not found")
        response = connection.respond(200, body)
        del response.headers["Content-Type"]
        response.headers["Content-Type"] = kind + "; charset=utf-8"
        response.headers["Cache-Control"] = "no-store"
        response.headers["X-Frame-Options"] = "DENY"
        response.headers["Referrer-Policy"] = "no-referrer"
        response.headers["Content-Security-Policy"] = (
            "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src data:; frame-ancestors 'none'")
        return response

    def handle(self, ws):
        try:
            self.session(ws)
        except ConnectionClosed:
            pass
        except (ValueError, OSError, subprocess.SubprocessError) as error:
            print(f"Head unit disconnected · {error}", file=sys.stderr)
            if isinstance(error, DeviceError):
                reason = str(error)
            elif isinstance(error, ssl.SSLCertVerificationError):
                reason = "Check the board’s public Android Auto certificate and its expiry."
            elif isinstance(error, PermissionError) or getattr(error, "errno", None) == 13:
                reason = "USB permission denied. Check the Tarmac device permissions."
            elif isinstance(error, TimeoutError):
                reason = "No reply from Tarmac. Check the cable and Android Auto credentials."
            else:
                reason = "Could not display Tarmac. Check the terminal and reconnect."
            with suppress(ConnectionClosed):
                ws.close(1011, reason)

    def session(self, ws):
        # Limit blocked writes to a stalled viewer without timing out reads
        # when the dashboard is idle. Linux also covers a zero TCP window.
        ws.socket.setsockopt(socket.IPPROTO_TCP, socket.TCP_USER_TIMEOUT, 2000)
        try:
            start = json.loads(ws.recv(timeout=10))
        except TimeoutError:
            ws.close(1008, "No start request received. Reload the page.")
            return
        if (not isinstance(start, dict) or start.get("token") != self.token
                or type(start.get("layout")) is not int or not 0 <= start["layout"] < len(self.layouts)
                or type(start.get("night")) is not bool):
            ws.close(1008, "Open the complete URL printed by the head unit command.")
            return
        # A reload can arrive while the old tab is finishing BYEBYE.
        if not self.lock.acquire(timeout=1.5):
            ws.close(1008, "Disconnect the other head unit tab first.")
            return
        try:
            if self.stopping.is_set() or ws.state is not State.OPEN:
                return
            with projection(self.certificate, self.layouts[start["layout"]], start["night"]) as (radio, dashboard):
                while not self.stopping.is_set():
                    if dashboard is not None and dashboard.poll() is not None:
                        raise OSError("Demo dashboard exited")
                    for _ in range(8):  # Service video even during a continuous drag.
                        try:
                            data = ws.recv(timeout=0)
                        except TimeoutError:
                            break
                        if data in ("day", "night"):
                            radio.light(data == "night")
                        else:
                            touch = json.loads(data)
                            if not isinstance(touch, list) or len(touch) != 3:
                                raise ValueError("Invalid touch report")
                            radio.touch(*touch)
                    radio.poll(ws.send)
        finally:
            self.lock.release()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--usb", type=Path, metavar="CERT",
                        help="use a USB board and verify it with its public Android Auto test-cert.pem")
    args = parser.parse_args()
    if args.usb and not args.usb.is_file():
        parser.error("Supply the board's public Android Auto certificate.")
    app = HeadUnit(args.usb)
    for sig in (signal.SIGTERM, signal.SIGHUP):
        signal.signal(sig, signal.default_int_handler)
    with serve(app.handle, "127.0.0.1", int(os.environ.get("PORT", "8090")),
               process_request=app.request, compression=None, max_size=256, close_timeout=1) as server:
        url = f"http://127.0.0.1:{server.socket.getsockname()[1]}/"
        if app.token:
            url += "#" + app.token
        print(f"Tarmac head unit available at {url}", flush=True)
        try:
            server.serve_forever()
        except KeyboardInterrupt:
            app.stopping.set()


if __name__ == "__main__":
    main()
