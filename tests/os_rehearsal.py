"""Run via scripts/rehearse-os.sh inside its networkless, disposable container."""

import base64
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import select
import shutil
import struct
import subprocess
import sys
import time


def expect(condition, detail):
    if not condition:
        raise RuntimeError(detail)


def prepare_pi():
    # Only modify the scratch card. QEMU needs a power-of-two SD size.
    with open("card.img", "r+b") as card:
        card.truncate(1 << 30)
    fat = f"card.img@@{4 * 1024 * 1024}"

    def tool(name, *args):
        subprocess.run([f"/br/out/host/bin/{name}", *args], check=True)

    tool("mcopy", "-i", fat, "::/boot.scr", "::/u-boot.bin", "::/bcm2710-rpi-zero-2-w.dtb", ".")
    # Supply the memory and console normally set by Pi firmware. QEMU
    # treats writes to the BCM watchdog control register as immediate resets.
    dt = "bcm2710-rpi-zero-2-w.dtb"
    tool("fdtput", "-t", "x", dt, "/memory@0", "reg", "0", "1c000000")
    tool("fdtput", "-t", "s", dt, "/chosen", "stdout-path", "serial1:115200n8")
    tool("fdtput", "-t", "s", dt, "/soc/watchdog@7e100000", "status", "disabled")
    # Keep the image's slot selection, saved environment, kernel and DTB
    # loads. Disable the same peripheral in Linux and drive a serial shell.
    tool("dumpimage", "-T", "script", "-p", "0", "-o", "script.bin", "boot.scr")
    # A one-component U-Boot script starts with its length and a zero word.
    raw = Path("script.bin").read_bytes()
    expect(struct.unpack_from(">II", raw) == (len(raw) - 8, 0), "unexpected boot script")
    script = raw[8:].decode()
    boot = "booti 0x02000000 - 0x06000000"
    expect(script.count(boot) == 1, "unexpected Pi kernel handoff")
    Path("test.cmd").write_text(script.replace(boot, (
        "fdt set /soc/watchdog@7e100000 status disabled\n"
        'setenv bootargs "${bootargs} console=ttyS0,115200 init=/bin/sh"\n' + boot
    )))
    tool("mkimage", "-A", "arm64", "-T", "script", "-C", "none", "-d", "test.cmd", "test.scr")
    tool("mcopy", "-o", "-i", fat, "test.scr", "::/boot.scr")


@contextmanager
def guest(slot, sd=None, *, mode="stable"):
    # A virtio disk supplies the test bundle during installation. For the
    # subsequent boots, let the card's own U-Boot select the OS on emulated SD.
    part = "2" if slot == "A" else "3"
    args = [
        "qemu-system-aarch64", "-M", "raspi3ap", "-display", "none", "-monitor", "none",
        "-serial", "file:uboot.log", "-serial", "stdio", "-no-reboot", "-kernel", "u-boot.bin",
        "-dtb", "bcm2710-rpi-zero-2-w.dtb", "-drive", f"file={sd},format=raw,if=sd",
    ] if sd else [
        "qemu-system-aarch64", "-M", "virt", "-cpu", "cortex-a53", "-m", "448M",
        "-smp", "2", "-nic", "none", "-nographic", "-no-reboot", "-kernel", sys.argv[1],
        "-append", f"root=/dev/vdb{part} rootfstype=squashfs ro console=ttyAMA0 quiet panic=1 "
                   f"init=/bin/sh rauc.slot={slot} tarmac.boot={mode}",
        "-drive", "file=card.img,if=none,format=raw,id=sd", "-device", "virtio-blk-device,drive=sd",
        "-drive", "file=update,if=none,format=raw,id=update,readonly=on",
        "-device", "virtio-blk-device,drive=update",
    ]
    vm = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)

    def wait(marker=b"~ # "):
        until = time.monotonic() + 90
        data = bytearray()
        while marker not in data:
            ready, _, _ = select.select([vm.stdout], [], [], max(0, until - time.monotonic()))
            block = os.read(vm.stdout.fileno(), 4096) if ready else b""
            expect(block, f"VM stopped or timed out waiting for {marker!r}: {data[-2000:]!r}")
            data.extend(block)
        return data.decode(errors="replace").replace("\r", "").rsplit("~ # ", 1)[0].strip()

    def send(line):
        vm.stdin.write((line + "\n").encode())
        vm.stdin.flush()

    def run(line):
        send(line + "; echo rc=$?")
        output = wait()
        expect(output.endswith("rc=0"), f"{line}: {output}")
        return output[:-4].strip()

    try:
        wait()
        send("stty -echo")
        wait()
        for command in [
            "export PATH=/usr/sbin:/usr/bin:/sbin:/bin", f"date -s @{int(time.time())}",
            "mount -t proc proc /proc", "mount -t sysfs sysfs /sys",
            "mount -t tmpfs tmpfs /tmp", "mount -t tmpfs tmpfs /run",
            "mount /dev/mmcblk0p4 /data" if sd else "mount /dev/vdb4 /data",
            "mkdir -p /data/tarmac /run/lock /run/tarmac",
        ]:
            run(command)
        if sd:
            bootargs = run("cat /proc/cmdline").split()
            for arg in (f"root=/dev/mmcblk0p{part}", f"rauc.slot={slot}", f"tarmac.boot={mode}"):
                expect(arg in bootargs, f"missing {arg} in {bootargs}")
        else:
            run("sed s/mmcblk0p/vdb/g /etc/rauc/system.conf >/run/system.conf")
            run("sed s/mmcblk0/vdb/g /etc/fw_env.config >/run/fw_env.config")
            run("mount -o bind /run/system.conf /etc/rauc/system.conf")
            run("mount -o bind /run/fw_env.config /etc/fw_env.config")
        yield run, send, wait, vm
        if sd:
            run("sync")
        elif vm.poll() is None:
            send("sync; poweroff -f")
            vm.wait(timeout=15)
    finally:
        if vm.poll() is None:
            vm.kill()
        vm.wait()


