#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Build and test the Android Auto bridge locally without the Pi, USB or keys."""

from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import tarfile
import tempfile
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
BUILD = ROOT / "local" / "dev"
BRIDGE = ROOT / "bridge-aa"
CC = shlex.split(os.environ.get("CC", "cc"))
JOBS = int(os.environ.get("JOBS", "4"))


def run(args, **kwargs):
    subprocess.run(args, check=True, cwd=ROOT, **kwargs)


def prepare_mbedtls():
    spec = json.loads((ROOT / "tooling/sources.lock.json").read_text())["sources"]["mbedtls"]
    digest = spec["sha256"]
    src = BUILD / ("mbedtls-" + digest[:16])
    if not src.exists():
        with tempfile.TemporaryDirectory(dir=BUILD) as work:
            archive = Path(work) / "src.tar.gz"
            print("Fetching the locked Mbed TLS source", flush=True)
            with urllib.request.urlopen(spec["url"], timeout=90) as response:
                with archive.open("wb") as stream:
                    shutil.copyfileobj(response, stream)
            with archive.open("rb") as stream:
                actual = hashlib.file_digest(stream, "sha256").hexdigest()
            if actual != digest:
                raise SystemExit("Mbed TLS checksum mismatch")
            unpacked = Path(work) / "unpacked"
            with tarfile.open(archive) as tar:
                tar.extractall(unpacked, filter="data")
            (folder,) = unpacked.iterdir()
            folder.rename(src)
    run(["make", "-s", "-C", src, "-j", str(JOBS), "lib"])
    return src


def compile_c(source, target, tls=None):
    args = [*CC, "-O2", "-Wall", "-I", BRIDGE / "src", "-I", BRIDGE / "kernel"]
    if tls:
        args.extend(["-DSYS_io_pgetevents_time64=SYS_io_pgetevents", "-I", tls / "include"])
    args.extend([source, "-o", target])
    if tls:
        args.extend(tls / "library" / f"lib{lib}.a" for lib in ("mbedtls", "mbedx509", "mbedcrypto"))
        args.append("-pthread")
    # Several upstream C tests include aa_phone.c. Keep repeated diagnostics
    # available without hiding the test results under identical warnings.
    log = target.with_suffix(".log")
    with log.open("w") as errors:
        try:
            run(args, stderr=errors)
        except subprocess.CalledProcessError:
            print(log.read_text(), file=sys.stderr)
            raise


def main():
    if sys.platform != "linux":
        raise SystemExit("The USB bridge uses Linux AIO headers. Run this on Linux.")
    BUILD.mkdir(exist_ok=True, parents=True)
    tls = prepare_mbedtls()
    phone = BUILD / "aa-phone"
    if sys.argv[1:] == ["--build-phone"]:
        compile_c(BRIDGE / "src/aa_phone.c", phone, tls)
        return
    tests = sorted((BRIDGE / "tests").glob("*.c"))
    if not tests:
        raise SystemExit("No C tests found")
    targets = [(source, BUILD / ("test-" + source.stem)) for source in tests]
    print(f"Building {len(tests)} tests and aa-phone (compiler logs in {BUILD})", flush=True)
    with ThreadPoolExecutor(max_workers=JOBS) as pool:
        builds = [pool.submit(compile_c, source, target, tls)
                  for source, target in [*targets, (BRIDGE / "src/aa_phone.c", phone)]]
        for build in builds:
            build.result()
    for source, target in targets:
        print(f"Testing {source.name}", flush=True)
        run([target], timeout=30)
    run([sys.executable, "-B", BRIDGE / "tests/test_mtp_runtime.py", "-v"],
        env={**os.environ, "AA_MTP_TEST_COMMAND": shlex.quote(str(phone))}, timeout=30)
    run([sys.executable, "-B", BRIDGE / "tests/test_aa_tls.py", "-v"],
        env={**os.environ, "AA_PHONE_TEST_COMMAND": shlex.quote(str(phone))}, timeout=30)


if __name__ == "__main__":
    main()
