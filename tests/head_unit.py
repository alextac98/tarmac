"""Extra head unit checks with the local server dependencies. No hardware access."""
from contextlib import contextmanager
import json
from http.client import HTTPConnection
from pathlib import Path
import runpy
import socket
import subprocess
import threading
import unittest
from unittest.mock import MagicMock, PropertyMock, patch

from websockets.exceptions import ConnectionClosedError, InvalidStatus
from websockets.sync.client import connect
from websockets.sync.server import serve

ROOT = Path(__file__).resolve().parents[1]
HeadUnit = runpy.run_path(str(ROOT / "scripts/dev-head-unit.py"))["HeadUnit"]
import tarmac_usb
from head_unit import demo


class HeadUnitTests(unittest.TestCase):
    def start(self, certificate=None):
        app = HeadUnit(certificate)
        server = serve(app.handle, "127.0.0.1", 0, process_request=app.request, compression=None)
        self.addCleanup(server.shutdown)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.host = "127.0.0.1:" + str(server.socket.getsockname()[1])
        self.app = app

    def open(self, token=""):
        ws = connect("ws://" + self.host + "/project", origin="http://" + self.host, proxy=None)
        self.addCleanup(ws.close)
        ws.send(json.dumps(dict(token=token, layout=0, night=True)))
        return ws

    @patch("tarmac_usb.usb.core.find")
    def test_usb_access_checks_precede_discovery(self, find):
        self.start("unused")
        http = HTTPConnection(self.host, timeout=3)
        self.addCleanup(http.close)
        http.request("GET", "/layouts.json", headers={"Host": "outside.example"})
        self.assertEqual(http.getresponse().status, 403)
        http.request("GET", "/layouts.json")
        settings = http.getresponse().read()
        self.assertTrue(json.loads(settings)["usb"])
        self.assertNotIn(self.app.token.encode(), settings)
        with self.assertRaises(InvalidStatus) as denied:
            connect("ws://" + self.host + "/project", origin="http://outside.example", proxy=None)
        self.assertEqual(denied.exception.response.status_code, 403)
        with self.assertRaises(ConnectionClosedError):
            self.open("wrong").recv(timeout=3)
        find.assert_not_called()
        # A phone using the same USB IDs must never receive a vendor command.
        phone = MagicMock(idProduct=tarmac_usb.MTP, product="Phone")
        find.return_value = [phone]
        with self.assertRaisesRegex(ConnectionClosedError, "No Tarmac found"):
            self.open(self.app.token).recv(timeout=3)
        phone.ctrl_transfer.assert_not_called()
        type(phone).product = PropertyMock(side_effect=ValueError("The device has no langid"))
        with self.assertRaisesRegex(ConnectionClosedError, "USB permissions"):
            self.open(self.app.token).recv(timeout=3)
        board = MagicMock(idProduct=tarmac_usb.ACCESSORY, product="Tarmac", manufacturer="Tarmac",
                          serial_number="CATPLAY_AA_LAB_KERNEL_QUEUE")
        for order in ([phone, board], [board, phone]):
            find.return_value = order
            self.assertEqual(tarmac_usb.devices(), [board])
        phone.ctrl_transfer.assert_not_called()

    @patch("tarmac_usb.usb.util.dispose_resources")
    @patch("tarmac_usb.usb.core.find")
    def test_accessory_switch_stays_on_the_same_port(self, find, dispose):
        def board(product, port):
            return MagicMock(bus=3, port_numbers=(port,), idProduct=product,
                             manufacturer="Tarmac", product="Tarmac", serial_number="CATPLAY_AA_LAB_KERNEL_QUEUE")
        mtp, other, active = board(tarmac_usb.MTP, 1), board(tarmac_usb.ACCESSORY, 2), board(tarmac_usb.ACCESSORY, 1)
        mtp.ctrl_transfer.return_value = b"\x02\x00"
        pending = board(tarmac_usb.ACCESSORY, 1)
        type(pending).product = PropertyMock(side_effect=ValueError("The device has no langid"))
        active.get_active_configuration.side_effect = [tarmac_usb.usb.core.USBError("Not configured"), MagicMock()]
        find.side_effect = [[other, pending], [active], [active]]
        self.assertIs(tarmac_usb.accessory(mtp), active)
        self.assertEqual(find.call_count, 3)
        self.assertEqual([c.args[1] for c in mtp.ctrl_transfer.call_args_list], [51, 52, 52, 52, 52, 53])
        dispose.assert_called_once_with(mtp)
        self.assertIs(tarmac_usb.accessory(active), active)
        active.ctrl_transfer.assert_not_called()

    @patch("tarmac_usb.usb.util.dispose_resources")
    @patch("tarmac_usb.usb.util.claim_interface")
    @patch("tarmac_usb.usb.core.find")
    def test_usb_transport_with_simulated_endpoints(self, find, claim, dispose):
        device = MagicMock(idProduct=tarmac_usb.ACCESSORY, product="Tarmac",
                           manufacturer="Tarmac", serial_number="CATPLAY_AA_LAB_KERNEL_QUEUE")
        find.return_value = [device]
        interface = MagicMock(bInterfaceClass=255, bInterfaceSubClass=255, bInterfaceNumber=0)
        device.get_active_configuration.return_value = {(0, 0): interface}
        source = MagicMock(bEndpointAddress=0x82, bmAttributes=2)
        sink = MagicMock(bEndpointAddress=3, bmAttributes=2)
        interface.__iter__.return_value = [sink, source]
        # Exercise the USB connection path, including TLS, through the real
        # bridge. The only substitutes are the USB descriptors and transfers.
        with demo() as (local, folder):
            def write(data, timeout):
                local.link.write(data)
                return len(data)

            def read(length, timeout):
                data = local.link.read(timeout / 1000)
                if not data:
                    raise tarmac_usb.usb.core.USBTimeoutError("No data")
                return data

            source.read.side_effect = read
            sink.write.side_effect = write
            # A fit from a physical radio sending full-canvas coordinates
            # would turn a center tap into one near the left edge.
            saved = folder / "touch-v1-1920x1080-926x0-800x450.txt"
            saved.write_text("587 1332 360 1798\n")
            cert = folder / "test-cert.pem"
            layout = next(item for item in HeadUnit(cert).layouts if item["mode"] == [1920, 1080, 926, 0])
            with tarmac_usb.connected(cert) as radio:
                radio.connect(layout["mode"], layout["grid"], False)
                self.assertEqual((folder / "video.sock.display").read_text(), "1920 1080 926 0 994 1080\n")
                self.assertEqual((folder / "video.sock.calibration").read_text(), "ready 0\n")
                radio.disconnect()
            self.assertEqual(saved.read_text(), "587 1332 360 1798\n")
        claim.assert_called_once_with(device, 0)
        dispose.assert_called_once_with(device)

    def test_one_viewer_gets_the_encoded_dashboard(self):
        self.start()
        ws = self.open()
        self.assertEqual(ws.recv(timeout=10)[:2], b"\x00\x01")
        self.assertEqual(ws.recv(timeout=3)[:2], bytes(2))
        with self.assertRaisesRegex(ConnectionClosedError, "Disconnect the other"):
            self.open().recv(timeout=3)
        # Home -> Open CarPlay. The next parameter sets mark the switch.
        for action in (0, 1):
            ws.send(json.dumps([action, 255, 455]))
        for _ in range(4):
            if ws.recv(timeout=3)[:2] == b"\x00\x01":
                break
        else:
            self.fail("No waiting screen")
        self.assertEqual(ws.recv(timeout=3)[:2], bytes(2))
        ws.close()
        # Reload immediately, while the first connection may still be closing.
        again = self.open()
        self.assertEqual(again.recv(timeout=10)[:2], b"\x00\x01")
        again.close()
        self.assertTrue(self.app.lock.acquire(timeout=3))
        self.app.lock.release()

    def test_demo_worker_exit_allows_reconnect(self):
        self.start()
        launch = subprocess.Popen
        workers = {}

        def record(command, *args, **kwargs):
            child = launch(command, *args, **kwargs)
            workers[Path(command[0]).name] = child
            return child

        with patch("subprocess.Popen", record):
            for name in ("tarmac-dashboard", "aa-phone"):
                with self.subTest(worker=name), self.open() as ws:
                    self.assertEqual(ws.recv(timeout=10)[:2], b"\x00\x01")
                    self.assertEqual(ws.recv(timeout=3)[:2], bytes(2))
                    workers[name].terminate()
                    with self.assertRaises(ConnectionClosedError):
                        for _ in range(8):
                            ws.recv(timeout=3)

    def test_stalled_viewer_releases_session(self):
        self.start()
        sending = threading.Event()

        class Stream:
            def poll(self, send):
                sending.set()
                send(bytes(512 * 1024))

        @contextmanager
        def stream(*args):
            yield Stream(), None

        # Pause reads after the WebSocket queue fills, as a suspended tab can.
        with patch.dict(HeadUnit.session.__globals__, projection=stream), socket.socket() as sock:
            sock.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 4096)
            sock.connect(("127.0.0.1", int(self.host.split(":")[1])))
            with connect("ws://" + self.host + "/project", origin="http://" + self.host,
                         proxy=None, sock=sock, max_queue=1, close_timeout=0.2) as ws:
                ws.send(json.dumps(dict(token="", layout=0, night=True)))
                self.assertTrue(sending.wait(3))
                self.assertTrue(self.app.lock.acquire(timeout=6))
                self.app.lock.release()


if __name__ == "__main__":
    unittest.main()
