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
  disabled`, no history, Helpers, local reasoning or scripted provider.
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
| Discover | No versioned capability endpoint (`/health` is health only) | `hello` → `ready` with limits and optional workspace | Supported ≠ currently permitted |
| Create | `POST /sessions` | `session.create` | Host fixes project, tools and allowed model. Return opaque identity |
| Close | Live session reclamation; `DELETE S` is saved-session deletion, **not close** | `session.close` refuses active run; EOF owns child teardown | Never emulate close with delete |
| List / explicitly restore | `GET /sessions`, `GET S/history`, `POST S/restore` with configured store | `history.list`, `history.restore {target}` with `history` | Never resume, replay or restore grants on read |
| Submit / select | `POST S/runs` with input, optional selection, `mode:"read_only"` or `"auto"` | `submit` with `request`, `session`, `input`, `profile`, optional `read_only`, `model` with `submit-model` | Selection validated and frozen for one run; model choice never edits providers |
| Cancel | `POST R/cancel` | `cancel {request,run}` | A request to stop, not a terminal result or rollback |
| Steer | Submit with `delivery:"steer"`, `submission_id`, active `run` | Not supported | Next safe boundary; cannot change mode/Helper authority; distinguish acceptance from delivery |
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

## 5. Experimental scoped adapter (opt-in, memory-only)

The internal prototype in `nxa-server::control` is enabled only by the
trusted host API `Server::set_extension_control`; no CLI flag installs it.
It implements a closed four-operation matrix:

| Operation | Target | Additional checks | Not granted |
| --- | --- | --- | --- |
| `session.create` | grant project/model | binding, session quota | project override, arbitrary provider, helpers, delegation |
| `run.submit` | owned session | runtime `read_only:true`, run quota | queue, steer, mode override, model switch, attachments, skill, approval |
| `run.cancel` | owned session/run | runtime identity check | rollback, fabricated terminal |
| `run.snapshot` | owned session/run | bounded runtime snapshot | event subscription, history, reasoning, other projects |

The adapter paths are `GET /extensions/v1/capabilities`, `POST
/extensions/v1/sessions`, `POST /extensions/v1/sessions/{s}/runs`, `POST
/extensions/v1/sessions/{s}/runs/{r}/cancel` and `GET
/extensions/v1/sessions/{s}/snapshot?run={r}`. Requests carry
`X-NXA-Grant` (opaque token) and `X-NXA-Installation`; bearer credentials are
rejected on this adapter. Mutations also require `X-NXA-Operation`, an
idempotency key scoped to principal/installation/generation. The fingerprint
is the exact method/path/body (in-memory comparison, not a cryptographic
digest yet). A repeated key with the same request returns the retained
response; changed input conflicts; pending conflicts; expired keys are denied
and retained as bounded tombstones. Refusal cases include missing operation,
wrong installation, absent operation, unknown session, wrong project, expired
grant at `now >= expiry`, revoked token, over-quota and changed request.

**Known limits:** capabilities are projected from an in-memory ledger and
only cover the four operations above. There is no shared lifecycle stream,
persistent receipt storage, crash reconciliation, or durable generation floor;
the adapter must not be promoted as a stable shared API before those gates
and independent review complete.

## 6. Implementation inventory and conformance (E19)

The two Rust encoders are not one canonical schema today:

| Area | `nxa-wire` stdio v1 | `nxa-server` HTTP JSON |
| --- | --- | --- |
| Envelope | `{v,kind,session?,run?,seq?,id?,op?,payload?}` | Route-bound JSON; SSE `{seq,run,kind,terminal,detail}`; session comes from URL |
| Lifecycle | `payload.type` kebab-case; `run-finished` includes persistence and error | `kind` kebab-case; `detail` fields; final detail in `json.rs` differs in optional fields |
| Errors | `category` kebab-case, `code`, `retry`, optional static `message` | `category` is Rust `Debug` CamelCase in `json.rs`; HTTP statuses map reply states differently (`finalized` vs `already-finalized`; `stale` vs `stale-or-unknown-target`) |
| Discovery | `hello` → `ready.capabilities`, limits, workspace | No versioned discovery route; `/health` is health only |
| Session operations | create/close/restore/list via ops; optional fields omitted | create/restore/list/history/delete routes; close is client disconnect/idle reclamation |
| Run operations | submit/cancel/approve/deny/snapshot/config/skills; no queue/steer | submit with delivery queue/steer/submission_id; inbox routes; side-question; approval decisions; snapshot; one SSE consumer |
| Optional fields | `ready.workspace` optional for old peers; `skill`, `model`, `helpers` omissions preserve old behavior | history `before`/`view`, selection fields, body omissions; SSE source sequence may be contiguous after data drops |

Conformance fixtures must pin optional/null distinctions, reply aliases and
unsupported operations explicitly. Do not infer a schema from a single SDK
sample; a canonical schema needs both encoders and old-peer fixtures.
