# Extensibility: applications above one runtime

**Status: design proposal with a narrow working pilot.** The
[decision log](decisions/02-extension-boundary.md) separates established
constraints from experiments. [Contract 07](../contracts/07-extension-control.md)
owns transport semantics. [Goal](../../extensions/apps/goal/README.md) owns the example,
state and recovery procedures. [Task 20](../tasks/20-extensibility.md) tracks
dependencies, verification, budgets and outstanding gates.

**Keep the Agent Small. Make the Context Smart.** A run is the runtime's
unit of execution. An objective is the application's unit of success. A
policy that can tell when to request *another* run need not be able to
intercept a model turn, grant access to a tool or replace the agent.

## 1. Source audit and reuse

Baseline: `46e72a5`. Paths below are relative to `crates/` unless indicated.
**Existing** means exercised by the named code/tests, not general security
acceptance. **Partial** identifies the missing contract. This audit supersedes
historical milestone descriptions only as a snapshot of implementation.

| Surface | Existing behavior and evidence | Gap / next seam |
| --- | --- | --- |
| Domain, execution | `nxa-core/src/{commands,approval,provider,store,tool}.rs` defines typed requests, bindings, events and ports. `nxa-runtime/src/runtime.rs` owns `submit_source`, provider and tool turns, admission, intent, outcomes, cancellation, quarantine and `finish_run`. `nxa-integration/tests/{stale_and_duplicates,backpressure,disconnect_and_snapshot}.rs` exercise boundaries. | **Existing** single-run engine. No plugin-supplied state transition, mutable loop or direct tool executor is needed. |
| Assembly, provider | `nxa-bootstrap/src/{lib,session,delegation}.rs` loads settings, opens stores, resolves credentials, builds tools and admits adapters. Server and stdio still assemble transport-specific sessions. `nxa-openai/src/provider.rs` and protocol adapters normalize Chat Completions, Responses and Messages. Headless `prepare_live_run` freezes a selection before acceptance. | **Partial** per-run selection, no extension model grant. Reuse configured IDs and admission, never expose endpoints, credential references or raw provider clients. |
| Context | `nxa-context/src/lib.rs` estimates, protects paired exchanges, projects old results and labels derived memory/evidence. `nxa-runtime/src/runtime/{context_compaction,archive}.rs` budgets summaries, previews and session-bound `host_archive` range/search. See `nxa-integration/tests/context_compaction.rs` and archive tests. | **Existing** bounded projection and retrieval, **missing** attributable third-party contributions. A summary is neither evidence nor permission to retry. |
| Persistence | `nxa-session/src/{lib.rs,append/}` implements the shared revision-6 append-only store with streamed metadata, per-session logs, shared store/checkout guards, index/per-session locks and publication recovery. Runtime persists intents before eligible side effects, records outcomes and protects uncertain history. Server storage is optional; the TUI opens the shared/checkout store by default; interactive Headless can open history. Old, mixed or `.migration.json`-marked layouts fail closed without conversion. See `nxa-server/tests/session_store.rs` and Headless restore tests. | **Partial** conversation restore, no durable command receipt or objective recovery. Do not open the private store behind the runtime or infer a resumed run. |
| Interfaces | `nxa-wire/src/{envelope,frame,event,client}.rs`, `nxa-headless/src/stdio.rs`, `nxa-server/src/{server,json,http,auth}.rs`. `nxa-headless/tests/parity.rs` compares ordinary completion, denial, approval and cancellation. Wire fixtures cover legacy readiness and payloads. | **Partial** v1 pipe negotiation, authenticated loopback HTTP/SSE and snapshots. No general public version negotiation across both, no shared scoped principals. Private pipes predate this pilot. |
| Inbox | Server `PromptInbox`, `submit_run`, `watch_inbox_run` and runtime `steer`/`deliver_steering` separate admission, FIFO receipts and next-boundary delivery. Web uses `submission_id`, polls `/inbox` and streams one run. See `web_inbox.mjs` and [task 13](../tasks/13-session-prompt-queue.md). | **Server only** queue/steer and `/btw`; no durable pending queue. Goal submits after reconciliation, not into an emulated queue. Extract shared semantics only if another transport requires them. |
| Delegation | `nxa-runtime/src/delegation.rs` handles worker admission, claims, handoff and cancellation. Server offers qualified local read/Propose/Edit Helpers with file ownership, while stdio can register read-only Helpers with explicit collection. `nxa-server/tests/writable_helpers.rs`, Headless `helpers_run_read_only_over_stdio_with_explicit_collection`. | **Partial**, in-memory and capability-dependent. Helpers answer a parent; they do not own user objectives, durable schedules or authority over other sessions. |
| Commands and tools | Server plugin catalog, `nxa-tools/src/{plugins,exec/session}.rs`, `nxa-runtime/src/policy.rs` and runtime dispatch implement bounded v1 argv/v2 JSON command tools, optional shared worker per registration, revocation, exact-call and scoped run/session approvals. See [tool guide](04-tool-plugins.md). | **Existing** sandboxed tools under operator trust. No corresponding application command registry, general Control grant or hostile-code isolation. A Skill is content, not executable control. |
| Clients | `nxa-cli/src/main.rs` dispatches live tool-free `run` and interactive child modes separately. `nxa-tui/src/{backend,slash}.rs` supports packaged stdio and development local wiring. `nxa-server/{src/web.rs,web/app.js}` serves fixed assets and renders the API. `packaging/macos/NXA/main.swift` and [Windows packaging](../../packaging/windows/README.md) use native WebViews. | **Existing** standalone surfaces, no common declarative contribution model. Preserve the fixed embedded assets, CSP and explicit approval UI. Do not put experimental host code in `web/`. |
| Distribution | `nxa-cli/Cargo.toml` disables the TUI's default features in multicall builds. `scripts/package-macos-dmg.sh` builds a size-optimized integrated executable and native launcher; Linux and Windows have different packages. | One MiB-class **compressed distribution ambition**, not a one MiB executable guarantee. No mandatory JS runtime, broker, database, resident agent or new Rust dependency. |

