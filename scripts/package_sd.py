#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Stage verified factory images for GitHub Releases."""
from __future__ import annotations

import argparse
from pathlib import Path
import shutil
import subprocess
import tempfile

from sd_image import BOOT_MIB, MIB, digest, image_name, unpack

ROOT = Path(__file__).resolve().parents[1]


def check_system(card: Path, board: str, version: str) -> None:
    boot = BOOT_MIB[board] * MIB
    # Examine the filesystems actually leaving CI, including the second OS slot.
    with card.open("rb") as source:
        source.seek(boot + 64 * MIB)
        for slot in ("A", "B"):
            cmd = ["unsquashfs", "-o", str(source.tell())]
            metadata = subprocess.check_output([*cmd, "-cat", card, "etc/tarmac/board",
                                                "etc/tarmac/os-version", "etc/tarmac/version"], text=True)
            if metadata.splitlines() != [board, version, version]:
                raise ValueError(f"OS slot {slot} does not match the release board and version.")
            files = subprocess.check_output([*cmd, "-ls", card], text=True).splitlines()
            forbidden = {"certificate.p7b", "identity.pk8", "test-cert.pem", "test-key.pem",
                         "wifi-pass.txt", "owner-code.txt", "authorized_keys", "https.pem", "bench.raucb"}
            if any(name.startswith("squashfs-root/data/") or Path(name).name in forbidden for name in files):
                raise ValueError(f"OS slot {slot} contains private or bench inputs.")
            source.seek(128 * MIB, 1)
        with tempfile.NamedTemporaryFile(dir=card.parent) as data:
            shutil.copyfileobj(source, data, length=MIB)
            data.flush()
            for directory, expected in [("/", {".", "..", "lost+found"}), ("/lost+found", {".", ".."})]:
                listing = subprocess.check_output(["debugfs", "-R", f"ls -p {directory}", data.name],
                                                  text=True, stderr=subprocess.PIPE)
                # Unused directory slots have inode zero.
                names = {line.split("/")[5] for line in listing.splitlines()
                         if line.startswith("/") and not line.startswith("/0/")}
                if names != expected:
                    raise ValueError("Expected an empty factory data partition.")


def package_image(base: Path, out: Path, board: str, version: str) -> None:
    name = image_name(board, version)
    raw = base / "tarmac-os.img"
    archive = out / (name + ".xz")
    shutil.copyfile(base / "tarmac-os.img.xz", archive)
    raw_hash, xz_hash = digest(raw), digest(archive)
    original = (base / "SHA256SUMS").read_text().splitlines()
    if f"{raw_hash}  tarmac-os.img" not in original or f"{xz_hash}  tarmac-os.img.xz" not in original:
        raise ValueError("Factory build checksum mismatch.")
    with tempfile.TemporaryDirectory(dir=out) as tmp:
        card = Path(tmp) / name
        unpack(archive, card, board, raw_hash)
        check_system(card, board, version)
    (out / f"{board}.sums").write_text(f"{raw_hash}  {name}\n{xz_hash}  {archive.name}\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("board", choices=BOOT_MIB)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    args.output.mkdir(parents=True)
    package_image(ROOT / "local/os" / args.board, args.output, args.board,
                  (ROOT / "VERSION").read_text().strip())
