#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Create a private, flashable copy after the clean OS build has finished."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

from provision import ROOT, saved_carplay
from sd_image import digest, inject


def personalize(board: str, pair: dict[str, bytes]) -> None:
    base = ROOT / "local/os" / board
    out = ROOT / "local/private" / board
    out.mkdir(parents=True, mode=0o700, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=out) as tmp:
        card = Path(tmp) / "tarmac-os-carplay.img"
        source = base / "tarmac-os.img"
        shutil.copyfile(source, card)
        if f"{digest(card)}  {source.name}" not in (base / "SHA256SUMS").read_text().splitlines():
            raise ValueError("Base SD image checksum failed. Rebuild with make os.")

        inject(card, pair)

        compressed = card.with_suffix(".img.xz")
        with compressed.open("xb") as target:
            subprocess.run(["xz", "-T0", "-6", "-c", card], stdout=target, check=True)
        sums = Path(tmp) / "SHA256SUMS"
        sums.write_text(f"{digest(compressed)}  {compressed.name}\n")
        compressed.replace(out / compressed.name)
        sums.replace(out / sums.name)
    print(f"Flash this private CarPlay image: {out / compressed.name}")
    print("Contains your private key. Never publish or share this image.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("board", choices=[p.name.removeprefix("tarmac_").removesuffix("_defconfig")
                                         for p in (ROOT / "os/configs").glob("tarmac_*_defconfig")])
    parser.add_argument("--if-configured", action="store_true")
    args = parser.parse_args()
    os.umask(0o077)
    try:
        pair = saved_carplay()
        if pair:
            personalize(args.board, pair)
        else:
            print("No CarPlay identity included. Run python3 scripts/provision.py --save-carplay DIR "
                  f"then make os-carplay BOARD={args.board}.", file=sys.stderr)
            if not args.if_configured:
                sys.exit(1)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        sys.exit(f"Private CarPlay image failed: {error}")