## 2. Responsibility and dependency direction

```text
D  existing clients / standalone workbench / Goal / future Supervisor
          | direct trusted client           | scoped requests + observations
          |                                v
C         |                    optional application host + policy
          |                                | optional SDK
B         +--------------------> documented transport profiles
                                   HTTP/SSE  |  private stdio
                                             v
A          Bootstrap -> runtime -> provider / context / tools / store
                         | owns admission, approval, sandbox, effects,
                         | cancellation, limits and terminal state
```

The diagram describes control, not linkage. The packaged clients need no
host. The existing Rust in-process development backend remains an internal
implementation detail. Keep external tools behind the existing Tool port.
Neither an SDK nor a separately installed host becomes part of the runtime's
trusted computing base for policy enforcement. An operator trusting an
application with OS access is a **separate** trust decision.

**Pilot:** a small optional TypeScript application in `extensions/apps/goal/` with
one reviewed, statically registered command and a pure Goal policy. It owns
an exclusive child, checks support and session identity, submits read-only
tasks, observes bounded metadata, checks the terminal snapshot and persists
the objective separately. Only a new handshake capability string is needed
in the Rust executable. No user-session attachment, shared grant issuer,
general manifest loader or third-party code execution is offered.

**Rust ownership:** the experimental transport-neutral extension domain
lives in the `nxa-extensions` workspace crate: scoped grants and receipt
ledger (`control`), bounded event projection/reconnect (`observation`) and
closed protocol helpers (`protocol`). `nxa-server` keeps only the opt-in
HTTP/SSE adapter (`src/server/extension.rs`) that binds those helpers to its
Session/runtime owners and remains disabled unless a trusted host installs
`Server::set_extension_control`. `nxa-headless` does not depend on this
adapter and keeps its v1 stdio profile.

## 3. Proposed capability model

Use three primitives: **observe** a filtered fact, **request** a typed action,
and **contribute** bounded data. A command is a user invocation of an
authorized handler; a view is data; a tool is a separately admitted
model-facing operation. None requires a general hook bus.

### Authority

An allowlist entry binds `(subject, installation digest, host instance,
project, session set or create quota, allowed operations, model set,
read/write ceiling, byte/run/time quotas, expiry, generation)`. Exact matches
only. No wildcard root, implicit inheritance, ambient “current session” or
transitive delegation. A principal with create permission can address only
the sessions returned within its own scope. A project path or UUID conveys
no rights. An operation requires all of:

1. Feature supported and enabled, known schema and transport authenticated.
2. Operator-approved, unexpired matching grant and current generation.
3. Target ownership, remaining quota, allowed model and mode; explicit
   permission to disclose data to the chosen provider/project.
4. Normal authoritative admission and runtime policy. Recheck at deferred
   execution, not just enqueue. A model or an event cannot satisfy any step.

