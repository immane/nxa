# Task 21: Coding Agent runbook for extensibility

**Status: execution instructions for future work, not approval of a new API.**
The [parent plan](20-extensibility.md) records the verified pilot through
5a. This page is the fine-grained checklist and handoff for 5b. It applies
to any coding model. The operator's current request determines which items
may run. Reading this file does not authorize implementation or delegation.

## Start a session

Copy this brief into the coding agent and replace the bracketed scope.

```text
Work on NXA extensibility. Authorized scope: [item IDs or phase, budget].
Read AGENTS.md, docs/tasks/21-extension-agent.md and its checkpoint first.
Verify the working tree, dependencies and actual enforcement path before editing.
Choose one ready item at a time. State the intended change, allowed paths,
non-goals, failure case and verification commands. Implement the smallest
complete slice, run its checks, inspect the diff and record evidence here.
Continue through authorized, independent work without asking after each item.
Do not cross an unresolved decision or review gate. Never treat a passing
test suite as permission to expand scope. End with evidence and the next ID.
```

For a **review-only** session use the review brief below. Use a fresh
context for independent review. A different model is useful for challenging
assumptions; a model change alone is not independent verification. No API
key, model subscription, parallel agent or background service is required.

## Operating loop

1. **Reconcile.** Read [workspace rules](../../AGENTS.md), applicable nested
   instructions, [testing](../testing.md), the [roadmap](20-extensibility.md)
   and the checkpoint below. Run `git status --short --branch`,
   `git rev-parse --short HEAD`, `git diff` and `git diff --cached`. Inspect
   untracked files separately. Distinguish previous work from this slice;
   never clean, reset, stash or overwrite it to obtain a convenient baseline.
2. **Select.** Choose the lowest numbered authorized open item whose
   dependencies have evidence. An explicit narrower request takes priority.
   `E19` is independent of the security work. If blocked, record why and
   select another eligible item; do not bypass the dependency. One writer
   per item. Do not claim an item already being edited elsewhere.
3. **Trace.** Read the relevant source, caller, tests and contracts. Trace a
   successful request and a rejection to their actual authority. Check
   [Decision 02](../design/decisions/02-extension-boundary.md) for unresolved
   choices. Draft names and sample JSON are not shipped behavior. If the
   capability already exists, demonstrate it and close only the missing gap.
4. **Bound.** Before editing, record `active`, base, expected paths, test
   commands and one observable negative case in the checkpoint. Each card
   inherits its lane's scope, exclusions and checks. Narrow it to concrete
   files. If a change needs another owner, dependency, public format or
   privilege, explain why and resolve that boundary before expanding.
5. **Implement.** For behavioral changes add a regression exercising the
   real boundary, reproduce the failure where practical, then make the
   smallest fix. Use disposable stores, synthetic credentials, fake clocks,
   gated workers or loopback providers. No unrelated cleanup, infrastructure,
   speculative registry, framework or second execution loop.
6. **Verify.** Run the selected checks below sequentially, including the
   negative case. Inspect tracked and new files, run `git diff --check`,
   check links/examples and remove only your own temporary artifacts.
   Never relax an assertion, timeout, policy or size gate for a pass.
7. **Checkpoint.** Record the exact scope, evidence and next action before
   changing items or ending a session. Continue automatically within the
   assigned scope and budget. Escalate unresolved decisions with concrete
   alternatives after exhausting independent work. No commit, push, package
   publication, live inference or deployment without separate authorization.

## Invariants across every item

- Follow [design 17](../design/17-extensibility.md),
  [contract 07](../contracts/07-extension-control.md) and the
  [security boundary](../../SECURITY.md). Keep one Rust runtime, one
  admission path per operation and the current policy, sandbox, approval,
  cancellation, context and store owners. Reuse before extracting.
- Discovery, installation, model text, IDs and observation are not grants.
  No shared bearer, private pipe, raw configuration, reasoning or approval
  authority reaches a policy. No new model-callable install or elevation path.
  A process boundary is not hostile-code isolation.
- Preserve old clients, v1 frames, config, session storage and v1/v2 tools.
  Never silently downgrade a restriction, fall back to a fake provider,
  replace an unsupported action with polling, or add Node to standard NXA.
