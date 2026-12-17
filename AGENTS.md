# Working on Tarmac

Tarmac runs on Raspberry Pi Linux. Work from the root of the active Linux
checkout. Use [scripts/dev](scripts/dev) for local checks. The
[development guide](docs/DEVELOPMENT.md) covers setup and T3 Code actions.

## Pick checks for the change

| Changed area | Start with |
| --- | --- |
| Projected dashboard (`dashboard-ui/`) or preview server (`scripts/dev-preview.py`) | `python3 tests/dashboard_preview.py` for Slint interactions, `./scripts/dev screenshots` for layout |
| Car picker, radio catalog or display geometry (`tooling/`) | `node --test tests/dashboard_displays.mjs` (Node 18+). For margins and touch mapping also run the Slint test above. |
| Host Python, Rust or C code, bridge protocols | `./scripts/dev test` |
| Receiver or phone settings (`bridge-aa/carplay-rx/`) | `./scripts/dev receiver` |
| Supervisor or update registry | `./scripts/dev updates` for unit tests, `./scripts/dev rehearsal` for the install and recovery flow |

Preview, host tests and screenshots work without Docker or CatPlay.
The [focused tests](docs/DEVELOPMENT.md#focused-dashboard-tests) exercise
the renderer and display logic. They don't click through the HTML toolbar.
For receiver, rehearsal or `./scripts/dev all`, follow
[First run](docs/DEVELOPMENT.md#first-run). The receiver tests apply
`patches/catplay.patch` to the pinned commit in a temporary directory.
Edits inside `catplay/` won't be tested.

## Testing in T3 Code

- When asked to test in the browser, use T3 Code's shared **Browser**
  panel. The Device panel targets mobile apps. Run **Dashboard preview**
  or use `./scripts/dev preview` and open the URL it prints.
- Each server has one active session. For an independent check use
  `PORT=0 ./scripts/dev preview` to avoid resetting someone else's tab.
- Follow the [browser smoke test](docs/DEVELOPMENT.md#browser-smoke-test).
  Use the toolbar's labeled controls for the picker and resolution. Slint
  draws the whole dashboard on one canvas. Inspect the rendered view to
  target taps and check the result. Recheck positions after resizing.
- Report which commands passed, what you tried interactively and any gaps.
  Keep simulated results separate from [parked tests](docs/IMPREZA.md#parked-test).
  Pairing, USB, audio and physical touch calibration require hardware.

Use `local/dev/` for scratch files. Other files under `local/` may
contain credentials, device backups or logs. Leave them out of test fixtures
and reports.
