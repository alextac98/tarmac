# Raspberry Pi Zero 2 W Target

The Docker build produces native ARM64 applications and the supervisor.
Use [Tarmac OS](../../os/README.md) for signed remote updates. The systemd
units and SSH deployment below are for Raspberry Pi OS development only.

- Full setup instructions: [docs/INSTALL.md](../../docs/INSTALL.md)
- System architecture & IPC layout: [docs/ARCHITECTURE.md](../../docs/ARCHITECTURE.md)
- Projected touchscreen menu details: [dashboard/README.md](dashboard/README.md)

## Quick Commands (from repository root)

```sh
make prepare                       # init catplay submodule & apply patches/catplay.patch
make image                         # build ARM64 Docker image (platforms/raspberrypi/Dockerfile)
make build                         # build five binaries and the Pi OS developer bundle
make test                          # run full Rust, C, HTTP, MTP, and dashboard test suites
make deploy HOST=pi@172.31.0.2
make logs   HOST=pi@172.31.0.2
```

## Installed Systemd Services

| Service | Role |
| :--- | :--- |
| `carfluxoid-aa.service` | Loads `dwc2` + `aa_bulk` (`aoa_protocol=2`) and runs `aa-phone` with `RuntimeDirectoryPreserve=yes` and `RestartSec=0.2` |
| `carfluxoid-dashboard.service` | Renders the projected touchscreen menu and triggers auto-start after a 2 s settle delay |
| `carfluxoid-radio.service` | Runs `catplay-aa-rx` (wireless CarPlay receiver, 4 Tokio workers, iAP2 GPS/NowPlaying hub) |
| `carfluxoid-web.service` | Runs `tarmac-settings` on `127.0.0.1:80` for settings, diagnostics and logs |
| `carfluxoid-car-diag.service` | Persists bounded vehicle diagnostic snapshots to `/var/lib/carfluxoid/car-diag.log` |
