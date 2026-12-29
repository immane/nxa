# Task 26: Final core boundary and freeze

**Status: Planned. Completion releases `0.7.0`.** Keep `0.6.x` repair-only
under the [Task 25 policy](25-core-stabilization-and-modularization.md#version-and-freeze-policy).
Target the boundary changes at `0.7.0`. Do not promote the version on design
approval, prototype completion or a partial pass.

## Outcome

Ship a complete standalone agent with a small, stable extension protocol.
Keep CLI, TUI, Web, desktop, Server, Headless and basic local coding workflows
usable without an Extension Host, extra runtime or new resident process.
Keep the final signed integrated macOS arm64 DMG **below 1,474,560 bytes**.
An independent client must also be able to use the engine without the bundled UI.

The core owns execution, admission, permissions, human approval, credentials,
workspace isolation, budgets, cancellation and durable consistency. It sees
an authenticated peer and scoped requests, not a registry of extensions.
A trusted broker must preserve each installation's scope. Never give an
extension the operator bearer, approval channel or an unrestricted private pipe.

Only build a minimal external reference host and representative test clients
here. [Tasks 27+](27-external-extension-host-and-ecosystem.md) own the
production host and every product feature built on this boundary.

## Extraction and restoration

Use the [Task 29 parity matrix](29-external-feature-parity.md) during 26A–B.
Prioritize Container, Helper roles, `/btw`, plugin management, provider data,
advanced Skills, context and scheduling policies for extraction. Keep a
working Free (Auto) entry. Decide on wizard and rendering changes by measured
net savings including the replacement protocol.

Before removing any behavior, capture the baseline in 29A and prove a minimal
external replacement through public capabilities. Identify reusable Rust
modules, tests and fixtures at the recorded revision before removing them.
Separate policy from private runtime calls and list the public operations
needed by the Rust SDK for Task 28. If the proof fails, retain
the behavior or resolve the gap before freezing. At 26M publish the extraction
list, interim availability, migration instructions and test evidence with
`0.7.0`. Full production restoration is the first priority after Task 28.

## Scope of Tasks 30–32

Start Task 26 directly after Task 25. Before release, prove each reusable primitive
through the public protocol. Do not add feature-specific commands, storage,
policy or UI to the core. Only the middle column gates `0.7.0`.

| Specification | Task 26 minimal external proof | Post-freeze delivery |
| --- | --- | --- |
| [30 — Rewind](30-conversation-rewind.md) | Settle active work, select a valid history boundary, reject a stale one and verify the next model context | History picker workflow, branches, drafts and resubmission |
| [31 — Background transfer](31-foreground-to-background.md) | Transfer one eligible live process exactly once, observe completion and verify cleanup | Command selection, transfer requests, monitoring and notifications |
| [32 — Checkpoints](32-code-checkpoints.md) | Acknowledge one tracked pre-write capture, restore with authorization and reject a conflicting edit | Snapshot storage, retention, diffs and combined recovery |

The full product acceptance suites in those specifications run after the
freeze. Task 36 supplies independent client controls for all three.

## 26A–B: Inventory and feasibility

- [ ] **26A — Audit.** Close or explicitly resolve outstanding
  [Task 25 release checks](25-core-stabilization-and-modularization.md).
  Map each consumer below to existing, missing and experimental capabilities,
  transport, authority, owner and test. Start from [stdio](../contracts/06-stdio-protocol.md),
  [scoped control](../contracts/07-extension-control.md) and [tools](../contracts/02-tool.md).
  The current eight scoped operations, read-only submission and exclusive
  observation slot do not establish full coverage. Document how a shipped
  binary activates and revokes the external peer without private Rust imports.
- [ ] **26B — Measure first.** Rebuild the integrated baseline, a minimal
  bidirectional callback and the combined candidate using the same toolchain,
  features, assets, signing and repack settings. Record marginal and combined
  DMG bytes, startup, idle and peak memory with and without the host in
  [measurements](../measurements.md). Report external downloads and running
  costs separately. Repeat close results. Aim to recover to 1,420,000 B,
  then 1,400,000 B if feasible, before adding the full boundary. These are
  planning targets, not measured savings. If the full image cannot fit,
  stop and review the design; a stripped engine cannot pass this gate.

Planning estimate: 40–50 person-days including validation, with substantial
uncertainty around size recovery and execution adapters. Re-estimate after 26B.

## 26C–I: Contract and implementation

The four verbs describe responsibilities, not four unrestricted RPC methods.
Names below are design requirements, not advertised operations. Reuse existing
paths and publish the exact negotiated capabilities, schemas, bounds, errors
and fixtures in the contracts before freezing them.

| Primitive | Core responsibility | External responsibility |
| --- | --- | --- |
| Observe | Ordered, authorized facts and explicit loss | Fan-out, filtering, retention, replay and notifications |
| Intercept | Pause at a defined safe point and validate a typed proposal | Order handlers and combine proposals |
| Contribute | Validate provenance, trust and budget; assemble the final request | Retrieve, rank and propose optional data |
| Control | Admit scoped operations and return authoritative receipts | Coordinate work, policy, commands and presentation |

- [ ] **26C — Freeze candidate contract.** Define discovery, revisions,
  supported versus granted operations, failure states and migration from
  current clients. Preserve existing stdio v1 meanings. Breaking changes need
  a negotiated revision, parallel fixtures and an overlap period.
- [ ] **26D — Bidirectional transport.** Prove a shipped, opt-in connection
  using existing framing where possible. Correlate concurrent requests,
  callbacks, replies, events and cancellations. Bound frames, queues, callback
  depth and deadlines. Prevent reentrant deadlocks. Disconnect must release
  resources and distinguish interrupted work from confirmed completion.
- [ ] **26E — Events and hooks.** Cover session, run, turn, model, tool,
  context, task and approval lifecycles. Support simultaneous operator and
  extension observation without competing for one reader. Specify ordering,
  gaps, snapshot recovery, terminal delivery and slow-reader behavior.
  Review entry to runs and turns, context assembly, model request/response,
  tool execution/result, tracked mutation, compaction, completion and close.
  Use events for observation; wait only where a decision is needed. Specify
  continue, deny, require approval, contribution, suggestion and bounded
  continuation outcomes per point. Failure cannot bypass a required gate or
  prevent cancellation and cleanup.
- [ ] **26F — Context.** Provide scoped reads and attributed contributions for
  instructions, documents, memory, references, tool evidence and proposed
  summaries. Enforce revision, expiry, deduplication, trust, priority and
  remaining token/byte budgets. Preserve trusted instructions, tool pairing
  and authoritative history.
- [ ] **26G — Session, run, agent and task control.** Verify create, list,
  inspect, history, restore, close, fork and safe rewind; submit, queue, steer,
  snapshot and cancel; constrained child creation, inspection, wait and stop.
  Cover [Task 30](30-conversation-rewind.md) settlement, stale-result rejection
  and context reconstruction, and [Task 31](31-foreground-to-background.md)
  supervised transfer of the same process, task inspection and cancellation.
  Bound delegation, concurrency, budgets and cancellation propagation.
- [ ] **26H — Tools, models and execution.** Exercise dynamic tool discovery,
  registration, invocation, bounded results and removal alongside Plugin v2.
  Verify model discovery, generation, streaming and cancellation, a trusted
  external provider and a trusted execution backend covering workspace I/O,
  process lifecycle and cleanup. Keep those trust levels separate from ordinary
  extensions. Prove [Task 32](32-code-checkpoints.md) capture acknowledgement
  before tracked writes and conflict-checked, separately authorized restore.
  Report gaps for shell writes and other irreversible effects.
- [ ] **26I — Authority and compatibility.** Test issuance, inspection,
  expiry, revocation and reconciliation by the appropriate principal. Bind
  grants to installation, connection, project, session instance, operations
  and quotas. Distinguish read, write, tool, model and delegation rights.
  Recheck at dispatch and delivery. No grant inheritance on restore, no
  widening host policy, no blind retry of uncertain effects.

## 26J–M: Acceptance and release

- [ ] **26J — Reference host.** Supply a minimal out-of-process test peer
  with no private crate access, package manager or production registry.
  Pin the signed candidate's digest and run all cases against that same binary.
- [ ] **26K — External acceptance.** Record command, platform, artifact,
  result and evidence for each row. If a case needs a core change, rebuild
  and rerun the matrix before freezing.

| External proof | Required observation |
| --- | --- |
| Memory and RAG | Scoped read, retrieval, injection, expiry and budget rejection |
| Goal and Supervisor | Observe alongside a client, continue across runs, cancel and reconcile |
| Auto Review | Inspect an allowed result and propose validation before completion |
| Rewind and Checkpoint | Recover a history boundary independently of file restore; reject stale writes |
| Multi-agent and background transfer | Bound children, transfer once without restart, cancel and reap |
| Dynamic tool and existing Plugin v2 | Invoke through policy; revoke and unload without stale access |
| Custom provider and remote execution | Stream, cancel, fail and clean up under separate backend authority |
| Independent client | Start, inspect, approve as operator, steer and cancel without integrated UI |

- [ ] **26L — Regression and size.** Follow [testing](../testing.md).
  Verify absent, stalled, crashing, malformed and revoked peers, interrupted
  callbacks, slow readers and incompatible versions. Check existing clients,
  standalone coding workflows, supported platform release checks and mounted
  integrated image size. Publish actual evidence, including unresolved failures.
- [ ] **26M — Freeze and release `0.7.0`.** Require all preceding gates.
  Record the capability matrix, compatibility fixtures, ownership, migration
  notes and artifact digests. Verify the final versioned artifacts, repeating
  acceptance if the binary changes. Publish `0.7.0` and hand off to Task 27.

## After the freeze

Use the published binary unchanged for new features. Core maintenance covers
diagnosed security, correctness and platform compatibility defects and measured
internal optimizations preserving behavior. A genuinely missing primitive
requires a separate decision with a failing external consumer, compatibility
and authority review, measured costs and renewed acceptance. Never silently
reinterpret a capability or make a core patch a dependency of a Task 27+ feature.
