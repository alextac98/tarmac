"""Exercise both boot scripts without an SD card or U-Boot."""

from pathlib import Path
import subprocess
import unittest


BOARDS = Path(__file__).resolve().parents[1] / "os/board"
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


class BootSelection:
    """Run identical recovery scenarios for each board's physical SD slot."""

    def boot(self, order="A B", a="3", b="3", fault=""):
        return subprocess.run(
            ["/bin/sh"], input=COMMANDS + (self.board / "boot.cmd").read_text(),
            env={"BOOT_ORDER": order, "BOOT_A_LEFT": a, "BOOT_B_LEFT": b, "fault": fault},
            text=True, capture_output=True, check=True, timeout=3,
        ).stdout.splitlines()

    def test_stable_power_cycles_never_consume_attempts(self):
        for order, slot, part in [("A B", "A", 2), ("B A", "B", 3), ("", "A", 2)]:
            log = self.boot(order)
            self.assertEqual(log[:-1], [f"read {self.mmc}:{part} /boot/Image", f"read {self.mmc}:{part} /boot/board.dtb"])
            self.assertIn(f"root=/dev/mmcblk{self.mmc}p{part}", log[-1])
            self.assertIn(self.console, log[-1].split())
            self.assertIn(f"rauc.slot={slot} tarmac.boot=stable watchdog.open_timeout=0", log[-1])

    def test_trial_spends_an_attempt_before_loading_the_matching_kernel(self):
        for order, a, b, saved, part in [
            ("B A", "3", "2", "3 1", 3), ("B A", "3", "1", "3 0", 3),
            ("A B", "2", "3", "1 3", 2), ("A B", "1", "3", "0 3", 2),
        ]:
            log = self.boot(order, a, b)
            self.assertEqual(log[:-1], [f"save {saved}", f"read {self.mmc}:{part} /boot/Image",
                                        f"read {self.mmc}:{part} /boot/board.dtb"])
            self.assertIn(f"root=/dev/mmcblk{self.mmc}p{part}", log[-1])
            self.assertIn(f"rauc.slot={order[0]} tarmac.boot=trial", log[-1])
            self.assertNotIn("watchdog.open_timeout=0", log[-1])

    def test_unbootable_or_unrecorded_trials_cannot_run(self):
        for count, fault in [("2", "save"), ("0", ""), ("99", ""), ("", "")]:
            log = self.boot("B A", "3", count, fault)
            self.assertFalse(any(line.startswith(f"read {self.mmc}:3") for line in log))
            self.assertIn("rauc.slot=A tarmac.boot=stable", log[-1])
        self.assertIn("rauc.slot=B tarmac.boot=stable", self.boot(a="0")[-1])
        self.assertEqual(self.boot(a="0", b="0"), ["reset"])

    def test_corrupt_trial_consumes_bounded_retries_before_fallback(self):
        for image in ["Image", "board.dtb"]:
            log = self.boot("B A", "3", "2", f"{self.mmc}:3/boot/{image}")
            self.assertEqual(log[0], "save 3 1")
            self.assertEqual(log[-1], "reset")
            self.assertIn("rauc.slot=B tarmac.boot=stable", self.boot(fault=f"{self.mmc}:2/boot/{image}")[-1])


class RaspberryPiBootTests(BootSelection, unittest.TestCase):
    board = BOARDS / "rpi02w"
    mmc = 0
    console = "console=tty1"

    def test_zero_2_w_firmware_handoff(self):
        settings = dict(line.split("=", 1) for line in (self.board / "config.txt").read_text().splitlines()
                        if "=" in line and not line.startswith("#"))
        self.assertEqual(settings["arm_64bit"], "1")
        self.assertEqual(settings["kernel"], "u-boot.bin")
        self.assertEqual(settings["device_tree"], "bcm2710-rpi-zero-2-w.dtb")
        self.assertEqual(settings["enable_uart"], "1")


class RadxaBootTests(BootSelection, unittest.TestCase):
    board = BOARDS / "radxa-zero3w"
    mmc = 1
    console = "console=ttyS2,1500000n8"

    def test_never_use_emmc_for_updates_or_owner_data(self):
        etc = self.board / "rootfs-overlay/etc"
        config = (etc / "rauc/system.conf").read_text().splitlines()
        self.assertIn("compatible=tarmac-radxa-zero3w-ab1", config)
        self.assertEqual([line for line in config if line.startswith("device=")],
                         ["device=/dev/mmcblk1p2", "device=/dev/mmcblk1p3"])
        board = (etc / "tarmac-board").read_text().splitlines()
        self.assertIn("boot_device=/dev/mmcblk1p1", board)
        self.assertIn("data_device=/dev/mmcblk1p4", board)
        for line in (etc / "fw_env.config").read_text().splitlines():
            self.assertEqual(line.split()[0], "/dev/mmcblk1")
