# Task 25: Core stabilization and modularization

**Status: Proposed for `0.6.0-beta`.** Completing Task 25 releases
`0.6.0-beta`. The `0.6.x` line is the final core repair window. Before `0.7`,
freeze the core's responsibilities, trust boundary and stable contracts, not
all future evolution: `0.7` and later allow small, reviewed core additions.
This proposal does not imply an existing package split, extension API or size
saving.

## Goal and direction

Ship a complete local coding agent that fits on a 1.44 MB floppy. Move
optional capabilities out of the integrated package wherever users can still
install and use them safely, and verify the result on the final artifact.
Users should be able to install an optional feature without replacing the
agent or rebuilding it from source.

The architecture direction is:

- **Stable core, open boundaries.** Keep execution, authority and lifecycle
  trustworthy and small; make optional capabilities and workflows external.
- **Everything is extensible, but not everything is replaceable.** Extend
  tools, commands, context, workflows, presentation and execution backends
  without making the agent loop and permission decisions plugin-owned.
- **Freeze the kernel's responsibilities, not its possibilities.** Preserve a
  stable contract while allowing compatible capabilities to be added.

Finish [Task 24](24-session-task-scheduling.md) acceptance first, including
Linux verification and a decision on release exposure. Freeze new product
features during Task 25. Use [Task 26](26-conversation-rewind.md),
[Task 27](27-foreground-to-background.md) and
[Task 28](28-code-checkpoints.md) only to check that the boundary can support
their future work; do not implement them as part of Task 25.

### Relationship to DeepSeek Harness

