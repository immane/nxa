# Task 26M — final beta artifacts, acceptance and release record

**Status (pre-publication):** M0–M4 complete for the `v0.7.0-beta.0` beta/prerelease
on 2027-01-02; **M5 independent review, M6 publication and M7 final audit pending**.
Final artifacts are the 22 files produced by the release workflow's build-only
run (`53272720901`, attempt 2) from clean source commit
`e0558d6a9f2fa04aa7be443dc423bdf3448c3183`. No stable `0.7.0` release is planned
in Task 26. The `0.7` beta uses ad-hoc macOS signing; Developer ID signing and
notarization remain deferred to a future stable release. Capability,
compatibility, ownership, migration, distribution, Container and Windows
boundary details are recorded in
[26m-capability-matrix.md](26m-capability-matrix.md); historical prerequisites
and local implementation notes are in
[26m-prerequisites.md](26m-prerequisites.md).

## Freeze and build provenance

- Version/tag: workspace `0.7.0-beta.0`, Python SDK `0.7.0b0`, intended tag
  `v0.7.0-beta.0` (annotated tag, prerelease). No stable promotion.
- Source revision for all 22 artifacts:
  `e0558d6a9f2fa04aa7be443dc423bdf3448c3183` on
  `fix/website-manual-provider-setup`; clean checkout with empty tracked diff
  and no untracked files in every manifest.
