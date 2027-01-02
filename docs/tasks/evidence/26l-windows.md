# Task 26L.6 — Windows cross-platform verification

**Status:** Windows verification completed on native Windows 11 x64 at
`dd1364d1b93e178c2515d225025938ec17e1f158` (2027-01-02). All documented
Windows native, CLI, installed-history and portable-package checks passed.
No source changes were made for this verification. Local logs are under
`dist/26l-windows/` (ignored by Git).

## Environment and baseline

- OS: Windows 11 Pro, version 10.0.26300, 64-bit x86_64.
- Toolchain: Rust/Cargo 1.101.0 (stable), MSVC 19.50.35725.0, CMake 4.5.1,
  Python 3.14.3.
- Rust toolchain note: the installed `stable` was 1.94.0 and failed to compile
  `crates/nxa-extensions/src/trusted_models.rs` (`E0658: atomic_try_update`).
  Ran `rustup update stable --no-self-update`, which updated the stable
  toolchain to 1.101.0; no repository files were changed for this.
- Repository baseline: `dd1364d1b93e178c2515d225025938ec17e1f158`, clean
  worktree before the portable package build. The package manifest records this
  exact revision.

## Windows native test matrix

All commands used `--locked --offline --target x86_64-pc-windows-msvc` and ran
sequentially.

| Command | Result |
| --- | --- |
| `cargo test -p nxa-session --lib` | 59 passed, 3 ignored |
| `cargo test -p nxa-session --lib -- append::host::tests::store:: --test-threads=1` | 7 passed |
| `cargo test -p nxa-server --test behavior windows_native::` | 8 passed |
| `cargo test -p nxa-server --features windows-beta --test behavior windows_native::` | 11 passed |
| `cargo test -p nxa-headless --test stdio -- history_` | 4 passed |
| `cargo test -p nxa-tui --test behavior` | 166 passed, 2 ignored |
| `cargo test -p nxa-tui --lib -- restored_saved_session_continues_into_the_shared_store history_default local_skills_report_unsupported_on_windows` | 3 passed |
| `cargo test -p nxa-cli --test behavior` | 11 passed, including ConPTY TUI continuity |
| `cargo test -p nxa-cli --features windows-beta --test behavior -- --test-threads=1` | 11 passed |
| `cargo clippy -p nxa-windows --all-targets -- -D warnings` | passed |
| `cargo test -p nxa-windows --lib` | 98 passed, 6 ignored |
| `cargo test -p nxa-windows --test ntfs -- --test-threads=1 --skip replace::replace_file_preserves_...` (three known DACL skips) | 35 passed, 3 filtered |
| `cargo test -p nxa-windows --features mxc-beta --lib` | 107 passed, 19 ignored |
| `cargo check -p nxa-windows --lib --tests --features mxc-component,mxc-internal` | passed |
| `cargo check -p nxa-server --features windows-beta --lib` | passed |
| `cargo check -p nxa-tools --tests --features windows-exec-beta` | passed |
| `cargo test -p nxa-tools --features windows-exec-beta --test behavior approved_creation_never_overwrites` | 1 passed |
| `cargo test -p nxa-tools --features windows-exec-beta --test behavior runtime_host_write_is_automatic` | 1 passed |
| `cargo test -p nxa-tools --features windows-exec-beta --test behavior workspace_search_is_bounded` | 1 passed |
| `cargo test -p nxa-openai --lib native_tls_transport::tests` | 5 passed |
| `cargo test -p nxa-config --lib windows_store::tests` | 8 passed |

Additional library regressions:

| Command | Result |
| --- | --- |
| `cargo test -p nxa-bootstrap --lib` | 31 passed |
| `cargo test -p nxa-config --lib` | 49 passed |
| `cargo test -p nxa-server --lib` | 55 passed |
| `cargo test -p nxa-tools --lib` | 12 passed |
| `HOME=%USERPROFILE% cargo test -p nxa-runtime --lib` | 390 passed, 1 ignored |

`nxa-runtime --lib` without `HOME` (plain PowerShell) failed 11
development-policy fixtures with `permissions home is unavailable`; setting
`HOME` equal to `USERPROFILE` made all 390 pass. Windows production sessions
do not expose Development policy; this is a test-environment dependency.

### Non-documented full-suite Windows failures

These suites are not part of the documented Windows matrix, but were run and
are recorded here as unresolved platform-fixture failures:

- `nxa-tui --lib` (with `HOME=%USERPROFILE%`): 487 passed, 6 failed, 9 ignored.
  - Four fixtures persist path-based configuration with `nxa_config::save`;
    Windows intentionally exposes only the managed `WindowsConfigStore`, and
    `write_atomic` fails closed on Windows (`terminal_outcome_records...`,
    `stdio_run_models...`, `older_stdio_child_without_config_capability...`,
    `sessions_serialize_recent_updates...`).
  - `stored_credential_beside_a_non_default_config_path_resolves_the_main_adapter`
    expects the Unix path-based credentials sidecar; Windows uses managed
    configuration credentials.
  - `configured_tool_bounds_execute_in_strict_and_development_runtimes` expects
    `host_search` in Development/strict local tools; the Windows non-Beta
    build registers only read/list workspace tools.
