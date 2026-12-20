# SPDX-License-Identifier: GPL-3.0-or-later
"""SD layout shared by the release packager and the private image builder."""
from __future__ import annotations

import hashlib
import lzma
from pathlib import Path
import re
import struct
import subprocess

MIB = 1024 * 1024
BOOT_MIB = {"rpi02w": 4, "radxa-zero3w": 16}
VERSION = r"[0-9]+\.[0-9]+\.[0-9]+"
PI_BOOT = {"bcm2710-rpi-zero-2-w.dtb", "bootcode.bin", "cmdline.txt", "config.txt",
           "fixup.dat", "start.elf", "overlays/", "u-boot.bin", "overlays/README",
           "overlays/overlay_map.dtb", "overlays/dwc2.dtbo"}


def digest(path: Path) -> str:
    result = hashlib.sha256()
    with path.open("rb") as source:
        while chunk := source.read(MIB):
            result.update(chunk)
    return result.hexdigest()


def image_name(board: str, version: str) -> str:
    if board not in BOOT_MIB or not re.fullmatch(VERSION, version):
        raise ValueError("Expected a supported board and an X.Y.Z release version.")
    return f"tarmac-{board}-{version}.img"


def boot_offset(card: Path) -> int:
    with card.open("rb") as stream:
        mbr = stream.read(512)
        if len(mbr) != 512 or mbr[510:] != b"\x55\xaa" or mbr[450] != 0x0C:
            raise ValueError("Expected a Tarmac SD image with a FAT boot partition.")
        offset = struct.unpack_from("<I", mbr, 454)[0] * 512
        stream.seek(offset)
        boot = stream.read(512)
        if b"TARMACBOOT " not in (boot[43:54], boot[71:82]):
            raise ValueError("Missing TARMACBOOT partition.")
        return offset


def check_factory_image(card: Path, board: str) -> None:
    start = BOOT_MIB[board]
    if boot_offset(card) != start * MIB or card.stat().st_size != (start + 832) * MIB:
        raise ValueError(f"Incorrect SD image layout for {board}.")
    with card.open("rb") as stream:
        mbr = stream.read(512)
        for i, (offset, size) in enumerate(((0, 64), (64, 128), (192, 128), (320, 512))):
            part = struct.unpack_from("<B3xII", mbr, 450 + i * 16)
            if part != (0x83 if i else 0x0C, (start + offset) * MIB // 512, size * MIB // 512):
                raise ValueError(f"Invalid {board} partition {i + 1}.")
    entries = subprocess.check_output(
        ["mdir", "-a", "-b", "-s", "-i", f"{card}@@{start * MIB}", "::/"], text=True)
    files = {line.removeprefix("::/") for line in entries.splitlines()}
    expected = {"boot.scr"}
    if board == "rpi02w":
        expected.update(PI_BOOT)
        expected.update(name for name in files if re.fullmatch(r"overlays/[^/]+\.dtbo", name))
    if files != expected:
        raise ValueError("Expected an unprovisioned factory boot partition with only board boot files.")


def unpack(archive: Path, card: Path, board: str, expected_hash: str) -> None:
    size = (BOOT_MIB[board] + 832) * MIB
    result = hashlib.sha256()
    with lzma.open(archive) as source, card.open("xb") as target:
        while chunk := source.read(MIB):
            if target.tell() + len(chunk) > size:
                raise ValueError("Expanded image exceeds the expected card layout.")
            result.update(chunk)
            target.write(chunk)
    if result.hexdigest() != expected_hash:
        raise ValueError("Raw image checksum mismatch.")
    check_factory_image(card, board)


def inject(card: Path, files: dict[str, bytes]) -> None:
    copy = ["mcopy", "-i", f"{card}@@{boot_offset(card)}"]
    for name, data in files.items():
        subprocess.run([*copy, "-o", "-", f"::/{name}"], input=data, check=True)
        if subprocess.check_output([*copy, f"::/{name}", "-"]) != data:
            raise ValueError(f"Card image failed readback for {name}.")
