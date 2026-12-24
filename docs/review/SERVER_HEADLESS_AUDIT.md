# Server / Headless shared-capability audit

**2026-12-24 · Source snapshot `c8ebf03` · Static review, not an accepted design.**

Server and Headless already run the same agent loop. They independently decide
how to build a session, bind a model, register Helpers and admit work. The goal
of convergence should be **one implementation of each shared decision, with
explicit host capabilities**. Keep both transports and their process boundaries.
Moving code must not silently grant the TUI, an SDK or an extension new powers.

**First actions:** close the process-local write coordination gap, bound the
stdio run registry, and make Helper waits respect the claim deadline. Then
consolidate session assembly and Helper controls. Automatic follow-ups need
a client adoption contract before they can ship over stdio.

## Scope and evidence

Compared the HTTP route table, scoped extension entry point and SSE delivery
with every operation dispatched by interactive `nxa-headless --stdio`, following
both through Bootstrap, Runtime, tool registration and storage. Checked the TUI
caller, in-process comparator, manifests, protocol and test sources. This is
not a live concurrency test, platform certification or binary-size measurement.
Line links refer to the snapshot; function names identify the corresponding
code after moves.

| Short name | Source and entry points |
| --- | --- |
| S | [Server CLI](../../crates/nxa-server/src/cli.rs), [Server routes](../../crates/nxa-server/src/server.rs#L2399), [Route](../../crates/nxa-server/src/server.rs#L5917), [scoped extension adapter](../../crates/nxa-server/src/server/extension.rs) |
| H | [Headless CLI](../../crates/nxa-headless/src/cli.rs), [handshake](../../crates/nxa-headless/src/stdio.rs#L569), [process_op](../../crates/nxa-headless/src/stdio.rs#L1232), [wire operations](../../crates/nxa-wire/src/envelope.rs#L107) |
| B | [Launch and stores](../../crates/nxa-bootstrap/src/lib.rs), [session tools and providers](../../crates/nxa-bootstrap/src/session.rs), [workspace instructions](../../crates/nxa-bootstrap/src/instructions.rs), [delegation](../../crates/nxa-bootstrap/src/delegation.rs) |
| R | [Runtime](../../crates/nxa-runtime/src/runtime.rs), [delegation and claims](../../crates/nxa-runtime/src/delegation.rs), [file ownership](../../crates/nxa-tools/src/ownership.rs) |
| Clients | [TUI backend](../../crates/nxa-tui/src/backend.rs), [development in-process backend](../../crates/nxa-tui-local/src/lib.rs), [application operation map](../contracts/07-extension-control.md#2-application-operation-map) |

The separate [live one-shot path](../../crates/nxa-headless/src/one_shot.rs)
uses configured selection and a read-only, tool-free single submission without
history. Keep its output, shutdown and exit semantics separate. Scripted fixtures
are not production fallbacks. Neither the in-process TUI nor one-shot mode is
a third production session service.

### Authority for the merge

- [Task 17](../tasks/17-shared-engine-bootstrap.md) establishes one engine,
  two adapters. D1 requires process-local mutation coordination; D2 and D3
  share adapter admission and credential resolution, **not** binding time.
  D4 coordinates configuration updates. D5 introduced the in-process seam.
  Its [compatibility matrix](../tasks/17-shared-engine-bootstrap.md#compatibility-matrix)
  explicitly preserves different host grants.
- Use [Task 22](../tasks/22-append-only-session-store.md) and the current
  store openers for macOS/Linux, not Task 17's historical two-store snapshot.
  [Windows storage](../tasks/22w-windows-session-store.md) has separate gates.
- [Command/events](../contracts/03-command-events.md), [stdio v1](../contracts/06-stdio-protocol.md),
  [extension control](../contracts/07-extension-control.md), [inbox](../tasks/13-session-prompt-queue.md)
  and [Edit Helpers](../tasks/15-writable-helpers.md) constrain compatibility.
  Proposed extensions below require a decision and contract update before rollout.

## Capability inventory

**Shared** means a common implementation exists for the decision named;
**split** means both paths still implement part of it; **host** means the
difference has a lifecycle, product or trust-boundary reason. A missing wire
operation does not imply a missing Runtime feature.

| Area | Server | Interactive Headless | Disposition |
| --- | --- | --- | --- |
| Startup and settings | `load_configuration`, `resolve_launch`, Server profile, listener and authentication | `load_configuration` with TUI profile, option checks, private pipe handshake and limits | Shared loader; split effective execution checks. Keep flags, profiles, diagnostics and exits local. |
| Trust and identity | Loopback, HTTP Host/Origin, token, desktop login, session ownership | Private host-launched process, negotiated operations, opaque child-issued IDs | Host. Neither handshake nor session ID grants tool access. |
| Projects | Catalog/default binding, browse/pick/add/rename/remove, optional removal of saved sessions | Startup workspace, optional create root, `project.complete` bounded scan | Host selection; pass one validated effective root to shared tools, instructions, Helpers and history binding. |
| Session lifecycle | `build_session`, pending admission, restore/rebind, idle reclamation, external owners | `create_session`, `assemble_session`, `CreatePlan::build`, pending reservations, explicit idle close, EOF | Split assembly and admission invariants; keep owner-specific expiry and cleanup. |
| Main provider and Free | Session selection, authenticated Free, conflicting submit refused, adapter refreshed at launch | Session default plus `submit.model`, `prepare_live_run`, `LiveRunProvider`, accepted-run freeze | Shared `select_provider` / `free_provider`; keep binding lifetime, discovery cache and credential source explicit. |
| Context and reasoning | Deferred discovery, provider settings, thinking updates | Per-run protocol, context discovery, summary streaming, local reasoning switch | Shared R context reduction and provider adapters. Preserve model-specific limits and replay policy across switches. |
| Workspace instructions | Workspace plus image and Helper notes | Workspace plus explicit-collection note | Shared B loader; derive additional instructions from installed capabilities. |
| Tools and policy | B tools plus eligible local plugins, ownership and launcher options | B tools; no plugin registration; no ownership table supplied | Split. Fix D1 before sharing writable controls. No widening of strict or read-only paths. |
| Containers | B allocation-aware tools, catalog/managed allocation where configured | Validates workspace and images, ordinary B container tools | Shared tool implementation; host owns allocation, cleanup and available features. Neither offers container Helpers. |
| Windows | Native read tools, gated Beta command and desktop policy, managed configuration | Separate project config handling; passes no Beta command or desktop flag | Host/platform. Feature unification is not authorization. |
| Submission | `submit_run_scoped` → `launch_run` → `submit_task` or typed child follow-up | `submit` serializes preparation, calls R `submit` or `submit_with_skill`, then accepts/discards binding | Split. Share typed admission and cleanup; retain request identities and reply mappings. |
| Approvals | Once, session directory, run tool, session tool, deny | Once, session directory, deny | Shared R checks on the exact run/call/approval. Additional scopes require negotiated operations. |
| Cancel and snapshot | Session/run routing, HTTP status and snapshot projection | Active or last run lookup, typed replies, wire snapshot | Shared R state; keep stale/finalized distinctions and per-transport encoding. |
| Helper controls | `exploration::Controls`; conditional Explore, Propose, Edit and preview | B `Controls`; requested Explore and Propose only, explicit await, no preview op | Split schemas, validation, child selection, wait and receipts. See findings below. |
| User input during runs | Steer, FIFO queue, retry identity, list/remove/start, pause and resume | Direct submit; no corresponding inbox operations | Shared R busy/steer primitives; S owns scheduling. Client draft retention is not an inbox. |
| Automatic child delivery | Eligible Explore can steer or queue a typed follow-up | Always `Await` | R supports claim and steering; host must own late results and client adoption. |
| Side questions | `Route::SideQuestion` calls R `side_question` | No operation | Host exposure; keep separate usage, no tools or main-run continuation. |
| Images | Stage attachments, project image reads, bind drafts to submission | Wire submit carries images, no staged-upload or image-serving routes | Share bounded model input; keep draft IDs, authorization and file serving local. |
| Skills and plugins | Skill list/preview/submit; local plugin management and registration | Skill list/preview/submit; no plugin management | Shared Skill catalog, split loading. Keep plugin installation and command grants host-controlled. |
| History | Opt-in store, project binding, list/page/read/delete, project import, desktop selection and restore | Optional history, scoped TUI source, list/restore/status/legacy import/delete | Shared store and R restore; project import and legacy data import are different operations. |
| Config and usage | Provider/model CRUD, catalog, favourites, thinking, run attribution | Safe snapshot/reload, record-use, show-reasoning | Shared locked file update where configured; separate mutation rights, managed stores and failure reporting. |
| Events and delivery | SSE attachment, retained pending events, reconnect, subscriber and scoped drain rules | Ordered forwarder, bounded writer, stall watchdog, shutdown barrier | Shared event meaning and sequence, not acknowledgement, buffering or disconnect semantics. |
| Observation and control | HTTP health, logs, scoped grants/receipts/revocation and projected observation | `diagnostics.status`, local log, private SDK commands | Host. Do not import the HTTP extension control plane into stdio. |

## Findings and merge blockers

### 1. Development mutations do not share ownership in stdio

**Confirmed wiring gap against D1.** [S](../../crates/nxa-server/src/server.rs#L2053)
and [in-process TUI](../../crates/nxa-tui-local/src/lib.rs#L871) supply a
`MutationOwnership` table. [H](../../crates/nxa-headless/src/stdio.rs#L2222)
supplies `None`. [B](../../crates/nxa-bootstrap/src/session.rs#L174) passes the
option through to Unix development tools. This affects ordinary participating
writers and patchers even before Edit Helpers exist. It does not prove a
particular lost write. The table does not lock arbitrary commands, plugins,
external editors or other processes.

Own one table in the backend shared state and use it for new and restored
sessions and future `EditProject` leases. Test two sessions against the same
entry under a held claim, disjoint targets, cancellation and successful reuse
after drain. Do not confuse session-store writer leases with file ownership.

### 2. Run retirement must be bounded before automatic runs

**Confirmed retention path.** [H `ActiveState`](../../crates/nxa-headless/src/stdio.rs#L815)
inserts every terminal ID into `finished`. Only `register` removes that ID.
This handles finish-before-register, but on the normal register-before-finish
path a unique ID stays until process exit. [Terminal forwarding](../../crates/nxa-headless/src/stdio.rs#L2280)
also releases the per-run adapter. Count retained IDs, not just active runs.

Retain an early terminal only while its admission can still register. Test
both orderings and many sequential runs with a bounded high-water assertion.
Also exercise concurrent `close_session` and submit: close checks the active
set separately from removing the session, while submit holds an entry and its
own submit lock. Verify that a close racing preparation cannot orphan accepted
work. This interleaving is a test target, not a reproduced failure.

### 3. Two Helper implementations differ at the claim boundary

[S controls](../../crates/nxa-server/src/exploration.rs) and
[B controls](../../crates/nxa-bootstrap/src/delegation.rs) each implement tool
schemas, role parsing, child model selection, credential lookup, proposal
verification, result formatting and output budgets. They differ in more than
the set of roles:

- S uses a bound parent plus current config and allowlist; H resolves through
  [the accepted run's parent snapshot](../../crates/nxa-headless/src/stdio.rs#L1946).
  S excludes Free at registration; H registration checks live/local/requested
  state, not that specific provider exclusion. Registration does not prove
  that a requested child model can resolve. Test Free, missing credentials,
  disabled models, reload and explicit thinking before reconciling policy.
- [S waits with a deadline](../../crates/nxa-server/src/exploration.rs#L360).
  [B spawns a future and times out the receiver](../../crates/nxa-bootstrap/src/delegation.rs#L317)
  while calling [R's unbounded await](../../crates/nxa-runtime/src/runtime.rs#L2322).
  A timed-out receiver does not stop that future from later claiming a result.
  Test late completion and a second await deterministically. Pass the deadline
  to the claim itself; preserve the current-thread executor bridge. Check late
  start/cancel races separately. Never retry a possibly accepted edit.
- S can decline optional controls when construction fails; H can reject session
  assembly. Preserve and test the error policy rather than silently choosing
  one fallback. Use one role parser, proposal verifier, budget check and
  serializer, with host inputs for the parent binding and permitted operations.

### 4. Helper availability has four different meanings

`ready.helpers` advertises protocol support. `session.create.helpers` requests
registration. `result.helpers` reports installed tools. Per-run authority and
child model availability are additional checks. `writable` in H is derived
from non-fake tools; it is **not** `writable_helpers`.

[TUI creation](../../crates/nxa-tui/src/backend.rs#L995) requests Helpers only
with a selected model, tools root, local execution, non-demo mode and capable
peer. Its notice collapses no request, old peer and refusal into “Helpers are
unavailable in stdio mode”. A later `submit.model` on that same session does
not rebuild the tool list. [H restore](../../crates/nxa-headless/src/stdio.rs#L2713)
explicitly assembles with `helpers = false`; [TUI adoption](../../crates/nxa-tui/src/backend.rs#L1081)
passes no initial notice. A restored session can therefore run a live model
without Helpers. These observations do not establish which path a user took.

Separate capability reporting from user-facing notices. Decide whether to
support late activation and an explicit restore request. Never restore grants
from saved history or infer Helper consent from model selection alone.

### 5. Edit is a run grant, not another registration flag

[S eligibility](../../crates/nxa-server/src/server.rs#L2209) requires Unix,
authenticated development execution, edit-capable project controls and a
valid enabled selection. [Submit](../../crates/nxa-server/src/server.rs#L4638)
resolves the eligible Build default and opt-out; [launch](../../crates/nxa-server/src/server.rs#L5108)
rechecks it. [Edit preparation](../../crates/nxa-server/src/exploration.rs#L303)
reserves space for mandatory per-file receipts before starting the child.

Share `with_helper_edit_schema`, `submit_task` authority handling and scoped
patch preparation. Keep H off by default until a trusted launcher policy,
negotiated client request, user opt-out and per-run checks are specified.
Private pipes are not a substitute for a grant. Reject read-only, strict,
container, unauthorized and stale requests. Restrict edits to assigned files;
no general write, exec, recursive delegation or inherited external grants.
Keep partial and unconfirmed effects visible after cancellation.

### 6. Steer and Queue require an owner after the parent finishes

User steering, child steering and queued follow-ups are different operations.
[R](../../crates/nxa-runtime/src/runtime.rs#L3416) can deliver a result at the
originating parent's next safe boundary. [S](../../crates/nxa-server/src/exploration.rs#L223)
defaults capable Explore to Steer; **Propose and Edit require Await**.
Late Steer and Queue use [handoff](../../crates/nxa-runtime/src/delegation.rs#L351)
and [Server inbox admission](../../crates/nxa-server/src/server.rs#L4939).
Changing B's `Await` constant alone loses the late-result policy.

1. Compete with explicit await for one atomic claim. Never steer a newer run.
2. Only a successful parent can wake a bounded follow-up. Preserve FIFO,
   capacity, expiry, pause, removal, deduplication and scope rechecks. A full
   inbox must not acknowledge a result it did not accept.
3. Use [typed child input](../../crates/nxa-runtime/src/runtime.rs#L1416),
   never a synthetic user prompt. Follow-ups are read-only and tool-free.
   Failed, cancelled or expired work must not restart after restore.
4. [Stdio v1 events](../contracts/06-stdio-protocol.md#events) are adopted
   from an accepted submit. A host-started run has no such reply. Define
   either client-mediated acceptance or a negotiated run-adoption message
   before its events, including session, origin, run ID, model, cancellation,
   usage and terminal routing. Old peers must remain explicit-only.
5. H releases parent model state at terminal delivery. Specify which model
   a late result uses across picker/config changes, revalidate eligibility
   and avoid retaining credentials in queue entries. Bound handoffs on close,
   EOF and writer failure. Browser disconnect is not child EOF.

## Proposed ownership after convergence

| Owner | Owns | Must not own |
| --- | --- | --- |
| Runtime and existing ports | Run transitions, policy decisions, claims, context, effects, cancellation | HTTP statuses, frame IDs, authentication, UI notices |
| Bootstrap session assembly | Effective tool plan, instructions, provider preparation, registration, store attachment, runtime construction and binding | Live session registry, sockets, pipe writers or global mutable state |
| Shared per-session logic, owned by the host | Admission transitions, bounded inbox entries and receipts, handoff acceptance and scheduling decisions | HTTP responses, extension tokens, stream locks, direct UI calls |
| Server | Authentication, project catalog, desktop handoff, scoped extension checks, HTTP/SSE, attachment staging, idle cleanup | A second implementation of Helper roles or run authority |
| Headless and clients | Negotiation, trusted host choices, request/run correlation, event adoption, private process shutdown and presentation | Implicit client elevation or a second scheduler |

Start with modules in existing crates. Keep `nxa-server` a test dependency
only for Headless. Separate pure inbox transitions from `PromptInbox`'s HTTP
responses, extension ownership checks, watcher threads and SSE readiness.
Return typed outcomes to each adapter. Keep the same Runtime instance per
session; do not introduce a daemon, new store format or shared network service.

## Migration sequence and exit criteria

The follow-up [Task 23 milestone](../tasks/23-unified-engine-and-platform-boundaries.md)
splits step 2 into session assembly (23B) and store resolution (23C).
Windows client integration can proceed after 23C and 22W-A through C,
independently of steps 3–6. The table below retains the audit's original
step numbering.

Each row is an independently reviewable change. Stop before changing an
external contract if the listed product decision is unresolved.

| Step | Change | Required proof before proceeding |
| --- | --- | --- |
| 0 | Pin current behaviors and baseline artifacts | Compare equivalent inputs and assert intentional differences; record existing failures separately. |
| 1 | Fix D1, run retirement and wait deadlines separately | Controlled cross-slot conflict, both terminal orderings, timeout without claim, cancellation and clean shutdown. |
| 2 | Extract common session construction and provider preparation | New/restore, no-model onboarding, Free, override, disabled model, credential failure, Skill, strict/Plan, container failure and storage failure; no leaked reservation, run or secret. |
| 3 | Consolidate Helper controls with existing capability sets | Golden schemas and tool calls for Explore/Propose, invalid arguments, stale proposal, model allowlist, expired waits and receipt budgets. Preserve S Edit and H explicit-only behavior. Remove duplicated code. |
| 4 | Extract bounded inbox transitions behind S first | Preserve HTTP retries, ordering, approval waits, late child claims, full/expired queues, reconnect, extension revocation and scoped event drain. No new H operations yet. |
| 5 | Decide and version optional H capabilities | Specify late/restore registration, Edit consent, delivery, follow-up model/adoption, queue control and approval scopes independently. Update wire, clients, SDK compatibility and docs together. Test old/new pairs both ways. |
| 6 | Enable approved capabilities incrementally | Edit with explicit collection first if approved. Ship Steer with its late-result behavior and Queue only after adoption tests. Test concurrent user submit, picker change, close, EOF and stalled output. |
| 7 | Remove superseded branches and compare packages | Both hosts use the same decision code; remaining differences have a named owner and negative test. Roll back exposure independently of shared internals. |

**Completion is not equal operation counts.** Keep HTTP management, extension
authority, launch profiles and delivery mechanics distinct. A matching host
policy, project, model, limits and request should produce equivalent tool
visibility, approvals, effects, usage and terminal outcome. A weaker host
must not gain authority by omitting a field or reusing a saved session.

## Verification plan

Existing evidence below is **test source**, not a claim that this review ran it.

- [Cross-transport parity](../../crates/nxa-headless/tests/parity.rs#L634)
  compares plain completion, denied and approved mutation, and active cancel.
  Extend its normalization with tool visibility, effects, child origin,
  claim count and terminal ordering; keep host-specific negative tests.
- [Headless integration](../../crates/nxa-headless/tests/stdio.rs) covers
  binding, restore, credentials, explicit Helpers, history, backpressure and
  EOF. [TUI tests](../../crates/nxa-tui/src/cli.rs#L12300) pin request gates
  and the current notice. Add first selection and restore-to-live scenarios.
- [Server flows](../../crates/nxa-server/tests/api_flows.rs),
  [writable Helpers](../../crates/nxa-server/tests/writable_helpers.rs),
  [extension control](../../crates/nxa-server/tests/extension_control.rs)
  and [Server unit tests](../../crates/nxa-server/src/server.rs#L8561)
  are the baseline for FIFO, cancellation, partial receipts, stale grants
  and duplicate admission. Exercise deadline and handoff races with barriers,
  not sleeps. Register new integration modules per [testing guide](../testing.md).
- Run affected package suites sequentially, including the paired Headless/wire
  suites and packaged TUI PTY parity. Check native Windows and container
  configurations separately when their wiring changes. No live provider is
  needed for deterministic contract tests.
- Compare signed multicall bytes and final compressed DMG using the same
  toolchain, assets, features and signing procedure, plus startup, idle RSS,
  peak parallel Helper use and retained state after many runs. The
  [DMG gate](../../scripts/check-macos-dmg.sh#L18) is strictly below 1,474,560
  bytes. The [published reference](../../README.md#fast-and-small) of
  1,456,938 bytes leaves 17,621 usable bytes, not a measurement of this
  checkout. Source deduplication alone does not predict package size.
