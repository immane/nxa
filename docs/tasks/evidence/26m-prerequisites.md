# Task 26M — Prerequisites and packaging progress

**Status:** Historical prerequisites and local implementation record for Task
26M (2027-01-02). The local verification builds below preceded the final clean
freeze; they are not the published artifacts. The final clean build source is
`e0558d6a`, and the exact 22 release artifacts, acceptance, review and publish
verification are in [26m-release.md](26m-release.md). The `0.7` line remains
beta/prerelease; no stable `0.7.0` release is planned in Task 26.

## M0 — environment and blockers

- Host: macOS 26.3.1 (25D771280a), arm64, Xcode SDK 26.2; `rustc`/`cargo`
  1.99.0, Python 3.13.5, Node 22.23.1, Homebrew 7.0.18, Docker 29.10.1;
  local esbuild 0.28.2 at
  `target/nxa-build/node_modules/@esbuild/darwin-arm64/bin/esbuild`; Swift VFS
  overlay already present at `dist/26low.pRlpuX/swift-fresh-overlay/swiftc`.
- `security find-identity -v -p codesigning` returned **0 valid identities**.
  Per operator policy, Developer ID signing and notarization are prerequisites
  only for a future stable release. The `0.7` line remains beta/prerelease, so
  ad-hoc signing is the signing policy for this beta release and Developer ID
  is not a `0.7` release blocker; stable signing/notarization remain deferred.
- Runtime verification used freshly supplied operator VM access (credentials
  and host address are not stored in the repository); the VM was Ubuntu
  26.04.1 LTS, kernel `7.0.0-56-generic`, x86_64, Python 3.14.4 with no `nxa`
  user and no `bwrap` initially. An ordinary `nxa` user was created and
  source/archive copies were placed under `/home/nxa`. Interactive/MXC
  desktop verification is not available in this environment. Linux build and
  verification results and the historical native Windows 11 prerequisite
  package/runtime results are below; the final `e0558d6a` Windows bytes are
  recorded in [26m-release.md](26m-release.md), and interactive Windows/MXC
  acceptance remains open.
- `kiro-cli` (Claude Opus 5.5 read-only reviewer) and `opencode` are installed;
  the 26M independent review and publish verification are recorded in
  [26m-release.md](26m-release.md).

## M1 — operator matrix recorded

Operator-approved matrix applied to
[Task 26](../26-final-core-boundary-and-freeze.md) and
[testing](../../testing.md):

| Platform | Packages |
| --- | --- |
| macOS arm64 | minimal `.tar.gz` + Homebrew; server+web+tui `.tar.gz` + Homebrew; Full DMG |
| Linux x86_64 | minimal `.tar.gz`; server+web+tui `.tar.gz` |
| Windows x64 | minimal `.tar.gz`; existing Full desktop/portable ZIP |
| i686 WebVM | unchanged |

Only the macOS Full DMG is subject to the strict `< 1,474,560` byte limit.
Minimal and server+web+tui are measured without the floppy gate. Minimal is
`session-tasks-internal` with `--no-default-features`; server+web+tui is
`tui,web,session-tasks-internal`; Full is `tui,web,app,session-tasks-internal`
with Container omitted. Windows Full keeps its existing `windows-beta`
features and packaging. Operator Homebrew metadata (2027-01-02): repository
`immane/homebrew-tap`, tap `immane/tap`, standard formula `nxa`
(server+web+tui) and runtime formula `nxa-runtime` (minimal); both install
executable `nxa` and declare a mutual conflict. The public repository
`immane/homebrew-tap` was created on 2027-01-02 with default branch `main` and
initial README; formula files are not pushed yet because the release tag/assets
are not published.

## M2 — implementation changes

- `scripts/package-release.py`: added `--variant minimal|server-web-tui|full`
  (default `server-web-tui`), variant feature sets, macOS `release-package`
  profile, optional esbuild only for Web builds, macOS code signing through
  `NXA_CODESIGN_IDENTITY` (default ad-hoc, 16 KiB pages) with
  `codesign --verify --strict`, and variant metadata/digest archives.
- `packaging/windows/package.py` and `packaging/windows/build.py`: added
  `create_minimal_archive` and `--variant minimal`; deterministic `.tar.gz`
  containing `nxa-cli.exe`, `LICENSE`, `manifest.json`, static CRT and
  `session-tasks-internal`; existing Full ZIP path unchanged.
