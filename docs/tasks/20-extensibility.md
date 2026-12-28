# Task 20: extensibility through runtime contracts

**Status: initial vertical slice verified locally, 2026-12-16.** M5 in [task 08](08-architecture-migration.md)
is demand-driven. The first consumer is a bounded, explicitly activated Goal,
not a framework migration. See [design 17](../design/17-extensibility.md),
[contract 07](../contracts/07-extension-control.md) and the
[decision log](../design/decisions/02-extension-boundary.md).

For an implementation session, start with the
[Coding Agent runbook](21-extension-agent.md). It tracks individual items
under 5b.1–5b.4. This file remains the phase and acceptance record.

## Delivery graph and gates

Each row depends on the named predecessors. Checkmarks mean demonstrated
within the named scope, not approval of all future work.

| Phase / item | Depends on | Deliverable and exit evidence |
| --- | --- | --- |
| [x] 0a Inventory | — | Trace both transports to one runtime, identify authority and persistence gaps; check current source against contracts, fixtures and clients. |
| [x] 0b Baseline | 0a | Record an offline integrated build, main payload, Web resources, dependencies, timings and RSS before modifying the executable. |
| [x] 1a Boundary | 0a | Decide what stays trusted, document alternatives, attack paths, reuse and independent distribution. |
| [x] 1b Contract | 1a | Map v1, gaps, capability negotiation, sequencing, redaction and recovery; specify the Goal verifier and interruption cases. |
| [x] 2a Safe discovery | 0b, 1b | Advertise existing `submit.read_only` support; exercise denial over real pipes and preserve parity and legacy fixtures. |
| [x] 2b SDK profile | 2a | Typed private-child adapter; fail closed before submit on missing capability, on correlation loss or malformed output. |
| [x] 3 Reference host | 2b | Static command, operator-only activation, one owned child and state writer, bounded shutdown. No third-party code loading. |
| [x] 4 Goal | 3 | Independently verify a constrained test-selection plan. Demonstrate corrective follow-up, stop, budget, cancellation and fresh authorized recovery with a loopback model. |
| [x] 5a Validate | 4 | Compare package and host costs; review negative tests and future Supervisor/client fit. Publish exact scope and gaps below. |
| [x] 5b Wider API | 5a, separate security review | Resolve shared principal, grants, receipts and event multiplexing before shared control; prove cross-transport fixtures and old peers. |
| [ ] 6 Expansion | 5b and actual demand | Trial Supervisor traces, context contributions and declarative views independently. A full workbench, dynamic host and other SDK languages each need their own budget and trust review. |

## Execution record

- 2026-12-16, base `46e72a5`, clean local tree. Inventory found an implemented
  interactive Headless, per-run read-only enforcement but no advertised bit,
  broad Server bearer authority, one SSE consumer and no durable submit
  receipt. Selected a private child and conservative interruption handling.
- Baseline: macOS arm64 integrated offline build; the installed Swift headers
  declare `SwiftBridging` twice. A temporary `SWIFTC` wrapper used `-vfsoverlay`
  to hide only the duplicate `module.modulemap` during this compile (the maps
  differ only in copyright). No system files changed. Signing, the image
  threshold and image verification ran in the unmodified packaging script.
- E1–E4 selected for the pilot. Goal takes a user-supplied coverage matrix
  and a maximum number of tests; only a JSON selection of unique listed tests
  covering every label within that cap passes. A verified selection is not
  evidence that tests ran. Disconnection disarms the driver, retaining charged
  intent for explicit review. No access to an existing project is required.
- 2a: one extra `ready.capabilities` name. Wire v1 and runtime behavior are
  unchanged. The new Headless regression requests a mutation in a neutral
  profile with `read_only:true` and observes `Denied/NotStarted` without a
  prompt. Existing parity tests exercise approved, denied and cancelled cases.
- 2b–3: SDK validated against the canonical fixture corpus and an integrated
  child. The Rust model-request fixture describes **summary** work, not a
  task answer. Keep an explicit negative case. Runtime text can be dropped
  before sequence allocation; require the terminal snapshot even on a
  contiguous stream. The host owns I/O and the policy receives only data.
- 4: integration exposed two lifecycle hazards: unread stdout could hold
  child cleanup open after an oversized answer, and a signal sent without
  waiting for acknowledgment raced the next submission. Close unused stdout
  on termination and test the pause boundary with an acknowledged signal.
  The oversized-output test now proves disarm, stale-review refusal and
  fresh-session continuation without inventing a prior outcome.
