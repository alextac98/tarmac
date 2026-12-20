"""Run Tarmac's BusyBox-compatible helpers with synthetic files and stub services.

Absolute paths in the copies refer to the test directory. PATH contains only
selected text/file utilities and test doubles, never a radio or system binary.
"""

import fcntl
import os
from pathlib import Path
import re
import shutil
import socket
import subprocess
import tempfile
import time
import unittest

OVERLAY = Path(__file__).resolve().parents[1] / "os/common/rootfs-overlay"
STUB = r"""#!/bin/sh
set -eu
tool=${0##*/}
echo "$tool $*" >> "$T/events"
case "$tool $*" in
 "avahi-daemon -D") [ "$FAIL" != mdns ] && touch "$T/run/mdns" || exit 1 ;;
 "avahi-daemon -c") test -f "$T/run/mdns" ;;
 "avahi-daemon -k") rm -f "$T/run/mdns" ;;
 "setsid "*) echo "$WORKER" > "$T/run/tarmac/watch.pid" ;;
 "sleep "*) /bin/sleep 0.01 ;;
 "S30wifi stop") rm -f "$T/run/hostapd.pid" "$T/run/dnsmasq.pid" ;;
 "S30wifi restart")
  echo 201 > "$T/run/hostapd.pid"
  echo 202 > "$T/run/dnsmasq.pid"
  ;;
 "ip -4 addr show dev wlan0") echo "inet 172.31.0.2/24 scope global" ;;
 "ip -4 route show default dev wlan0") echo "default via 192.0.2.1" ;;
 "ip -4 route show default dev sta0") echo "default via 192.0.2.1" ;;
 "iw dev wlan0 info")
  echo 'type AP'
  if [ "$FAIL" = moved ] && [ -d "$T/sys/class/net/sta0" ]; then
   echo 'channel 6 (2437 MHz)'
  else
   echo 'channel 36 (5180 MHz), width: 20 MHz'
  fi ;;
 "iw dev wlan0 interface add sta0 type managed")
  [ "$FAIL" != unsupported ] && mkdir -p "$T/sys/class/net/sta0" || exit 1 ;;
 "iw dev sta0 scan freq "*)
  [ "$FAIL" != scan ] || exit 1
  echo 'BSS synthetic' ;;
 "iw dev sta0 link")
  if [ "$FAIL" = wrong-band ]; then echo 'freq: 5180.0'; else echo 'freq: 2437.0'; fi ;;
 "iw dev sta0 del") rm -r "$T/sys/class/net/sta0" ;;
 "nft -f "*) [ "$FAIL" != nft ] && touch "$T/filter" || exit 1 ;;
 "nft list tables") if [ -f "$T/filter" ]; then echo "table inet tarmac_station"; fi ;;
 "nft delete table inet tarmac_station") rm "$T/filter" ;;
 "wpa_supplicant "*) [ -f "$T/filter" ] && touch "$T/client" || exit 1 ;;
 "pidof wpa_supplicant") [ -f "$T/client" ] ;;
 "wpa_cli -i wlan0 status"|"wpa_cli -i sta0 status") [ "$FAIL" = association ] || echo wpa_state=COMPLETED ;;
 "wpa_cli -i wlan0 terminate"|"wpa_cli -i sta0 terminate") [ "$FAIL" = stuck ] || rm -f "$T/client" ;;
 "udhcpc "*)
  [ "$FAIL" != dhcp ] || exit 1
  case "$*" in *"-i sta0"*) dev=sta0 ;; *) dev=wlan0 ;; esac
  interface=$dev ip=192.0.2.2 mask=24 router=192.0.2.1 dns=192.0.2.53 "$T/usr/sbin/tarmac-lease" bound
  case "$*" in *"-q"*) ;; *) exec /bin/sleep 5 ;; esac
  ;;
 "carfluxoid-supervise start btattach "*)
  mkdir -p "$T/sys/class/bluetooth/hci0"
  touch "$T/run/carfluxoid-svc/btattach.sup.pid" ;;
 "modprobe aic8800_fdrv") [ "$FAIL" != sdio ] ;;
 "carfluxoid-supervise stop btattach")
  rm -r "$T/sys/class/bluetooth/hci0" "$T/run/carfluxoid-svc/btattach.sup.pid" ;;
 "hciconfig hci0") [ "$FAIL" = bluetooth ] || echo 'UP RUNNING' ;;
 "curl "*"https://"*) [ "$FAIL" = owner ] || echo 'Tarmac login' ;;
 "curl "*) echo "Tarmac settings ready" ;;
esac
"""


class MaintenanceTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.run_dir = self.root / "run/tarmac"
        self.bin = self.root / "bin"
        self.bin.mkdir()
        (self.run_dir / "current").mkdir(parents=True)
        (self.root / "run/carfluxoid-ui").mkdir()
        (self.root / "run/carfluxoid").mkdir()
        (self.root / "run/carfluxoid-svc").mkdir()
        self.write("proc/uptime", "200.15")
        self.write("run/hostapd.pid", "201")
        self.write("run/dnsmasq.pid", "202")
        self.write("proc/201/comm", "hostapd")
        self.write("proc/202/comm", "dnsmasq")
        self.write("sys/module/aa_bulk/parameters/usb_online", "N")
        self.write("sys/class/udc/controller/state", "not attached")
        self.write("run/tarmac/maintenance", "1")
        self.write("data/tarmac/station.conf", "fixture only")
        self.write("dev/random", "a" * 16)
        (self.root / "mnt/boot").mkdir(parents=True)
        self.write("events", "")
        board = (OVERLAY.parents[1] / "board/rpi02w/rootfs-overlay/etc/tarmac-board").read_text()
        self.write("etc/tarmac-board", board.replace("/dev/", f"{self.root}/dev/"))
        for tool in "cat cut grep mv rm chmod awk true touch flock timeout head wc tr install mkdir ln sed od base32".split():
            (self.bin / tool).symlink_to(shutil.which(tool))
        for tool in ("hciconfig curl nft ip iw wpa_supplicant wpa_cli pidof udhcpc sysctl setsid sleep sync reboot "
                     "hostapd dnsmasq avahi-daemon rfkill modprobe e2fsck mount umount").split():
            self.write("bin/" + tool, STUB).chmod(0o755)
        for svc in "S15usb S30wifi S35web S40dashboard S45radio S50ssh".split():
            self.write("etc/init.d/" + svc, STUB).chmod(0o755)
        for name in ["tarmac-services", "tarmac-lease", "carfluxoid-start-ap"]:
            self.local_copy("usr/sbin/" + name)

    def scoped(self, source):
        # Give the block-device check a regular file. Even the mount and
        # fsck commands are test doubles with no device access.
        source = source.replace('-b "$data_device"', '-f "$data_device"')
        source = source.replace("-c /dev/", "-f /dev/")
        return re.sub(r"/(run|sys|etc|proc|usr|data|mnt|dev|var/log)(?=/)(?!/null)", rf"{self.root}/\1", source)

    def local_copy(self, name):
        self.write("usr/sbin/" + Path(name).name, self.scoped((OVERLAY / name).read_text())).chmod(0o755)

    def write(self, path, text):
        file = self.root / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(text)
        return file

    def invoke(self, *args, cmd="tarmac-services", success=True, **env):
        result = subprocess.run(
            [self.root / "usr/sbin" / cmd, *args], timeout=5,
            capture_output=True, text=True, cwd=self.root,
            env={"T": str(self.root), "WORKER": str(os.getpid()),
                 "PATH": str(self.bin), "FAIL": "", **env},
        )
        self.assertEqual(result.returncode == 0, success, (args, result.stderr))
        return result

    def events(self):
        return (self.root / "events").read_text()

    def radio(self):
        pid = str(os.getpid())
        self.write("data/identity/certificate.p7b", "fixture")
        self.write("data/identity/identity.pk8", "fixture")
        exe = self.write(f"proc/{pid}/exe", "fixture")
        (self.run_dir / "current/catplay-aa-rx").symlink_to(exe)
        self.write("run/carfluxoid-svc/carfluxoid-radio.pid", pid)
        for suffix in ("ready", "idle"):
            self.write(f"run/carfluxoid/video.sock.{suffix}", pid)
        return exe

    def test_usb_boot_selector_is_reversible_and_preserves_display_options(self):
        self.local_copy("etc/init.d/S05data")
        self.write("dev/mmcblk0p4", "")
        options = self.write("data/settings/options.txt", "max_resolution=0\n")
        source = self.write("mnt/boot/usb-profile", "subaru-impreza-rs\r\n")
        dest = self.root / "data/settings/usb-profile"
        self.invoke("start", cmd="S05data")
        self.assertEqual(dest.read_text(), "subaru-impreza-rs\n")
        self.assertFalse(source.exists())
        source.write_text("direct\nlegacy_mtp=0\n")
        self.invoke("start", cmd="S05data")
        self.assertTrue(source.exists())
        self.assertEqual(dest.read_text(), "subaru-impreza-rs\n")
        source.write_text("direct\n")
        self.invoke("start", cmd="S05data")
        self.assertEqual(dest.read_text(), "direct\n")
        self.assertFalse(source.exists())
        self.assertEqual(options.read_text(), "max_resolution=0\n")

    def test_first_boot_keeps_secrets_private_and_never_executes_passphrases(self):
        self.local_copy("etc/init.d/S05data")
        self.local_copy("etc/init.d/S30wifi")
        self.write("dev/mmcblk0p4", "")
        self.write("etc/hostapd.conf.in", (OVERLAY / "etc/hostapd.conf.in").read_text())
        (self.root / "sys/class/net/wlan0").mkdir(parents=True)
        self.write("mnt/boot/owner-code.txt", "example-owner-password\r\n")
        self.write("mnt/boot/https.pem", "example-pem")
        self.write("mnt/boot/wifi-pass.txt", "pass&|$(touch bad)\n")
        self.invoke("start", cmd="S05data")
        self.assertFalse(list((self.root / "mnt/boot").iterdir()))
        for name in ["tarmac/owner-code", "tarmac/https.pem", "radio.env"]:
            self.assertEqual((self.root / "data" / name).stat().st_mode & 0o777, 0o600)
        self.invoke("start", cmd="S30wifi")
        conf = (self.root / "run/hostapd.conf").read_text()
        self.assertIn("country_code=US\n", conf)
        self.assertIn("ssid=Tarmac\n", conf)
        self.assertIn("ip addr replace 172.31.0.2/24 dev wlan0\n", self.events())
        dns = (OVERLAY / "etc/dnsmasq.conf").read_text().splitlines()
        self.assertIn("listen-address=172.31.0.2", dns)
        self.assertIn("dhcp-range=172.31.0.10,172.31.0.50,255.255.255.0,12h", dns)
        self.assertIn("address=/tarmac.local/172.31.0.2", dns)
        self.assertIn("wpa_passphrase=pass&|$(touch bad)\n", conf)
        self.assertNotIn("example-owner-password", conf)
        self.assertFalse((self.root / "bad").exists())
        self.write("data/settings/wifi-name.txt", "My Tarmac\n")
        self.invoke("start", cmd="S30wifi")
        conf = (self.root / "run/hostapd.conf").read_text()
        self.assertIn("ssid=My Tarmac\n", conf)
        self.assertIn("wpa_passphrase=pass&|$(touch bad)\n", conf)

    def test_android_auto_repair_imports_both_files_and_keeps_existing_credentials(self):
        self.local_copy("etc/init.d/S05data")
        self.write("dev/mmcblk0p4", "")
        originals = {
            self.write("data/tarmac/owner-code", "example-owner-code"): "example-owner-code",
            self.write("data/tarmac/https.pem", "web-identity"): "web-identity",
            self.write("data/radio.env", "AA_WIFI_PASSWORD=existing"): "AA_WIFI_PASSWORD=existing",
        }
        pair = ("test-cert.pem", "test-key.pem")
        for name in pair:
            self.write("mnt/boot/" + name, "fixture-" + name)
        for _ in range(2):
            self.invoke("start", cmd="S05data")
            for name in pair:
                self.assertFalse((self.root / "mnt/boot" / name).exists())
                saved = self.root / "data/tls" / name
                self.assertEqual(saved.read_text(), "fixture-" + name)
                self.assertEqual(saved.stat().st_mode & 0o777, 0o600)
            for path, original in originals.items():
                self.assertEqual(path.read_text(), original)

    def test_wifi_only_change_survives_reboot_and_preserves_owner_identity(self):
        self.local_copy("etc/init.d/S05data")
        self.local_copy("etc/init.d/S30wifi")
        self.write("dev/mmcblk0p4", "")
        self.write("etc/hostapd.conf.in", (OVERLAY / "etc/hostapd.conf.in").read_text())
        (self.root / "sys/class/net/wlan0").mkdir(parents=True)
        code = self.write("data/tarmac/owner-code", "original-owner-code\n")
        cert = self.write("data/tarmac/https.pem", "original-pem")
        self.write("data/radio.env", "AA_WIFI_PASSWORD=old-password\n")
        update = self.write("mnt/boot/wifi-pass.txt", "road0072\n")
        for _ in range(2):
            self.invoke("start", cmd="S05data")
            self.invoke("start", cmd="S30wifi")
            self.assertFalse(update.exists())
            self.assertEqual(code.read_text(), "original-owner-code\n")
            self.assertEqual(cert.read_text(), "original-pem")
            conf = (self.root / "run/hostapd.conf").read_text()
            self.assertIn("wpa_passphrase=road0072\n", conf)
            self.assertNotIn("old-password", conf)

    def test_missing_data_falls_back_to_factory_without_using_the_other_root(self):
        self.local_copy("etc/init.d/S05data")
        self.local_copy("etc/init.d/S10generation")
        self.write("dev/mmcblk0p3", "reserved")
        self.write("proc/mounts", "")
        (self.run_dir / "current").rmdir()
        self.invoke("start", cmd="S05data", success=False)
        self.invoke("start", cmd="S10generation")
        self.assertEqual((self.run_dir / "current").readlink(), self.root / "usr/share/carfluxoid/bin")
        self.assertTrue((self.run_dir / "repair").exists())
        self.assertNotIn("mmcblk0p3", self.events())

    def test_uncorrected_filesystem_errors_leave_card_and_boot_inputs_alone(self):
        self.local_copy("etc/init.d/S05data")
        self.write("dev/mmcblk0p4", "fixture")
        owner = self.write("mnt/boot/owner-code.txt", "example-owner-password")
        for status in (4, 8):
            self.write("bin/e2fsck", f"#!/bin/sh\nexit {status}\n").chmod(0o755)
            self.invoke("start", cmd="S05data", success=False)
            self.assertNotIn("mount ", self.events())
            self.assertEqual(owner.read_text(), "example-owner-password")

    def test_restore_streams_archive_before_sync_and_reports_extraction_errors(self):
        # Run the actual Make recipe with only local test doubles on PATH.
        makefile = Path(__file__).resolve().parents[1] / "Makefile"
        source = self.write("saved/settings/options.txt", "touch=true\n")
        archive = self.root / "local/os/data-backup.tar.gz"
        archive.parent.mkdir(parents=True)
        subprocess.run(["tar", "-C", source.parents[1], "-czf", archive, "settings"], check=True)
        self.write("bin/ssh", '#!/bin/sh\ncd "$T" && exec /bin/sh -c "$2"\n').chmod(0o755)
        # Substitute the destination before invoking real tar. No real SSH or reboot.
        self.write("bin/tar", f'''#!/bin/sh
test "$1" = -C && test "$2" = /data || exit 1
shift 2
exec "{shutil.which("tar")}" -C "$T/data" "$@"
''').chmod(0o755)
        (self.bin / "gzip").symlink_to(shutil.which("gzip"))
        (self.root / "data").mkdir(exist_ok=True)

        def restore():
            return subprocess.run(
                [shutil.which("make"), "-f", makefile, "restore", "HOST=fixture"],
                cwd=self.root, capture_output=True, timeout=5,
                env={"PATH": str(self.bin), "T": str(self.root), "FAIL": ""},
            )

        result = restore()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual((self.root / "data/settings/options.txt").read_bytes(), source.read_bytes())
        self.assertIn("sync ", self.events())
        archive.write_bytes(b"broken")
        self.assertNotEqual(restore().returncode, 0)
        self.assertEqual(self.events().count("sync "), 1)

    def test_blank_card_generates_once_and_uses_the_same_password_for_the_ap(self):
        self.local_copy("etc/init.d/S05data")
        self.local_copy("etc/init.d/S30wifi")
        self.write("dev/mmcblk0p4", "")
        self.write("etc/hostapd.conf.in", (OVERLAY / "etc/hostapd.conf.in").read_text())
        (self.root / "sys/class/net/wlan0").mkdir(parents=True)
        note = self.root / "mnt/boot/TARMAC-WIFI.txt"
        code = self.root / "data/tarmac/owner-code"
        radio = self.root / "data/radio.env"
        first = self.invoke("start", cmd="S05data")
        password = note.read_text().strip()
        self.assertRegex(password, r"^[a-z2-7]{10}$")
        self.assertEqual(radio.read_text(), f"AA_WIFI_PASSWORD={password}\n")
        self.assertEqual(code.read_text(), "61" * 16 + "\n")
        self.assertEqual(list(note.parent.iterdir()), [note])
        for path in (code, radio):
            self.assertEqual(path.stat().st_mode & 0o777, 0o600)
        self.assertNotIn(password, first.stdout + first.stderr + self.events())
        self.assertNotIn(code.read_text().strip(), first.stdout + first.stderr + note.read_text())
        self.write("dev/random", "b" * 16)
        self.invoke("start", cmd="S05data")
        self.assertEqual(note.read_text(), password + "\n")
        note.unlink()
        self.invoke("start", cmd="S05data")
        self.invoke("start", cmd="S30wifi")
        self.assertFalse(note.exists())
        self.assertIn(f"wpa_passphrase={password}\n", (self.root / "run/hostapd.conf").read_text())
        self.assertEqual(code.read_text(), "61" * 16 + "\n")
        # A later explicit replacement retires the old note and stays private.
        note.write_text(password + "\n")
        self.write("mnt/boot/wifi-pass.txt", "my own password\r\n")
        self.invoke("start", cmd="S05data")
        self.assertEqual(radio.read_text(), "AA_WIFI_PASSWORD=my own password\n")
        self.assertFalse(list(note.parent.iterdir()))

    def test_failed_random_source_never_publishes_a_default_password(self):
        self.local_copy("etc/init.d/S05data")
        self.write("dev/mmcblk0p4", "")
        self.write("dev/random", "")
        self.invoke("start", cmd="S05data", success=False)
        self.assertFalse((self.root / "data/tarmac/owner-code").exists())
        self.write("mnt/boot/owner-code.txt", "example-owner-password")
        self.invoke("start", cmd="S05data", success=False)
        self.assertFalse((self.root / "data/radio.env").exists())
        self.assertFalse((self.root / "mnt/boot/TARMAC-WIFI.txt").exists())

    def test_no_shared_hotspot_password_survives_boot(self):
        self.local_copy("etc/init.d/S05data")
        self.local_copy("etc/init.d/S30wifi")
        self.write("dev/mmcblk0p4", "")
        self.write("etc/hostapd.conf.in", (OVERLAY / "etc/hostapd.conf.in").read_text())
        (self.root / "sys/class/net/wlan0").mkdir(parents=True)
        self.write("data/radio.env", "AA_WIFI_PASSWORD=c@rfluxoid\n")
        self.invoke("start", cmd="S30wifi", success=False)
        self.invoke("start", cmd="S05data")
        self.invoke("start", cmd="S30wifi")
        self.assertRegex((self.root / "data/radio.env").read_text(), r"^AA_WIFI_PASSWORD=[a-z2-7]{10}\n$")
        self.assertNotIn("c@rfluxoid", (self.root / "run/hostapd.conf").read_text())
        self.assertNotIn("wpa_supplicant", self.events())

    def test_mdns_follows_the_hotspot_and_ip_access_survives_failure(self):
        config = (OVERLAY / "etc/avahi/avahi-daemon.conf").read_text().splitlines()
        for setting in ["host-name=tarmac", "allow-interfaces=wlan0", "use-ipv6=no",
                        "disallow-other-stacks=no", "enable-reflector=no"]:
            self.assertIn(setting, config)
        self.local_copy("etc/init.d/S30wifi")
        self.write("etc/hostapd.conf.in", (OVERLAY / "etc/hostapd.conf.in").read_text())
        self.write("data/radio.env", "AA_WIFI_PASSWORD=fixture1\n")
        (self.root / "sys/class/net/wlan0").mkdir(parents=True)
        # Do not present any service PIDs to the shell's real kill builtin.
        for service in ("hostapd", "dnsmasq"):
            (self.root / f"run/{service}.pid").unlink()
        self.invoke("start", cmd="S30wifi")
        self.assertLess(self.events().index("ip addr replace"), self.events().index("avahi-daemon -D"))
        self.assertTrue((self.root / "run/mdns").exists())
        self.invoke("stop", cmd="S30wifi")
        self.assertFalse((self.root / "run/mdns").exists())
        self.invoke("restart", cmd="S30wifi", FAIL="mdns")
        self.assertFalse((self.root / "run/mdns").exists())
        self.assertEqual(self.events().count("dnsmasq -C"), 2)
        self.invoke("restart", cmd="S30wifi")
        self.assertTrue((self.root / "run/mdns").exists())

    def test_supervisor_requires_writable_storage_and_owner_credentials(self):
        self.local_copy("etc/init.d/S32supervisor")
        self.write("usr/sbin/carfluxoid-supervise", STUB).chmod(0o755)
        self.write("proc/mounts", f"{self.root}/dev/mmcblk0p4 /data ext4 ro,nosuid 0 0\n")
        self.invoke("start", cmd="S32supervisor", success=False)
        self.write("proc/mounts", f"{self.root}/dev/mmcblk0p4 /data ext4 rw,nosuid 0 0\n")
        self.invoke("start", cmd="S32supervisor")
        self.assertEqual(self.events(), "")
        self.write("data/tarmac/owner-code", "example-owner-password")
        self.invoke("start", cmd="S32supervisor")
        self.assertIn("carfluxoid-supervise start tarmac-supervisor", self.events())
        self.assertNotIn("wpa_supplicant", self.events())

    def test_reject_active_or_unknown_projection_before_stopping_anything(self):
        self.radio()
        for path, value in (
            ("sys/module/aa_bulk/parameters/usb_online", "Y"),
            ("sys/module/aa_bulk/parameters/usb_online", "?"),
            ("sys/class/udc/controller/state", "configured"),
            ("run/carfluxoid/video.sock.touch", ""),
            ("run/carfluxoid/video.sock.airplay", "active"),
            ("run/carfluxoid/video.sock.idle", "999"),
        ):
            with self.subTest(path=path):
                file = self.root / path
                original = file.read_text() if file.exists() else None
                self.write(path, value)
                self.invoke("enter", success=False)
                self.invoke("leave")
                self.assertEqual(self.events(), "")
                if original is None:
                    file.unlink()
                else:
                    file.write_text(original)
        self.invoke("enter")
        self.assertIn("S45radio stop", self.events())

    def test_dashboard_cannot_restart_ap_during_maintenance(self):
        self.invoke("--restart", cmd="carfluxoid-start-ap", success=False)
        (self.run_dir / "maintenance").unlink()
        with (self.run_dir / "maintenance.lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            self.invoke("--restart", cmd="carfluxoid-start-ap", success=False)
        self.assertEqual(self.events(), "")
        self.invoke("--restart", cmd="carfluxoid-start-ap")
        self.assertIn("S30wifi restart", self.events())

    def test_station_lifecycle_is_idempotent_and_firewalled(self):
        self.invoke("enter")
        self.invoke("online")
        self.assertEqual((self.root / "run/resolv.conf").read_text(), "nameserver 192.0.2.53\n")
        self.invoke("offline")
        self.invoke("offline")
        self.invoke("leave")
        self.invoke("leave")
        events = self.events()
        self.assertLess(events.index("nft -f"), events.index("wpa_supplicant -B"))
        self.assertLess(events.index("wpa_cli -i wlan0 terminate"), events.index("nft delete"))
        self.assertLess(events.index("ip -4 route flush"), events.index("nft delete"))
        self.assertEqual(events.count("S30wifi restart"), 1)
        self.assertNotIn("S32supervisor", events)
        for path in ["filter", "client", "run/resolv.conf", "run/tarmac/entered", "run/tarmac/station"]:
            self.assertFalse((self.root / path).exists(), path)

    def use_radxa(self):
        board = OVERLAY.parents[1] / "board/radxa-zero3w/rootfs-overlay/etc"
        for name in ["tarmac-board", "hostapd.conf.in", "tarmac-station.nft"]:
            self.write(f"etc/{name}", self.scoped((board / name).read_text()))

    def test_radxa_hotspot_and_station_are_separate(self):
        self.use_radxa()
        self.local_copy("etc/init.d/S30wifi")
        (self.root / "sys/class/net/wlan0").mkdir(parents=True)
        self.write("data/radio.env", "AA_WIFI_PASSWORD=fixture1\n")
        self.invoke("start", cmd="S30wifi")
        ap = (self.root / "run/hostapd.conf").read_text()
        self.assertIn("hw_mode=a\nchannel=36\n", ap)
        self.assertNotIn("wpa_supplicant", self.events())
        self.invoke("enter")
        self.invoke("online")
        conf = (self.run_dir / "sta0.conf").read_text().splitlines()
        self.assertEqual(conf[0], "freq_list=" + " ".join(map(str, range(2412, 2463, 5))))
        self.assertEqual(conf[1], "fixture only")
        self.assertEqual((self.run_dir / "sta0.conf").stat().st_mode & 0o777, 0o600)
        self.invoke("offline")
        self.invoke("leave")
        events = self.events()
        self.assertLess(events.index("nft -f"), events.index("interface add sta0 type managed"))
        self.assertIn("-i sta0 -D nl80211", events)
        self.assertIn("ip -4 route replace default via 192.0.2.1 dev sta0", events)
        self.assertLess(events.index("wpa_cli -i sta0 terminate"), events.index("iw dev sta0 del"))
        self.assertLess(events.index("iw dev sta0 del"), events.index("nft delete"))
        for event in ["S30wifi stop", "S30wifi restart", "S50ssh stop", "wlan0 set type managed"]:
            self.assertNotIn(event, events)
        self.assertFalse((self.run_dir / "sta0.conf").exists())

    def test_radxa_led_is_optional_and_boot_file_can_silence_it(self):
        self.use_radxa()
        self.local_copy("etc/init.d/S05data")
        self.write("dev/mmcblk1p4", "")
        link = self.run_dir / "status-led-pattern"
        self.invoke("start", cmd="S05data")
        self.assertFalse(link.is_symlink())
        pattern = self.write("sys/class/leds/green:status/hr_pattern", "")
        self.invoke("start", cmd="S05data")
        self.assertEqual(link.readlink(), pattern)
        self.assertEqual(pattern.read_text(), "2 60000 2 60000\n")
        disabled = self.write("mnt/boot/led-off", "")
        self.invoke("start", cmd="S05data")
        self.assertFalse(link.is_symlink())
        self.assertEqual(pattern.read_text(), "0 60000 0 60000\n")
        self.assertTrue(disabled.exists())
        disabled.unlink()
        self.invoke("start", cmd="S05data")
        self.assertEqual(link.readlink(), pattern)
        self.assertEqual(pattern.read_text(), "2 60000 2 60000\n")

    def test_receiver_gets_the_5ghz_channel_and_keeps_pi_default(self):
        self.local_copy("usr/sbin/carfluxoid-start-radio")
        self.write("data/identity/fixture", "")
        self.write("run/tarmac/current/catplay-aa-rx", (
            '#!/bin/sh\nset -eu\n'
            'echo "$AA_WIFI_SSID $AA_WIFI_CHANNEL" >> "$T/events"\n'
        )).chmod(0o755)
        for board, channel in [("rpi02w", ""), ("radxa-zero3w", "36")]:
            with self.subTest(board=board):
                template = (OVERLAY / "etc/hostapd.conf.in" if board == "rpi02w" else
                            OVERLAY.parents[1] / "board" / board / "rootfs-overlay/etc/hostapd.conf.in")
                self.write("run/hostapd.conf", template.read_text() +
                           "ssid=Bench test\nwpa_passphrase=fixture1\n")
                self.invoke(cmd="carfluxoid-start-radio")
                self.assertEqual(self.events().splitlines()[-1], f"Bench test {channel}")

    def test_radxa_uses_reset_capable_uart_attach_before_bluez_on_each_start(self):
        self.use_radxa()
        self.local_copy("etc/init.d/S25bluetooth")
        self.write("usr/sbin/carfluxoid-supervise", STUB).chmod(0o755)
        helper = OVERLAY.parents[1] / "board/radxa-zero3w/rootfs-overlay/usr/sbin/tarmac-btattach"
        self.write("usr/sbin/tarmac-btattach", self.scoped(helper.read_text())).chmod(0o755)
        self.write("usr/bin/btattach", STUB).chmod(0o755)
        self.write("dev/ttyS1", "")
        self.invoke("start", cmd="S25bluetooth", FAIL="sdio")
        self.invoke(cmd="tarmac-btattach", FAIL="sdio", success=False)
        self.invoke(cmd="tarmac-btattach", success=False)
        self.assertNotIn("btattach -B", self.events())
        (self.root / "sys/class/net/wlan0").mkdir(parents=True)
        self.invoke(cmd="tarmac-btattach")
        self.invoke("restart", cmd="S25bluetooth")
        self.invoke(cmd="tarmac-btattach")
        self.invoke("stop", cmd="S25bluetooth")
        self.assertEqual(self.events().count(f"btattach -B {self.root}/dev/ttyS1 -P h4 -S 1500000\n"), 2)
        services = [line.replace(str(self.root), "") for line in self.events().splitlines()
                    if line.startswith("carfluxoid-supervise ")]
        self.assertEqual(services, [
            "carfluxoid-supervise start btattach 2 -- /usr/sbin/tarmac-btattach",
            "carfluxoid-supervise start bluetoothd 1 -- /etc/init.d/S25bluetooth daemon",
            "carfluxoid-supervise stop bluetoothd",
            "carfluxoid-supervise stop btattach",
        ] * 2)

    def test_late_radxa_hotspot_recovers_before_receiver_launch(self):
        self.use_radxa()
        self.local_copy("usr/sbin/carfluxoid-start-radio")
        self.local_copy("etc/init.d/S30wifi")
        init = self.root / "etc/init.d/S30wifi"
        init.unlink()
        init.symlink_to(self.root / "usr/sbin/S30wifi")
        self.write("data/radio.env", "AA_WIFI_PASSWORD=fixture1\n")
        self.write("data/identity/fixture", "")
        self.write("run/tarmac/current/catplay-aa-rx",
                   '#!/bin/sh\necho "receiver $AA_WIFI_CHANNEL" >> "$T/events"\n').chmod(0o755)
        for service, pid in [("hostapd", 201), ("dnsmasq", 202)]:
            (self.root / f"run/{service}.pid").unlink()
            self.write("bin/" + service, STUB + f'echo {pid} > "$T/run/{service}.pid"\n')
        self.invoke("start", cmd="S30wifi", FAIL="sdio")
        self.invoke(cmd="carfluxoid-start-radio", success=False)
        pending = self.run_dir / "wifi-pending"
        self.addCleanup(pending.unlink, missing_ok=True)
        self.assertTrue(pending.exists())
        maintenance = self.run_dir / "maintenance"
        with (self.run_dir / "maintenance.lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            maintenance.unlink()
            (self.root / "sys/class/net/wlan0").mkdir(parents=True)
            self.invoke("--late", cmd="carfluxoid-start-ap", success=False)
            maintenance.touch()
        self.invoke("--late", cmd="carfluxoid-start-ap", success=False)
        self.assertNotIn("hostapd -B", self.events())
        maintenance.unlink()
        for _ in range(200):
            if not pending.exists():
                break
            time.sleep(0.01)
        self.invoke(cmd="carfluxoid-start-radio")
        self.assertFalse(pending.exists())
        self.assertEqual(self.events().count("hostapd -B"), 1)
        self.assertEqual(self.events().count("dnsmasq -C"), 1)
        self.assertIn("S50ssh restart", self.events())
        self.assertNotIn("S45radio restart", self.events())
        self.assertIn("receiver 36", self.events())

    def test_radxa_trial_waits_for_firmware_before_taking_trial_lock(self):
        self.use_radxa()
        self.local_copy("etc/init.d/S25bluetooth")
        self.local_copy("etc/init.d/S30wifi")
        self.local_copy("usr/sbin/carfluxoid-start-radio")
        self.write("proc/cmdline", "rauc.slot=B tarmac.boot=trial\n")
        self.write("data/radio.env", "AA_WIFI_PASSWORD=fixture1\n")
        self.write("data/identity/fixture", "")
        self.write("run/tarmac/current/catplay-aa-rx",
                   '#!/bin/sh\necho receiver >> "$T/events"\n').chmod(0o755)
        self.write("usr/sbin/carfluxoid-supervise", '#!/bin/sh\necho "$*" >> "$T/events"\n').chmod(0o755)
        # Advance 16 simulated seconds before the supervised attach succeeds.
        self.write("bin/sleep", '''#!/bin/sh
echo tick >> "$T/ticks"
if [ "$(wc -l < "$T/ticks")" -eq 160 ]; then
 mkdir -p "$T/sys/class/net/wlan0" "$T/sys/class/bluetooth/hci0"
fi
''')
        self.invoke("start", cmd="S25bluetooth", FAIL="sdio")
        self.assertTrue((self.root / "sys/class/bluetooth/hci0").exists())
        self.invoke("start", cmd="S30wifi")
        self.assertFalse((self.run_dir / "wifi-pending").exists())
        with (self.run_dir / "maintenance.lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            self.invoke(cmd="carfluxoid-start-radio")
        self.assertEqual(self.events().count("receiver"), 1)

    def test_dashboard_completes_deferred_hotspot_with_ssh_once(self):
        self.use_radxa()
        (self.run_dir / "maintenance").unlink()
        self.write("run/tarmac/wifi-pending", "")
        (self.root / "run/hostapd.pid").unlink()
        self.invoke(cmd="carfluxoid-start-ap")
        self.invoke("--late", cmd="carfluxoid-start-ap")
        self.assertEqual(self.events().splitlines(), [
            "S30wifi restart", "S50ssh restart", "S45radio restart",
        ])
        self.assertFalse((self.run_dir / "wifi-pending").exists())

    def test_explicit_stop_cancels_deferred_radxa_hotspot(self):
        self.use_radxa()
        self.local_copy("etc/init.d/S30wifi")
        for service in ("hostapd", "dnsmasq"):
            (self.root / f"run/{service}.pid").unlink()
        (self.run_dir / "maintenance").unlink()
        self.invoke("start", cmd="S30wifi")
        pending = self.run_dir / "wifi-pending"
        self.assertTrue(pending.exists())
        self.invoke("stop", cmd="S30wifi")
        self.assertFalse(pending.exists())
        (self.root / "sys/class/net/wlan0").mkdir(parents=True)
        self.invoke("--late", cmd="carfluxoid-start-ap")
        self.assertNotIn("S30wifi restart", self.events())

    def test_radxa_stop_waits_for_inflight_hotspot_recovery(self):
        self.use_radxa()
        self.local_copy("etc/init.d/S30wifi")
        for service in ("hostapd", "dnsmasq"):
            (self.root / f"run/{service}.pid").unlink()
        pending = self.write("run/tarmac/wifi-pending", "")
        with (self.run_dir / "maintenance.lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            with subprocess.Popen([self.root / "usr/sbin/S30wifi", "stop"], cwd=self.root,
                                  env={"T": str(self.root), "PATH": str(self.bin), "FAIL": ""}) as stop:
                try:
                    with self.assertRaises(subprocess.TimeoutExpired):
                        stop.wait(timeout=0.15)
                    self.assertTrue(pending.exists())
                finally:
                    fcntl.flock(lock, fcntl.LOCK_UN)
                self.assertEqual(stop.wait(timeout=2), 0)
        self.assertFalse(pending.exists())

    def test_bluetooth_daemon_does_not_restore_early_discovery(self):
        self.local_copy("etc/init.d/S25bluetooth")
        self.write("usr/libexec/bluetooth/bluetoothd", STUB).chmod(0o755)
        adapter = "data/bluetooth/02:11:22:33:44:55/"
        settings = self.write(adapter + "settings", "[General]\nDiscoverable=true\nAlias=Test\n")
        phone = self.write(adapter + "02:11:22:33:44:66/info", "[General]\nTrusted=true\n")
        for _ in range(2):
            self.invoke("daemon", cmd="S25bluetooth")
            self.assertEqual(settings.read_text(), "[General]\nDiscoverable=false\nAlias=Test\n")
            self.assertEqual(phone.read_text(), "[General]\nTrusted=true\n")
        self.assertEqual(self.events().count("bluetoothd -n --experimental"), 2)

    def test_radio_needs_a_working_hotspot_but_no_usb_or_display(self):
        self.use_radxa()
        self.local_copy("usr/sbin/carfluxoid-start-radio")
        self.write("data/identity/fixture", "")
        self.write("run/hostapd.conf", "ssid=Example\nchannel=36\nwpa_passphrase=test-secret\n")
        self.write("run/tarmac/current/catplay-aa-rx", '#!/bin/sh\necho receiver >> "$T/events"\n').chmod(0o755)
        (self.root / "sys/module/aa_bulk/parameters/usb_online").unlink()
        for service in ["hostapd", "dnsmasq"]:
            pid = self.root / f"run/{service}.pid"
            actual = pid.read_text()
            pid.unlink()
            log = self.invoke(cmd="carfluxoid-start-radio", success=False)
            self.assertIn("BT_HOTSPOT_UNAVAILABLE", log.stderr)
            self.assertNotIn("test-secret", log.stderr)
            pid.write_text(actual)
        self.assertNotIn("receiver", self.events())
        with (self.run_dir / "action.lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            log = self.invoke(cmd="carfluxoid-start-radio")
            self.assertIn("BT_HOTSPOT_READY", log.stderr)
            self.assertNotIn("test-secret", log.stderr)
        self.assertEqual(self.events().count("receiver"), 1)

    def test_concurrency_failure_keeps_hotspot_and_cleans_up(self):
        self.use_radxa()
        for failure in ["unsupported", "nft", "association", "wrong-band", "moved", "dhcp"]:
            with self.subTest(failure=failure):
                self.invoke("enter")
                self.invoke("online", FAIL=failure, success=False)
                self.invoke("leave")
                for path in ["filter", "client", "sys/class/net/sta0", "run/tarmac/station",
                             "run/tarmac/sta0.conf", "run/resolv.conf"]:
                    self.assertFalse((self.root / path).exists(), path)
        self.assertNotIn("S30wifi stop", self.events())
        self.assertNotIn("wlan0 set type managed", self.events())

    def test_concurrent_lease_cannot_steal_phone_routes(self):
        self.use_radxa()
        self.write("run/tarmac/station", "5")
        for ip, mask, gateway, dns in [
            ("172.31.0.12", 24, "172.31.0.1", "1.1.1.1"),
            ("172.31.1.12", 16, "172.31.1.1", "1.1.1.1"),
            ("192.0.2.3", 24, "172.31.0.1", "1.1.1.1"),
            ("192.0.2.3", 24, "192.0.2.1", "172.31.0.2"),
        ]:
            self.invoke("bound", cmd="tarmac-lease", success=False,
                        interface="sta0", ip=ip, mask=str(mask), router=gateway, dns=dns)
        self.assertNotIn("ip -4", self.events())
        self.invoke("renew", cmd="tarmac-lease", interface="sta0",
                    ip="172.31.1.2", mask="24", router="172.31.1.1", dns="1.1.1.1")
        self.assertTrue((self.root / "run/resolv.conf").exists())
        self.invoke("deconfig", cmd="tarmac-lease", interface="sta0")
        self.assertFalse((self.root / "run/resolv.conf").exists())

    def test_concurrent_scan_and_test_leave_the_phone_online(self):
        (self.run_dir / "maintenance").unlink()
        self.invoke("wifi-scan", success=False)
        self.invoke("wifi-test", success=False)
        self.use_radxa()
        self.write("sys/module/aa_bulk/parameters/usb_online", "Y")
        self.invoke("wifi-scan")
        self.assertIn("iw dev sta0 scan freq 2412 2417 2422 2427 2432 2437 2442 2447 2452 2457 2462", self.events())
        self.assertEqual((self.run_dir / "wifi-scan").read_text(), "BSS synthetic\n")
        self.invoke("wifi-scan", FAIL="scan", success=False)
        self.assertNotIn("wpa_supplicant -B", self.events())
        self.assertFalse((self.root / "sys/class/net/sta0").exists())
        for fail, stage in [("association", "associating"), ("dhcp", "dhcp"), ("", "closing")]:
            with self.subTest(fail=fail):
                self.write("run/tarmac/wifi-test.conf", "sample")
                self.invoke("wifi-test", FAIL=fail, success=not fail)
                self.assertEqual((self.run_dir / "wifi-stage").read_text().strip(), stage)
                for path in ["filter", "client", "sys/class/net/sta0", "run/tarmac/station",
                             "run/tarmac/wifi-test.conf", "run/tarmac/wifi-setup", "run/resolv.conf"]:
                    self.assertFalse((self.root / path).exists(), path)
        self.assertNotIn("S30wifi", self.events())
        self.assertNotIn("S45radio", self.events())
        self.assertEqual((self.root / "data/tarmac/station.conf").read_text(), "fixture only")

    def test_wifi_setup_allows_parked_usb_but_protects_wireless_projection(self):
        self.use_radxa()
        self.radio()
        (self.run_dir / "maintenance").unlink()
        self.write("sys/module/aa_bulk/parameters/usb_online", "Y")
        for suffix in ["touch", "airplay", "idle"]:
            marker = self.root / f"run/carfluxoid/video.sock.{suffix}"
            if suffix == "idle":
                marker.unlink()
            else:
                marker.touch()
            self.invoke("wifi-scan", success=False)
            self.write("run/tarmac/wifi-test.conf", "sample")
            self.invoke("wifi-test", success=False)
            if suffix != "idle":
                marker.unlink()
        self.assertNotIn("interface add", self.events())
        self.assertNotIn("S30wifi", self.events())
        marker.write_text(str(os.getpid()))
        self.invoke("wifi-scan")
        self.assertIn("iw dev sta0 scan", self.events())

    def test_stuck_test_client_stays_isolated_until_cleanup(self):
        self.use_radxa()
        (self.run_dir / "maintenance").unlink()
        self.write("run/tarmac/wifi-test.conf", "sample")
        self.invoke("wifi-test", FAIL="stuck", success=False)
        self.invoke("wifi-cleanup", FAIL="stuck", success=False)
        self.assertTrue((self.root / "filter").exists())
        self.assertTrue((self.run_dir / "wifi-setup").exists())
        self.assertFalse((self.root / "sys/class/net/sta0").exists())
        self.assertFalse((self.root / "run/resolv.conf").exists())
        self.invoke("wifi-scan", success=False)
        self.invoke("dual-wifi", success=False)
        self.invoke("--restart", cmd="carfluxoid-start-ap", success=False)
        self.invoke("wifi-cleanup")
        for flag in ["filter", "client", "run/tarmac/wifi-setup", "run/tarmac/station"]:
            self.assertFalse((self.root / flag).exists())
        self.invoke("wifi-scan")

    def test_dual_wifi_is_explicit_exclusive_and_reversible_during_projection(self):
        self.invoke("dual-wifi", success=False)
        self.use_radxa()
        self.invoke("dual-wifi", success=False)
        (self.run_dir / "maintenance").unlink()
        self.write("sys/module/aa_bulk/parameters/usb_online", "Y")
        self.radio()
        with subprocess.Popen(
            [self.root / "usr/sbin/tarmac-services", "dual-wifi"], cwd=self.root,
            env={"T": str(self.root), "PATH": str(self.bin), "FAIL": ""},
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
        ) as session:
            try:
                for _ in range(200):
                    if (self.root / "run/resolv.conf").exists() or session.poll() is not None:
                        break
                    time.sleep(0.01)
                self.assertTrue((self.root / "run/resolv.conf").exists(), self.events())
                self.invoke("--restart", cmd="carfluxoid-start-ap", success=False)
                self.invoke("enter", success=False)
            finally:
                session.terminate()
                session.wait(timeout=3)
        events = self.events()
        self.assertIn("iw dev sta0 del", events)
        self.assertNotIn("S45radio stop", events)
        self.assertNotIn("S30wifi", events)
        self.assertFalse((self.root / "filter").exists())

    def test_os_preflight_requires_restored_hotspot_watchdog_and_idle_usb(self):
        self.invoke("preflight", success=False)
        self.invoke("enter")
        self.invoke("online")
        self.invoke("preflight", success=False)
        self.invoke("offline")
        self.invoke("preflight")
        self.write("sys/module/aa_bulk/parameters/usb_online", "Y")
        self.invoke("preflight", success=False)
        self.write("sys/module/aa_bulk/parameters/usb_online", "N")
        (self.run_dir / "watch.pid").unlink()
        self.invoke("preflight", success=False)

    def test_filter_failure_never_attempts_association(self):
        self.invoke("enter")
        self.invoke("online", FAIL="nft", success=False)
        self.invoke("leave")
        self.assertNotIn("wpa_supplicant -B", self.events())
        self.assertNotIn("S30wifi stop", self.events())

    def test_recover_on_association_or_dhcp_failure(self):
        for reason in ["association", "dhcp"]:
            with self.subTest(reason=reason):
                self.invoke("enter")
                self.invoke("online", FAIL=reason, success=False)
                self.invoke("leave")
                self.assertTrue((self.root / "run/hostapd.pid").exists())
                self.assertFalse((self.root / "client").exists())

    def test_keep_filter_if_client_cannot_stop(self):
        self.invoke("enter")
        self.invoke("online")
        self.invoke("offline", FAIL="stuck", success=False)
        self.assertTrue((self.root / "filter").exists())
        self.assertNotIn("S30wifi restart", self.events())
        self.invoke("leave")

    def test_abandoned_action_cannot_race_client_recovery(self):
        self.invoke("enter")
        self.invoke("online")
        with (self.run_dir / "action.lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            self.invoke("offline", success=False)
            self.assertTrue((self.root / "filter").exists())
        self.invoke("offline")
        self.invoke("stop")
        self.invoke("leave", success=False)
        self.assertTrue((self.run_dir / "entered").exists())
        self.invoke("start")
        self.invoke("leave")
        self.assertFalse((self.run_dir / "entered").exists())

    def test_lease_does_not_trust_external_dns_or_routes(self):
        self.write("run/tarmac/station", "5")
        self.invoke("bound", cmd="tarmac-lease", success=False, interface="wlan0",
                    ip="172.31.0.2", mask="24", router="172.31.0.1", dns="172.31.0.1")
        for dns in ("999.1.1.1", "1.2.3.4\nsearch invalid", "1.2.3.4\n2.3.4.5", "1.2.3.4;echo", "010.00.00.1"):
            self.invoke("bound", cmd="tarmac-lease", success=False, interface="wlan0",
                        ip="192.0.2.2", mask="24", router="192.0.2.1", dns=dns)
        self.assertFalse((self.root / "run/resolv.conf").exists())
        self.assertNotIn("ip -4 route", self.events())

    def test_only_current_watchdog_can_force_offline_reboot(self):
        self.write("run/tarmac/entered", "123")
        self.write("run/tarmac/station", "40")
        self.invoke("watch", "stale")
        self.assertNotIn("reboot", self.events())
        self.assertFalse((self.run_dir / "watch.pid").exists())
        self.invoke("watch", "123")
        self.assertIn("reboot -f", self.events())

    def test_health_requires_fresh_frames_and_stable_processes(self):
        exe = self.radio()
        for svc, name in [("web", "tarmac-settings"), ("aa", "aa-phone"), ("dashboard", "tarmac-dashboard")]:
            (self.run_dir / "current" / name).symlink_to(exe)
            self.write(f"run/carfluxoid-svc/carfluxoid-{svc}.pid", str(os.getpid()))
        for name in ["radio", "web", "dashboard", "aa"]:
            self.write(f"run/carfluxoid-svc/carfluxoid-{name}.count", "1")
        for path in ["carfluxoid/video.sock", "carfluxoid/video.sock.control", "carfluxoid-ui/input.sock"]:
            with socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as sock:
                sock.bind(str(self.root / "run" / path))
        self.invoke("health", success=False)
        self.write("run/carfluxoid-ui/dashboard-800x480.h264", "menu")
        self.write("run/carfluxoid-ui/dashboard-wait-800x480.h264", "wait")
        self.invoke("health")
        self.invoke("os-health", success=False)
        self.write("dev/aa_bulk", "")
        self.write("dev/watchdog0", "")
        self.write("sys/class/bluetooth/hci0/state", "ready")
        self.invoke("os-health")
        self.invoke("os-health", FAIL="bluetooth", success=False)
        self.invoke("os-health", FAIL="owner", success=False)
        self.write("run/tarmac/repair", "")
        self.invoke("os-health", success=False)
        self.write("run/carfluxoid-svc/carfluxoid-dashboard.count", "2")
        self.invoke("health", success=False)
        self.invoke("stop")
        self.assertFalse((self.root / "run/carfluxoid-ui/dashboard-800x480.h264").exists())
        self.invoke("health", success=False)