- Workflow: [`.github/workflows/release.yml`](../../../.github/workflows/release.yml)
  `workflow_dispatch` build-only run
  [`53272720901`](https://github.com/immane/nxa/actions/runs/53272720901)
  (attempt 2), with `Publish release` skipped and no tag pushed. Attempt 1
  built Linux, Windows and WebVM successfully but the `macos-15` job was
  cancelled after approximately 15 minutes in queue before starting; `failed`
  rerun (`attempt 2`) completed all five jobs successfully:
  `macos-arm64`, `linux-x86_64`, `windows-x64`, `WebVM i686 musl`,
  `linux-sandbox`. Exact artifacts were downloaded from attempt 2; no artifact
  was rebuilt between download, acceptance and publication.
- Toolchains/runners recorded by the run:
  - macOS: `macos-15-arm64` image `20261215.0602`, `rustc 1.101.0
    (4fe83d837 2026-12-22)`, Python 3.12, esbuild 0.28.2, ad-hoc signing.
  - Linux: `ubuntu-24.04`, `rustc 1.101.0 (4fe83d837 2026-12-22)`, Python 3.12,
    esbuild 0.28.2, profile `release-linux-package`.
  - Windows: `windows-2025`, `rustc 1.101.0 (4fe83d837 2026-12-22)`, Python
    3.12, MSVC/CMake from the runner image, WebView2 SDK `1.0.4314.35`,
    profile `release-package`, static CRT.
  - WebVM: `ubuntu-24.04`, `rustc 1.101.0 (4fe83d837 2026-12-22)`, target
    `i686-unknown-linux-musl`, profile `release-linux-package`, esbuild
    `0.28.2`.
  - Linux sandbox verification: `ubuntu-26.04` hosted runner, stock
    `bubblewrap 0.11.1-1ubuntu0.3`.
- Local macOS replacement build was also prepared from clean `e0558d6a` during
  the attempt-1 queue delay (rustc 1.99.0, local Swift/SDK); it was **not**
  used for publication because attempt 2 produced the complete CI artifact set.
  Its acceptance log is retained locally as a cross-check only.
- CI logs are local under `dist/26m-final/logs/ci-*.log`; the exact downloaded
  bytes are under `dist/26m-final/run-53272720901-final/raw/` and the 22-file
  staging directory is `dist/26m-final/release-assets/` (ignored by Git).
- Post-build commits in this record change documentation and evidence only.
  Product Rust source changed in 0 files between the accepted 26L candidate
  `64a35c3f` and `e0558d6a`; the packaging/script delta is limited to the 26M
  files listed in [26m-prerequisites.md](26m-prerequisites.md#m2--implementation-changes)
  and rechecked by `scripts/test-release.py`.

## Final artifact manifest

All 22 files (11 assets + 11 `.sha256` sidecars) were downloaded from attempt
2 and every sidecar verified. Archive and enclosed payload digests are
distinct. Signing: macOS payloads/DMG are ad-hoc signed; Linux/WebVM are
unsigned; Windows beta packages are unsigned with static CRT.

| Asset | Features / contents | Bytes | SHA-256 | Enclosed payload (bytes / SHA-256) |
| --- | --- | ---: | --- | --- |
| `nxa-0.7.0-beta.0-aarch64-apple-darwin.dmg` | Full macOS; `tui,web,app,session-tasks-internal`; AppKit/WebKit launcher; ad-hoc signed; strict gate **1,436,998 < 1,474,560** (37,562 B headroom) | 1,436,998 | `010262a5b8878651abe0097c7e3ced60428957302f85e2fd7cc2792301a798d5` | `Contents/Resources/nxa`: 4,557,568 / `135bd1ea66efc70f0d22fbec57c6abff2aa8c7d23a5e594a569c11aaa952bc5e` |
| `nxa-0.7.0-beta.0-aarch64-apple-darwin-server-web-tui.tar.gz` | macOS server+web+tui; `tui,web,session-tasks-internal`; Homebrew `nxa`; ad-hoc signed | 2,696,694 | `ef162b532584d89d1b4c745cb99148ccf13f56ef9c9866d01af99744358fe857` | `libexec/nxa/nxa`: 5,689,808 / `9e684b4815f837b7f16ae8a3fbdbbc66700b33b02fc9dfb621ea01a1c76437c9` |
| `nxa-0.7.0-beta.0-aarch64-apple-darwin-minimal.tar.gz` | macOS minimal; `session-tasks-internal`; Homebrew `nxa-runtime`; ad-hoc signed | 2,081,781 | `9ef1343547dda4f884f9f207513eaca9749592b8ab9229fc0f5d3b83da1ce6e6` | `libexec/nxa/nxa`: 4,259,072 / `2d5716fdcd28f4b077e08bf913539bea79298ce4d7a5244320d635effbfcb2c0` |
| `nxa-0.7.0-beta.0-x86_64-unknown-linux-gnu-server-web-tui.tar.gz` | Linux server+web+tui; `tui,web,session-tasks-internal` | 2,594,079 | `4a947bd39fb8945b0cc5c2861bd711024bfab39555d7f1b11c67149fecbd22e4` | `libexec/nxa/nxa`: 5,753,352 / `d24f7f4e3509075c38bc4553394e980537573214b30925446872966136f32ac4` |
| `nxa-0.7.0-beta.0-x86_64-unknown-linux-gnu-minimal.tar.gz` | Linux minimal; `session-tasks-internal` | 2,000,209 | `aa8ed3557530750c2aaaf630c803a3b550dab2e3f8d3c9b42ffd92b656a3740c` | `libexec/nxa/nxa`: 4,222,176 / `288a8fe4dfb4fd2cbb47282c1a7bb670e0c417576f5d99b5f04e79ea781d1976` |
| `nxa-0.7.0-beta.0-x86_64-pc-windows-msvc.zip` | Windows Full desktop/portable; `windows-beta`; static CRT; WebView2 SDK `1.0.4314.35` | 2,908,923 | `18a7777fa49184d31cb0629226b3301305ec37ef78881eb5a580521b9d7c31d0` | `nxa-cli.exe`: 7,155,712 / `ecbff3e990c1cca3410a4d32ed86189e72c73be6227c4d6706762cc9c9af896a`; launcher `nxa.exe`: 374,272 / `ada3b22cacbecdb20cb2309d178289b12fcf969ebde56c43d55cbc327f2e5a40` |
| `nxa-0.7.0-beta.0-x86_64-pc-windows-msvc-minimal.tar.gz` | Windows minimal; `session-tasks-internal`; static CRT | 1,850,990 | `bbdb15a2080549fce2d64beb9429b19a3a6613f3a014db611c1af611fd3ab827` | `nxa-cli.exe`: 4,735,488 / `7be0402e24a7e24f43171e68c60d70d0cb6137d27c74a0b8be92b2c513972838` |
| `nxa-i686-linux-musl` | unchanged WebVM i686 static musl; ELF 32-bit Intel 80386 | 5,290,844 | `e0e246fbcf885547e21b5c569162c4ec5031613dd2176258431858eff4c227aa` | same payload |
| `nxa-darwin-arm64.tgz` | legacy fixed-name server+web+tui install bundle | 2,700,142 | `df7679fa86d3d908660012fe74593452e7095ebe9fcb5b29faad4541aa4771c5` | includes server-web-tui payload above |
| `nxa-linux-x64.tgz` | legacy fixed-name server+web+tui install bundle | 2,605,345 | `b323e634c37aeaa04092f3a1fbb4055924ff8778fc13ff4a782d6571d2304096` | includes server-web-tui payload above |
| `nxa-windows-x64.exe` | legacy fixed-name Windows Full CLI | 7,155,712 | `ecbff3e990c1cca3410a4d32ed86189e72c73be6227c4d6706762cc9c9af896a` | identical to Full ZIP `nxa-cli.exe` |

The macOS DMG's mounted `Contents/Resources/nxa` hash matches the pinned
`135bd1ea…` above; `Info.plist` `CFBundleShortVersionString` is `0.7.0` and
the multicall reports `nxa 0.7.0-beta.0`. Windows fixed-name executable equals
the ZIP `nxa-cli.exe`; the minimal archive contains only `LICENSE`,
`manifest.json` and `nxa-cli.exe`. All manifests record `source_dirty: false`,
`source_commit: e0558d6a…`, version `0.7.0-beta.0`, variant/features and
platform relevant fields.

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

- Native `windows-2025` CI job built the Full ZIP and minimal `.tar.gz` from
  clean `e0558d6a` (static CRT, WebView2 SDK `1.0.4314.35`) and verified:
  `check-windows-package.py` (manifest, checksum, file hashes, PE subsystems,
  CLI version `0.7.0-beta.0`), `check-release-cli.py` on Full/minimal (no
  simulation markers, configuration, one-shot/Headless/TUI dispatch or
  disabled refusal), and `check-windows-sessions.py` on Full (revision-6
  listing, inspection, deletion preview, stale token, TUI source-policy
  refusal, restart continuation, legacy refusal). Log lines are recorded in
  `dist/26m-final/logs/ci-windows-x64.log`.
- Host-side verification on the downloaded bytes checked sidecars, ZIP
  structure/manifest/version/source revision/`windows-beta` features, all
  file hashes, PE headers, minimal archive manifest/hashes, and confirmed
  `nxa-windows-x64.exe` is byte-identical to ZIP `nxa-cli.exe`.
- Windows interactive desktop/WebView2/tray, real MXC download/use and native
  PowerShell/Git existing-file run-and-repair acceptance remain unverified for
  this beta; frozen `windows-beta` limits and the [Task 26W](../26w-windows-platform-parity.md)
  follow-up sequence apply. 26L native Cargo evidence and 26M prerequisites
  Windows runtime probes remain the platform-test reference.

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
  **no offenses**. Tap `immane/homebrew-tap` (`immane/tap`) formula push and
  actual `brew install immane/tap/nxa` / `nxa-runtime` verification are M6
  post-publication steps because their URLs require published release assets.

## Review and publication status

- **M5 independent review:** pending before publication.
- **M6 publication:** pending explicit authorization; planned as annotated tag
  `v0.7.0-beta.0` and prerelease with these 22 exact reviewed bytes, then
  downloaded-hash verification.
- **M7 final audit and cleanup:** pending.
