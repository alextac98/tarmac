# Test one signed PR build from a phone

Use this for a reviewed change to the four ARM64 applications on a
Raspberry Pi Zero 2 W. The owner can select a specific unmerged build
while parked, test it for the rest of this boot, then return to the exact
stable apps without internet access. There is no branch subscription or
automatic download. **Check only** and **Update apps** always use stable.

## Once per Pi

The maintenance page, verifier and keys live in the read-only OS. Installing
an app alone cannot enable this feature. Back up the device first.

- For a current A/B card with a trusted OS certificate, install a
  [newer signed OS](OS_UPDATES.md) containing this supervisor and the
  development public key. Keep the stable app key and OS certificate.
  Bundle stable apps at or above both the installed version and sequence.
  After the OS trial succeeds, those bundled apps are the new baseline.
- For a legacy card, an image without OS trust or a device without an
  available signed upgrade, follow [enrollment and migration](OS_UPDATES.md#enroll-an-existing-pi)
  on a spare card. Backups exclude app generations and counters. Record the
  stable version and sequence separately and preserve those floors in the image.
- The image builder adds `local/raspberrypi/development.pub` before
  [building the OS](../os/README.md#build-a-trusted-image). Use a dedicated
  Ed25519 public key. The build rejects the stable key in this role.
  Leave the file out for stable-only images. Removing or rotating trust on
  a deployed Pi takes another trusted OS update or image.

The owner needs a trusted browser or the recovery owner code, a verified
device HTTPS certificate and a saved 2.4 GHz maintenance network for downloads.
The Pi needs no GitHub credentials.

## Parked phone test

1. Get the complete build code from the maintainer before joining the Pi.
   Check the PR and full commit with them. A code looks like
   `pr-42-<40 lowercase hex digits>@sha256:<64 lowercase hex digits>`.
   It selects one signed build, even if the PR has moved or been rebuilt.
2. [Enter parked maintenance](REMOTE_UPDATES.md#from-your-phone). End
   projection, disconnect USB data and keep the Pi on reliable external
   power. Join Tarmac and open [Software updates](https://tarmac.local/maintenance).
   Confirm the stable version. Save Wi-Fi if needed.
3. Expand **Test a development build**. Paste the code, compare the displayed
   PR and commit, confirm parking and power, and tap **Test this build**.
   If the section is absent, check the image key, network and recovery status.
   Pasting a URL, tag, short SHA or PR number alone will not work.
4. Wait for the hotspot to return, rejoin promptly and keep the page open
   through the health check. A fresh owner response is required before
   activation and again during the trial. Keep USB data unplugged until
   the operation finishes. Verify **Development**, the PR, all 40 commit
   digits and the stable fallback version. A failed start or health check
   restores stable. You can retry a cancelled trial if rollback finishes
   normally. If recovery stalls, keep power connected and USB data
   unplugged. The watchdog can reboot the Pi to restore stable. A failed
   or interrupted trial, including a lost owner connection during the
   60-second health check or an interrupted rollback, blocks that manifest.
   Request a new signed build from the maintainer. Repackaging the same
   manifest won't help.
5. Test only while parked. Keep the Pi powered if you reconnect USB data
   for projection. A reboot ends the test. When done, end projection,
   unplug USB data and return to maintenance. Confirm parking and power
   again, then choose **Return to stable**. Stay connected until the
   stable version appears. This works even after forgetting maintenance
   Wi-Fi. If a faulty app prevents maintenance admission, reboot safely
   with USB data disconnected. If Tarmac selects stable but can't save the
   change, free space and choose **Retry return to stable**. Verify stable
   before driving.

## Build a candidate

Only sign code you trust with the device. The applications run with their
normal privileges and share settings, pairing and identity data. Install
and rollback only switch executables. They cannot undo writes by an app.
Reject incompatible data migrations, changes requiring a new base ABI or
OS components, and unreviewed PRs. Keep a backup and use an isolated bench
before any vehicle test.

### Prepare the tools and keys

Build the [maintainer CLI](RELEASING.md#one-time-setup) and take the signing
script from a trusted checkout containing this feature. Use OpenSSL 3.
Generate a separate key on a trusted offline signer, in a private directory
outside every checkout. Transfer only the public PEM to the image builder
and online verifier.

```sh
umask 077
openssl genpkey -algorithm ED25519 -aes-256-cbc -out development.key
openssl pkey -in development.key -pubout -out development.pub
```

### Build the reviewed head

Use a fresh disposable Linux builder with ARM64 Docker support. Give PR code
no signing keys, device files, publish token or access to a trusted builder's
Docker cache. Fetch the PR head from the Tarmac repository. Compare it to
the full commit independently reviewed by the signer. The number below
is illustrative. Set `REVIEWED_SHA` to that commit first.

```sh
set -eu
pr=42
git fetch origin "refs/pull/$pr/head"
sha=$(git rev-parse 'FETCH_HEAD^{commit}')
test "$sha" = "$REVIEWED_SHA"
git switch --detach "$sha"
test -z "$(git status --porcelain)"
make image
make build
make test
printf 'pr-%s-%s\n' "$pr" "$sha"
cat VERSION
```

Record the revision, version and build evidence. Transfer only `aa-phone`,
`catplay-aa-rx`, `tarmac-settings` and `tarmac-dashboard` from
`local/raspberrypi/` to a fresh `binaries/` on the trusted packaging host.
Use the trusted CLI from PATH for every step below, including for a PR
that predates this tooling. Set `head` and `version` to the reviewed
`pr-N-FULL_COMMIT` and app version in each environment.

```sh
tarmac-release prepare-dev binaries candidate "$version" "$head"
```

Inspect the five files and confirm provenance and compatibility before
signing. ELF headers alone cannot prove origin. On the offline signer,
use the trusted script and an independently checked version and head.

```sh
./sign-release.sh --development candidate "$version" "$head" /offline/development.key
```

Transfer the resulting raw `candidate/tarmac-app.json.sig` back beside
the original five files. On the packaging host with ORAS 1.5.0 installed,
use a fresh output directory. This step constructs and reads back a local
OCI layout. It prints one build code on stdout and makes no registry writes.

```sh
key=/trusted/public/development.pub
expected=$(tarmac-release verify-dev "$key" candidate "$version" "$head")
code=$(./scripts/package-development.sh "$key" candidate "$version" "$head" output)
printf '%s\n' "$code"
```

### Distribution requires separate approval

The local layout alone is sufficient for packaging checks. A phone install
requires that exact artifact in the public `ghcr.io/alextac98/tarmac-app-dev`
package. Review [redistribution and source obligations](DEVELOPMENT.md#provenance)
and obtain publication approval first. Use a trusted publisher with package
write access, separate from all PR execution. Keep the package public for
anonymous pulls. The existing stable workflow has no development job.

After approval, use the same shell variables and local layout as above.
The tag keeps the artifact available. The Pi fetches only by digest.
Only hand the code to testers after the anonymous readback matches.

```sh
set -eu
digest=${code##*@}
package=ghcr.io/alextac98/tarmac-app-dev
oras cp --from-oci-layout "output/layout@$digest" "$package:$head-${digest#sha256:}"
actual=$(tarmac-release pull-dev "$key" "$code" pulled)
test "$actual" = "$expected"
printf '%s\n' "$code"
```

## Safety and verification

- Stable and development use separate GHCR packages and keys. The device
  pins the OCI envelope digest and checks a signed `development` manifest
  with the requested PR number and full commit, product, board, architecture,
  base ABI and hashes of all four files. Development reserves sequence zero.
  Stable still requires an increasing positive sequence and stable version.
  A successful development build can be deliberately retested by code. There
  is no automatic freshness check against GitHub or per-build revocation.
- The same supervisor lock, parked admission, USB and AP watchdog, bounded
  downloader, staging limits, self-tests, rejoin challenges and health
  checks apply. The slot journal keeps stable committed, previous and
  failed entries intact. A development trial uses the pending field and
  records a successful test separately. An interrupted trial selects stable
  and quarantines the last failed development manifest independently.
  A supervisor restart after success retains the test. A Pi reboot always
  selects the verified stable generation or factory recovery. Other updates
  are blocked during a test. Return rechecks stable before switching.
- Run `./scripts/dev updates` for verification and transaction cases.
  With ORAS on PATH it also tests offline packaging with synthetic ELF
  headers. Run `./scripts/dev rehearsal` for disposable HTTPS, owner
  authorization, mock registry and radio, interrupted trials, offline return,
  stable upgrade and boot. The [phone tests](DEVELOPMENT.md#phone-settings-interactions)
  check the page against simulated status responses.
- On an isolated Pi, follow the [physical checklist](MAINTENANCE.md#physical-validation-checklist).
  Include a known failed trial, reboot during trial, reboot after success,
  offline return, settings and pairing checks, and the next stable update.
  Measure Wi-Fi recovery, free space and startup times before parked USB,
  projection and audio tests. Host checks cannot establish these results.