- 5a: [local measurements](../measurements.md#task-20-external-goal-pilot)
  passed the existing package gate. The optional Node host's measured memory
  makes it unsuitable as an always-on component. Reuse one application
  process for future scheduling only after proving owner isolation.

## Reproduce and accept the pilot

Start in a clean trusted checkout. Use the default features and run Cargo
commands sequentially per [testing](../testing.md). The optional Node steps
require a compatible local Node installation, not a new build dependency.

```sh
cargo fmt --all --check
cargo nextest run -p nxa-headless -p nxa-wire --locked --offline --status-level fail
cargo clippy -p nxa-headless -p nxa-wire --all-targets --locked --offline -- -D warnings
cargo nextest run -p nxa-cli --locked --offline --status-level fail
cargo build -p nxa-cli --locked --offline
node --test extensions/sdk/typescript/tests/*.test.mts extensions/apps/goal/tests/*.test.mts
PYTHONPATH=extensions/sdk/python/sdk python3 -B -m unittest discover -s extensions/sdk/python/tests -p 'test_*.py'
git diff --check
```

For the package path, build into a new empty directory using
`CARGO_NET_OFFLINE=true sh scripts/package-macos-dmg.sh OUT`, then run
`NXA_TEST_BINARY="$PWD/OUT/nxa.app/Contents/Resources/nxa" node --test extensions/apps/goal/tests/integration.test.mts`.
Use the same profile, platform, warm-up policy and workload on both revisions.
Do not point tests at a real provider. See the [TypeScript/Goal guide](../../extensions/apps/goal/README.md)
for the operator flow and TypeScript check.

| Acceptance question | Local evidence / scope |
| --- | --- |
| Can NXA and existing clients run independently? | 210 Headless/wire and 10 CLI tests passed. Includes HTTP/stdio parity, current and legacy frames, scripted and live-loopback one-shot, Server validation and packaged-style TUI PTY fixtures. No new Rust dependency or Web asset. |
| Can an application use the contract without private Rust APIs? | `extensions/sdk/typescript` uses JSON lines only. Four protocol tests cover negotiation, reordered acceptance, malformed frames, foreign identity, loss, truncation and sensitive events. Strict TypeScript check passed with local TS 7.0.2 and Node 22 types. |
| Do goals require independent evidence and bounded termination? | Four policy/state tests and six process tests. Real child, loopback model, two distinct run IDs in one session, feedback on missing coverage, repeat/stagnation, slot limits, unknown usage and a deadline during a held request. |
| Are recovery, disable and revocation honest? | No activation by creation/status or missing grant. Pause then reauthorize, cancel held work without reporting a terminal, reject stale recovery, retain unknown attempt, refuse competing writer, wrong state version and symlinked state. No extension installed in the core. |
| Are security invariants tested? | Pilot enforces read-only capability, strict empty workspace, no tool network, no approve path, no full event forwarding. Tests include runtime mutation denial, no leaked fixture credential and rejection of spoofed/privileged input. No hostile-code containment or shared-server authorization claim. |
| Are costs justified? | Signed local DMG 1,396,389 B; payload 4,315,776 B before and after. No extra dependency or asset. Extra handshake data allows safe refusal of older peers. See the linked measurement recipe, not a cross-platform estimate. |
| Can a Supervisor or workbench use this direction? | [Trace review](../design/17-extensibility.md#7-future-fit-not-implementation) needs no new agent loop. Shared authority, concurrency, billing and browser profiles remain unproven; the following gates are required. |

Formatting, Clippy and `git diff --check` passed. All 14 optional tests
passed with the integrated candidate. All six process cases also passed
against the debug multicall binary. A separate local PTY smoke delivered
Ctrl-C during a held loopback request and observed acknowledgment, completion
of that run and a paused Goal. Local links and JSON examples were checked.
Linux/Windows, Finder launch, real paid inference, hostile third-party
isolation, whole-workspace and ignored tests were not part of this slice.

## Cost gates

- **Established:** keep the macOS DMG strictly below 1,474,560 B; investigate
  at 1,450,000 B. Retain the [interactive startup target](../design/decisions/00-project-foundation.md)
  of 100 ms under its own workload. Do not substitute pipe readiness.
- **Pilot:** zero default dependency or embedded-asset growth, no host
  startup, no extra per-event fields or callbacks inside Rust. Investigate
  any change beyond 4 KiB in the packaged executable or 1 KiB compressed.
  These are review triggers, not newly accepted release thresholds.
- **Proposed future review:** compare warm p50/p95 ready, submit and event
  throughput, idle/active RSS and subscriber saturation on the same host.
  Investigate >10% median latency growth or >256 KiB additional median host
  RSS with extensions disabled. Repeat on an independent sample before
  attributing changes. Measure optional process trees separately, including
  activation and a slow reader; reject unbounded growth or loss of control
  delivery regardless of mean latency. Measure actual Linux and Windows
  archives independently before rollout.

## Compatibility, rollout and next work

1. **Ship independently if approved.** Old clients ignore the added
   capability. A new pilot refuses an old or mismatched child before
   submission; upgrade the paired binary explicitly. Do not silently drop
   `read_only`, retry with Server, or fall back to scripted execution.
   No config, HTTP, plugin manifest, session format, TUI or Web migration.
   To roll back, disarm the host, reconcile pending work and use the prior
   client/binary. Keep Goal state separate and inactive.
2. **5b.1 — principal boundary** (requires 5a): prototype a trusted issuer
   outside model reach; settle subject/digest binding, grant expiry, target
   checks and revocation at admission and deferred dispatch. Prove with two
   projects and adversarial cross-target, changed model, revoked queue and
   approval-bypass tests. No sharing the server-wide bearer. Stop here if
   the operator or isolated worker trust boundary cannot be established.
3. **5b.2 — reliability** (requires 5b.1): implement bounded operation
   receipts, epoch floors and subscription reconciliation. Inject death
   before/after admission and publication, retention overflow, duplicate
   IDs with different input, terminal loss, slow readers and partial saves.
   Prove no uncertain write is replayed and a valid client can still cancel.
4. **5b.3 — schemas and applications** (schema inventory can start after
   5a; shared mutations require 5b.2): publish negotiated discovery, derive
   types, add browser-safe HTTP and process adapters. Compare normalized
   outcomes with existing parity fixtures and old/new client pairs. Extend
   separate trusted approval, queue, steer, explicit restore and usage
   surfaces only when supported. Verify no credentials in ordinary events,
   logs or scopes. Exercise existing Web/TUI/desktop clients and package
   gates on each supported platform before promoting a stable revision.
5. **5b.4 — deeper Goal** (requires 5b.2–3): test scoped verification tools,
   immutable evidence, independent reviews, interrupted operations,
   context rotation, accurate turn receipts and spend reservations. Block
   on missing evidence, grants, hard budget support or uncertain effects.
### 5b execution checkpoint (2026-12-16)

- E01/E02/E19 are recorded in Decision 02 and contract 07. The default
  experimental adapter is installed only through a trusted `Server` API, never
  a CLI flag or model tool. It validates project/model binding, installation,
  exact expiry, revocation, session-instance ownership, read-only mode, quotas
  and bounded receipts. Foreign projects, approval/admin paths and
  model/mode/queue/steer elevation outside explicit operation grants are denied
  before runtime dispatch.
- E03–E09 are verified; independent E10 review passed after fixing
  cross-principal receipt starvation, interrupted-receipt handling, revocation
  reconciliation visibility, reclaimed-target replay, and exact live
  session-instance ownership against legacy restore.
- E11–E18 are verified with independent E18 review PASS after fixing
  cross-scope expiry, full-event duplicate hashing, sequence/cursor
  reconciliation, exact path/lock/0700 checks, closed cancel body,
  busy-submit correlation and atomic receipt bounds. Normalized digest/typed
  canonical requests, per-scope bounded receipts with persistent floors and
  tombstones, optional host-selected durable ledger, failure/degraded
  reconciliation and bounded observation fan-out/reconnect are in place.
  Release-package integrated executable measured 4,382,080 B vs prior
  4,315,776 B (+66,304 B; dependency tree/assets unchanged, above the 4 KiB
  review trigger and investigated in measurements). E20 revision-1 schemas,
  conformance fixtures and independent compatibility review (E20), scoped
  discovery fail-closed checks (E21), deterministic types/runtime validation
  (E22), browser HTTP/SSE observation and adapters (E23), queue/steer/usage and
  explicit bound restore (E24), the closed manifest/unload boundary (E25), and
  the independent SDK/host review (E26) are verified; E27–E31 Goal work is
  verified and E32 independent end-to-end review recorded PASS in task 21.
  No Supervisor or UI work starts from this checkpoint; phase 6 needs a new
  concrete consumer and separate budget/trust review.

### E27–E32 Goal trace and remaining limits (2026-12-17)

- **Two-project conflict trace.** Two scoped grants for `project-1` and
  `project-2` coexist on one server with a legacy bearer peer
  (`two_scoped_clients_and_a_legacy_peer_coexist_without_cross_access`); each
  owns an independent session/run, cross snapshot/observe/cancel is refused and
  discovery leaks no foreign project. The shared saved-session conflict is
  closed by project binding: `project-2` cannot restore a session bound to
  `project-1`, while the bound owner restores once, refuses live takeover and
  digest-conflicting replay, and owns the restored runtime
  (`scoped_explicit_restore_requires_binding_and_restores_owned_session`).
- **Cancellation and revocation.** Gated cancellation/revocation in
  `gated_run_cancel_and_revocation_cut_off_later_snapshot_delivery` refuses
  duplicate busy submits without borrowing run correlation, cuts off later
  snapshot/observation delivery after revocation without fabricating a
  terminal, and never refunds or invents effects. Queued scoped follow-ups are
  withdrawn before dispatch on revocation; unconsumed scoped steering expires
  instead of creating an unscoped writable follow-up.
- **Restart and recovery.** `durable_extension_finish_failure_returns_uncertain_and_recovers_without_retry`
  reopens the single-writer private ledger after a post-dispatch finish failure
  (HTTP 503 uncertain outcome), recovers run correlation, reconciles explicitly
  and proves one actual dispatch with no privacy canary in the ledger/error.
  Goal tests cover pause/restart without grant transfer, lost-evidence
  recovery in a fresh session/request, and explicit reviewed context rotation
  with unchanged bounded history and no remaining-slot bypass
  (`extensions/apps/goal/tests/integration.test.mts`).
- **Evidence and verification.** Versioned criteria/evidence bind exact
  project, revision, verifier, run and call; stale, model-asserted, truncated,
  missing and interrupted results fail closed. A separately authorized reviewer
  grant cannot override a failed required check. A deterministic coding
  verifier is exercised through real runtime tool admission
  (`crates/nxa-integration/tests/coding_verifier.rs`): approval grants yield
  host-observed complete success; denial/read-only admission execute nothing;
  uncertain effects and truncated output are recorded honestly and cannot pass;
  cancellation/no-tool leaves no passing evidence.
- **Accounting.** `maxTokens` remains observed per-run final input+output
  accounting, never provisional/cache double counting; unknown usage blocks
  further work, hard-budget fields are rejected rather than presented as a
  guarantee, and no reservation/hard spend limit is claimed.
- **Disabled-extension measurements.** Current integrated release-package
  binary is 4,398,688 B after extracting the transport-neutral extension domain
  into the `nxa-extensions` crate (-16,544 B vs the 4,415,232 B pre-extraction
  build; workspace deps 19+57, external deps 57 unchanged); local
  disabled-extension startup ready p50/p95 2.484/2.765 ms, idle RSS
  3,264/3,280 KiB, active approval RSS 4,144/4,208 KiB. DMG compression,
  browser-engine checks and cross-platform measurements remain unmeasured.
  Full evidence and limits are in
  [measurements](../measurements.md#task-20-e32-disabled-extension-measurement-local-check)
  and the extraction record immediately below it. `nxa-headless` keeps its
  separate v1 stdio profile and does not install the server scoped adapter.
- **Remaining limits.** Grants/tokens remain memory-only; durable ledger is
  Unix-only and host-opt-in; observation is single-reader with no durable
  replay; third-party activation remains disabled pending separate isolation
  validation; live paid inference and Windows/Linux durable behavior were not
  exercised. E32 independent end-to-end review PASS is recorded in task 21
  (no confirmed defects); phase 6 requires a new concrete consumer and separate
  budget/trust review, and no Supervisor or UI work starts automatically.

6. **6 — demand gates:** demonstrate two independent goals with conflicting
   resources, deterministic dependency ordering and restart reconciliation
   before Supervisor work. Require evidence-quality evaluations before
   context injection. Require inert-rendering, no privileged bridge, SDK
   parity and separate distribution before UI expansion. No automatic
   installation, marketplace or third-party activation as a side effect.
