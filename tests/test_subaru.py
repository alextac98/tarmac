"""Exercise the same selector used by Buildroot, without entering its start path."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
USB = ROOT / "os/board/rpi02w/rootfs-overlay/etc/init.d/S15usb"
PROFILE = ROOT / "profiles/subaru-impreza-rs"


def inspect_profile(path):
    return subprocess.check_output(
        ["sh", USB, "profile", path], text=True,
        env={**os.environ, "AA_MTP_DISCOVERY": "0", "AA_VIDEO_RESUME_IN_PLACE": "1"},
    ).splitlines()


class ImprezaProfileTests(unittest.TestCase):
    def test_parked_configuration(self):
        self.assertEqual(inspect_profile(PROFILE / "usb-profile"), [
            "pre_accessory=1 legacy_mtp=1 aoa_protocol=2 mtp_probe_retry=1 mtp_fallback_ms=12000",
            "AA_MTP_DISCOVERY=1", "AA_VIDEO_RESUME_IN_PLACE=1",
        ])
        self.assertEqual((PROFILE / "options.txt").read_text(),
                         "max_resolution=480\ntouch=true\nassist_buttons=false\nauto_start=false\n")

    def test_missing_and_unknown_selectors_keep_direct_discovery(self):
        with tempfile.TemporaryDirectory() as folder:
            selector = Path(folder) / "usb-profile"
            self.assertEqual(inspect_profile(selector), ["aoa_protocol=2"])
            selector.write_text("subaru-impreza-rs\nlegacy_mtp=1\n")
            self.assertEqual(inspect_profile(selector), ["aoa_protocol=2"])