def stage(run):
    run(f"head -c {size} /dev/vda > /data/tarmac/os.raucb")


def bind(run, target, contents):
    data = base64.b64encode(contents.encode()).decode()
    path = "/tmp/" + Path(target).name
    for i in range(0, len(data), 400):
        run(f"echo {data[i:i + 400]} | base64 -d >> {path}")
    run(f"chmod 755 {path} && mount -o bind {path} {target}")


def owner(run, installing):
    # Keep the real TLS client, supervisor, RAUC and fw_env tools. Only the
    # radio, external registry and physical health probes are fixtures.
    run("chmod 1777 /tmp && ip link set lo up && ip addr add 172.31.0.2/32 dev lo")
    bind(run, "/usr/sbin/tarmac-services", "#!/bin/sh\nexit 0\n")
    run("cp /usr/bin/curl /tmp/client && chmod 755 /tmp/client")
    if installing:
        run("echo rehearsal-only-credential > /data/tarmac/owner-code")
    preloaded = run("if test -f /etc/tarmac/bench.raucb; then echo yes; fi") == "yes"
    if installing and preloaded:
        print("Using the preloaded bench bundle with no maintenance network")
        expect(run("sha256sum /etc/tarmac/bench.raucb").split()[0] == digest, "wrong bench bundle")
        run("test ! -e /data/tarmac/station.conf")
    elif installing:
        run("echo fixture > /data/tarmac/station.conf")
        run(f"head -c {size} /dev/vda >/tmp/os.raucb && chmod 644 /tmp/os.raucb")
        manifest = json.dumps({
            "schemaVersion": 2, "mediaType": "application/vnd.oci.image.manifest.v1+json",
            "artifactType": "application/vnd.tarmac.os.v1",
            "layers": [{"digest": "sha256:" + digest, "size": size, "mediaType": "application/octet-stream",
                        "annotations": {"org.opencontainers.image.title": "os.raucb"}}],
        })
        bind(run, "/usr/bin/curl", r"""#!/bin/sh
case "$(cat)" in
 *ghcr.io/token*) printf 'HTTP/1.1 200 OK\r\n\r\n{"token":"fixture"}';;
 *manifests/stable*) printf 'HTTP/1.1 200 OK\r\nDocker-Content-Digest: sha256:%s\r\n\r\n%s' 'HASH' 'MANIFEST';;
 *blobs/sha256:*) printf 'HTTP/1.1 200 OK\r\n\r\n'; cat /tmp/os.raucb;;
 *) exit 1;;
esac
""".replace("HASH", hashlib.sha256(manifest.encode()).hexdigest()).replace("MANIFEST", manifest))
    else:
        run("touch /dev/watchdog0")
    run("tarmac-supervisor boot")
    run("tarmac-supervisor serve >/run/log 2>&1 & sleep 2")
    run('url=https://172.31.0.2; client(){ /tmp/client -kfsS -H "Origin: $url" -b /tmp/session "$@"; }')
    run("client -c /tmp/session -d rehearsal-only-credential $url/session")

    def status(field, value=None):
        for _ in range(65):
            result = json.loads(run("client $url/api/update/status"))
            if (result[field] == value if value is not None else bool(result[field])):
                return result
            if not result["busy"]:
                break
            time.sleep(1)
        raise RuntimeError(f"Unexpected update status: {result}, {run('tail /run/log')}")

    if installing:
        state = json.loads(run("client $url/api/update/status"))
        expect(state["os_preloaded"] == preloaded, "owner page reported the wrong source")
        body = json.dumps({"parked": True, "stable_power": True, "unix": int(time.time())})
        run(f"client -d '{body}' $url/api/update/os")
        nonce = status("challenge")["challenge"]
        expect(nonce.isalnum(), "unexpected browser challenge")
        run(f"client -d {nonce} $url/api/update/rejoin")
        for _ in range(60):
            if run("fw_printenv -n BOOT_B_LEFT") == "2":
                return
            time.sleep(1)
        raise RuntimeError(run("tail /run/log"))
    result = status("busy", False)
    expect(result["os_slot"] == "B" and "confirmed in slot B" in result["os_result"], result)
    print(result["os_result"])