- `scripts/check-terminal-package.py`: verifies archive sidecar, manifest,
  allowed file list, per-file sizes/modes/SHA-256, host platform, extraction,
  executable permissions, macOS code signature and optional extraction.
- `scripts/package-homebrew-formula.py`: generates macOS arm64 Homebrew
  formulae from built archives (`nxa-runtime` for minimal, `nxa` for
  server-web+tui; both install `nxa` and declare a mutual conflict); links
  `bin/nxa` to the signed payload under `libexec/nxa` so the config helper
  remains beside the executable.
- `scripts/check-release-cli.py`: added `--variant minimal` disabled-TUI
  handling; server-web-tui/full keep the TUI dispatch checks.
- `extensions/reference-host/variants.py`: optional `--server-web-tui` (+
  expected digest) verification alongside minimal/Full.
- `scripts/package-macos-dmg.sh`: Full DMG signing accepts
  `NXA_CODESIGN_IDENTITY` (default ad-hoc); legacy `core-minimal` DMG remains
  measurement-only, not a release artifact.
- `.github/workflows/release.yml`: builds/verifies Linux minimal and
  server-web-tui, builds/verifies macOS minimal and server-web-tui plus Full
  DMG, builds/verifies Windows minimal and Full, keeps legacy fixed-name
  install assets and i686 unchanged; publish gate expects 22 files.
- Tests extended in `scripts/test-release.py` (44 passing).

## Local verification

Commands run on the dirty worktree:

```sh
python3 -B scripts/test-release.py
# 44 tests passed

python3 -B scripts/check-terminal-package.py ARCHIVE --variant VARIANT --extract-to DIR
python3 -B scripts/check-release-cli.py PATH --variant VARIANT
python3 -B scripts/check-unix-sessions.py PATH
python3 -B extensions/reference-host/variants.py --minimal MIN --server-web-tui REG
ruby -c FORMULA.rb
brew style FORMULA.rb
```

`brew style` on both generated formulae: **no offenses detected**. A manual
Homebrew-like layout (`libexec/nxa` + `bin/nxa` symlink to
`libexec/nxa/nxa`) ran `nxa --version`, Server config validation, minimal
disabled-TUI refusal and server+web+tui `tui --help` successfully. Actual
`brew install` from a tap was not run because no tap repository/release URL is
published.

### macOS beta archives (local, ad-hoc)

| Variant | Features | Archive bytes | Archive SHA-256 | Payload bytes | Payload SHA-256 |
| --- | --- | ---: | --- | ---: | --- |
| minimal | `session-tasks-internal` | 2,094,146 | `2c53a06378cdc70cea17a91737d36e89c36828da96648249ee8eb495117efd4d` | 4,324,816 | `e5e9a517a57a5a51f91560ae727ca8f6863c5e83378317f865a3ab18b453a54a` |
| server-web-tui | `tui,web,session-tasks-internal` | 2,710,006 | `2e4c0d174b10e89bed0bed1ccae6a386e54d6d1db24caa82b3d93564c5db8e27` | 5,771,904 | `ac6840078e4565a5e67d08e662dfb866162c11a35e150a24891f1b0a7681ff45` |

- Profile `release-package`; rustc 1.99.0; `codesign=ad-hoc`; manifests record
  `source_dirty: true` on the worktree.
- Both archives passed `check-terminal-package.py`, extraction to paths with
  spaces, `install.py`, `check-unix-sessions.py`, `check-release-cli.py`
  (`minimal` and `server-web-tui`) and `variants.py` (`minimal` +
  `server-web-tui`).

### macOS beta Full DMG (local, ad-hoc)

- Built with `scripts/package-macos-dmg.sh` using the existing Swift overlay and
  esbuild after the signing-identity change:
  **1,443,238 B**, SHA-256
  `0cca8879cda91541deb17d5ea62855c16bc918be7b8bffb432189bbaa7544b1f`
  (31,322 B below the strict gate); payload `4,557,568 B`, SHA-256
  `e9ae0b257013f8dca4bd3b4cd95f06bb34e79e4f02ee6c646e1a0a0122c9b8d4`;
  `package-variant.txt` records `variant=full`, features
  `tui,web,app,session-tasks-internal`, signing `-`.
