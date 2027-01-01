# Task 26L.4–L.5 — peer failure and client/mode regression (local macOS)

**Status:** completed on local macOS arm64 at baseline `dd1364d1`
(`7f2d3eb3` Cycle 1 fixes plus peer transport failure tests), 2027-01-02.
Linux and Windows cross-platform results are recorded separately in
[26l-linux.md](26l-linux.md) and [26l-windows.md](26l-windows.md). Candidate
rebuild/pin, mounted minimal DMG, disabled variant surfaces, size gates and
signing remain 26L.7–L.9 and are not claimed here.

## Environment and binary

- macOS 26.3.1 (`25D771280a`), arm64; Python 3.13.5 and `/usr/bin/python3`
  3.9.6; cargo/rustc 1.99.0; Node 22.23.1.
- Development multicall rebuilt with
  `cargo build --locked --offline -p nxa-cli --features tui,web,app,session-tasks-internal`
  and pinned as payload SHA-256
  `5067d23441abae90e019a3db0cfe9fcb75ec3cd6a3f40758b11826fe6d3d44bb`.
- Logs: local `dist/26l-regression/regression.log`,
  `rebuild-host-history.log`, `local-host-updated.log`, `extra.log` (ignored
  by Git).

## Peer failure and lifecycle regression (26L.4)

All peer suites passed on the rebuilt full-feature development multicall;
new transport tests are in commit `dd1364d1`.

| Required failure/lifecycle case | Evidence | Result |
| --- | --- | --- |
| Absent peer | `host.py` `no-peer` and `bundled-host` (empty bundle ignored, Core runs without peer); new `absent_peer_executable_is_refused` rejects a missing Channel executable | PASS |
| Stalled peer | `approval-timeout`, `provider-cancel` pending polls, supervisor delayed cancellation, `check-peer.py` mid-frame callback deadline, new `stalled_reader_returns_no_frame_at_deadline` (60 ms deadline) | PASS |
| Crashing peer | `approval-disconnect` peer exits during callback; new `crashing_peer_eof_disconnects_and_wakes_waiters`; existing provider/tool loss, bad-correlation and revoke/disconnect unit tests | PASS |
| Malformed peer | `approval-malformed`, history `malformed`/`wrong-id`, `provider_malformed_chunk_fails_closed_and_closes`, `tool_loss_malformed_and_close_failure_are_uncertain`, malformed review/profile parsers, peer contract 76 cases | PASS |
| Revoked peer | `approval-revoked`, `composition-revoked`, `dynamic-tool` revocation, transport `revoke_clears_pending_callbacks_and_disables_every_capability`, `concurrent_revocations_linearize_once_and_expired_revocation_is_refused`, `revoke_and_disconnect_serialize_owner_cleanup_once` | PASS |
| Interrupted callbacks | `approval-timeout`/`malformed`/`disconnect`/`revoked`, `provider-cancel`, `remote-cancel`, `transfer` operator stop, `dropped_pending_request_audits_cancelled_once`, `tool_cancellation_is_prompt_and_cleanup_runs`, `check-peer.py` deadline | PASS |
| Slow readers | `cargo test -p nxa-integration --test backpressure` (5 passed, 1 ignored): `paused_receivers_measure_queue_peaks_at_approval_gate`, `control_stays_responsive_when_data_channel_saturates`, `text_batching_preserves_content_and_order`, `prompt_cancellation_under_output_load`, `drain_until_finished_collects_post_terminal_events_on_both_channels`; runtime `control_saturation_buffers_terminal_until_the_consumer_resumes`; Web Node `slow clients keep one task-list request in flight`; server behavior SSE/backpressure tests | PASS |
| Incompatible versions | new server negotiation `unsupported-revision` assertion (`revisions [1,3]`), headless `handshake_refusals_send_one_static_frame_and_exit_three` (`unsupported-revision`), peer contract negotiation cases, `peer-v2.json` fixture cases | PASS |

Peer commands and results:

- `python3 -B extensions/reference-host/host.py target/debug/nxa --digest 5067d234… --failures --transfer`:
  **26 scenarios PASS** (including `unrestricted-env`, strengthened
  `external-profile`, approval faults, provider/remote cancellation and
  transfer).
