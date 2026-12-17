# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise the provisioning CLI in a throwaway checkout without card access."""
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from scripts.provision import WIFI_WORDS, wifi_password

WIFI_FORMAT = rb"\A[abcdefghjkmnpqrstuvwxyz23456789]{8}\n\Z"
READABLE_FORMAT = rb"\A[a-z]{4}[0-9]{4}\n\Z"


class ProvisioningTests(unittest.TestCase):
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
