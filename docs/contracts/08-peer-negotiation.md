# Peer negotiation and execution policy — candidate 2

**Task 26C design freeze only.** This is an input to 26D–I. No released
binary accepts this handshake, exposes these settings or grants these
capabilities. The [26B probes](../measurements.md#task-26b--integrated-feasibility)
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
include refusals. Validate `cases` against the named `$defs` entry. The
`negotiation` rows supply `hello` fields other than `v` and `kind` for a
live binding supporting both IDs but granting only `profile.constraints.v1`.
The first two cases show its successful exchange. Check set relationships
and revision selection separately from schema validation.
Only `hello`, `ready` and `refused` are handshake frames.
Policy values are embedded data, never independently callable operations.
Treat an unknown required constraint or decision value as a refusal, not
as an invitation to ignore the field.

1. Peer sends exactly one `hello`. `v:2` identifies the bootstrap format;
   `revisions` lists acceptable application revisions. The only candidate
   is 2. Choose the greatest common revision, never an unlisted one.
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

`connection` is a fresh opaque correlation ID, not a credential. `epoch`
is the host's grant generation. Replies, callbacks, event delivery and queued
work must still match that connection, generation, live session instance,
target, permitted operation and quota. Recheck on dispatch and delivery.
Expiry, revocation or an authority change ends the binding; no in-place
upgrade. Invalidate pending decisions, detach observers and withdraw
undispatched work. A new connection negotiates afresh, including after
restore. Do not replay uncertain effects; reconcile through the trusted
[receipt owner](07-extension-control.md#5-experimental-scoped-adapter-opt-in-memory-default-optional-durable-receipts).

## Capability contracts

| ID | Meaning when granted | Never implies |
| --- | --- | --- |
| `profile.constraints.v1` | Supply a `Profile` value at run admission | Submission, model access, tool use, instruction trust or approval authority |
| `approval.decision.v1` | Answer a delegated pre-dispatch `DecisionRequest` with one `Decision` | Human approval, ordinary hook authority, tool invocation or grant management |

These are the only IDs defined by this negotiation slice. Each subsequent
operation needs a named capability, payload, bounds, errors and fixtures
before advertisement. Do not infer the eight [scoped HTTP operations](07-extension-control.md#5-experimental-scoped-adapter-opt-in-memory-default-optional-durable-receipts)
from `ready`, or expose Observe/Intercept/Contribute/Control as unrestricted
methods. The bootstrap itself grants no run access. Frame correlation,
backpressure and cancellation after negotiation belong to 26D.

**Profile.** `read_only` and `delegate` are explicit booleans. `tools` is
a complete allowlist of registered IDs (empty disables all tools), not a
list of additions. Optional `model` must be an allowed configured ID;
omission retains the admitted selection. Reject unresolvable IDs and
unsupported required constraints before queueing or starting a run. Intersect
with caller, operator and parent limits: `false` cannot remove an existing
read-only restriction; `true` cannot enable forbidden delegation. Freeze
the resolved shape and model on admission. Steering cannot change them.
Recheck mutable authority on use. Instructions and Skills require separate
attributed contributions; text, role names and model output confer no rights.

**Decision.** Only a separately designated decision provider can receive a
request. First deny forbidden work, including ReadOnly mutations and calls
requiring approval. Execute already-permitted calls without review. For a
remaining eligible call bind a unique single-use ID to the authenticated
connection, epoch, live session, run, call, tool revision, exact normalized
arguments and scope. Keep the binding in the engine. Send only a bounded,
redacted preview; if insufficient for safe review, deny. `timeout_ms` is
remaining time, capped at 30,000 and the run deadline; the engine's monotonic
deadline wins. Reject late, mismatched, duplicate or changed decisions.
On `allow`, revalidate and atomically consume before dispatch. `deny`,
malformed reply, cancellation, timeout, disconnect or revocation cannot
trigger execution, retry or a human fallback. Record a safe reason.
Manual uses the operator surface only; Deny refuses pending calls. Neither
can be changed by a peer. Review of completed results is a separate hook.

## Failure states

For a well-framed bootstrap rejection send `refused` with one static code
then close. Never echo raw input. A peer must also handle EOF without a
reply. Resolve failures in the following order:

| Code | Condition | Outcome |
| --- | --- | --- |
| `invalid-hello` | Invalid shape or overlapping lists | No negotiation |
| `unsupported-revision` | No common application revision | No downgrade |
| `unsupported-capability` | Required ID not supported | No partial activation |
| `not-granted` | Required ID supported but unauthorized | No additional rights requested automatically |
| `unavailable` | Binding expired, revoked or capacity unavailable before ready | Start over only after operator recovery |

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
2. Preserve legacy resolution when the new option is absent. The resolved
   `launch.strict_tools:true` or `--strict-tools` requires Strict; the
   legacy false/default is not an explicit Development request. Combining
   a strict requirement with a different explicit mode fails startup.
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
normal startup. TUI must forward the resolved selection to its paired child.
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
| `tools.network_access:false` | `--permission-mode unrestricted` | Reject incompatible network policy |
| Absent | Sandbox unavailable in Strict | Deny constrained execution, no native fallback |
| Absent | `--permission-mode development` with tools disabled | Reject, do not enable tools |
| Absent | Container without a local selection | Container, null local mode |
| Absent | Restored session requests native execution | Ignore restored authority, use operator selection |

**Reporting.** The single engine-resolved `Execution` shape has `backend`
`none`, `local` or `container`; `permission_mode` is non-null only for
local tools. `none` means no tools, not native execution. Never conflate
this with the run's read-only bit or report the operator's requested value
as effective. A peer gets `ready.execution` only after authentication.

| Surface | Candidate reporting rule |
| --- | --- |
| CLI and Server | `--print-effective-config` on settings-capable entry points includes `execution`; Server reports the same pair at startup. Tool-free one-shot reports no tools in diagnostics, not in model output. |
| TUI and Headless | In-process TUI uses the resolved pair; paired TUI reads optional `ready.execution` only with additive stdio capability `execution-report-v1`. Display separately from Build/Plan. |
| Web and desktop | Read `execution` from authenticated operator session creation/inspection. Keep `/projects.mode` separate from Build/Plan; never infer native access from unknown mode labels. |
| Independent client | Use the corresponding negotiated report. Absent report means unknown. Refuse work requiring a verified mode when unknown. |

## Migration and overlap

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
