"""Catch changes to genimage offsets and U-Boot state before shipping a card."""

from pathlib import Path
import struct
import sys
import zlib

MIB = 1024 * 1024
images = Path(sys.argv[1])
root = images / "rootfs.squashfs"
env_config = Path(__file__).parent / "rootfs-overlay/etc/fw_env.config"


def require(ok, message):
    if not ok:
        raise SystemExit(f"Invalid Pi image: {message}")


with (images / "tarmac-os.img").open("rb") as card:
    mbr = card.read(512)
    require(mbr[510:] == b"\x55\xaa", "MBR signature")
    partitions = [(0x0C, 4, 64), (0x83, 68, 128), (0x83, 196, 128), (0x83, 324, 512)]
    for i, (expected_type, start, size) in enumerate(partitions):
        kind, sector, length = struct.unpack_from("<B3xII", mbr, 450 + i * 16)
        require((kind, sector * 512, length * 512) == (expected_type, start * MIB, size * MIB),
                f"partition {i + 1}")

    copies = [line.split() for line in env_config.read_text().splitlines()]
    require(len(copies) == 2, "missing redundant environment")
    for i, (device, offset, size) in enumerate(copies, 1):
        require(device == "/dev/mmcblk0" and int(offset, 0) == i * MIB and int(size, 0) == 0x4000,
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
