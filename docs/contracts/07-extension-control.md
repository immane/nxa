# Runtime control and observation, draft 1

**Status:** an experimental application profile of
[stdio revision 1](06-stdio-protocol.md) and a mapping of current Server
behavior. Sections marked **proposed** are not callable endpoints. The
[command/event contract](03-command-events.md) describes internal semantics;
Rust structs and SDK types are not the protocol. See
[design 17](../design/17-extensibility.md) for the trust model and
[task 20](../tasks/20-extensibility.md) for verified coverage.

## 1. Contract owners and versioning

- `nxa-core::commands` defines commands, `RunEvent`, `Snapshot` and lifecycle.
  `nxa-wire/src/{envelope,event,frame}.rs` plus the
  [v1 fixtures](../../crates/nxa-wire/tests/fixtures/) pin pipe encoding.
  `nxa-server/src/{server,json,http}.rs` owns HTTP routing and representation.
  Equivalent operations go through the existing admission paths. Do not
  introduce another `Run` implementation to normalize transports.
- The pilot uses a trusted absolute multicall executable, `headless --stdio`,
  private pipes, `--config FILE --tools-root EMPTY --strict-tools --network
  disabled`, no history, Helpers, local reasoning or scripted-provider fixture.
  `EMPTY` is an isolated empty directory for the live session's required
  tools root. Tool networking and provider access are independent.
- Exchange the v1 `hello` and `ready` before commands. Require protocol 1,
  the expected local canonical workspace, `sessions`, `submit`,
  `submit-read-only`, `snapshot` and `cancel`. `submit-read-only` means the
  runtime enforces `read_only:true` on a submission. It neither enforces it on all
  clients nor grants permission to submit. Omission means **unsupported for
  this profile**, even if some older binaries understand the field.
- Ignore additional descriptive fields and unrequested capabilities. Never
  downgrade security requirements, guess from executable version or switch
  to a different transport on failure. Reject incompatible framing, unknown
  decision states or unrecognized evidence. New operations require named
  capabilities. Breaking semantics need a new negotiated revision, parallel
  fixtures, an overlap release and explicit retirement. No v1 reinterpretation.

## 2. Application operation map

`S = /sessions/{session}`, `R = S/runs/{run}`. Encode each path segment.
The HTTP credential is a **trusted operator credential**, not an extension
token. All entries below describe the existing transports, not automatic
extension grants.

