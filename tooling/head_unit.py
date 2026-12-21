# SPDX-License-Identifier: GPL-3.0-or-later
"""The radio end of Tarmac's Android Auto connection, over USB or a test PTY."""
from contextlib import contextmanager
import os
from pathlib import Path
import pty
import re
import select
import ssl
import struct
import subprocess
import tempfile
import time
import tty

ROOT = Path(__file__).resolve().parents[1]
BUILD = ROOT / "local/dev"
VIDEO, TOUCH, SENSOR = 1, 2, 6
RESOLUTIONS = {(800, 480): 1, (1280, 720): 2, (1920, 1080): 3}
MAX_PICTURE = 1024 * 1024 + 10  # LIVE_MAX plus message ID and timestamp


def varint(n):
    data = bytearray()
    while n >= 128:
        data.append(128 | (n & 127))
        n >>= 7
    data.append(n)
    return bytes(data)


def field(tag, data):
    if isinstance(data, bytes):
        return varint(tag * 8 + 2) + varint(len(data)) + data
    return varint(tag * 8) + varint(data)


def discovery(mode, grid):
    """Offer exactly one video configuration, so the crop is unambiguous."""
    width, height, x, y = mode
    config = (field(1, RESOLUTIONS[width, height]) + field(2, 2)
              + field(3, x) + field(4, y))
    video = field(1, 3) + field(4, config)  # H.264, 30 fps
    touch = field(2, field(1, grid[0]) + field(2, grid[1])) if grid else b""
    sensors = field(1, field(1, 10))  # NIGHT_MODE
    return (field(1, field(1, VIDEO) + field(3, video))
            + field(1, field(1, TOUCH) + field(4, touch))
            + field(1, field(1, SENSOR) + field(2, sensors)))


class Radio:
    """One AA session. All TLS reads and writes run on the connection thread."""

    def __init__(self, link, certificate):
        self.link = link
        self.buffer = bytearray()
        self.incoming, self.outgoing = ssl.MemoryBIO(), ssl.MemoryBIO()
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        # The USB accessory has no DNS name. Trust only its supplied public
        # certificate, including when it isn't a self-signed root.
        context.check_hostname = False
        context.verify_flags |= ssl.VERIFY_X509_PARTIAL_CHAIN
        context.maximum_version = ssl.TLSVersion.TLSv1_2
        context.load_verify_locations(cafile=str(certificate))
        self.tls = context.wrap_bio(self.incoming, self.outgoing)
        self.session = None
        self.pressed = None

    def _write(self, channel, flags, payload):
        self.link.write(struct.pack(">BBH", channel, flags, len(payload)) + payload)

    def _read(self, size):
        while len(self.buffer) < size:
            data = self.link.read(5)
            if not data:
                raise TimeoutError("No reply from the Tarmac bridge")
            self.buffer.extend(data)
        data = bytes(self.buffer[:size])
        del self.buffer[:size]
        return data

    def _handshake(self):
        ch, flags, length = struct.unpack(">BBH", self._read(4))
        if ch != 0 or flags != 3:
            raise ValueError("Unexpected Android Auto handshake")
        return self._read(length)

    def _send(self, channel, message, payload=b"", flags=11):
        self.tls.write(struct.pack(">H", message) + payload)
        self._write(channel, flags, self.outgoing.read())

    def _expect(self, channel, message):
        ch, data = self._message()
        if ch != channel or data[:2] != struct.pack(">H", message):
            raise ValueError("Unexpected Android Auto setup message")

    def connect(self, mode, grid, night):
        self.width, self.height = mode[0] - mode[2], mode[1] - mode[3]
        self._write(0, 3, bytes.fromhex("0001 0001 0007"))
        if self._handshake() != bytes.fromhex("0002 0001 0007 0000"):
            raise ValueError("Expected Android Auto 1.7")
        while True:
            try:
                self.tls.do_handshake()
                break
            except ssl.SSLWantReadError:
                if self.outgoing.pending:
                    self._write(0, 3, b"\x00\x03" + self.outgoing.read())
                flight = self._handshake()
                if flight[:2] != b"\x00\x03":
                    raise ValueError("Expected a TLS handshake")
                self.incoming.write(flight[2:])
            except ssl.SSLError:
                # Let the bridge see the alert and end a failed handshake.
                if self.outgoing.pending:
                    self._write(0, 3, b"\x00\x03" + self.outgoing.read())
                raise
        self._write(0, 3, bytes.fromhex("0004 0800"))  # AUTH_COMPLETE
        self._expect(0, 5)
        self._send(0, 6, discovery(mode, grid))
        for channel in (VIDEO, TOUCH, SENSOR):
            self._expect(channel, 7)
        self._send(TOUCH, 8, field(1, 0), 15)
        self._expect(TOUCH, 0x8002)
        self._send(TOUCH, 0x8003, field(1, 0))
        self._send(SENSOR, 8, field(1, 0), 15)
        self._expect(SENSOR, 0x8001)
        self._send(SENSOR, 0x8002, field(1, 0))
        self.light(night)
        self._send(VIDEO, 8, field(1, 0), 15)

    def light(self, night):
        self._send(SENSOR, 0x8003, field(10, field(1, int(night))))

    def touch(self, action, x, y):
        if (not all(type(v) is int for v in (action, x, y))
                or action not in (0, 1, 2) or not 0 <= x < self.width or not 0 <= y < self.height
                or (action == 0) != (self.pressed is None)):
            raise ValueError("Invalid touch")
        # AA takes visible coordinates. The bridge owns calibration and adds
        # the hidden margins once for the dashboard and CarPlay HID.
        point = field(1, field(1, x) + field(2, y))
        self._send(TOUCH, 0x8001, field(3, point + field(3, action)))
        self.pressed = None if action == 1 else (x, y)

    def _message(self):
        """Reassemble one bounded AA message. Each fragment is a TLS record."""
        data = bytearray()
        total = None
        while True:
            channel, flags, length = struct.unpack(">BBH", self._read(4))
            if flags not in ((8, 10) if data else (9, 11, 15)):
                raise ValueError("Invalid video fragment")
            if flags in (8, 9, 10) and channel != VIDEO:
                raise ValueError("Only video can be fragmented")
            if flags == 9:
                total, = struct.unpack(">I", self._read(4))
                if not 10 < total <= MAX_PICTURE:
                    raise ValueError("Invalid video size")
            self.incoming.write(self._read(length))
            data.extend(self.tls.read(16384))
            if total is not None and len(data) > total:
                raise ValueError("Video exceeds announced size")
            if flags & 2:
                if len(data) < 2 or (total is not None and total != len(data)):
                    raise ValueError("Incomplete video message")
                return channel, bytes(data)

    def poll(self, deliver):
        if not self.buffer:
            self.buffer.extend(self.link.read(0.015))
            if not self.buffer:
                return
        channel, data = self._message()
        if channel != VIDEO:
            raise ValueError("Unexpected Android Auto channel")
        message, = struct.unpack_from(">H", data)
        if message == 0x8000:  # SETUP, also on a manual video restart
            self._send(VIDEO, 0x8003, field(1, 2) + field(2, 4))
        elif message == 0x8001:  # START, session ID followed by config index
            start = re.fullmatch(rb"\x08([\x80-\xff]{0,4}[\x00-\x7f])\x10\x00", data[2:])
            if not start:
                raise ValueError("Unexpected playback configuration")
            self.session = start[1]
        elif message == 0x8002:
            self.session = None
        elif message == 0x8007:
            self._send(VIDEO, 0x8008, field(1, 1))  # Projected focus
        elif message == 1 and 2 < len(data) <= 1026:
            deliver(data)  # Annex-B SPS and PPS
        elif message == 0 and len(data) > 10 and self.session:
            deliver(data)  # AA timestamp and a complete Annex-B access unit
            self._send(VIDEO, 0x8004, b"\x08" + self.session + field(2, 1))
        else:
            raise ValueError("Unexpected video message")

    def disconnect(self):
        if self.pressed is not None:
            self.touch(1, *self.pressed)
        self._send(0, 15, field(1, 1))  # BYEBYE
        # aa_bulk writes synchronously. Read through any queued video and
        # the goodbye reply so the board can finish and accept a new session.
        deadline = time.monotonic() + 1
        while time.monotonic() < deadline:
            if not self.buffer:
                self.buffer.extend(self.link.read(0.05))
                if not self.buffer:
                    continue
            if self._message() == (0, b"\x00\x10"):
                return


