# Commands and Events Contract

Status: Draft contract, revision `draft-1`. This describes an in-process frontend/runtime boundary, not a public transport protocol. TUI/headless scope and manual history restoration are accepted in [Decision 01](../design/decisions/01-first-release-defaults.md).

## Ownership

The runtime owns execution state. Frontends submit typed commands and maintain their own presentation state from typed events. Neither a TUI nor a headless frontend may directly invoke providers/tools or bypass policy.

The baseline uses one active run and one authoritative event consumer. Additional subscribers require an explicit delivery policy; do not replace required delivery with a lossy broadcast by default.

In builds with the
[session-command feature](02-tool.md#session-task-commands-task-24), each start
and control uses the existing tool event pair; a call that requires approval
also uses the existing approval event pair. Ordinary background and steer
and queue starts inherit the foreground permission decision, and same-session
`task` controls are automatic, so calls that need no approval emit no approval
event. Background, steer, queue and foreground approvals retain independent
scopes so grants cannot be mixed. The
receipt completes the start call. No second tool result or raw log
event follows. A successful origin may leave work for a
later run in the same live session; other terminal outcomes cancel unfinished
origin work. Cancelling an observer stops only its wait. Session teardown
revokes admission and requests cleanup; transcript restore grants no control.
The local development Server handles SIGINT, SIGTERM and SIGHUP
by revoking command admission and waiting for supervised cleanup before exit.
For catalog projects, dispatch and live workers recheck the persisted
project binding. Observed removal, replacement or an unreadable binding
revokes the command lease; a fresh session is required to start commands again.

### Live session task views (Task 24D)

Only builds with `nxa-server/session-tasks-internal` on macOS/Linux advertise
`"task_views": true` in the public `GET /health` response. The field is absent
for builds without the feature and other platforms; clients MUST NOT poll
task views without the advertised capability. Unavailable sessions are refused without
fallback: `404` for a missing session, `403` for an ineligible session
(strict, no-tools, restored or extension-owned) and `409` for revoked or closed
command authority.

Authenticated local development sessions expose read-only observation and an
explicit stop control for their own live tasks:

- `GET /sessions/{sid}/tasks` -> `200 {"tasks": [...]}`. Each entry is the
  bounded snapshot returned by the `task` tool (`task_id`, `run`, `call`,
  `status`, and observed exit code or signal when terminal).
- `GET /sessions/{sid}/tasks/{task_id}/output?stream=stdout&offset=0` ->
  `200` direct output page `{offset,next,end,discarded,truncated,text}`.
  `stream` accepts `stdout` (default) or `stderr`; `offset` is an absolute
  byte cursor (default `0`). Reading is repeatable and never claims a
  completion notification.
- `POST /sessions/{sid}/tasks/{task_id}/stop` with body `{}` -> `200` direct
  current snapshot. Stop is idempotent; `running`, `stopping` and
  `cleanup_pending` remain nonterminal, and confirmed termination requires
  observing a terminal status. Stopping does not undo effects.

Task IDs are scoped to their live session; foreign, unknown and expired IDs
share the same `404` denial. Client manual stop confirmation remains unchanged.
Task views grant no execution, approval or
extension authority; `plan`/read-only runs still omit command tools, and
extension-owned or restored sessions expose no task views. Malformed input is
refused with `400` and a static diagnostic. Polling task views does not
refresh session idle activity and cannot keep an idle session alive; session
teardown or authority revocation rejects later views and requests cleanup.
Responses are direct snapshot/page objects, never SSE or synthetic run history.

The Server accepts `task_completions: true` only on `POST /sessions`
for eligible new development sessions using Chat Completions. The client
must see `task_completions: true` in the create reply before relying on
delivery. Unsupported requests return 409; older clients remain explicit-only.
`steer` can deliver only at a safe boundary of the originating run. `queue`
requires that run to succeed and enters the bounded session FIFO. Command
offers are ordered by eligibility: results already published when the parent
succeeds retain scheduler publication order, followed by later publications.
Host worker scheduling does not determine their order. The
client adopts the accepted run through the inbox before attaching SSE.
Command follow-ups are read-only and tool-free. A queued follow-up covers at
most one model request, including transport attempts. There is no automatic
retry, continuation or model-based summary; if the result cannot be delivered
in that budget the task remains available for explicit inspection.
The existing typed child-completion
envelope carries `command-<task_id>` and a `background_command_completion`
summary with run, call, task ID and observed outcome. Envelope completion
indicates that observation finished; consult `exit_code` and `status` for
command success. No output bytes are copied into the notification.

Ship a Grok Build-style full-screen TUI and headless entry point over the same port. Headless mode MUST NOT initialize terminal state, introduce a mandatory service, or auto-approve confirmation-required calls. When no explicit approval handler exists, deny such calls and expose the permission outcome.

Machine-readable result/event output needs a documented wire revision before release. Keep diagnostics separate from that data; do not mix terminal escapes or banners into structured output. These requirements do not select CLI flags or a serialization format yet.

## Commands and Replies

| Command | Required semantics |
| --- | --- |
| `Submit` | Correlated request containing session, input, and selected execution profile; accepts a new run or rejects explicitly |
| `Cancel` | Targets an existing run; stops future dispatch and requests cancellation of active work |
| `Approve` | Targets a live approval and its run/call identity; cannot change the approved arguments |
| `ApproveSessionDirectory` | Approves that exact call and the runtime-published directory for this session only; clients cannot supply a new directory or arguments |
| `Deny` | Refuses a live approval without executing its call |
| `GetSnapshot` | Requests a bounded consistent view of a known run and its last event sequence |
| `ListSessions` | Explicit bounded/paged history metadata lookup; does not load all conversation contents or execute work |
| `RestoreSession` | Loads selected bounded history into an idle session without replay or old call grants; rejects conflicting active work |

Replies distinguish accepted, rejected, already finalized, stale/unknown target, and busy outcomes as applicable. Every processed command has a correlated response; disconnected clients cannot assume they received it.

Command replies may include a bounded safe `AgentError` diagnostic. Submit
storage failures retain that diagnostic instead of looking like invalid input.
The Web server returns HTTP 503 with `reply` and `error` for these refusals;
the client displays the error without automatically resubmitting. Unresolved
writes require reopening the store and explicitly restoring saved history.

`Submit` returns a host-issued `RunId`. `RequestId` is correlation, not a promise of exactly-once processing. A frontend MUST resolve uncertain submission status instead of blindly resubmitting. Repeated approval/cancellation commands cannot cause duplicate tool dispatch.

A second run is rejected as busy in the baseline. Changing this behavior requires a bounded scheduling contract, not an implicit submission queue.

### Local Web/desktop Helper authority

`POST /sessions/{sid}/runs` accepts optional `allow_helper_edits` (boolean).
Omitted enables Helper edits for an eligible writable Build task; `false`
opts out for that task. `true` is allowed only for a writable task in an
authenticated, configured, teamwork-enabled local development project.
`POST /sessions` and `/sessions/{sid}/restore` report `writable_helpers` as
capability, not permission. The prompt inbox retains the resolved flag,
includes it in `submission_id` equality and rechecks eligibility before
admission. Changes to authority on Steer are rejected; read-only tasks,
restore and automatic child follow-ups grant no edit authority.

An eligible task's `delegate_start` additionally accepts `role: "edit"` with
`files` (one to eight distinct existing, project-relative paths, each at most
1024 UTF-8 bytes). `files` is rejected for other roles. Edit only supports
`delivery: "await"` (the default for Edit). A successful start means
reservation and dispatch admission, not an applied edit.

`delegate_await` claims once. An Edit result includes `edits` alongside
`job_id`, `status`, `text`, `truncated`, and the existing usage fields.
`GET /sessions/{sid}/runs/{rid}/helpers/{job}` reports the same structure for
effects without claiming the result. Each row is
`{path, applied_patches, last_outcome}` with `last_outcome` one of `applied`,
`conflict`, `failed`, `not-run`, or `unconfirmed`. Confirmed counts survive
later failure or cancellation. A wait timeout does not release ownership or
claim a pending result. A later Inspect can resolve an `unconfirmed` row when
the worker exits. An absent or expired receipt is not evidence of no change.
No new SSE events or event sequencing rules are required.

Start a new conversation by default. History listing/restoration are explicit session-level operations with correlated replies, not synthetic agent runs. A restore reply identifies the selected session/revision and bounded presentation state; any incomplete retained view is labeled. A subsequent submission creates a new `RunId`, not a revival of the interrupted one.

## Event Envelope

The current server's `tool-started` JSON detail includes `call`, `tool` (name),
`revision` (tool revision), and `args_preview` (safe preview or null). The Rust
`ToolStartedInfo` requires a tool identity and an optional preview, validated at
publication. These display fields convey no approval or dispatch authority.

Each run event contains `SessionId`, `RunId`, a runtime-assigned increasing sequence number, and its typed payload. Turn/call/approval identities are included when relevant. Assign sequence numbers after text batching so published events remain contiguous.

The runtime is the sole publisher of authoritative ordering; adapters report through it. Replies and events may arrive through different channels, so frontends MUST NOT assume cross-channel arrival order. `RunStarted` includes the originating request identity for reconciliation.

## Event Payloads

| Event | Meaning |
| --- | --- |
| `RunStarted` | Accepted run identity and effective profile summary |
| `AssistantTextDelta` | Ordered presentation fragment for an identified turn/item |
| `ModelRequestStarted` | Request prepared for the provider worker; identifies turn/purpose, runtime input estimate, configured/discovered window, output ceiling, and count of projected tool results |
| `ModelRequestFinished` | Provider batch protocol validation result; a valid response may still be refused, fail runtime admission, or be unsuitable as a summary |
| `ModelResponseDiscarded` | Abandoned provider response whose partial output and candidates were not accepted; optional output-limit cause and whether a bounded recovery retry is planned |
| `ContextReduced` | A committed reduction of the active view, with a typed method and retained/removed representation counts |
| `ToolCallPreview` | Optional, non-executable progress for a proposed call |
| `ApprovalRequired` | Exact approval identity, safe action summary, expiry, and optional bounded canonical `session_directory` |
| `ToolStarted` | An authorized admitted call has entered execution; carries call/tool identity and an optional bounded, policy-redacted argument preview |
| `ToolOutput` | Optional bounded progress, with explicit truncation state |
| `ToolFinished` | Actual outcome and effect/evidence summary |
| `UsageUpdated` | Available usage information, labeled provisional or final |
| `RunFinished` | Terminal outcome and persistence state |

Model request metadata is observational and does not alter scheduling or
authorization. A summary request has purpose `Summary`; normal agent requests
have purpose `Task`. The reported context window is the runtime's configured or
discovered value, not proof of the provider's actual effective capacity. The
estimated input is heuristic, and missing output ceilings remain unknown.
With an optional scoped context source, the start estimate precedes the
worker's live authorization and contribution selection. Usage calibration
uses the projected attempt sent to the provider. A start event alone does
not establish that dispatch occurred.

`ModelRequestStarted`, `ModelRequestFinished`, and `ContextReduced` travel on the
bounded control channel so caller-side collection can correlate usage and retain
committed-reduction observations. `ModelResponseDiscarded` also travels on the
control channel: it always carries `turn`; when the response stopped at an output
limit it carries `output_limit` (`reasoning`, `text`, `tool`, `oversized_edit`, or
`empty`) and `retry` (whether one bounded recovery retry is planned). For
unclassified discards these optional fields are omitted; readers default a
missing `output_limit` to unknown and a missing `retry` to `false`. A planned
retry is intent, not evidence that any action ran or that recovery succeeded.
These fields are additive within wire revision 1. These events consume normal
per-run event sequence numbers. `ModelRequestFinished.response_validated` reports only protocol batch
validation; it does not report runtime admission, summary adoption, or task
progress. Summary adoption is observed through a committed `ContextReduced`
method of `summarize`. A finished event may be absent when the process/provider
worker is interrupted before a batch is available. Consumers must treat this as
incomplete observation. A reduction method describes a committed reduction, not
every attempted compaction decision. These events are not durable history or a
crash-recovery journal.

Terminal run outcomes distinguish completed, refused, failed, cancelled, and limit reached. Completion describes the runtime lifecycle, not proof of every requested business outcome. Required persistence failure must be reported without losing already observed tool effects.

## Ordering and Lifecycle

Within a live runtime, an accepted run has one `RunStarted` and one terminal `RunFinished`. No new run events follow its terminal event. Every `ToolStarted` must have an eventual outcome while the owner remains alive, including unknown effects when termination cannot be established.

Do not fabricate these events after an abrupt process death; recovery reports interruption separately. Frontends MUST reject stale-run updates rather than applying them to the current run.

Approval requests precede their grant/denial handling and cannot be reused after resolution. Tool previews are not `ToolStarted` and never imply execution.

## Backpressure and Disconnection

Bound event traffic by count and memory. Adjacent text deltas for the same item may be combined without losing content or crossing lifecycle boundaries. Required approvals, outcomes, and terminal events must not be silently dropped.

Cancellation and approval responses need a bounded control path that remains responsive when output is saturated. Event delivery must not block control handling indefinitely.

Define bounded stall/disconnect handling: stop new dispatch, cancel or reconcile active work according to policy, and retain a bounded snapshot. A required event cannot be guaranteed delivered to a disconnected consumer. Headless operation must explicitly install a consumer or deliberate sink, not accumulate unconsumed events.

Snapshots identify their last published sequence, pending approvals, lifecycle, known tool outcomes, and whether retained presentation content is truncated. They are not full replay logs or automatic permission to resume an interrupted operation.

## Required Tests

Cover causal reconciliation of replies/events, stale runs, duplicate approvals, busy submission, finalization, slow consumers, bounded buffers, text batching, prompt cancellation under load, and disconnect while a tool is active. Also cover bounded manual history restoration without replay/grants, rejection during conflicting work, structured-output separation, and headless approval denial.

## Related Documents

- [Execution design](../design/02-execution.md)
- [Performance design](../design/05-performance.md)
- [Tool](02-tool.md)
- [Session store](04-session-store.md)
- [TUI and headless design](../design/07-tui.md)