[DeepSeek Harness](https://github.com/deepseek-ai/deepseek-harness) uses an
everything-is-a-plugin architecture via its
[extension points and composable packages](https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/architecture.md),
including replaceable infrastructure such as the default agent loop. The
[extension cookbook](https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/cookbook/extension-cookbook.md)
shows hooks, commands, views and workflow plugins using those shared
contracts. NXA should learn from those composable contracts, not copy
unrestricted in-process replacement. The following is a qualitative snapshot,
not a benchmark or acceptance score. Responses can vary by model and task,
and the comparison is not a reason to build every possible extension point.

| Capability | DeepSeek Harness | NXA before Task 25 |
| --- | --- | --- |
| Custom tools and Skills | Implemented plugin shapes | Tools, command plugins and scoped Skills exist; some activation is experimental. |
| External application SDKs | Language SDKs and MCP support | Python/TypeScript SDKs and an external MCP bridge exist; SDK profiles are experimental. |
| Workflows, hooks and events | Plugin interception points and lifecycle events | Initial Goal integration and scoped observation exist; no general hook or command registry. |
| Execution and storage backends | Replaceable services and provider packages | Container is an integrated feature; core storage and execution are fixed. |
| UI composition | Plugins contribute Web client content | Integrated Web, TUI and desktop presentation; no external view contribution. |
| Agent loop and context policy | Swappable implementations and context plugins | One fixed runtime loop with built-in context management. |

This suggests a substantial gap in general extensibility, not in the basic
coding-agent loop. NXA prioritizes language-neutral protocols, external
processes and small contracts. It does not need a universal dependency
injection framework, a set of independently replaceable in-process services
or a plugin-replaceable agent loop to cover most real extensions.

| Aspect | DeepSeek Harness | NXA direction |
| --- | --- | --- |
| Composition | Everything is a plugin | Stable core with open boundaries |
| Agent loop | Replaceable | Fixed owner of execution, with defined extensions |
| Permissions | Composable plugin policies | Host decides; extensions may narrow or propose, never widen |
| Extension runtime | Deep in-process composition | Protocol-first and external-process where practical |
| Goal | Maximum composability | Smallest complete core and sufficient openness |

## Version and freeze policy

The Task 25 milestone and the following maintenance line have distinct rules.
Task 26–28 are separate proposals and are not automatically included in
`0.6.0-beta`. Check their needs while designing the boundary, then schedule
them without weakening the freeze rules below.

| Milestone | Rule for the integrated core |
| --- | --- |
| Completion of Task 25 → `0.6.0-beta` | Deliver the defined core, usable open boundaries, extracted optional modules and migration evidence. |
| `0.6.x` repair window | Final core repairs only: security, correctness, compatibility, lifecycle and bounded cleanup fixes plus internal simplification that does not expand responsibilities. No new core responsibilities or broad experimental interface packages. |
| Before `0.7` | Finish the `0.6.x` repairs and record the frozen core responsibilities, trust boundary, public capability names and stable protocol rules. This is a stable baseline, not a ban on all later evolution. |
| `0.7` and later | Evolve conservatively. Small reviewed core additions can follow the rule below; ordinary workflows, tools, data, backends, presentation and automation go through the extension boundary. |

After the `0.7` baseline, repairs required for an accepted safety, security or
compatibility defect still need a clear diagnosis and review. Small core
evolution is allowed only with a concrete consumer, evidence that existing
boundaries cannot support it, a compatibility plan and measured package and
runtime costs. Do not turn that allowance into broad core feature growth. A
new feature alone is not sufficient reason to reopen the core. Do not use
`0.6.x` to silently move an unfinished new core feature into maintenance.

| Surface | Freeze level |
| --- | --- |
| Core responsibilities and trust boundary | Strong freeze. Permissions, approvals, credentials, budgets, workspace checks and lifecycle stay with the host. |
| Published protocol semantics and capability names | Compatible within their negotiated revision; breaking changes need a new revision and overlap evidence. Additive negotiated capabilities remain possible. |
| New built-in responsibilities | Frozen by default. Small evolution needs an explicit review and the evidence in the paragraph above; it cannot silently widen authority. |
| Internal Rust types, modules and implementation | Refactor freely behind stable contracts. |
| Optional capabilities and experimental adapters | Add or revise through bounded, explicit contracts and real consumers. |
| Skills, plugins, extensions and extension data | Independent release and lifecycle; they do not follow the core's release calendar. |

If the existing contracts or the consumer checks show that a core mechanism
is required, finish the design before releasing `0.6.0-beta`. During `0.6.x`
only repair and compatibility work belongs in the core. After the `0.7`
baseline, a small core addition may introduce a reviewed capability, but a
missing permission cannot be obtained by widening an existing capability's
grant or reinterpreting its protocol.

## Stages

| Stage | Outcome required to proceed |
| --- | --- |
| 25A — Measure | Reproducible baseline and a comparable build without Container. |
| 25B — Define the core | Inventory of shipped capabilities, owners and minimum user workflows. |
| 25C — Design boundaries | Eight boundary responsibilities, trust limits and additive capability rules documented. |
| 25D — Stabilize first primitives | Only the contracts needed by actual consumers implemented and verified; defer unused generality. |
| 25E — Extract | Working optional packages or explicit, evidence-based reasons to retain each candidate. |
| 25F — Distribute | Clean install, upgrade, rollback and removal demonstrated outside the source tree. |
| 25G — Validate | Representative consumers use the boundary without private core changes. |
| 25H — Release and freeze | `0.6.0-beta` packaging, migration, compatibility and freeze evidence recorded. |

Repeat 25E–F one candidate at a time. Use a documented consumer to justify
each new primitive in 25D; design first, but do not implement a generic
framework before the first working consumer exists.

## 25A — Measure the actual release

The last [Task 24 measurement](24-session-task-scheduling.md#internal-verification)
was **4,509,936 B** for the signed multicall and **1,470,466 B** for the
macOS arm64 DMG with `container,nxa-cli/session-tasks-internal`. That left
**4,093 B** of usable growth. It was an internal build, not the Task 25
baseline. Rebuild the accepted revision before estimating any savings.

1. Record revision, platform, toolchain, target, package profile, feature
   set, assets, locales, signing and repack settings. Record the actual
   release configuration separately from internal experiments.
2. Build matched images with and without `container`, keeping the task
   feature and everything else fixed. Use the existing
   [CLI feature boundary](../../crates/nxa-cli/Cargo.toml) before designing
   a backend protocol. Verify mounted behavior on both images.
3. Inspect linked code and packaged resources for duplicated logic, provider
   tables, Web assets and locale data. Measure one change at a time, then
   rebuild the combined result. Compression and link-time optimization make
   individual savings non-additive.
4. Record signed bytes, final DMG bytes, median startup over at least seven
   comparable launches, idle RSS and peak memory under concurrent output.
   For externalized features also record download and installed bytes,
   required runtimes, startup cost and combined host/worker memory.
5. Repeat close results to distinguish image creation variance from savings.
   Record results in [measurements](../measurements.md), including commands
   and any checks that could not run. Compare other platforms separately.

| macOS integrated DMG | Bytes | Usable growth under the strict limit |
| --- | ---: | ---: |
| Hard release limit | < 1,474,560 | 0 B at 1,474,559 B |
| First recovery target | 1,420,000 | 54,559 B |
| Preferred target | 1,350,000 | 124,559 B |
| Stretch target | 1,300,000 | 174,559 B |

Only the strict limit is a hard gate. Review the targets after measurement.
If the first target is missed, document the remaining cost and the tradeoff
before closing the milestone. Count everything required for basic use,
including assets fetched on first launch. Optional downloads must be explicit.

## 25B — Define the minimum complete product

The core is a **distribution boundary**, not a new crate. Preserve the
[shared engine](23-unified-engine-and-platform-boundaries.md) and the
[extension trust boundary](../design/decisions/02-extension-boundary.md).

With no optional packages installed, a user on a supported local platform
must be able to configure a model, open a project, inspect code, edit
multiple files, run checks, respond to failures, cancel work and resume a
saved conversation where supported. Preserve CLI, TUI, Web and Server entry
points and their documented differences. Test with a local fixture without
requiring Docker, an extension runtime or a live hosted provider.

| Built-in responsibility | Boundary |
| --- | --- |
| Runtime and model interaction | One execution loop, provider protocols, tool results, context budgets, basic compaction and recovery. |
| Local tools | Read, list, search, write, patch and sandboxed execution with bounded results. |
| Authority | Workspace binding, credentials, approval, policy, network limits and validation of effects stay with the host. |
| Session and scheduling | History, restore, inbox, Helper grants, task ownership, deadlines, delivery, cancellation and cleanup. Preserve Task 24 eligibility rules. |
| Clients | Basic project selection, input, attachments, approval, status, output and error handling. |
| Integration | Only the host adapters, validation and capability negotiation required by supported integrations. |

For each shipped feature record its current clients and platforms, dependencies,
privileges, fallback behavior, package cost and proposed owner. Distinguish
code already excluded from the release from actual extraction candidates.
The [sample plugins](../../plugins/README.md) and [external SDKs and Goal
host](../../extensions/README.md) are already distributed separately.

Choose the least powerful mechanism that fits:

| Mechanism | Responsibility |
| --- | --- |
| Skill | Instructions and working method. |
| Plugin | A bounded external tool with explicit capability and authority. |
| Extension | Application workflows, lifecycle reactions and proposed views. |
| Execution backend | An isolated environment for project reads, writes and processes under host policy. |
| Data pack | Validated static catalogs or presentation data. |

These are responsibilities, not five new plugin systems. Reuse the existing
protocols where they cover a consumer. A missing feature should use the
least powerful mechanism that actually preserves its security and workflow.

## 25C — Design open extension boundaries

The boundary is proposed here, not implemented by this document. Its API
names and manifest fields are illustrative. Each concrete contract follows
the existing [extension control rules](../contracts/07-extension-control.md):
closed validation, explicit capability negotiation, scoped grants and
compatibility fixtures. Do not expose private Rust types as the wire format
or publish a new control surface without a consumer.

The eight boundaries share one extension model and protocol family rather
than eight independent control channels:

```text
Skills    Plugins    Extensions    Execution backends    Data
                              │
                      Extension boundary
     ┌───────┬───────┬───────┬───────┬───────┬───────┬───────┐
   Events  Hooks   Commands Context  Tools  Services   UI   State
                              │
                        Trusted NXA core
     Runtime · Scheduler · Permissions · Budgets · Sandbox · Policy
```

| Boundary | Priority and `0.6.0-beta` target |
| --- | --- |
| Events | P0. Provide authorized lifecycle observation with bounded delivery and explicit loss semantics. |
| Hooks | P0. Open only interception points required by real consumers; decisions stay typed and cannot widen authority. |
| Commands | P0. Let an extension declare commands, argument descriptions and required capabilities. |
| Context | P0. Let extensions contribute bounded, attributed context; the core selects the final request. |
| Tools | P0. Stabilize the existing plugin profile for discoverability, schema, cancellation, deadlines and bounded results. |
| Services | P1. Validate the service shape with a separately distributed Container backend; add other backends on demand. |
| UI | P1. Provide a small declarative view vocabulary rendered by existing clients; never inject arbitrary UI code into the core. |
| State | P1. Define scoped ownership and cleanup while leaving storage choice to the extension. |

### Events — observe what happened

Events describe accepted, bounded observations such as `session.created`,
`session.closed`, `session.restored`, `run.started`, `run.completed`,
`run.failed`, `run.cancelled`, `turn.started`, `turn.completed`,
`tool.started`, `tool.completed`, `tool.failed`, `task.started`,
`task.completed` and `context.compacted`. Keep event payloads small,
versioned and allowlisted: omit raw model text, reasoning, tool arguments,
secrets, approval details and foreign-project data unless a separate scoped
capability explicitly permits them.

Specify ordering, identity, terminal delivery, backpressure, disconnect and
reconnect behavior. Distinguish live observation from durable replay; do not
silently claim an unsupported cursor can recover missed events. A slow
observer must not block execution or grow memory without bound. Existing
scoped observation remains the baseline; expand it only by negotiated
capability.

### Hooks — decide before an effect

A hook runs before an operation; an event reports one that has happened or
finished. Candidate interception points include `before_run`,
`before_model_request`, `before_tool_execution`, `after_tool_execution`,
`before_file_mutation`, `before_context_compaction` and
`before_run_completion`. Open a point only when a concrete workflow needs it
and interruption/timeout handles are defined.

Hook output is a typed proposal, never arbitrary control flow. For example:
`continue`, `deny`, `require_approval`, `suggest` or `contribute`. Apply
permissions monotonically:

| Host policy | Extension proposal | Result |
| --- | --- | --- |
| Allow | Deny | Deny |
| Deny | Allow | Deny |
| Require approval | Allow | Still require approval |
| Allow | Suggest/contribute | Host decides within limits |

A failing, stalled or revoked hook cannot open an effect or block cleanup.
Do not turn every internal function into a synchronous interception point.

### Commands — contribute an action

An extension can declare commands such as `/review`, `/checkpoint`,
`/memory` or `/goal` with an identifier, description, argument schema and
required capabilities. The host validates authority and routes the action;
clients provide discovery, argument collection, completion and bounded
results. A command is an entry point, not permission to bypass runtime
admission, tool approval or workspace policy. Unknown commands and
unsupported clients must fail explicitly without changing the active run.

### Context — contribute information, not select the request

Extensions may propose context with a source, content, scope, priority,
expiry, provenance and budget estimate. Long-term memory, project skills,
semantic search, diagnostics, repository state and failure reminders can
share this shape without replacing the context manager.

The core checks the grant, treats content as untrusted, deduplicates where
practical, applies budgets and chooses what reaches the provider. It retains
control of ordering, protected instructions, source-history integrity and
redaction. Advanced compaction may receive bounded observations or
suggestions; it cannot rewrite durable source history or exceed a model
request budget.

### Tools — expose bounded external actions

The existing [tool contract](../contracts/02-tool.md) and command-plugin
profile are the starting point. Cover stable tool identity and description,
closed input schemas, capability declarations, execution deadlines, typed
errors, progress, cancellation propagation, session lifetime and paged access
to large outputs. Reads are repeatable; side-effecting calls must not be
retried ambiguously after a lost reply. Keep execution authority in the host
and never infer permissions from a tool's name or manifest.

### Services — separate a capability from its provider

Service definitions allow independent consumers and providers to share one
capability without linking each other. Start with a small set that has
concrete consumers:

| Service | Built-in default | Possible optional provider |
| --- | --- | --- |
| Execution backend | Local sandbox | Container, SSH, remote workspace |
| Model transport | Built-in protocols | Custom gateway or transport |
| Search | Basic text search | Semantic or repository index |
| Checkpoint storage | None | Git, SQLite or private snapshots |
| Notification | Client presentation | System notification or webhook |

An execution backend covers more than a command tool: project reads, writes,
search, execution, cancellation and cleanup. Check its capability and policy
before work. An unavailable or incompatible backend refuses execution; it
never falls back to a less restricted local environment. Prefer the existing
Container worker boundary before inventing a service protocol. This is not
permission to build a general dependency-injection framework.

### UI — declare a view, reuse the renderer

Optional features must not require editing TUI and Web clients each time.
A minimal declarative vocabulary can include text, lists, tables, trees,
diffs, forms, actions, progress and status. A checkpoint extension, for
example, could describe a history list with preview, restore and delete
actions; each client renders the same data with its own input and layout.

Start with the smallest set that real extensions use. Views contain data,
not arbitrary HTML, JavaScript or host calls. Sanitize untrusted text, bound
item counts and output, support slow or reconnecting clients and keep actions
subject to the same authorization and confirmation as built-in controls.

### State — own data with explicit scope

Extensions need durable state for memory, goals, checkpoints, reviews and
workflows without adding every storage model to the session database.
Define ownership and lifetime by scope: installation, user, workspace,
session or run. The host issues identities, authorized locations and quotas
and reports deletion, expiry, revocation and session lifecycle events. The
extension chooses JSON, SQLite, Git, files or another store where the host
policy permits it. Never treat extension state as model instructions or
authority, and never let one project's extension read another's private data.

### Protocol evolution and shared representation

Keep one protocol family. Reuse JSON parsing, existing stdio and HTTP/SSE
transports, run events, capability negotiation, scoped grants, manifest
validation and SDK fixtures before adding a runtime or control stack. A
manifest concept separates requested, provided and granted capabilities:

```json
{
  "id": "example.checkpoints",
  "version": "1.0.0",
  "requests": ["run.observe", "mutation.observe", "state.own", "view.register"],
  "provides": ["commands", "checkpoints"],
  "commands": [{"name": "checkpoint", "requires": ["mutation.observe"]}]
}
```

The concrete manifest schema remains closed and versioned in its contract;
this example is not an implemented schema. An extension declares what it
requests and provides; only the host records what is granted. Requests do
not imply activation, and untrusted manifest text is not executable policy.

Add capabilities compatibly where an older peer can ignore them safely. A
breaking semantic change needs a new negotiated revision, parallel fixtures,
an overlap period and an explicit retirement rule. Do not reinterpret an
existing field, drop a restriction on an older peer or silently downgrade
to another transport. Use explicit unsupported results when a capability is
absent.

Avoid embedding a JavaScript/WASM runtime, a general dynamic dependency
injector, an arbitrary UI component framework or a package manager in the
core. Let optional SDKs and external hosts carry that complexity. Measure
the adapter, process start, memory and maintenance cost as part of each
boundary, not only the bytes removed by an extraction.

## 25D — Stabilize and test the first boundaries

Build on [Task 20](20-extensibility.md), the
[extension control contract](../contracts/07-extension-control.md), the
[tool contract](../contracts/02-tool.md) and the
[stdio protocol](../contracts/06-stdio-protocol.md). The existing scoped host
experiment does not imply general third-party activation, event subscriptions
or UI injection.

Implement only the primitives required by a documented consumer such as
Goal, the sample LSP plugin, the Container backend or the Task 26–28 boundary
review. Define unused capabilities in 25C without shipping their code. In
particular, prove the service split with Container before generalizing more
backends; prove declarative UI with one real extension view before widening
the vocabulary.

For each implemented contract:

1. Document the actual consumer, requested operations, data exposed, ownership,
   quotas and failure behavior. Prefer existing protocols or declarative data.
2. Negotiate versions and capabilities explicitly. Test old host/new module
   and new host/old module. Reject unsupported operations before side effects.
3. Bind grants to the installation and relevant session or workspace. Keep
   operator credentials and approvals in the host. Treat module output as
   untrusted data. Prevent stale replies from affecting a replacement session.
4. Bound message size, concurrent work, time and retained state. Define
   cancellation, revocation, crash recovery and reconciliation after a lost
   acknowledgment. Do not automatically repeat an uncertain write.
5. Add shared fixtures for each supported transport. Require a concrete
   consumer before generalizing a one-off adapter into a wider control API.
6. Exercise unsupported, denied, revoked, malformed, stale, slow and
   disconnecting peers. Confirm the core remains usable and report the reason
   without leaking sensitive data or opening a fallback.

### Check the boundary against the next three tasks

| Follow-up | Must remain possible after the freeze |
| --- | --- |
| [26 — Conversation rewind](26-conversation-rewind.md) | Core reconstructs context, persists the selected history and retires discarded work. Basic rewind needs no extension. |
| [27 — Foreground to background](27-foreground-to-background.md) | Core transfers supervision of the same process with explicit authority and one cleanup owner. External automation cannot grant permission. |
| [28 — Code checkpoints](28-code-checkpoints.md) | Host can coordinate pre-write capture and authorized restoration. An optional first-party extension owns snapshots, diffs, retention and restore proposals. |

For each, trace one success and one interrupted operation, identify the owner
of each state transition and list any missing contract. Defer unused hooks,
shortcuts, checkpoint storage and new UI surfaces to their respective tasks.

## 25E — Extract optional capabilities

Use the least powerful mechanism that fits. Candidate ownership and
conditions are:

| Priority | Candidate | Proposed split and condition |
| --- | --- | --- |
| P0 | Container | Independently distributed execution backend. Prove installation, isolation and cleanup before removing integrated support. |
| P1 | Provider presets | Move changeable model names and recommendations to validated data if smaller. Keep usable built-in defaults, credential binding and endpoint validation. |
| P1 | Free discovery | Separate catalog updates and selection policy where practical. Preserve first-use access, explicit data notice and trusted destinations. Catalog data cannot redirect credentials. |
| P1 | Helper roles | Move optional exploration, review and proposal guidance to Skills. Keep role validation, file ownership, proposal verification and edit grants in the host. |
| P2 | Web browsing and previews | Evaluate optional presentation for advanced browsing. Preserve workspace selection, path completion, attachment checks and basic image input. |
| P2 | `/btw` | Consider an Extension only if scoped context access and ephemeral replies preserve isolation without duplicating history or disrupting the active stream. |
| P3 | Advanced context policies | Allow bounded suggestions if a consumer needs them. Runtime still selects the final request and enforces limits and source-history integrity. |

### First extraction: Container

Start with the [current Container implementation](../../crates/nxa-container/src)
and [worker compatibility rules](../../containers/README.md). Trace allocation,
file tools, command dispatch, gateway/network policy, ownership and shutdown
through Server and Headless. Identify what is already outside the package.
Disabling a Cargo feature demonstrates size potential only.

- Compare an optional companion executable with a separately built distribution
  before introducing another transport. Prefer reusing the existing worker
  protocol where it covers the required operations and trust boundary.
- Keep backend selection explicit and session-scoped. Check version, workspace,
  network policy and resource limits before starting work. A missing, stale or
  incompatible backend must reject container execution, never run it locally.
- Demonstrate read, edit, exec, denial, cancellation, disconnect, backend crash
  and restart. Verify cleanup and ownership with concurrent sessions. Do not
  expose container administration as an ordinary model-callable plugin.
- Preserve existing configurations and document how current users install
  the matching backend before upgrading. Keep the integrated path until an
  independently installed replacement passes the supported workflow checks.

For every candidate compare the saved bytes with the replacement adapter,
installation burden and runtime cost. Extract when the replacement preserves
the supported workflow and has a demonstrated size or maintenance benefit.
Otherwise record why it stays built in and what evidence would change that
decision. Never count a disabled feature as a completed migration.

## 25F — Independent distribution and migration

Start with explicit local installation or import and documented removal.
Do not require a marketplace, automatic discovery or a bundled language runtime.
For each package publish its identity, version, supported hosts and platforms,
required capabilities, dependencies, integrity checks and data locations.

Test a clean installation outside the source tree, activation, a compatible
upgrade, rejection of an incompatible update, rollback and removal. Verify
that removal retires grants, resolves active work and leaves unrelated
sessions usable. Describe separately how to retain or delete user data.
Do not silently install code, widen permissions or change execution modes.

Before changing defaults, update the [quickstart](../../QUICKSTART.md),
configuration and transport contracts, packaging instructions and release
notes. Show existing users what moves, how to restore the same workflow and
how unsupported clients report missing capabilities.

## 25G — Validate boundaries with real consumers

Do not validate the contract only against a hypothetical future plugin.
Use representative consumers that need different boundaries, while keeping
their implementation separate from the core and release package:

| Case | Boundaries exercised |
| --- | --- |
| Goal | Events, run submission/cancellation, state, views. |
| LSP sample plugin | Tool registration, cancellation, bounded output, lifecycle. |
| Container | Execution service, policy checks, backend failure and cleanup. |
| Memory | Context contributions, state, budgets, source provenance. |
| Checkpoints ([Task 28](28-code-checkpoints.md)) | Mutation hooks, restore authority, state, declarative preview. |
| Supervisor | Event observation, command actions, recommended hooks and notifications. |
| `/btw` | Commands, scoped context access, ephemeral output and UI. |

Not every case belongs in `0.6.0-beta`. Check the design against those that
have a concrete consumer and leave the others as compatibility targets.
Goal, LSP and Container are the first existing checks. Code Checkpoints is
the planned first-party extension check for the Task 26–28 sequence.

A working boundary has concrete evidence: an external consumer can provide
its declared capability, survive denial and interruption, and be installed
or removed without editing, rebuilding or republishing NXA. If a useful
consumer requires a private core change, either the contract is incomplete
or the feature is trying to change core policy. Record that distinction
instead of adding an undocumented shortcut. Do not count a degree of
extensibility that only exists as an internal Rust interface.

## 25H — Release `0.6.0-beta` and freeze criteria

Follow the [testing guide](../testing.md). Record revision, commands, results
and platform-specific gaps. Check off only demonstrated outcomes.

- [ ] Task 24 acceptance and the release feature set are recorded.
- [ ] Matched baseline, Container comparison, per-candidate decisions and
      combined final measurements are reproducible.
- [ ] The core-only install completes the local coding workflow. A second
      run with optional packages verifies compatibility and feature parity.
- [ ] Migrated features pass denial, version mismatch, revocation, interruption,
      upgrade and removal tests. No fallback bypasses the selected sandbox.
- [ ] Events and hooks preserve authority; denied or failed extensions cannot
      block cleanup or widen permissions. Commands, context and views handle
      unsupported clients and untrusted, bounded content.
- [ ] The [release packager](../../scripts/package-macos-dmg.sh) produces a
      signed integrated image below **1,474,560 B**; the
      [mounted checks](../../scripts/check-macos-dmg.sh) pass. Record startup,
      idle RSS and peak memory against 25A, including any accepted regressions.
- [ ] Verify Linux and other affected release targets separately. Preserve
      unsupported-platform denials and document any remaining limitations.
- [ ] Publish the core inventory, supported contract versions, migration
      instructions and the Task 26–28 boundary review before later feature
      work is scheduled.
- [ ] Record the `0.6.0-beta` release and its core commitments. Confirm the
      `0.6.x` repair-only rule and the stable baseline before `0.7`; do not
      ship an incomplete experimental boundary as stable.

After `0.6.0-beta`, first consider instructions, data, existing tools and
external workflows before touching the core. During the `0.6.x` maintenance
line, restrict changes to repairs and compatibility. Before `0.7`, finish
those repairs and record the frozen responsibilities and boundary. After
`0.7`, small reviewed core evolution remains possible under the rules above;
ordinary optional modules ship on their own schedule. Any proposed core
addition needs a concrete user workflow, an explanation of why existing
boundaries cannot support it, a compatibility plan and measured package and
runtime costs. Keep the core small enough to maintain without making users
install extensions for ordinary coding.
