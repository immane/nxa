# Task 26J.3 — delegated approval decision callback

**Status:** implementation slice for the dedicated Unix peer runtime. This is
not 26K acceptance, a signed candidate measurement or a 26J–M completion claim.

The adapter lives in
`crates/nxa-server/src/server/peer/approval.rs` and implements the Candidate 3
external decision route in
[the peer contract](../../contracts/08-peer-negotiation.md#decision). The
closed request and reply shapes are the existing `DecisionRequest` and
`Decision` schema entries in
[`peer-v2.schema.json`](../../../extensions/protocol/peer-v2.schema.json).
No new capability ID, schema ID or default CLI activation is introduced.

## Scope and composition

`approval::compose(runtime, peer)` attaches the runtime `DecisionProvider` only
when the operator-selected peer explicitly carries the
`approval.decision.v1` grant. The dedicated launcher calls it for an
approval-role binding; the ordinary server never installs it, and the loopback
HTTP approval surface is never forwarded to the peer.

The peer is the designated decision provider. The dedicated authenticated
server is the local operator initiator. The binding uses these assumptions,
which are recorded here because this slice has no separate host policy
projection API:

- Initiator labels are fixed local binding labels (`operator` / `local` /
  `server`), with the project taken from `peer.project()`. They are not
  caller-supplied fields and cannot be changed by the peer.
- Provider identity is `peer.principal()`, `peer.installation()`,
  `peer.connection()` and `peer.epoch()`. `grant_generation` is the binding's
  `epoch`; `designated` is the approval-role selection and
  `capability_granted` is the live `approval.decision.v1` grant.
- Operation is `tool.execute`; dependencies are empty. No 26F decision-context
  reference is negotiated, so `context_ref` is omitted and context access is
  not implied.
- No reusable session-directory or run-tool approval is created. Only the
  runtime's exact single-use pre-dispatch permit can result from an allow.

## Wire

The existing private Unix transport correlates each callback with a fresh
32-hex-digit challenge and a connection-local frame `id`. The callback frame's
`body` is the closed `DecisionRequest` object; the matching result frame's
`body` is the closed `Decision` object. No raw arguments, paths, credentials
or connection identities are added to `body`.

Engine to peer:

```json
{"v":2,"kind":"callback","id":1,"op":"approval.decision.v1","challenge":"0123456789abcdef0123456789abcdef","body":{"id":"decision-appr-1","tool":"host_exec","action":"execute","resources":["scope-2f5c6f0f2b2d7d7f8a8c9e4a1b2c3d4e"],"effects":["process","unknown"],"preview":"tool host_exec scope [redacted]","timeout_ms":4999}}
```

Peer to engine:

```json
{"v":2,"kind":"result","id":1,"challenge":"0123456789abcdef0123456789abcdef","body":{"id":"decision-appr-1","decision":"allow","reason":"approved after review"}}
```

Engine cancellation when a pending future is dropped or the deadline expires
is the transport's `cancel` frame for the same frame `id`:

```json
{"v":2,"kind":"cancel","id":1}
```

Transport correlation fields (`id`, `challenge`) are not decision binding
fields. A late result, wrong challenge, timeout, EOF, disconnect, revoked
grant or malformed frame cannot resolve a different pending exchange. The
current transport also caps one callback wait at 5 s; the effective wait is the
smaller of the remaining decision deadline (at most 30 s), the 5 s transport
callback cap and the connection expiry. The request advertises the remaining
decision deadline in `timeout_ms`, capped at 5,000 ms for this profile.

### Request projection

| Field | Source |
| --- | --- |
| `id` | `decision-<ApprovalId>` from the exact pending call |
| `tool` | Exact registered tool name from `ApprovalBinding` |
| `action` | `Read`→`read`, `Mutation`→`mutate`, `Process`→`execute`, `Unknown`→`unknown` |
| `resources` | One opaque `scope-<first 16 SHA-256 hex>` ID derived from the exact approved scope; empty scope uses `tool-<name>` |
| `effects` | Conservative effect plus `unknown`; unclassified access uses only `unknown` |
| `context_ref` | Omitted (no separately negotiated context access) |
| `preview` | Tool name and static redaction labels; never scope text or raw arguments |
| `timeout_ms` | Remaining monotonic deadline, intersected with the 5,000 ms transport cap |

The `id`, tool revision, exact normalized arguments, scope and policy revision
are never derived from the reply. `DecisionReply::parse_json` enforces the
closed reply: UTF-8 JSON object, no unknown or duplicate keys, `id` in the
closed ID vocabulary, only `allow` or `deny`, and an optional reason of 1–512
characters before redaction.

## Routing, human-only boundaries and failure handling

The adapter evaluates the Candidate 3 routing table with external approval
policy and no operator fallback (`operator_available: false`). It asks the
peer only when all of these hold:

- the peer grants `approval.decision.v1` and is live;
- the call has a known host classification and is not human-only;
- a bounded preview and resource ID can be formed;
- the remaining deadline is positive and `PendingDecision::bind` accepts the
  exact binding.

Human-only boundaries fail without a peer callback:

- `ToolAccess::Unknown` (unclassified tools cannot be delegated);
- background execution scopes (`exec:background` and its queue/steer forms),
  which may outlive the run or start another model turn.

The runtime never emits an operator-resolvable `ApprovalRequired` notice for a
runtime with this provider installed. Denial, malformed input, timeout,
disconnect, revoked grant, identity change, changed arguments or a stale
binding cannot fall back to manual approval, cached approval, automatic
execution or a retry.

| Condition | Callback? | Recorded reason |
| --- | --- | --- |
| No `approval.decision.v1` grant | No | `not-delegated` |
| Human-only classification/scope | No | `human-only` |
| Peer not live but authorized | No | `provider-unavailable` |
| Deadline already elapsed | No | `expired` |
| Missing bounded preview/resource | No | `insufficient-evidence` |
| Peer reply `deny` | Yes | source `provider`, `provider-denied` with redacted detail |
| Peer reply `allow`, consumed at dispatch | Yes | source `provider`, `allowed-provider` with redacted detail |
| Reply malformed / unknown field / invalid reason | Yes | source `engine`, `malformed-reply` |
| Reply `id` mismatch | Yes | source `engine`, `wrong-id` |
| Timeout while waiting | Yes | source `engine`, `expired` |
| Disconnect / transport `None` | Yes | source `engine`, `disconnected` |
| Grant revoked while pending or before dispatch | Yes/No | source `engine`, `provider-revoked` |
| Provider identity/epoch/project changed | Yes | source `engine`, `changed-provider` / `changed-project` |
| Pending future dropped (cancellation) | Yes | source `engine`, `cancelled` |

The exact binding covers session, run, call, tool name and revision, normalized
argument digest, scope, policy revision, operation, local initiator context and
provider principal/installation/connection/epoch/grant. It is recomputed after
the reply and again inside the dispatch permit before the one-shot pending
decision is consumed. The permit closure performs only bounded local checks
(`live`, grant presence and immutable binding accessors), never peer I/O.
Dropping an unaccepted permit records `cancelled`; consuming it twice is
impossible because the permit is `FnOnce` and the pending decision is settled
once.

Audit records travel through the existing metadata-only server log event
`peer.decision` with `decision_id`, `source`, `outcome`, static reason code and
the already redacted detail. Untrusted provider reason text is passed through
`DecisionReply`/`SafeReason` redaction: controls are removed, path-shaped and
secret-shaped tokens are replaced, and length is bounded. Preview text is
produced only from the tool name and sanitized scope; raw arguments are not
copied into it.

## Fixtures

The adapter's unit tests use these wire/schema fixture classes. They cover the
closed request and reply shapes, not a claim about a particular external host.

Valid request fixtures (all omit `context_ref` and use a valid opaque resource):

```json
{"id":"decision-appr-1","tool":"host_exec","action":"execute","resources":["scope-0123456789abcdef0123456789abcdef"],"effects":["process","unknown"],"preview":"tool host_exec scope command:true","timeout_ms":30000}
{"id":"decision-appr-2","tool":"host_write","action":"mutate","resources":["scope-fedcba9876543210fedcba9876543210"],"effects":["write","unknown"],"preview":"tool host_write scope [path]","timeout_ms":1}
{"id":"decision-appr-3","tool":"host_read","action":"read","resources":["tool-host_read"],"effects":["read","unknown"],"preview":"tool host_read","timeout_ms":500}
```

Valid reply fixtures:

```json
{"id":"decision-appr-1","decision":"allow"}
{"id":"decision-appr-1","decision":"allow","reason":"approved after review"}
{"id":"decision-appr-2","decision":"deny","reason":"Outside the requested change"}
```

Invalid or fail-closed fixtures:

```json
{}
{"id":"decision-appr-1","decision":"allow","extra":true}
{"id":"decision-appr-1","decision":"allow","reason":""}
{"id":"decision-appr-1","decision":"allow-session"}
{"id":"decision-appr-1","decision":"deny","reason":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}
{"id":"decision-other","decision":"allow"}
{"id":"decision-appr-1","decision":"deny","reason":"Outside /private/file password=hunter2"}
```

The `decision-other` case is schema-valid but semantically denied by
`wrong-id`; the final case is a valid deny whose recorded detail must redact
`/private/file` and `hunter2`. Request schema validation also rejects
`timeout_ms` outside `1..=30000`, empty or duplicate effects, non-ID resources such as
`/private/file`, empty preview, unknown fields and missing required fields;
the adapter's own checks add the human-only, grant, deadline, binding and
transport failures above.

## Unit coverage and limitations

Unit tests in `approval.rs` exercise: authorized allow and single consumption;
exact request projection; provider deny with reason redaction; malformed,
unknown-field, invalid-enum, empty-reason, wrong-id and deny replies; human-only
unknown/background calls and missing grants without callbacks; expired,
disconnected and timed-out calls; grant revocation and disconnect between
answer and dispatch; changed provider epoch/project at dispatch; dropped pending
request cancellation; preview redaction without raw arguments; and exact
provider identity/grant binding.

The server unit suite exercises these cases. `scripts/check-runtime-peer.py`
also checks allow, deny, timeout, malformed reply, disconnect and operator
revocation from separate decision processes. The external approval suite
checks that denial prevents backend planning/apply, that the driver rejects
approval prompts and retries, and that the server audit log records
`reason=provider-revoked` after an authenticated operator revocation. Signed
reference-host acceptance remains open.

The dedicated server exposes `POST /peer/operator/revoke` only behind its
loopback operator bearer. The closed body `{principal,installation}` selects
one live binding; revocation serializes with disconnect, clears pending
callbacks and withholds all of its capabilities so a pending decision denies
with `provider-revoked` without a human prompt. Repeated revocation or an
already disconnected/expired binding returns `409`, unknown or mismatched
bindings return `403`, and unauthenticated requests return `401`. Approval and
required review adapters are selected from the immutable launch configuration,
so revocation never removes a mandatory gate from later runs or newly created
sessions. The independent reference host exercises the pending denial plus
existing-session and new-session denials (`approval-revoked` and
`composition-revoked`).
