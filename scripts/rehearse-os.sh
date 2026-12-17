#!/usr/bin/env bash
# Build an isolated virt kernel and run the actual ARM64 updater on a scratch card.
set -euo pipefail
cd "$(dirname "$0")/.."
base=local/os/rpi02w
[[ $# == 1 && -f $1 && -f $base/tarmac-os.img ]] || {
    echo "Usage: scripts/rehearse-os.sh PATH_TO_NEWER_SIGNED_BUNDLE" >&2
    exit 1
}
image=tarmac-os-rehearsal:2025.02.20
docker build -q -t "$image" - <<'DOCKER'
FROM tarmac-os-build:2025.02.20
RUN apt-get update && apt-get install -y --no-install-recommends qemu-system-arm && rm -rf /var/lib/apt/lists/*
DOCKER

# No registry access, signing key, host devices or writable source mounts.
docker run --rm -i --network none \
    -v tarmac-br-rpi02w:/br:ro -v tarmac-os-rehearsal:/qa \
    -v "$PWD/$base/tarmac-os.img:/card.img:ro" \
    -v "$(realpath "$1"):/update.raucb:ro" \
    -v "$PWD/tests/os_rehearsal.py:/test.py:ro" \
    -v "$PWD/os/configs/tarmac_rpi02w_defconfig:/defconfig:ro" \
    "$image" bash -eu <<'RUN'
src=/br/out/build/linux-custom
id=$(cat /defconfig "$src/.config" | sha256sum | cut -d' ' -f1)
kernel="/qa/Image-$id"
if [[ ! -s $kernel ]]; then
    cp -a "$src" /tmp/linux
    cd /tmp/linux
    export ARCH=arm64 CROSS_COMPILE=/br/out/host/bin/aarch64-buildroot-linux-gnu-
    scripts/config -e VIRTIO -e VIRTIO_BLK -e VIRTIO_MMIO -e VIRTIO_MMIO_CMDLINE_DEVICES \
        -e ARCH_VIRT -e DEVTMPFS_MOUNT -e ARM_PSCI_FW -e POWER_RESET_SYSCON -e POWER_RESET_SYSCON_POWEROFF
    make -s olddefconfig
    make -s -j"$(nproc)" Image
    cp arch/arm64/boot/Image "$kernel.tmp"
    mv "$kernel.tmp" "$kernel"
fi
cd /tmp
python3 -u /test.py "$kernel"
RUN
