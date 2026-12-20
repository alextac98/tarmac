# Publishing a signed Tarmac application

For first-time installs, see [Factory SD releases](#factory-sd-releases).

The Pi uses a native supervisor to read one public OCI artifact from
`ghcr.io/alextac98/tarmac-app:stable`. Docker builds the application in CI.
No Docker daemon or personal GitHub token is needed on the Pi. The supervisor,
kernel, USB module, startup scripts, base assets and release public key stay in
the OS slot. Ship changes to these in a [signed OS release](OS_UPDATES.md).

For an unmerged PR, use the [development build procedure](DEVELOPMENT_UPDATES.md#build-a-candidate).
It has a separate signing key, package and build code. It consumes no
stable release number and never promotes a tag.

## One-time setup

1. Review [dependency provenance](DEVELOPMENT.md#provenance), including
   CatPlay, and arrange corresponding source and license notices for the
   exact release. GitHub Actions artifacts in a public repo can be downloaded
   by other people. Both release steps therefore ask for confirmation. Use
   the local rehearsal below until distribution rights are clear.
2. Generate an Ed25519 key on a trusted offline machine. Keep the private
   key and its backup outside the checkout, build contexts, CI and device.

   ```sh
   umask 077
   openssl genpkey -algorithm ED25519 -aes-256-cbc -out tarmac-release.key
   openssl pkey -in tarmac-release.key -pubout -out release.pub
   ```

3. Transfer only `release.pub` to the image builder. Install it in
   `local/raspberrypi/release.pub` before `make os`. Write the factory app's
   release sequence as a decimal integer in
   `local/raspberrypi/release.sequence`. Zero is reserved for an unreleased
   development image. Without this key, app updates are disabled.
   Keep the same public key for all releases for that image. Replacing a key
   requires a trusted OS update or a new card.
4. Configure the GitHub Actions environment `tarmac-release` with variable
   `TARMAC_RELEASE_PUBLIC_KEY` containing the entire PEM public key. Restrict
   publishing to reviewed release tags and configure approval as appropriate.
   The publish job uses the workflow token with package write permission.
   The private key is never an Actions secret or workflow input.
5. Build the small maintainer tool from trusted sources using Rust, Cargo,
   pkg-config and OpenSSL development headers. Transfer the binary, its
   runtime dependencies and [the signing script](../scripts/sign-release.sh)
   to the offline signing machine. Put `tarmac-release` on its PATH. Use
   OpenSSL 3 for signing.

   ```sh
   cargo build --locked --release --manifest-path update-registry/Cargo.toml --bin tarmac-release
   export PATH="$PWD/update-registry/target/release:$PATH"
   ```

## Release process

1. Choose a stable `X.Y.Z` in [VERSION](../VERSION) and a positive integer
   sequence. Both must increase. Test the reviewed commit and tag it
   `tarmac-vX.Y.Z`. Run the [application release workflow](../.github/workflows/release.yml)
   manually **at that tag**, with step `prepare` and the chosen sequence.
   This builds the ARM64 applications and runs `make test` in the ARM64
   build container. Record the run ID and download the unsigned artifact. It contains
   `aa-phone`, `catplay-aa-rx`, `tarmac-settings`, `tarmac-dashboard` and
   `tarmac-app.json`. No release runs on ordinary pushes or tag creation.
2. Check the tag, build provenance, payload and base-image compatibility.
   Test against the ARM64 image, including a failed trial, before signing.
   Transfer only the five files into a fresh directory on the offline machine.
   Run the trusted script there with the expected version and sequence.
   The example values are illustrative.

   ```sh
   ./sign-release.sh candidate 0.1.1 2 /offline/tarmac-release.key
   ```

   It recomputes the manifest, checks ARM64 ELF headers, signs the exact
   manifest bytes, verifies the result, writes `tarmac-app.json.sig`, and
   prints a single base64 signature to stdout. The manifest digest goes to
   stderr. OpenSSL may ask for the passphrase twice, once to sign and once
   to derive the verification key. Return only the base64 signature to the
   online machine.
3. Run the workflow again **at the same tag** with step `publish`, the same
   sequence, the original prepare run ID and that signature. The job downloads
   the original artifact, authenticates all files, publishes a candidate
   with ORAS and pulls its exact OCI digest anonymously using the same
   library as the Pi. It verifies all files again and compares the release
   with the existing stable channel before tagging the version and updating
   `stable`. GitHub Releases may carry notes but do not control the updater.
4. A new GHCR package may start private even in a public repository. If the
   anonymous pull is refused, review and make the package public, then rerun
   the publish job. No stable tag moves on a failed anonymous verification.
   A failed candidate can remain in the registry. Never give the Pi a private
   registry credential.
5. Verify check-only and installation on an isolated Pi. For a bad release,
   publish a corrected build with a higher version and sequence. A device
   rejects a downgrade even when an older build has a valid signature.

## Local rehearsal without publishing

Use a fresh output directory. On the build host, after `make build`, run
the following commands with the maintainer tool on PATH. Use an isolated
test key for rehearsal. Keep the private release key offline.

```sh
tarmac-release prepare local/raspberrypi local/candidate 0.1.1 2
./scripts/sign-release.sh local/candidate 0.1.1 2 /path/to/test.key
tarmac-release verify /path/to/test.pub local/candidate 0.1.1 2
cargo test --locked --manifest-path update-registry/Cargo.toml
```

The packager reads only the four named files. Use binaries actually built
for the version in the command. The packager cannot establish build provenance
from ELF headers. The tests generate disposable signing keys and simulate
registry responses, unsafe redirects, altered metadata, interrupted downloads,
wrong targets, stale sequences and disk exhaustion without a network.

## Device contract

- OCI image manifest v1 with artifact type `application/vnd.tarmac.app.v1`.
  Each of the six files is a layer named by its
  `org.opencontainers.image.title` annotation. Use `application/json` for
  the signed manifest and `application/octet-stream` for all other layers.
  The application signature is a raw 64-byte Ed25519 signature.
- The [schema and verifier](../update-registry/src/lib.rs) bind product,
  platform, stable channel, base ABI, version, sequence and the ordered
  filenames, sizes and SHA-256 hashes. The supervisor pins the hash of the
  exact signed manifest. Limits are 16 KiB for that manifest, 32 MiB per
  executable, 64 MiB for the app and a 16 MiB free-space reserve.
- [Registry checks](../update-registry/src/oci.rs) resolve the tag once,
  verify the returned OCI digest, then use only content-addressed blobs.
  [HTTPS downloads](../update-registry/src/transport.rs) run under a separate
  unprivileged UID on the device, with CA validation, a fixed registry and
  CDN allowlist, no token on redirects, and a shared 90-second client deadline.
  On the Pi the supervisor enforces an earlier 85-second cutoff that includes
  joining Wi-Fi, leaving time for hotspot recovery.
  Only the supervisor writes staging files. It authenticates the bytes on
  disk before granting execute permission. No downloaded installer is run.

## Factory SD releases

[Install from a release](SD_CARDS.md) describes the owner workflow.
[The SD workflow](../.github/workflows/sd-release.yml) builds fresh
cards independently of GHCR promotion. A fresh image includes the
application version and OS version from the same stable `VERSION`.
Choose a new tag and check for version conflicts with prior OS releases.

1. Before dispatch, review the exact release commit, submodules, patches,
   firmware, binary blobs, [CatPlay licensing](DEVELOPMENT.md#provenance),
   redistribution rights, license notices and corresponding source.
   Arrange access to the required sources for that build. A draft release
   does **not** make Actions artifacts private. Use local rehearsal until
   these checks are complete.
2. Decide which updates this factory image will trust. Set only the
   corresponding **public repository variables** below. The image jobs
   run with read-only access outside the publishing environment. Leaving
   a key unset disables that channel. Never upload projection credentials
   or signing private keys. Keep the Radxa OS channel disabled until
   [hardware acceptance](OS_UPDATES.md#bench-acceptance).

   | Repository variable | Contents |
   | --- | --- |
   | `TARMAC_PI_OS_CA` | One PEM X.509 trust anchor for Pi OS updates |
   | `TARMAC_RADXA_OS_CA` | One PEM X.509 trust anchor for Radxa OS updates |
   | `TARMAC_PI_APP_PUBLIC_KEY` | The same Ed25519 PEM public key as the app release environment |

3. Set up approval and tag restrictions for the `tarmac-release` environment.
   Manually run **Tarmac SD images** on the reviewed `tarmac-vX.Y.Z` tag.
   Confirm the redistribution review. Supply the matching positive
   `app_sequence` only if the Pi app public key is configured. The ARM64
   job compiles and tests the applications once. Linux jobs build both
   boards via `make os-base`, check the boot allowlist, both SquashFS slots
   and empty data partition, then stage only the named factory archives
   and hashes. No owner setup software is included.
4. Approve draft creation after inspecting the run. Only this job has
   repository write access. It checks the tag commit and creates a **new
   draft** with two board-specific `.img.xz` files and `SHA256SUMS`.
   Check the recorded source revision, selected update keys, version
   and sequence. Add notices, corresponding source links, hardware results,
   known limitations and enabled update channels to the notes. Test
   the downloaded images on spare cards before publishing manually.
   Never reuse a released version. Publishing these files leaves both
   signed update channels unchanged.

### Local SD rehearsal

After `make build` and `make os-image`, run these commands in a Linux
checkout with mtools, squashfs-tools and e2fsprogs. The output is local
and the commands never access a card.

```sh
mkdir -p local/dev
stage=$(mktemp -d local/dev/cards.XXXXXXXX)
for board in rpi02w radxa-zero3w; do
  make os-base BOARD="$board" &&
  python3 scripts/package_sd.py "$board" "$stage/$board" &&
  cp "$stage/$board/"*.img.xz "$stage/" || exit 1
done
cat "$stage"/*/*.sums > "$stage/SHA256SUMS"
(cd "$stage" && sha256sum --check --strict --ignore-missing SHA256SUMS)
```

For the first-boot test, leave the boot volume untouched. Verify the
hotspot and HTTPS, record the generated password privately and delete
`TARMAC-WIFI.txt`. Confirm the same password works on a second boot and
the note stays deleted. Import a replacement `wifi-pass.txt` and confirm
the HTTPS identity and owner access are unchanged.
