# Tarmac development

Use a Linux checkout of Tarmac. All commands below run from its root.
They are independent of the Pi image build, SD card, Apple
credentials, USB gadget and Android Auto certificate. No hardware setup is needed.

| Command | T3 action | What runs |
| --- | --- | --- |
| `./scripts/dev doctor` | Check dependencies | Linux headers, PTY, compilers, FFmpeg/libx264, Docker/Buildx and a disposable patch check |
| `./scripts/dev test` | Host tests | Dashboard, supervisor, registry, maintenance helpers, C protocol suite, MTP and Android Auto TLS over PTYs |
| `./scripts/dev updates` | Terminal | Locked Rust supervisor and registry tests with disposable signatures |
| `./scripts/dev rehearsal` | Terminal | Isolated HTTPS owner session, simulated registry, signed install, failed startup, supervisor restart and offline boot |
| `./scripts/dev screenshots` | Dashboard screenshots | Software rendering to `local/dev/screenshots/` without X11, Wayland or a GPU |
| `./scripts/dev receiver` | Receiver + HTTP tests | Native-architecture Docker build, Rust receiver tests, isolated HTTP and OEM icon integration |
| **`./scripts/dev all`** | **All local checks** | Host tests, screenshots, receiver and update rehearsal in sequence |

T3 actions are manual and relative to the active checkout. Use the worktree
containing these scripts. No action runs automatically on creation or settlement.

## First run

The host loop needs Bash, Linux userspace headers, a C compiler and linker,
GNU Make, pkg-config, OpenSSL 3 and its development headers, Python 3.12+ (or 3.11 with the tarfile data filter), Cargo and Rust.
Fedora x86_64 with GCC 15 and Rust 1.98.1 is the reference host. Use FFmpeg
with libx264 for video encoding. The receiver needs Git, GNU tar, Docker Engine
and Buildx with a local daemon. D-Bus, Opus and OpenSSL development packages
for it live inside the image.

In a fresh clone, initialize only the recorded CatPlay revision before the
receiver check. Host tests and screenshots also work without the submodule.

```sh
git submodule update --init -- catplay
./scripts/dev doctor
./scripts/dev all
```

Initial downloads include public Cargo dependencies, the Mbed TLS source,
the pinned Rust image and Debian snapshot packages. The protocol harness reads
only the Mbed TLS entry of `tooling/sources.lock.json`, verifies SHA-256 before
unpacking, and reuses the extracted source. All Cargo lockfiles are enforced.
Use `JOBS=2 ./scripts/dev all` to reduce memory pressure (default 4).
Run one command at a time per worktree. Allow at least 6 GB of disk space for build caches. A quota-limited tmpfs can fill during the receiver build.

## Isolation and limitations

- C binaries, per-target warning logs, Mbed TLS, the native Cargo target and
  receiver cache and rehearsal inputs are under ignored `local/dev/`. Normal host Cargo registry and
  Docker caches are also used. Preserve unrelated files under `local/`.
- The [Android Auto handshake test](../bridge-aa/tests/test_aa_tls.py) uses
  a disposable RSA pair by default. It checks failure without the certificate,
  TLS 1.2, encrypted service discovery and the video channel request. To test
  a prepared boot folder after building the host bridge, run
  `AA_PHONE_TEST_COMMAND=local/dev/aa-phone AA_TEST_TLS_DIR=local/provision/boot python3 bridge-aa/tests/test_aa_tls.py -v`.
  This simulates the display on a pseudo-terminal. Physical USB discovery
  and the car's certificate acceptance still require a parked test.
- Receiver inputs come from selected source paths, the gitlink at HEAD and
  `patches/catplay.patch`. The script archives that commit, applies the patch in
  a temporary directory and removes it on exit. Edits inside the CatPlay working
  tree are intentionally excluded. The image build receives only the Dockerfile.
- Cargo fetch runs before the isolated build. Compile and test run with frozen
  dependencies, a read-only source mount, the invoking UID/GID, no capabilities,
  no external network and no published ports. HTTP requests stay on container
  loopback. Upstream C and CatPlay warnings remain visible in compiler logs.
- The [update rehearsal](../scripts/dev-update-rehearsal.sh) runs a fresh
  Linux Docker container with no external network or writable host mounts.
  It has permission to set the hotspot address on its own loopback and
  change user IDs for downloader and self-test processes. A clock stub
  avoids changing host time. The real supervisor and settings service use
  disposable credentials, simulated radio and OCI replies, and small test
  executables for the other three apps. See [the integration test](../tests/update_rehearsal.py).