- `sh scripts/check-macos-dmg.sh` passed mounted/copied signature, CLI/TUI,
  sessions and Server/Headless core workflow checks.

### Linux Docker beta archives (local `linux/amd64`, no signing)

| Variant | Features | Archive bytes | Archive SHA-256 | Payload bytes | Payload SHA-256 |
| --- | --- | ---: | --- | ---: | --- |
| minimal | `session-tasks-internal` | 2,019,126 | `e646d2a00f28d84fc71581c21c6a2519f5ee6f7ae97f9ebc40d580748f5b077c` | 4,264,912 | `0bb6c02c54b55264531973eb60708a1c21478302e3a8a05c36b847d0b26b734b` |
| server-web-tui | `tui,web,session-tasks-internal` | 2,617,891 | `640ed7a29825423b3a18b8974a79aad5d965ffac8e006d5711e20a30818327cb` | 5,799,168 | `4e2b60f281f7ecf598af9c3d88a01e523cf60de3d7d5bcf61535dda105eef85d` |

- Built inside `rust:1.99-bookworm` (`linux/amd64`) with `cargo --offline`,
  `rustc 1.99.1`, profile `release-linux-package`, esbuild 0.28.2; manifest
  records `source_dirty: true` on the Linux source copy.
- Verified in a second Linux container and on the Ubuntu 26.04 VM as ordinary
  user `nxa` with no `bwrap` initially: `sha256sum --check`, `check-terminal-package.py`
  for both variants, extraction/install to paths with spaces,
  `check-unix-sessions.py`, `check-release-cli.py` for both variants and
  `variants.py` for minimal + server-web-tui passed. `check-linux-unrestricted.py`
  passed on both the server-web-tui and minimal payloads before installing any
  sandbox helper.
- After installing `bubblewrap 0.11.1` on the VM: `scripts/test-release.py`
  passed 44 tests; `scripts/check-development-env.py` passed for both
  server-web-tui and minimal payloads; `linux_release_tasks.py` passed
  (`Linux task negotiation, collection, output and close cleanup: PASS`);
  `core_workflow.py --multicall` passed Server and Headless workflows;
  `check-linux-unrestricted.py` passed again after bwrap installation.
- Logs: local `dist/26m-linux-vm/` (ignored): `no-bwrap-packages.log`,
  `bwrap-suite.log`, `bwrap-suite2.log`.

### Windows x64 beta packages (clean `36ecd429`, native Windows 11)

Built sequentially from the clean `36ecd42907b206f669d62720605c45785e77f093`
checkout with `python -B packaging/windows/build.py` using the pinned
`release-package` profile, static CRT and pinned WebView2 build SDK
`1.0.4314.35` fetched through `--fetch-build-sdk`. Environment: Windows 11 Pro
10.0.26300 x64 (`AMD64`), Rust/Cargo 1.101.0, MSVC product 18.3.2, CMake 4.5.1,
Python 3.14.3. Logs are local under `dist/26m-windows/logs/` (ignored).

| Variant | Features | Archive bytes | Archive SHA-256 | Payload bytes | Payload SHA-256 |
| --- | --- | ---: | --- | ---: | --- |
| minimal | `session-tasks-internal` | 1,847,723 | `52ff4903d406449bd5e66dc4b7c1bd007aa6711ffac73df175c47422384aa762` | 4,736,000 | `fadfbe02f3e4b8db537a3437bfcf3ea6f4866f5c475fb364463127a8a27a4730` |
| full | `windows-beta` | 2,903,341 | `51428a1a2e9bd7a84558e386c31ddd29500a8474c596e7093a5556ec94688687` | 7,156,224 | `6f389883e59776d336e8d257ccfab728ce2bf3e480253151db140a08a6ad2de0` |

- Minimal archive `nxa-0.7.0-beta.0-x86_64-pc-windows-msvc-minimal.tar.gz`
  records schema `nxa.release/3`, variant `minimal`, `build_revision` `36ecd429`,
  profile `release-package`, static CRT true and payload `nxa-cli.exe`.
- Full ZIP `nxa-0.7.0-beta.0-x86_64-pc-windows-msvc.zip` records schema
  `nxa.windows-portable/2`, `build_revision` `36ecd429`, CLI features
  `windows-beta`, profile `release-package`, static CRT true and WebView2 SDK
  `1.0.4314.35`; embedded launcher `nxa.exe` is 371,200 B, SHA-256
  `2b71d3abff8b710cba17a5ddf52cf086892109919adba23aad35259af54bbb62`.