- `nxa-headless --test stdio` (full): 31 passed, 14 failed. The failures are
  pre-existing Windows fixture assumptions (Development tool mode and
  path-based configuration writes); the required `history_` subset passes
  4/4.

## Portable Windows package

Built from the clean checkout:

```powershell
python -B packaging/windows/build.py --fetch-build-sdk --output-dir dist/26l-windows/package
```

- Archive: `nxa-0.7.0-beta.0-x86_64-pc-windows-msvc.zip`,
  **2,903,339 bytes**, SHA-256
  `7572ebbb8ba87a286b69706ef00241b1b6f4fc4ca0128de368a26c5625f69381`.
- Embedded `nxa-cli.exe`: 7,156,224 bytes, SHA-256
  `4253a68f1793218e560387ea2b308339c0cc610a20a8dab00fbd3ea51a86d481`.
- Embedded launcher `nxa.exe`: 371,200 bytes, SHA-256
  `80bf70141587ea2a6ffa482ab9d93923eefaf6b60b93742c9890f69f5e6af52c`.
- Manifest: schema `nxa.windows-portable/2`, revision
  `dd1364d1...`, CLI features `windows-beta`, profile `release-package`,
  static CRT `true`, WebView2 build SDK `1.0.4314.35` pinned.
- The archive was extracted to a path containing spaces and non-ASCII
  characters. On the extracted `nxa-cli.exe` (no sibling Headless binary):
  - `python -B scripts/check-windows-package.py ...` passed (checksum,
    manifest, hashes, PE subsystems, CLI version).
  - `python -B scripts/check-release-cli.py ...` passed.
  - `python -B scripts/check-windows-sessions.py ...` passed (listing,
    inspection, preview, deletion, stale-token refusal, TUI source-policy
    refusal, restart continuation, legacy refusal).
- The same two CLI scripts also passed on the debug multicall build
  `target/x86_64-pc-windows-msvc/debug/nxa.exe` with `windows-beta`.
- Native desktop C++ tests without WebView2:
  `cmake -S packaging/windows -B target/windows-desktop-26l -A x64
  -DNXA_BUILD_WORKSPACE_VIEW=OFF`, Release build, `ctest`: **4/4 passed**
  (`nxa-loopback-origin`, `nxa-server-ready`, `nxa-windows-argument`,
  `nxa-owned-server`).

## Feature variants and explicit failures on Windows

- Core/Server-minimal build:
  `cargo build -p nxa-cli --target x86_64-pc-windows-msvc --no-default-features
  --features session-tasks-internal --target-dir target/26l-windows-core-minimal`
  passed.
  - `nxa.exe tui` exits 2 with `nxa tui: unavailable in this build`.
  - Loopback Server: `/health` 200, `/sessions` 401 unauthenticated and 200
    authenticated, `/` 503 with
    `web interface is unavailable in this build`; startup stderr reports
    `web client unavailable in this build`.
- Full package: `nxa-cli.exe tui --help` works; loopback Server serves the
  embedded HTML Web client (200) and reports `embedded web client at`.
- Windows platform boundaries:
  - `--permission-mode unrestricted` and `--permission-mode development` are
    explicitly refused for Server (exit 2) and Headless (exit 1 / startup
    error `permission mode unavailable on this platform`).
  - `server --peer-runtime` and `headless --peer-stdio` are not recognized on
    Windows (usage exit 2); the dedicated Unix peer transport and
    `NativeExecutor` are compiled only on Unix.
  - Therefore the 26J condition C3 bearer-inheritance scenario and the Unix
    stalled/crashing/malformed/revoked peer scenarios cannot run on Windows;
    they remain Linux/macOS verification scope. Windows Beta keeps the strict
    launcher and adds approval-gated MXC commands; no Unrestricted selection
    is available.
- `python -B scripts/check-peer-contract.py` (Windows, offline): PASS — 76
  cases, 5 negotiation, 9 ready checks.
- `cargo fmt --all -- --check` and `git diff --check`: passed.

## Not covered by this run

- Interactive packaged desktop acceptance (WebView2/Evergreen runtime, tray
  behavior, MXC first-run download/command acceptance) was not run; it needs a
  desktop session and the separately delivered pinned MXC component. The
  automated launcher/tray/owned-server C++ tests and package checks passed.
- The opt-in real MXC release-asset verification (`NXA_MXC_COMPONENT_ZIP`) was
  not run.
- Linux VM Unrestricted/C3 and macOS mounted-image/DMG checks remain separate
  26L items.
