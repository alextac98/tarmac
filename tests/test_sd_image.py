# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline checks for the public factory image gate."""
import hashlib
import lzma
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile
import unittest

from scripts import sd_image

MIB = sd_image.MIB
BOARD = "radxa-zero3w"
NAME = "tarmac-radxa-zero3w-3.2.1.img"


class FactoryTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.base = Path(tmp.name)

    def test_reject_mislabeled_releases_and_corrupt_raw_images(self):
        self.assertEqual(sd_image.image_name(BOARD, "3.2.1"), NAME)
        for board, version in [(BOARD, "../other"), ("invalid", "3.2.1")]:
            with self.assertRaises(ValueError):
                sd_image.image_name(board, version)
        archive = self.base / (NAME + ".xz")
        archive.write_bytes(lzma.compress(b"wrong image"))
        with self.assertRaisesRegex(ValueError, "checksum"):
            sd_image.unpack(archive, self.base / NAME, BOARD, hashlib.sha256(b"expected").hexdigest())

    @unittest.skipUnless(shutil.which("mformat"), "needs mtools")
    def test_reject_private_boot_or_wrong_layout(self):
        image = self.base / NAME
        mbr = bytearray(512)
        mbr[510:] = b"\x55\xaa"
        for i, (start, length) in enumerate([(16, 64), (80, 128), (208, 128), (336, 512)]):
            struct.pack_into("<B3xII", mbr, 450 + 16 * i, 0x83 if i else 0x0c, start * 2048, length * 2048)
        with image.open("wb") as f:
            f.write(mbr)
            f.truncate(848 * MIB)
        subprocess.run(["mformat", "-i", f"{image}@@{16*MIB}", "-T", str(64 * 2048),
                        "-v", "TARMACBOOT", "::"], check=True)
        sd_image.inject(image, {"boot.scr": b"boot"})
        sd_image.check_factory_image(image, BOARD)
        with self.assertRaises(ValueError):
            sd_image.check_factory_image(image, "rpi02w")
        sd_image.inject(image, {"identity.pk8": b"synthetic"})
        with self.assertRaisesRegex(ValueError, "unprovisioned"):
            sd_image.check_factory_image(image, BOARD)
