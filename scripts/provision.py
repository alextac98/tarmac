#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Prepare private boot inputs locally. Never writes to a card or an attached device."""
from __future__ import annotations

import argparse
import os
from pathlib import Path
import re
import secrets
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
CARPLAY_FILES = ("certificate.p7b", "identity.pk8")


def carplay_home() -> Path:
    """One opt-in identity per user, shared across this user's worktrees."""
    config = os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config"
    return Path(config) / "tarmac/carplay"


def read_carplay(directory: Path) -> dict[str, bytes]:
    """Check the receiver's DER formats and match the key to a cert in the chain."""
    if not all((directory / name).is_file() for name in CARPLAY_FILES):
        raise ValueError(f"Expected certificate.p7b and identity.pk8 together in {directory}.")
    pair = {name: (directory / name).read_bytes() for name in CARPLAY_FILES}
    cert, key = (pair[name] for name in CARPLAY_FILES)

    def openssl(data: bytes, *args: str) -> bytes:
        return subprocess.check_output(["openssl", *args], input=data, stderr=subprocess.PIPE)

    try:
        # pkey also accepts traditional EC keys, which the receiver cannot read.
        openssl(key, "pkcs8", "-inform", "DER", "-nocrypt", "-out", os.devnull)
        public = openssl(key, "pkey", "-inform", "DER", "-passin", "pass:", "-pubout")
        if b"prime256v1" not in openssl(public, "pkey", "-pubin", "-noout", "-text"):
            raise ValueError("CarPlay requires a P-256 private key.")
        chain = openssl(cert, "pkcs7", "-inform", "DER", "-print_certs")
        certs = re.findall(rb"-----BEGIN CERTIFICATE-----.*?-----END CERTIFICATE-----", chain, re.S)
        if not any(openssl(item + b"\n", "x509", "-pubkey", "-noout") == public for item in certs):
            raise ValueError("The CarPlay certificate bundle and private key do not match.")
    except subprocess.CalledProcessError:
        raise ValueError("Expected a DER PKCS#7 certificate bundle and an unencrypted DER PKCS#8 key.") from None
    return pair


def saved_carplay() -> dict[str, bytes]:
    directory = carplay_home()
    # Missing configuration is fine. A broken link or incomplete pair is an error.
    if not os.path.lexists(directory):
        return {}
    return read_carplay(directory)


def save_carplay(source: Path) -> None:
    pair = read_carplay(source)
    dest = carplay_home()
    if os.path.lexists(dest):
        if read_carplay(dest) != pair:
            raise ValueError(f"Refusing to replace the saved identity. Move {dest} aside first.")
    else:
        dest.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=dest.parent) as tmp:
            stage = Path(tmp) / "carplay"
            stage.mkdir(mode=0o700)
            for name, data in pair.items():
                (stage / name).write_bytes(data)
            stage.rename(dest)
    print(f"CarPlay identity verified and saved in {dest}. Keep this directory private.")
    print("Future card provisioning and private OS images will include it automatically.")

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
    return "".join(secrets.choice(WIFI_ALPHABET) for _ in range(10))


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
            aa_tls: Path | None = None, carplay: bool = True) -> None:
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
        pair = saved_carplay() if carplay else {}
        for name, data in pair.items():
            (boot / name).write_bytes(data)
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
    if pair:
        print("Included the matching CarPlay certificate and private key.")
    elif carplay:
        print("No saved CarPlay identity. Use --save-carplay DIR to include one.", file=sys.stderr)
    if aa_tls is None:
        print("A new card cannot project Android Auto without "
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
    mode.add_argument("--save-carplay", type=Path, metavar="DIR",
                      help="Save certificate.p7b and identity.pk8 once for future cards and private images")
    parser.add_argument("--no-carplay", action="store_true", help="Omit the saved identity for this card")
    parser.add_argument("--readable", action="store_true",
                        help="Use a four-letter word and four digits for Wi-Fi (easier to guess)")
    args = parser.parse_args()
    name = args.name if args.name is not None else ("wifi-change" if args.wifi_only else "provision")
    if not name or name.startswith(".") or Path(name).name != name:
        parser.error("Choose a single directory name.")
    os.umask(0o077)
    try:
        if args.save_carplay is not None:
            if args.name or args.readable or args.no_carplay:
                parser.error("Run --save-carplay DIR by itself once, before preparing a card.")
            save_carplay(args.save_carplay)
        else:
            prepare(ROOT / "local" / name, wifi_only=args.wifi_only, readable=args.readable,
                    aa_tls=args.aa_tls, carplay=not args.no_carplay)
    except subprocess.CalledProcessError as error:
        parser.error(f"OpenSSL could not validate or create the boot credentials ({error.cmd[1]}).")
    except (OSError, ValueError) as error:
        parser.error(str(error))
