"""Catch changes to genimage offsets and U-Boot state before shipping a card."""

from pathlib import Path
import struct
import sys
import zlib

MIB = 1024 * 1024
images = Path(sys.argv[1])
root = images / "rootfs.squashfs"
board = Path(sys.argv[2])
env_config = board / "rootfs-overlay/etc/fw_env.config"
# Boot FAT start, redundant environment offsets (MiB), microSD device.
boot, offsets, disk = {
    "rpi02w": (4, (1, 2), "/dev/mmcblk0"),
    "radxa-zero3w": (16, (14, 15), "/dev/mmcblk1"),
}[board.name]


def require(ok, message):
    if not ok:
        raise SystemExit(f"Invalid {board.name} image: {message}")


with (images / "tarmac-os.img").open("rb") as card:
    mbr = card.read(512)
    require(mbr[510:] == b"\x55\xaa", "MBR signature")
    partitions = [(0x0C, boot, 64), (0x83, boot + 64, 128),
                  (0x83, boot + 192, 128), (0x83, boot + 320, 512)]
    for i, (expected_type, start, size) in enumerate(partitions):
        kind, sector, length = struct.unpack_from("<B3xII", mbr, 450 + i * 16)
        require((kind, sector * 512, length * 512) == (expected_type, start * MIB, size * MIB),
                f"partition {i + 1}")

    if board.name == "radxa-zero3w":
        loader = (images / "u-boot-rockchip.bin").read_bytes()
        start = 64 * 512
        require(loader.startswith(b"RKNS"), "Rockchip loader header")
        require(len(loader) <= offsets[0] * MIB - start, "Rockchip loader size")
        card.seek(start)
        require(card.read(len(loader)) == loader, "loader missing at sector 64")
        # SPL loads the FIT at sector 16384. Check the FDT magic there too.
        card.seek(16384 * 512)
        require(card.read(4) == b"\xd0\x0d\xfe\xed", "U-Boot FIT missing")

    copies = [line.split() for line in env_config.read_text().splitlines()]
    require(len(copies) == 2, "missing redundant environment")
    for i, (device, offset, size) in enumerate(copies, 1):
        require(device == disk and int(offset, 0) == offsets[i - 1] * MIB and int(size, 0) == 0x4000,
                "fw_env.config disagrees with boot layout")
        card.seek(int(offset, 0))
        env = card.read(int(size, 0))
        require(struct.unpack_from("<I", env)[0] == zlib.crc32(env[5:]), f"environment {i} CRC")
        entries = env[5:].split(b"\0\0", 1)[0].split(b"\0")
        for entry in (b"BOOT_ORDER=A B", b"BOOT_A_LEFT=3", b"BOOT_B_LEFT=3"):
            require(entry in entries, f"environment {i} missing {entry!r}")

    require(0 < root.stat().st_size <= 128 * MIB, "root slot size")
    for slot, (_, start, _) in zip("AB", partitions[1:3]):
        card.seek(start * MIB)
        with root.open("rb") as source:
            while chunk := source.read(MIB):
                require(card.read(len(chunk)) == chunk, f"slot {slot} differs from rootfs")
