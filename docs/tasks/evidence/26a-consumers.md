# Task 26A — Consumer and extraction audit

**Scope:** source and contract audit for [Task 26A](../26-final-core-boundary-and-freeze.md)
at `6585d29193254391a862ccc10db1ed6825f1967f` (`0.7.0-beta.0`).
See [measurements](../../measurements.md#task-26b--integrated-feasibility) for the actual artifact checks.

**Legend.** **Shipped** means present in the packaged release path (platform differences are stated). **Experimental** means feature-gated, opt-in, host-API-only, prototype or explicitly not a stable public contract. **Missing** means no implementation or negotiated public operation exists. Existing tests are cited as source evidence, not as tests rerun by this audit.

## 1. Baseline and Task 25 disposition

Use `v0.6.1-beta` (`6301c7e5`) as the repair-line reference. Compared with
that tag, the audited revision changes versions and WebVM version assertions
but no engine source (`git diff v0.6.1-beta..6585d291 -- crates scripts extensions`).
Preserve stdio v1 meanings, revision-6 history, standalone entry points and
the execution/admission, credential, approval, isolation, budget, cancellation
and persistence ownership in [Task 26](../26-final-core-boundary-and-freeze.md#outcome).
The [scoped adapter](../../contracts/07-extension-control.md) remains experimental.
The `0.7.0-beta.0` version is not evidence of a freeze.

The [Windows acceptance](../22w-windows-session-store.md) closes desktop/MXC
for the recorded build only. Carry the [release limitations](../../releases/v0.6.1-beta.md#limits-and-follow-ups)
to 26L: rerun the 13 failing Windows stdio fixtures and report unresolved
failures, check WebView2 provider entry and macOS first/returning launch
including fast transitions, repeat native platform packaging and confirm
public flags and power-loss evidence. Do not infer these from a mounted
macOS smoke test. Keep compatibility repairs on `0.6.x`; the outstanding
final baseline sign-off belongs to 26M after 26L, not to this audit.

### Local execution and role trace

| Boundary | Implementation at this revision | Constraint to preserve |
| --- | --- | --- |
| Operator → launch | [Settings](../../../crates/nxa-config/src/settings.rs) merge `launch.strict_tools`; [bootstrap](../../../crates/nxa-bootstrap/src/lib.rs) ORs it with `--strict-tools`. [TUI](../../../crates/nxa-tui/src/cli.rs) forwards the effective flag. [Server](../../../crates/nxa-server/src/cli.rs) and [stdio](../../../crates/nxa-headless/src/stdio.rs) map Unix real local tools to `RealFiles` or `Development`. | Server defaults to no tools. Strict excludes Container. Keep startup-project and MXC restrictions on Windows. No Unrestricted setting exists yet. |
| Session → policy | [SessionAssembly](../../../crates/nxa-bootstrap/src/session.rs) selects `Policy::m0_test()` for Strict and `Policy::development` for Development with matching [file adapters](../../../crates/nxa-tools/src/development.rs). | Strict uses jailed logical paths and per-call write/exec approvals. Development resolves canonical project/temp scopes, checks protected paths, and revalidates approved external targets at dispatch. |
| Admission → dispatch | [Policy](../../../crates/nxa-runtime/src/policy.rs) validates arguments, registered access and scope. [Runtime](../../../crates/nxa-runtime/src/runtime.rs) rejects non-read or approval-required work in ReadOnly before prompting; absent handlers deny required approvals. | Preserve caller/grant checks, tool identity, argument validation, run binding, cancellation and approval consumption independently of local sandbox choice. |
| Command → OS | [SandboxedExecutor](../../../crates/nxa-tools/src/exec.rs) selects the backend, lazily probes it, prepares the process group and filtered environment. macOS uses sandbox-exec, Linux bwrap; network policy is separate. | Both modes refuse unavailable isolation. Only a future explicit native selection may skip local sandbox setup. Never apply that choice to peers, plugins or delegated authority implicitly. |
| Profile → run | TUI Build/Plan and custom mode labels map to a read-only bit; [Server](../../../crates/nxa-server/src/server.rs) captures run mode and Helper eligibility in the inbox. Stdio `submit` carries `profile`, `read_only`, optional model and Skill. [Tool projection](../../../crates/nxa-runtime/src/runtime/context_compaction.rs) hides command/task tools on read-only task sessions. | Normal means no additional restriction. ReadOnly is enforced at dispatch even for a visible tool. A label is not a grant. Keep the accepted model and constraints when the UI switches. |
| Helper → child | [Delegation](../../../crates/nxa-bootstrap/src/delegation.rs) validates role, delivery, model allowlist and thinking against the frozen parent selection. Runtime hard-codes Explore evidence, Propose one JSON replacement and Edit assigned-file prompts. Child approval handler is absent. | Explore/Propose use read tools; Edit adds a leased patch only. Eligible authenticated Unix Development Server runs default to Edit eligibility when omitted; ReadOnly excludes it. Preserve file ownership, parent deadline and cancellation. Move prompts, not enforcement, to external profiles. |

Regression anchors: `cli_launch_options_override_settings`,
`development_automatic_writes_are_denied_in_read_only_runs`,
`development_directory_grants_cover_queued_calls_and_stay_session_local`,
`read_only_plan_excludes_task_tools_from_every_tool_view` and
`executor_construction_defers_sandbox_probe`. See C4–C8 for transport tests.

## 2. Current transport and capability boundary

- **Private stdio v1 — shipped; [Contract 06](../../contracts/06-stdio-protocol.md), [`stdio.rs`](../../../crates/nxa-headless/src/stdio.rs).** Negotiated sessions, submit/steer/cancel, approvals, snapshot, history/config/skills/diagnostics, task views and run events. Client owns trusted child; pipes are lifecycle, not authority; runtime owns policy/approvals/credentials. Replies/events only (no core→peer callback request), per-run order, no durable replay. EOF cancels active work; explicit session close rejects an active run.
- **Legacy HTTP/SSE — shipped; [`server.rs`](../../../crates/nxa-server/src/server.rs).** Operator bearer for runs, approvals/cancel, queue/steer/inbox, snapshot/SSE, `/btw`, skills/plugins/config/projects and Unix task views. One SSE reader/session (256-buffer, two retained deliveries); snapshot recovery.
- **Scoped HTTP/SSE — experimental; [Contract 07](../../contracts/07-extension-control.md), [`control.rs`](../../../crates/nxa-extensions/src/control.rs), `extension.rs`.** Eight operations (`session.create`, `session.restore`, `run.submit`, `queue.add`, `run.steer`, `run.cancel`, `run.snapshot`, `run.observe`), grant headers, operation ids/digests and receipts. Host API `Server::set_extension_control` only; no CLI/config flag. Discovery is grant ops with `read_only:true`; submit/queue/steer force read-only; observe projects five kinds sharing the single SSE slot. No fan-out/replay/approvals/tools/profiles/tasks/context/hooks/rewind/checkpoint/transfer.
- **Specialized:** Container companion private lifecycle revision 1 + worker v2 (`NXA_CONTAINER_BACKEND`, host policy/leases, no fallback); Plugin v2 catalog/sandbox; Goal stdio host.

These eight ops, read-only submission and exclusive slot are not 26K coverage. Both main transports lack callbacks/hooks; [Contract 07 §6](../../contracts/07-extension-control.md) records divergent encodings/aliases; neither carries Task 30–32 operations.

## 3. Shipped activation/revocation today and proposed opt-in path

**Today.** Stdio: explicit spawn of `nxa headless --stdio` with trusted config/root/policy; revocation `session.close`/EOF/cancel/kill; no grant token. Legacy server: bearer env/config; stop/restart or rotate (not extension grant). Goal: `host.mts --allow-run`; `/goal cancel`/SIGTERM aborts child; fresh resume required. Container: absolute `NXA_CONTAINER_BACKEND`; close/EOF kills companion; invalid path/version fails closed. Plugins: authenticated Web/desktop import/enable/disable/remove; disable revokes shared grant; re-enable gives fresh grant only to new sessions.

**Scoped HTTP not shipped.** Only a Rust host importing `nxa-extensions` can call `ExtensionControl::{issue,revoke,inspect,reconcile_operation,retire_scope}` or install on `Server`. Tokens are memory-only; `open` keeps a host-private ledger of receipts/floors, not tokens. Revocation stops new dispatch/queue/SSE delivery but not an already dispatched run. No CLI/HTTP route instantiates/issues/inspects/revokes grants; no bundled host discovery.

**Proposed opt-in for 26C/D/I, not available in this build:**

1. An explicit operator startup setting opens an owner-private ledger outside
   projects and enables `/extensions/v1/*`. Reject invalid settings; leave the
   adapter uninstalled by default.
2. Provide issue, inspect, revoke, reconcile and retire through a private
   operator channel, separate from extension routes. Do not emit tokens in
   events or logs. Invalidate older grants on generation change.
3. Start a peer from an explicit trusted path. The broker privately hands
   off a scoped installation grant, never the operator credential. Revoke
   stops new dispatch and delivery, including queued work. Reconcile active
   work and cancel explicitly; release resources on disconnect or failure.
4. Preserve stdio v1. Negotiate callbacks separately with bounded deadlines.

**Proof:** signed binary + peer with no private crates; absent/invalid opt-in exposes nothing; wrong principal/expiry/restart/revocation/queue/event cutoff/disconnect/reconcile fail closed; Core stays standalone.

## 4. 26K consumer map

- **Memory and RAG — Missing.** Runtime owns context assembly/budgets/pairing; provider retrieves; host owns attribution/expiry/dedup. Skills/`host_archive` supply bounded instructions/output; observation shows only `context.reduced`. Tests: [`skills.rs`](../../../crates/nxa-tools/src/skills.rs), `context_compaction.rs` `summarized_history_continues_through_every_protocol`. SDKs lack scoped read/offer/expiry/budget; 26F adds rejection tests.
- **Goal and Supervisor — Goal experimental; Supervisor/shared observation Missing.** External TS Goal owns a private stdio child (`--allow-run`), state/budget, cannot share observation; runtime owns policy; no grant issuance/Supervisor. Tests: [`goal.test.mts`](../../../extensions/apps/goal/tests/goal.test.mts), [`integration.test.mts`](../../../extensions/apps/goal/tests/integration.test.mts) `two real runs in one session; only the corrected, verified plan completes`. SDKs lack fan-out/grants/scheduling; 26K observes alongside client, continues, cancels, reconciles.
- **Auto Review — Missing.** No pre-completion hook/result grant; Goal evidence/verifier is post-hoc; observation omits answer/tool bodies. Extension proposes; runtime accepts. Tests: [`evidence.test.mts`](../../../extensions/apps/goal/tests/evidence.test.mts), `coding_verifier.rs`. SDKs lack allowed-result read/callback/verdict; 26K proposes validation before completion; failing/revoked review cannot block cleanup.
- **External approval — manual shipped; external provider Missing.** Operator stdio/HTTP approvals bind run/call/tool revision/args/scope/expiry, consume once; no handler denies; scoped adapter rejects bearer/no approval op. Tests: [`cov_approval_matrix.rs`](../../../crates/nxa-integration/tests/cov_approval_matrix.rs), `cov_expiry_races.rs`, `extension_control.rs` `scoped_adapter_matrix_parity_and_credential_boundaries`. SDKs omit approval/delegated callbacks; 26K peer allows one/denies another before execution; timeout/malformed/disconnect/revoke deny without prompt.
- **External agent profile — Missing.** Modes are `{id,label,read_only}` (`plan`/`build`/custom) plus per-run model/Skill; label is not authority; runtime enforces/freezes. Tests: stdio `read_only_submit_denies_mutation_without_an_approval_prompt`, [`headless.rs`](../../../crates/nxa-headless/tests/headless.rs) `mode_flag_marks_the_invocation_and_gates_writes`. SDKs expose free profile only; 26K selects allowed model, contributes instructions/local Skill, narrows tools, enforces read-only vs write/exec.
- **Built-in profile parity — partial shipped.** Build/Normal and Plan/ReadOnly switch between runs; ReadOnly enforced at dispatch; strict/development/container exist; Unrestricted/external comparison Missing (`permission_mode` absent). Tests: [`stage3_parity.py`](../../../crates/nxa-tui/tests/stage3_parity.py), `web_inbox.mjs` `container sessions offer Build and Plan for the next task`, `Windows Beta can switch task modes`. SDKs lack mode reporting; 26K compares built-in/external denials across all three modes incl delegated work.
- **Rewind and Checkpoint — Missing; restore shipped.** `history.list`/`restore` and store checkpoints exist without replay/grants; no boundary rewind/stale validation/context rebuild or pre-write capture ack/conflict-checked restore. Tests: [`history_and_headless.rs`](../../../crates/nxa-integration/tests/history_and_headless.rs) `history_loads_bounded_history_without_replay_or_grants`, `stdio.rs` restore, `append/tests.rs` stale. SDKs lack rewind/checkpoint; 26K gate §5.1/§5.3.
- **Multi-agent and background transfer — Helpers/background shipped; transfer + extension child/task API Missing.** Server Helpers Explore/Propose + file-bound Edit; stdio read-only explicit collection. Session tasks (`background:true`, 8/128, task views) own supervision/cleanup; extension sessions/Windows lack task views. Tests: [`writable_helpers.rs`](../../../crates/nxa-server/tests/writable_helpers.rs), stdio `task_views_list_output_stop_and_boundaries`, `exec/tasks/tests.rs`, `delegation.rs`, `parity/explore.rs` `real_loopback_explore_explicit_collection_matches_across_transports`. SDKs lack child/task/transfer ops/events; 26K gate §5.2.
- **Dynamic tool and Plugin v2 — Plugin v2 shipped; dynamic tool API Missing.** Web/desktop import/enable/disable/remove manifest v2; host policy/sandbox, `PluginGrant`/worker lifecycle/revocation; no extension `tool.*` ops/unload negotiation. Tests: [`server/plugins.rs`](../../../crates/nxa-server/src/server/plugins.rs) `import_enable_disable_and_restart_preserve_explicit_grants`, `plugin_lifecycle.py`. SDKs lack tool/plugin API; 26K invokes through policy; unload/revocation leaves no stale access alongside Plugin v2.
- **Custom provider and remote execution — providers/Container shipped; extension provider/backend API Missing.** Host adapters/credentials; Container integrated + experimental companion (host leases/policy, companion/worker v2, no fallback); no extension provider/SSH/remote backend protocol. Tests: [`provider_sessions.rs`](../../../crates/nxa-server/tests/provider_sessions.rs), `server_config.rs`, container README. SDKs only name configured provider/model; 26K/26H streams/cancels/fails/cleans provider and remote backend under separate authority.
- **Independent client — core clients shipped; operator SDK/scoped activation missing.** Legacy HTTP + operator bearer starts/inspects/approves/steers/cancels. A trusted client can also own a private stdio child. Scoped SDKs are experimental and read-only; no client can install the scoped adapter in a shipped binary. Tests: [`api_flows.rs`](../../../crates/nxa-server/tests/api_flows.rs), `extension_control.rs`, `sdk/rust/tests/headless.rs`, `sdk/python/tests/test_integration.py`, Goal integration. 26K requires an independent operator workflow; Task 36 adds 30–32 controls.
- **Optional bundled host — Missing.** Task 27/29 only; launchers/releases build NXA/multicall with no host discovery; Goal separate/static ([`distribution.test.mts`](../../../extensions/apps/goal/tests/distribution.test.mts)). Tests: Goal distribution/installed-host; mac packaging checks NXA only. 26K discovers/starts reference peer on demand from an explicit trusted bundle path (no workspace/`PATH` search); no-peer Core works.

## 5. Tasks 30–32: primitive proof and gaps

**Task 30 — Conversation rewind.** Withdraw queued/unconsumed Steer or report delivery won; cancel/settle active work, stopping late events/Helpers/notifications; validate boundary, rebuild context, invalidate stale summaries/continuations, commit before editable draft; no tool replay/refund; files untouched. Inbox has list/remove/start; scoped control only queue/steer/cancel/snapshot/observe; stdio lacks queue withdrawal; runtime/store own history; restore is idle without replay/grants but no boundary/fork/stale-rebuild API. Tests: [`api_flows.rs`](../../../crates/nxa-server/tests/api_flows.rs) `cancelled_run_turns_undelivered_steering_into_paused_queue_input`, `cancelled_run_pauses_queue_and_manual_start_resumes_fifo_without_duplicates`; `web_inbox.mjs`; [`history_and_headless.rs`](../../../crates/nxa-integration/tests/history_and_headless.rs); `stale_and_duplicates.rs`. Missing races/stale/persistence/compaction/restore/pairing/no-replay/files-untouched tests. SDKs lack rewind/boundary/conflict; schema omits steer/history.

**Task 31 — Foreground-to-background transfer.** Move one eligible running `host_exec` to `/tasks` without restart; one supervisor owns pipes/deadlines/termination/reaping for both modes; bind exact session/run/call, require explicit background authority, recheck workspace/capacity, leave foreground on denial/full capacity; serialize exit/cancel/teardown; publish before ack; reconcile retries by call identity; preserve deadline/sandbox/output/truncation; extension monitors only. Foreground `SandboxedExecutor` and background `SessionTasks` (`background:true`, `exec:background*`, 8/128, tails/pages/stop) are separate; stdio `task.inspect`/HTTP expose list/output/stop (model `task` adds wait); no transfer endpoint/events/scoped task authority. Tests: [`exec/tasks/tests.rs`](../../../crates/nxa-tools/src/exec/tasks/tests.rs), [`writable_helpers.rs`](../../../crates/nxa-server/tests/writable_helpers.rs), stdio task tests, `web_tasks.mjs`, `parity/explore.rs`. Missing launch/output/response/exit and exit/cancel/timeout/duplicate/disconnect/full-capacity/slow-reader/platform/resource/package tests. SDKs lack task/transfer ops/events.

**Task 32 — Code checkpoints.** Acknowledge tracked pre-write capture once per file/turn incl absence before mutation; later restore needs separate authorization, expected post-state/conflict checks, workspace/path/file-identity revalidation, unsafe-path refusal. Runtime mediates access/capture ack/serialized apply; extension owns private snapshots/retention/diffs/proposed plan (no write authority); report shell/irreversible gaps; missing support leaves rewind usable. Runtime records intents before dispatch/outcomes after but has no pre-mutation callback, tracked-mutation event, snapshot/retention/diff/plan/restore API; session checkpoints are conversation-only; `host_archive` is tool output; observation omits tool details. Tests: [`runtime.rs`](../../../crates/nxa-runtime/src/runtime.rs)/`store.rs`, [`coding_verifier.rs`](../../../crates/nxa-integration/tests/coding_verifier.rs), `append/tests.rs`; none cover capture/restore. Missing multi-turn/new/deleted/pre-existing/concurrent/path-replacement/symlink/expiry/storage/interrupted/reopen/independent modes/cost tests. SDKs lack callback/files/restore/plan.

## 6. Extraction needs

Per-candidate baseline (Container, Helpers, `/btw`, plugin management, provider presets, Free (Auto), Skills, context, background work, conditional wizard/rendering; owners/tests/modules) is [29a-baseline.md](29a-baseline.md); details there. No candidate has a complete replacement through current capabilities: gaps are shipped opt-in activation/revocation, callbacks/hooks, scoped context/task/child/tool/provider ops, an operator-capable SDK and wider schema. Retain each workflow or prove the missing primitive before removal; a disabled flag/Cargo feature is not extraction evidence. Wizard/rendering is conditional on measured net savings including the replacement protocol ([Task 26](../26-final-core-boundary-and-freeze.md), [Task 29](../29-external-feature-parity.md)).

## 7. Cross-SDK and schema gaps

- **Private stdio:** Rust [`Session`](../../../extensions/sdk/rust/src/stdio.rs), Python [`with_session`](../../../extensions/sdk/python/sdk/nxa_sdk/stdio.py), TypeScript [`withSession`](../../../extensions/sdk/typescript/stdio.mts) spawn read-only `headless --stdio` (strict tools/network disabled); validate read-only handshakes/results/sequential runs; reject tools/approvals/extra turns/unknown events; no skills/steer/tasks/config/history/helpers.
- **Scoped HTTP:** Rust [`HttpClient`](../../../extensions/sdk/rust/src/http.rs), Python [`HttpClient`](../../../extensions/sdk/python/sdk/nxa_sdk/http.py), TypeScript [`HttpClient`](../../../extensions/sdk/typescript/http.mts) expose eight operations with discovery gating; none exposes operator bearer, approvals, tasks/transfer, context, tools/plugins, providers/backends or host issue/revoke/inspect/reconcile/retire. Rust folds 401/403/409 to `Rejected`; TS/Python keep status; TS browser-safe.
- **Schemas:** revision-1 has only four stdio requests and seven event frames; scoped HTTP is the eight-op subset; [Contract 07 §6](../../contracts/07-extension-control.md) records divergent encodings/aliases; no canonical schema, callback direction or Task 30–32 ops.