| Requested right (illustrative names) | Scope and safe result | Not included |
| --- | --- | --- |
| `observe.lifecycle`, `observe.usage` | Own session metadata, selected counters | Text, reasoning, paths, credentials, arguments, approvals |
| `observe.answer`, `run.snapshot` | Explicit opt-in for own output and redacted state | Full history, archives or another session |
| `session.create`, `session.close`, `history.restore` | Limited project, identity and count; separate rights; explicit user-selected restoration | Deletion, importing state, restoring execution |
| `run.submit`, `run.cancel`, `run.steer` | Own session and exact active run where applicable; preauthorized ceiling | Bypassing busy, cancellation as success or a mode change |
| `queue.add`, `queue.inspect`, `queue.remove`, `queue.start` | Owned items, bounded waiting count/bytes and expiration | Other users' input or background scheduling by default |
| `model.select` | Subset of preconfigured, enabled model IDs for the next submission | Changing a provider, routing secret, execution backend or price policy |
| `command.register`, `view.publish`, `context.offer` | Namespaced data per installation and project | UI script, system prompt, tools, native shell, installation or grants |
| `state.own` | Versioned records, owner-controlled directory, byte/retention ceiling | Arbitrary storage paths, shared DB, secrets or session writes |

No extension right for approval, policy mutation, credential access, arbitrary
RPC, elevating an install or minting another grant. A trusted interactive
client may exercise its existing approval surface **as the operator** only.
Even a trusted broker must not export that surface to its policies. The
current Server token cannot implement this matrix. Shared deployments must
enforce scopes at a trusted admission boundary before receiving credentials
or access to a shared transport.

### Tool, context, command and presentation contracts

- **Tools (existing):** preserve [v1/v2](04-tool-plugins.md), 16 KiB
  manifest and structured stdin bounds, validated literal inputs, bounded
  output, deadlines, sandbox, tool network policy and in-memory grants.
  Stateful session workers have 32/64 KiB input/output frame limits, eight
  worker slots and 120 s idle expiry. Retire a faulty worker, never retry an
  uncertain call. Structured results beyond the current response contract
  need versioned output schemas, maximum encoded sizes, explicit truncation
  and the same untrusted-data treatment as text.
- **Context (deferred):** for indexing, RAG, memory or docs, offer
  `{source, project, reference, revision, trust, bytes, text, relevance,
  expires}`. The broker supplies source/project/trust; validate UTF-8 and
  lengths. Start with a 4 KiB item, 16 KiB per task and one collection
  deadline; allow a smaller remaining context budget to win. No unsolicited
  workspace scan, network or cross-project cache. Deduplicate by scoped
  source and revision. Rank only among optional items. Add as attributed
  untrusted data at a safe request boundary; drop lowest-ranked offers first.
  Preserve provider pairing, opaque continuation, stable prefix, protected
  evidence and pinned uncertain effects. Do not overwrite trusted instructions,
  source records, summary policy or archive references. Revalidate before
  reusing cached material. See [context](12-context-management.md) and
  [cache design](15-prompt-cache.md).
- **Commands (proposed):** list descriptors `{id, title, arguments, requires}`
  only for active grants. Canonical ID `publisher.extension:verb`, lowercase
  ASCII components, max 64 bytes each. Reject duplicate IDs and aliases;
  reserve built-ins. Bind `/goal` or `/review` only by explicit client
  choice. Reject unknown fields, oversize input and unsupported argument
  types before dispatch. Validate again in the broker. Only deliberate
  operator input invokes a command. Remove handlers on unload or revocation.
  The pilot has exactly one fixed mapping; no discovery of local packages.
- **Presentation (deferred):** publish replaceable, versioned records
  `{id, revision, kind, label, value, progress?, actions?}` with plain text,
  bounded rows and links to known commands requiring a real click. Clients
  cap bytes, render text inertly, distinguish source and authority, remove
  stale revisions and can ignore unsupported views. No raw HTML, scripts,
  CSS injection, shell links, fake approval dialogs or access to browser
  storage. A separately packaged UI may choose a different trust model.

## 4. SDK and optional host

**SDK.** The protocol defines behavior across languages. The dependency-free
TypeScript SDK in `extensions/sdk/typescript/` provides transport-neutral
application types, a v1 frame decoder (`protocol.mts`), Node process I/O
(`stdio.mts`), and a browser-compatible scoped HTTP/SSE client (`http.mts`).
The pilot exposes `withSession(launch, signal, use)` and a scoped
`Session.run` with typed observations and result. No automatic write retry.
The dependency-free Python SDK in `extensions/sdk/python/sdk/nxa_sdk/` speaks the same
protocol over private stdio children and scoped HTTP/SSE; it uses only the
standard library and is also outside the Rust release packages.
The [Rust client](../../extensions/sdk/rust/README.md) uses its own Cargo
workspace, with no dependency on host crates or applications. It checks
the shared v1 schema directly and owns its private Headless child.
[Contract 07](../contracts/07-extension-control.md) lists unsupported
operations and transport differences. Applications can also exchange
the same JSON directly.