- These checks build host binaries. They do not build the Pi ARM64 release,
  kernel module or Buildroot image, sign a real release, exercise a USB device,
  establish a CarPlay session or test a radio. Keep release and device work separate.

## Provenance

This fork starts from Aymène's [CarFluxoid](https://github.com/aymene69/CarFluxoid)
v1.4.3 (`9bab5c3df993d38d2e7b815db963b9ebb29cc47e`). Keep the upstream
[GPLv3 license](../LICENSE), [bridge license](../bridge-aa/LICENSE) and
GPL-2.0 tags on the Linux module and AOA header. Upstream specifies GPL-3.0-or-later
for the main project. [CatPlay](https://github.com/catplay-labs/catplay) is a
separate submodule at `471b0114ad2344cca9cb1d775e318a6ab175547a`. Its assembly
includes Cryptogams and OpenSSL notices. No repository-wide CatPlay license
file was apparent at that pin. This repository references the upstream commit
and retains the original CarFluxoid patch. Verify redistribution rights for
CatPlay and other dependencies before distributing a combined build. See the
[license summary](../README.md#credits-and-licensing) for the four MIT-licensed
tools and the Inter font license.

## Compatibility

Tarmac uses its own development version. The hotspot and Bluetooth names
default to `Tarmac`. Saved names take precedence. Android Auto discovery
and the USB and MTP manufacturer and product names also identify Tarmac.
The original device serial strings, local paths, service names and build
variables remain stable for compatibility. The [Tarmac OS guide](../os/README.md)
covers the Buildroot image, including the supervisor and signed update path.
The [Pi OS systemd guide](INSTALL.md) is for development only. The
[release guide](RELEASING.md) describes offline signing and stable promotion.

## Verification on Fedora x86_64

A local clone with no bench files passed the host suite and screenshot command
before submodule initialization. The full dependency check diagnosed the missing
gitlink checkout. After local initialization at the pin, the full suite passed
and Git reported a clean tree. Use disk-backed storage. A trial on Fedora's
quota-limited temporary filesystem ran out of space during the receiver build.

Host checks exercise the Python helpers, Rust dashboard, supervisor,
registry, nine C programs and two live MTP integrations. The receiver tests
cover radio admission, configuration, loopback HTTP and OEM icons.
The screenshot command generates 15 dashboard previews, including the
Impreza home and waiting screens, 720p, keyboard, settings and diagnostics.
The Wi-Fi QR in the dry-run preview encodes sample text only.
The command also renders three static pairing frames without touch controls.
To update the USB fallback artwork, install Pillow and run the following
with the existing H.264 files in place. The encoder preserves their CarPlay
SPS and PPS and checks that each result decodes as two frames.

```sh
./scripts/dev screenshots
cp local/dev/screenshots/attente-*.png assets/waiting/
python3 scripts/encode-waiting-screens.py
```

The projected Slint dashboard and web controls use English. Visual readouts
use US units while sensor packets, stored telemetry, the simulator API and
the labeled acceleration intervals keep their original units. Raw device logs
and the legacy `description_fr` diagnostic field can still contain French.
The receiver also supplies `description_en`. The older Python dashboard is
a separate implementation covered by the original host tests.

See the [Impreza observations and profile](IMPREZA.md) and
[maintenance checks](MAINTENANCE.md) for validation boundaries.

## Update validation on Linux

The development build was checked on 2026-12-16. These results describe
that checkout and local test fixtures. No Tarmac release was published.

- `./scripts/dev all` passed, including the isolated HTTPS owner flow.
  Killing the supervisor during download stopped its worker. A failed
  application start or a second interruption during trial restored the
  committed version. The recovery page also worked with settings offline.
- A disposable x86-64 KVM guest used the production transaction and boot
  selector with two signed fixture generations, simulated service calls
  and a 256 MiB ext4 disk. All 31 interruption and disk-full cases selected
  a complete generation and preserved a settings marker. The full-disk
  trial kept booting the committed version with the record still pending.
- Docker cross-compilation produced the four ARM64 applications and
  supervisor. A Buildroot image with the Pi kernel and USB module was built
  and checked. In ARM64 user-mode emulation, the extracted root filesystem
  ran the app self-tests, USB wait path, settings health endpoint and both
  800 × 480 H.264 screens. In a disposable copy with a lab release key,
  the boot selector accepted the signed application and fell back to factory
  recovery after a binary was deliberately modified.
- Anonymous public GHCR reads and a local ORAS release rehearsal exercised
  registry transport and packaging separately. The hosted workflow, live
  Tarmac channel, hardware and [parked trials](MAINTENANCE.md#physical-validation-checklist)
  still need validation.