- `python3 -B scripts/check-peer.py`: transport isolation, negotiation,
  concurrent callbacks, cancellation and deadline PASS.
- `python3 -B scripts/check-peer-history.py target/debug/nxa 5067d234…`: **16
  cases PASS** with exact payload digest verified before each launch.
- `python3 -B scripts/check-peer-contract.py`: PASS (76 cases, 5 negotiation,
  9 ready checks).
- Reference-host unit discovery: **19 passed**.
- `cargo test -p nxa-server --lib`: **183 passed**;
  `cargo test -p nxa-headless --test peer`: **9 passed**;
  `cargo test -p nxa-server --test behavior`: **204 passed**.

## Client and permission-mode regression (26L.5)

All three local Unix modes and legacy Strict/Development defaults were
exercised across the available clients. macOS Desktop App GUI interaction is
not automated here; its launcher accepts only explicit `strict`/`development`
local modes and defaults local execution to `development`, while Windows
support is recorded in [26l-windows.md](26l-windows.md).

| Client / surface | Strict / legacy Strict | Development default | Unrestricted | Evidence |
| --- | --- | --- | --- | --- |
| Server API / Web backend | PASS (approval-gated Normal writes, ReadOnly denials) | PASS | PASS | `host.py` `built-in-parity`, `external-profile`, `unrestricted-env`; server behavior `startup_exits` (mixed legacy Strict layers, mode conflicts/defaults) |
| Headless `--stdio` | PASS (explicit and legacy Strict, read-only denials) | PASS (default and explicit, real tools) | PASS (native writes/exec without approvals; ReadOnly still denies mutations) | `cargo test -p nxa-headless --test stdio`: **61 passed**, including `ready_reports_local_permission_modes`, `mixed_legacy_strict_active_layers_preserve_default_and_cli_mode_rules`, `unrestricted_permission_mode_runs_native_tools_without_approvals`, `unrestricted_permission_mode_still_denies_read_only_mutations` |
| CLI multicall | Selected through multicall dispatch | PASS (default development; through shared backends) | PASS through shared backend tests (indirect; no standalone CLI-specific unrestricted test) | `cargo test -p nxa-cli --test behavior`: **11 passed**; `check-unix-sessions.py` PASS; stage3/core workflow through `nxa` multicall |
| TUI | PASS (PTY onboarding/draft/approval/restore/model freeze; ReadOnly plan denial) | PASS (mode resolution/default tests) | Indirect through shared native runtime tests (`nxa-tui` mode resolution/Unrestricted validation + Headless/Server execution tests); no standalone TUI unrestricted UI test | `cargo test -p nxa-tui --lib`: **496 passed, 9 ignored**; `stage3_parity.py --multicall` PASS; `core_workflow.py --multicall` Server+Headless PASS |
| Web client | PASS | PASS | PASS | Server/Web backend results above; `node --test crates/nxa-server/tests/web_*.mjs`: **281 passed**, including mode labels/unrestricted rendering and slow-client behavior |
| Desktop App (macOS) | Launcher validation allows strict/development; no unrestricted selection | Launcher local default is development | Explicitly rejected by `validExecution` (GUI launch not automated) | `packaging/macos/NXA/main.swift` review; signed-App/Finder launch is explicitly listed as not run in `26l-candidate.md` Boundaries |

Additional results: `cargo fmt --all -- --check` passed; `git diff --check`
passed; Reference Host full matrix on the pinned development binary passed.

## Boundaries and carried work

- This record is local macOS regression. Linux VM results are in
  [26l-linux.md](26l-linux.md); Windows native results in
  [26l-windows.md](26l-windows.md).
- Mounted minimal DMG, disabled TUI/Web/App release-variant probes, final
  candidate rebuild/digest pin, strict size gates, signing and 26M freeze remain
  L.7–L.9.
- Unrestricted retains deliberate OS-user access (including same-user
  parent-environment reads described in [26l-cycle1.md](26l-cycle1.md)); 26L
  verifies native child environment inheritance and explicit-mode behavior, not
  a sandbox for untrusted local code.
