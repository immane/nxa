# Task 26L — Cycle 1 fixes and independent review

**Status:** Cycle 1 (26L.0–L.3) implementation and local verification complete;
changes committed as `7f2d3eb3` on baseline `93afc7a6` (2027-01-02). This is not
26L acceptance: the final candidate rebuild, platform regressions, signed
artifacts, size gates and full 26L review are recorded in Cycle 2 evidence
(`26l-candidate.md`, `26l-regression.md`, `26l-linux.md`, `26l-windows.md`).

## Baseline and scope

- Repository baseline: `93afc7a6` (26K accepted), clean tree at start.
- 26J/26K acceptance candidates remain the prior pinned 26J default candidate
  at source reference `3a54137b`; no new candidate has been built or pinned in
  Cycle 1.
- Local environment: macOS 26.3.1 arm64; Python 3.13.5 / `/usr/bin/python3`
  3.9.6; cargo/rustc 1.99.0; Docker 29.10.1; no Lima/Tart/Parallels/VirtualBox/
  Multipass/QEMU/VMware CLI found on PATH. Linux VM/Windows execution remains
  Cycle 2 work.
- Cycle 1 findings from [the 26J final review](26j-default-candidate.md#final-security-and-permissions-review):
  C3 operator bearer isolation; external profile tool ceiling; approval audit
  ordering; Linux packaging feature mismatch.

## Changes

1. **C3 — bearer isolation for native commands.**
   - `Server` carries the resolved Unix auth-token environment variable name;
     `SessionAssembly::prepare_with_launch_options` passes it to the
     `ToolsMode::Unrestricted` native executor via `NativeExecutor::without_env`.
   - `NativeExecutor` excludes that single variable with `Command::env_remove`
     before spawn. Other environment variables and networking remain inherited;
     peer processes still use `env_clear`. No unsafe process-environment
     mutation was needed.
   - New fixture [unrestricted-env.json](../../../extensions/reference-host/fixtures/unrestricted-env.json)
     and `host.py` scenario `unrestricted-env`: a provider peer emits a native
     `host_exec` call under `--permission-mode unrestricted`; the child prints
     only a benign inherited marker (`TEST_INHERITED`) and fails if
     `TEST_OPERATOR` is present; the provider asserts the marker arrives and
     no operator prompt appears. The scenario fails if the bearer remains in
     the native child environment and passes on the rebuilt Cycle 1 binary.
2. **Approval audit ordering.**
   - Added staged `DispatchCheck`/`DispatchCommit` dispatch interfaces in
     `nxa-runtime`; `Broker` and peer `Decisions` providers validate before
     `ToolStarted` and commit the `allowed-provider` audit record only after
     required start delivery and all final refusal checks pass. Dropped
     commits record engine denial (`Denied(DeniedReason::Cancelled)` for a
     refusal after `ToolStarted`); this is fail-closed and does not claim a
     revocation-specific reason. Existing single-phase `DecisionProvider`
     implementations remain supported through `request_for_dispatch` default
     and `immediate_decision`.
   - Added regression `revocation_on_tool_started_denies_without_auditing_an_allow`
     in `crates/nxa-server/src/server/peer/approval.rs`: observer-triggered
     authority revocation on `ToolStarted` produces one engine denial, no
     allow record and zero tool executions.
3. **Linux/native archive packaging features.**
   - `scripts/package-release.py` now builds the integrated archive with
     `tui,web,app,session-tasks-internal` (Container omitted) and requires
     pinned esbuild 0.28.2 for both Linux and macOS archive hosts.
   - `scripts/install.sh` explicitly enables `nxa-server/web` in its separate
     binary build while retaining `session-tasks-internal` and omitting
     Container.
   - `scripts/test-release.py` updated (37 passed), including a mocked Linux
     and macOS archive feature/minifier check. `docs/testing.md` and the
     reference-host README updated to match.
4. **External profile ceiling disposition.**
   - Retained the contract's late-installed host-tool behavior and runtime
     intersection with pinned session registrations. Strengthened
     `profile-external.json` to request `read_only:false`, `delegate:true` and
     an unregistered tool; the real runtime still denies the unknown call,
     mutation, execution and delegation, and Unrestricted scoped-session
     admission remains refused. No widening path was found.

## Verification (local, sequential)

Logs: local `dist/26l-cycle1/verify.log` (ignored by Git). All exited 0:

| Check | Result |
| --- | --- |
| `cargo fmt --all -- --check` | passed |
| `python3 -B -m unittest discover -s extensions/reference-host/tests -p 'test_*.py' -q` | 19 passed |
| `python3 -B scripts/test-release.py` | 37 passed |
| `sh -n scripts/install.sh scripts/package-macos-dmg.sh scripts/check-macos-dmg.sh` | passed |
| `git diff --check` | passed |
| `cargo build --locked --offline -p nxa-cli --features tui,web,app,session-tasks-internal` | passed |
| `python3 -B extensions/reference-host/host.py target/debug/nxa --failures --transfer` | 26 scenarios passed (includes `unrestricted-env`; `external-profile` now expects 5 tool finished) |
| `cargo test --locked --offline -p nxa-server --lib` | 180 passed |
| `cargo test --locked --offline -p nxa-runtime --lib` | 397 passed, 1 ignored |
| `cargo test --locked --offline -p nxa-tools --lib exec::native::tests` | 4 passed |
| `cargo test --locked --offline -p nxa-bootstrap --lib` | 42 passed |
| `cargo check --locked --offline -p nxa-server --features container,session-tasks-internal --all-targets` | passed |
| `cargo clippy --locked --offline -p nxa-runtime -p nxa-server -p nxa-bootstrap -p nxa-tools --all-targets -- -D warnings` | passed |

## Residual scope and next cycle

- C3 excludes the configured bearer variable from native **child**
  environments, preventing accidental inheritance into command output and
  transcripts. It does **not** protect the bearer from a deliberate same-user
  read: the server process still holds it in its environment, so an
  Unrestricted command running as the same user can read the parent environment
  (`/proc/$PPID/environ` on Linux, expected readable; the same-user
  `ps -E`/`KERN_PROCARGS2` path on macOS was not tested in 26L). Provider
  API-key variables passed through the environment remain inherited by native
  children by design. Unrestricted therefore still deliberately allows broad
  OS-user access; this boundary is recorded in `26l-candidate.md`.
- The existing 26J/26K historical evidence remains for their pinned candidate;
  the new `unrestricted-env` scenario and strengthened external-profile fixture
  require rebuilding, repinning and rerunning the matrix in 26L Cycle 2 on the
  final expected candidate.
- Linux VM, Windows, mounted minimal DMG, TUI/App disabled behavior, release
  signing, final artifact digests/size gates and 26M freeze remain open.

## Independent review and Cycle 1 acceptance

Independent read-only review by **Claude Opus 5.5** through **Kiro CLI 3.14.0**
(`--effort high`, `--workspace-trust untrusted`, tools restricted to
`fs_read,grep,glob`) on 2027-01-02 (static review; commands were not run by the
reviewer; verification was run by the orchestrator and logged in
`dist/26l-cycle1/verify.log`).

- Verdict: **PASS WITH CONDITIONS** — no blocking code defects. Condition:
  state accurately that C3 protects native child environment inheritance but
  not deliberate same-user reads of the server's environment, and name provider
  API-key inheritance. Condition applied to the boundaries above; evidence
  finalization condition closed.
- Reviewer accepted Cycle 1 for code/task purposes: C3 child-env bearer
  exclusion, staged audit ordering, restored packaging features and
  profile-ceiling disposition; local macOS verification passed.
- Optional/non-blocking follow-ups deferred to Cycle 2: setter convention for
  `auth_token_env`, cheap `NativeExecutor::without_env` unit test, equivalent
  `Broker` audit regression, possible trait-default inversion, packaging test
  assertion for profile, and macOS `package-release.py` esbuild workflow check.
- Reviewer open items for Cycle 2: run C3 scenario on Linux, Windows, mounted
  core-minimal DMG, TUI/App disabled surfaces, final candidate rebuild/pin and
  matrix (now 26 scenarios incl. `unrestricted-env` and strengthened
  `external-profile`), Linux Full archive size baseline, signing/final digests
  and 26M freeze.

**Sign-off (Cycle 1):** verification and record preparation — DeepSeek V4.1
Flash (orchestrator); implementation — GPT-6.3 Astra XHigh via OpenCode subagent;
independent review — Claude Opus 5.5 (Kiro CLI, read-only, high effort),
`PASS WITH CONDITIONS` with evidence condition closed, 2027-01-02. Cycle 1 is
complete; Cycle 2 remains open.
