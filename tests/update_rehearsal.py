# SPDX-License-Identifier: GPL-3.0-or-later
"""Only run via scripts/dev-update-rehearsal.sh in a disposable Docker root."""
from contextlib import contextmanager
import fcntl
import hashlib
import http.client
import json
import os
from pathlib import Path
import shutil
import socket
import ssl
import struct
import subprocess
import time

import provision

IP = "172.31.0.2"
CLIENT = "172.31.0.12"
DATA = Path("/data/tarmac")
RUN = Path("/run/tarmac")
ETC = Path("/etc/tarmac")
FACTORY = Path("/usr/share/carfluxoid/bin")
BLOBS = Path("/tmp/blobs")
APP = "/input/tarmac-supervisor"
COOKIE = {}
NAMES = ("aa-phone", "catplay-aa-rx", "tarmac-settings", "tarmac-dashboard")


def setup():
    if (not Path("/.dockerenv").exists() or socket.if_nameindex() != [(1, "lo")]
            or Path.cwd() != Path("/input") or os.getuid() != 0):
        raise SystemExit("Run scripts/dev-update-rehearsal.sh")
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
        # Model a DHCP client separately from the AP, keeping loopback for settings.
        for alias, addr in [(b"lo:ap", IP), (b"lo:phone", CLIENT)]:
            fcntl.ioctl(sock, 0x8916, struct.pack("16sH2x4s16x", alias, socket.AF_INET,
                                                 socket.inet_aton(addr)))
    for directory in (DATA, RUN, ETC, FACTORY, BLOBS):
        directory.mkdir(mode=0o700 if directory == DATA else 0o755, parents=True)
    (ETC / "version").write_text("0.1.0-dev")
    (ETC / "sequence").write_text("0")
    subprocess.run(["openssl", "genpkey", "-algorithm", "ED25519", "-out", "/tmp/lab.key"], check=True)
    subprocess.run(["openssl", "pkey", "-in", "/tmp/lab.key", "-pubout", "-out", ETC / "release.pub"], check=True)
    subprocess.run(["openssl", "genpkey", "-algorithm", "ED25519", "-out", "/tmp/dev.key"], check=True)
    subprocess.run(["openssl", "pkey", "-in", "/tmp/dev.key", "-pubout", "-out", ETC / "development.pub"], check=True)
    for path in (Path("/data/pairing"), Path("/data/settings")):
        path.mkdir()
        (path / "marker").write_text("keep")
    # This guest never gets permission to change the host clock.
    subprocess.run(["cc", "-shared", "-fPIC", "-x", "c", "-o", "/tmp/clock.so", "-"],
                   input=b"int clock_settime(int c, const void *t) {return 0;}", check=True)
    subprocess.run(["cc", "-x", "c", "-o", "/tmp/fixture", "-"], check=True, input=b"""
        #include <string.h>
        #include <unistd.h>
        int main(int argc, char **argv) {
            return argc != 2 || strcmp(argv[1], "--self-test") ||
                geteuid() != 65534 || getegid() != 65534;
        }
    """)
    os.umask(0o077)
    provision.prepare(Path("/tmp/device"))
    shutil.copy("/tmp/device/boot/https.pem", DATA / "https.pem")
    shutil.copy("/tmp/device/boot/owner-code.txt", DATA / "owner-code")
    os.umask(0o022)
    script = Path("/usr/sbin/tarmac-services")
    script.write_text("""#!/bin/sh
set -eu
cd /run/tarmac
test -e maintenance
echo "$1" >> actions
case "$1" in
 enter) touch entered ;;
 online) touch station ;;
 offline) rm -f station ;;
 preflight) test -f entered && test ! -f station ;;
 stop)
  touch apps-stopped
  if test -f pause-rollback; then
   touch rolling-back
   while test -f pause-rollback; do sleep 0.05; done
  fi ;;
 start)
  if test -f fail-start; then rm fail-start; touch pause-rollback; exit 1; fi
  rm -f apps-stopped ;;
 health)
  if test -f pause-health; then
   touch checking-health
   while test -f pause-health; do sleep 0.05; done
  fi
  test ! -f station && test -x current/tarmac-settings ;;
 leave) rm -f entered ;;
 *) exit 1 ;;
esac
""")
    script.chmod(0o755)
    curl = Path("/usr/bin/curl")
    curl.write_text("""#!/bin/sh
set -eu
test "$(id -u)" = 65534
read -r _ _ url
cd /tmp/blobs
if test -f stall; then
 echo "$PPID" > /tmp/fetch.pid
 while test -f stall; do sleep 0.1; done
fi
case "$url" in
 *'/token?'*) file=token ;;
 *'/tarmac-app/manifests/stable'*) file=stable ;;
 *'/tarmac-app-dev/manifests/sha256:'*) file=${url##*:}; file=${file%?} ;;
 *'/blobs/sha256:'*) file=${url##*:}; file=${file%?} ;;
 *) exit 1 ;;
esac
printf 'HTTP/1.1 200 OK\\r\\nDocker-Content-Digest: sha256:%s\\r\\n\\r\\n' "$(sha256sum "$file" | cut -d' ' -f1)"
cat "$file"
""")
    curl.chmod(0o755)
    (BLOBS / "token").write_text('{"token":"lab"}')


