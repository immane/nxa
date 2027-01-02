# Task 26M — final beta artifacts, acceptance and release record

**Status:** M0–M7 complete for the `v0.7.0-beta.0` beta release on 2027-01-02:
`v0.7.0-beta.0` is published as GitHub Latest (release updated
`2027-01-02T10:03:03Z`: `prerelease: false`, previously `true` at publication)
with the exact 22 reviewed bytes, Homebrew formulae are published and
installed/verified, and M5 and M7 independent reviews are **PASS**. README/translation publication updates and
Task 26 closure wording are on post-release docs commits `d91ed71f` and
`c1e8c288`, merged to `main` via closure PR #226 as merge commit
`576d643f179fd0594cabc2d7a50a98f7e68c6ae9`; the temporary orchestration plan
was deleted after final M7 PASS and confirmed absent. Final artifacts are the 22 files from release workflow
build-only run `53272720901`: Linux, Windows and WebVM were built in attempt 1 and carried
forward; macOS and `linux-sandbox` verification ran in attempt 2. All jobs
resolved the branch ref to source commit
`e0558d6a9f2fa04aa7be443dc423bdf3448c3183`. No stable `0.7.0` release is planned
in Task 26. The `0.7` beta uses ad-hoc macOS signing; Developer ID signing and
notarization remain deferred to a future stable release. Capability,
compatibility, ownership, migration, distribution, Container and Windows
boundary details are recorded in
[26m-capability-matrix.md](26m-capability-matrix.md); historical prerequisites
and local implementation notes are in
[26m-prerequisites.md](26m-prerequisites.md).

## Freeze and build provenance

- Version/tag: workspace `0.7.0-beta.0`, Python SDK `0.7.0b0`, annotated tag
  `v0.7.0-beta.0` (GitHub Latest beta release). No stable promotion.
- Source revision for all 22 artifacts:
  `e0558d6a9f2fa04aa7be443dc423bdf3448c3183` on
  `fix/website-manual-provider-setup`, checked out cleanly by every job. The
  Unix terminal archive manifests record `source_dirty: false` and an empty
  tracked diff; Windows manifests record only `build_revision`; assets without
  manifests rely on the CI checkout logs (see manifest provenance below).
