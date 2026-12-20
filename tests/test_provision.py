# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise the provisioning CLI in a throwaway checkout without card access."""
import hashlib
import lzma
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from scripts.provision import WIFI_WORDS, wifi_password

WIFI_FORMAT = rb"\A[abcdefghjkmnpqrstuvwxyz23456789]{10}\n\Z"
READABLE_FORMAT = rb"\A[a-z]{4}[0-9]{4}\n\Z"


class ProvisioningTests(unittest.TestCase):
    def setUp(self):
        # A developer's saved CarPlay pair must never enter a test fixture.
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.enterContext(patch.dict(os.environ, XDG_CONFIG_HOME=tmp.name))

    def test_android_auto_requires_a_complete_matching_pair(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            script = base / "scripts/provision.py"
            script.parent.mkdir()
            shutil.copyfile(Path(__file__).resolve().parents[1] / "scripts/provision.py", script)
            cmd = [sys.executable, str(script), "--aa-tls", str(base)]
            boot = base / "local/provision/boot"
            cert, key = base / "test-cert.pem", base / "test-key.pem"
            for stem in ("test", "other"):
                subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes",
                                "-days", "1", "-subj", "/CN=AA fixture", "-keyout", base / f"{stem}-key.pem",
                                "-out", base / f"{stem}-cert.pem"], check=True, capture_output=True)
            correct = key.read_bytes()
            key.unlink()
            for case in ("missing", "mismatched"):
                with self.subTest(case=case):
                    if case == "mismatched":
                        key.write_bytes((base / "other-key.pem").read_bytes())
                    result = subprocess.run(cmd, capture_output=True)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertFalse(boot.parent.exists())
                    self.assertNotIn(b"PRIVATE KEY", result.stdout + result.stderr)
            key.write_bytes(correct)
            self.assertNotEqual(subprocess.run([*cmd, "--wifi-only"], capture_output=True).returncode, 0)
            result = subprocess.run(cmd, check=True, capture_output=True)
            self.assertNotIn(b"PRIVATE KEY", result.stdout + result.stderr)
            self.assertIn(b"Included the Android Auto certificate", result.stdout)
            for source in (cert, key):
                dest = boot / source.name
                self.assertEqual(dest.read_bytes(), source.read_bytes())
                self.assertEqual(dest.stat().st_mode & 0o777, 0o600)
            self.assertNotEqual(cert.read_bytes(), (boot.parent / "https.crt").read_bytes())

    def test_readable_wifi_password_keeps_leading_zeroes(self):
        self.assertEqual(len(WIFI_WORDS), len(set(WIFI_WORDS)))
        for word in WIFI_WORDS:
            self.assertRegex(word, r"\A[a-z]{4}\Z")
        with patch("scripts.provision.secrets.randbelow", return_value=7):
            password = wifi_password(readable=True)
        self.assertIn(password[:4], WIFI_WORDS)
        self.assertEqual(password[4:], "0007")

    def test_wifi_only_keeps_existing_device_credentials(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            script = base / "scripts/provision.py"
            script.parent.mkdir()
            shutil.copyfile(Path(__file__).resolve().parents[1] / "scripts/provision.py", script)
            command = [sys.executable, str(script), "--wifi-only", "--readable"]
            original = base / "local/provision"
            original.mkdir(parents=True)
            (original / "wifi-pass.txt").write_bytes(b"original pass\n")
            run = subprocess.run(command, check=True, capture_output=True, env={"PATH": ""})
            change = base / "local/wifi-change"
            self.assertEqual({p.relative_to(change).as_posix() for p in change.rglob("*")},
                             {"wifi-pass.txt", "boot", "boot/wifi-pass.txt"})
            password = (change / "wifi-pass.txt").read_bytes()
            self.assertRegex(password, READABLE_FORMAT)
            self.assertIn(password[:4].decode(), WIFI_WORDS)
            self.assertEqual(password, (change / "boot/wifi-pass.txt").read_bytes())
            self.assertNotIn(password.strip(), run.stdout + run.stderr)
            for file in change.rglob("*"):
                self.assertEqual(file.stat().st_mode & 0o077, 0)
            self.assertNotEqual(subprocess.run(command, capture_output=True).returncode, 0)
            self.assertEqual((change / "wifi-pass.txt").read_bytes(), password)
            self.assertEqual((original / "wifi-pass.txt").read_bytes(), b"original pass\n")

    def test_unique_private_inputs_and_identity(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            script = base / "scripts/provision.py"
            script.parent.mkdir()
            shutil.copyfile(Path(__file__).resolve().parents[1] / "scripts/provision.py", script)
            command = [sys.executable, str(script), "--name"]
            codes = set()
            identities = set()
            for name, options, wifi_format in (("first", [], WIFI_FORMAT),
                                               ("second", ["--readable"], READABLE_FORMAT)):
                run = subprocess.run([*command, name, *options], check=True, capture_output=True)
                self.assertIn(b"cannot project Android Auto", run.stderr)
                device = base / "local" / name
                for file in device.rglob("*"):
                    self.assertEqual(file.stat().st_mode & 0o077, 0)
                for credential in ("owner-code.txt", "wifi-pass.txt"):
                    data = (device / credential).read_bytes()
                    self.assertEqual(data, (device / "boot" / credential).read_bytes())
                    self.assertRegex(data, wifi_format if credential == "wifi-pass.txt" else rb"^[0-9a-f]{32}\n$")
                    self.assertNotIn(data.strip(), run.stdout + run.stderr)
                    codes.add(data)
                pem = device / "boot/https.pem"
                cert = device / "https.crt"
                self.assertNotIn(b"PRIVATE KEY", cert.read_bytes())
                self.assertTrue(pem.read_bytes().startswith(cert.read_bytes()))
                pub = subprocess.check_output(["openssl", "pkey", "-in", pem, "-pubout"])
                self.assertEqual(pub, subprocess.check_output(["openssl", "x509", "-in", cert, "-noout", "-pubkey"]))
                identities.add(pub)
                subprocess.run(["openssl", "verify", "-CAfile", cert, "-verify_ip", "172.31.0.2", cert],
                               check=True, capture_output=True)
                subprocess.run(["openssl", "verify", "-CAfile", cert, "-verify_hostname", "tarmac.local", cert],
                               check=True, capture_output=True)
                before = pem.read_bytes()
                self.assertNotEqual(subprocess.run([*command, name], capture_output=True).returncode, 0)
                self.assertEqual(before, pem.read_bytes())
            self.assertEqual(len(codes), 4)
            self.assertEqual(len(identities), 2)
            self.assertNotEqual(subprocess.run([*command, "../outside"], capture_output=True).returncode, 0)
            self.assertFalse((base / "outside").exists())


class CarPlayTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.base = Path(tmp.name)
        self.source = self.base / "source"
        self.source.mkdir()
        self.saved = self.base / "config/tarmac/carplay"
        self.enterContext(patch.dict(os.environ, XDG_CONFIG_HOME=str(self.base / "config")))
        scripts = self.base / "scripts"
        scripts.mkdir()
        for name in ("provision.py", "carplay-image.py", "sd_image.py"):
            shutil.copyfile(Path(__file__).resolve().parents[1] / "scripts" / name, scripts / name)
        self.command = [sys.executable, str(scripts / "provision.py")]
        self.save = [*self.command, "--save-carplay", str(self.source)]
        self.certificate = self.source / "certificate.p7b"
        self.key = self.source / "identity.pk8"
        for name in ("other", "device"):
            self.openssl("req", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
                         "-nodes", "-x509", "-days", "1", "-subj", "/CN=fixture",
                         "-keyout", name + ".key", "-out", name + ".crt")
        self.openssl("crl2pkcs7", "-nocrl", "-certfile", "other.crt", "-certfile", "device.crt",
                     "-outform", "DER", "-out", self.certificate)
        self.openssl("pkcs8", "-topk8", "-nocrypt", "-in", "device.key",
                     "-outform", "DER", "-out", self.key)

    def openssl(self, *args):
        subprocess.run(["openssl", *args], cwd=self.source, check=True, capture_output=True)

    def test_save_once_and_reuse_without_resetting_other_credentials(self):
        for _ in range(2):
            run = subprocess.run(self.save, check=True, capture_output=True)
            self.assertNotIn(self.key.read_bytes(), run.stdout + run.stderr)
        self.assertFalse((self.base / "local").exists())
        self.assertEqual(self.saved.stat().st_mode & 0o777, 0o700)
        for name, options in [("first", []), ("next", []), ("skip", ["--no-carplay"]),
                              ("wifi", ["--wifi-only"])]:
            result = subprocess.run([*self.command, "--name", name, *options],
                                    check=True, capture_output=True)
            boot = self.base / "local" / name / "boot"
            self.assertNotIn(self.key.read_bytes(), result.stdout + result.stderr)
            for original in (self.certificate, self.key):
                self.assertEqual((self.saved / original.name).stat().st_mode & 0o777, 0o600)
                dest = boot / original.name
                if options:
                    self.assertFalse(dest.exists())
                else:
                    self.assertEqual(dest.read_bytes(), original.read_bytes())
                    self.assertEqual(dest.stat().st_mode & 0o777, 0o600)
        self.assertNotEqual((self.base / "local/first/owner-code.txt").read_bytes(),
                            (self.base / "local/next/owner-code.txt").read_bytes())

    def test_reject_incomplete_invalid_and_unmatched_pairs(self):
        key = self.key.read_bytes()
        self.key.unlink()
        for case in ("missing", "invalid", "mismatched"):
            with self.subTest(case=case):
                if case == "invalid":
                    self.key.write_bytes(b"private test input")
                if case == "mismatched":
                    self.key.write_bytes(key)
                    self.openssl("crl2pkcs7", "-nocrl", "-certfile", "other.crt",
                                 "-outform", "DER", "-out", self.certificate)
                result = subprocess.run(self.save, capture_output=True)
                self.assertNotEqual(result.returncode, 0)
                self.assertNotIn(b"private test input", result.stdout + result.stderr)
                self.assertFalse(self.saved.exists())
        self.saved.mkdir(parents=True)
        (self.saved / "identity.pk8").write_bytes(key)
        self.assertNotEqual(subprocess.run(self.command, capture_output=True).returncode, 0)
        self.assertFalse((self.base / "local/provision").exists())

    @unittest.skipUnless(shutil.which("mformat") and shutil.which("xz"), "needs mtools and xz")
    def test_private_image_changes_only_the_boot_partition(self):
        board = "radxa-zero3w"
        config = self.base / "os/configs"
        config.mkdir(parents=True)
        (config / f"tarmac_{board}_defconfig").touch()
        command = [sys.executable, self.base / "scripts/carplay-image.py", board]
        subprocess.run([*command, "--if-configured"], check=True, capture_output=True)
        self.assertNotEqual(subprocess.run(command, capture_output=True).returncode, 0)
        self.assertFalse((self.base / "local/private").exists())
        subprocess.run(self.save, check=True, capture_output=True)

        fat = self.base / "fat"
        fat.write_bytes(bytes(2 * 1024 * 1024))
        subprocess.run(["mformat", "-i", fat, "-v", "TARMACBOOT", "::"], check=True)
        subprocess.run(["mcopy", "-i", fat, "-", "::/boot.scr"], input=b"boot", check=True)
        header = bytearray(4096)
        struct.pack_into("<B3xII", header, 450, 0x0C, len(header) // 512, fat.stat().st_size // 512)
        header[510:512] = b"\x55\xaa"
        original = header + fat.read_bytes() + b"unaltered system slots"
        base = self.base / "local/os" / board
        base.mkdir(parents=True)
        source = base / "tarmac-os.img"
        source.write_bytes(original)
        sums = base / "SHA256SUMS"
        sums.write_text(f"{hashlib.sha256(original).hexdigest()}  tarmac-os.img\n")
        subprocess.run(command, check=True, capture_output=True)
        private = self.base / "local/private" / board / "tarmac-os-carplay.img.xz"
        self.assertEqual(private.stat().st_mode & 0o777, 0o600)
        self.assertEqual(source.read_bytes(), original)
        image = lzma.decompress(private.read_bytes())
        self.assertEqual(image[:len(header)], header)
        self.assertTrue(image.endswith(b"unaltered system slots"))
        fat.write_bytes(image[len(header):len(header) + fat.stat().st_size])
        for name, data in (("boot.scr", b"boot"), ("certificate.p7b", self.certificate.read_bytes()),
                           ("identity.pk8", self.key.read_bytes())):
            self.assertEqual(subprocess.check_output(["mcopy", "-i", fat, f"::/{name}", "-"]), data)
        sums.write_text("wrong digest\n")
        self.assertNotEqual(subprocess.run(command, capture_output=True).returncode, 0)