def publish(seq, development=None):
    layers = []

    def layer(name, payload):
        sha = hashlib.sha256(payload).hexdigest()
        (BLOBS / sha).write_bytes(payload)
        layers.append({"mediaType": "application/json" if name.endswith(".json") else "application/octet-stream",
                       "digest": "sha256:" + sha, "size": len(payload),
                       "annotations": {"org.opencontainers.image.title": name}})
        return {"name": name, "sha256": sha, "size": len(payload)}

    files = [layer(name, Path(name if name == "tarmac-settings" else "/tmp/fixture").read_bytes())
             for name in NAMES]
    metadata = dict(schema=1, product="tarmac", board="rpi02w", arch="aarch64",
                    base_abi=1, channel="stable", sequence=seq, version=f"1.0.{seq}", files=files)
    key = "/tmp/lab.key"
    if development:
        metadata.update(channel="development", sequence=0, development=development)
        key = "/tmp/dev.key"
    manifest = json.dumps(metadata).encode()
    layer("tarmac-app.json", manifest)
    Path("/tmp/manifest").write_bytes(manifest)
    layer("tarmac-app.json.sig", subprocess.check_output(
        ["openssl", "pkeyutl", "-sign", "-rawin", "-inkey", key, "-in", "/tmp/manifest"]))
    artifact = json.dumps({
        "schemaVersion": 2, "mediaType": "application/vnd.oci.image.manifest.v1+json",
        "artifactType": "application/vnd.tarmac.app.v1", "layers": layers}).encode()
    if development:
        digest = hashlib.sha256(artifact).hexdigest()
        (BLOBS / digest).write_bytes(artifact)
        return f"pr-{development['pr']}-{development['commit']}@sha256:{digest}"
    (BLOBS / "stable").write_bytes(artifact)


def request(path, method="GET", body=None, expected=200, host="tarmac.local", origin=None):
    context = ssl.create_default_context(cafile="/tmp/device/https.crt")
    conn = http.client.HTTPSConnection(host, context=context, timeout=4, source_address=(CLIENT, 0))
    conn.request(method, path, body, {"Origin": origin or "https://" + host, **COOKIE})
    res = conn.getresponse()
    data = res.read()
    conn.close()
    assert res.status == expected, (path, res.status, data[:160])
    if res.getheader("Set-Cookie"):
        if path == "/pair":
            assert "HttpOnly; Secure; SameSite=Strict; Max-Age=31536000" in res.getheader("Set-Cookie")
        COOKIE["Cookie"] = res.getheader("Set-Cookie").split(";")[0]
    return data


@contextmanager
def dashboard_request(command):
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout(2)
        client.connect(str(RUN / "trust.sock"))
        client.sendall(command)
        with client.makefile("rb") as reply:
            yield reply.read(32 if command == b"P" else -1).decode()


def dashboard(command):
    with dashboard_request(command) as reply:
        return reply