if __name__ == "__main__":
    shutil.copyfile("/card.img", "card.img")
    shutil.copyfile("/update.raucb", "update")
    size = Path("update").stat().st_size
    with open("update", "rb+") as bundle:
        digest = hashlib.file_digest(bundle, "sha256").hexdigest()
        bundle.truncate((size + 511) // 512 * 512)

    with guest("A") as (run, send, wait, vm):
        stage(run)
        send("rauc install /data/tarmac/os.raucb")
        wait(b"Copying image")
        # Kill QEMU itself with no guest shutdown or sync.
        vm.kill()
        vm.wait()
    print("Checking recovery after an interrupted write")
    with guest("A") as (run, _, _, _):
        expect(run("fw_printenv -n BOOT_A_LEFT") == "3", "lost slot A")
        expect(run("fw_printenv -n BOOT_B_LEFT") == "0", "partial slot B is bootable")
        stage(run)
        run("printf corrupt | dd of=/data/tarmac/os.raucb bs=1 seek=100000 conv=notrunc")
        run("! rauc install /data/tarmac/os.raucb")
        expect(run("fw_printenv -n BOOT_B_LEFT") == "0", "damaged slot B is bootable")
        print("Installing from the owner API")
        owner(run, True)
        expect(run("fw_printenv -n BOOT_ORDER") == "B A", "wrong slot order")
        expect(run("fw_printenv -n BOOT_B_LEFT") == "2", "wrong trial count")

    prepare_pi()
    print("Checking two unconfirmed Pi boots and U-Boot fallback to A")
    shutil.copyfile("card.img", "fallback.img")
    for slot, mode, left in [("B", "trial", "1"), ("B", "trial", "0"), ("A", "stable", "0")]:
        with guest(slot, "fallback.img", mode=mode) as (run, _, _, _):
            expect(run("fw_printenv -n BOOT_B_LEFT") == left, "wrong persisted trial count")
            expect(run("fw_printenv -n BOOT_A_LEFT") == "3", "lost committed slot A")
            if mode == "stable":
                run("tarmac-supervisor boot")
                run("test -s /data/tarmac/os-failed && test ! -e /data/tarmac/os-pending.json")
                expect("Restored OS" in run("cat /data/tarmac/os-result"), "missing fallback result")
    print("Booting the installed system with the Pi bootloader")
    with guest("B", "card.img", mode="trial") as (run, _, _, _):
        expect(run("fw_printenv -n BOOT_B_LEFT") == "1", "trial not decremented")
        owner(run, False)
        expect(run("fw_printenv -n BOOT_B_LEFT") == "3", "slot B unconfirmed")
    print("Checking stable boot after confirmation")
    with guest("B", "card.img") as (run, _, _, _):
        expect(run("fw_printenv -n BOOT_B_LEFT") == "3", "stable boot spent a trial")
