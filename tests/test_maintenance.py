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
 "iw dev wlan0 info") echo "type AP" ;;
 "nft -f "*) [ "$FAIL" != nft ] && touch "$T/filter" || exit 1 ;;
 "nft list tables") if [ -f "$T/filter" ]; then echo "table inet tarmac_station"; fi ;;
 "nft delete table inet tarmac_station") rm "$T/filter" ;;
 "wpa_supplicant "*) [ -f "$T/filter" ] && touch "$T/client" || exit 1 ;;
 "pidof wpa_supplicant") [ -f "$T/client" ] ;;
 "wpa_cli -i wlan0 status") [ "$FAIL" = association ] || echo wpa_state=COMPLETED ;;
 "wpa_cli -i wlan0 terminate") [ "$FAIL" = stuck ] || rm -f "$T/client" ;;
 "udhcpc "*)
  [ "$FAIL" != dhcp ] || exit 1
  interface=wlan0 ip=192.0.2.2 mask=24 router=192.0.2.1 dns=192.0.2.53 "$T/usr/sbin/tarmac-lease" bound
  ;;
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
        self.write("events", "")
        board = (OVERLAY.parents[1] / "board/rpi02w/rootfs-overlay/etc/tarmac-board").read_text()
        self.write("etc/tarmac-board", board.replace("/dev/", f"{self.root}/dev/"))
        for tool in "cat cut grep mv rm chmod awk true touch flock head wc tr install mkdir ln sed od".split():
            (self.bin / tool).symlink_to(shutil.which(tool))
        for tool in ("hciconfig curl nft ip iw wpa_supplicant wpa_cli pidof udhcpc sysctl setsid sleep sync reboot "
                     "hostapd dnsmasq avahi-daemon rfkill modprobe e2fsck mount umount").split():
            self.write("bin/" + tool, STUB).chmod(0o755)
        for svc in "S15usb S30wifi S35web S40dashboard S45radio S50ssh".split():
            self.write("etc/init.d/" + svc, STUB).chmod(0o755)
        for name in ["tarmac-services", "tarmac-lease", "carfluxoid-start-ap"]:
            self.local_copy("usr/sbin/" + name)

    def local_copy(self, name):
        source = (OVERLAY / name).read_text()
        # Give the block-device check a regular file. Even the mount and
        # fsck commands are test doubles with no device access.
        source = source.replace('-b "$data_device"', '-f "$data_device"')
        source = source.replace("-c /dev/", "-f /dev/")
        scoped = re.sub(r"/(run|sys|etc|proc|usr|data|mnt|dev)(?=/)(?!/null)", rf"{self.root}/\1", source)
        self.write("usr/sbin/" + Path(name).name, scoped).chmod(0o755)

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

    def test_no_shared_hotspot_password_survives_boot(self):
        self.local_copy("etc/init.d/S30wifi")
        self.write("etc/hostapd.conf.in", (OVERLAY / "etc/hostapd.conf.in").read_text())
        (self.root / "sys/class/net/wlan0").mkdir(parents=True)
        self.write("data/radio.env", "AA_WIFI_PASSWORD=c@rfluxoid\n")
        self.write("dev/random", "a" * 16)
        self.invoke("start", cmd="S30wifi")
        self.assertEqual((self.root / "data/radio.env").read_text(), "AA_WIFI_PASSWORD=" + "61" * 16 + "\n")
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