class Terminal:
    def __init__(self, master):
        self.master = master

    def read(self, timeout):
        if select.select([self.master], [], [], timeout)[0]:
            return os.read(self.master, 65536)
        return b""

    def write(self, data):
        while data:
            data = data[os.write(self.master, data):]


@contextmanager
def demo():
    """Run both ends of the production projection path with disposable state."""
    with tempfile.TemporaryDirectory(dir=BUILD) as folder:
        root = Path(folder)
        cert, key = root / "test-cert.pem", root / "test-key.pem"
        subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes",
                        "-days", "1", "-subj", "/CN=Tarmac demo", "-keyout", key, "-out", cert],
                       check=True, stderr=subprocess.DEVNULL)
        (root / "usb_online").write_text("Y")
        (root / "options.txt").write_text("auto_start=false\n")
        env = {k: v for k, v in os.environ.items() if not k.startswith("AA_")}
        env.update(AA_TEST_USB_STATE_DIR=".", AA_AUTONOMOUS="1", AA_USB_FAST_READ="1",
                   AA_VIDEO_SOCKET="./video.sock", AA_DASHBOARD_DIR=".", AA_SETTINGS_FILE="./options.txt")
        master, slave = pty.openpty()
        try:
            # Keep the slave open across exec until aa-phone opens its path.
            # The parent must drop its copy so a bridge exit wakes the reader.
            with os.fdopen(slave, "rb"):
                tty.setraw(slave)
                bridge = subprocess.Popen([BUILD / "aa-phone", "--raw", os.ttyname(slave), cert, key,
                                           ROOT / "assets/mire.h264"], env=env, cwd=root, pass_fds=(slave,))
            with bridge:
                try:
                    yield Radio(Terminal(master), cert), root
                finally:
                    bridge.terminate()
        finally:
            os.close(master)
