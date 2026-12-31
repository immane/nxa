# Peer negotiation and execution policy — candidate 3

**Task 26C.1 design, wire revision 2.** Candidate numbers track draft edits.
The [26D transport check](#private-transport-check) implements only discovery
and an isolated round trip. Authority, policy and receipt values below are
inputs to 26E–I; no runtime capability has been advertised by this check.
The [26B probes](../measurements.md#task-26b--integrated-feasibility)
are measurement fixtures, not a protocol implementation. See the
[consumer audit](../tasks/evidence/26a-consumers.md) for the current gaps.

## Channel and revision

The operator explicitly activates a trusted peer over a dedicated private
duplex connection. Bind it to an authenticated principal, installation,
project and grant generation **before** discovery. The broker must isolate
installations; do not multiplex them under a shared identity. Neither a
peer-supplied name nor a frame can establish or switch that identity.
No operator bearer, human approval pipe or grant issuance on this channel.
The default is no peer. A failed optional connection leaves standalone use
available; work requiring that peer cannot continue with weaker constraints.

Reuse [stdio line framing](06-stdio-protocol.md#framing), not its authority
or its request decoder. UTF-8 JSON object, LF terminator, at most 1,048,576
bytes including LF. Reject duplicate keys, unknown fields, invalid UTF-8,
non-integral counters, truncated lines and trailing data. Close on malformed
framing without resynchronizing. One absolute 10 s handshake deadline from
channel establishment; partial reads do not restart it.

The [closed schema](../../extensions/protocol/peer-v2.schema.json) defines
the bootstrap frames and typed policy values. The [parallel cases](../../extensions/protocol/fixtures/peer-v2.json)
include refusals. Validate `cases` against the named `$defs` entry. The first
two cases give a policy example, with both requested policy IDs supported
but only `profile.constraints.v1` granted. `negotiation` uses that binding
and supplies `hello` fields other than `v` and `kind`. `ready_checks` overlays
its `hello` and `ready` fields on the first pair; both frames must pass
schema validation even when the **exchange** must be rejected. See the
[contract check](../testing.md#normal-workflow).
Only `hello`, `ready` and `refused` are handshake frames.
Policy and receipt values are embedded data, never independently callable operations.
Treat an unknown required constraint or decision value as a refusal, not
as an invitation to ignore the field.

1. Peer sends exactly one `hello`. `v:2` identifies the bootstrap format;
   `revisions` lists acceptable application revisions. The only application
   revision here is 2. Choose the greatest common revision, never an unlisted one.
2. `required` and `optional` are disjoint sets of versioned capability
   IDs. Each set is bounded to 32 unique entries. Unknown well-formed
   optional IDs are ignored; unknown required IDs refuse the handshake.
3. The engine answers exactly once. `ready.supported` lists requested
   capabilities implemented for this build, platform and transport.
   `ready.granted` is the subset currently authorized for the binding.
   Every required ID must be granted. Return only requested IDs. Order is
   insignificant. A grant is necessary, never sufficient for dispatch.
4. Validate the entire reply before accepting work. A `ready` missing a
   requirement, claiming an unrequested capability, granting an unsupported
   capability or selecting a revision outside the offer invalidates the
   connection. Reject a second handshake or work before readiness.

In particular, `required ⊆ granted ⊆ supported ⊆ (required ∪ optional)`.
Clients check containment, not equality with the offer. Only the engine
knows the full set actually supported and authorized for this binding.

`connection` is a fresh opaque correlation ID, not a credential. `epoch`
is the host's grant generation. Never reuse a runtime generation for a
principal and installation while old receipts could still be addressed.
Replies, callbacks, event delivery and queued
work must still match that connection, generation, live session instance,
target, permitted operation and quota. Recheck on dispatch and delivery.
Expiry, revocation or an authority change ends the binding; no in-place
upgrade. Invalidate pending decisions, detach observers and withdraw
undispatched work. A new connection negotiates afresh, including after
restore. Do not replay uncertain effects; reconcile through the trusted
[receipt owner](07-extension-control.md#5-experimental-scoped-adapter-opt-in-memory-default-optional-durable-receipts).

For an authenticated host transport, `ExtensionControl::issue_connection`
returns a process-local `ConnectionGrant`. Keep that owner with the transport,
not in a map indexed by peer-supplied IDs. Give workers scoped handles and
recheck the destination owner's `check_session` before sending observations.
For a mutation on a bound session, use `begin_operation` with the normalized
request and check `check_delivery` with the original operation ID before
delivery. Reservation validates the session incarnation and grant under the
same control lock, so a lost lease cannot leave a never-dispatched receipt
interrupted. A fresh operation still needs a live scope recheck before its
effect is dispatched. A fresh lease with the same session name cannot replay the prior
instance's response. Reconnect inspection uses a separately authorized
`ScopedSession::read_receipt`, never live response replay.
Revocation or dropping the owner invalidates outstanding handles and pending
admissions. The correlation ID cannot authenticate a request. This host API
does not install a transport or change the scoped HTTP v1 bearer contract.

## Authority across participants

The engine records an internal authority context at admission, including
queue admission. A peer cannot submit this context. The effective ceiling is
the intersection of operator policy, initiating grant, target scope, parent
limits, frozen run constraints and current tool policy. Keep the originating
principal, installation, connection and epoch with the exact project, live
session instance, operation, budget owner and dependencies. An approval can
satisfy a pending gate **within** that ceiling; it cannot raise it.

| Participant | Required check |
| --- | --- |
| Initiator or child | Check the originating grant and every necessary parent delegation. A new child, connection, queue start or steer cannot replace the initiator or reset quotas. |
| Profile or Skill contributor | Authorize the contribution at admission. Keep accepted restrictions even if its source disappears. An optional contributor need not stay connected; a required live gate must. |
| Decision provider | Check its separate designation and grant for this call in addition to the initiator's authority. Never use the provider's own tool rights to execute. |
| Tool or backend owner | Pin the registration, implementation/schema revision and execution domain. Check live availability and authorization before use; same-name replacement is a new registration. |
| Observer | Check disclosure rights for the exact projection at delivery. Losing an observer does not cancel another principal's run. |

Session directory and tool approvals stay with their authorized subject and
live session. Never reuse an operator's or another installation's cached
approval just because the session matches. Restore inherits no grants.

Serialize revocation with admission and dispatch. After waits, recheck all
required live dependencies, current policy, scope, cancellation, deadline
and quota reservations at the point of effect. If revocation wins, withdraw
queued work and invalidate pending decisions. Otherwise stop new effects
and delivery under the lost grant, request cancellation of dependent active
work, supervise cleanup and reconcile any effects already dispatched. A
disconnect proves neither rollback nor completion.

**Execution isolation.** Operator selection of Unrestricted is a local
executor ceiling, never a grant to a peer or child. Check what the selected
domain can actually enforce, including readable files, inherited environment,
network and access to control credentials or handles. A same-user native
command with the Server's environment cannot enforce a project-only grant.
A VM enclosing both processes does not isolate them from one another.
Refuse the operation before dispatch if the selected domain cannot enforce
the subject's limits. A separately authorized isolated backend may be
selected explicitly; never switch backends to rescue a failed check.
ReadOnly still applies in every domain.

## Capability contracts

| ID | Meaning when granted | Never implies |
| --- | --- | --- |
| `transport.check.v1` | Check the private pipe with a correlated callback | Any runtime operation |
| `profile.constraints.v1` | Supply a `Profile` value at run admission | Submission, model access, tool use, instruction trust or approval authority |
| `approval.decision.v1` | Answer a delegated pre-dispatch `DecisionRequest` with one `Decision` | Human approval, ordinary hook authority, tool invocation or grant management |

These are the only IDs defined so far. Each subsequent
operation needs a named capability, payload, bounds, errors and fixtures
before advertisement. Do not infer the eight [scoped HTTP operations](07-extension-control.md#5-experimental-scoped-adapter-opt-in-memory-default-optional-durable-receipts)
from `ready`, or expose Observe/Intercept/Contribute/Control as unrestricted
methods. The bootstrap itself grants no run access. Frame correlation,
backpressure and cancellation for the first operation are defined below.

## Private transport check

On Unix the trusted broker explicitly spawns `nxa headless --peer-stdio`
with dedicated stdin and stdout pipes and no other arguments. Use a new
process per binding, exclusively owned ends and an operator-selected binary.
This child checks pipe type, not the broker's identity. The broker owns
authentication and isolation. The child has no project, configuration,
tools, providers, grants to runtime operations or durable state. Its single
immutable generation is 1. Terminate the binding by closing the pipes and
reap the child. Do not expose these pipes as an authenticated service.

Only `transport.check.v1` is supported and granted when requested. Example:

```json
{"v":2,"kind":"hello","revisions":[2],"required":["transport.check.v1"],"optional":[]}
```

After `ready` use the closed [`CheckFrame`](../../extensions/protocol/peer-v2.schema.json)
shapes below. All frames carry `v:2` and the same positive integer `id`
(at most 9007199254740991) within an exchange. No payload is echoed.
This request ID is local to the connection. It can restart on reconnect;
it never indexes an operation ledger. Reject `operation_id`, decision
fields and embedded receipts on check frames, even for a pending ID.

| Direction | `kind` | Additional fields | Meaning |
| --- | --- | --- | --- |
| Peer → engine | `request` | `op:"transport.check.v1"` | Strictly increasing ID per connection, including busy attempts |
| Engine → peer | `event` | `state:"started"` | Accepted; precedes exactly one callback on a healthy connection |
| Engine → peer | `callback` | — | Ask the peer to acknowledge this request |
| Peer → engine | `result` or `cancel` | — | First matching frame wins, independent of request order |
| Engine → peer | `reply` | `status:"completed"` or `"cancelled"` | Terminal acknowledgment |
| Engine → peer | `reply` | `status:"busy"` or `"stale"` | No admission at capacity, or no matching pending result/cancel target |

One loop owns at most eight pending exchanges, one input line and one
outgoing frame. No recursive callbacks or blocking waits for a particular
result. Service unrelated requests while callbacks are pending. Drain output
while sending; a blocked writer closes the channel after at most 3 s.
The oldest callback deadline (3 s from admission) caps all reads and writes.
With no work pending, allow 60 s for the next frame. Partial lines never
renew a deadline. The strict parser also caps depth at 48 and nodes at
200,000. Counters use integer tokens without fractional or exponent syntax.

Idle EOF after negotiation exits 0. Extra arguments exit 2. Refusal, invalid
frame or direction, unnegotiated operation, reused request ID, timeout,
broken output and EOF with pending work exit 3. Discard connection state.
Only a received terminal acknowledgment confirms completion or cancellation;
otherwise outstanding requests are interrupted. `stale` is not a receipt.

## Candidate policy values

### Profile

`read_only` and `delegate` are explicit booleans. `tools` is
a complete allowlist of registered IDs (empty disables all tools), not a
list of additions. Optional `model` must be an allowed configured ID;
omission retains the admitted selection. Reject unresolvable IDs and
unsupported required constraints before queueing or starting a run. Intersect
with caller, operator and parent limits: `false` cannot remove an existing
read-only restriction; `true` cannot enable forbidden delegation. Freeze
the resolved shape, tool registrations and model binding on admission.
Steering cannot change them. Reject a stale registration rather than
resolving the name again at queue start or dispatch.
Recheck mutable authority on use. Instructions and Skills require separate
attributed contributions; text, role names and model output confer no rights.

For a parent with a scoped authority check or frozen run constraints, direct
host child admissions share a per-parent ceiling equal to the configured
per-run tool-call limit. Completed children still count. This bounds both
retained results and concurrent children without introducing a waiting
queue. Each child also inherits the run limits and remaining deadline.

### Decision

Apply the first matching row. Only the operator selects the approval policy.
An ordinary hook or a review of completed results cannot answer a pending call.

| Condition | Route |
| --- | --- |
| Hard denial, or ReadOnly and (non-read or approval required) | Deny without prompting |
| No approval required | Proceed directly subject to dispatch checks |
| Pending, Deny policy | Deny without prompting |
| Pending, Manual policy | Trusted operator surface only; deny if unavailable |
| Pending, external policy, human-only or outside explicit delegation | Deny without prompting |
| Remaining pending call | Ask only the designated, authorized decision provider; deny if unavailable |

Bind a unique single-use `id` in the engine to the initiating authority
context, designated provider binding, live session, run, call, tool revision,
exact normalized arguments, scope, policy revision and deadline. The engine
classifies `action` and potential `effects` conservatively; `unknown` makes
no safety claim. `resources` contains up to 16 authorized opaque resource
IDs, empty only if no resource is implicated. The redacted `preview` (up
to 2,048 characters) is untrusted display text, never the binding.

An optional `context_ref` identifies a bounded, redacted projection of task
intent and relevant evidence. Include it only with separately negotiated
and granted context access (26F). Scope it to this provider, pending decision
and deadline. Recheck on read; expire on settlement or loss of authority.
Neither the reference nor `approval.decision.v1` grants history access.
If required facts cannot be safely disclosed within bounds, deny rather
than omit them or approve a truncated description.

`timeout_ms` is remaining time, capped at 30,000 ms and by the approval,
grant and run deadlines; the engine's monotonic deadline wins. Reject late,
mismatched, duplicate or changed decisions. On `allow`, revalidate and
atomically consume once before dispatch. `deny`, malformed reply, cancellation,
timeout, disconnect or revocation cannot trigger execution, retry or human
fallback. Record source, outcome and a safe reason. The provider's optional
`reason` (up to 512 characters) is untrusted; redact before recording and
render as inert text. It never changes the decision or creates a reusable grant.

### Host lifecycle gates (26E, experimental)

The host registers the point, required flag and timeout, never the peer.
At most eight callbacks run per point, in registration order, each for
at most five seconds within the remaining run deadline. Cancellation drops
the pending request. Timeout, disconnect and malformed outcomes deny a
required gate. Optional failures are discarded. A valid denial at either
kind of gate wins. Do not wait for cleanup, close or cancellation callbacks.
The runtime adapter runs accepted run and tool cleanup hooks on detached
bounded tasks and reports their proposals only through the trusted hook
report channel; close observation uses the same detached pattern once a
server runtime is bound to `SessionLifecycle`. A pending callback never
delays terminal delivery, resource release, session drop or publication
notices.

| Point | Permitted proposals |
| --- | --- |
| Run/turn entry, request, pre-dispatch tool, tracked write, task and session entry | Continue, suggest, deny, require approval |
| Context assembly or compaction | As above, plus an attributed contribution under a separate context budget |
| Response, tool, decision or task result review | Continue, suggest, deny further work |
| Turn result or normal completion | Also request bounded continuation (two turns per proposal, four total, subject to run limits) |
| Close and cleanup | Continue or suggest only; never block cleanup |

The runtime adapter denies escalations without a matching approval route.
Result review cannot rewrite the recorded effect. The gate-only adapter
rejects required data or continuation proposals without a budgeted consumer.
These host interfaces confer no additional features on `transport.check.v1`.

`SessionLifecycle` gates creation before assembly and restore before reading
saved state or replacing an idle instance. Both HTTP restore routes run the
restore gate before looking up saved-identity project metadata; an already
open matching session is returned without a new gate hit, and a replay of a
finished scoped restore returns its recorded disposition before the
fresh-dispatch gate runs. It also accepts
best-effort `SessionClose` observation, run only on drop after the session
runtime has been stopped. An already open session is not a new publication. Its trusted bounded channel reports publication and final
release, including reclamation. A change in `lost_notices()` requires
reconciliation; a missing notice does not prove a failed operation. Never
forward this host-wide channel or raw callbacks to an extension.
`SessionLifecycle::with_reports` offers a separate best-effort host channel
for gate resolutions, including accepted suggestions and refusal diagnostics.
Dropped reports do not affect publication notices or gate decisions.

Run hook IDs are unique across the frozen submission registry. Child entry
and result review run on the child's own deadline and cancellation token
using the parent's frozen task registrations, even for a weak host handle.
While result review is configured, withhold streaming previews until review
succeeds. Approval entry runs before a manual notice or delegated request;
decision review precedes dispatch and permit consumption. A reviewed manual
decision cannot populate a reusable grant. `HookReview` identifies model
validation/failure, turn disposition, approval disposition, tool status and
effect evidence, or a successful child outcome awaiting delivery. The
outcome carries no child text; a review hook is not a context read grant.
Failed and cancelled tasks have no deliverable text and never wait for
result review.
`with_hook_reports` provides best-effort bounded suggestions and gate
diagnostics to the trusted host. When `BeforeModelRequest` or
`AfterModelResponse` gates are registered, optimized parallel summary-map and
background summary workers are disabled so every summary request and result
passes through the same ordered gates as a normal model attempt. The
`AfterModelResponse` review runs before provider recovery retry selection, so
a required denial prevents another attempt. Escalation is supported only at tool and
mutation gates with an existing approval route. `BeforeFileMutation` is
conservative: it also gates process and unclassified calls that could write
files. A gate is not evidence of checkpoint capture; only the tracked
mutation port can acknowledge that. Observe `ToolFinished` and
`RunFinished` for cleanup accounting; neither waits for an observer or
proves that a quarantined worker has exited.

### Context projections (26F, experimental host interface)

The host binds project, session, run, source and grant generation. Keep
connection and installation identities out of model text. Within one
source, a key and revision identify immutable content; reject conflicting
replays, stale revisions and changes of kind or trust. Only separately
trusted instructions enter the instruction field. Documents, references,
memory, proposed summaries and reported tool evidence are untrusted
assistant context, never source history or a tool result.

Select live, authorized entries after normal compaction. Prefer trusted
instructions, then descending priority and admission order. Limit the
store to 64 entries, 64 KiB and 24,000 estimated tokens including framing.
The host returns authorized candidates in that order without pre-budgeting
them; the runtime performs final fitting against the actual remaining byte
and estimated token budgets including output reserve. Charge the data label,
item key, separators, conditional user marker and calibrated item framing.
Skip a non-fitting optional entry without discarding earlier entries and
still consider later smaller entries.
Never change an opaque continuation or summary request. The request-start
estimate describes the prepared input before worker admission. Usage
telemetry and calibration use the input projected on that attempt.
Decision context uses a separate, at most 8 KiB redacted projection;
withdraw the reference when the request settles or is abandoned.

### Host composition and transport boundaries (26F–26I)

`ScopedContext`, `DecisionContexts` and `Broker` are trusted embedder-host
primitives. The bundled CLI/Server does not activate them from configuration,
workspace files, extensions or peer frames. A trusted embedding host composes
them with `Server::set_runtime_composer`, which receives each newly built
session runtime before restore/publication and can attach a context source,
decision provider or run hooks, alongside the opt-in extension, profile and
lifecycle installation points. Ordinary hook `Contribute` outcomes remain
untrusted `Document` data. The composer is host-only API, not a CLI flag or
configuration field.

Trusted external `ProviderPort` and `ToolPort`/execution-backend
implementations can likewise be installed through `Server::set_host_provider`
and `Server::set_host_tools`. Each host provider registration binds one port
to one explicit model identity; multiple models require distinct host provider
IDs and distinct `ProviderPort` installations, and reusing the same port for
another registration is rejected. Host providers require text capability and
reject the reserved
`@` namespace, empty IDs and configured-ID collisions. Session creation,
restore, submission and side questions reject a model mismatch and a
host/config ID collision in either registration order; provider configuration
edits reject an installed host ID. Installed host providers or tools also make
bearer authentication required.
Host tools retain the explicit `ToolAccess` classification assigned by the
host, require an enabled tools mode (the mode cannot later switch to disabled),
and report `execution.backend: "external"` with null `permission_mode` and the
required bounded `backend_id` in the session execution report. Plugin v2,
workspace configuration, CLI flags and MCP cannot call these installation
points or promote themselves to those trust levels. The bundled CLI keeps its
configured providers and built-in tools unless a host embeds the server and
installs these ports.

Side questions recheck the runtime's live authority before provider dispatch
and delivery, and refuse when composer-installed model gates cannot be
satisfied or when the session is owned by a scoped extension lease.

`ConnectionGrant` is the process-local host transport-ownership API.
`transport.check.v1` confers no runtime authority and scoped HTTP v1 retains
its separate credential contract. A host-owned synchronous transport may read
`ConnectionGrant::transport_token` and bridge it into the existing scoped HTTP
`X-NXA-Grant` header only on the connection it owns; it must authenticate its
own connections, never persist or log the token, never hand the owner or token
to asynchronous workers, and never select a handle from peer-supplied
connection IDs or bearer secrets. Dropping the owner revokes the token. No
shipped default route infers connection identity or enables runtime
operations.
Acceptance of 26F–26I therefore covers these primitives and their host tests
without adding default CLI flags, implicit activation or a new v1 wire rule.

## Operation identity and receipts

For future side-effecting Control operations (26G–I), embed `Operation`
alongside the operation-specific payload. Transport `id` correlates one
exchange; a caller-chosen `operation_id` identifies one logical intent
across exchanges. `target` is an opaque engine-resolved resource or parent
for creation. Bind the exact live instance internally. Require an opaque
`expected_revision` for changes based on mutable state; only an operation
whose contract needs no prior version may omit it. Compare at commit under
the resource owner's lock. A stale version has no effect on that resource.

Reserve a bounded receipt before dispatch. Bind the key to principal,
installation, project, originating grant generation and `operation_id`;
bind the normalized intent to operation kind, exact target instance,
expected revision and validated arguments. Within that scope serialize
duplicates: same intent returns the authorized disposition without another
dispatch, changed intent conflicts. Check duplicates before applying a
fresh revision precondition. Fail closed at capacity; never evict unresolved
work. Publish retention, expiry floors and crash guarantees for each
operation before advertisement. Reuse the [ledger rules](07-extension-control.md#7-reliable-receipt-ledger-e11-decision-proposed)
without changing the scoped HTTP v1 wire or storage format.

`Receipt` is the engine's bounded public disposition, not a raw ledger entry:

| `state` | Meaning |
| --- | --- |
| `pending` | Intent reserved; admission unresolved |
| `rejected` | Refused before dispatch |
| `accepted` | Admitted; a run, queue item or task may still be active |
| `completed` | Operation settled; consult the typed result for outcome and effects |
| `interrupted` | Continuity lost; reconciliation required |
| `unknown` | Reconciliation could not establish the outcome |

After a lost reply, never resubmit under a fresh grant. A separately
authorized read may ask the trusted receipt owner for the original
`epoch` and `operation_id` within the same principal, installation and
project. Recheck current disclosure rights and target scope. Return only
the permitted disposition and optional opaque `correlation`; no replay,
old credentials, live-session adoption or right to reconcile ledger entries.
If unavailable or expired, surface uncertainty, never infer `rejected`.
Only the trusted owner resolves interrupted records. A check-frame `reply`
is not a runtime receipt.

## Failure states

For a well-framed bootstrap rejection send `refused` with one static code
then close. Never echo raw input. A peer must also handle EOF without a
reply. Check binding validity before disclosing support or grants and
again before sending the reply. If the binding expires or is revoked,
return only `unavailable` or close. Otherwise resolve failures in order:

| Code | Condition | Outcome |
| --- | --- | --- |
| `invalid-hello` | Invalid shape or overlapping lists | No negotiation |
| `unsupported-revision` | No common application revision | No downgrade |
| `unsupported-capability` | Required ID not supported | No partial activation |
| `not-granted` | Required ID supported but unauthorized | No additional rights requested automatically |
| `unavailable` | Capacity unavailable before ready | Start over only after operator recovery |

Unauthenticated connections receive no discovery data. After readiness,
an unsupported or unauthorized requirement rejects the **whole** associated
request before admission. Loss of contact after dispatch is interrupted,
not confirmed failure or completion. A refused decision cannot authorize a
different call. No raw credentials or project paths in discovery or errors.

## Local permission selection

Apply the [security model](../design/06-security.md#planned-local-tool-permission-modes)
at startup. `--permission-mode strict|development|unrestricted` is a single
case-sensitive option for real local tools. The corresponding [operational
setting](05-configuration.md) is `defaults.tools.permission_mode` or
`profiles.<tui|server>.tools.permission_mode`. It is not a provider field,
project instruction or runtime extension option. Only operator-controlled
startup sources are eligible; reject workspace-supplied native execution.

1. Validate each explicit mode (no null, unknown value or duplicate CLI
   option). Collect settings on the selected profile's active layer chain
   and the CLI. Equal choices agree; different explicit modes conflict.
   An unused profile does not select a mode.
2. Preserve legacy resolution when no new mode is explicit. When mixing
   forms, `--strict-tools` or any `launch.strict_tools:true` on the active
   chain requires Strict, even if a later layer sets false. Legacy false
   is not an explicit Development request. Combining a strict requirement
   with a different explicit mode fails startup.
3. Preserve existing disabled-tools, Container and platform eligibility.
   No mode enables tools or changes execution backends. Reject an explicit
   local mode with disabled tools or Container; keep legacy Container
   startup without one. Unsupported platform/mode pairs fail explicitly.
   Default to Development only where already applicable.
4. Unrestricted requires explicit operator selection. Reject it with
   disabled tool networking, a required sandbox or an unsupported backend.
   Never infer it from missing sandbox helpers or VM detection. A failed
   sandbox probe still denies constrained execution. Provider networking
   is independent. A conflicting startup selection fails before listening,
   launching a peer or admitting work, with a field-only diagnostic.

Keep operational revision 1, with the new key optional. Older readers
reject unknown settings; use separate settings files during overlap.
Resolve and validate mode before `--check-config`, effective printing and
normal startup. TUI must forward the resolved selection to its paired child
without converting legacy-only defaults into explicit mode choices.
Keep legacy Strict argv valid, including `--strict-tools --network disabled`.
An old child rejecting a new option is a startup failure; never drop it and
retry. Validate saved macOS launcher options on restore; never migrate a
saved legacy choice to Unrestricted. Windows beta keeps its strict launcher
and rejects native Unrestricted until separately qualified.

Use these acceptance cases for the shared resolver and each launcher.
Unless stated otherwise assume operator-controlled settings, real local
Unix tools, networking enabled and no additional policy restriction.

| Settings | Arguments or condition | Expected |
| --- | --- | --- |
| Absent | No mode requested | Existing Development default |
| `launch.strict_tools:true` | `--permission-mode strict` | Strict |
| `tools.permission_mode:development` | `--strict-tools` | Conflict, including on effective print |
| Defaults Strict, active profile Development | No flags | Conflict, not last value wins |
| `launch.strict_tools:false` | `--permission-mode unrestricted` | Unrestricted |
| Base `launch.strict_tools:true`, active overlay `false` | `--permission-mode unrestricted` | Conflict; a later false cannot erase a Strict requirement when mixing forms |
| Base `launch.strict_tools:true`, active overlay `false` | No new mode or flags | Legacy resolution (Development) |
| `tools.network_access:false` | `--permission-mode unrestricted` | Reject incompatible network policy |
| Absent | Sandbox unavailable in Strict | Deny constrained execution, no native fallback |
| Absent | `--permission-mode development` with tools disabled | Reject, do not enable tools |
| Absent | Container without a local selection | Container, null local mode |
| Absent | Restored session requests native execution | Ignore restored authority, use operator selection |

**Reporting.** `Execution.backend` is `none`, `local`, `container` or
`external`; `permission_mode` is non-null only for local tools. `none`
means no tools. Only `external` carries a required opaque `backend_id`
for an operator-approved execution adapter, never an endpoint or credential.
Backend authority and isolation guarantees require separate negotiation.
Reject a local mode with any non-local backend. Never infer native access
from a report or conflate execution with the run's read-only bit.

Authenticated `ready.execution` reports the engine-resolved connection
default. Session creation and inspection report the effective `execution`
for that session; use it instead of the default. If the session can differ
and its report is absent, treat the mode as unknown. Pin the backend at
admission; loss or replacement cannot silently select local execution.

| Surface | Candidate reporting rule |
| --- | --- |
| CLI and Server | `--print-effective-config` on settings-capable entry points includes `execution`; Server reports the same value at startup. Tool-free one-shot reports no tools in diagnostics, not in model output. |
| TUI and Headless | In-process TUI uses the resolved value; paired TUI reads optional `ready.execution` only with additive stdio capability `execution-report-v1`. Display separately from Build/Plan. |
| Web and desktop | Read `execution` from authenticated operator session creation/inspection. Keep `/projects.mode` separate from Build/Plan; never infer native access from unknown mode labels. |
| Independent client | Use the corresponding negotiated report. Absent report means unknown. Refuse work requiring a verified mode when unknown. |

### Tracked mutation and restore (26H, trusted host only)

Install `tracked_mutation` in place of the corresponding mutation port.
Use one serialized `(CheckpointTracker, TrackedMutationPort)` per workspace
and coverage window. The trusted adapter must pin the workspace and file
identity, reject escapes and aliases outside the approved scope, derive
revisions from actual state (including absence), and compare and apply or
restore atomically. A lexical path check alone cannot enforce this contract.
Keep snapshot bytes private. This is a single-file dispatch primitive;
turn grouping, retention and reopen belong to the checkpoint product.

Require the exact session, run, call, approved path, pre-image revision
and expected post-image in the capture acknowledgement before apply.
An identical capture is idempotent; it never authorizes a second dispatch.
Cancellation after capture and known non-application leave `NotApplied`.
Ambiguous effects leave `Uncertain`. Neither permits replay or restore.
The operator's trusted restore adapter alone constructs `RestoreGrant`
after independent authorization, rechecks live access under the same
workspace lock and supplies the trusted current time. Never deserialize
grants, time or port implementations from peer input. Conflicts preserve
the current file; an ambiguous restore is not retryable.

Limit each tracker to 64 captures and 64 distinct gap records. Refuse
further captures at capacity. The host records shell writes and irreversible
effects explicitly; the tracked adapter records unknown apply effects.
Disclose `gaps_truncated()` alongside the records. Missing coverage is never
evidence that a history rewind also restored files.

## Migration and overlap

The embedded host installs scoped HTTP routes together with the control
owner. The standalone launcher has no such installation. Trusted host
registrations (`DynamicToolRegistry`, `ModelCatalog`, `ExecutionDomainRegistry`)
are separate from both the HTTP grant and the private pipe. An execution
binding pins the specific backend through cleanup. A `tracked_mutation`
registration requires a matching capture acknowledgement before the
compare-and-apply step. Restore needs a separate live `RestoreGrant` and
the expected post-write revision. Host coverage records distinguish shell
writes, irreversible effects and uncertain results; these cannot be inferred
to be recoverable from a checkpoint.

The operator Server reports `execution` on session creation, restore and
run snapshot. The paired stdio report is specified in the
[revision-1 handshake](06-stdio-protocol.md#handshake). Neither report
adds an operation to `transport.check.v1`.

Candidate 3 revises unpublished policy values before first advertisement.
After publication, add independent operations under new capability IDs.
Changing a closed payload (even adding an optional field) or its authority
semantics requires a new capability version. Changes to shared framing,
negotiation, or mandatory `ready` values require a new negotiated revision
with parallel fixtures and overlap. Never reinterpret an existing ID.

Keep [stdio v1](06-stdio-protocol.md), operator HTTP/SSE and experimental
scoped HTTP v1 on their existing paths. Do not send a v2 hello to a v1
child, extend a closed v1 request with constraints, change `workspace.execution`,
or treat v1 `features` as build support. New clients may explicitly choose a
legacy path **before** connecting only when it satisfies every requirement.
For v1 read-only work require `submit-read-only` and send `read_only:true`;
never substitute `profile:"plan"`. Legacy clients and Goal keep their v1
handshakes. No automatic fallback from failed negotiation.

Keep the [wire goldens](../../crates/nxa-wire/tests/fixtures/) and
[SDK cases](../../extensions/protocol/fixtures/v1-conformance.json) in
parallel with v2 for at least one full published release supporting both.
Retirement requires an explicit compatibility decision, migration guide and
passing old-client/new-engine and new-client/old-engine tests. A beta probe
does not start the overlap period.