| Intent | Server HTTP/SSE | Headless v1 | Boundary |
| --- | --- | --- | --- |
| Discover | No general versioned operator discovery endpoint; `/health` can advertise `task_views` | `hello` → `ready` with capabilities, limits and optional workspace | Supported ≠ currently permitted |
| Create | `POST /sessions` | `session.create` | Host fixes project, tools and allowed model. Return opaque identity |
| Close | Live session reclamation; `DELETE S` is saved-session deletion, **not close** | `session.close` refuses active run; EOF owns child teardown | Never emulate close with delete |
| List / explicitly restore | `GET /sessions`, `GET S/history`, `POST S/restore` with configured store | `history.list`, `history.restore {target}` with `history` | Never resume, replay or restore grants on read |
| Submit / select | `POST S/runs` with input, optional selection, `mode:"read_only"` or `"auto"` | `submit` with `request`, `session`, `input`, `profile`, optional `read_only`, `model` with `submit-model` | Selection validated and frozen for one run; model choice never edits providers |
| Cancel | `POST R/cancel` | `cancel {request,run}` | A request to stop, not a terminal result or rollback |
| Steer | Submit with `delivery:"steer"`, `submission_id`, active `run` | `steer` with `steer-v1`, targeting the active session and run | Next safe boundary; cannot change mode/Helper authority; distinguish acceptance from delivery |
| Inspect or stop background commands | [Live task routes](03-command-events.md#live-session-task-views-task-24d) with `task_views:true` | `task-views-v1` plus an accepted `session.create-tasks`, then `task.inspect` | Eligible live operator sessions only; no scoped extension grant or automatic stdio delivery |
| Queue | Submit with `delivery:"queue"` and `submission_id`; `GET S/inbox`, `DELETE S/inbox/{id}`, `POST S/inbox/{id}/start` | Not supported | FIFO; `202` waiting is not a started run. Do not synthesize a queue by polling busy |
| Observe | `GET R/events` (SSE), `GET S/snapshot?run=…` | Multiplexed events, `snapshot {request,run}` | Snapshot is bounded, not transcript or proof of all output |
| Decide | `POST R/approve` or `R/deny` bound to a pending call | `approve`, `approve-session-directory`, `deny` with `request,run,call,approval` | Trusted interactive client only. No approval method on Goal |
| Usage / context | SSE `usage`, `context-reduced` | Same payload names | Counters may be unknown; reduction may be truncation |

In v1 `request` inside `submit` is the `RunStarted` correlation key. Envelope
`id` correlates *one reply*; the run-targeted commands also carry a domain
`request`. Resolve `run` against the owning live session; supplied session
text is not access control. HTTP allocates its own request IDs. Queue receipt
identity is separate. See [inbox rules](../tasks/13-session-prompt-queue.md)
for queuing, expiration and child results.

### Minimal v1 exchange (illustrative IDs, intervening events omitted)

```jsonl
{"v":1,"kind":"hello","protocol":{"min":1,"max":1},"client":"nxa-goal/1"}
{"v":1,"kind":"request","id":"create","op":"session.create","model":"local"}
{"v":1,"kind":"reply","id":"create","reply":"accepted","result":{"session":"s1","model":"local","helpers":false,"writable":true}}
{"v":1,"kind":"request","id":"submit-1","op":"submit","session":"s1","request":"goal-1","input":"Select tests","profile":"plan","read_only":true}
{"v":1,"kind":"event","session":"s1","run":"r1","seq":0,"payload":{"type":"run-started","request":"goal-1"}}
{"v":1,"kind":"reply","id":"submit-1","reply":"accepted","result":{"run":"r1","model":"local"}}
{"v":1,"kind":"event","session":"s1","run":"r1","seq":5,"payload":{"type":"run-finished","outcome":"completed","persistence":"Ephemeral","error":null,"persistence_error":null}}
```

The `ready` response is required before `create`. `writable` describes the
session's tool wiring, not a grant to the run. A profile label alone does not
set the read-only bit. A v1 request ID is unique while in flight, **not** a
durable idempotency key. Never resend a submission after losing its reply.

## 3. Observation and ordering

Normalize only after transport authentication. A Server event is
`{run,seq,kind,terminal,detail}` with session from the stream binding. A pipe
event is `{v,kind:"event",session,run,seq,payload:{type,…}}`. Keep binding
epoch (one connection/activation), project, session, run and sequence together.
No cross-run or cross-session total order is promised.

| Observation | Authority / derivation | Minimal disclosure |
| --- | --- | --- |
| `session.created`, `.restored`, `.closed` | Local receipts after successful operations where supported, not a global feed | Opaque session and origin, no history |
| `run.started` | `run-started` at seq 0 plus adopted accepted reply | Request, run |
| `approval.required` | `approval-required` | Pending indicator only for observers. The full notice is for the trusted decision surface |
| `context.reduced` | `context-reduced` | Method and counts, no summary text |
| `usage.updated` | `usage` | Input/output/cache counters and finality. Preserve null and distinguish provisional from final |
| `run.finished` | `run-finished` | `completed`, `refused`, `cancelled`, `failed` or `limit-reached`, persistence and safe error. Cancelled and failed are projections, not second terminals |
| `runtime.interrupted` | Local observation: child exit, broken framing, loss of continuity or timeout without a reconciled terminal | Last known correlation and reason; outcome remains unknown |

An event cannot authorize *anything*. The policy may evaluate a subsequent
request; a live grant and admission are still mandatory. Never treat model
text, tool output, a notification or an SDK callback as a runtime event.

1. Route by epoch and session. Validate per-run sequence before filtering
   sensitive fields. `run-started.request` and `accepted.result.run` must
   agree with the pending request and stream. Either can arrive first. Do
   not deliver speculative evidence or schedule another run while waiting.
2. One terminal per accepted run while live, no events after terminal.
   Consumers able to compare retained duplicates may discard identical
   `(epoch,session,run,seq)` frames. Conflicts, unverifiable duplicates and
   gaps require reconciliation. The single-flight pilot stops on **any**
   discontinuity. Even a contiguous sequence is not proof of complete text:
   `nxa-runtime::flush_text` can drop data before sequence allocation.
   Before using output the pilot therefore issues `snapshot` for the adopted
   run and requires the same session, run, finalized outcome and terminal
   sequence, `content_truncated:false`, no pending approvals and no tool
   outcomes. A projected subscriber needs its own contiguous cursor
   after filtering; hidden events must not appear as missing data.
3. Private pipes use bounded v1 frames (1 MiB including LF), bounded pending
   commands, control/data merging and a stall watchdog. Read independently
   of model work. The pilot consumes a single stream sequentially, bounds
   evidence and response time, and tears down on overflow. No reconnect or
   replay on a new child.
4. Server currently has one SSE subscriber per session, a 256-event ordering
   buffer and at most two retained stream deliveries. Reattachment may drain
   retained events, not an arbitrary cursor or a durable log. On loss check
   snapshot, terminal state and inbox before action. Unknown/stale, truncated
   or insufficient evidence blocks automatic verification. Do not attach a
   second listener to a Web-owned session.
5. **Proposed shared fan-out:** a single authenticated reader, per-principal
   subscriptions with allowlisted fields, bounded by both bytes and count.
   Coalesce replaceable progress only. If control or terminal delivery cannot
   be preserved, invalidate the cursor, signal `gap` or disconnect the slow
   subscriber; do not block the engine. Reconnect with a live scope, a fresh
   snapshot and receipts, then subscribe from the returned watermark. Reject
   stale epochs. No durable event retention by default.

## 4. Proposed shared control profile (not shipped, beyond the adapter in section 5)

Add authenticated `GET /capabilities` only alongside a scoped principal model.
Return `{protocol:{min,max},features,limits,epoch}`; features are the
intersection of implementation, configuration and principal, **not** proof
of admission. Return no paths, credentials, provider endpoints or other
projects. Map the same feature names at the SDK boundary; keep existing pipe
names and wire fields. Reject unsupported operations locally and at the host.

For extensions require an opaque connection-bound grant plus
`{operationId, expectedRevision, action, target, arguments}`. Resolve target
through the grant, never caller-supplied principal metadata. Under that
owner's lock:

1. Recheck grant generation, expiry, target, current policy and budget.
2. Validate a closed schema, compare normalized argument digest and target
   with a retained receipt keyed by `(principal, scope epoch, operationId)`.
   Same input returns the recorded disposition without redispatch; changed
   input conflicts. An expired scope cannot retrieve old data.
3. For a new operation check expected revision and reserve quota and a receipt
   **before** enqueue/admission. Publish the disposition and authoritative
   correlation afterwards. Distinguish pending, refused, accepted, terminal,
   interrupted and unknown. Serialize concurrent duplicates. On crash between
   the two publications, reconcile rather than run again.
4. Bound by count, age and bytes; refuse new work rather than evict unresolved
   entries. Reject expired IDs using an epoch/sequence floor. No guarantee of
   exactly-once external effects. Existing `submission_id` deduplication
   (32 receipts / 128 KiB; 16 waiting / 128 KiB plus image bounds) is
   session-local, not this contract.

**SDK error vocabulary (proposed):** discriminated `unsupported`, `invalid`,
`forbidden`, `busy`, `stale`, `conflict`, `storage`, `interrupted`,
`protocol`, `limit` with safe code, retry disposition, known correlation and
optional HTTP status. Map v1 `finalized`/`stale` vs HTTP `already-finalized`/
`stale-or-unknown-target` explicitly. Preserve HTTP 401/403 authentication
failures, 409 conflicts and 503 storage/unavailability without guessing
execution status from a dropped response. Do not expose raw transport errors,
prompts or tool bodies. Only retry an idempotent read within its deadline or
an explicitly reconciled operation, never an ambiguous submit or approval.

## 5. Experimental scoped adapter (opt-in; memory default, optional durable receipts)

The transport-neutral prototype lives in the `nxa-extensions` crate
(`control`, `observation` and closed `protocol` helpers). The opt-in HTTP/SSE
adapter is isolated in `nxa-server::server::extension` and is enabled only by
the trusted host API `Server::set_extension_control`. The dedicated
[Unix runtime peer](08-peer-negotiation.md#dedicated-runtime-peer) invokes
that API internally and blocks `/extensions/v1/` on its loopback listener.
Only the private v2 dispatcher accepts `history.rewind.v1`. It shares the
controller's operation ledger; the HTTP v1 route set has no rewind endpoint.
`nxa-headless` keeps its separate v1 stdio profile and never installs this
control plane. Scoped HTTP session creation, restoration and inspection
report the effective `execution` backend and local permission mode. These
descriptive fields cannot select a mode or relax the grant's read-only limit.
It implements the following operation matrix; each feature is advertised only
when included in the grant:

| Operation | Target | Additional checks | Not granted |
| --- | --- | --- | --- |
| `session.create` | grant project/model | binding, session quota | project override, arbitrary provider, helpers, delegation |
| `session.list` | owned live instances | exact live grant and project | saved catalog, other sessions |
| `session.inspect` | owned live instance | opaque identity, project, epoch and read-only constraint | history or credentials |
| `session.history` | owned persisted run records | up to 64 sequence, run and exchange-boundary facts after a cursor | text, reasoning, tool data, other grants' records |
| `session.close` | owned idle instance | empty queue, settled work, no competing owners, operation receipt | cancel, delete, transfer |
| `receipt.read` | owned session and exact generation | same principal, installation, project and session; recheck on return | response body, normalized request, redispatch or reconciliation |
| `session.restore` | saved session bound to grant project | explicit provider/model request, saved-session project binding, fresh live runtime owned by this grant, session quota | grant inheritance, live-session takeover, unbound saved sessions, history listing |
| `run.submit` | owned live session instance | runtime `read_only:true`, run quota | queue, steer, mode override, model switch, attachments, skill, approval |
| `queue.add` | owned live session instance | explicit `delivery:"queue"` + `submission_id`, `run.submit` also granted, run quota reserved at queue acceptance | steering, mode/model change, execution without grant, unbounded inbox |
| `run.steer` | owned live session instance/active run | explicit `delivery:"steer"` + `submission_id` + `run`, runtime active-target check | mode/model/Helper authority change, new run quota, rollback |
| `run.cancel` | owned live session instance/run | runtime identity check | rollback, fabricated terminal |
| `run.snapshot` | owned live session instance/run | bounded runtime snapshot, post-collection recheck | event subscription, history, reasoning, other projects |
| `run.observe` | owned live session instance/run | allowlisted projected events, contiguous per-attachment cursor, recheck before each delivery | raw text, reasoning, tool arguments, approval details, durable replay, other projects |
| `run.lifecycle.v1` | independent projection | requires `run.observe` | independent access or callback authority |

Under `/extensions/v1/sessions`, use GET on the collection or `/{s}` for
list and inspect, GET `/{s}/history/{after}` for boundary metadata, and
POST `/{s}/close` with `{}` and an operation ID for idle release. A closed
target is no longer owned, including on replay. The `read_only` inspection
field describes the caller's grant, not a restriction on the operator.
GET `/{s}/receipts/{generation}/{operation}` returns only disposition,
optional status or reconciliation outcome and retained opaque correlation.
A queued `queue.add` receipt finished with `202` initially has no run; when
its frozen queue entry later starts and mints a run, the host records that
single run correlation against the same admitted operation scope. The scope
binding remains usable for this host-only update after later grant
revocation or expiry, and receipt capacity reserves the pending run slot
until it is recorded. A different run conflicts and a non-queue receipt
rejects the update.
An expired tombstone carries no correlation. Only the last 32 session-bound
expirations per scope in the live process can establish this status. After
eviction or restart, return conflict without revealing filter membership;
the durable filter still prevents redispatch. Authority to read an earlier
generation requires a fresh grant on the live session; never infer a
generation or reissue a mutation when a reply is lost.

The adapter paths are `GET /extensions/v1/capabilities`, `POST
/extensions/v1/sessions`, `POST /extensions/v1/sessions/{s}/restore`, `POST
/extensions/v1/sessions/{s}/runs` (submit, queue or steer delivery), `POST
/extensions/v1/sessions/{s}/runs/{r}/cancel`, `GET
/extensions/v1/sessions/{s}/snapshot?run={r}` and `GET
/extensions/v1/sessions/{s}/runs/{r}/events`. Requests carry
`X-NXA-Grant` (opaque token) and `X-NXA-Installation`; bearer credentials are
rejected on this adapter. The event route is an SSE stream using the
`Projection` allowlist from section 8 with `epoch` equal to the grant
generation. It shares the session's single subscriber slot with legacy SSE,
rechecks grant state and live session ownership before headers and before
every delivered event, closes rather than delivering a fabricated terminal
after revocation, expiry, gap or projection error, and retains no durable
event log; reconnects use snapshot and receipt reconciliation. Scoped queue
items are tagged with their grant; when a follow-up becomes eligible to start,
the server rechecks the live grant and exact session ownership, removes the
queued item without dispatch when authority ended, and stops auto-draining.
Steering never changes mode or Helper authority and does not reserve a new run
slot; usage counters are delivered only as the `usage.updated` projection while
`run.observe` is granted. Explicit restore requires an existing saved-session
project binding matching the grant project and refuses live-session takeover or
inheriting a previous extension ownership stamp. Trusted human approval
decisions remain on the legacy operator interface only. Mutations also
require `X-NXA-Operation`, an
typed-request SHA-256 digest and targets defined in section 7; duplicate JSON
keys, repeated/ambiguous query fields and unknown fields are rejected. Session ownership
is bound both to the grant and to the exact live Server session
instance, so reclaiming, replacing or legacy-restoring the same session ID
cannot inherit extension access. Release the live session quota on close,
reclamation, replacement or deletion. A new binding of the same ID under
the same grant does not revive earlier handles. Retain run ownership proof
for the grant's full run budget (at most 128 runs); refuse history pages
containing records without proof, including pre-restore records.
Replay and new dispatch both require a live
owned target. A repeated key with the same request returns the retained
response; changed input conflicts; pending or interrupted operations conflict;
an expired key is denied as expired. Refusal cases include missing operation,
wrong installation, absent operation, unknown/reclaimed session, wrong project,
expired grant at `now >= expiry`, revoked token, over-quota and changed
request. Scoped snapshot and event reads return the same `403` for an
unknown run and a foreign run, before any runtime lookup. This replaces
the prototype's `404` for unowned missing runs; legacy operator routes
are unaffected. Snapshots recheck the grant before and after collection.

Section 7's per-scope receipt model is implemented in both modes: 32 entries
and 128 KiB per `(principal, installation, generation)` scope, at most 32
retained scopes and 1 MiB aggregate, a fixed 512-byte tombstone filter for
expired resolved IDs, and non-expiring pending/interrupted entries requiring
host-only reconciliation. Receipts and generation floors persist only when the
trusted host opens an explicit private directory (`ExtensionControl::open`);
the default remains memory-only. Run quota reservation and admission share the
ledger mutex with revocation and clock expiry: a revoke before admission
refuses dispatch, while a revoke after admission retains a bounded host-only
inspection record of the accepted request for explicit reconciliation.
Admission reserves quota; it does not guarantee that a run will be created.
If the dispatch recheck refuses submission before a run or queue slot exists,
refund the reservation and retain the refusal. If a run was already created,
retain its correlation and creation status for host inspection even when
revocation prevents delivery of that success to the caller.
`ExtensionControl::inspect`, `inspect_scope`, `inspect_operation`,
`reconcile_operation` and `retire_scope` are host APIs, not reachable over
HTTP, and never return signatures, response bodies or secrets.

The Server uses `lease_session` for construction and publishes the lease
only with that instance. Dropping an old lease cannot release a replacement.
Before sending a successful mutation response (including replay), call
`check_delivery` against the original live binding. This proof is deliberately
process-local. A durable receipt can still prevent redispatch and support a
separately authorized status lookup after the binding has disappeared.

**Independent observation (26E).** Request discovery with
`X-NXA-Observation: independent-v1`. Discovery omits `independent_observation`
without this selector and reports `false` when `run.observe` is absent.
When discovery reports
`independent_observation:true`, a `run.observe` holder may add
`X-NXA-Observation: independent-v1` to the existing scoped SSE GET.
The operator uses the original full stream normally. The independent
subscriber consumes no operator events, takes no operator stream slot and
does not mark inbox delivery complete. The operator remains responsible for
draining its own stream. The original scoped request without this header
retains single-reader behavior. Reject duplicate or unknown selectors.

One independent stream per owned run is buffered from admission (two
unclaimed runs retained per session). Check ownership, generation and
grant at attachment and before delivery. Once claimed, an independent
stream is not replayable. A second claim or eviction returns 409. A gap
comment or EOF without terminal requires an independently authorized
snapshot. Each stream has the [projection bounds](#8-scoped-observation-engine-e15e17-prototype).
The additional `run.lifecycle.v1` grant enables `model.started`,
`model.finished`, `model.retrying`, `model.discarded` (opaque `turn` only),
`tool.started`, `tool.finished`, `task.delivered`, `run.steered` (empty
detail) on this stream. All eight are nonterminal; see the separate
[independent event fixtures](../../extensions/protocol/fixtures/independent-v1.json).
This grant does not replace `run.observe`. Never expose
prompt text, reasoning, arguments, tool output or approval tokens.
Terminal errors are generic; operator diagnostics stay on the operator
stream. These additional kinds are specific to the negotiated HTTP stream,
not the five-kind default v1 SDK parser. Clients using that parser must not
opt into the extended stream. `task.delivered` describes an actual host
handoff; observing it cannot enable delegation or command views.

Scoped runs and dependent children recheck authority at dispatch and
request cooperative cancellation on loss. Authority withdrawal settles as
`refused` when no terminal has already been decided; an explicit operator
cancellation still takes precedence. Admission and request accounting
remain available to the operator. A model response arriving after revocation
is refused before ingestion, even if it reports successful completion. For
already dispatched tools retain effect evidence and withhold result text.
Scoped delivery stops. Withdraw queued follow-ups even when the preceding
run's refusal pauses queue dispatch.

**Known limits:** The HTTP
default observation route is deliberately single-reader with
legacy SSE and exposes a per-attachment projected cursor, not the transport
engine's in-memory multi-subscriber fan-out or a durable event log; durable
records cover scoped operation receipts and generation floors, not
conversation history or event replay. The adapter must not be promoted as a
stable shared API before the remaining gates and independent review complete.

## 6. Implementation inventory and conformance (E19)

The two Rust encoders are not one canonical schema today:

| Area | `nxa-wire` stdio v1 | `nxa-server` HTTP JSON |
| --- | --- | --- |
| Envelope | `{v,kind,session?,run?,seq?,id?,op?,payload?}` | Route-bound JSON; SSE `{seq,run,kind,terminal,detail}`; session comes from URL |
| Lifecycle | `payload.type` kebab-case; `run-finished` includes persistence and error | `kind` kebab-case; `detail` fields; final detail in `json.rs` differs in optional fields |
| Errors | `category` kebab-case, `code`, `retry`, optional static `message` | `category` is Rust `Debug` CamelCase in `json.rs`; HTTP statuses map reply states differently (`finalized` vs `already-finalized`; `stale` vs `stale-or-unknown-target`) |
| Discovery | `hello` → `ready.capabilities`, limits, workspace | Legacy routes have no discovery (`/health` only); scoped adapter adds authenticated `GET /extensions/v1/capabilities` |
| Session operations | create/close/restore/list via ops; optional fields omitted | create/restore/list/history/delete routes; close is client disconnect/idle reclamation |
| Run operations | submit/cancel/approve/deny/snapshot/config/skills; negotiated steering, no transport queue | submit with delivery queue/steer/submission_id; inbox routes; side-question; approval decisions; snapshot; one SSE consumer |
| Optional fields | `ready.workspace` optional for old peers; `skill`, `model`, `helpers` omissions preserve old behavior | history `before`/`view`, selection fields, body omissions; SSE source sequence may be contiguous after data drops |

Conformance fixtures must pin optional/null distinctions, reply aliases and
unsupported operations explicitly. Do not infer a schema from a single SDK
sample; a canonical schema needs both encoders and old-peer fixtures.

Revision 1 of the machine-readable contract lives at
[`extensions/protocol/v1.schema.json`](../../extensions/protocol/v1.schema.json)
with fixtures in
[`extensions/protocol/fixtures/v1-conformance.json`](../../extensions/protocol/fixtures/v1-conformance.json).
It covers scoped discovery and one run (create, submit, snapshot, cancel and
projected events) plus the stdio v1 hello/ready discovery, session/submit/
snapshot/cancel requests, replies and ordinary run events. Compatibility rules:

- Scoped request bodies are closed; unknown fields and duplicate JSON keys are
  rejected. Scoped responses tolerate additional descriptive fields and
  unknown future feature names, but required fields, types, enums and protocol
  overlap (`min <= 1 <= max`) are validated; callers must require the named
  feature they use and must not infer authority from discovery.
- Stdio v1 ignores additional descriptive fields and unrequested capabilities,
  accepts a legacy `ready` without `workspace`, and keeps its own reply alias
  vocabulary (`finalized`/`stale`) separate from scoped HTTP aliases
  (`already-finalized`/`stale-or-unknown-target`). Unknown wire operations,
  reply names and event payload types fail closed rather than being mapped.
- Conformance tests validate every accepted, legacy, additive and rejected
  fixture against the revisioned definitions and validate the golden frames
  pinned by the Rust wire encoder. Changing a required field, type, enum or
  alias is a breaking revision change; additive descriptive response fields
  remain forward-compatible. Type generation is development-only and
  deterministic; no schema tooling is packaged with NXA.

## 7. Reliable receipt ledger (E11 decision, proposed)

Status: implemented for E12–E14 in the default memory-only mode and an
explicit host-selected durable mode. Both modes apply the same scope,
normalized-digest, state and bound rules; memory-only omits durable files,
lock files and persisted floors.

### Scope, owner, files and migration

- A **scope** is `(principal, installation, generation)`. A receipt key is
  `(scope, operation_id)`; `operation_id` is a caller-selected identifier
  valid under the closed shape and is idempotent only inside that scope, not
  an ordering authority.
- The trusted host process installing `ExtensionControl` owns the ledger.
  Extensions, model output and ordinary HTTP clients cannot choose its path,
  inspect files, reconcile entries or install a writer.
- The default constructor is memory-only. An explicit host-only
  `open(private-directory)` selects durable mode. The directory must be
  absolute, canonical (the supplied path must equal `canonicalize(path)` with
  no symlinked component or trailing alias), private (`0700` mode on Unix and
  owned by the opening process user), and the host keeps it outside every
  project; the control ledger has no project catalog, so outside-project
  placement is an explicit host precondition. Symlinked, non-canonical or
  non-private paths refuse open.
- A single writer owns `control.lock`, created with `create_new` and mode
  `0600`. A clean close removes the lock only when the path still resolves to
  the exact file identity owned by that handle (device/inode on Unix). A
  process crash leaves the lock: open refuses it and never ages out or steals
  it. The operator may remove it only after independently confirming the
  former owner exited.
- The durable document is `receipts.v1.json`, versioned revision 1, bounded to
  `MAX_LEDGER_BYTES = 1 MiB`. Each write creates a private `0600` temporary
  sibling with `create_new`, writes and `sync_all`s it, renames it atomically
  over the target, then syncs the parent directory. If the parent directory
  cannot be synced on the platform, durable mode refuses open rather than
  offering weaker durability. This protects against interrupted local writes,
  not a hostile same-account process.
- Revision 1 is the initial format. A future revision must read and validate
  revision 1 explicitly, migrate atomically to a new version without erasing
  the old readable copy, and refuse unknown versions. No format is guessed or
  upgraded silently.
- **Closed persisted allowlist:** only the exact revision-1 fields below are
  written: version, clock high-water mark, per-`(principal, installation)`
  generation floor, scope metadata (`project`, `models`, operation names,
  `max_sessions`, `max_runs`, `expires_ms`), operation ID, 32-byte request
  digest, timestamps, state, optional HTTP status, bounded opaque correlation
  IDs (`session`, `run`), bounded reconciliation outcome and the fixed
  tombstone-filter bytes. The scope metadata fields are named `allowed_operations`
  and `receipts` to keep every object key unique. These records never contain grant tokens, raw
  request bodies, prompts, arguments, tool output, response bodies, file paths,
  provider endpoints, credential references or secrets. The installation
  identifier is key metadata, not an attestation secret.

### Canonical request and digest

- The adapter rejects malformed JSON, duplicate object keys, unknown fields,
  repeated or ambiguous query fields, invalid percent encoding and oversized
  normalized input before reserving a receipt. Mutation targets come from the
  validated closed request after the adapter applies its documented defaults
  (`profile = "extension"` for submit): the operation name/target IDs are
  exact decoded opaque IDs under the existing ID grammar; percent-encoded
  aliases are not accepted.
- Canonical bytes are built from the validated typed fields, not from raw
  request JSON. All counts and lengths are fixed-width unsigned big-endian
  **integers**; `LP(x)` is a four-byte big-endian byte length followed by the
  exact bytes of `x`. Text is encoded as UTF-8 without Unicode normalization,
  case folding, escaping or trailing whitespace. The canonical stream is:
  - domain tag `LP(b"NXA-EXT-OPERATION/1")`;
  - `LP(operation_name.as_bytes())`;
  - target count as a four-byte big-endian `u32`, then each target ID as
    `LP(id.as_bytes())` in fixed order: `session.create` has no targets;
    `session.restore` has `[session]`; `run.submit` and `queue.add` have
    `[session]`; `run.cancel` and `run.steer` have `[session, run]`;
  - effective body field count as a four-byte big-endian `u32`, then each
    validated field in closed schema order as `LP(name.as_bytes())` followed
    by `LP(value.as_bytes())`: `session.create` and `session.restore` are
    `provider, model`; `run.submit` is `input, profile`; `queue.add` and
    `run.steer` are `input, profile, submission_id`; `run.cancel` has no
    fields.
- Receipt digests apply to the mutation operations only (`session.create`,
  `session.restore`, `run.submit`, `queue.add`, `run.steer`, `run.cancel`);
  `run.snapshot` and `run.observe` are read-only without an operation
  receipt or idempotency key and their queries/paths use ordinary validated
  `run`
  ID. The 128 KiB limit is measured on the canonical byte stream **before**
  SHA-256; decoded request fields and HTTP framing remain subject to their
  existing schema/body limits. `digest` is lowercase hexadecimal SHA-256 of the
  canonical bytes, exactly 64 ASCII hex characters. Receipts and durable
  records store only this digest; every replay/conflict comparison uses it.
  Conformance fixtures pin golden digests for equivalent whitespace/key-order
  forms, duplicate-key refusal, Unicode and target-encoding variants.
- The persisted epoch floor for `(principal, installation)` is the greatest
  generation previously issued. A new grant must carry a strictly greater
  positive generation; its floor update is durably committed before the token
  is returned. Issuing a newer generation immediately makes older live grants
  for that principal/installation unauthorized (including delayed admission
  rechecks), while their scope records remain host-inspectable. Revocation,
  retirement and restart never lower a floor, and reopening never reissues a
  token or grants authority. Floors are retained permanently and capped at
  128 `(principal, installation)` pairs; issuance refuses before mutation and
  writing at that cap. The host must issue a new generation explicitly; old
  scope records remain host-inspectable for reconciliation but are not
  callable by an extension.

### States, transitions, accounting and tombstone filter

| State | Entry rule | Legal next states | TTL / retention | Replay / call result |
| --- | --- | --- | --- | --- |
| `pending` | Durable reservation before admission/dispatch | `finished`, `interrupted` | Never expires or evicts | Same digest conflicts; different digest conflicts |
| `finished` | Durable completion with bounded status and correlation | expired into tombstone | Ten minutes from durable resolution time, then removed | Live grant + retained response returns replay; after reopen host-inspection only |
| `interrupted` | Drop/panic before completion, or durable `pending` loaded after reopen | `reconciled` (host only) | Never expires or evicts until reconciled | Conflicts; never re-executes |
| `reconciled` | Host explicit reconciliation of `interrupted` with closed outcome `no_effect`, `observed_effect` or `unknown` | expired into tombstone | Ten minutes from durable reconciliation time; slot is not freed immediately | Conflicts; never re-executes or refunds |
| `expired` | Resolved entry aged out into fixed tombstone filter | none | Scope lifetime unless scope retired | Tombstone hit is `expired`; fail-closed on false positives |

- A `pending` entry cannot be reconciled directly; it must become `finished`
  or `interrupted`. `reconciled` is immutable and repeating reconciliation is a
  conflict. Expiry uses durable resolution time, so an interrupted entry kept
  across a long outage retains its evidence for ten minutes after explicit
  reconciliation. Fixed-size tombstone bits are exact: 4,096 bits (512 bytes)
  with three indexes per operation ID computed from FNV-1a 64-bit hashes
  `h = (0xcbf29ce484222325 XOR seed)` followed for each byte by
  `h = (h XOR byte) * 0x100000001b3 mod 2^64`, with seeds `0` and
  `0x9e3779b97f4a7c15` (second hash forced odd with `OR 1`);
  `index_i = (h1 + i*h2) mod 4096` for `i = 0,1,2`, bit set/tested as
  `bits[index/8] & (1 << (index%8))`. Golden vector for ID `op-1`: indexes
  `[2844, 2553, 2262]`, nonzero bytes at offsets `282 = 0x40`, `319 = 0x02`,
  `355 = 0x10`, filter SHA-256
  `cb01d6501cf9327169f59edb4e1b2b52e71bb522e4f57dc829f2cbc4775fa43f`.
  Filters are stored as 1,024 lowercase hexadecimal characters. False
  positives refuse work; false negatives are forbidden.
- Per-scope bounds are 32 live entries and 128 KiB receipt accounting plus
  the fixed 512-byte filter. Global bounds are 32 retained scope records and
  1 MiB aggregate ledger/receipt bytes. A pending reservation also reserves
  headroom for the maximum 128 bytes of session/run correlation and a 512-byte
  bounded response; the correlation checkpoint rechecks both per-scope and
  global bounds atomically and refuses with `limit` without mutating metadata.
  Pending/interrupted entries are never
  silently evicted to admit work; at capacity new work is refused with `limit`.
  Reconciling marks a resolved outcome but does not free the slot until its
  ten-minute post-resolution expiry compacts it into the tombstone filter.
- **Retirement:** a host-only `retire_scope(scope)` removes a scope record
  (including its tombstone filter and resolved entries) only when it has no
  `pending` or `interrupted` entries and no live grant token in this process.
  Retirement leaves the floor permanently. A retired or never-issued old
  generation can never be authorized again; host inspection reports it as
  retired/unknown rather than fabricating receipts. A scope with unresolved
  entries cannot be retired; the host must reconcile them first. At 32 retained
  scopes, issuing a new scope is refused until the host retires a resolved
  scope. Floors are stored separately and never removed.
- Host-only inspection is keyed by persistent
  `(scope, operation_id)`/scope (no token required after reopen) and returns
  metadata, state, status, timestamps and bounded correlation IDs, never
  secrets or response bodies. Live `inspect(token)` is a convenience mapping
  to that scope. `reconcile_operation(scope, operation_id, outcome)` is
  host-only and only accepts `interrupted`. No HTTP, model or extension route
  can inspect, reconcile, mint, grant or revoke ledger records.

### Revision-1 document schema

```text
{
  "version": 1,
  "clock_high_water_ms": <u64>,
  "floors": [{"principal": <id>, "installation": <64 hex>, "generation": <u64>}],
  "scopes": [{
    "principal": <id>, "installation": <64 hex>, "generation": <u64>,
    "project": <id>, "models": [<id>], "allowed_operations": [<closed operation name>],
    "max_sessions": <u32>, "max_runs": <u32>, "expires_ms": <u64>,
    "expired_operations": <1024 lowercase hex>,
    "receipts": [{
      "id": <id>, "digest": <64 lowercase hex>,
      "created_ms": <u64>, "resolved_ms": <u64 or omitted>,
      "state": "pending" | "finished" | "interrupted" | "reconciled",
      "status": <u16, only finished>,
      "reconcile_outcome": "no_effect" | "observed_effect" | "unknown" (only reconciled),
      "correlation": {"session": <id>?, "run": <id>?} (at most these two)
    }]
  }]
}
```

Every object is closed to its listed fields; arrays are bounded; IDs use the
server ID grammar, installation is 64 hex, and all timestamps/counts are
bounded JSON unsigned integers. Scope records are unique by `(principal,
installation, generation)`, floor records by `(principal, installation)`, and
operation IDs are unique within a scope. Unknown fields, duplicate keys or
invalid values fail open with `storage`.

### Correlation checkpoints and fallback

- `session.create` generates its new opaque session ID **before** durable
  pending reservation and stores it as `correlation.session`; `run.submit`
  stores its live target session as `correlation.session`; `run.cancel` stores
  both target session and run. A durable pending record therefore always has
  the bounded target correlation available before dispatch.
- After a runtime dispatch returns a newly minted run ID, and before durable
  `finished`, the adapter performs a separate durable **correlation
  checkpoint** that updates the still-`pending` record's `correlation.run`.
  The finished commit then records status and keeps that correlation. A crash
  or write failure before that checkpoint uses the persisted session target
  fallback: the host inspects operator-owned runtime/session-store evidence for
  an unmatched run on that target after `created_ms`; if exactly known it may
  record that outcome, otherwise it must reconcile as `unknown`. It never
  retries or treats missing evidence as `no_effect`. A checkpoint write failure
  follows the common failure rule below: no success response, degraded ledger,
  and reopen shows `pending` as `interrupted`.

### Common durable commit and failure ordering

- Every durable mutation uses one atomic commit primitive over the complete
  revision-1 document: private `0600` temporary sibling with `create_new`,
  `write_all`, `sync_all`, atomic rename, and parent-directory `sync_all`.
  This applies to initial issue (floor plus scope metadata), every grant floor
  update, `set_now` high-water advance, pending reservation, correlation
  checkpoint, finished commit, interrupted transition, reconciliation, expiry
  compaction and `retire_scope`. Success is acknowledged or a token/response
  returned only after all steps succeed.
- If any step fails, including after rename succeeds and parent-directory sync
  fails, the mutation returns `storage` (HTTP 503 static error on the adapter),
  marks the process ledger storage-degraded, and fails every later mutation
  and same-key retry with `storage`. It never rolls memory back to a reusable
  state and never returns a token, success status or original success response.
  A restart rereads the old or new complete file: old `pending` becomes
  `interrupted`, new `pending` also becomes `interrupted`, and a surviving
  `finished` is metadata-only. The operator must reopen after inspection; no
  degraded process self-heals.
- Commit order and windows:
  1. **Before durable pending:** no runtime dispatch occurred; retry under the
     same live grant is allowed.
  2. **Pending commit failure:** no dispatch; degraded/`storage` as above.
  3. **Durable pending, before admission/dispatch:** reopen maps `pending` to
     `interrupted`; never retried automatically.
  4. **After runtime admission/dispatch, before correlation checkpoint or
     finished:** runtime may have minted a session/run or effect. Reopen
     preserves `interrupted`; reconciliation uses persisted correlation when
     present and otherwise the session-target fallback with `unknown` when
     ambiguous. Tests count actual dispatches against this window.
  5. **Correlation checkpoint after minting, before finished:** failure marks
     degraded/`storage`, no original response; reopen either preserves the
     checkpointed run ID or falls back to the target session. No fabricated
     success or retry.
  6. **Durable finished before HTTP response:** finished must commit durably
     before returning the original response. On failure keep the entry
     unresolved in memory, mark degraded and return 503 storage/uncertain, not
     the original response. Never publish in-memory success or fabricate a
     later replay. A durable `finished` found after reopen is host-inspectable
     metadata only; no response body is reconstructed and no operation replays.
     A run correlation proves admission, not a provider call. A degraded
     ledger cannot authorize a new provider dispatch; a request already
     dispatched may have taken effect and must not be retried automatically.
  7. **Reconciliation and retirement commits:** require durable commit before
     acknowledging; on failure remain `interrupted`/degraded and return
     `storage`. `retire_scope` failure keeps the scope record and returns
     `storage`; it never removes floors. Reconciliation never dispatches,
     refunds, re-arms or emits a fake response.
  8. **Expiry compaction commits:** aging resolved entries into tombstones is
     also a durable mutation; commit failure degrades and returns `storage`
     rather than dropping or forgetting an ID.
  9. **Lock/corrupt/unknown-version/oversized/symlinked document:** refuse open
     and require operator inspection; never rewrite or discard records to start
     clean.

### Durable clock and required E14 tests

- Every accepted durable `set_now` value must be greater than or equal to both
  the persisted and in-memory high-water mark and is itself durably committed
  before becoming visible. A decrease is rejected; a failed clock commit marks
  the ledger degraded/`storage` and keeps the previous clock. Every durable
  write also persists the current high-water mark. Durable `open` starts the
  logical clock at the stored mark, so a forward advance, observed expiry and
  attempted backward move can never revive an expired grant or move TTL
  backward before or after a write. Memory-only mode keeps its explicit
  host-controlled test clock.
- Before persistent mode is used, E14 must add deterministic tests for:
  golden digest/duplicate-key/Unicode/target vectors; revision-1 parse/write
  fixtures and unknown-version refusal without rewrite; memory-only/durable
  parity; scope cap, floor persistence, retirement refusal with unresolved
  entries, `retire_scope` commit success/failure and resolution-slot retention
  for ten minutes; pending/interrupted entries surviving past TTL until
  reconcile; tombstone golden bytes and false-positive refusal; per-scope
  128 KiB and global 1 MiB limits; clean lock release; and failure injection at
  temporary write, file sync, rename and parent-directory sync for issue,
  pending, correlation checkpoint, finished, interrupted, reconcile, expiry
  compaction, retire and clock writes, including post-dispatch finished failure,
  degraded-state rejection of later mutations/same-key retries and no-success/
  no-token/no-dispatch assertions where applicable. Reopen tests must prove old
  pending becomes interrupted with recoverable session/run correlation, a
  surviving finished is metadata-only without replay, and one actual minted run
  can be found and reconciled. Also test lock/stale-lock/corrupt/unknown-field/
  oversized/symlink/private-directory failures and secret canary scans of
  ledger, temporary/lock artifacts, error bodies and host inspection output
  confirming no token, raw prompt, model/tool output, response body, path,
  endpoint or credential, with no temporary or log artifacts left in the
  ledger directory.

## 8. Scoped observation engine (E15–E17, prototype)

`nxa-extensions::observation` is the transport-neutral bounded projection and
reconnect engine for the proposed shared fan-out. E23 publishes the
`Projection` allowlist and contiguous cursor through the scoped `GET
.../runs/{r}/events` SSE route over the existing session receiver; legacy
one-consumer SSE remains unchanged and a session still has at most one
attached legacy event stream. The multi-subscriber fan-out remains transport-neutral
until a shared host owns its reader.

- **Default projection fields and cursors:** authenticated runtime events are filtered
  to allowlisted observations only: `run.started` (request/run correlation),
  `usage.updated` (input/output/cache counters and provisional/final finality,
  preserving unknown nulls), `context.reduced` (method and count/byte bounds),
  `approval.required` (pending indicator only, without approval/call IDs or
  summary/argument text) and `run.finished` (outcome, persistence and safe
  error). Assistant text, reasoning, tool arguments/output and all other
  payloads are filtered before delivery. Each emitted projection has a
  contiguous per-run cursor starting at zero and carries its measured
  `source_sequence`; filtered events advance source tracking only and never
  create a cursor gap or leak their text.
- **Ordering checks:** a fresh projection requires source sequence 0 and
  rejects wrong epoch, wrong session/run, conflicting duplicates of retained
  source sequence, unverifiable old duplicates, source sequence gaps and any
  event after a terminal; an identical retained duplicate is discarded.
  Duplicate detection hashes the complete typed event before projection
  (including fields omitted by the wire view), stores only the digest and is
  bounded to 64 recent source events. Events serialize within a fixed
  projected byte budget.
- **Bounded fan-out:** one projection reader services bounded subscribers (8
  default; 64 events / 64 KiB per subscriber). Publishing never blocks on a
  slow subscriber: overflow clears only that subscriber's queue and marks an
  explicit `overflow` gap without affecting a fast subscriber's contiguous
  cursors. `cancel_all` immediately clears queues and marks `cancelled` so
  cancellation remains responsive under saturation.
  In the transport-neutral hub, a source gap, unverifiable or conflicting
  duplicate, or projection failure before terminal closes the stream and
  clears queued projections for all subscribers (`closed` gap; recover
  through a newly authorized snapshot). Foreign targets and epochs are
  rejected without invalidating the intended stream. Detaching one reader
  drops only that reader's queue. After terminal, existing readers can
  drain their queues; late subscriptions require snapshot recovery.
- **Reconnect reconciliation:** a reconnect supplies an authenticated cursor,
  optional snapshot observation and bounded receipt observations. Revoked
  access is rejected before any data; wrong epoch/target is rejected; pending
  or interrupted receipts require explicit reconciliation instead of resubmit;
  missing/truncated snapshots return explicit `await snapshot`/gap decisions;
  stale snapshots (older source sequence than the cursor) are rejected; missing
  active snapshot sequences require a new snapshot and a cursor with no
  sequence cannot silently skip active snapshot events. A finalized snapshot
  must carry `last_sequence`; an observed terminal cursor must carry a matching
  terminal source sequence and conflict/missing sequence yields a gap, while a
  finalized, untruncated, zero-pending snapshot with an outcome can yield a
  labeled `terminal-from-snapshot` decision, never a synthesized terminal
  event or advanced cursor. No decision resubmits work or fabricates
  completion. Tests cover dropped text with continuous sequence,
  stale/truncated/active/missing-sequence snapshots, wrong epoch, receipt
  uncertainty, conflicting terminal sequence and revoked access.
