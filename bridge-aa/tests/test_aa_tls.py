# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise AA discovery and the dashboard-to-phone switch over simulated USB."""

import json
import os
from pathlib import Path
import pty
import select
import shlex
import socket
import ssl
import struct
import subprocess
import sys
import tempfile
import time
import tty
import unittest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tooling"))
from head_unit import Radio, Terminal
from waiting_iphone_config import Reader, Writer, escape, nals, unescape

# Native POC type 0, before the bridge's rewrite. 480p is the captured iPhone
# SPS from video_config.c. HD fixtures model the same fields at 30 fps.
PHONE_SPS = {
    "800x480": "2764001fac131450320f69b80868303682211960",
    "1280x720": "2764001fac13145014016e9b8086830368221196",
    "1920x1080": "27640028ac1314501e0089f966e021a0c0da08846580",
}
START = bytes.fromhex("00000001")


def phone_frame(size, idr):
    """Put a 13-bit POC back into a real aligned IDR, retaining its CABAC data."""
    raw = unescape(idr[1:])
    r, w = Reader(raw), Writer()
    for _ in range(3):  # first_mb, slice_type, PPS ID
        w.ue(r.ue())
    w.u(12, r.u(12))
    w.ue(r.ue())  # idr_pic_id
    w.u(13, 0)
    w.u(2, r.u(2))  # reference marking
    w.se(r.se())  # QP delta
    mode = r.ue()
    w.ue(mode)
    if mode != 1:
        w.se(r.se())
        w.se(r.se())
    while len(w.bits) % 8:
        w.u(1, 1)
    payload = escape(w.bytes() + raw[(r.i + 7) // 8:])
    return START + bytes.fromhex(PHONE_SPS[size]) + START + bytes.fromhex("28ee3cb0") + START + idr[:1] + payload


class AndroidAutoTLS(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        self.master, slave = pty.openpty()
        self.addCleanup(os.close, self.master)
        self.addCleanup(os.close, slave)
        tty.setraw(slave)
        self.device = os.ttyname(slave)

    def launch(self, directory, subaru=False, preroll=0, diagnostic=False):
        (self.root / "usb_online").write_text("Y")
        mire = ROOT / "assets/mire.h264"
        args = shlex.split(os.environ["AA_PHONE_TEST_COMMAND"])
        args.extend(["--raw", self.device, directory / "test-cert.pem", directory / "test-key.pem", mire])
        env = {k: v for k, v in os.environ.items() if not k.startswith("AA_")}
        env.update(AA_TEST_USB_STATE_DIR=str(self.root), AA_USB_FAST_READ="1",
                   AA_VIDEO_SOCKET=str(self.root / "video.sock"), AA_DASHBOARD_DIR=str(self.root),
                   AA_AUDIO_PREROLL=str(preroll),
                   AA_SESSION_TRACE=str(self.root / "session.log"),
                   AA_SETTINGS_FILE=str(self.root / "options.txt"))
        if subaru:
            env.update(AA_MTP_DISCOVERY="1", AA_VIDEO_RESUME_IN_PLACE="1")
            (self.root / "accessory_active").write_text("Y")
        if diagnostic:
            env["AA_DIAGNOSTIC"] = "1"
            if "/" in args[0]:
                args[0] = str(Path(args[0]).resolve())
        self.child = subprocess.Popen(args, stderr=subprocess.PIPE, env=env,
                                      cwd=self.root if diagnostic else None)
        self.addCleanup(self.stop)

    def start(self, directory, subaru=False, preroll=0, diagnostic=False):
        self.launch(directory, subaru, preroll, diagnostic)
        self.send(bytes.fromhex("0001 0001 0007"))
        self.assertEqual(self.receive(0, 3), bytes.fromhex("0002 0001 0007 0000"))

    def stop(self):
        if self.child.poll() is None:
            self.child.kill()
        self.child.wait(timeout=5)
        self.child.stderr.close()

    def send(self, data, flags=3, channel=0):
        frame = struct.pack(">BBH", channel, flags, len(data)) + data
        self.assertEqual(os.write(self.master, frame), len(frame))

    def read_exact(self, count):
        data = bytearray()
        while len(data) < count:
            if not select.select([self.master], [], [], 5)[0]:
                self.child.kill()
                self.fail("AA read timed out\n" + self.child.communicate(timeout=5)[1].decode())
            data.extend(os.read(self.master, count - len(data)))
        return bytes(data)

    def receive(self, channel, flags):
        ch, fl, length = struct.unpack(">BBH", self.read_exact(4))
        self.assertEqual((ch, fl), (channel, flags))
        return self.read_exact(length)

    def test_missing_pair_fails_after_version(self):
        self.start(self.root)
        self.assertNotEqual(self.child.wait(timeout=5), 0)
        self.assertIn(b"Certificate:", self.child.stderr.read())

    def credentials(self):
        if "AA_TEST_TLS_DIR" in os.environ:
            directory = Path(os.environ["AA_TEST_TLS_DIR"]).resolve()
        else:
            directory = self.root
            subprocess.run([
                "openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes",
                "-days", "1", "-subj", "/CN=AA fixture",
                "-keyout", directory / "test-key.pem", "-out", directory / "test-cert.pem",
            ], check=True, capture_output=True)
        return directory

    def discover(self, subaru=False, with_input=False, with_night=False, with_audio=False,
                 with_mic=False, preroll=0, with_phone=False, diagnostic=False, with_gps=False,
                 with_speech=False, separate_keys=False):
        directory = self.credentials()
        self.start(directory, subaru, preroll, diagnostic)

        # The mock display trusts only the test certificate, with no DNS name on USB.
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        context.check_hostname = False
        context.maximum_version = ssl.TLSVersion.TLSv1_2
        context.load_verify_locations(cafile=str(directory / "test-cert.pem"))
        incoming, outgoing = ssl.MemoryBIO(), ssl.MemoryBIO()
        client = context.wrap_bio(incoming, outgoing)
        while True:
            try:
                client.do_handshake()
                break
            except ssl.SSLWantReadError:
                if outgoing.pending:
                    self.send(b"\x00\x03" + outgoing.read())
                flight = self.receive(0, 3)
                self.assertEqual(flight[:2], b"\x00\x03")
                incoming.write(flight[2:])
        self.assertEqual(client.version(), "TLSv1.2")
        self.send(bytes.fromhex("0004 0800"))  # AUTH_COMPLETE
        incoming.write(self.receive(0, 11))
        self.assertEqual(client.read(), b'\x00\x05\x22\x06Tarmac\x2a\x06Tarmac')

        # Offer the same video configurations used in video_config.c.
        self.video_channel = 1 if with_input else 2
        discovery = bytes.fromhex(f"0006 0a1a 08{self.video_channel:02x} 1a16 0803 2207 0803 1002 189e07 2205 0801 18b801 2202 0802")
        if with_input:
            # A synthetic CALL/ENDCALL pair or the recorded Subaru offer with TEL alone.
            keys = "0a14 0802 2210 0a02 0506" if separate_keys else "0a1d 0802 2219 0a0b 5457587e7f818004848004"
            discovery += bytes.fromhex(keys + " 120a 08a006 10c203 1801 2000")
        if with_night or with_gps:
            discovery += bytes.fromhex("0a08 0806 1204 0a02 " + ("0801" if with_gps else "080a"))
        if with_audio:
            # Stereo PCM16 at 48 kHz, the Subaru's primary media offer.
            discovery += bytes.fromhex("0a12 0803 1a0e 0801 1003 1a08 0880f702 1010 1802")
        if with_speech:
            discovery += bytes.fromhex("0a11 0805 1a0d 0801 1001 1a07 08807d 1010 1801")
        if with_phone:
            discovery += bytes.fromhex("0a04 080c 5200")  # Optional PhoneStatusService
        if with_mic:
            discovery += bytes.fromhex("0a0f 0804 2a0b 0801 1207 08807d 1010 1801")
        client.write(discovery)
        self.send(outgoing.read(), flags=11)
        channels = [1, 2] if with_input else [2]
        channels += [ch for ch, enabled in [(3, with_audio), (5, with_speech), (4, with_mic), (12, with_phone), (6, with_night or with_gps)] if enabled]
        for ch in channels:
            incoming.write(self.receive(ch, 15))
            self.assertEqual(client.read(), bytes.fromhex(f"0007 0800 10{ch:02x}"))
        if with_input:
            client.write(bytes.fromhex("0008 0800"))
            self.send(outgoing.read(), 15, channel=2)
            incoming.write(self.receive(2, 11))
            expected = "8002 0805 0806" if separate_keys else "8002 0854 0857 0858 087e 087f 08848004"
            self.assertEqual(client.read(), bytes.fromhex(expected))
            client.write(bytes.fromhex("8003 0800"))
            self.send(outgoing.read(), 11, channel=2)
        if with_night or with_gps:
            client.write(bytes.fromhex("0008 0800"))
            self.send(outgoing.read(), 15, channel=6)
            incoming.write(self.receive(6, 11))
            self.assertEqual(client.read(), bytes.fromhex("8001 0801 10e807" if with_gps else "8001 080a 1000"))
        return client, incoming, outgoing

    def test_subaru_phone_key_without_phone_channel(self):
        client, _, outgoing = self.discover(True, with_input=True)
        self.wait_for_event("AA_CALL_OFFER answer=0 end=0 hook=0 tel=1 cluster=0")
        with socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as phone:
            phone.bind(str(self.root / "video.sock.touch"))
            phone.settimeout(2)
            client.write(bytes.fromhex("8001 2214 0a08 08848004 1001 1800 0a08 08848004 1000 1800"))
            self.send(outgoing.read(), 11, channel=2)
            self.assertEqual(phone.recv(16), b"\x21\x80")
            self.assertEqual(phone.recv(16), b"\x21\x00")
            # Some radios send down first, then mark the hold and release.
            client.write(bytes.fromhex("8001 2222 0a08 08848004 1001 1800 0a0a 08848004 1001 1800 2001 0a0a 08848004 1000 1800 2001"))
            self.send(outgoing.read(), 11, channel=2)
            self.assertEqual(phone.recv(16), b"\x21\x80")
            self.assertEqual(phone.recv(16), b"\x21\x82")
            self.assertEqual(phone.recv(16), b"\x21\x83")

    def test_separate_phone_and_end_buttons(self):
        client, _, outgoing = self.discover(with_input=True, separate_keys=True)
        self.wait_for_event("AA_CALL_OFFER answer=1 end=1 hook=0 tel=0 cluster=0")
        with socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as phone:
            phone.bind(str(self.root / "video.sock.touch"))
            phone.settimeout(2)
            for code, button, release, name in [(5, 1, 0, "answer"), (6, 3, 0x85, "end")]:
                client.write(bytes.fromhex(f"8001 2210 0a06 08{code:02x} 1001 1800 0a06 08{code:02x} 1000 1800"))
                self.send(outgoing.read(), 11, channel=2)
                self.assertEqual(phone.recv(16), bytes([0x21, button]))
                self.assertEqual(phone.recv(16), bytes([0x21, release]))
                self.wait_for_event(f"AA_CALL_KEY key={name} long=0 forwarded=1")

    def test_phone_packets_are_private_in_diagnostic_mode(self):
        client, incoming, outgoing = self.discover(True, with_phone=True, diagnostic=True)
        phone = bytes.fromhex("8002 1207") + b"PRIVATE"
        self.send(phone, channel=12)  # Unexpected unencrypted input.
        client.write(phone)
        self.send(outgoing.read(), 11, channel=12)
        client.write(bytes.fromhex("000b 0801"))
        self.send(outgoing.read(), 11)
        incoming.write(self.receive(0, 11))
        self.assertEqual(client.read(), bytes.fromhex("000c 0801"))
        self.child.kill()
        stderr = self.child.communicate(timeout=5)[1]
        self.assertIn(b"AA_MODE=diagnostic", stderr)
        for data in (stderr, (self.root / "session.log").read_bytes(),
                     (self.root / "aa-rx.bin").read_bytes()):
            self.assertTrue(data)
            self.assertNotIn(b"PRIVATE", data)
            self.assertNotIn(b"PRIVATE".hex().encode(), data)
        self.assertFalse((self.root / "usb-rx.bin").exists())

    def test_shared_phone_key_and_optional_phone_channel(self):
        client, incoming, outgoing = self.discover(True, with_input=True, with_phone=True)

        def send(channel, message, flags=11):
            client.write(bytes.fromhex(message))
            self.send(outgoing.read(), flags, channel=channel)

        with socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as phone:
            phone.bind(str(self.root / "video.sock.touch"))
            phone.settimeout(2)
            send(2, "8001 220c 0a0a 08848004 1001 1800 2001")
            self.assertEqual(phone.recv(16), b"\x21\x82")
            send(12, "0008 0800", 15)
            self.wait_for_event("AA_CALL_CHANNEL ready=1")
            send(12, "8002 0a02 0807")  # idle, no redial
            # Synchronize the USB reader before the independent control
            # socket announces a ringing call.
            send(0, "000b 0801")
            incoming.write(self.receive(0, 11))
            self.assertEqual(client.read(), bytes.fromhex("000c 0801"))
            self.assertFalse(select.select([phone], [], [], 0)[0])
            control = str(self.root / "video.sock.control")
            for state in (4, 1, 2, 0):
                phone.sendto(bytes([0x32, state]), control)
                incoming.write(self.receive(12, 11))
                expected = bytes([10, 4, 8, state, 16, 0]) if state else bytes()
                self.assertEqual(client.read(), b"\x80\x01" + expected)
                if state == 4:
                    phone.sendto(bytes([0x32, 4]), control)  # Duplicate and invalid updates are silent.
                    phone.sendto(bytes([0x32, 99]), control)
                    send(12, "8002 0a02 0802")  # navigation
                    send(12, "8002 0a02 0807 1204 00")  # truncated packet
                    send(12, "8002 0a02 0807 0a02 0807")  # duplicate actions
                    send(12, "8002 1207 50524956415445")  # No action, only a number.
                    send(12, "8003 1a07 50524956415445")  # Never trace unknown phone messages.
                    send(12, "8002 0a02 0807 1207 50524956415445")
                    self.assertEqual(phone.recv(16), b"\x21\x81")
            # Simulate a receiver disconnect in the middle of a call.
            phone.sendto(b"\x32\x01", control)
            incoming.write(self.receive(12, 11))
            self.assertEqual(client.read(), bytes.fromhex("8001 0a04 0801 1000"))
            phone.sendto(b"\x04", control)
            incoming.write(self.receive(12, 11))
            self.assertEqual(client.read(), bytes.fromhex("8001"))
            self.assertFalse(select.select([phone], [], [], 0)[0])
            trace = (self.root / "session.log").read_text()
            self.assertIn("AA_CALL_KEY key=cluster long=0 forwarded=1", trace)
            self.assertEqual(trace.count("AA_CALL_KEY key=cluster"), 1)
            self.assertNotIn("50524956415445", trace)

    def test_stereo_pcm_through_encrypted_radio_channel(self):
        client, incoming, outgoing = self.discover(True, with_audio=True)

        def send(ch, message, flags=11):
            client.write(bytes.fromhex(message))
            self.send(outgoing.read(), flags, channel=ch)

        def read(ch):
            incoming.write(self.receive(ch, 11))
            return client.read(16384)

        send(3, "0008 0800", 15)
        self.assertEqual(read(3), bytes.fromhex("8000 0801"))
        send(3, "8003 0802 1018 1800")
        self.wait_for_event("AUDIO_READY window=24")
        with socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as audio:
            audio.connect(str(self.root / "video.sock.audio"))
            audio.settimeout(2)
            audio.send(bytes(1408))
            self.assertEqual(read(0), bytes.fromhex("0012 0801"))
            send(0, "0013 0801 1000")
            self.wait_for_event("AUDIO_FOCUS state=1 granted")
            # Exercise small PCM packets, decoded AAC blocks and full queued datagrams.
            frames = 0
            for count in (352, 1024, 1920, 352):
                pcm = b"".join(struct.pack("<hh", i - 32768, 32767 - i) for i in range(count))
                audio.send(pcm)
                if not frames:
                    self.assertEqual(read(3), bytes.fromhex("8001 0801 1000"))
                packet = read(3)
                self.assertEqual(packet[:2], bytes(2))
                self.assertEqual(packet[10:], pcm)
                timestamp = int.from_bytes(packet[2:10], "big")
                if not frames:
                    origin = timestamp
                self.assertEqual(timestamp - origin, frames * 1_000_000 // 48000)
                frames += count
                send(3, "8004 0801 1001")

    def test_call_uses_direct_mic_and_short_buffer_then_restores_music(self):
        client, incoming, outgoing = self.discover(
            True, with_input=True, with_audio=True, with_mic=True, preroll=450
        )

        def send(ch, message, flags=11):
            client.write(bytes.fromhex(message))
            self.send(outgoing.read(), flags, channel=ch)

        def read(ch):
            incoming.write(self.receive(ch, 11))
            return client.read(16384)

        send(3, "0008 0800", 15)
        self.assertEqual(read(3), bytes.fromhex("8000 0801"))
        send(3, "8003 0802 1018 1800")
        send(4, "0008 0800", 15)
        self.wait_for_event("AA_MIC_CHANNEL_READY")
        with (socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as audio,
              socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as call,
              socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as mic,
              socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as control):
            audio.connect(str(self.root / "video.sock.audio"))
            call.connect(str(self.root / "video.sock.call"))
            control.connect(str(self.root / "video.sock.control"))
            mic.bind(str(self.root / "video.sock.mic"))
            mic.settimeout(2)
            control.send(bytes.fromhex("33 03 01 00005dc0"))  # 24 kHz mono Opus
            control.send(b"\x02")
            self.assertEqual(read(4), bytes.fromhex("8005 0801 1001 1801 2004"))
            send(4, "8006 0800 1007")
            samples = struct.pack("<hh", -1234, 2400) * 160
            send(4, "0000 0000000000000001 " + samples.hex())
            self.assertEqual(read(4), bytes.fromhex("8004 0807 1001"))
            self.assertEqual(mic.recv(8196), struct.pack("<I", 16000) + samples)

            speech = struct.pack("<hh", 1234, 1234) * 960
            # Avoid racing the 40 ms deadline on a busy CI machine. The
            # C test covers grants during the wait with a simulated clock.
            send(0, "0013 0801 1000")
            self.wait_for_event("AUDIO_FOCUS state=1 granted")
            call.send(speech)
            self.assertEqual(read(3), bytes.fromhex("8001 0801 1000"))
            self.assertEqual(read(3)[10:], speech)
            self.wait_for_event("call=1 preroll_ms=40")
            # A screen-only TEARDOWN leaves the call and its recorder running.
            with socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as touch:
                touch.bind(str(self.root / "video.sock.touch"))
                with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as screen:
                    screen.connect(str(self.root / "video.sock"))
                self.wait_for_event("CALL_SCREEN_CLOSED")
                call.send(speech)
                self.assertEqual(read(3)[10:], speech)
                send(4, "0000 0000000000000002 " + samples.hex())
                self.assertEqual(read(4), bytes.fromhex("8004 0807 1001"))
                self.assertEqual(mic.recv(8196), struct.pack("<I", 16000) + samples)
            # The player can close before the recorder. Teardown stops
            # capture and restores music even without a new format message.
            control.send(b"\x34")
            self.assertEqual(read(4), bytes.fromhex("8005 0800 1001 1801 2004"))
            self.assertEqual(read(3), bytes.fromhex("8002"))
            control.send(b"\x03")
            audio.send(bytes(3840))
            self.assertEqual(read(3), bytes.fromhex("8001 0802 1000"))
            self.assertEqual(read(3)[10:], bytes(3840))
            self.wait_for_event("call=0 preroll_ms=450")
            trace = (self.root / "session.log").read_text()
            # The Subaru's input service advertises media and call controls
            # but neither volume key. The radio can adjust those locally.
            self.assertIn("AA_VOLUME_KEYS up=0 down=0", trace)
            self.assertIn("AA_MIC_STATS rate=16000 voice=0 frames=1 dropped=0 peak=2400", trace)
            self.assertNotIn("AA_VOICE_SESSION", trace)
            self.assertIn("AA_CALL_AUDIO sink=media hz=48000 channels=2 blocks=2 peak=1234 clipped=0", trace)
            self.assertFalse((self.root / "video.sock.voice").exists())

    def test_voice_volume_call_takes_speech_channel_then_releases_it(self):
        client, incoming, outgoing = self.discover(
            True, with_audio=True, with_speech=True, with_mic=True, preroll=450
        )

        def send(ch, message, flags=11):
            client.write(bytes.fromhex(message))
            self.send(outgoing.read(), flags, channel=ch)

        def read(ch):
            incoming.write(self.receive(ch, 11))
            return client.read(16384)

        for ch in (3, 5):
            send(ch, "0008 0800", 15)
            self.assertEqual(read(ch), bytes.fromhex("8000 0801"))
        send(3, "8003 0802 1018 1800")
        self.wait_for_event("AUDIO_READY")
        self.assertFalse((self.root / "video.sock.voice").exists())
        send(5, "8003 0802 1001 1800")  # only one speech packet in flight
        send(4, "0008 0800", 15)
        self.wait_for_event("AA_MIC_CHANNEL_READY")
        self.assertEqual((self.root / "video.sock.guidance.fmt").read_text(), "16000 1\n")
        with socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as local:
            def submit(queue, data):
                if queue == "voice":
                    data = struct.pack(">Q", time.monotonic_ns() // 1000) + data
                local.sendto(data, str(self.root / ("video.sock." + queue)))

            send(0, "0013 0801")
            self.wait_for_event("AUDIO_FOCUS state=1 granted")
            submit("guidance", bytes(640))
            self.assertEqual(read(5), bytes.fromhex("8001 0801 1000"))
            self.assertEqual(read(5)[10:], bytes(640))
            submit("control", bytes.fromhex("35 01 01 00003e80"))
            self.assertEqual(read(5), bytes.fromhex("8002"))
            self.assertEqual(read(0), bytes.fromhex("0012 0802"))
            submit("control", b"\x02")
            self.assertEqual(read(4), bytes.fromhex("8005 0801 1001 1801 2004"))
            send(4, "8006 0800 1007")
            send(4, "0001 0000")
            self.assertEqual(read(4), bytes.fromhex("8004 0807 1001"))
            send(0, "0013 0807")  # speech-only focus is enough for this call
            self.wait_for_event("AUDIO_FOCUS state=7 granted")
            speech = struct.pack("<hh", -32768, 1234) * 160
            submit("voice", speech)
            self.assertEqual(read(5), bytes.fromhex("8001 0802 1000"))
            first = read(5)
            self.assertEqual(first[10:], speech)
            submit("voice", speech)
            send(5, "8004 0801 1001")  # stale guidance ACK
            send(3, "8004 0802 1001")  # wrong sink
            send(5, "800b")
            self.wait_for_event("AUDIO_UNDERFLOW n=1 sent=1 acks=0")
            send(5, "8004 0802 1001")
            second = read(5)
            self.assertEqual(second[10:], speech)
            self.assertEqual(int.from_bytes(second[2:10], "big") - int.from_bytes(first[2:10], "big"), 20000)
            submit("voice", speech)  # blocked on ACK at hangup
            submit("control", b"\x34")
            self.assertEqual(read(4), bytes.fromhex("8005 0800 1001 1801 2004"))
            self.assertEqual(read(5), bytes.fromhex("8002"))
            self.assertEqual(read(0), bytes.fromhex("0012 0804"))
            self.wait_for_event("AA_CALL_AUDIO sink=voice hz=16000 channels=1 blocks=2 peak=32768 clipped=320 underflows=1 stalls=0")
            # A fresh prompt and music both use their own sinks and clocks.
            send(0, "0013 0801")
            self.wait_for_event("AUDIO_FOCUS state=1 granted", 2)
            submit("guidance", bytes(320))
            self.assertEqual(read(5), bytes.fromhex("8001 0803 1000"))
            self.assertEqual(read(5)[10:], bytes(320))
            submit("audio", bytes(3840))
            self.assertEqual(read(3), bytes.fromhex("8001 0804 1000"))
            self.assertEqual(read(3)[10:], bytes(3840))
            # The next call gets a media-only reply. The mono speech
            # queue is still live, but the radio must get stereo at 48 kHz.
            submit("control", bytes.fromhex("35 01 01 00003e80"))
            self.assertEqual(read(3), bytes.fromhex("8002"))
            self.assertEqual(read(5), bytes.fromhex("8002"))
            self.assertEqual(read(0), bytes.fromhex("0012 0802"))
            send(0, "0013 0806")
            self.wait_for_event("AA_CALL_FALLBACK granted=1")
            submit("voice", struct.pack("<h", -1234) * 320)
            self.assertEqual(read(3), bytes.fromhex("8001 0805 1000"))
            self.assertEqual(read(3)[10:], struct.pack("<hh", -1234, -1234) * 960)
            # Keep the interpolation continuous across datagrams.
            submit("voice", struct.pack("<h", -1174) * 320)
            second = read(3)[10:]
            self.assertEqual(second[:8], struct.pack("<hhhh", -1214, -1214, -1194, -1194))
            self.assertEqual(second[8:], struct.pack("<hh", -1174, -1174) * 958)
            submit("control", b"\x34")
            self.assertEqual(read(3), bytes.fromhex("8002"))
            self.wait_for_event("AA_CALL_AUDIO sink=media hz=48000 channels=2 blocks=2 peak=1234 clipped=0 underflows=0 stalls=0 fallback=1")

    def test_carplay_media_deadlines_through_encrypted_radio_channel(self):
        client, incoming, outgoing = self.discover(True, with_audio=True, preroll=450)

        def send(ch, message, flags=11):
            client.write(bytes.fromhex(message))
            self.send(outgoing.read(), flags, channel=ch)

        def read(ch):
            incoming.write(self.receive(ch, 11))
            return client.read(16384)

        send(3, "0008 0800", 15)
        self.assertEqual(read(3), bytes.fromhex("8000 0801"))
        send(3, "8003 0802 1018 1800")
        self.wait_for_event("AUDIO_READY window=24")
        with socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as audio:
            audio.connect(str(self.root / "video.sock.media"))
            audio.settimeout(2)
            def submit(kind, due, pcm=b""):
                audio.send(struct.pack(">BIQ", kind, 42, due) + pcm)

            submit(0, time.monotonic_ns() // 1000 + 250000)
            self.assertEqual(read(0), bytes.fromhex("0012 0801"))
            send(0, "0013 0801 1000")
            self.wait_for_event("AUDIO_FOCUS state=1 granted")
            # Absolute presentation times survive transport and omitted frames.
            first = time.monotonic_ns() // 1000
            for index, offset in enumerate((0, 7333, 60000, 80000)):
                pcm = bytes([index]) * (1408 if index < 2 else 3840)
                submit(1, first + offset, pcm)
                if not index:
                    self.assertEqual(read(3), bytes.fromhex("8001 0801 1000"))
                packet = read(3)
                self.assertEqual(packet[:2], bytes(2))
                self.assertEqual(packet[10:], pcm)
                stamp = int.from_bytes(packet[2:10], "big")
                if not index:
                    origin = stamp
                self.assertEqual(stamp - origin, offset)
                send(3, "8004 0801 1001")
            send(3, "800b")
            self.wait_for_event("AUDIO_UNDERFLOW n=1 sent=4 acks=4")
            submit(2, 0)
            self.assertEqual(read(3), bytes.fromhex("8002"))
            self.wait_for_event("AUDIO_STOP session=1 reason=media_end")

    def test_radio_appearance_before_and_after_phone_connects(self):
        night = self.root / "video.sock.night"
        night.write_text("1\n")
        gps = self.root / "video.sock.gps.json"
        gps.write_text('{"lat":1,"lon":2}')
        client, _, outgoing = self.discover(True, True, with_night=True)
        self.assertFalse(night.exists(), "a previous AA session left a stale reading")
        self.assertFalse(gps.exists(), "a previous AA session left a stale GPS fix")

        def report(mode):
            client.write(bytes.fromhex(f"8003 5202 08{mode:02x}"))
            self.send(outgoing.read(), 11, channel=6)

        report(0)
        self.wait_for_event("AA_NIGHT_MODE night=0 forwarded=0")
        self.assertEqual(night.read_text(), "0\n")
        with socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as receiver:
            receiver.bind(str(self.root / "video.sock.touch"))
            receiver.settimeout(3)
            for mode in (1, 0):
                report(1 - mode)  # Duplicate sample must not generate another command.
                report(mode)
                self.assertEqual(receiver.recv(16), bytes([0x26, mode]))
                self.assertEqual(night.read_text(), f"{mode}\n")

    def wait_for_event(self, event, count=1):
        deadline = time.monotonic() + 5
        while (self.root / "session.log").read_text().count(event) < count:
            if time.monotonic() >= deadline:
                self.fail(f"timed out waiting for {event}")
            time.sleep(0.01)

    def check_handoff(self, size, index, retry_setup=False, window=1):
        fixture = (ROOT / f"assets/waiting/attente-{size}.h264").read_bytes()
        (self.root / f"dashboard-{size}.h264").write_bytes(fixture)
        cap = 0 if size == "1920x1080" else size.split("x")[1]
        (self.root / "options.txt").write_text(f"max_resolution={cap}\n")
        subaru = index in (0, 1)
        if retry_setup:
            # A previous session measured visible-area coordinates.
            (self.root / "touch-v1-1920x1080-926x0-800x450.txt").write_text("124 869 360 1798\n")
        client, incoming, outgoing = self.discover(subaru, retry_setup or window == 4)
        display = self.root / "video.sock.display"
        geometry = ["1920 1080 926 0", "800 480 184 0", "1280 720 0 0"][index]
        self.assertEqual(display.read_text(), geometry + (" 800 450" if retry_setup or window == 4 else " 0 0") + "\n")

        def send_video(message, flags=11):
            client.write(bytes.fromhex(message))
            self.send(outgoing.read(), flags, channel=self.video_channel)

        def read_video():
            incoming.write(self.receive(self.video_channel, 11))
            return client.read()

        def picture():
            data = bytearray()
            total = None
            while True:
                channel, flags, length = struct.unpack(">BBH", self.read_exact(4))
                self.assertEqual(channel, self.video_channel)
                self.assertIn(flags, (8, 10) if data else (9, 11))
                if flags == 9:
                    total, = struct.unpack(">I", self.read_exact(4))
                incoming.write(self.read_exact(length))
                data.extend(client.read(16384))
                if flags & 2:
                    break
            if total is not None:
                self.assertEqual(len(data), total)
            self.assertEqual(data[:2], bytes(2))
            return data[10:]  # skip message ID and timestamp

        send_video("0008 0800", 15)
        self.assertEqual(read_video(), bytes.fromhex("8000 0803"))
        send_video(f"8003 0802 10{window:02x}")
        self.assertEqual(read_video(), bytes.fromhex(f"8001 0801 10{index:02x}"))
        self.assertEqual(read_video(), bytes.fromhex("8007 1001"))
        send_video("8008 0801")
        session = 1

        def resume(bounce=False):
            nonlocal session
            self.assertEqual(read_video(), bytes.fromhex("8002"))  # STOP
            if bounce:
                # The Subaru can briefly grant focus, then revoke it 3 ms later.
                send_video("8008 0801 1000")
                time.sleep(.003)
                send_video("8008 0802 1000")
                self.wait_for_event("VIDEO_FOCUS native", 2)
                self.assertFalse(select.select([self.master], [], [], .32)[0])
            send_video("8008 0801 1000")
            session += 1
            self.assertEqual(read_video(), bytes.fromhex(f"8001 08{session:02x} 10{index:02x}"))

        def ack(count=1):
            send_video(f"8004 08{session:02x} 10{count:02x}")

        initial = read_video()
        self.assertEqual(initial[:2], b"\x00\x01")
        menu = picture()
        idrs = [n for n in nals(fixture) if n[0] & 31 == 5]
        self.assertEqual(menu, START + idrs[0])
        if retry_setup:
            # Use a point 52 px from the visible left edge at y=410. The
            # very first press overlaps the advertised 800x450 grid.
            with socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as ui:
                ui.bind(str(self.root / "input.sock"))
                ui.settimeout(3)
                for action in (0, 1):
                    client.write(bytes.fromhex(f"8001 1a09 0a05 0834 109a03 18{action:02x}"))
                    self.send(outgoing.read(), 11, channel=2)
                    self.assertEqual(ui.recv(16), struct.pack("<BHH", action, 515, 410))
            (self.root / "input.sock").unlink()

        with socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as control, \
             socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as live:
            control.sendto(b"\x05", str(self.root / "video.sock.control"))
            # The menu drains live video. Wait for the control event before
            # delivering the only phone keyframe on the independent socket.
            self.wait_for_event("CARPLAY_WAITING")
            marker = self.root / "video.sock.streaming"
            resumable = self.root / "video.sock.resumable"
            self.assertFalse(resumable.exists())
            self.assertFalse(marker.exists())
            if retry_setup:
                (self.root / f"dashboard-wait-{size}.h264").write_bytes(fixture)
                ack()
                self.assertEqual(read_video(), initial)
                self.assertEqual(picture(), START + idrs[0])
                # Unsuccessful RTSP attempts send session-end events without
                # ever opening a screen. They cannot reset the AA decoder.
                for _ in range(4):
                    control.sendto(b"\x04", str(self.root / "video.sock.control"))
                self.assertFalse(select.select([self.master], [], [], 0.15)[0],
                                 "failed setup sent video before the outstanding ACK")
                send_video("8008 0802")  # Home swallows the outstanding ACK
                self.wait_for_event("VIDEO_FOCUS native")
                with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as empty:
                    empty.connect(str(self.root / "video.sock"))  # EOF before first video
                resume()
                self.assertEqual(read_video(), initial)
                self.assertEqual(picture(), START + idrs[1])
                self.wait_for_event("VIDEO_FOCUS_FRAME source=waiting")
                for _ in range(4):
                    control.sendto(b"\x04", str(self.root / "video.sock.control"))
                ack()
                self.assertEqual(picture(), START + idrs[0])  # next IDR, no extra config
                self.wait_for_event("VIDEO_FOCUS_ACK", 2)
                self.assertFalse(marker.exists())
                trace = (self.root / "session.log").read_text()
                self.assertNotIn("CARPLAY_DISCONNECTED", trace)
                self.assertEqual(trace.count("TX codec_config"), 3)
                self.assertIn("AA_TOUCH_DISPLAY input=800x450 canvas=1920x1080", trace)
                # Press and release Back to menu via the encrypted input channel.
                with socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as ui:
                    ui.bind(str(self.root / "input.sock"))
                    ui.settimeout(3)
                    for action in (0, 1):  # Back at visible (209, 757)
                        client.write(bytes.fromhex(f"8001 1a0a 0a06 08d101 10f505 18{action:02x}"))
                        self.send(outgoing.read(), 11, channel=2)
                        self.assertEqual(ui.recv(16), struct.pack("<BHH", 0x80 | action, 672, 757))
                    self.wait_for_event("AA_CALIBRATION state=loaded saved=1")
                control.sendto(b"\x08", str(self.root / "video.sock.control"))
                self.wait_for_event("CARPLAY_WAIT_CANCELLED")
                ack()
                self.assertEqual(read_video(), initial)
                self.assertEqual(picture(), START + idrs[1])
                control.sendto(b"\x05", str(self.root / "video.sock.control"))
                self.wait_for_event("CARPLAY_WAITING", 2)
            live.connect(str(self.root / "video.sock"))
            payload = phone_frame(size, idrs[0])
            live.sendall(struct.pack(">IQ", len(payload), 0) + payload)
            ack()
            # A decoder retaining the first configuration must see identical
            # parameter sets, and the original slice must survive the round trip.
            self.assertEqual(read_video(), initial)
            self.assertEqual(picture(), menu)

            self.wait_for_event("CARPLAY_FIRST_FRAME")
            self.assertTrue(marker.exists())
            self.assertTrue(resumable.exists())
            if retry_setup:
                # A late teardown from the previous attempt must not close live.
                control.sendto(b"\x04", str(self.root / "video.sock.control"))

            if window == 4:
                control.sendto(struct.pack(">BBBI", 0x31, 2, 2, 48000), str(self.root / "video.sock.control"))
                # Fill the Subaru's real window. Native Home can swallow all
                # four ACKs and the queued fifth picture must be drained.
                other = phone_frame(size, idrs[1])
                for sample, expected in ((other, idrs[1]), (payload, idrs[0]), (other, idrs[1])):
                    live.sendall(struct.pack(">IQ", len(sample), 0) + sample)
                    self.assertEqual(picture(), START + expected)
                live.sendall(struct.pack(">IQ", len(payload), 0) + payload)
                self.assertFalse(select.select([self.master], [], [], 0.1)[0])
                self.wait_for_event("VIDEO_ACK_STALL unacked=4 window=4")
                metrics = self.root / "video.sock.rate"
                data = json.loads(metrics.read_text())
                self.assertEqual((data["fps"], data["phone"], data["sent"]), (30, 4, 4))
                self.assertEqual(data["bytes"], 2 * (len(payload) + len(other)))
                self.assertGreater(data["full_ms"], 1000)
                self.assertEqual((data["codec"], data["hz"], data["channels"]), (2, 48000, 2))

            # Native Home may swallow the last ACK. The Subaru simulation
            # grants focus again but never replies to a second SETUP.
            with socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as touch:
                touch.bind(str(self.root / "video.sock.touch"))
                touch.settimeout(3)
                if window == 4:
                    control.sendto(bytes([19]), str(self.root / "video.sock.control"))
                    self.assertEqual(touch.recv(16), b"\x10")
                    self.assertFalse(select.select([self.master], [], [], .05)[0])
                send_video("8008 0802")
                if subaru:
                    resume(bounce=window == 4)
                else:
                    send_video("8008 0801")
                    self.assertEqual(read_video(), bytes.fromhex("8000 0803"))
                    send_video("8003 0802 1001")
                    self.assertEqual(read_video(), bytes.fromhex(f"8001 0801 10{index:02x}"))
                    self.assertEqual(read_video(), bytes.fromhex("8007 1001"))
                    send_video("8008 0801")
                self.assertEqual(touch.recv(16), b"\x10")
                if window == 4:
                    self.assertFalse(metrics.exists())
                if index == 0:
                    # A static phone may miss the first request and send nothing.
                    self.assertEqual(touch.recv(16), b"\x10")
                if index == 1:
                    # A completely silent phone should give way to an actual
                    # waiting screen. A later IDR can still recover the stream.
                    (self.root / f"dashboard-wait-{size}.h264").write_bytes(fixture)
                    self.assertEqual(initial, read_video())
                    self.assertEqual(menu, picture())
                    self.assertIn("VIDEO_RESUME_WAITING", (self.root / "session.log").read_text())
                    self.assertFalse(marker.exists())
                    ack()
                # A stale delta frame must not reach the newly focused decoder.
                delta = START + b"\x41\x80"
                for data in (delta, payload):
                    live.sendall(struct.pack(">IQ", len(data), 0) + data)
                self.assertEqual(initial, read_video())
                self.assertEqual(menu, picture())
                if index == 1:
                    self.wait_for_event("CARPLAY_FIRST_FRAME", 2)
                self.assertTrue(marker.exists())
                trace = (self.root / "session.log").read_text()
                self.assertEqual("VIDEO_RESETUP" in trace, not subaru)
                self.assertEqual("VIDEO_RESUME_PENDING" in trace, subaru)
                self.assertIn("VIDEO_RESUME_IDR", trace.split("VIDEO_FOCUS native")[-1])
                if window == 4:
                    self.wait_for_event("VIDEO_FOCUS_FRAME source=phone")
                    # An empty ACK does not establish progress after returning.
                    send_video("8004 0801 1001")  # stale session
                    self.wait_for_event("VIDEO_STALE_ACK session=1")
                    ack(0)
                    self.wait_for_event("RX video ack n=3")
                    self.assertEqual((self.root / "session.log").read_text().count("VIDEO_FOCUS_ACK"), 1)
                    ack()
                    self.wait_for_event("VIDEO_FOCUS_ACK", 2)
                    trace = (self.root / "session.log").read_text()
                    self.assertEqual(trace.count("VIDEO_ACK_STALL"), 1)
                    self.assertEqual(trace.count("VIDEO_FOCUS_ACK"), 2)
                    self.assertIn("VIDEO_FOCUS_ACK", trace.split("VIDEO_FOCUS native")[-1])
                    self.assertIn("VIDEO_RATE ", trace)
                    # The parked owner's manual restart renegotiates once.
                    # It also works when the radio never sends another CONFIG.
                    for reply in (True, False):
                        control.sendto(bytes([11]), str(self.root / "video.sock.control"))
                        self.assertEqual(read_video(), bytes.fromhex("8002"))
                        self.assertEqual(read_video(), bytes.fromhex("8000 0803"))
                        if reply:
                            send_video("8003 0802 1004")
                        session += 1
                        self.assertEqual(read_video(), bytes.fromhex(f"8001 08{session:02x} 1000"))
                        self.assertEqual(touch.recv(16), b"\x10")
                        live.sendall(struct.pack(">IQ", len(payload), 0) + payload)
                        self.assertEqual(read_video(), initial)
                        self.assertEqual(menu, picture())
                        ack()
                    self.wait_for_event("VIDEO_SETUP_TIMEOUT")
                    send_video("8003 0802 1004")  # late CONFIG
                    self.assertFalse(select.select([self.master], [], [], .12)[0])
                if retry_setup:
                    # Phone HID uses the same canvas after Home. Try both
                    # legacy overrides, visible fine tuning and a reset.
                    for code, mode, expected in (
                        ([13], "grid", (672, 757)), ([14], "video", (280, 315)),
                        ([15, 125], "visible", (768, 315)), ([12], "auto", (743, 315)),
                    ):
                        control.sendto(bytes(code), str(self.root / "video.sock.control"))
                        self.wait_for_event(f"AA_TOUCH_MAP mode={mode} detected=0")
                        for action in (0, 2, 1):
                            client.write(bytes.fromhex(f"8001 1a0a 0a06 089802 10bb02 18{action:02x}"))
                            self.send(outgoing.read(), 11, channel=2)
                            self.assertEqual(touch.recv(16), struct.pack("<BHH", action != 1, *expected))
                    self.wait_for_event("AA_TOUCH_MAP mode=visible detected=0 shift=488")
            if retry_setup or window == 4:
                if window == 4:
                    # A partial next picture must never leak into the menu.
                    live.sendall(struct.pack(">IQ", len(payload), 0) + payload[:53])
                live.close()
                self.wait_for_event("CARPLAY_DISCONNECTED screen=menu")
                self.assertFalse(marker.exists())
                self.assertFalse(resumable.exists())
                self.assertEqual(read_video(), initial)
                # Menu pictures alternate IDR IDs. Cancel already showed
                # the second one in the waiting-retry case.
                self.assertEqual(picture(), menu if retry_setup else START + idrs[1])
            client.write(bytes.fromhex("000f 0801"))  # BYEBYE_REQUEST
            self.send(outgoing.read(), flags=11)
            incoming.write(self.receive(0, 11))
            self.assertEqual(client.read(), bytes.fromhex("0010"))
            self.assertEqual(self.child.wait(timeout=5), 0)
            self.assertFalse(display.exists())
            self.assertFalse(resumable.exists())
            self.assertFalse(marker.exists())
            self.assertIn("CARPLAY_FIRST_FRAME", (self.root / "session.log").read_text())

    def test_three_point_calibration_over_live_projection(self):
        # Even when the advertised grid is wrong, raw calibration touches
        # must reach the fitter and never pass through to a phone or menu.
        fixture = (ROOT / "assets/waiting/attente-1920x1080.h264").read_bytes()
        (self.root / "dashboard-1920x1080.h264").write_bytes(fixture)
        (self.root / "options.txt").write_text("max_resolution=0\n")
        path = self.root / "touch-v1-1920x1080-926x0-800x450.txt"
        peer, incoming, outgoing = self.discover(False, True, with_gps=True)
        status = self.root / "video.sock.calibration"

        def send(message, ch=1, flags=11):
            peer.write(bytes.fromhex(message))
            self.send(outgoing.read(), flags, channel=ch)

        def receive():
            incoming.write(self.receive(1, 11))
            return peer.read()

        def picture():
            while True:
                ch, flags, length = struct.unpack(">BBH", self.read_exact(4))
                self.assertEqual(ch, 1)
                if flags == 9:
                    self.read_exact(4)
                incoming.write(self.read_exact(length))
                data = peer.read(16384)
                if flags & 2 and data[:2] != b"\x00\x01":
                    return

        def touch(x, y):
            def varint(v):
                return bytes([v]) if v < 128 else bytes([(v & 127) | 128, v >> 7])
            pair = b"\x08" + varint(x) + b"\x10" + varint(y)
            for action in (0, 2, 1):
                send(f"8001 1a{len(pair)+4:02x} 0a{len(pair):02x} {pair.hex()} 18{action:02x}", 2)

        send("0008 0800", flags=15)
        self.assertEqual(receive(), bytes.fromhex("8000 0803"))
        send("8003 0802 1001")
        self.assertEqual(receive(), bytes.fromhex("8001 0801 1000"))
        self.assertEqual(receive(), bytes.fromhex("8007 1001"))
        send("8008 0801")
        picture()
        self.assertEqual(status.read_text().strip(), "ready 0")
        with socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as ui, \
             socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as phone, \
             socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as live:
            ui.bind(str(self.root / "input.sock"))
            phone.bind(str(self.root / "video.sock.touch"))
            ui.settimeout(3)
            phone.settimeout(3)

            def control(event):
                ui.sendto(bytes([event]), str(self.root / "video.sock.control"))

            mapping = self.root / "video.sock.touch-map"
            self.assertEqual(mapping.read_text().strip(), "0 0 0")
            for decision in (22, 21):
                ui.sendto(bytes([20, 3, 83]), str(self.root / "video.sock.control"))
                self.wait_for_event("AA_TOUCH_TRIAL mode=visible trim=-17")
                control(decision)
                self.wait_for_event(f"AA_TOUCH_TRIAL kept={int(decision == 21)}")
                self.assertEqual(mapping.read_text().strip(), "3 -17 0" if decision == 21 else "0 0 0")
            control(12)  # A phone command also updates the dashboard status.
            self.wait_for_event("AA_TOUCH_MAP mode=auto detected=0")
            self.assertEqual(mapping.read_text().strip(), "0 0 0")
            # The GPS/OBD worker can detect movement without an AA speed channel.
            motion = self.root / "video.sock.vehicle-moving"
            ui.sendto(bytes([20, 1, 100]), str(self.root / "video.sock.control"))
            self.wait_for_event("AA_TOUCH_TRIAL mode=grid")
            motion.touch()
            control(21)
            control(16)
            self.wait_for_event("AA_CALIBRATION state=moving saved=0")
            self.assertEqual(mapping.read_text().strip(), "0 0 0")
            lock = self.root / "motion-lock.txt"
            lock.write_text("false")
            ui.sendto(bytes([20, 2, 100]), str(self.root / "video.sock.control"))
            self.wait_for_event("AA_TOUCH_TRIAL mode=video")
            control(21)
            self.wait_for_event("AA_TOUCH_TRIAL kept=1", count=2)
            self.assertEqual(mapping.read_text().strip(), "2 0 0")
            self.assertTrue(motion.exists())
            control(12)
            self.wait_for_event("AA_TOUCH_MAP mode=auto detected=0", count=2)
            lock.unlink()
            motion.unlink()
            # First tap, without calibration, even inside the reported 800x450 grid.
            touch(52, 410)
            for action in (0, 2, 1):
                self.assertEqual(ui.recv(16), struct.pack("<BHH", action, 515, 410))
            control(5)
            self.wait_for_event("CARPLAY_WAITING")
            live.connect(str(self.root / "video.sock"))
            payload = phone_frame("1920x1080", next(n for n in nals(fixture) if n[0] & 31 == 5))

            def send_phone():
                live.sendall(struct.pack(">IQ", len(payload), 0) + payload)
                picture()

            send("8004 0801 1001")
            send_phone()
            self.wait_for_event("CARPLAY_FIRST_FRAME")
            # DHU center and opposite corners with a mismatched radio grid.
            for x, y in [(497, 540), (0, 0), (993, 1079)]:
                touch(x, y)
                for pressed in (1, 1, 0):
                    self.assertEqual(phone.recv(16), struct.pack("<BHH", pressed, x + 463, y))
            for outcome in ("saved", "invalid", "cancelled", "moving"):
                if outcome in ("saved", "moving"):
                    lock.write_text("false")
                    motion.touch()
                control(16)
                for step, (x, y) in enumerate([(587, 180), (1332, 180), (960, 899)], 1):
                    self.assertEqual(ui.recv(32), struct.pack("<BB4H", 192, step, 1920, 1080, x, y))
                    if outcome == "cancelled":
                        control(17)
                        break
                    if outcome == "moving":
                        lock.unlink()  # Restoring the lock cancels a running calibration.
                        break
                    (self.root / f"calibration-{step}-1920x1080.h264").write_bytes(fixture)
                    send("8004 0801 1001")
                    picture()
                    # A deliberately different origin proves a saved fit takes priority.
                    touch(x - 443 if outcome == "saved" else 400, y)
                self.wait_for_event(f"AA_CALIBRATION state={outcome} saved=1")
                lock.unlink(missing_ok=True)
                motion.unlink(missing_ok=True)
                self.assertEqual(path.read_text(), "144 889 360 1798\n")
                self.assertFalse(select.select([ui], [], [], 0)[0])
                send("8004 0801 1001")
                self.assertEqual(phone.recv(16), b"\x10")  # fresh keyframe, no stray taps
                send_phone()
                touch(52, 410)
                for pressed in (1, 1, 0):
                    self.assertEqual(phone.recv(16), struct.pack("<BHH", pressed, 495, 410))
            # GPS goes straight to the radio bridge. The adapter worker may be
            # blocked on Bluetooth and its last movement marker already stale.
            motion.touch()
            os.utime(motion, (time.time() - 22,) * 2)
            control(16)
            self.assertEqual(ui.recv(32)[:2], bytes([192, 1]))
            send("8003 0a07 1001 1802 30b817", ch=6)  # 3 m/s
            self.assertEqual(phone.recv(32)[0], 0x27)
            self.wait_for_event("AA_CALIBRATION state=moving saved=1", count=2)
            self.assertTrue((self.root / "video.sock.moving").is_file())
            control(16)
            self.wait_for_event("AA_CALIBRATION state=moving saved=1", count=3)
            send("8003 0a06 1001 1802 3064", ch=6)  # 0.1 m/s, parked drift
            send("8004 0801 1001")
            self.assertEqual({phone.recv(32)[0], phone.recv(32)[0]}, {0x10, 0x27})
            send_phone()
            self.assertFalse((self.root / "video.sock.moving").exists())
            control(18)
            self.wait_for_event("AA_CALIBRATION state=cleared saved=0")
            self.assertFalse(path.exists())
            touch(400, 225)
            self.assertEqual(phone.recv(16), struct.pack("<BHH", 1, 863, 225))
            send("000f 0801", ch=0)
            incoming.write(self.receive(0, 11))
            self.assertEqual(peer.read(), bytes.fromhex("0010"))
            self.assertEqual(self.child.wait(timeout=5), 0)
            self.assertFalse(status.exists())
            self.assertFalse(mapping.exists())

    def test_browser_head_unit(self):
        """Use the website's radio implementation to drive the real bridge."""
        directory = self.credentials()
        fixture = (ROOT / "assets/waiting/attente-1920x1080.h264").read_bytes()
        (self.root / "dashboard-1920x1080.h264").write_bytes(fixture)
        idrs = [nal for nal in nals(fixture) if nal[0] & 31 == 5]
        self.launch(directory)
        radio = Radio(Terminal(self.master), directory / "test-cert.pem")
        radio.connect([1920, 1080, 926, 0], [800, 450], True)
        self.assertEqual((self.root / "video.sock.display").read_text(), "1920 1080 926 0 800 450\n")

        def picture():
            packets = []
            deadline = time.monotonic() + 4
            while not packets or packets[-1][:2] != bytes(2):
                self.assertLess(time.monotonic(), deadline, "no complete picture")
                radio.poll(packets.append)
            return packets

        config, home = picture()
        self.assertEqual(config[:2], b"\0\x01")
        self.assertEqual(home[10:], START + idrs[0])
        self.assertEqual((self.root / "video.sock.night").read_text(), "1\n")
        radio.light(False)
        self.wait_for_event("AA_NIGHT_MODE night=0")
        for report in [(0, 994, 50), (0, 10, -1), (2, 0, 0), (False, 0, 0)]:
            with self.assertRaises(ValueError):
                radio.touch(*report)

        with socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as phone, \
             socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as video:
            phone.sendto(b"\x05", str(self.root / "video.sock.control"))
            self.wait_for_event("CARPLAY_WAITING")
            video.connect(str(self.root / "video.sock"))
            # More than a full window of fragmented frames requires working
            # acknowledgments. Use the receiver wire format and iPhone SPS.
            for index in range(6):
                idr = idrs[index % 2]
                data = phone_frame("1920x1080", idr)
                video.sendall(struct.pack(">IQ", len(data), index * 33333) + data)
                packets = picture()
                if not index:
                    self.assertEqual(packets[0], config)
                self.assertEqual(packets[-1][10:], START + idr)
            self.wait_for_event("CARPLAY_FIRST_FRAME")
            phone.bind(str(self.root / "video.sock.touch"))
            phone.settimeout(2)
            for action, x, y in [(0, 0, 0), (2, 500, 300), (1, 993, 1079)]:
                radio.touch(action, x, y)
                self.assertEqual(phone.recv(16), struct.pack("<BHH", action != 1, x + 463, y))
        self.wait_for_event("CARPLAY_DISCONNECTED screen=menu")
        self.assertEqual(picture()[-1][10:], START + idrs[1])
        radio.disconnect()
        self.assertEqual(self.child.wait(timeout=5), 0)
        self.assertFalse((self.root / "video.sock.display").exists())

    def test_subaru_waiting_retries_home_touch_and_recovery(self):
        self.check_handoff("1920x1080", 0, retry_setup=True)

    def test_subaru_home_with_four_unacknowledged_frames(self):
        self.check_handoff("1920x1080", 0, window=4)

    def test_handoff_1080(self):
        self.check_handoff("1920x1080", 0)

    def test_handoff_480(self):
        self.check_handoff("800x480", 1)

    def test_handoff_720(self):
        self.check_handoff("1280x720", 2)


if __name__ == "__main__":
    unittest.main()
