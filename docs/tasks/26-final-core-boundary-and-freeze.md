# Task 26: Final core boundary and freeze

**Status: Complete on 2027-01-02. The `0.7` beta release is published as `v0.7.0-beta.0` (GitHub Latest); no stable `0.7.0` release is planned in Task 26.** Keep `0.6.x` repair-only
under the [Task 25 policy](25-core-stabilization-and-modularization.md#version-and-freeze-policy).
Target the boundary changes at the `0.7` beta line. Do not promote to a stable
version on design approval, prototype completion or a partial pass.

## Outcome

Ship a complete standalone agent with a small, stable extension protocol.
Keep every shipped CLI, TUI, Web, desktop, Server and Headless surface, and
basic local coding workflows, usable without an Extension Host, extra runtime
or new resident process.
Ship the macOS arm64 `0.7` beta/prerelease with three default packages:
**Core/Server minimal** (CLI, `headless --stdio` and Server API, without TUI,
Web or App), **server+web+tui** (CLI, `headless --stdio`, Server API, TUI and
Web, without the desktop App), and **Full** (all surfaces together as the
contract-complete desktop distribution). Ship minimal and server+web+tui on
macOS arm64 and Linux x86_64 as `.tar.gz` packages; on macOS they are also
installable through Homebrew. Ship Full as a signed macOS arm64 DMG. On Windows
x64 ship minimal as `.tar.gz` and keep the existing Full desktop/portable
package. Keep the i686 WebVM package unchanged. Only the Full DMG is subject to
the strict `< 1,474,560` byte gate; minimal and server+web+tui packages are
measured but not gated. Publish each package's archive digest and enclosed
payload digest separately; publish Full's signed `Contents/Resources/nxa`
payload digest separately from its DMG digest so
[NXA Standard](29-external-feature-parity.md#macos-distribution) can reuse the
exact Full binary at Task 29 unless it names another variant. The `0.7` line
remains beta/prerelease and uses ad-hoc signing for this release; a future
stable release requires Developer ID signing and the applicable notarization
policy.
An independent client must also be able to use the engine without the bundled UI.

The core owns execution, admission, permissions, human approval, credentials,
workspace isolation, budgets, cancellation and durable consistency. It sees
an authenticated peer and scoped requests, not a registry of extensions.
A trusted broker must preserve each installation's scope. Never give an
extension the operator bearer, human approval channel or an unrestricted private pipe.

Only build a minimal external reference host and representative test clients
here. [Tasks 27+](27-external-extension-host-and-ecosystem.md) own the
production host and every product feature built on this boundary.

Freeze one [local tool permission model](../design/06-security.md#local-tool-permission-modes)
for all clients. Preserve Strict and Development and add operator-selected
Unrestricted for environments where an external VM supplies isolation.

## Feature-based distribution variants

Keep CLI, `headless --stdio` and Server API as the unconditional base. Select
optional surface components with additive compile-time features `tui`, `web`
and `app` (`app` implies `web`). Capability features such as `container` and
`session-tasks-internal` stay orthogonal to this surface selection. Features
are compile-time packaging selectors only: do not add runtime package
selection, optional-package installation, dependency resolution, or runtime
feature negotiation. Each executable is built with a fixed feature set and
fails explicitly when a disabled entry point is requested.

Default release variants:

- **Core/Server minimal:** CLI, `headless --stdio` and Server API; TUI, Web and
  App features disabled. It must start and serve the documented CLI, headless
  and API workflows without a resident Extension Host or disabled component.
- **server+web+tui:** CLI, `headless --stdio`, Server API, TUI and embedded Web;
  App feature disabled. It serves the complete terminal and browser workflows
  without the desktop launcher or a resident Extension Host.
- **Full:** CLI, `headless --stdio`, Server API, TUI, Web and desktop App
  together, preserving the contract-complete standalone distribution and the
  single multicall binary that avoids duplicate static linking.

**Default packaging decision (2027-01-02):** The `0.7` beta minimal and
server+web+tui packages, and the macOS Full package, keep
`session-tasks-internal` and omit `container`. The existing Windows Full
desktop/portable package keeps its current `windows-beta` feature set and
platform boundaries; the new Windows minimal package uses
`--no-default-features --features session-tasks-internal`. Container source,
tests and explicit feature builds remain; its supported distribution is
restored in Task 29. This is an operator-approved package selection change, not
a completed external replacement proof; 26M must record the omission, retained
standalone capabilities and restoration plan in the extraction list.

**Post-freeze Windows parity (2027-01-02):** Task 26 freezes the existing
Windows `windows-beta` feature set and platform boundaries unchanged. Full
Windows parity with macOS/Linux follows [Task 26W](26w-windows-platform-parity.md), outside
of the `0.7` beta scope. That track preserves the frozen `nxa-core` contracts,
tool identities and schemas, approval scopes, configuration and revision-6
session formats, and peer/stdio capability semantics. Windows mechanics belong
in `nxa-windows` with narrow platform selection and wiring in shared crates. A
genuinely missing primitive or capability needs a separate decision,
compatibility and authority review, measured costs and renewed acceptance
before it is enabled. It does not modify the published `0.7` artifacts; 26M
records the Windows platform boundary and these follow-up gaps in the
capability and compatibility notes.

Rules:

- Task 26 defines only these three default variants and the platform package
  matrix: macOS arm64 minimal/server+web+tui `.tar.gz` + Homebrew formulae and
  Full DMG; Linux x86_64 minimal/server+web+tui `.tar.gz`; Windows x64 minimal
  `.tar.gz` and Full desktop/portable package; i686 WebVM unchanged. Future
  independent App, Web and TUI distributions and larger extension distributions
  use independent packaging around the Core/Server minimal variant; they do not
  add default variants or runtime optional-package support to Task 26. Each
  shipped variant omits components whose feature is disabled and records its
  own static signed digest and distribution metadata.
- The Full variant is the canonical Task 29 reuse artifact unless a distribution
  profile names another variant and its exact published digest. Never claim two
  different feature builds share one signed Core digest.
- Disabled components fail explicitly while Core/Server stays usable. Without
  TUI, bare interactive `nxa` prints usage; without Web, Server exposes the API
  only and returns an explicit unavailable response for UI requests; enabling
  `app` requires `web`, so every App build or package includes Web and no
  App-only variant is valid.
- Web assets are compiled only with the Web feature. Preserve fixed assets, CSP,
  sanitization and no arbitrary host-path reads.
- Record each shipped variant's feature set, static distribution metadata and
  size separately. Minimal and server+web+tui are measured but have no floppy
  gate; only the Full DMG must stay strictly below `1,474,560` bytes.
- macOS minimal and server+web+tui must run from the supported Homebrew and
  `.tar.gz` acquisition paths without Gatekeeper prompts. The `0.7` line remains
  beta/prerelease and may use ad-hoc signing; a future stable release requires
  Developer ID signing plus any notarization/stapling needed for
  browser-downloaded quarantine cleanliness, recorded separately in 26M.
- Task 28 defines the
  [distribution profile](27-external-extension-host-and-ecosystem.md#distribution-profiles)
  format; Task 29 ships the Core and Standard macOS profiles using published
  variant digests.

## Standalone defaults and extension responsibilities

Keep these four decisions independent. Standalone defaults must work
without a host. Task 26 proves the public interfaces with a minimal peer;
[Task 27+](27-external-extension-host-and-ecosystem.md) owns production packages.

| Decision | Standalone core | Public interface to prove | External product |
| --- | --- | --- | --- |
| Permission mode: what can execute? | Strict, Development, Unrestricted; enforce the operator's ceiling | Report effective constraints; reject escalation | No replacement for core enforcement |
| Approval policy: who decides pending calls? | Manual and Deny; validate and record decisions | Bounded, single-use decisions from a separately authorized provider | Auto Approval: LLM risk assessment, rules and explanations |
| Agent profile: which role is active? | Normal and ReadOnly defaults, basic switching, run constraints and child lifecycle | Contribute instructions, select an allowed model, narrow tools and delegation | Markdown profiles, discovery, selectors, Plan, Review and multi-agent orchestration |
| Skill: how should a task be performed? | Basic local loading and bounded instruction inclusion | Contribute attributed instructions within budget | Advanced discovery, recommendations, installation and updates |

Use the [approval and profile rules](../design/06-security.md#approval-and-profile-rules)
for all four decisions. No LLM reviewer, profile catalog or production
orchestrator is required to ship the `0.7` beta.

## Extraction and restoration

Use the [Task 29 parity matrix](29-external-feature-parity.md) during 26A–B.
Prioritize Container, Helper roles, `/btw`, plugin management, provider data,
advanced Skills, context and scheduling policies for extraction. Keep a
working Free (Auto) entry. Decide on wizard and rendering changes by measured
net savings including the replacement protocol.

Before removing any behavior, capture the
[29A baseline](#29a--establish-the-baseline-before-extraction) and prove a
minimal external replacement through public capabilities.
Separate policy from private runtime calls and list the public operations
needed by the Rust SDK for Task 28. If the proof fails, retain
the behavior or resolve the gap before freezing. At 26M publish the extraction
list, interim availability, migration instructions and test evidence with the
`0.7` beta release. Full production restoration is the first priority after
Task 28.

## Scope of Tasks 30–32

Start Task 26 directly after Task 25. Before release, prove each reusable primitive
through the public protocol. Do not add feature-specific commands, storage,
policy or UI to the core. Only the middle column gates the `0.7` beta release.

| Specification | Task 26 minimal external proof | Post-freeze delivery |
| --- | --- | --- |
| [30 — Rewind](30-conversation-rewind.md) | Settle active work, select a valid history boundary, reject a stale one and verify the next model context | History picker workflow, branches, drafts and resubmission |
| [31 — Background transfer](31-foreground-to-background.md) | Transfer one eligible live process exactly once, observe completion and verify cleanup | Command selection, transfer requests, monitoring and notifications |
| [32 — Checkpoints](32-code-checkpoints.md) | Acknowledge one tracked pre-write capture, restore with authorization and reject a conflicting edit | Snapshot storage, retention, diffs and combined recovery |

The full product acceptance suites in those specifications run after the
freeze. Task 36 supplies independent client controls for all three.

## 26A–B: Inventory and feasibility

### 26A — Audit

- [x] Close or explicitly resolve outstanding
  [Task 25 release checks](25-core-stabilization-and-modularization.md).
  Map each consumer below to existing, missing and experimental capabilities,
  transport, authority, owner and test. Start from [stdio](../contracts/06-stdio-protocol.md),
  [scoped control](../contracts/07-extension-control.md) and [tools](../contracts/02-tool.md).
  The current eight scoped operations, read-only submission and exclusive
  observation slot do not establish full coverage. Document how a shipped
  binary activates and revokes the external peer without private Rust imports.
  Trace Strict and Development from operator settings through admission,
  approval, file access and platform sandbox startup. Identify which checks
  belong to local tool policy and which protect engine or peer authority.
  Inventory Normal, ReadOnly and Helper behavior, including hard-coded
  prompts, tool filters, model selection and approval routing.

[Audit and release-check disposition](evidence/26a-consumers.md): the
scoped adapter still requires a Rust embedder. The proposed operator launch
and revocation path needs public negotiation and proof in 26C–I.

### 29A — Establish the baseline before extraction

- [x] After 26A and before 26B, record the last working revision and build,
  supported platforms and clients, entry points, configuration, grants,
  observable results, failure cases and reproducible tests for each
  [parity candidate](29-external-feature-parity.md#29b--restore-the-first-party-packages).
  Link reusable Rust modules, tests and fixtures at that revision. As size
  experiments progress, mark each part retained, extracted or split. Capture
  any newly identified candidate before removing it.
  Include standalone Normal and ReadOnly runs and profile changes even
  when both defaults remain built in.

[Baseline and replay cases](evidence/29a-baseline.md) are pinned to
`6585d291`. All candidates remain integrated at this checkpoint.

### 26B — Measure first

- [x] Rebuild the integrated baseline, a minimal bidirectional callback,
  the three-mode local execution prototype and the combined candidate using
  the same toolchain, features, assets, signing and repack settings.
  Record marginal and combined
  DMG bytes, startup, idle and peak memory with and without the host in
  [measurements](../measurements.md). Report external downloads and running
  costs separately. Repeat close results. Aim to recover to 1,420,000 B,
  then 1,400,000 B if feasible, before adding the full boundary. These are
  planning targets, not measured savings. If the full image cannot fit,
  stop and review the design; a stripped engine cannot pass this gate.

[Matched builds and process measurements](../measurements.md#task-26b--integrated-feasibility)
show that the combined prototype fits, but neither recovery target has been
met. Keep the next protocol change small enough to measure in isolation.

**Post-probe estimate (planning only):** allow 40–55 person-days remaining:
5–7 for 26C–D negotiation and transport, 9–12 for 26E–G lifecycle and
control, 10–14 for 26H–I adapters and authority, 10–14 for 26J–M acceptance
and release, and 6–8 for size recovery and retesting. This replaces the
initial 40–50 person-day whole-task estimate. Revisit after measuring the
first integrated protocol slice: a 16,981 B margin cannot be treated as
proof that the full boundary fits.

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

- [x] **26C — Freeze candidate contract.** See the [peer contract](../contracts/08-peer-negotiation.md)
  and [parallel fixtures](../../extensions/protocol/fixtures/peer-v2.json).
  Define discovery, revisions,
  supported versus granted operations, failure states and migration from
  current clients. Preserve existing stdio v1 meanings. Breaking changes need
  a negotiated revision, parallel fixtures and an overlap period.
  Specify `--permission-mode strict|development|unrestricted`,
  `tools.permission_mode`, legacy `--strict-tools` compatibility, conflicting
  settings and how every client reports the effective mode.
  Define separate negotiation for profile constraints and delegated decisions.
  Preserve [stdio v1 read-only enforcement](../contracts/06-stdio-protocol.md);
  reject unsupported required constraints rather than dropping them.
- [x] **26C.1 — Candidate 3 contract revision (parallel with 26D).**
  Define [authority across participants](../contracts/08-peer-negotiation.md#authority-across-participants),
  execution isolation, backend reporting, pinned profiles, [delegated decisions](../contracts/08-peer-negotiation.md#decision)
  and [operation receipts](../contracts/08-peer-negotiation.md#operation-identity-and-receipts).
  Keep wire revision 2. Check the [schema](../../extensions/protocol/peer-v2.schema.json),
  fixtures and offer/reply relationships with `python3 -B scripts/check-peer-contract.py`.
  Runtime enforcement and external proof remain 26E–K work.
- [x] **26D — Bidirectional transport.** Prove a shipped, opt-in connection
  using existing framing where possible. Correlate concurrent requests,
  callbacks, replies, events and cancellations. Bound frames, queues, callback
  depth and deadlines. Prevent reentrant deadlocks. Disconnect must release
  resources and distinguish interrupted work from confirmed completion.
  **Before 26E**, complete 26C.1 and 26D together and review the transport
  against candidate 3. Confirm the isolated check advertises only the
  requested transport capability and cannot grant runtime authority.
  [Joint review and signed build](../measurements.md#task-26d--candidate-3-joint-review):
  Unix transport only; request IDs are connection-local, never operation IDs.
- [x] **26E — Events and hooks.** Cover session, run, turn, model, tool,
  context, task and approval lifecycles. Support simultaneous operator and
  extension observation without competing for one reader. Specify ordering,
  gaps, snapshot recovery, terminal delivery and slow-reader behavior.
  Review entry to runs and turns, context assembly, model request/response,
  tool execution/result, tracked mutation, compaction, completion and close.
  Use events for observation; wait only where a decision is needed. Specify
  continue, deny, require approval, contribution, suggestion and bounded
  continuation outcomes per point. Failure cannot bypass a required gate or
  prevent cancellation and cleanup.
  Exercise a pre-dispatch decision callback independently of result review.
  Distinguish an ordinary hook proposal from a delegated decision. Verify
  human-only routing, insufficient evidence denial and redacted reasons.
  Verified: [projection hub](../contracts/07-extension-control.md#8-scoped-observation-engine-e15e17-prototype)
  handles source loss and late subscribers. Opt-in independent SSE uses
  the committed runtime sequence alongside the operator stream. Run hooks
  and dispatch callbacks are integrated and validated in the final joint
  review. Child task gates now report to the frozen parent sink even when
  admitted through a bare handle (`cf3049a9`). Independent stream withdrawal
  and safe denial audit coverage passed.
- [x] **26F — Context.** Provide scoped reads and attributed contributions for
  instructions, documents, memory, references, tool evidence and proposed
  summaries. Enforce revision, expiry, deduplication, trust, priority and
  remaining token/byte budgets. Preserve trusted instructions, tool pairing
  and authoritative history. Test decision context references against
  another provider, a settled decision and revoked read access.
  Verified: host-scoped store, decision references and per-attempt model
  projection implemented and validated in the final joint review.
  The six-kind host projection and calibrated per-frame budget regressions
  passed (`e9066395`). The store remains a trusted host integration point;
  ordinary hook data cannot acquire instruction authority.
- [x] **26G — Session, run, agent and task control.** Verify create, list,
  inspect, history, restore, close, fork and safe rewind; submit, queue, steer,
  snapshot and cancel; constrained child creation, inspection, wait and stop.
  Cover [Task 30](30-conversation-rewind.md) settlement, stale-result rejection
  and context reconstruction, and [Task 31](31-foreground-to-background.md)
  supervised transfer of the same process, task inspection and cancellation.
  Bound delegation, concurrency, budgets and cancellation propagation.
  Resolve built-in and external profiles through the same run constraints.
  Switch profiles between runs without changing accepted or queued work.
  Lose a reply after a committed effect. Verify separately authorized
  receipt lookup after reconnect, stale revisions and no redispatch.
  Verified: scoped session views and receipt reads, frozen profile
  ceilings, individual child cancellation, recoverable Unix history branches
  and same-supervisor foreground transfer. Host APIs require an explicit
  binding; the isolated transport check still grants no runtime operations.
  The initial [combined size gate](../measurements.md#task-26eg--integrated-size-gate-failed)
  failed at 1,483,634 B. Record the integrated 26I measurement even if it
  exceeds the limit. Defer size recovery to the extraction and 26L review; the
  later operator decision above omits Container from default packages pending
  Task 29 restoration.
  The queued-profile freeze regression passed (`71094f9c`), as did targeted
  child cancellation without cancelling a sibling (`cf3049a9`). Joint
  control and settlement review passed.
- [x] **26H — Tools, models and execution.** Exercise dynamic tool discovery,
  registration, invocation, bounded results and removal alongside Plugin v2.
  Verify model discovery, generation, streaming and cancellation, a trusted
  external provider and a trusted execution backend covering workspace I/O,
  process lifecycle and cleanup. Keep those trust levels separate from ordinary
  extensions. Prove [Task 32](32-code-checkpoints.md) capture acknowledgement
  before tracked writes and conflict-checked, separately authorized restore.
  Report gaps for shell writes and other irreversible effects.
  Implement native Unrestricted execution without sandbox dependencies.
  Missing isolation must never switch a constrained mode to Unrestricted.
  Reject scoped execution in a domain unable to enforce the caller's limits.
  Test same-name tool replacement and a session backend differing from the
  connection default, including backend loss without local fallback.
  Verified: pinned tool, model and backend registrations, tracked mutation
  capture/restore ports, shared launch validation and explicit Unix native
  execution. Host adapters require separate trusted installation.
  A trusted catalog selection generated through a real Chat Completions
  adapter against loopback, then refused further requests after withdrawal
  (`3cd600bd`). Execution backend and trust review passed in the final joint
  review.
- [x] **26I — Authority and compatibility.** Test issuance, inspection,
  expiry, revocation and reconciliation by the appropriate principal. Bind
  grants to installation, connection, project, session instance, operations
  and quotas. Distinguish read, write, tool, model and delegation rights.
  Recheck at dispatch and delivery. No grant inheritance on restore, no
  widening host policy, no blind retry of uncertain effects.
  Verify that only the operator can select Unrestricted. Test that hooks,
  extensions and delegated work cannot bypass Strict approvals or raise
  their own permissions.
  Reject decisions from the wrong principal, for changed arguments or
  after consumption, cancellation, expiry or revocation.
  Revoke the initiator while the decision provider remains authorized.
  Check both sides of the dispatch race, cross-principal session approval
  isolation, and mixed legacy Strict settings across active layers.
  Verified: worker-side dispatch revalidation, provider cancellation,
  exact decision-context settlement and independent grant checks. Combined
  security tests and signed artifact checks passed in the final joint review.
  Dispatch and delivery regressions passed at `62221d04`: revocation before
  run creation refunds quota and retains the refusal; after creation the host
  retains 201 and run correlation while the caller receives 401. The durable
  failure test confirms one provider request before a failed receipt commit,
  interrupted recovery and no retry. Joint authority review passed in the final
  joint security and acceptance review; see
  [26E–26I validation](evidence/26e-i-validation.md#final-joint-security-and-acceptance-review).

## 26J–M: Acceptance and release

- [x] **26J — Reference host.** Supply a minimal out-of-process test peer
  with no private crate access, package manager or production registry.
  Pin the signed candidate's digest and run all cases against that same binary.
  [Read-only architecture pre-review](evidence/26j-architecture-prereview.md):
  the signed baseline verifies, but the public runtime connection boundary
  must be completed before the 26K matrix can run against one pinned binary.
  [26J.0–J.2 checkpoint](evidence/26j-connection.md): the first scoped
  saved-revision read and disclosure callback passed on both signed payloads.
  Full DMG failed the size gate at 1,476,890 B; optimization was deferred at
  that checkpoint.
  [26J.3 runtime adapters](evidence/26j-connection.md#26j3-runtime-adapters)
  add dedicated live control, callbacks and authenticated operator actions.
  [26J.4 reference host](evidence/26j-reference-host.md) implements the
  independent standard-library peer, deterministic fixtures, host driver and
  focused unit/process checks on a development build.
  [26J.5C signed candidate](evidence/26j-candidate.md) remains the historical
  failed-Full-gate record. After the default-package decision above, fresh
  default Full and Core/Server-minimal images pass the strict size gate; the
  [accepted default-package candidate](evidence/26j-default-candidate.md) pins
  both payload and DMG digests, records the pinned-digest 25-scenario matrix and
  final security/permissions review (read-only Claude Opus 5.5, max effort: no
  blocking code defect; evidence conditions C1/C2 closed, medium C3 tracked for
  26L/26M), and accepts 26J for code/task purposes at `3a54137b`. This is local
  macOS arm64 only; 26L–M remain open. Measurement details:
  [default packages omit Container](../measurements.md#task-26j--default-packages-omit-container).
- [x] **26K — External acceptance.** Record command, platform, artifact,
  result and evidence for each row. If a case needs a core change, rebuild
  and rerun the matrix before freezing.
  Check the largest real per-binding capability offer against the 32 required
  and 32 optional limits without dropping requirements or merging identities.
  Local macOS arm64 acceptance on the pinned 26J candidate `3a54137b` is
  recorded in [26k-external-acceptance.md](evidence/26k-external-acceptance.md):
  all 13 rows and the capability-limit check passed on both variants, with
  independent read-only review PASS. Carried limitations and 26L/26M remain
  open.

| External proof | Required observation |
| --- | --- |
| Memory and RAG | Scoped read, retrieval, injection, expiry and budget rejection |
| Goal and Supervisor | Observe alongside a client, continue across runs, cancel and reconcile |
| Auto Review | Inspect an allowed result and propose validation before completion |
| External approval decision | A deterministic authorized peer allows one pending call and denies another before execution. Timeout, malformed reply, disconnect and revocation deny without a human prompt. |
| External agent profile | Select an allowed model and contribute review instructions and a local Skill. Narrow tools and enforce read-only even against a direct write or exec request. |
| Built-in profile parity | Without a host, switch Normal and ReadOnly between runs. Compare built-in and external read-only denials under all three execution modes, including delegated work. |
| Rewind and Checkpoint | Recover a history boundary independently of file restore; reject stale writes |
| Multi-agent and background transfer | Bound children, transfer once without restart, cancel and reap |
| Dynamic tool and existing Plugin v2 | Invoke through policy; revoke and unload without stale access |
| Custom provider and remote execution | Stream, cancel, fail and clean up under separate backend authority |
| Independent client | Start, inspect, approve as operator, steer and cancel without integrated UI |
| Feature variants | Core/Server minimal starts and serves CLI, headless and API. Full keeps all surfaces in one multicall binary. Disabled components fail explicitly; App requires Web; each variant publishes its own signed digest. |
| Optional bundled host | Prove the launcher can discover and start a reference peer from an explicit trusted bundle location on demand, without searching the workspace or `PATH`. With no peer installed, Core starts and runs independently. |

- [x] **26L — Regression and size.** Follow [testing](../testing.md).
  Verify absent, stalled, crashing, malformed and revoked peers, interrupted
  callbacks, slow readers and incompatible versions. Check existing clients,
  standalone coding workflows, supported platform release checks and mounted
  image sizes; apply the strict `1,474,560` byte gate to both the Full and
  Core/Server minimal packages, record their sizes separately, and verify each
  variant's own signed digest and feature set. Exercise disabled TUI/Web/App
  behavior and explicit failures. Publish actual evidence, including unresolved
  failures.
  Exercise all three modes across clients, including legacy Strict startup
  and Development defaults. In an isolated Linux VM without sandbox helpers,
  verify Unrestricted file access outside the project, native commands,
  environment inheritance and networking without approval using disposable
  fixtures. Check cancellation and process cleanup in the same run. Include the
  26J final-review condition C3: under Unrestricted, a provider-peer launch must
  not let peer-supplied model output read the operator bearer through
  native-command environments; resolve it with a regression test. Address the
  other non-blocking 26J review findings carried into 26L in the
  [accepted default-package candidate](evidence/26j-default-candidate.md#final-security-and-permissions-review).
  Accepted for code/task purposes at `64a35c3f`: [26l-candidate.md](evidence/26l-candidate.md)
  records the final macOS Full/minimal signed artifacts (1,443,242 B and
  1,046,042 B DMGs, both within the strict gate), mounted-image checks, disabled
  variant probes, 26-scenario pinned-digest matrix and 26M residual scope;
  [26l-regression.md](evidence/26l-regression.md), [26l-linux.md](evidence/26l-linux.md)
  and [26l-windows.md](evidence/26l-windows.md) record peer/client modes,
  Linux VM (no-bwrap Unrestricted + bwrap release/sandbox suite) and Windows
  native/portable verification. Independent Opus 5.5 review passed with
  evidence conditions closed in the candidate record. These 26L DMG results
  remain historical evidence; the 26M operator matrix supersedes the final
  distribution formats and the Full-DMG-only size gate, and 26M closure is
  recorded in [26m-release.md](evidence/26m-release.md).
- [x] **26M — Freeze and release the `0.7` beta.** Require all preceding gates,
  including 26J review condition C3.
  Record the capability matrix, compatibility fixtures, ownership, migration
  notes, feature-variant distribution metadata and signed artifact digests.
  Follow the operator release matrix above: macOS arm64 minimal and
  server+web+tui (`.tar.gz` + Homebrew) plus Full DMG; Linux x86_64 minimal and
  server+web+tui (`.tar.gz`); Windows x64 minimal (`.tar.gz`) plus Full
  desktop/portable package; i686 WebVM unchanged. Verify the final versioned
  artifacts, repeating acceptance if a binary changes. The `0.7` release stays
  beta/prerelease and uses ad-hoc signing; do not publish a stable `0.7.0`
  release in Task 26. Developer ID signing and stable-release notarization
  remain deferred to a future stable release. Publish the `0.7` beta/prerelease
  and hand off to [26WA and 26WB](26w-windows-platform-parity.md#development-order)
  before Task 27. **Released as GitHub Latest beta release
  [`v0.7.0-beta.0`](https://github.com/immane/nxa/releases/tag/v0.7.0-beta.0)**
  (annotated tag on `main` merge `081b440c`; 22 assets from clean build source
  `e0558d6a`, exact bytes downloaded and hash-matched; Homebrew `immane/tap`
  `nxa` and `nxa-runtime` verified with actual installs; M5 and M7 independent
  review PASS). Freeze, artifacts, acceptance and capability records:
  [26m-release.md](evidence/26m-release.md) and
  [26m-capability-matrix.md](evidence/26m-capability-matrix.md); historical
  local prerequisites and implementation notes:
  [26m-prerequisites.md](evidence/26m-prerequisites.md).

## After the freeze

Use the published binary unchanged for new features. Core maintenance covers
diagnosed security, correctness and platform compatibility defects and measured
internal optimizations preserving behavior. A genuinely missing primitive
requires a separate decision with a failing external consumer, compatibility
and authority review, measured costs and renewed acceptance. Never silently
reinterpret a capability or make a core patch a dependency of a Task 27+ feature.