**Protocol schema and validation (implemented).** Revision 1 of the canonical
schema lives at `extensions/protocol/v1.schema.json` with conformance and wire
fixtures in `extensions/protocol/fixtures/`. Development-only generators
produce committed TypeScript types and the Python schema snapshot; runtime
validators reject closed-response violations, duplicate keys, unknown fields,
bad capability claims and dirty regeneration. Generation tooling stays outside
releases. The browser entry point depends only on HTTP byte streams, fetch,
abort signals and injected credentials, never `node:*`, filesystem globals or
process modules. Keep trusted approval APIs, history, queue/steer and scoped
control as distinct interfaces. Cancellation of a local wait does not assert
server cancellation. Expose reconnect, gap and reconciliation explicitly. No
fake equivalents for unsupported actions. Publishing installable language
packages remains demand-driven rather than part of the default Rust
distribution.

**Host alternatives.** A direct client is sufficient for one trusted
application. The reference Node/TypeScript host matches the optional local
tool ecosystem and needs no installed packages. Bun or a separate Rust host
could consume the same protocol; require conformance, platform isolation and
cost measurements before choosing another distribution. A subprocess
contains crashes and supports termination; it does not restrict the caller's
filesystem, network, environment or account. Static trusted code is the
only pilot model. Never claim that a pure function or TypeScript interface
contains malicious code.

**If third-party activation becomes necessary:** an operator selects a pinned
local artifact outside workspaces. Validate a closed manifest before loading:

```json
{
  "manifest": 1, "id": "example.planner", "version": "1.0.0",
  "protocol": {"min": 1, "max": 1},
  "requests": ["observe.lifecycle", "run.submit", "state.own"],
  "commands": [{"id": "example.planner:plan", "title": "Plan",
                "requires": ["run.submit"]}]
}
```

The closed command shape currently carries `id`, `title` and `requires`;
per-command argument schemas are a later addition and are rejected as unknown
fields today. Reject unsupported revisions, unknown rights, duplicate keys/IDs, path
escapes and oversized declarations (initial ceiling 16 KiB, 16 commands).
Resolve a separately verified digest and locked dependencies, no postinstall,
startup downloads or project auto-discovery. Display the publisher, digest,
update diff, data flows, costs and scopes in a trusted UI. Installation is
disabled by default. Enablement, subject binding, activation and renewal are
separate operator actions. Reauthorize changes to code, dependencies or
scope. Activate lazily on demand, once per generation; unsupported required
rights fail activation. Provide bounded broker messages, per-owner private
state, CPU/memory/process/time limits enforced outside the worker, a
failure budget and no crash restart loop. Require validated OS isolation
including network and inherited handles before offering an untrusted tier.

**Revoke in order:** invalidate generation atomically; deny new dispatch
and data delivery; detach commands/views, stop timers, withdraw queued work;
request cancellation of owned active runs; drain or report uncertain effects;
terminate and reap worker; retain minimal review evidence subject to explicit
retention/deletion policy. Do not erase conversation history or claim rollback.
Revocation during an admission race must yield either refusal or a recorded
in-flight request to reconcile. In the pilot, cancelling an activation ends
the only live grant and child; no shared queue or worker pool exists.

## 5. Threat model and verification obligations

Assets: operator intent, provider credentials and budget, project data,
history, execution evidence, availability and trusted UI. Boundaries:
operator ↔ application, policy ↔ broker, client ↔ runtime, runtime ↔
provider/tools/store. Assume hostile model text, external content and
malformed transport data. A compromised same-account application with
ambient OS access is **not contained** today. See [security policy](../../SECURITY.md)
and [security design](06-security.md). The table states required checks;
[task 20](../tasks/20-extensibility.md) distinguishes evidence from open gates.