- Workflow: [`.github/workflows/release.yml`](../../../.github/workflows/release.yml)
  `workflow_dispatch` build-only run
  [`53272720901`](https://github.com/immane/nxa/actions/runs/53272720901)
  (`Publish release` skipped; no tag pushed). The dispatch checked out branch
  ref `refs/heads/fix/website-manual-provider-setup`; run metadata `head_sha`
  is `e0558d6a…`, and every job's checkout log records
  `git log -1` = `e0558d6a9f2fa04aa7be443dc423bdf3448c3183`. Build-attempt
  attribution:
  - **Attempt 1** (created 08:32:25Z): `linux-x86_64` job `164976947776`
    (08:32:30–08:34:36Z, artifact `18454598903` created 08:34:33Z, expires
    2027-01-09T08:34:31Z) success; `windows-x64` job `164976947881`
    (08:32:30–08:37:18Z, artifact `18455885762` created 08:37:14Z, expires
    2027-01-09T08:37:13Z) success; `WebVM i686 musl` job `164976947888`
    (08:32:30–08:34:25Z, artifact `18454987883` created 08:34:23Z, expires
    2027-01-09T08:34:21Z) success; `macos-arm64` job `164976947601` was
    cancelled at 08:47:29Z after about 15 minutes queued before starting;
    `linux-sandbox` and `Publish release` were skipped.
  - **Attempt 2** (failed-job rerun started 08:48:28Z): `macos-arm64` job
    `164982122847` (08:48:33–08:56:06Z, artifact `18456452930` created
    08:56:01Z, expires 2027-01-09T08:55:59Z) success; `linux-sandbox` job
    `164984548015` (08:56:09–08:56:22Z) success. The successful attempt-1 jobs
    were carried forward without rerunning; for those carried-forward jobs the
    attempt-2 API records preserve the original 08:32 start times and runner
    jobs.
  - The exact downloaded files are under
    `dist/26m-final/run-53272720901-final/raw/`; the 22-file publication
    staging directory is `dist/26m-final/release-assets/` (ignored by Git).
    No artifact was rebuilt after download; these exact bytes were accepted
    for M4 and staged for M6 publication. GitHub Actions artifacts expire on
    the timestamps above, so M6 publishes from the staged copies.
- Toolchains/runners recorded by the run:
  - macOS: `macos-15-arm64` image `20261215.0602`, `rustc 1.101.0
    (4fe83d837 2026-12-22)`, Python 3.12, esbuild 0.28.2, ad-hoc signing.
  - Linux: `ubuntu-24.04`, `rustc 1.101.0 (4fe83d837 2026-12-22)`, Python 3.12,
    esbuild 0.28.2, profile `release-linux-package`.
  - Windows: `windows-2025-vs2026` image `20261213.340`, `rustc 1.101.0
    (4fe83d837 2026-12-22)`, Python 3.12, MSVC/CMake from the runner image,
    WebView2 SDK `1.0.4314.35`, profile `release-package`, static CRT.
  - WebVM: `ubuntu-24.04`, `rustc 1.101.0 (4fe83d837 2026-12-22)`, target
    `i686-unknown-linux-musl`, profile `release-linux-package`, esbuild
    `0.28.2`.
  - Linux sandbox verification: `ubuntu-26.04` hosted runner, stock
    `bubblewrap 0.11.1-1ubuntu0.3`.
- Local macOS replacement build was also prepared from clean `e0558d6a` during
  the attempt-1 queue delay (rustc 1.99.0, local Swift/SDK); it was **not**
  used for publication because attempt 2 produced the complete CI artifact set.
  Its acceptance log is retained locally as a cross-check only.
- CI logs are local under `dist/26m-final/logs/ci-*.log`.
- Post-build commits in this record change documentation and evidence only.
  Product Rust source changed in 0 files between the accepted 26L candidate
  `64a35c3f` and `e0558d6a` (`git diff --name-only 64a35c3f..e0558d6a -- 'crates/**/*.rs'`);
  the packaging/script delta is limited to the 26M files listed in
  [26m-prerequisites.md](26m-prerequisites.md#m2--implementation-changes) and
  rechecked by `scripts/test-release.py`.

## Final artifact manifest

All 22 files (11 assets + 11 `.sha256` sidecars) were downloaded from run
`53272720901` after attempt 2 completed (Linux/Windows/WebVM bytes from
attempt 1, macOS bytes from attempt 2) and every sidecar verified. Archive and
enclosed payload digests are distinct. Signing: macOS payloads/DMG are ad-hoc signed; Linux/WebVM are
unsigned; Windows beta packages are unsigned with static CRT.

| Asset | Features / contents | Bytes | SHA-256 | Enclosed payload (bytes / SHA-256) |
| --- | --- | ---: | --- | --- |
| `nxa-0.7.0-beta.0-aarch64-apple-darwin.dmg` | Full macOS; `tui,web,app,session-tasks-internal`; AppKit/WebKit launcher; ad-hoc signed; strict gate **1,436,998 < 1,474,560** (37,562 B headroom) | 1,436,998 | `010262a5b8878651abe0097c7e3ced60428957302f85e2fd7cc2792301a798d5` | `Contents/Resources/nxa`: 4,508,400 / `135bd1ea66efc70f0d22fbec57c6abff2aa8c7d23a5e594a569c11aaa952bc5e` |
| `nxa-0.7.0-beta.0-aarch64-apple-darwin-server-web-tui.tar.gz` | macOS server+web+tui; `tui,web,session-tasks-internal`; Homebrew `nxa`; ad-hoc signed | 2,696,694 | `ef162b532584d89d1b4c745cb99148ccf13f56ef9c9866d01af99744358fe857` | `libexec/nxa/nxa`: 5,689,808 / `9e684b4815f837b7f16ae8a3fbdbbc66700b33b02fc9dfb621ea01a1c76437c9` |
| `nxa-0.7.0-beta.0-aarch64-apple-darwin-minimal.tar.gz` | macOS minimal; `session-tasks-internal`; Homebrew `nxa-runtime`; ad-hoc signed | 2,081,781 | `9ef1343547dda4f884f9f207513eaca9749592b8ab9229fc0f5d3b83da1ce6e6` | `libexec/nxa/nxa`: 4,259,072 / `2d5716fdcd28f4b077e08bf913539bea79298ce4d7a5244320d635effbfcb2c0` |
| `nxa-0.7.0-beta.0-x86_64-unknown-linux-gnu-server-web-tui.tar.gz` | Linux server+web+tui; `tui,web,session-tasks-internal` | 2,594,079 | `4a947bd39fb8945b0cc5c2861bd711024bfab39555d7f1b11c67149fecbd22e4` | `libexec/nxa/nxa`: 5,753,352 / `d24f7f4e3509075c38bc4553394e980537573214b30925446872966136f32ac4` |
| `nxa-0.7.0-beta.0-x86_64-unknown-linux-gnu-minimal.tar.gz` | Linux minimal; `session-tasks-internal` | 2,000,209 | `aa8ed3557530750c2aaaf630c803a3b550dab2e3f8d3c9b42ffd92b656a3740c` | `libexec/nxa/nxa`: 4,222,176 / `288a8fe4dfb4fd2cbb47282c1a7bb670e0c417576f5d99b5f04e79ea781d1976` |
| `nxa-0.7.0-beta.0-x86_64-pc-windows-msvc.zip` | Windows Full desktop/portable; default `tui,web,app` plus `windows-beta`; static CRT; WebView2 SDK `1.0.4314.35` | 2,908,923 | `18a7777fa49184d31cb0629226b3301305ec37ef78881eb5a580521b9d7c31d0` | `nxa-cli.exe`: 7,155,712 / `ecbff3e990c1cca3410a4d32ed86189e72c73be6227c4d6706762cc9c9af896a`; launcher `nxa.exe`: 374,272 / `ada3b22cacbecdb20cb2309d178289b12fcf969ebde56c43d55cbc327f2e5a40` |
| `nxa-0.7.0-beta.0-x86_64-pc-windows-msvc-minimal.tar.gz` | Windows minimal; `session-tasks-internal`; static CRT | 1,850,990 | `bbdb15a2080549fce2d64beb9429b19a3a6613f3a014db611c1af611fd3ab827` | `nxa-cli.exe`: 4,735,488 / `7be0402e24a7e24f43171e68c60d70d0cb6137d27c74a0b8be92b2c513972838` |
| `nxa-i686-linux-musl` | unchanged WebVM i686 static musl; ELF 32-bit Intel 80386 | 5,290,844 | `e0e246fbcf885547e21b5c569162c4ec5031613dd2176258431858eff4c227aa` | same payload |
| `nxa-darwin-arm64.tgz` | legacy fixed-name server+web+tui install bundle | 2,700,142 | `df7679fa86d3d908660012fe74593452e7095ebe9fcb5b29faad4541aa4771c5` | includes server-web-tui payload above |
| `nxa-linux-x64.tgz` | legacy fixed-name server+web+tui install bundle | 2,605,345 | `b323e634c37aeaa04092f3a1fbb4055924ff8778fc13ff4a782d6571d2304096` | includes server-web-tui payload above |
| `nxa-windows-x64.exe` | legacy fixed-name Windows Full CLI | 7,155,712 | `ecbff3e990c1cca3410a4d32ed86189e72c73be6227c4d6706762cc9c9af896a` | identical to Full ZIP `nxa-cli.exe` |

The macOS DMG's mounted `Contents/Resources/nxa` size/hash matches
4,508,400 bytes / `135bd1ea…`; `Info.plist` `CFBundleShortVersionString` is
`0.7.0` and the multicall reports `nxa 0.7.0-beta.0`. The Full DMG payload is
built by `scripts/package-macos-dmg.sh` with the default `tui,web,app` features
plus explicit `session-tasks-internal` (effective
`tui,web,app,session-tasks-internal`; no `--no-default-features`),
`CARGO_PROFILE_RELEASE_PACKAGE_OPT_LEVEL=z`
and the size-oriented LLVM flags (no machine outliner, compact non-canonical
unwind, no misched, basic regalloc, ext-tsp, inline threshold 5) targeting
macOS 13; this is why the Full payload is smaller than the server-web-tui
payload. Windows fixed-name executable equals the ZIP `nxa-cli.exe`; the
minimal archive contains only `LICENSE`, `manifest.json` and `nxa-cli.exe`.
The four Unix terminal archive manifests record `source_commit: e0558d6a…`,
`source_dirty: false`, empty tracked diff, no untracked files, version
`0.7.0-beta.0`, rustc/profile and features; the Windows ZIP and minimal archive
manifests record `build_revision: e0558d6a…`/version/static CRT/features (the
Windows build refuses dirty trees and has no `source_dirty` field). The DMG,
legacy bundles, fixed-name `.exe` and i686 binary have no embedded manifest;
their provenance rests on the clean CI checkout at `e0558d6a…`, matching
job/artifact logs and verified sidecars. `package-variant.txt` is local to the
DMG build directory and not packaged in the DMG.

## M4 — exact-artifact acceptance

### macOS (exact CI artifacts; local macOS 26.3.1 arm64 validation)

Accepted on the downloaded CI bytes, not on the local fallback build:

- `check-terminal-package.py` on minimal and server-web-tui archives passed
  archive/sidecar/manifest/file/mode checks, extraction to empty directories,
  strict `codesign --verify --strict`, and reported `codesign=ad-hoc`.
- `install.py` installed both terminal archives into paths containing spaces;
  `check-unix-sessions.py` passed on both; `check-release-cli.py` passed for
  `server-web-tui` and `minimal`, including legacy fake-mode rejection and
  disabled-TUI refusal.
- Full DMG: size gate passed (`1,436,998 < 1,474,560`); `hdiutil verify` and
  `scripts/check-macos-dmg.sh` passed mounted/copied strict signatures,
  `/Applications` symlink, CLI/TUI/session readiness, `input_pressure.py`,
  `stage3_parity.py`, and Server + Headless `core_workflow.py`. Separate
  read-only mount confirmed the pinned payload hash, `Info.plist`, and
  AppKit/WebKit/Security launcher links.
- `extensions/reference-host/variants.py` passed all three pinned payloads
  (`--minimal`, `--server-web-tui`, `--full`) and confirmed distinct digests,
  minimal disabled TUI/Web, server-web-tui TUI/embedded Web, and Full
  surfaces; `app = ["web"]` manifest check passed.
- `scripts/check-development-env.py` passed on Full, server-web-tui and
  minimal payloads.
- `core_workflow.py --multicall` passed on server-web-tui and minimal
  installed launchers (Full was covered by `check-macos-dmg.sh` and the host
  matrix); `stage3_parity.py --multicall`, `input_pressure.py --multicall` and
  `plugin_lifecycle.py --multicall` passed on the server-web-tui payload.
- Reference-host `host.py --digest … --failures --transfer`: all **26
  scenarios PASS** on **Full, server-web-tui and minimal** pinned payloads,
  including `unrestricted-env` (C3), strengthened `external-profile`, approval
  faults/revocation, supervisor, multi-agent, plugin v2, independent client
  and transfer.
- `scripts/check-peer.py` passed transport isolation/negotiation/callbacks/
  deadline on all three payloads; `scripts/check-peer-history.py` passed all
  **16 cases** on all three with the payload digest verified before each
  launch.
- Gatekeeper/acquisition boundary: ad-hoc signatures verify strictly and the
  downloaded terminal archives run without quarantine; Gatekeeper does not
  make a browser-downloaded quarantined ad-hoc `.tar.gz` clean. Homebrew and
  `curl`-fetched non-quarantined paths are the supported beta acquisition
  paths; Developer ID signing/notarization remain future-stable prerequisites.
- Not claimed: interactive Finder/App launch, live browser GUI session, or
  minimum-macOS upgrade-path verification (boundaries recorded in
  [26L candidate](26l-candidate.md#boundaries-and-remaining-work)).

### Linux (CI build + hosted sandbox job + independent container acceptance)

- CI `linux-x86_64` built both archives from clean `e0558d6a` with rustc
  1.101.0, verified both with `check-terminal-package.py`, installed each into
  a path with spaces, and passed `check-unix-sessions.py` and
  `check-release-cli.py`.
- CI `linux-sandbox` ran on stock Ubuntu 26.04 with `bubblewrap 0.11.1`,
  passed `scripts/check-linux-sandbox.sh`, all sidecars, installed
  `linux_release_tasks.py` (task negotiation/collection/output/close cleanup)
  and `core_workflow.py` Server + Headless.
- On the same exact downloaded artifacts, an independent Ubuntu 26.04.1
  container hosted on the Ubuntu 24.04.4 x86_64 VM (kernel `7.0.0-38-generic`,
  Python 3.14.4) verified:
  - **No sandbox helpers installed** (`bwrap` absent), ordinary user `nxa`:
    sidecars, both archive extractions/installations to paths with spaces,
    installed history, release CLI, `variants.py` with pinned digests, and
    `scripts/check-linux-unrestricted.py` on both server-web-tui and minimal
    (`Linux Unrestricted VM acceptance: PASS`). This covers outside-project
    file read/write, inherited benign environment, networking without
    approval, cancellation/process-group cleanup, and C3 bearer-variable
    absence in native children.
  - After installing stock Ubuntu 26.04 `bubblewrap 0.11.1` in a disposable
    privileged container (`bwrap` probe PASS): `scripts/check-development-env.py`
    on both variants, `check-linux-unrestricted.py` again on both,
    `core_workflow.py --multicall` on both, `linux_release_tasks.py`,
    `stage3_parity.py --multicall`, `input_pressure.py --multicall`,
    `host.py --digest … --failures --transfer` all **26 scenarios** on both
    server-web-tui and minimal, `check-peer.py` on both, and
    `check-peer-history.py` **16 cases** on both. The supplemental container
    ran the sandbox commands as root because the VM host blocks non-root user
    namespaces and setuid `bwrap` hides the task-harness `/proc` descriptor
    from an unprivileged observer; the hosted Ubuntu 26.04 `linux-sandbox` job
    above supplies the ordinary-runner task/lifecycle evidence.
- Not claimed: live Linux browser GUI or Container backend (not included in
  default packages).

### Windows (native CI verification + host-side structural checks)

- Native `windows-2025-vs2026` CI job built the Full ZIP and minimal `.tar.gz`
  from clean `e0558d6a` (static CRT, WebView2 SDK `1.0.4314.35`; Full uses
  default `tui,web,app` plus `windows-beta`) and verified:
  `check-windows-package.py` (manifest, checksum, file hashes, PE subsystems,
  CLI version `0.7.0-beta.0`), `check-terminal-package.py` on the minimal
  archive (sidecar, manifest, files, modes, PE payload and host match),
  `check-release-cli.py` on Full/minimal (no simulation markers,
  configuration, one-shot/Headless/TUI dispatch or disabled refusal), and
  `check-windows-sessions.py` on Full (revision-6
  listing, inspection, deletion preview, stale token, TUI source-policy
  refusal, restart continuation, legacy refusal). Log lines are recorded in
  `dist/26m-final/logs/ci-windows-x64.log`.
- Host-side verification on the downloaded bytes checked sidecars, ZIP
  structure/manifest/version/source revision/`windows-beta` features, all
  file hashes, PE headers, minimal archive manifest/hashes, and confirmed
  `nxa-windows-x64.exe` is byte-identical to ZIP `nxa-cli.exe`.
- The 26M prerequisite runtime probes (loopback Web 200/503, explicit
  Development/Unrestricted and peer-entry refusals, minimal history smoke) were
  run on the earlier `36ecd429` Windows packages, not on these final `e0558d6a`
  bytes; they are prerequisite-build historical evidence only. Full/minimal
  final Windows acceptance is the native CI package/CLI/session verification
  and host-side structural checks above.
- Windows interactive desktop/WebView2/tray, real MXC download/use and native
  PowerShell/Git existing-file run-and-repair acceptance remain unverified for
  this beta; frozen `windows-beta` limits and the [Task 26W](../26w-windows-platform-parity.md)
  follow-up sequence apply. 26L native Cargo evidence remains the
  platform-test source reference.

### i686 WebVM

- CI `WebVM i686 musl` rebuilt the unchanged single binary from clean
  `e0558d6a` with rustc 1.101.0: `5,290,844 B <= 16,777,216` bound, ELF
  32-bit LSB Intel 80386, statically linked, stripped; sidecar verified.
- `website/scripts/prepare-site.mjs` staged the exact final binary
  (`5,290,844 B`, Brotli `2,087,297 B`) with matching digest
  `e0e246fb…`; website WebVM asset/release tests passed (9 tests). Browser VM
  smoke was not rerun on this final digest; the build command, feature set,
  size bound and checksum path are unchanged from Task 26, and prior WebVM
  browser evidence remains historical.

### Cross-cutting regression and C3 checks

- `python3 -B scripts/test-release.py`: **44 tests passed**.
- Reference-host unit discovery: **19 tests passed**.
- `python3 -B scripts/check-peer-contract.py`: **PASS** (76 cases, 5
  negotiation, 9 ready checks); Windows offline contract check was also
  recorded in [26m-prerequisites.md](26m-prerequisites.md).
- `git diff --check`: passed. Product Rust source delta `64a35c3f..e0558d6a`
  is empty; changed packaging/scripts are covered by the 44 release tests and
  final artifact checks.
- C3 (`unrestricted-env`) passed on macOS Full/server-web-tui/minimal, Linux
  server-web-tui/minimal (host matrix and `check-linux-unrestricted.py`), and
  the final disposition/residual same-user boundary is recorded in
  [26m-capability-matrix.md](26m-capability-matrix.md#7-c3--unrestricted-same-user-bearer-boundary).

## Homebrew metadata and verification

`scripts/package-homebrew-formula.py` generated the published-tag URLs for
`v0.7.0-beta.0` from the final macOS archives:

- `Formula/nxa.rb`: `nxa` (server+web+tui), SHA-256 `ef162b532584d89d1b4c745cb99148ccf13f56ef9c9866d01af99744358fe857`.
- `Formula/nxa-runtime.rb`: `nxa-runtime` (minimal), SHA-256 `9ef1343547dda4f884f9f207513eaca9749592b8ab9229fc0f5d3b83da1ce6e6`.
- Both require macOS arm64, install `libexec/nxa` and link `bin/nxa`, and
  declare a mutual conflict. `ruby -c` and `brew style` reported
  **no offenses**. The tap push and actual `brew install immane/tap/nxa` /
  `nxa-runtime` verification were completed as M6 post-publication steps (see
  M6 publication verification below).

## M6 publication plan and execution record

- **Tag target and main reachability:** merge this branch into `main` through a
  pull request using a **true merge commit** (`--merge`, never squash or
  rebase) after M5 recheck; tag `v0.7.0-beta.0` is an annotated tag on the
  resulting `main` merge commit (exact commit SHA recorded before tagging and
  in the M7 addendum). The tag target is a later documentation/evidence-only
  commit after build source `e0558d6a`; before tagging verify
  `git merge-base --is-ancestor e0558d6a <main-commit>` succeeds,
  `git diff --name-only e0558d6a..<main-commit>` contains only docs/evidence
  files, and `docs/releases/v0.7.0-beta.0.md` is present at `<main-commit>`;
  after pushing the tag re-run the ancestry/diff checks against the tag.
- **Prevent a fresh tag-triggered build:** `.github/workflows/release.yml` runs
  on `push: tags: v*` and would rebuild and publish from its own bytes. Before
  creating the tag, temporarily disable the workflow
  (`gh workflow disable release.yml -R immane/nxa`), create the annotated tag
  at the approved `main` commit and push it explicitly
  (`git tag -a v0.7.0-beta.0 -m "nxa v0.7.0-beta.0" <main-commit> &&
  git push origin refs/tags/v0.7.0-beta.0`), confirm no new `Release` workflow
  run starts, and create the release from the 22 reviewed staged files.
  Re-enable the workflow (`gh workflow enable release.yml -R immane/nxa`)
  immediately after release creation and record both commands and the absence
  of any new Release run.
- **Pre-flight GitHub Latest check:** before tagging, query
  `GET /repos/immane/nxa/releases/latest` and confirm it resolves to
  `v0.6.1-beta` with `prerelease: false` and has the fixed-name
  `nxa-darwin-arm64.tgz`, `nxa-linux-x64.tgz`, `nxa-windows-x64.exe` and
  `nxa-i686-linux-musl` assets plus sidecars. Observed on 2027-01-02:
  `v0.6.1-beta`, `prerelease: false`, `draft: false`, all four fixed-name
  assets and sidecars present. If this changes before release, revise the
  release notes' "Default installer channel" paragraph before tagging.
- **Publication command and notes:** verify the staging directory contains
  exactly 22 files and all sidecars pass; append the same `## SHA-256` fenced
  block of all 11 sidecars in sorted order that `.github/workflows/release.yml`
  generates to a temporary copy of `docs/releases/v0.7.0-beta.0.md`, then run
  from `dist/26m-final/release-assets/`:

  ```sh
  test "$(find . -maxdepth 1 -type f | wc -l)" -eq 22
  gh release create v0.7.0-beta.0 --verify-tag --prerelease \
    --title "nxa v0.7.0-beta.0" --notes-file <release-notes-with-hashes> \
    nxa-0.7.0-beta.0-* nxa-darwin-arm64.tgz* nxa-linux-x64.tgz* \
    nxa-windows-x64.exe* nxa-i686-linux-musl*
  ```

  No `--latest` and no stable `0.7.0` tag/release. The release is a
  prerelease; verify `isPrerelease: true` and no stable `0.7.0` exists.
- **Post-publication verification:** query the release API for tag, prerelease
  flag, URL, and the exact 22 asset names/sizes/digests; download all 22 assets
  into a fresh directory and compare their SHA-256 hashes with the staged
  reviewed copies and sidecars. Verify the GitHub Latest endpoint still
  resolves to `v0.6.1-beta` (non-prerelease), so `scripts/get.sh`/`get.ps1`
  continue installing `v0.6.1-beta` while `v0.7.0-beta.0` is an explicit
  prerelease download; record the observed result. The Vercel deploy hook is
  **not** triggered manually (the publish job is skipped and no hook URL/secret
  is available); any automatic website deployment from the `main` merge/push
  is recorded in M7, and the website release downloader can pick up
  `v0.7.0-beta.0` on its next deployment.
- **Homebrew:** after assets are public, push `Formula/nxa.rb` and
  `Formula/nxa-runtime.rb` to `immane/homebrew-tap` (`main`), run
  `brew install immane/tap/nxa` and `brew install immane/tap/nxa-runtime`
  separately (they conflict), verify version/config/TUI or disabled-TUI tests,
  and uninstall each before recording the results and tap commit.
- **M7 final audit:** Opus reviews the published proof, downloaded hashes,
  Homebrew results, README/status updates and closure wording; resolve findings,
  mark 26M complete, update Task 26 status and delete the temporary plan file
  only after final PASS.

## M6 publication verification (2027-01-02)

- **Main merge and tag:** PR
  [#225](https://github.com/immane/nxa/pull/225) merged the release branch into
  `main` with a true merge commit
  `081b440ca597eb22b404ffd73244e20c0d7da930` (`Merge pull request #225 from
  immane/fix/website-manual-provider-setup`). The merged tree matches branch
  commit `0e6529ab`; `e0558d6a` is an ancestor of `main`; the tag-to-source
  delta from `e0558d6a` is documentation/evidence only. Annotated tag
  `v0.7.0-beta.0` (tag object `09043daa0adacf464e3a8e53b8c1a57bdb234751`)
  points to `081b440c`; `git merge-base --is-ancestor e0558d6a v0.7.0-beta.0`
  passed and the tag diff contained `docs/` only.
- **Guarded workflow:** `release.yml` was disabled manually
  (`state: disabled_manually`) before creating/pushing the tag; no tag-triggered
  `Release` workflow run was created; the workflow was re-enabled after publication
  (`state: active`). The workflow run list after publication contained no
  `v0.7.0-beta.0` or new `Release` run.
- **Publication:** `gh release create v0.7.0-beta.0 --verify-tag --prerelease
  --title "nxa v0.7.0-beta.0" --notes-file <notes-with-SHA-256>` uploaded the
  exact 22 staged files. A first invocation using an unquoted zsh variable
  failed before creating any release (confirmed HTTP 404 for the tag release);
  the retry with explicit glob expansion succeeded. Release ID `507459371`,
  URL <https://github.com/immane/nxa/releases/tag/v0.7.0-beta.0>, published
  `2027-01-02T09:49:17Z`, `target_commitish: main`, `draft: false`,
  22 assets; no stable `0.7.0` release exists. At publication the GitHub
  `prerelease` flag was `true`; the post-publication release-channel update
  below records the subsequent change to GitHub Latest/`prerelease: false`. The
  release body contains the workflow-format `## SHA-256` block with all 11
  asset sidecars.
- **Downloaded-byte verification:** all 22 assets were downloaded from the
  published release into a fresh directory; their SHA-256 hashes match the
  staged reviewed bytes and all 11 sidecars exactly. Release API asset digests
  match the manifest table above.
- **Latest/installer check (at publication):**
  `GET /repos/immane/nxa/releases/latest` immediately after publication still
  resolved to `v0.6.1-beta` (`prerelease: false`, fixed-name assets and
  sidecars present). This was superseded by the post-publication
  release-channel update below, which made `v0.7.0-beta.0` GitHub Latest. The
  Vercel deploy hook was not triggered manually.
- **Homebrew:** tap `immane/homebrew-tap` commit
  `2670fdecf95d04a3a878caf5666c35a263d0e6cf` publishes `Formula/nxa.rb`,
  `Formula/nxa-runtime.rb` and updated README. On macOS 26.3.1 arm64:
  `brew tap immane/tap`, `brew install immane/tap/nxa` and
  `brew test immane/tap/nxa` passed (`nxa 0.7.0-beta.0`, valid config,
  `Usage: nxa tui`); installing `nxa-runtime` while `nxa` was installed failed
  with the expected conflict (exit 1); after uninstalling `nxa`,
  `brew install immane/tap/nxa-runtime` and `brew test immane/tap/nxa-runtime`
  passed (`nxa 0.7.0-beta.0`, valid config, `nxa tui: unavailable in this build`
  exit 2); both formulae were then uninstalled. Logs: local
  `dist/26m-final/logs/homebrew-install.log` and `tap-push.txt`.
- **Automatic deployment and closure:** merging PR #225 on `main` triggered
  GitHub Pages workflow run
  [`53280532570`](https://github.com/immane/nxa/actions/runs/53280532570)
  (`conclusion: success`) which deploys the static `website/`; CodeQL,
  Dependency Graph, CI and Windows port workflows were also triggered. The
  Vercel deploy hook was not triggered manually. M7 final audit result and
  post-release docs merge are recorded below.

## Post-publication release-channel update (observed 2027-01-03)

- The maintained release metadata now reports `v0.7.0-beta.0` as GitHub
  **Latest** with `prerelease: false`, `draft: false`,
  `published_at: 2027-01-02T09:49:17Z`, `updated_at: 2027-01-02T10:03:03Z`,
  `target_commitish: main`, and the same 22 assets. All 22 asset names, sizes
  and SHA-256 digests are identical to the publication manifest above; the
  annotated tag/commit are unchanged. Logs:
  `dist/26m-final/logs/release-metadata-latest.json` and
  `latest-updated-release.json`.
- Default installer behavior was rechecked with a temporary `HOME`: local
  `scripts/get.sh` downloaded
  `https://github.com/immane/nxa/releases/latest/download/nxa-darwin-arm64.tgz`
  and reported `nxa 0.7.0-beta.0`. The default curl/PowerShell installers now
  fetch `v0.7.0-beta.0`; `v0.6.1-beta` remains the previous release and no
  stable `0.7.0` release exists. Log:
  `dist/26m-final/logs/installer-latest-check.log`.
- Documentation and release body were updated to match: README and all nine
  translations, `docs/releases/v0.7.0-beta.0.md`, the GitHub release body
  (notes text only; release flags/assets/tag unchanged; API `updated_at`
  `2027-01-02T17:21:31Z`), Task 26 status/closure and this record now state
  GitHub Latest = `v0.7.0-beta.0` and that the default installers fetch it. The
  historical publication facts above remain recorded as they occurred.

## Independent review (M5)

Static, read-only review by **Claude Opus 5.5** through **Kiro CLI 3.14.0**
(`--model claude-opus-5.5 --effort high --workspace-trust untrusted
--trust-tools=fs_read,grep,glob --no-interactive`) on 2027-01-02; the reviewer
did not run commands/tests or independently hash binaries.

- Initial verdict: **PASS WITH CONDITIONS** with seven required corrections:
  attempt-1/attempt-2 artifact provenance and IDs; manifest-provenance limits;
  explicit guarded publication plan; Gatekeeper/acquisition and conditional
  Homebrew wording; shipped permission-mode security design/C3 text; Task 26
  26M links and 26I joint-review status; separation of historical Windows
  prerequisite probes from final `e0558d6a` bytes and effective Windows Full
  features.
- Corrections applied in commits `969cfd28`, `00e5574a`, and the record update
  containing this section.
- Focused recheck verdict: **PASS**, with no remaining required corrections.
  Optional wording checks were applied (explicit pathspec/crate-delta evidence,
  non-redundant Full feature wording, pre-tag `<main-commit>` checks).
- Logs retained locally as `dist/26m-final/logs/m5-review.md`,
  `m5-recheck.md` and `m5-recheck2.md` (ignored by Git).

## Independent review (M7)

Initial static, read-only audit by **Claude Opus 5.5** through **Kiro CLI
3.14.0** (`--model claude-opus-5.5 --effort high --workspace-trust untrusted
--trust-tools=fs_read,grep,glob --no-interactive`) on 2027-01-02.

- Initial verdict: **PASS WITH CONDITIONS** with four documentation
  corrections before merging the post-release docs commit: record M7 outcome
  and addendum before merge; correct README/translation hero size from 1.38
  MiB to 1.37 MiB; replace Task 27's stale `0.7.0` binary reference; remove
  redundant Full-DMG feature wording.
- Corrections applied in commit `c1e8c288` (child of post-release docs commit
  `d91ed71f`).
- Focused recheck verdict: **PASS** with no remaining required corrections.
- Closure record: post-release docs `d91ed71f`, `c1e8c288` and the M7 record
  commit merged to `main` via PR #226 as merge commit
  `576d643f179fd0594cabc2d7a50a98f7e68c6ae9`; the temporary
  `/Users/lam/.opencode/plan/26m-orchestration.md` was deleted after final PASS
  and confirmed absent (`dist/26m-final/logs/plan-deletion.txt`). Automatic
  website deployment from the `main` merge is the successful GitHub Pages run
  `53280532570` (`dist/26m-final/logs/pages-run.json`).
- Logs: `dist/26m-final/logs/m7-review.md`, `m7-recheck.md` (saved from the
  focused recheck).

## Review and publication status

- **M5 independent review:** **PASS** (initial PASS WITH CONDITIONS resolved by
  focused recheck on 2027-01-02).
- **M6 publication:** complete and verified on 2027-01-02 (exact 22 bytes,
  Homebrew tap/install); the release was subsequently marked GitHub Latest
  with `prerelease: false` while assets/tag stayed identical (see
  post-publication update above).
- **M7 final audit and cleanup:** **PASS** after focused recheck; post-release
  docs closure PR #226 merged to `main` as `576d643f`; temporary plan file
  deleted and confirmed absent.