def launch():
    proc = subprocess.Popen([APP, "serve"], env={"LD_PRELOAD": "/tmp/clock.so"})
    previous = COOKIE.copy()
    COOKIE.clear()
    for _ in range(50):
        try:
            assert b"Settings and diagnostics" in request("/")
            break
        except ConnectionRefusedError:
            time.sleep(0.1)
    assert request("/session") == b"guest"
    assert b"Settings and diagnostics" in request("/", host=IP)
    assert b"Trust this phone" in request("/maintenance")
    assert b"Trust this phone" in request("/pair")
    for path in ("/api/update/status", "/api/update/wifi", "/logs?which=connection", "/diag", "/api/trips",
                 "/api/obd/live", "/api/names", "/api/parking", "/api/trips/1.gpx"):
        request(path, expected=401)
    request("/api/obd/dtc/clear", "POST", expected=401)
    request("/api/names", "PUT", "wifi=Guest", expected=401)
    request("/api/motion-lock", "PUT", "false", expected=401)
    request("/api/update/network", "DELETE", expected=401)
    for action in ("development", "restore", "wifi/test", "wifi/scan"):
        request("/api/update/" + action, "POST", expected=401)
    request("/options", "PUT", expected=400, origin="https://" + IP)
    request("/options?layout=shared", "PUT", "theme=night")
    assert request("/dashboard-solar", "PUT", expected=400, origin="https://" + IP) == b"Invalid request."
    request("/dashboard-solar", "PUT", "true")
    request("/options?field=phone_play_pause", "PUT", "false")
    settings = json.loads(request("/options"))
    assert settings["theme"] == "night" and settings["dashboard_solar"] is True
    assert settings["phone_play_pause"] is False
    display = json.loads(request("/api/display"))
    assert display["solar"] == "waiting" and display["dashboard_mode"] == "night"
    assert not {"gps", "gps_carplay", "bt_mac"}.intersection(display)
    request("/dashboard-solar", "PUT", "false")
    request("/options?field=phone_play_pause", "PUT", "true")
    request("/api/projection", "POST", "restart-video", expected=503)
    assert json.loads(request("/api/media")) is None
    assert json.loads(request("/api/calibration"))["state"] == "offline"
    request("/api/projection", "POST", "calibrate-start", expected=503)
    if previous:
        COOKIE.update(previous)
        assert request("/session") == b"trusted"
    else:
        request("/session", "POST", (DATA / "owner-code").read_text().strip())
        assert request("/session") == b"temporary"
        request("/api/update/status")
        request("/session", "DELETE")
        # A disconnected dashboard cannot send a separate cancel command.
        cancelled = dashboard(b"P")
        request("/pair", "POST", cancelled, expected=401)
        with dashboard_request(b"P") as ticket:
            assert len(ticket) == 32 and dashboard(b"S") == "pending"
            request("/pair", "POST", expected=400, origin="https://" + IP)
            request("/pair", "POST", ticket)
        assert dashboard(b"S") == "paired"
        assert request("/session") == b"trusted"
        request("/pair", "POST", ticket, expected=401)
        first = COOKIE.copy()
        assert dashboard(b"F") == "ok"
        request("/api/update/status", expected=401)
        with dashboard_request(b"P") as ticket:
            request("/pair", "POST", ticket)
        assert COOKIE != first
    assert "gps" in json.loads(request("/diag"))
    assert request("/api/parking") == b"null"
    request("/api/motion-lock", "PUT", "false")
    assert json.loads(request("/options"))["motion_lock"] is False
    request("/api/motion-lock", "PUT", "true")
    request("/api/names", "PUT", "bluetooth=My Radio")
    assert json.loads(request("/api/names"))["bluetooth"] == "My Radio"
    # A request from the IP origin may not sign out the hostname's session.
    request("/session", "DELETE", expected=400, origin="https://" + IP)
    assert request("/health") == b"Tarmac settings ready"
    assert b"/maintenance" in request("/")
    report = request("/logs?which=connection")
    assert report.startswith(b"Tarmac connection report") and b"Current boot" in report
    assert b"Warning: automatic history unavailable" not in report
    assert b"Software updates" in request("/maintenance")
    request("/ota", "POST", expected=404)
    return proc


def begin(action, build=None, expected=202, **options):
    intent = dict(parked=True, stable_power=True, unix=int(time.time()))
    if build:
        intent["build"] = build
    intent.update(options)
    request("/api/update/" + action, "POST", json.dumps(intent), expected)


