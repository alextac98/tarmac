# Tarmac development

Use a Linux checkout of Tarmac. All commands below run from its root.
They are independent of the upstream release Makefile, Pi, SD card, Apple
credentials, USB gadget and Android Auto certificate. No hardware setup is needed.

| Command | T3 action | What runs |
| --- | --- | --- |
| `./scripts/dev doctor` | Check dependencies | Linux headers, PTY, compilers, FFmpeg/libx264, Docker/Buildx and a disposable patch check |
| `./scripts/dev test` | Host tests | Python dashboard, locked Rust/Slint, C protocol suite, live MTP over PTYs |
| `./scripts/dev screenshots` | Dashboard screenshots | Software rendering to `local/dev/screenshots/` without X11, Wayland or a GPU |
| `./scripts/dev receiver` | Receiver + HTTP tests | Native-architecture Docker build, Rust receiver tests, isolated HTTP and OEM icon integration |
| **`./scripts/dev all`** | **All local checks** | Host tests, screenshots and receiver in sequence |

T3 actions are manual and relative to the active checkout. Use the worktree
containing these scripts. No action runs automatically on creation or settlement.

## First run

The host loop needs Bash, Linux userspace headers, a C compiler and linker,
GNU Make, Python 3.12+ (or 3.11 with the tarfile data filter), Cargo and Rust.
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
unpacking, and reuses the extracted source. Both Cargo lockfiles are enforced.
Use `JOBS=2 ./scripts/dev all` to reduce memory pressure (default 4).
Run one command at a time per worktree. Allow at least 6 GB of disk space for build caches. A quota-limited tmpfs can fill during the receiver build.

## Isolation and limitations

- C binaries, per-target warning logs, Mbed TLS, the native Cargo target and
  receiver cache are under ignored `local/dev/`. Normal host Cargo registry and
  Docker caches are also used. Preserve unrelated files under `local/`.
- Receiver inputs come from selected source paths, the gitlink at HEAD and
  `patches/catplay.patch`. The script archives that commit, applies the patch in
  a temporary directory and removes it on exit. Edits inside the CatPlay working
  tree are intentionally excluded. The image build receives only the Dockerfile.
- Cargo fetch runs before the isolated build. Compile and test run with frozen
  dependencies, a read-only source mount, the invoking UID/GID, no capabilities,
  no external network and no published ports. HTTP requests stay on container
  loopback. Upstream C and CatPlay warnings remain visible in compiler logs.
- These checks build host binaries. They do not build the Pi ARM64 release,
  kernel module or Buildroot image, sign an update, exercise a real USB device,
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

Tarmac uses its own development version and defaults to `Tarmac` for the
Bluetooth display name. Saved names still take precedence. The hotspot SSID,
USB and MTP descriptors, local paths, service names and build variables retain
their CarFluxoid identifiers for compatibility. The older installation notes,
Makefile and hardware scripts describe upstream release procedures. They are
outside the Tarmac development loop.

## Verification on Fedora x86_64

A local clone with no bench files passed the host suite and screenshot command
before submodule initialization. The full dependency check diagnosed the missing
gitlink checkout. After local initialization at the pin, the full suite passed
and Git reported a clean tree. Use disk-backed storage. A trial on Fedora's
quota-limited temporary filesystem ran out of space during the receiver build.

The current suite runs eight Python tests, eight Rust dashboard tests, nine C
programs, two live MTP integrations, 23 Rust receiver tests and HTTP settings
and OEM icon checks. The screenshot command generates 15 PNGs, including the
Impreza home and waiting screens, 720p, keyboard, settings and diagnostics.
The Wi-Fi QR in the dry-run preview encodes sample text only.

The projected Slint dashboard and web controls use English. Visual readouts
use US units while sensor packets, stored telemetry, the simulator API and
the labeled acceleration intervals keep their original units. Raw device logs
and the legacy `description_fr` diagnostic field can still contain French.
The receiver also supplies `description_en`. The older Python dashboard is
a separate implementation covered by the original host tests.

See the [Impreza observations and profile](IMPREZA.md) and
[maintenance design](MAINTENANCE.md) for validation boundaries.
