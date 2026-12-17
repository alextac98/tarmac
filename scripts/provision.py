#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Prepare local boot inputs. Never touches a card or an attached Pi."""
import argparse
import os
from pathlib import Path
import secrets
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]

# Omit lookalikes such as 0/o and 1/i/l for manual entry.
WIFI_ALPHABET = "abcdefghjkmnpqrstuvwxyz23456789"
WIFI_WORDS = """
able acre airy arch atom auto axis axle back bake ball bank bark barn base bass beam bean bear
bell belt bend best bike bird blue boat body bold bolt book boot bowl bulb buzz cake calm camp
cape card cart cave chat chef chip city clam clay clip club coal coat code coin cold cook cool
corn cove crab crew crop cube curl dark dart dawn deck deep deer desk dial dice dish dock door
dove down draw drop drum duck dune dusk dust east easy echo edge epic farm fast fern film fire
fish five flag flat flow foam food foot fork four free frog fuel full game gate gear gift glow
goat gold golf gray grid grow gulf hall hand hawk head heat hero hill hive home hood horn hull
idea inch iris iron isle jazz jump keep kick kind king kite knot lake lamp land lane leaf lens
life lift lime line link lion list lock long loop luck mail main mark mast math meal menu milk
mill mint mist moon moss move mule name nest nine noon note open oval pack palm park path peak
pear pick pine pink pipe plan play plum pond pool port post race rail rain ramp read reef rest
rice ride ring road rock roll roof room root rope rose ruby safe sail salt sand seat seed ship
shoe shop show side silk snow sock song spin star stop swan surf tail team tent tide tile time
tiny town tree trip tune twin unit view vine walk warm wave west wide wind wing wolf wood yard
year zero zone zoom
""".split()


def wifi_password(*, readable: bool = False) -> str:
    if readable:
        return f"{secrets.choice(WIFI_WORDS)}{secrets.randbelow(10000):04d}"
    return "".join(secrets.choice(WIFI_ALPHABET) for _ in range(8))


def verify_aa_tls(directory: Path) -> None:
    """The bridge negotiates ECDHE_RSA and reads a key without a passphrase."""
    cert, key = directory / "test-cert.pem", directory / "test-key.pem"
    cert_pub = subprocess.check_output(["openssl", "x509", "-in", cert, "-pubkey", "-noout"])
    key_pub = subprocess.check_output(["openssl", "rsa", "-in", key, "-passin", "pass:",
                                       "-pubout"], stderr=subprocess.PIPE)
    if cert_pub != key_pub:
        raise ValueError("Android Auto certificate and private key do not match.")
    subprocess.run(["openssl", "x509", "-in", cert, "-checkend", "0", "-noout"], check=True)


def prepare(folder: Path, *, wifi_only: bool = False, readable: bool = False,
            aa_tls: Path | None = None) -> None:
    if folder.exists():
        raise FileExistsError(f"Refusing to overwrite {folder}. Keep existing credentials private.")
    folder.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=folder.parent) as tmp:
        owner = Path(tmp) / "owner"
        boot = owner / "boot"
        boot.mkdir(parents=True, mode=0o700)
        (owner / "wifi-pass.txt").write_text(wifi_password(readable=readable) + "\n")
        shutil.copyfile(owner / "wifi-pass.txt", boot / "wifi-pass.txt")
        if wifi_only:
            owner.rename(folder)
            print(f"Copy only {folder / 'boot/wifi-pass.txt'} to TARMACBOOT, then eject and restart the Pi.")
            return
        if aa_tls is not None:
            for name in ("test-cert.pem", "test-key.pem"):
                shutil.copyfile(aa_tls / name, boot / name)
            verify_aa_tls(boot)
        (owner / "owner-code.txt").write_text(secrets.token_hex(16) + "\n")
        shutil.copyfile(owner / "owner-code.txt", boot / "owner-code.txt")
        key, cert = Path(tmp) / "key.pem", owner / "https.crt"
        subprocess.run(
            ["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
             "-nodes", "-days", "3650", "-sha256", "-subj", "/CN=Tarmac",
             "-addext", "subjectAltName=IP:172.31.0.2,DNS:tarmac.local", "-addext", "basicConstraints=critical,CA:FALSE",
             "-addext", "keyUsage=critical,digitalSignature", "-addext", "extendedKeyUsage=serverAuth",
             "-keyout", key, "-out", cert], check=True,
        )
        (boot / "https.pem").write_bytes(cert.read_bytes() + key.read_bytes())
        owner.rename(folder)
    if aa_tls is None:
        print("Wi-Fi and maintenance only. A new card cannot project Android Auto without "
              "test-cert.pem and test-key.pem. Add both to the boot folder before copying.", file=sys.stderr)
    else:
        print("Included the Android Auto certificate and matching RSA key.")
    print(f"Copy the contents of {folder / 'boot'} to the new card’s boot partition.")
    print(f"Keep {folder} private. Check the phone’s certificate before entering the owner code.")
    subprocess.run(["openssl", "x509", "-in", folder / "https.crt", "-noout", "-fingerprint", "-sha256"], check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--name", help="New directory name within local/ for this device")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--wifi-only", action="store_true", help="Generate only a replacement hotspot password")
    mode.add_argument("--aa-tls", type=Path, metavar="DIR",
                      help="Include test-cert.pem and test-key.pem for Android Auto projection")
    parser.add_argument("--readable", action="store_true",
                        help="Use a four-letter word and four digits for Wi-Fi (easier to guess)")
    args = parser.parse_args()
    name = args.name if args.name is not None else ("wifi-change" if args.wifi_only else "provision")
    if not name or name.startswith(".") or Path(name).name != name:
        parser.error("Choose a single directory name.")
    os.umask(0o077)
    try:
        prepare(ROOT / "local" / name, wifi_only=args.wifi_only, readable=args.readable, aa_tls=args.aa_tls)
    except subprocess.CalledProcessError as error:
        parser.error(f"OpenSSL could not validate or create the boot credentials ({error.cmd[1]}).")
    except (OSError, ValueError) as error:
        parser.error(str(error))
