# Tarmac

Tarmac is a Raspberry Pi dashboard and wireless CarPlay bridge for cars with
a wired Android Auto port. A Pi Zero 2 W connects to the factory display over
USB and hosts the phone connection over Bluetooth and Wi-Fi.

This fork of [CarFluxoid OS v1.4.3](https://github.com/aymene69/CarFluxoid/tree/9bab5c3df993d38d2e7b815db963b9ebb29cc47e)
targets the US 2024 Subaru Impreza RS with the 11.6-inch portrait display.

![Tarmac home screen with CarPlay, vehicle data and trip controls](docs/dashboard.png)

*Headless 800 × 480 preview with sample data. The car applies its own display margins.*

## Development status

- **Dashboard** — English controls and US units, with a responsive layout for
  narrow viewports. Tests render at 800 × 480, 1280 × 720 and 1920 × 1080,
  switch sizes, and check touch coordinates against the visible screen.
- **Subaru discovery** — An [opt-in profile](profiles/subaru-impreza-rs/)
  enables MTP discovery and sets the 480p fallback. The driver accepts an
  empty optional accessory URI while keeping the other length checks.
- **Vehicle testing** — Video and basic taps worked in an earlier parked,
  RAM-only test on the upstream base. Cold boot, phone pairing and the new
  Tarmac build still need vehicle validation. See the [test notes](docs/IMPREZA.md).

This is a development source tree. There is no Tarmac device release yet.
The inherited web admin service listens on all interfaces, and the update
path lacks independent signature verification and proven rollback. Keep it
off trusted networks. See the [parked maintenance design](docs/MAINTENANCE.md).

## Try it on Linux

Start with the [development guide](docs/DEVELOPMENT.md) for the Rust, C,
Python, FFmpeg and Docker prerequisites. The tests need no Pi, car, SD card
or Apple credentials.

```sh
git clone https://github.com/alextac98/tarmac.git
cd tarmac
git submodule update --init -- catplay
./scripts/dev doctor
./scripts/dev all
```

For a quicker edit loop, use `./scripts/dev test` for host tests or
`./scripts/dev screenshots` to render PNGs under `local/dev/screenshots/`.
Both work without the submodule. The [receiver check](scripts/dev-receiver.sh)
builds a patched copy of CatPlay in an isolated container.

[Architecture](docs/ARCHITECTURE.md) · [Subaru profile](docs/IMPREZA.md) ·
[Development guide](docs/DEVELOPMENT.md) · [Update design](docs/MAINTENANCE.md)

## Credits and licensing

Tarmac builds on [Aymène's CarFluxoid](https://github.com/aymene69/CarFluxoid).
The original Git history and license notices are retained. This project is
independent of the [Tarmac app for Android](https://github.com/Altair571/tarmac).

- The application and bridge use [GPL-3.0-or-later](LICENSE). See also the
  [bridge license](bridge-aa/LICENSE).
- The Linux module and AOA header use [GPL-2.0-only](LICENSES/GPL-2.0-only.txt).
- The standalone development tools [dev](scripts/dev),
  [dev-protocol.py](scripts/dev-protocol.py), [dev-receiver.sh](scripts/dev-receiver.sh)
  and [receiver.Dockerfile](tooling/receiver.Dockerfile) are [MIT licensed](LICENSES/MIT.txt).
  That license covers those four files only.
- [Inter](https://github.com/rsms/inter) is distributed under the
  [SIL Open Font License 1.1](dashboard-ui/ui/fonts/OFL.txt).
  [CatPlay](https://github.com/catplay-labs/catplay) is a separate submodule.
  See the [dependency notes](docs/DEVELOPMENT.md#provenance) before distributing builds.