- No replay on ambiguous effects. Conversation restore, objective state,
  execution evidence, retry and fresh consent are separate. Missing evidence
  is unknown; cancellation is not rollback. Bound time, memory, retained
  bytes, pending work and retries at the owner.
- Use the [cost gates](20-extensibility.md#cost-gates). Record before/after
  evidence for default-path changes on comparable builds. A local estimate,
  skipped platform or mock cannot satisfy a release measurement.

## Work cards

`[ ]` open, `[x]` verified. Intermediate states live in the checkpoint.
Dependencies are item IDs; `5a` refers to the parent milestone. Paths are
starting points, not blanket write permission. Check codes are defined below.
Each review row gates **promotion** of its lane. Until then use internal
tests or a disabled prototype only; never expose experimental shared control.

### 5b.1 — Principal and capability boundary

Start with `extensions/apps/goal/host.mts`, `crates/nxa-server/src/{auth,server}.rs`,
`crates/nxa-headless/src/stdio.rs` and `crates/nxa-runtime/src/policy.rs`.
Reuse operator authentication, project resolution and runtime admission.
Do not change legacy bearer semantics, add an admin endpoint or load code.

| ID | Needs | Deliverable and observable exit condition | Checks |
| --- | --- | --- | --- |
| [x] E01 | 5a | Trace create → submit → cancel and queue → dispatch. In Decision 02 compare issuer locations, trusted user input and subject/digest binding. Identify exactly who can mint, revoke and inspect. Record the decision owner and unresolved risks; no code. | D |
| [x] E02 | E01 | Specify the minimum closed operation and target matrix in contract 07. Give allow/deny examples for unsupported, absent, expired and foreign scopes. No new wire revision by assumption. | D |
| [x] E03 | E02 + resolved issuer decision | Bind an internal test principal to installation, project and activation. Changed digest, copied ID or another activation cannot reuse authority. | R |
| [x] E04 | E03 | Implement explicit issuance and expiry with a controllable clock. No grant on discovery, restart or history restore; reject at the exact expiry boundary. | R |
| [x] E05 | E04 | Intersect target ownership, operation, mode, permitted model and quota. A denied request consumes no execution slot and makes zero provider/tool calls. | R |
| [x] E06 | E05 | Connect one scoped submit to existing admission. Compare terminal outcomes with an equivalent trusted request; reject elevation and approval attempts before dispatch. | R P |
| [x] E07 | E06 | Recheck generation at delayed dispatch. Revoke on either side of the admission boundary with a gated worker: prove refusal or a recorded in-flight request, never an untracked effect. | R P |
| [x] E08 | E07 | Scope observation and cancellation. Two projects with similar IDs cannot inspect or cancel each other's runs. Revocation cuts off subsequent delivery. | R P |
| [x] E09 | E08 | Exercise the matrix through real adapters with two principals. Include model-switch, stale grant, queue, approval and credential-canary cases. Check legacy behavior. | R P C |
| [x] E10 | E09 | Independent security review. Trace every entry point and delayed action. Record residual risks and a verdict for 5b.1; no shared rollout. | V |

### 5b.2 — Receipts, recovery and event delivery

Inspect `crates/nxa-server/src/server.rs` (`PromptInbox`, stream delivery),
`crates/nxa-runtime/src/runtime.rs`, `crates/nxa-wire/src/event.rs` and
`extensions/apps/goal/state.mts`. Reuse ordering and snapshot semantics. Keep
application state out of the conversation format. Do not promise exactly-once
effects or rely on one SSE listener per extension.

| ID | Needs | Deliverable and observable exit condition | Checks |
| --- | --- | --- | --- |
| [x] E11 | E10 | Specify receipt owner, idempotency key, normalized digest, epoch floor, bounds and crash windows. Decide storage and migration before writing persistent records. | D V |
| [x] E12 | E11 | Reserve before dispatch. Concurrent identical requests produce one admission; different arguments under the same key conflict; foreign callers learn nothing. | R |
| [x] E13 | E12 | Bound retention by count, bytes and age. Expired IDs cannot run again; unresolved entries cannot be silently evicted to admit work. | R |
| [x] E14 | E13 | Inject failure before send, after admission and before terminal publication. Reopen with one writer, preserve unknown effects, and require explicit reconciliation. Count actual dispatches. | R P |
| [x] E15 | E10 | Define scoped observation fields and contiguous projection cursors. Reject wrong epochs, conflicting duplicates and terminal-after-terminal; filtered events do not create false gaps. | D R |
| [x] E16 | E15 | Exercise one reader with fast and stalled subscribers. Bound retained bytes and count; surface loss explicitly and keep cancellation responsive. | R P |
| [x] E17 | E14, E16 | Reconcile cursor, snapshot and receipts on reconnect. Simulate dropped text with continuous sequence, stale snapshots and revoked access. No resubmit or fabricated completion. | R P |
| [x] E18 | E17 | Independent review of crash consistency, ordering, backpressure and old-client compatibility. Record 5b.2 verdict and measured cost. | V M |

### 5b.3 — Public protocol, SDK and host

Start with `crates/nxa-wire/tests/fixtures/`, both Rust encoders,
`crates/nxa-headless/tests/parity.rs` and `extensions/sdk/typescript/`. Keep browser
imports independent of process modules. Do not invent HTTP/stdio parity,
expose operator approval to policies, or bundle optional code in `web/`.

| ID | Needs | Deliverable and observable exit condition | Checks |
| --- | --- | --- | --- |
| [x] E19 | 5a | Inventory the two encoders and fixtures against contract 07. Record optional/null fields, casing, error aliases, unsupported operations and missing examples. No SDK generation from samples. | D |
| [x] E20 | E19, E18 | Define revisioned schemas and conformance fixtures for discovery and one run. Test malformed, legacy and additive fields. Review compatibility before publishing any shape. | D P V |
| [x] E21 | E20 | Add authenticated scoped discovery. Missing features fail closed; no credentials, endpoint or foreign project metadata in results. | R P |
| [x] E22 | E20 | Derive shared types using approved development tooling; validate runtime input. Regeneration is deterministic and adds no release dependency. | S D |
| [x] E23 | E21, E22 | Implement browser HTTP/SSE create, submit, observe, snapshot and cancel. Verify split frames, abort, missing terminal and browser import without Node globals. | S P |
| [x] E24 | E23 | Add queue/steer, usage and explicit restore only where advertised. Keep trusted human decisions on a separate interface. Compare actual effects and old peers across adapters. | S P C |
| [x] E25 | E24 | Validate a closed manifest and register one namespaced command for reviewed static code. Reject collisions, unknown rights and changed artifacts. Unload removes handlers and stops further dispatch. | S V |
| [x] E26 | E25 | Independent SDK/host review. Verify separate distribution, two-client coexistence and compatibility. Keep third-party activation disabled until isolation is separately validated. | V M C |

### 5b.4 — General Goal

Start with [the reference policy and recovery rules](../../extensions/apps/goal/README.md),
`extensions/apps/goal/{goal,host,state}.mts` and their tests. Use only documented
scoped operations. No shell verifier in the host, implicit consent, new
agent loop, Supervisor or UI rewrite.

| ID | Needs | Deliverable and observable exit condition | Checks |
| --- | --- | --- | --- |
| [x] E27 | E26 | Specify versioned criteria and evidence binding to project, revision, verifier, run and call. Preserve the current selection example. Reject stale and model-asserted evidence. | D S |
| [x] E28 | E27 | Exercise one deterministic coding verifier through runtime tool admission. A denial, unknown effect, missing evidence or truncated result cannot pass. | S R P |
| [x] E29 | E28 | Add bounded follow-up and authorized context rotation. Demonstrate progress, repeated-failure stop, pause and restart without transferring grants. | S P |
| [x] E30 | E29 | Verify per-turn accounting and reservation before supporting hard spend limits. Unknown costs must refuse hard-budget work; never present estimates as a guarantee. | S R |
| [x] E31 | E30 | Exercise a separately authorized reviewer and interrupted verification. A positive review cannot override a failed required check. | S P |
| [x] E32 | E31 | Independent end-to-end review with a two-project conflict trace, cancellation, restart and disabled-extension measurements. Update task 20 with evidence and remaining limits. | V M C |

Phase 6 requires a new concrete consumer and the [parent demand gates](20-extensibility.md#compatibility-rollout-and-next-work).
Completing E32 does not start it automatically.

## Check recipes

Run only relevant checks. Substitute the actual affected package name for
`PACKAGE`; repeat `-p` for multiple owners in one command. Avoid concurrent
Cargo jobs against the same target. Register new integration modules in
the existing `tests/behavior.rs` targets per [testing](../testing.md).

| Code | Required evidence |
| --- | --- |
| D | Compare each changed assertion with its implementation or label it proposed. Resolve local links/anchors and parse changed JSON examples. Documentation-only changes need no Cargo build. |
| R | `cargo fmt --all --check`, `cargo nextest run -p PACKAGE --locked --offline`, then `cargo clippy -p PACKAGE --all-targets --locked --offline -- -D warnings`. Include the named failure case and its side-effect count. |
| P | `cargo nextest run -p nxa-headless -p nxa-wire --locked --offline` for v1/parity. Include `-p nxa-server` when Server behavior changes. Add actual cross-adapter coverage if parity fixtures do not exercise the new path. |
| S | `cargo build -p nxa-cli --locked --offline` before process fixtures, then `node --test extensions/sdk/typescript/tests/*.test.mts extensions/apps/goal/tests/*.test.mts`, the Python SDK tests, and the [strict type check](../../extensions/apps/goal/README.md#run-offline-tests). For browser work add a browser-only import and stream test. Do not silently install missing tools. |
| C | `cargo nextest run -p nxa-cli --locked --offline`; for affected Web surfaces `node --test crates/nxa-server/tests/web_*.mjs`. Use the relevant installed-client and native smoke procedures in the testing guide. |
| M | Follow the [measurement recipe](../measurements.md#task-20-external-goal-pilot) and parent cost gates. Compare the same target, profile, features, workload and sample method. Report optional process costs separately. |
| V | Independent review below. Record the reviewed revision or exact diff scope, commands, findings and disposition. Pending review is not a pass. |

## Independent review and escalation

Use a fresh reviewer context with this brief. A human reviewer can use the
same checklist. Hand off rather than spawning another agent without permission.

```text
Review only [IDs, base and changed paths], including new files. Read the
contracts and trace the implementation independently before reading the
author's conclusions. Follow one valid request, one unauthorized request
and one interruption through actual callers. Check refusal before effects,
scope changes, cancellation races, replay, resource bounds and compatibility.
Run relevant offline checks. Report findings by severity with file:line,
reproduction, violated invariant and smallest corrective test. Return PASS,
CHANGES REQUIRED or BLOCKED, plus untested assumptions. Do not edit code.
```

Escalate to the operator or a stronger reasoning reviewer for unresolved
authority or storage ownership, incompatible public changes, uncertain
effects, concurrency failures without a deterministic explanation, or cost
gate regressions. After two unsuccessful fixes to the same failure, stop
that item and supply a minimal reproduction, hypotheses ruled out, options
and the specific decision needed. Model advice cannot grant access or
accept a product decision. Re-review fixes that affect a reviewed boundary.

## Checkpoint and evidence log

Update this block in place. Append one short evidence row per finished,
blocked or handed-off item. Keep decisions in Decision 02 and phase verdicts
in task 20; link rather than copy. Never record credentials, private prompts,
raw provider traffic or user file contents.

```text
State: complete, E01–E32 verified; no unresolved blocking findings
Active: none
Next eligible: none within authorized E01–E32; phase 6 requires a new concrete consumer and separate budget/trust review
Base / existing work: 471411c + uncommitted slice; preserve 5a pilot
Allowed paths / exclusions: nxa-extensions crate + nxa-server adapter/tests, extensions protocol/SDK/host/goal docs, task docs; no new runtime or UI bundle
Failure case / checks: independent gates E10/E11/E18/E20/E25/E26/E32 PASS; node 39, nxa-extensions 45, nxa-server 263, nxa-cli 10, coding_verifier 5, runtime usage 5, headless/wire 210 earlier; fmt/clippy/generation/diff pass; release-package nxa 4,398,688 B (post-extraction; deps 19+57); DMG/compressed/RSS/browser/cross-platform limits documented
Last confirmed step: E01–E32 verified and extension domain extracted to `nxa-extensions`; server adapter isolated in `server/extension.rs`; E32 end-to-end review PASS (no confirmed defects)
Pending review / blocker: none for E01–E32; phase 6 demand gates not started
```

| Date / ID | State / base | Changed paths and observed result | Checks, gaps, review and next action |
| --- | --- | --- | --- |
| 2026-12-16 / setup | ready / `46e72a5` + pilot | Execution checklist linked to task 20 | No 5b work claimed; begin with E01 when authorized |
| 2026-12-16 / E01–E02 | verified / `0b70294` | Decision 02 trace/issuer choice; contract 07 closed matrix and examples | D: trace followed real call paths; no new wire revision |
| 2026-12-16 / E03–E09, E10 | verified / `471411c` + diff | `nxa-server::control` per-scope receipts, expiry tombstones, interrupted receipts, host-only inspection, live-target and exact-session-instance ownership; opt-in HTTP adapter; unit/integration tests incl. gated admission, cancel, restore-rebind, model/queue/approval/credential cases | R: `cargo nextest run -p nxa-server --locked --offline --status-level fail` 262 passed after pre-insertion owner stamp; `cargo clippy -p nxa-server --all-targets --locked --offline -- -D warnings` and `cargo fmt --all --check` passed. V: fresh-context E10 re-review PASS; residual risks recorded in contract 07 and log |
| 2026-12-16 / E11 | verified / `471411c` + diff | Contract 07 section 7: durable owner/lock/atomic files/migration, canonical typed digest, epoch floors, scoped bounds/tombstones, state transitions, correlation checkpoint/fallback, write ordering and E14 test matrix | D V: fresh independent design review PASS after two correction rounds; implementation follows in E12–E14 |
| 2026-12-16 / E12–E14 | verified / `471411c` + diff | `control.rs`: normalized SHA-256 typed requests, per-scope receipts/caps, retirement/floors, correlation checkpoints, non-expiring interrupted reconciliation, optional private durable ledger, atomic write/degraded state, host inspect/reconcile/retire; server uses normalized requests and commits completion before response; tests cover concurrency, bounds, failure points, reopen, clock/lock/corruption, canary | R/P: `cargo fmt --all --check`, `cargo clippy -p nxa-server --all-targets --locked --offline -- -D warnings` passed; `cargo nextest run -p nxa-server --locked --offline` 294 passed; headless/wire parity 210 passed. M: release-package nxa 4,382,080 B vs prior 4,315,776 B (+66,304 B; investigate). E18 re-review required before promotion |
| 2026-12-16 / E15–E17 | verified / `471411c` + diff | `observation.rs`: allowlisted projected events/contiguous cursors, duplicate/gap/terminal checks, one-reader bounded fan-out with fast/stalled subscribers and cancellation, reconnect cursor/snapshot/receipt reconciliation without fabricated completion or resubmit; contract 07 section 8 | R/P: 9 focused observation tests; full `nxa-server` suite 294 passed; parity 210 passed; Clippy/fmt passed; not exposed over HTTP until E23; E18 review PASS |
| 2026-12-17 / E18 | verified / `471411c` + diff | Independent reliability review after five correction rounds: durable crash/storage ordering, bounds/correlation atomicity, projection duplicate/cursor/reconnect, canary matrix, legacy compatibility, measured executable delta | V: fresh-context E18 review PASS (no confirmed defects); M: 4,382,080 vs 4,315,776 B (+66,304), deps 18+57, DMG/RSS not remeasured. Residual risks: Unix-only durable storage, memory-only grants, observation not HTTP-exposed, local measurement only |
| 2026-12-16 / E19 | verified / `0b70294` | Contract 07 encoder inventory | D: source/fixture comparison; E20 compatibility review still open |
| 2026-12-17 / E20 | verified / `471411c` + diff | `extensions/protocol/v1.schema.json` revision 1 expanded to stdio v1 hello/ready/requests/replies/run events + scoped HTTP adapter; `extensions/protocol/fixtures/v1-conformance.json` malformed/legacy/additive/golden wire fixtures; `sdk/validate.mts` oneOf/type-array + recursive discovery/snapshot semantics; `scripts/generate-types.mjs` deterministic; `extensions/conformance.test.mts`; contract 07 section 6 compatibility rules | D P S V: review round 1 findings fixed (closed request union with unsupported queue/steer fixtures, Snapshot semantics through nested StdioReplyWithSnapshot/StdioSnapshot, finalized last_sequence, nullable array validation, partial overlap accepted cases); fresh-context E20 re-review PASS (no blocking defects); node tests 24 passed, generation check passed; tsc/Node types unavailable locally |
| 2026-12-17 / E21 | verified / `471411c` + diff | `sdk/http.mts` requires validated discovery/capabilities and refuses missing features before fetch; `extension_control.rs` proves grant feature subset discovery, fail-closed absent operations, no provider dispatch, no token/principal/project/path/endpoint/credential/foreign-project disclosure | R P: `cargo fmt --all --check`, `cargo clippy -p nxa-server --all-targets --locked --offline -- -D warnings`, `cargo nextest run -p nxa-server` 295 passed; headless/wire 210 passed via `cargo test` (nextest stalled in dyld on external volume); node 25 passed; tsc unavailable |
| 2026-12-17 / E22 | verified / `471411c` + diff | Development-only `scripts/generate-types.mjs` deterministic from revision-1 schema; committed `sdk/protocol.generated.mts`; runtime `validate.mts` used by browser adapter; no npm/release dependency or embedded asset | S D: generation check passed, two generations identical (32,997 bytes), node suite passed, no release manifest/package reference; generation tooling stays outside Rust build |
| 2026-12-17 / E23 | verified / `471411c` + diff | `Operation::RunObserve` + discovery feature; `server.rs` scoped SSE `GET extensions/v1/sessions/{s}/runs/{r}/events` using `Projection`/ordered receiver, shared single-reader slot, recheck before headers/each event, revocation closes without terminal, no text/prompt leak; `sdk/http.mts` observe/create/submit/snapshot/cancel with validated cursors/terminal, split-frame parser, abort, browser import check; contract 07 sections 5/6/8 | S P: `cargo fmt --all --check`, `cargo clippy -p nxa-server --all-targets --locked --offline -- -D warnings`, `cargo nextest run -p nxa-server` 297 passed; node 28 passed; focused SSE live/revocation tests passed; headless/wire 210 passed earlier with unchanged crates; tsc unavailable |
| 2026-12-17 / E24 | verified / `471411c` + diff | `control.rs` adds `queue.add`, `run.steer`, `session.restore` operations + canonical digest schemas; `server.rs` scoped queue/steer delivery with explicit feature checks, run quota reservation, grant-tagged queue withdrawal on revoke/expiry, explicit restore requiring saved-session project binding and fresh grant-owned live runtime, no live takeover; usage remains projected only via `run.observe`; `sdk/http.mts` queue/steer/restore with feature gating; schema/fixtures updated; contract 07 sections 5/7 and README updated | S P C: `cargo fmt --all --check`, `cargo clippy -p nxa-server --all-targets --locked --offline -- -D warnings`, `cargo nextest run -p nxa-server` 300 passed, `cargo nextest run -p nxa-cli` 10 passed, node 28 passed, generation check passed, headless/wire 210 passed earlier unchanged; focused queue/steer/usage/revocation/restore tests pass; tsc unavailable |
| 2026-12-17 / E25 | verified / `471411c` + diff | `manifest.mts` built detached closed snapshot reading own fields once, immutable `RIGHTS` array + private allowlist, dense-array/duplicate/prototype checks, `CommandRegistry` captures validated digest/manifest/handler snapshot and prevents adaptive getter substitution; `manifest.test.mts` covers closed shape, malicious input, unload replacement; `distribution.test.mts` guards separate distribution + static host/disabled third-party activation; design 17 example reconciled | S V: manifest tests 4 passed, full node suite 32 passed, generation/diff checks clean; fresh E25 re-review PASS (no blocking defects; reviewer corrected count bookkeeping to 4/32); tsc unavailable locally; residual: raw JSON duplicate-key parsing is loader-level, third-party activation remains disabled |
| 2026-12-17 / E26 | verified / `471411c` + diff | Independent SDK/host review after 3 rounds fixed steering bypass, retained-legacy/scoped SSE isolation and repeated observe 409, browser SSE coalesced-frame limit + source cancellation, non-Unix cfg(test) signature, durable QueueAdd correlation, baseUrl normalization, stale docs, and concurrent legacy/scoped attach race (after-lock recheck + deterministic unit test); verifies separate distribution, two-client coexistence, legacy compatibility, static host/disabled third-party activation, cost measurement | V M C: fresh E26 re-review PASS (no confirmed defects); `node --test extensions/*.test.mts` 32, `cargo nextest -p nxa-server` 305, `cargo nextest -p nxa-cli` 10, fmt/clippy/generation/diff pass; headless/wire 210 earlier unchanged; release-package 4,415,232 B (+33,152 vs E10–E17, deps 18+57 unchanged); tsc/DMG/RSS/latency/non-Unix unmeasured |
| 2026-12-17 / E27–E31 | verified / `471411c` + diff | E27 versioned criteria/evidence README spec + bounded/malformed review checks (`evidence.mts`); E28 `verifier.mts` + runtime admission integration `nxa-integration/tests/coding_verifier.rs` covering pass, approval denial/read-only denial, uncertain effect, truncation, missing/cancelled; E29 explicit reviewed `rotate` in `host.mts` (fresh session/request, bounded history, no grant transfer) + integration test/README; E30 per-turn final usage accounting + unknown/hard-budget refusal tests/README; E31 separate `ReviewAuthorization {grant, reviewer}` membership + interrupted/failed check non-override tests/README | S R P: Node full suite 38 passed; `cargo clippy -p nxa-integration --all-targets` passed; coding_verifier 5 passed; `cargo test -p nxa-runtime --lib merge_final_usage` 5 passed; integration.test 7 passed; goal/evidence/protocol/verifier focused tests pass; headless/wire parity unchanged (crates untouched); tsc unavailable |
| 2026-12-17 / E32 | verified / `471411c` + diff | Task 20 two-project conflict/cancellation/restart trace and docs/measurements disabled-extension current build (ready 2.484/2.765 ms, idle RSS 3264/3280 KiB, submit 0.206/0.258 ms, active RSS 4144/4208 KiB, executable 4,415,232 B); fixes: closed truncated false and review authorization/keys, non-completed attempts excluded from repeat/no-progress/prompt answers, verifier bridge authorized review grants, capabilities query 400, explicit live-takeover restore 409 test, rotate refuses at observed maxTokens ceiling with zero-request integration test, README inference warning includes rotate with source guard, complete malformed authorization shape tests, schema-valid noSlots exhausted-slot regression with pre-invoke parse check | V M C: fresh E32 final review PASS (no confirmed defects); node 39 passed; nxa-server 305 passed; nxa-cli 10 passed; coding_verifier 5 passed; runtime merge_final_usage 5 passed; fmt/clippy/generation/diff clean; release-package 4,415,232 B unchanged; residual limits documented in task 20 |
| 2026-12-16 / E20–E25 | superseded / `471411c` + diff | Historical partial slice from `0b70294`/`471411c`; completed and verified by the E20–E25 rows above | Superseded evidence; no open schema/SDK/manifest claims remain |
| 2026-12-16 / E27 | superseded / `471411c` + diff | Historical evidence helper slice; completed and verified with E28–E31 above | Superseded by E27–E31 verified row; runtime verifier and reviewer authorization implemented |
| 2026-12-17 / extension crate extraction | verified / branch `feat/extensibility-e01-e32` | Created `crates/nxa-extensions` (`control`, `observation`, `protocol` with closed body parser/route/error mapping) and moved control/observation tests; `nxa-server` depends on it, keeps only HTTP/SSE adapter in `src/server/extension.rs`; `nxa-headless` unchanged and still never installs scoped control; durable failure hook enabled only via dev-dependency `test-hooks` feature | R: fmt + Clippy `-D warnings` for both crates + `cargo nextest -p nxa-extensions` 45 passed + `cargo nextest -p nxa-server` 263 passed; structured data/contracts updated; release-package 4,398,688 B (-16,544), workspace deps 19+57 (external 57 unchanged) |

On restart compare this record to the current diff and available evidence.
If a process or side effect may still be live, determine ownership and
outcome first. Do not repeat uncertain operations, steal locks or count a
partial check as passing. Resume at the first unverified step, not the
beginning of the phase. If the required environment is missing, record
`blocked` with the exact missing evidence and continue independent items.