def run(action, interrupt=False, cancel_at_health=False, build=None):
    if cancel_at_health:
        (RUN / "pause-health").touch()
    begin(action, build)
    for _ in range(140):
        time.sleep(0.2)
        status = json.loads(request("/api/update/status"))
        if not status["busy"]:
            print(status["message"])
            assert not interrupt
            assert not (RUN / "pause-health").exists()
            return status
        if cancel_at_health and (RUN / "checking-health").exists():
            request("/api/update/cancel", "POST")
            (RUN / "pause-health").unlink()
            (RUN / "checking-health").unlink()
            continue
        if (RUN / "rolling-back").exists() and (RUN / "pause-rollback").exists():
            # A real service failure has already selected rollback. A late
            # cancel must not make the failed release eligible for a retry.
            request("/api/update/cancel", "POST", expected=409)
            assert json.loads(request("/api/update/status"))["finalizing"]
            (RUN / "pause-rollback").unlink()
            continue
        if status["challenge"]:
            assert not (RUN / "station").exists()
            if interrupt and json.loads((DATA / "state.json").read_text())["pending"]:
                return
            request("/api/update/rejoin", "POST", status["challenge"])
    raise TimeoutError(status["message"])


def main():
    setup()
    publish(1)
    subprocess.run([APP, "boot"], check=True)
    settings = subprocess.Popen(["/input/tarmac-settings"], env={
        **os.environ, "AA_DIAG_DIR": "/data", "AA_SETTINGS_DIR": "/data/settings"
    })
    proc = launch()
    # Non-hotspot sources are rejected before the TLS handshake.
    with socket.create_connection((IP, 443), timeout=2, source_address=("127.0.0.1", 0)) as other:
        assert other.recv(1) == b""
    # A parked dashboard can configure the maintenance network locally.
    # The socket returns only status and never reads the password back.
    def set_station(password):
        body = json.dumps(dict(ssid="lab", password=password)).encode()
        return dashboard(b"W" + bytes([len(body)]) + body)

    assert dashboard(b"N") == "empty"
    assert set_station("short") == "error"
    assert dashboard(b"N") == "empty"
    assert set_station("test-only") == "ok"
    assert dashboard(b"N") == "saved"
    assert json.loads(request("/api/update/status"))["configured"]
    assert b"test-only" not in (DATA / "station.conf").read_bytes()
    wifi = request("/api/update/wifi")
    assert json.loads(wifi) == json.loads(dashboard(b"I"))
    assert json.loads(wifi)["saved"] == "lab" and b"test-only" not in wifi and b"psk" not in wifi
    assert dashboard(b"T") == "error" and dashboard(b"A") == "error"
    assert dashboard(b"D") == "ok" and not (DATA / "station.conf").exists()
    assert not json.loads(request("/api/update/status"))["configured"]
    request("/api/update/network", "PUT", json.dumps(dict(ssid="lab", password="test-only")))
    assert dashboard(b"N") == "saved"
    assert run("check")["available"] == "1.0.1"
    assert not (DATA / "apps").exists()
    # Pause the registry response and kill the parent in mid-download.
    # An orphaned worker must never be able to write a later session's files.
    (BLOBS / "stall").touch()
    begin("install")
    pidfile = Path("/tmp/fetch.pid")
    for _ in range(80):
        if pidfile.is_file() and pidfile.stat().st_size:
            break
        time.sleep(0.1)
    worker = Path("/proc") / pidfile.read_text().strip() / "stat"
    assert worker.read_text().split()[2] != "Z"
    proc.kill()
    proc.wait()
    for _ in range(30):
        try:
            if worker.read_text().split()[2] == "Z":
                break
        except FileNotFoundError:
            break
        time.sleep(0.1)
    else:
        raise AssertionError("Download worker outlived the supervisor")
    (BLOBS / "stall").unlink()
    proc = launch()
    assert not (RUN / "station").exists() and not (RUN / "maintenance").exists()
    # The service reports success after Cancel has already returned HTTP 200.
    # Nothing may be committed or quarantined, and a retry should work.
    assert "Cancelled" in run("install", cancel_at_health=True)["message"]
    state = json.loads((DATA / "state.json").read_text())
    assert state["committed"] is state["pending"] is state["failed"] is None
    assert (RUN / "current").resolve() == FACTORY
    request("/api/update/cancel", "POST", expected=409)
    assert run("install")["running"] == "1.0.1"
    assert run("install")["message"] == "Already up to date."
    previous = (RUN / "current").resolve()
    publish(2)
    (RUN / "fail-start").touch()
    assert "restored" in run("install")["message"]
    (RUN / "rolling-back").unlink()
    assert not (RUN / "pause-rollback").exists()
    assert (RUN / "current").resolve() == previous
    state = json.loads((DATA / "state.json").read_text())
    assert state["failed"] == hashlib.sha256(Path("/tmp/manifest").read_bytes()).hexdigest()
    assert "failed a previous trial" in run("install")["message"]
    publish(3)
    run("install", interrupt=True)
    proc.kill()
    proc.wait()
    proc = launch()
    status = json.loads(request("/api/update/status"))
    assert status["running"] == "1.0.1" and "interrupted" in status["message"], status
    assert not (RUN / "maintenance").exists()
    assert (RUN / "current").resolve() == previous
    assert (DATA.parent / "connection-history.json").stat().st_mode & 0o777 == 0o600
    # The stable quarantine from the interrupted trial must survive every
    # development operation, even with identical version numbers.
    stable = json.loads((DATA / "state.json").read_text())
    dev = {"pr": 42, "commit": "a1" * 20}
    code = publish(1, dev)
    begin("install", code, 409)
    begin("development", "stable", 409)
    begin("development", code, 409, parked=False)
    begin("development", code, 409, stable_power=False)
    begin("restore", expected=409)
    mismatch = run("development", build=code.replace("pr-42-", "pr-43-"))
    assert not mismatch["development"] and "PR or commit" in mismatch["message"]
    (RUN / "fail-start").touch()
    assert "restored" in run("development", build=code)["message"]
    (RUN / "rolling-back").unlink()
    assert "failed a previous trial" in run("development", build=code)["message"]
    assert (RUN / "current").resolve() == previous

    dev["commit"] = "b2" * 20
    code = publish(1, dev)
    run("development", build=code, interrupt=True)
    proc.kill()
    proc.wait()
    proc = launch()
    status = json.loads(request("/api/update/status"))
    assert not status["development"] and "interrupted" in status["message"]
    assert (RUN / "current").resolve() == previous
    assert "failed a previous trial" in run("development", build=code)["message"]

    dev["commit"] = "c3" * 20
    code = publish(1, dev)
    status = run("development", build=code)
    assert status["development"] == dev and status["running"] == status["stable"] == "1.0.1", status
    assert (RUN / "current").resolve() != previous and previous.is_dir()
    begin("install", expected=409)
    begin("development", code, 409)
    proc.kill()
    proc.wait()
    proc = launch()
    status = json.loads(request("/api/update/status"))
    assert status["development"] == dev and "Testing PR #42" in status["message"], status
    request("/api/update/network", "DELETE")
    begin("restore", expected=409, stable_power=False)
    (RUN / "actions").write_text("")
    (DATA / ".state.json.new").mkdir()
    status = run("restore")
    assert status["restore_pending"] and not status["development"], status
    assert (RUN / "current").resolve() == previous
    (DATA / ".state.json.new").rmdir()
    status = run("restore")
    assert not status["restore_pending"] and not status["development"] and status["running"] == "1.0.1", status
    assert "online" not in (RUN / "actions").read_text().splitlines()
    assert (RUN / "current").resolve() == previous
    state = json.loads((DATA / "state.json").read_text())
    assert all(state[k] == v for k, v in stable.items())
    assert set_station("test-only") == "ok"
    assert "failed a previous trial" in run("install")["message"]
    publish(4)
    assert run("install")["running"] == "1.0.4"
    previous = (RUN / "current").resolve()
    assert run("development", build=code)["development"] == dev
    for path in (Path("/data/pairing"), Path("/data/settings")):
        assert (path / "marker").read_text() == "keep"
    settings.terminate()
    settings.wait()
    assert b"Software updates" in request("/")
    request("/session", "DELETE")
    request("/api/update/status", expected=401)
    assert b"Trust this phone" in request("/")
    proc.terminate()
    proc.wait()
    (RUN / "current").unlink()
    subprocess.run([APP, "boot"], check=True)
    assert (RUN / "current").resolve() == previous
    print("PASS hotspot settings, QR trust, HTTPS proxy, stable and development trials, rollback, process death, offline return and boot")


if __name__ == "__main__":
    main()