- `dist/26m-windows/package/nxa-windows-x64.exe` (release fixed-name alias)
  matches the Full `nxa-cli.exe` payload digest and passed
  `check-release-cli.py`.

Verification on the historical `36ecd429` local Windows packages (not the
final `e0558d6a` release bytes; logs under `dist/26m-windows/logs/`):

- `python -B scripts/check-windows-package.py` on the Full ZIP extracted to
  `nxa 安装 with spaces`: passed (checksum, manifest, file hashes, PE subsystems,
  CLI version `nxa 0.7.0-beta.0`).
- `python -B scripts/check-terminal-package.py` on the minimal archive with
  `--variant minimal --extract-to` under both ASCII-space and non-ASCII
  (`nxa minimal 安装 with spaces`) paths: passed (sidecar, manifest, file list,
  hashes, modes, Windows PE payload and host match).
- `python -B scripts/check-release-cli.py` on the Full CLI, the fixed-name
  alias and the minimal CLI with `--variant minimal`: passed (simulation-marker
  checks, Server config validation, legacy `--tools fake` refusal, one-shot
  refusal, stdio Headless readiness and TUI dispatch/disabled refusal).
- `python -B scripts/check-windows-sessions.py` on the Full CLI: passed
  installed revision-6 listing, inspection, deletion preview, stale-token
  refusal, TUI source-policy refusal, restart continuation and legacy-layout
  refusal.
- A disposable minimal history smoke (copy of `check-windows-sessions.py` with
  the Full TUI source-policy block replaced by the minimal disabled-TUI
  assertion): passed listing, preview, deletion, stale-token refusal, restart
  continuation and legacy refusal; minimal `tui` exits 2 with
  `nxa tui: unavailable in this build`.
- Runtime probe on both variants with isolated profile/store paths: loopback
  Server `/health` 200, unauthenticated `/sessions` 401, authenticated
  `/sessions` 200; Full `/` 200 embedded HTML and startup stderr
  `embedded web client at`; minimal `/` 503
  `web interface is unavailable in this build` and startup stderr
  `web client unavailable in this build`; Full `tui --help` available.
  Server exits 2 and Headless exits 1 with
  `permission mode unavailable on this platform` for explicit Development and
  Unrestricted modes; `server --peer-runtime` and `headless --stdio
  --peer-stdio` exit 2 as unrecognized usage.
- `python -B scripts/check-peer-contract.py` (Windows, offline): PASS — 76
  cases, 5 negotiation, 9 ready checks.
- Windows `scripts/test-release.py` could not run because that script imports
  the Unix-only `pty`/`termios` modules; it is not part of the Windows release
  job. The documented Windows Cargo native matrix was recorded in
  [26l-windows.md](26l-windows.md) at `dd1364d1`; `git diff
  --name-only dd1364d1..36ecd429 -- crates` is empty; the historical
  prerequisite task rebuilt and exercised the `36ecd429` Windows packages
  above (not the final `e0558d6a` release bytes).

## Historical open items (resolved or tracked by the final release record)

- Windows interactive desktop/WebView2/tray and real MXC component acceptance
  remain unrun in this environment; the packed launcher, MXC-free checks and
  package/runtime verification above passed, while the opt-in pinned MXC ZIP
  check and packaged desktop handoff still require the separately delivered
  component and a desktop session. This limitation carries into the 0.7 beta
  release and the [Task 26W](../26w-windows-platform-parity.md) follow-up.
- Final `0.7` beta version/tag freeze, clean rebuild and repeat acceptance are
  now recorded in [26m-release.md](26m-release.md); no stable `0.7.0` release
  is planned in Task 26, and a future stable release still requires Developer
  ID signing and the applicable notarization/stapling policy.
- Homebrew tap: public repository `immane/homebrew-tap` created 2027-01-02
  (`main`, initial README). Formula verification and post-publication push or
  install status are recorded in [26m-release.md](26m-release.md).
- Capability/compatibility/ownership/migration/distribution documentation is
  in [26m-capability-matrix.md](26m-capability-matrix.md), release notes in
  [v0.7.0-beta.0.md](../../releases/v0.7.0-beta.0.md), and final acceptance,
  independent review and publish verification in [26m-release.md](26m-release.md).