| Threat / abuse | Invariant and negative test |
| --- | --- |
| Malicious package, compromised update, unauthorized persistence | No ambient discovery or dependency execution. Reject changed digest, optional-to-required grant expansion, untrusted origin, symlinked state and unbounded records. No model install/enable/update path. |
| Prompt injection, event spoofing, confused deputy | Treat prompts, returned JSON, tool output and suggested commands as data. Reject wrong session/request/run, duplicate/gap, fake success, injected command, malformed or discarded evidence. No string-to-command evaluation. |
| Unauthorized submit, session theft, cross-project leak | No bearer passthrough or grant by ID. Check target and generation on every request, deferred delivery and subscription. Test foreign roots, closed/reused session, concurrent revoke and tampered scope. |
| Credentials, reasoning, logs | Bootstrap resolves credentials. Broker allowlists event fields; no raw config, environment, reasoning, tool payload or child stderr to policies. Test canary values across errors, state and observations. Trusted operator host may have OS access to secrets. |
| Approval bypass, filesystem escape, network abuse | Reuse exact runtime authorization, scope/expiry/policy binding, sandbox and network gates. Fail on missing read-only support. Refuse unknown tools and approvals. Test writes, paths, revoked workers, disabled network and denied verification commands. Ordinary tool networking defaults on; Goal explicitly disables it. Provider egress is separate. |
| Resource exhaustion, runaway loops | Bound frame, text, queue, deadlines, attempts and state; isolate slow consumers, cap active workers and stop repeated/no-progress attempts. Test stalls, infinite output, refused work, exhausted budgets and cancelled providers. No billing guarantee from estimates. |
| Unsafe recovery and replay | Write intent before send. Recheck identity, final sequence, truncation and effect evidence. Test loss before reply, after dispatch, before publication, after restart and under writer contention. Never fabricate completion, grants or absence of effects. |

## 6. External design evidence

Reviewed 2026-12-16. Links track upstream branches; these are design
comparisons, not compatibility guarantees or measured dependency counts.

| Source inspected | Useful mechanism | Deliberate difference |
| --- | --- | --- |
| DeepSeek Harness [architecture](https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/architecture.md), [Goal driver](https://github.com/deepseek-ai/deepseek-harness/blob/master/packages/goal/goal-round-driver/src/index.ts) | Separate durable objective from live continuation; follow-up from lifecycle events | Keep the engine, model binding and authorization fixed. No service graph or plugin-replaceable agent loop |
| OpenCode [plugin parts](https://opencode.ai/docs/build/plugins), [generated client](https://opencode.ai/docs/build/client) | Typed client and separate UI/server responsibilities | No automatic project code loading, in-server extensions or UI package dependency in the runtime |
| VS Code [hosts](https://code.visualstudio.com/api/advanced-topics/extension-host), [activation implementation](https://github.com/microsoft/vscode/blob/main/src/vs/workbench/api/common/extHostExtensionActivator.ts) | Lazy activation, explicit lifecycle and disposal | Do not equate an extension process with a sandbox or require an editor object model |
| Pi [extensions](https://github.com/badlogic/pi-mono/blob/main/packages/coding-agent/docs/extensions.md), [runner](https://github.com/badlogic/pi-mono/blob/main/packages/coding-agent/src/core/extensions/runner.ts), [local review](10-pi-reference.md) | Simple commands and event-driven integration | Same-process tool interception and prompt mutation have excessive privilege here |
| Anthropic [Ralph stop hook](https://github.com/anthropics/claude-plugins-official/blob/main/plugins/ralph-loop/hooks/stop-hook.sh) | Visible iteration cap and stopping condition | Never use a completion phrase as proof or intercept the runtime's terminal transition |
| LSP [initialize](https://github.com/microsoft/language-server-protocol/blob/gh-pages/_specifications/lsp/3.17/general/initialize.md), [Cap'n Proto RPC](https://capnproto.org/rpc.html) | Negotiate before use; scope authority to a handle | Discovery is not permission. Retain existing wire formats rather than adopting another RPC runtime, IDL or transferable authority |

## 7. Future fit, not implementation

Walk a Supervisor trace before adding APIs: two independent projects get
distinct owners, child sessions, stores and budgets. A deterministic scheduler
admits ready graph nodes, releases a dependency only on verified evidence,
routes to allowed models and charges reviewers as separate runs. Pause on
uncertain operations, exhausted quota or lost ownership. Worktree allocation,
CI, GitHub, schedules and external queues require separate scoped adapters,
deduplicated external identities and explicit effects. Never turn a webhook
into a grant. A model may recommend priorities but cannot authorize work.
The pilot validates sequential composition, not durable multi-owner leases,
distributed fairness, independent isolation or concurrent workspace safety.

An optional workbench could use TypeScript, React, Tailwind and Vite,
native system WebViews where practical, a small accessible component set
and a local reducer keyed by epoch/session/run. Choose additional UI or
state libraries only after measuring dashboard needs. Consume the same
public SDK, display gaps and pending approvals distinctly, revalidate on
reconnect and keep secrets out of plugin views. Ship separately; no embedded
Chromium, remote debugging bridge, privileged Rust interface or replacement
of existing CLI, Web, TUI or desktop clients.
