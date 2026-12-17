"""Exercise the Pi boot script's control flow without an SD card or U-Boot."""

from pathlib import Path
import subprocess
import unittest


BOARD = Path(__file__).resolve().parents[1] / "os/board/rpi02w"
# The script uses the shell-compatible subset of U-Boot hush. Log saves
# separately from reads so a decrement after loading cannot pass this test.
COMMANDS = r"""
setenv() { name=$1; shift; export "$name=$*"; }
setexpr() { export "$1=$(($2 - $4))"; }
saveenv() {
    echo "save $BOOT_A_LEFT $BOOT_B_LEFT"
    test "$fault" != save
}
sqfsload() {
    echo "read $2 $4"
    test "$fault" != "$2$4"
}
fdt() { return 1; }
booti() { echo "$bootargs"; exit 0; }
reset() { echo reset; exit 0; }
"""


class BootSelectionTests(unittest.TestCase):
    def test_zero_2_w_firmware_handoff(self):
        settings = dict(line.split("=", 1) for line in (BOARD / "config.txt").read_text().splitlines()
                        if "=" in line and not line.startswith("#"))
        self.assertEqual(settings["arm_64bit"], "1")
        self.assertEqual(settings["kernel"], "u-boot.bin")
        self.assertEqual(settings["device_tree"], "bcm2710-rpi-zero-2-w.dtb")
        self.assertEqual(settings["enable_uart"], "1")

    def boot(self, order="A B", a="3", b="3", fault=""):
        return subprocess.run(
            ["/bin/sh"], input=COMMANDS + (BOARD / "boot.cmd").read_text(),
            env={"BOOT_ORDER": order, "BOOT_A_LEFT": a, "BOOT_B_LEFT": b, "fault": fault},
            text=True, capture_output=True, check=True, timeout=3,
        ).stdout.splitlines()

    def test_stable_power_cycles_never_consume_attempts(self):
        for order, slot, part in [("A B", "A", 2), ("B A", "B", 3), ("", "A", 2)]:
            log = self.boot(order)
            self.assertEqual(log[:-1], [f"read 0:{part} /boot/Image", f"read 0:{part} /boot/board.dtb"])
            self.assertIn(f"root=/dev/mmcblk0p{part}", log[-1])
            self.assertIn("console=tty1", log[-1].split())
            self.assertIn(f"rauc.slot={slot} tarmac.boot=stable watchdog.open_timeout=0", log[-1])

    def test_trial_spends_an_attempt_before_loading_the_matching_kernel(self):
        for order, a, b, saved, part in [
            ("B A", "3", "2", "3 1", 3), ("B A", "3", "1", "3 0", 3),
            ("A B", "2", "3", "1 3", 2), ("A B", "1", "3", "0 3", 2),
        ]:
            log = self.boot(order, a, b)
            self.assertEqual(log[:-1], [f"save {saved}", f"read 0:{part} /boot/Image",
                                        f"read 0:{part} /boot/board.dtb"])
            self.assertIn(f"root=/dev/mmcblk0p{part}", log[-1])
            self.assertIn(f"rauc.slot={order[0]} tarmac.boot=trial", log[-1])
            self.assertNotIn("watchdog.open_timeout=0", log[-1])

    def test_unbootable_or_unrecorded_trials_cannot_run(self):
        for count, fault in [("2", "save"), ("0", ""), ("99", ""), ("", "")]:
            log = self.boot("B A", "3", count, fault)
            self.assertFalse(any(line.startswith("read 0:3") for line in log))
            self.assertIn("rauc.slot=A tarmac.boot=stable", log[-1])
        self.assertIn("rauc.slot=B tarmac.boot=stable", self.boot(a="0")[-1])
        self.assertEqual(self.boot(a="0", b="0"), ["reset"])

    def test_corrupt_trial_consumes_bounded_retries_before_fallback(self):
        for image in ["Image", "board.dtb"]:
            log = self.boot("B A", "3", "2", f"0:3/boot/{image}")
            self.assertEqual(log[0], "save 3 1")
            self.assertEqual(log[-1], "reset")
            self.assertIn("rauc.slot=B tarmac.boot=stable", self.boot(fault=f"0:2/boot/{image}")[-1])
