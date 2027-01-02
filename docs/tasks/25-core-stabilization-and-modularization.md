# Task 25: Core stabilization and modularization

**Status: `v0.6.0-beta` published 2026-12-28. The `v0.6.1-beta` candidate records completed Windows desktop/MXC acceptance; the pre-`0.7` stable baseline remains open.** The [Task 24 release evidence](24-session-task-scheduling.md#release-evidence)
establishes the feature set. Use the [fixed macOS comparison](../measurements.md#task-25a--macos-container-comparison)
for development. The [published Linux baseline](24-session-task-scheduling.md#remaining-release-checks)
passed in a full-system Debian guest.
Completing Task 25 releases
`0.6.0-beta`. The `0.6.x` line is the final core repair window. Before `0.7`,
freeze the core's responsibilities, trust boundary and stable contracts, not
all future evolution: `0.7` and later allow small, reviewed core additions.
The [combined measurements](../measurements.md#task-25-combined-macos-builds)
describe local artifacts. The companion and Goal package are experimental.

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

Preserve the shipped [Task 24](24-session-task-scheduling.md) eligibility
rules. Verify the Linux release archive with the native task check;
macOS measurements cannot satisfy it. Freeze new product
features during Task 25. Use [Task 30](30-conversation-rewind.md),
[Task 31](31-foreground-to-background.md) and
[Task 32](32-code-checkpoints.md) only to check that the boundary can support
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

[Task 26](26-final-core-boundary-and-freeze.md) owns the remaining baseline
review and the `0.7.0` release gate. Its boundary work targets `0.7.0`, outside
the `0.6.x` repair line. [Tasks 27+](27-external-extension-host-and-ecosystem.md)
deliver product features externally.

The Task 25 milestone and the following maintenance line have distinct rules.
Tasks 30–32 are separate proposals and are not automatically included in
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

A prior [Task 24 measurement](24-session-task-scheduling.md#internal-verification)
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

### Release inventory

Use the [release workflow](../../.github/workflows/release.yml) and
[multicall manifest](../../crates/nxa-cli/Cargo.toml), not a default Cargo
build, to decide what counts toward the package.

| Distribution | Current contents and prerequisites | Scope of the comparison |
| --- | --- | --- |
| macOS arm64 | Swift/AppKit/WebKit launcher, multicall and shell/Python configuration wizard; `container,session-tasks-internal` | The DMG includes all three. The terminal tarball omits the launcher. |
| Linux x86_64 | Same features, multicall, wizard and archive installer; Python 3 for installation, `bwrap` for sandboxed commands | Different package profile; compare separately. |
| [Windows x64](../../packaging/windows/README.md) | `windows-beta`, desktop and console executables in the ZIP; external WebView2 Runtime and MXC for desktop, no Unix wizard | Snapshot store; no Container or background tools. Terminal does not offer the desktop MXC mode. |
| [WebVM](../../website/README.md) | i686 musl guest without the three native feature flags; site, VM and bridge shipped separately | Guest and site sizes are not DMG savings. |

On the native Unix packages, Web and desktop use authenticated loopback
Server for live work; TUI owns a private Headless stdio child. The
in-process development TUI is excluded. The fixed macOS local-only
comparison is **1,408,794 B** including the capabilities below other than
Container. Unless stated otherwise, marginal compressed costs are unknown,
not zero; measure them individually before extraction.

| Core owner | Current consumers and dependencies | Required behavior when unavailable or denied |
| --- | --- | --- |
| Runtime and bootstrap | Both hosts share provider selection, protocol adapters, run admission, context limits, tool results and recovery. [One-shot](../../crates/nxa-headless/src/one_shot.rs) uses the configured model without tools or history. | Reject invalid configuration or missing credentials. Never expose operator credentials or delegate approval to a model. |
| Local tools and policy | Both hosts bind project reads, list, search, write, patch and bounded execution to host policy. Local commands require the platform sandbox. | Refuse unavailable execution. Preserve Plan restrictions, strict approvals, network policy, deadlines and actual effect status. |
| History and scheduling | [Unix store](../contracts/04-session-store.md), TUI history and configured Server history; operator inbox, steering and [eligible session tasks](../contracts/02-tool.md#session-task-commands-task-24). | Restore without replaying effects or grants. No command adoption on restore; stdio collects explicitly. Revocation or close stops owned work. |
| Client and platform adapters | CLI dispatch, project selection, input, attachments, approval, status, cancellation and errors. Web assets are embedded; the TUI uses [negotiated stdio](../contracts/06-stdio-protocol.md). | Reject unsupported actions explicitly, retain drafts on rejected input and report failed persistence. |
| Integration host | Unix Skills supply instructions. Web/desktop plugin import registers sandboxed tools; [scoped extension control](../contracts/07-extension-control.md) requires an explicit trusted host. | Missing Skills confer no privileges; missing or revoked registrations cannot run. No automatic activation or broad bearer delegation. |

The [sample plugins](../../plugins/README.md), MCP bridge, language servers,
[SDKs and Goal host](../../extensions/README.md) already ship separately.
Their optional runtimes and data are external costs. Their host-side
validation, adapters and cleanup still count toward the core.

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

### Local workflow evidence

The [fixed macOS comparison](../measurements.md#task-25a--macos-container-comparison)
without Container is a test of local operation, not the final core package.
The [mounted checks](../../scripts/check-macos-dmg.sh) exercised dispatch,
configuration, cancellation during streaming, approvals, restore without
replay and Plan write denial. The additional [workspace handoff](../../crates/nxa-tui/tests/workspace_onboarding.py)
passed all five scenarios, including continued use of one saved session
across Server, TUI and direct stdio with each turn recorded once.
The [coding fixture](../../crates/nxa-tui/tests/core_workflow.py) also
passed against that signed binary on both Server and Headless. Each run
checked eight tool outcomes, including the expected failing check, the
failure text returned to the model, a corrective patch, a passing rerun and
the complete final workspace contents.

With `nxa server --port 0`, loopback GETs for `/`, `/health` and the four
minified assets (`app.js`, `app.css`, `i18n.mjs`, `zh-CN.mjs` under
`/assets/`) returned HTTP 200 and nonempty bodies. This checks asset
delivery, not browser interactions. With a temporary tools root, explicit
`--execution container` and digest-pinned gateway and worker references,
Server (`--tools real --container-image`) exited 2; Headless (`--stdio
--workload-image`) exited 1 with `protocol-error` / `startup-failed`.
Both reported disabled Container execution before accepting any local work.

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

### Consumer review against the current release

Use the existing contracts below for the first consumers. The priority table
that follows describes possible additions, not advertised capabilities.

| Boundary | Usable today | What would justify a new contract |
| --- | --- | --- |
| Events | Goal owns a private stdio child. The [scoped projection](../contracts/07-extension-control.md#8-scoped-observation-engine-e15e17-prototype) is experimental, single-reader and not durable replay. | A second observer must not compete with the operator; require bounded independent delivery and explicit gaps before sharing. |
| Hooks | The host checks effects; observing a completed tool cannot intercept it. | Task 32 needs acknowledged pre-write capture, not a blanket callback for every tool. |
| Commands | The [Goal host](../../extensions/apps/goal/README.md) owns `/goal` and validates its static registry. | Shared discovery needs a real client, name collision rules and an explicit grant for each requested operation. |
| Context | Skills supply selected instructions. Runtime controls inclusion and history. | A memory provider must demonstrate attribution, expiration, budget enforcement and measurable retrieval quality before activation. |
| Tools | The [LSP sample](../../plugins/README.md#multi-language-code-navigation-with-lsp) uses a separately installed command and a session worker. | Exercise revocation, deadline and worker teardown through the existing plugin profile before adding another transport. |
| Services | Container file worker v2 is bounded but does not cover execution or lifecycle. | Prove an independently installed backend can manage a full session under host policy; see [Container analysis](#first-extraction-container). |
| UI | Existing clients render their own controls. Goal's output is not a shared view. | Require one real cross-client view with inert content and separately authorized actions before defining a vocabulary. |
| State | Goal persists its own workflow state separately from the session store. | A shared storage grant needs a consumer with explicit scope, quota, revocation and deletion requirements. |

### Proposed priorities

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
Goal, the sample LSP plugin, the Container backend or the Task 30–32 boundary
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

### Check the boundary against three extensions

| Follow-up | Must remain possible after the freeze |
| --- | --- |
| [30 — Conversation rewind](30-conversation-rewind.md) | Core reconstructs context, persists the selected history and retires discarded work. The extension owns the rewind workflow. |
| [31 — Foreground to background](31-foreground-to-background.md) | Core transfers supervision of the same process with explicit authority and one cleanup owner. External automation cannot grant permission. |
| [32 — Code checkpoints](32-code-checkpoints.md) | Host can coordinate pre-write capture and authorized restoration. An optional first-party extension owns snapshots, diffs, retention and restore proposals. |

The following is a design review, not a list of implemented operations.

| Task | Successful transition | Interrupted transition | Missing contract |
| --- | --- | --- | --- |
| 30 | Client selects a message; Runtime validates the live revision, retires discarded work and rebuilds from retained source. Store commits the active boundary before the client receives an editable draft. | If inbox delivery wins withdrawal, report delivery and revalidate the run. If persistence fails after cancellation, keep the previous committed history recoverable and report stopped work; never replay tools. | A revision-checked active boundary in append-only history and invalidation of stale events, summaries and provider continuations. |
| 31 | Host rechecks background permission and capacity for the exact live call. One supervisor keeps the process, pipe cursors and deadline, publishes the task and returns one receipt. | If exit wins, report the foreground result and free the reservation. After a lost acknowledgment, reconcile by call identity; cancellation still targets the same owner. | Negotiated transfer with an atomic outcome and a shared foreground/background supervisor. A new `host_exec` call cannot implement transfer. |
| 32 | Host checks workspace and grant before a tracked write. Extension confirms bounded preimage storage and later proposes a diff. Host confirms restore, checks expected file identity and state, and applies authorized changes. | A capture timeout cannot count as coverage. Stop a restore on conflict or lost acknowledgment, reconcile actual file states and report partial file and conversation outcomes separately. | Pre-mutation acknowledgment, scoped snapshot lifetime and a conflict-checked restore plan. A post-write event cannot recover the preimage. |

Defer unused hooks, shortcuts, checkpoint storage and new UI surfaces to
their respective tasks.

## 25E — Extract optional capabilities

Use the least powerful mechanism that fits. Candidate ownership and
conditions are:

| Candidate | Current consumers, dependencies and cost | Proposed owner and failure boundary |
| --- | --- | --- |
| P0 Container | Unix Server and Headless; Docker and local pinned images. Fixed DMG delta 48,912 B. | Execution backend. Reject unavailable isolation, never use local execution instead. Prove lifecycle parity before removal. |
| P1 Provider presets | Web, TUI and Unix wizard share provider choices. The whole wizard is 28,204 B uncompressed, not all preset data. | Validated data for recommendations only if smaller. Keep manual entry, defaults, destination checks and credential binding in the host. |
| P1 [Free discovery](../../QUICKSTART.md#free-auto) | Web and terminal use anonymous public catalogs and inference after notice. Availability and quotas vary. | Catalog updates may be data. Host fixes trusted origins and refuses keys; offer retry or explicit configuration if none qualify. Never replay a failed task. |
| P1 [Helper roles](23-unified-engine-and-platform-boundaries.md) | Eligible Unix sessions make extra model calls. Stdio Explore/Propose require explicit collection; writable Edit needs separate host authority. | Optional guidance may become Skills. Host verifies proposals, file ownership and edit grants; stale proposals cannot authorize a write. |
| P2 Web browsing and previews | Browser and desktop use embedded assets and project-bound routes. The four minified files total 363,498 B before compression, not the cost of previews alone. | Optional advanced rendering only. Keep selection, completion, attachment validation and basic image input. Deny unsafe paths and retain the draft. |
| P2 `/btw` | Web/desktop makes a separate bounded, tool-free model request through Server. | Retain until an extension can receive scoped context and show an ephemeral reply without duplicating history or disrupting a run on failure. |
| P3 Advanced context policies | Shared Runtime; optional summary calls cost tokens and time. Archive lookup needs stored source. | Extensions may suggest bounded inputs only with a consumer. Runtime preserves source, tool pairing, request selection, limits and recovery when summaries fail. |

**Retention review (fixed arm64 build).** Distinct matching production
literal fragments in the multicall were 1,474 B for presets (another 646 B
in the wizard), 1,449 B for Free, 3,926 B for Helper roles (2,143 B of
guidance), 1,638 B for browsing/previews, 1,998 B for `/btw` and 10,602 B
for context policies. These are attribution samples, **not** removable code
or compressed savings. Search decoded strings of at least eight UTF-8 bytes
in `__TEXT,__const` and `__TEXT,__cstring`, splitting format placeholders
and including corresponding Chinese translations. Count each distinct
fragment once per candidate; shared strings can overlap.

Retain all six for this cycle. Preset data would require synchronized
validation in two runtimes. Free's trusted destinations, consent and
credential isolation are inseparable from catalog selection. Optional
Skills may supplement Helper guidance but cannot replace its authority
rules. Preview still needs safe project reads and draft recovery. `/btw`
needs scoped history access and ephemeral presentation, and context policies
need lossless recovery across tool pairs. Revisit when a concrete consumer
provides those guarantees and a matched package demonstrates a net benefit.

### First extraction: Container

Start with the [current Container implementation](../../crates/nxa-container/src)
and [worker compatibility rules](../../extensions/apps/container/README.md). Trace allocation,
file tools, command dispatch, gateway/network policy, ownership and shutdown
through Server and Headless. Identify what is already outside the package.
Disabling a Cargo feature demonstrates size potential only.

**Current implementation trace.** [Server](../../crates/nxa-server/src/cli.rs)
selects allocation and project grants; [Headless](../../crates/nxa-headless/src/stdio.rs)
uses the unmanaged path. [Shared session assembly](../../crates/nxa-bootstrap/src/session.rs)
binds the effective project, images and settings, selects managed or disposable
tools and applies container policy. The [file protocol](../../crates/nxa-container/src/worker_protocol.rs)
carries only read/list/search/write/patch and budgets. It does not establish
network authority, spawn workloads or cancel work. [Command execution](../../crates/nxa-container/src/exec.rs)
has a separate transport; uncertain dispatch can invalidate shared state.
[Allocation](../../crates/nxa-container/src/allocation.rs) owns run leases and
[ownership tracking](../../crates/nxa-container/src/ownership.rs) supports cleanup.

An alternate integrated build can serve as a compatibility control, but
replacing the main executable fails the independent-install requirement.
Evaluate a companion first: keep the existing file protocol inside the
backend, bind its lifetime to a host-owned session, and account for the
cost of admission, cancellation, effect reconciliation and cleanup in the
host. The [fixed comparison](../measurements.md#task-25a--macos-container-comparison)
leaves 11,206 B of net DMG growth at the first recovery target. Retain
integrated support until both clients pass the replacement checks.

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

**Distribution decision.** Keep the integrated Container release for this
gate. The [experimental companion](../../extensions/apps/container/README.md#local-container-backend-companion)
is a real alternative build, with 17,060 B of [measured host savings](../measurements.md#task-25-combined-macos-builds)
but an extra 348,282 B download for Container users. Current installations
need no migration. A separate copy of the whole host would duplicate the
runtime and require replacing the agent. The companion instead moves Docker
and workload execution into a trusted child; host-side leases, approvals,
project mapping and fixed tool contracts remain shared. Require native
platform acceptance and a supported upgrade path before changing defaults.

The [Goal installation guide](../../extensions/apps/goal/README.md) and
[LSP sample](../../plugins/README.md#multi-language-code-navigation-with-lsp)
use explicit local installation and activation. Neither requires special
access to the agent or a new extension registry.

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
| Checkpoints ([Task 32](32-code-checkpoints.md)) | Mutation hooks, restore authority, state, declarative preview. |
| Supervisor | Event observation, command actions, recommended hooks and notifications. |
| `/btw` | Commands, scoped context access, ephemeral output and UI. |

Not every case belongs in `0.6.0-beta`. Check the design against those that
have a concrete consumer and leave the others as compatibility targets.
Goal, LSP and Container are the first existing checks. Code Checkpoints is
the planned first-party extension check for the Task 30–32 sequence.

**Offline preflight, macOS arm64, 2026-12-28.** On the fixed local build
without Container, the TypeScript suite passed 44 tests, including Goal's
private-child integration against the signed multicall. The Python SDK passed
20 tests and the LSP sample passed four standalone fake-peer tests. These
last two checks do not exercise installation into the packaged host.

```sh
NXA_TEST_BINARY="$out/measurement-no-container/nxa.app/Contents/Resources/nxa" \
  node --test extensions/sdk/typescript/tests/*.test.mts extensions/apps/goal/tests/*.test.mts
PYTHONPATH=extensions/sdk/python/sdk python3 -B -m unittest discover \
  -s extensions/sdk/python/tests -p 'test_*.py'
node --test --test-name-pattern=LSP plugins/tests/plugins.test.mjs
```

**Combined acceptance on macOS arm64.** The final integrated host passed
the 50-test TypeScript suite, including installed Goal activation, rejected
updates, compatible side-by-side update, rollback and data retention/deletion.
The [installed LSP test](../../crates/nxa-tui/tests/plugin_lifecycle.py)
passed approved hover with a fixture peer, denial, stale decisions, malformed
and incompatible imports, revocation during approval, replacement, rollback
and removal with an unrelated core read still working.

The integrated and companion hosts both passed the [offline coding workflow](../../crates/nxa-tui/tests/core_workflow.py)
on Server and Headless with cached arm64 Docker Desktop images, networking
disabled. Both checked the container working directory, non-root identity,
capabilities, read-only root and absence of external routes. The companion
passed concurrent Shared/Dedicated and multi-project checks, mode changes,
stale scope denial and cancellation after an observable file effect. No
ownership files or test containers remained. [Backend checks](../../extensions/apps/container/README.md#offline-acceptance)
also rejected protocol revisions 0 and 2, disconnected during execution,
then reopened and observed the original effect exactly once. Fake peers
covered a crash after accepting a write, incorrect capability, stale and
malformed replies. A cold switch between two independently installed builds
(release → debug → release, same revision) passed both clients at each step.
Removing both executables rejected Headless Container startup; both local
coding loops remained usable. This tests replacement mechanics, not an
upgrade between two published versions. The subsequent `0.6.0-beta`
candidate also passed both clients against the earlier local backend
(`0.5.4-beta.1`), its own backend and rollback to the earlier one. The
earlier companion host passed with the candidate backend. Both builds
negotiate revision 1; neither companion was publicly distributed.

**Authority and failure checks.** Run the offline suites sequentially:

```sh
cargo test -p nxa-container -p nxa-extensions --features companion-client,companion-server \
  --offline --locked --quiet -- --test-threads=1
cargo test -p nxa-headless --features container,nxa-server/container-companion \
  --locked --offline --test stdio -- container --test-threads=1
```

The first command passed 92 Container unit, 10 integration and 47 extension
tests. Four ignored cases include the child fixture and opt-in Docker tests;
the two [live lifecycle cases](../../extensions/apps/container/README.md#offline-acceptance)
also passed separately with the candidate backend. Reversed concurrent
responses reached their own callers, a lost close acknowledgement blocked
replacement, and the handshake timeout and environment allowlist were tested.
The extension tests cover grant expiry and revocation, filtered events,
bounded queues, explicit gaps and reconnect without invented history.
Goal's installed-host and compatibility tests cover interrupted work, static
commands and missing read-only capabilities. LSP covers untrusted bounded
results and revocation. General pre-effect hooks, contributed context and
shared declarative views remain design targets, not public APIs.

A working boundary has concrete evidence: an external consumer can provide
its declared capability, survive denial and interruption, and be installed
or removed without editing, rebuilding or republishing NXA. If a useful
consumer requires a private core change, either the contract is incomplete
or the feature is trying to change core policy. Record that distinction
instead of adding an undocumented shortcut. Do not count a degree of
extensibility that only exists as an internal Rust interface.

## 25H — Release `0.6.0-beta` and freeze criteria

**Published `v0.6.0-beta`.** The annotated tag points to merge commit
[`22556d0adc54e5837f638bc5d0124aea05d2ac8f`](https://github.com/immane/nxa/commit/22556d0adc54e5837f638bc5d0124aea05d2ac8f)
on `main`. [CI](https://github.com/immane/nxa/actions/runs/52243418304) and
[CodeQL](https://github.com/immane/nxa/actions/runs/52243417147) passed. The
[release workflow](https://github.com/immane/nxa/actions/runs/52243675185)
built the packages, verified the archive, signed macOS bundle, installed
Linux CLI/TUI and native sandbox checks, Windows CLI and size limit, and
published all 14 assets. The macOS DMG's mounted checks included both local
coding workflows in Server and Headless; the Linux sandbox job passed
Bubblewrap 0.11.1 probes and task collection on Ubuntu 26.04. The WebVM job
built the i686 musl CLI only; browser smoke checks were recorded pre-release.
The [release](https://github.com/immane/nxa/releases/tag/v0.6.0-beta) was
downloaded after publication, and all seven checksum files passed
`sha256sum --check --strict`. The Windows executable matches the copy in
its ZIP, whose manifest names the published commit; the Linux archive
manifest names the same commit with `source_dirty: false`.

| Published asset | Bytes | SHA-256 |
| --- | ---: | --- |
| `nxa-0.6.0-beta-aarch64-apple-darwin.dmg` | 1,453,034 | `76789399b2bba58746c1fd3d298f8a1c82d833cbe45fb5139f7d55ec6123b0ca` |
| `nxa-0.6.0-beta-x86_64-unknown-linux-gnu.tar.gz` | 2,439,412 | `4749b112318b0915e11a4c582480d98e206b03cb9e0da39aa3720189ce96a6b9` |
| `nxa-0.6.0-beta-x86_64-pc-windows-msvc.zip` | 2,850,256 | `c4e749f2efd9d1d5a0c9b2627c79e2f864c40f36db4a69e88d6ec02deafb537d` |
| `nxa-darwin-arm64.tgz` | 2,155,346 | `3e8d80aaf0e11861f7565b3006190e0161bf80ef1b48ec5fa31fa96f289525e2` |
| `nxa-linux-x64.tgz` | 2,449,007 | `bc17eaca12172f040ef634b59472438d93653bc2ac20636b4d754778541615b4` |
| `nxa-windows-x64.exe` | 6,996,992 | `272d6820e60096256578ac11bcfa7f37a9b5ddc79f5842dd57383214f94af169` |
| `nxa-i686-linux-musl` | 4,827,964 | `e46f9e3d3d02079b96e9cd650e99b27dc9c147c55e71a7bd3319e4ca3a82edf7` |

Windows desktop/MXC acceptance remains open at the published `v0.6.0-beta`
revision; it was completed on Windows 11 x64 for `v0.6.1-beta` and recorded
in the [Task 22W acceptance record](22w-windows-session-store.md).

### Release notes

- The integrated macOS host retains the Task 24 features. Concurrent command
  output no longer loses bytes when a short read crosses a drain boundary.
- [Stdio revision 1](../contracts/06-stdio-protocol.md) remains the private
  child transport for Goal. Its format-1 local bundle needs an explicit
  Node host and separate private state. The LSP sample uses the existing
  session plugin manifest v2 and requires operator import and grants.
- [Companion revision 1](../../extensions/apps/container/README.md#protocol-and-failure-behavior)
  and worker v2 are private Container protocols, not third-party execution
  or administration APIs. Use the integrated host for existing installations.
  No default configuration, session history or plugin grant migration is
  required. No general hook, renderer or context-provider API is advertised.
- The [release notes](../releases/v0.6.0-beta.md) and [local checksums](../measurements.md#task-25-combined-macos-builds)
  identify the `0.6.0-beta` build. The Windows desktop/MXC limitation below
  remains documented in the release.

### Platform evidence (2026-12-28)

These checks preceded the tag and evaluate a local `0.6.0-beta` working tree
based on `baae8ca2`; the published artifacts were rebuilt from `22556d0a`.
The [release notes](../releases/v0.6.0-beta.md) map the contracts and
migration instructions to the [core inventory](#release-inventory) and
[review of future consumers](#check-the-boundary-against-three-extensions).
The release workflow repeated applicable build and installed checks at the
published commit as listed above; the gate notes in this table record the
state at local candidate acceptance.

| Target | Evidence | Remaining gate |
| --- | --- | --- |
| macOS arm64 | In addition to the [DMG](../measurements.md#task-25-combined-macos-builds), packaged the two signed Resources executables as `nxa-darwin-arm64.tgz` (2,172,230 B). Extracted to a path with spaces. `scripts/check-release-cli.py` and `scripts/check-unix-sessions.py` passed. `NXA_SESSION_BINARY` set to that CLI: all 12 `scripts/test-migrate-macos-sessions.py` cases passed. | Repeat on the release revision; these checks do not cover Finder or the oldest supported OS. |
| WebVM | Offline `nxa-webvm-builder:p1` with rustc 1.99.0 and esbuild 0.28.2, `cargo build --locked --offline -p nxa-cli --profile release-linux-package --target i686-unknown-linux-musl`. Static Intel 80386 ELF, 4,852,540 B of 16,777,216 allowed. `scripts/webvm/spike-v86.mjs` passed in Chrome with the production guest (28.8 s) and a separate fixture guest with `--with-mock` (30.4 s). | Rebuild on the release revision. Guest checks do not cover native Linux. |
| Windows x64 | [Native Windows tests and desktop build](https://github.com/immane/nxa/actions/runs/52233065127) and [extracted CLI smoke](https://github.com/immane/nxa/actions/runs/52233065443/job/161525079110) passed on `windows-2025` at `6ec92b86` (ZIP 2,850,260 B). | Interactive desktop and real MXC verification remain open. |
| Linux x64 | Installed GNU archive passed the [task and sandbox checks](24-session-task-scheduling.md#remaining-release-checks) and both local coding loops in an independent Debian x86_64 guest. | Repeat on the clean release revision in Ubuntu CI. |

**Cross-platform build rehearsal.** At `5249a559`, the
[build-only workflow](https://github.com/immane/nxa/actions/runs/52234717819)
produced seven artifacts and seven matching SHA-256 sidecars. The macOS DMG
was 1,453,078 B. The [Linux sandbox job](https://github.com/immane/nxa/actions/runs/52234717819/job/161532173009)
verified the Ubuntu 24.04 archive on Ubuntu 26.04 with Bubblewrap 0.11.1,
including task collection, cleanup and both coding loops. These CI artifacts
are distinct from the local measurements and the final release.

**Linux candidate.** Built offline with `rust:1.99.0-bookworm` (amd64),
esbuild 0.28.2 and `python3 scripts/package-release.py --offline --output-dir /dist`.
The manifest records `source_dirty: true`, `release-linux-package` and
`container,session-tasks-internal`. The archive was 2,455,876 B, installed
multicall 5,452,320 B and terminal bundle 2,465,143 B. Installed under a
path containing spaces, `check-unix-sessions.py`, `check-release-cli.py`,
`input_pressure.py --multicall` and all eight `stage3_parity.py --multicall`
checks passed.

Booted a fresh QEMU x86_64 guest with the same Debian kernel and packaged
`bwrap` as the published baseline, no external NIC and UID 1000. Both
[CI probes](../../.github/workflows/ci.yml) passed without altered flags.
After extracting and installing the candidate inside the guest, the
[Linux release task check](../../crates/nxa-tui/tests/linux_release_tasks.py),
`core_workflow.py --multicall` and `workspace_onboarding.py --multicall`
passed. Additional offline probes passed HTTP task lifecycle, denial and
shutdown, stdio close and EOF cleanup, and TUI `:tasks` paging and stop in
the same boot (guest exit 0). The release job now runs the task check and
coding loop. This verifies local execution, not Docker network isolation.

Both WebVM runs installed the candidate over the guest channel, checked CLI
version, PTYs, Web authentication, origin rejection and sandbox teardown.
The production image has no mock provider (request rejected with HTTP 400).
The fixture adds `scripts/webvm/fixtures/{mock-config.json,server.env,nxa-mock-model.c}`
as guest configuration, environment and a compiled static test server. It
also verified `host_exec`, `host_read`, streaming cancellation and `WEB_CANCEL`.

Local SHA-256, verified against the generated sidecars:

```text
c0f43068f8300136307be549be0677c684874e5bae4358c500553a1f96ea772f  nxa-darwin-arm64.tgz
91ec7b662637b37d512fe2d72a714e42bbeea30ccf4ecef98db46e4108e8f69e  nxa-i686-linux-musl
bd7e7d6f8bcab78ef486ff758fc9343cba9f752f78ba232962e29a4d899c035f  nxa-0.6.0-beta-x86_64-unknown-linux-gnu.tar.gz
7d8e66bb68b8e8d481b450aad69dfd1b060dd71d4ee655826cad22e7418f469e  nxa-linux-x64.tgz
```

**Windows prerequisite.** The separate `mxc-component-v1.1.0` release now
publishes `nxa-mxc-1.1.0-x86_64-pc-windows-msvc.zip` (4,483,093 B), its
`.sha256` sidecar, and the pinned
SHA-256 `d68b7f612d9c73da85a42f91a20321d4c3c3499c72cdc74162be44d5bfcfc228`.
The ZIP includes Microsoft's MIT notice and the pinned npm executor; do
not substitute the different GitHub binary. The main release does not
upload this component. Publication is not a native validation result;
keep the following gates separate:

1. Run [Windows port](../../.github/workflows/windows-port.yml) with
   `package_desktop` on the reviewed ref. Before promoting MXC, use the
   exact published ZIP on clean Windows x64 for the [native component checks](16-windows-native-port.md#separate-mxc-component-for-windows-beta),
   including probe, launch and loaded-module review. The workflow's two
   archive tests do not launch the executor.
2. Run `verify_mxc_release` on the reviewed ref to verify download,
   partial installation and offline reuse. Then perform
   [desktop acceptance](../../packaging/windows/README.md) with a fresh
   profile. A synthetic ZIP or a preinstalled cache cannot verify first
   launch.

**Freeze record.** The published `v0.6.0-beta` establishes the
[repair-only policy](#version-and-freeze-policy) for `0.6.x`. Preserve the
host authority boundary, wire revision 1 semantics and negotiated capability
names. Goal format 1, the scoped control experiment and the private Container
protocols do not become stable extension APIs by inclusion in this record.
The `0.7` baseline requires a separate review after the repair window.

### Acceptance checklist

Follow the [testing guide](../testing.md). Record revision, commands, results
and platform-specific gaps. Check off only demonstrated outcomes.

- [x] Task 24 acceptance and the release feature set are recorded.
- [x] Matched baseline, Container comparison, per-candidate decisions and
      combined final measurements are reproducible.
- [x] The core-only install completes the local coding workflow. A second
      run with optional packages verifies compatibility and feature parity.
- [x] Migrated features pass denial, version mismatch, revocation, interruption,
      upgrade and removal tests. No fallback bypasses the selected sandbox.
- [x] Events and hooks preserve authority; denied or failed extensions cannot
      block cleanup or widen permissions. Commands, context and views handle
      unsupported clients and untrusted, bounded content.
- [x] The [release packager](../../scripts/package-macos-dmg.sh) produces a
      signed integrated image below **1,474,560 B**; the
      [mounted checks](../../scripts/check-macos-dmg.sh) pass. Record startup,
      idle RSS and peak memory against 25A, including any accepted regressions.
- [x] Verify Linux x64 separately with the original sandbox and the installed archive.
- [x] Verify the Windows package and extracted CLI on native x64 CI.
- [x] Finish Windows desktop and MXC acceptance on a clean Windows 11 x64
      host. The packaged `86a381c6` app passed first-run MXC download, branded
      startup/retry, WebView2 workspace and the loopback provider checklist on
      a disposable synthetic profile; see the Task 22W and Windows
      measurements records. Preserve unsupported-platform denials and the
      published release's limitations; hardware power-loss ordering remains
      unproven.
- [x] Publish the core inventory, supported contract versions, migration
      instructions and the Task 30–32 boundary review before later feature
      work is scheduled. These are in the published `v0.6.0-beta` revision.
- [x] Record the `0.6.0-beta` release, tag, source commit, workflow runs,
      artifacts and checksums, and confirm the `0.6.x` repair-only rule.
      Experimental boundaries remain explicitly labeled, not stable APIs.
- [ ] Before `0.7`, finish the `0.6.x` repairs and record the frozen core
      responsibilities, boundary and stable baseline. [26A](evidence/26a-consumers.md#1-baseline-and-task-25-disposition)
      pins the repair reference and assigns release follow-ups to 26L.
      Final sign-off remains with 26M.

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
