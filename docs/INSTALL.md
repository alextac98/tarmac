# Raspberry Pi OS developer installation

For the device that downloads signed updates, use the [Tarmac OS guide](../os/README.md).

This alternative uses Raspberry Pi OS Lite (64-bit), systemd and manual
developer deployment over SSH. It has no Tarmac supervisor, parked network
transition or signed update channel. Keep the bench network isolated.

---

## 1. Prepare the SD Card

1. Flash **Raspberry Pi OS Lite (64-bit)** using Raspberry Pi Imager.
2. Enable **SSH** and configure your 2.4 GHz home Wi-Fi so you can reach the Pi during initial setup.
3. Boot the Pi and install kernel headers + build tools for compiling `aa_bulk.ko`:
   ```sh
   sudo apt-get update
   sudo apt-get install -y --no-install-recommends linux-headers-rpi-v8 gcc make
   ```

---

## 2. Build the ARM64 Binaries (Host Machine)

From the repository root on your Mac or Linux machine:

```sh
make prepare
make image
make build
make test
make tls
```

Outputs in `local/raspberrypi/` (all gitignored):
- `aa-phone` (Android Auto transport)
- `catplay-aa-rx` (wireless CarPlay receiver)
- `tarmac-settings` and `tarmac-dashboard` (local HTTP service and Slint dashboard)
- `tarmac-supervisor` (used only in the Buildroot image)
- `update-bundle/` (Pi OS installation files for SSH deployment)
- `local/tls/test-cert.pem` and `local/tls/test-key.pem` (reference AA TLS pair)

---

## 3. Build `aa_bulk.ko` on the Pi

`aa_bulk.ko` must match the Pi’s running kernel. Copy the kernel module source to the Pi and build it locally:

```sh
ssh pi@<PI_IP> 'mkdir -p ~/carfluxoid-build/kernel ~/carfluxoid-build/assets'
scp bridge-aa/kernel/aa_bulk.c bridge-aa/kernel/aa_aoa.h bridge-aa/kernel/Makefile pi@<PI_IP>:~/carfluxoid-build/kernel/
ssh pi@<PI_IP> 'make -C /lib/modules/$(uname -r)/build M=$HOME/carfluxoid-build/kernel -j4 modules'
```

*(Rebuild and reinstall `aa_bulk.ko` if you ever upgrade the Pi’s Linux kernel package.)*

---

## 4. Install the Base Android Auto Stack

Upload the binaries, assets, TLS pair, and base installer:

```sh
scp local/raspberrypi/aa-phone local/raspberrypi/catplay-aa-rx \
    local/raspberrypi/tarmac-settings local/raspberrypi/tarmac-dashboard \
    local/tls/test-cert.pem local/tls/test-key.pem \
    platforms/raspberrypi/install-base.sh \
    platforms/raspberrypi/carfluxoid-aa.service \
    pi@<PI_IP>:~/carfluxoid-build/
scp assets/mire.h264 assets/waiting/attente-*.h264 pi@<PI_IP>:~/carfluxoid-build/assets/
```

Run the base installer and reboot so `dtoverlay=dwc2,dr_mode=peripheral` activates:

```sh
ssh -t pi@<PI_IP> 'sudo sh ~/carfluxoid-build/install-base.sh && sudo reboot'
```

---

## 5. Configure the Wireless CarPlay Radio & Web UI

Supply your own private MFi identity (`certificate.p7b` and `identity.pk8`) locally — never commit these files to git.

```sh
scp /path/to/certificate.p7b /path/to/identity.pk8 \
    platforms/raspberrypi/prepare-radio.sh \
    platforms/raspberrypi/carfluxoid-radio.service \
    platforms/raspberrypi/carfluxoid-web.service \
    pi@<PI_IP>:~/carfluxoid-build/
ssh -t pi@<PI_IP> 'sudo sh ~/carfluxoid-build/prepare-radio.sh && rm -f ~/carfluxoid-build/certificate.p7b ~/carfluxoid-build/identity.pk8'
```

This creates:
- NetworkManager AP profile `carfluxoid-ap` (`Tarmac`, `172.31.0.2/24`, random WPA2 passphrase in `/etc/carfluxoid/radio.env`)
- Root-only MFi identity & HomeKit pairing store in `/var/lib/carfluxoid/`
- `carfluxoid-web.service` (loopback only) and `carfluxoid-radio.service`

On an existing Pi OS installation, rerun the radio setup to migrate the
original hotspot name and IP. The script preserves custom names, addresses
and passwords. NetworkManager applies the changes on the next activation.

---

## 6. Install the Projected Dashboard & Diagnostics

```sh
make deploy HOST=pi@<PI_IP>
```

On the first run, `install-dashboard.sh` installs `python3-pil`, `ffmpeg`, and `fonts-dejavu-core` if missing, verifies `SHA256SUMS`, runs all three Rust app self-tests, tests dashboard H.264 rendering, installs the systemd services (`carfluxoid-dashboard`, `carfluxoid-car-diag`), and restarts the bridge.

---

## 7. Settings and diagnostics

Use a local SSH forward to reach the settings page. Replace `<PI_IP>`
with the current Pi address.

```sh
ssh -N -L 127.0.0.1:8080:127.0.0.1:80 pi@<PI_IP>
```

Open `http://127.0.0.1:8080` on that computer. Only trusted local callers
should have access to this port. Close the tunnel when finished.

When the dashboard starts the hotspot, reconnect to `Tarmac`
using the password in `/etc/carfluxoid/radio.env`. The Pi address on that
network is `172.31.0.2`. From the repository root use the following to
deploy a new developer build or pull the last diagnostic log.

```sh
make deploy HOST=pi@172.31.0.2
make logs HOST=pi@172.31.0.2
```

To switch back, find the saved network with `nmcli -f NAME,UUID connection show`
on the Pi and run `sudo nmcli connection up uuid <HOME_UUID>` when parked.
Switching breaks the current SSH connection. Keep the card and logs private.
