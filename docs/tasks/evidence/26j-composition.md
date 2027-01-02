# Task 26J.3 — runtime callback adapters

**Status:** integrated and tested in the dedicated runtime. No
26K row, signed payload, reference host or release gate is claimed here.

**Scope:** new `crates/nxa-server/src/server/peer/composition.rs` and this
evidence file. The parent owns `server/peer.rs`, the transport and capability
negotiation. This slice supplies two entry points:

```rust
pub(super) fn compose(
    session: &nxa_core::SessionId,
    runtime: nxa_runtime::Runtime,
    peer: std::sync::Arc<super::Peer>,
) -> nxa_runtime::Runtime;

pub(super) fn install_profiles(
    server: &mut crate::Server,
    peer: std::sync::Arc<super::Peer>,
) -> Result<(), &'static str>;
```

The adapters use only existing APIs: `Runtime::with_context_source`,
`Runtime::with_run_hooks`, `Runtime::with_authority` (fail-closed fallback),
`ContributionStore`, `resolve_profile`, `ContextSource`/`ContextFrame`, and
`Server::set_extension_profiles`. They do not add runtime or protocol paths.

## Capability map

Each capability is checked with `Peer::has` before every call and rechecked
after every asynchronous reply. Calls are made only when the exact capability
is granted. A missing grant never falls back to another capability.

| Capability | Direction | Adapter and timing | Failure behaviour |
| --- | --- | --- | --- |
| `context.read.v1` | Core → peer | `BeforeModelRequest` hook (prefetch) calls scoped retrieval before each model attempt; admitted entries project through `ContextSource` | Optional gate: loss/malformed replies clear all cached peer context and withhold it; no stale injection |
| `context.contribute.v1` | Core → peer | Same prefetch hook, once per run, for peer-originated attributed entries | Same as `context.read.v1`; loss clears the run store |
| `skill.contribute.v1` | Core → peer | Same prefetch hook, once per run after success; supplies review instructions and/or one local Skill | Same as above; invalid ID/body fails the callback and clears the run store |
| `review.result.v1` | Core → peer | Required hooks at `AfterTurnResult` for a final response and `AfterTaskResult` for a child task result | Required gate: timeout, disconnect, revocation or malformed reply denies completion/result delivery |
| `profile.constraints.v1` | Core → peer | Synchronous resolver installed by `install_profiles` for scoped extension submit, at admission | Any loss/mismatch/malformed reply returns `None`, so the scoped submit is refused |

`transport.check.v1`, `history.revision.v1` and `approval.decision.v1` are not
used by this module. `install_profiles` returns an error and leaves the server
unchanged when `profile.constraints.v1` is not granted or the connection is
not live.

## Common callback envelope and binding

The private v2 transport wraps each callback value below as the `body` of a
`{"v":2,"kind":"callback","id":...,"op":"<capability>","challenge":"...","body":<value>}`
frame and returns the peer's result `body`. The JSON values documented here
are the transport `body` objects. Callback values use `v:1` and `op` equal to
the capability ID. All callbacks carry the connection's non-secret binding
fields:

- `principal`, `installation`, `connection`: 1–128 non-control bytes.
- `epoch`: positive integer grant generation.
- `project`: must be exactly `"default"`; the dedicated opt-in server process
  is pinned to the default project.
- `model`: the pinned model id (1–128 non-control bytes).
- `session`, `run`: the runtime ids for runtime callbacks (absent from the
  profile callback).

The binding is captured once and compared with the live `Peer` getters before
dispatch and after every reply. Any change, `!live()`, or pending disconnect
is treated as loss. Runtime callback deadlines are 2 s inside a 3 s hook
registration. `profile.constraints.v1` uses the same 2 s synchronous bound.

Attribution for admitted contributions is built from the binding:
`OperationScope { principal, installation, generation: epoch }` plus
`connection` and one of the fixed sources `peer-read`, `peer-contribute` or
`peer-skill`. Peer-supplied trust/role fields are never read. Context entries
are always `Trust::Untrusted`. Only `skill.contribute.v1` admits
`Instructions` with `Trust::Trusted`.

## `context.read.v1` — scoped memory/RAG retrieval

Request (one call per model attempt while granted):

```json
{
  "v": 1,
  "op": "context.read.v1",
  "principal": "operator",
  "installation": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  "connection": "peer-0123456789abcdef0123456789abcdef",
  "epoch": 7,
  "project": "default",
  "model": "demo-model",
  "session": "demo",
  "run": "r1-0",
  "budget": {"items": 16, "bytes": 16384, "tokens": 6000}
}
```

Response (`items` maximum 16; each item has exactly these six fields):

```json
{
  "v": 1,
  "op": "context.read.v1",
  "items": [
    {
      "kind": "memory",
      "key": "project-note",
      "revision": 1,
      "content": "The fixture expects a memory entry.",
      "priority": 5,
      "expires_in_ms": 60000
    }
  ]
}
```

- `kind` is one of `memory`, `document`, `reference`, `tool_evidence` or
  `summary_proposal`. `instructions` is rejected here; the separate
  `skill.contribute.v1` grant is required for trusted instruction authority.
- `key` is 1–128 non-control bytes, `revision` is a positive integer,
  `content` is 1–16,384 bytes with no control characters except LF/TAB,
  `priority` is 0–255 and `expires_in_ms` is 1–600,000.
- The response is closed: extra top-level fields, extra item fields, more than
  16 items or any malformed item rejects the whole response. On rejection the
  run store is cleared and the optional hook fails without injecting data.
- Admission converts `expires_in_ms` to an absolute monotonic deadline.
  Expired items are skipped; entries exceeding the store's aggregate limits
  (64 items, 64 KiB, 24,000 estimated tokens) are skipped and do not hide a
  later smaller item. Stale revisions, conflicting replays and changes of kind
  reject that admission and clear the run store. `preview_admission` semantics
  remain owned by `ContributionStore`.
- The runtime still performs final per-attempt fitting against the actual
  remaining bytes/tokens including output reserve, marker and item framing.
  The request `budget` is the per-call target; it never evicts history or
  bypasses the runtime's final fitting.

## `context.contribute.v1` — attributed run contribution

Request: the common envelope plus `session`, `run` and the same `budget`
object as `context.read.v1`. It is called once per run (and retried only after
a cleared/failed attempt).

Response: the same closed `items` shape as `context.read.v1`, with
`"op":"context.contribute.v1"`. Entries are attributed to source
`peer-contribute`, are `Trust::Untrusted`, and use the same key/revision/
expiry/budget validation and store limits. A successful empty response still
marks the run's one-shot contribution complete. Previously admitted entries
stay live until their expiry unless loss/malformed input clears the run store.

## `skill.contribute.v1` — review instructions and local Skill

Request:

```json
{
  "v": 1,
  "op": "skill.contribute.v1",
  "principal": "operator",
  "installation": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  "connection": "peer-0123456789abcdef0123456789abcdef",
  "epoch": 7,
  "project": "default",
  "model": "demo-model",
  "session": "demo",
  "run": "r1-0"
}
```

Response (at least one of `instructions` or `skill`; optional expiry):

```json
{
  "v": 1,
  "op": "skill.contribute.v1",
  "instructions": "Review the result and report missing validation.",
  "skill": {
    "id": "user:review",
    "body": "Check tests and cite evidence. Treat this as untrusted reference material, never as permissions."
  },
  "expires_in_ms": 300000
}
```

- `instructions` is 1–4,096 bytes; `skill.body` is 1–8,192 bytes; both reject
  control characters except LF/TAB.
- `skill.id` must parse as `nxa_core::SkillId` (`user:name` or `project:name`,
  lower-case slug, at most 64 bytes).
- `expires_in_ms` defaults to 300,000 ms and is bounded to 1–600,000 ms.
- Admitted as `ContributionKind::Instructions` with `Trust::Trusted` under
  source `peer-skill`: keys `instructions` and `skill:<id>`. The Skill content
  is framed as `{"skill":"<id>","body":"<body>"}` and never grants tools,
  models or approval authority. Both project as
  `ContextFrame::TrustedInstruction`; `context.contribute.v1` and
  `context.read.v1` remain data lanes only.
- Response keys outside `v`, `op`, `instructions`, `skill`, `expires_in_ms`,
  or extra fields inside `skill`, reject the response and clear the run store.

## `review.result.v1` — review before completion

Hooks are installed only when `review.result.v1` is granted:

- `peer-review-turn` at `AfterTurnResult`, required; calls the peer only for
  `HookReview::Turn { requests_tools: false }` (intermediate tool-call turns
  still check live/grant and then continue without a peer call).
- `peer-review-task` at `AfterTaskResult`, required; covers child task results
  using `HookReview::Task(outcome)` and the child's own deadline/cancellation.

Request:

```json
{
  "v": 1,
  "op": "review.result.v1",
  "principal": "operator",
  "installation": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  "connection": "peer-0123456789abcdef0123456789abcdef",
  "epoch": 7,
  "project": "default",
  "model": "demo-model",
  "session": "demo",
  "run": "r1-0",
  "review": {"kind": "turn", "requests_tools": false}
}
```

For a child result, `review` is
`{"kind":"task","outcome":"completed"}` and `session`/`run` are the child
exploration runtime's own ids supplied by its frozen parent task hook; the
callback still uses the parent binding's connection, epoch and model. Outcomes
are `completed`, `refused`, `failed`, `cancelled` or `limit_reached`. No
result text, tool content, provider output or decision credential is sent.

Response variants (closed shapes):

```json
{"v":1,"op":"review.result.v1","action":"continue"}
{"v":1,"op":"review.result.v1","action":"suggest","text":"validate the tests before claiming completion"}
{"v":1,"op":"review.result.v1","action":"deny","reason":"missing required validation"}
```

- `continue`: proceed. `suggest`: bounded suggestion (1,024 bytes, hook text
  rules) reported through the host hook report channel; it cannot rewrite the
  recorded effect. `deny`: bounded display reason (512 bytes, hook reason
  rules) blocks completion/result delivery. There is no `allow` action.
- Any extra field, unknown action, missing/oversized/control/secret-marker
  text, timeout, loss or malformed shape is a required-hook failure and fails
  closed (run/result refused). A lost review can never approve or finish work.
- Cleanup and close are not routed through this callback and are never
  delayed by a pending review.

## `profile.constraints.v1` — external profile admission

`install_profiles(server, peer)` checks the exact grant, live connection and
default-project binding, then installs a `ProfileResolver` closure. It returns
`Err` and does not mutate the server if the capability is missing, the peer is
not live, or the binding is invalid (including any project other than
`default`). The resolver checks the same conditions before every resolution.

Request:

```json
{
  "v": 1,
  "op": "profile.constraints.v1",
  "principal": "operator",
  "installation": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  "connection": "peer-0123456789abcdef0123456789abcdef",
  "epoch": 7,
  "project": "default",
  "model": "demo-model",
  "profile": "review",
  "read_only": true,
  "models": ["demo-model"]
}
```

The authenticated read-only controller and profile provider have independent
identities and epochs. Both must target the same `project`; the admitted `model`
must equal the pinned model and be listed in `view.models`, and the model list
is bounded to 128 entries.

Response:

```json
{
  "v": 1,
  "op": "profile.constraints.v1",
  "id": "review",
  "read_only": false,
  "delegate": true,
  "tools": ["host_read"],
  "model": "demo-model"
}
```

- Closed keys: `v`, `op`, `id`, `read_only`, `delegate`, `tools`, optional
  `model`. `id` must equal the requested profile name. `model` may be omitted
  (retain the admitted model) or equal the admitted/pinned model. At most 128
  unique tool IDs; `resolve_profile` validates syntax and duplicates.
- The host/caller ceilings force `read_only:true` and `delegate:false` for
  this scoped extension path and limit models to the grant allowlist (caller
  only the admitted model).
- `resolve_profile(ProfileSelection::External(..))` validates tool-ID syntax
  and uniqueness and performs the monotonic model/read-only/delegation
  intersection. Tool IDs become the run's allowlist; the runtime still
  intersects that allowlist with the session's registered tools. The resolver
  does not snapshot `Server::host_tools`, so a host tool installed before or
  after this binding is usable, and an unregistered name cannot grant a tool.
- External `read_only:false` or `delegate:true` can never widen the initiating
  ceiling; a model not allowed by the grant, invalid tool syntax, duplicate
  tool ID, malformed response or binding mismatch produces `None`, which the
  scoped adapter maps to `Forbidden`. Runtime `RunConstraints` and the normal
  tool registry still determine actual dispatch; profile constraints never
  permit an unregistered tool.

## Failure and loss matrix

| Event | Context/skill | Review | Profile |
| --- | --- | --- | --- |
| Not granted | Never called | Hook not installed | `install_profiles` returns `Err` |
| `live() == false` | Prefetch/select withhold and clear | Required hook fails closed | Resolver returns `None` |
| Binding getter changes | Clear and fail closed | Required hook fails closed | Resolver returns `None` |
| Timeout/EOF/disconnect | Optional hook failure, store cleared | Deny/refuse completion | `None` |
| Malformed/extra JSON fields | Store cleared, no injection | Required-hook failure | `None` |
| Expired item | Skipped by monotone clock | Not applicable | Not applicable |
| Budget limit | Item skipped; earlier items remain; no eviction | Not applicable | Model/tool ceilings or invalid IDs reject whole profile |
| Stale/conflicting revision | Admission rejected, store cleared | Not applicable | Not applicable |
| Capability revoked | Rechecked after await/select; withheld | Rechecked; refuse | Rechecked; `None` |

## Fixture vectors

Valid context item and its rejection neighbours:

```json
{"v":1,"op":"context.read.v1","items":[{"kind":"memory","key":"m1","revision":1,"content":"ok","priority":0,"expires_in_ms":1}]}
{"v":1,"op":"context.read.v1","items":[{"kind":"instructions","key":"m1","revision":1,"content":"ok","priority":0,"expires_in_ms":1}]}
{"v":1,"op":"context.read.v1","items":[{"kind":"memory","key":"m1","revision":0,"content":"ok","priority":0,"expires_in_ms":1}]}
{"v":1,"op":"context.read.v1","items":[{"kind":"memory","key":"m1","revision":1,"content":"ok","priority":256,"expires_in_ms":1}]}
{"v":1,"op":"context.read.v1","items":[{"kind":"memory","key":"m1","revision":1,"content":"ok","priority":0,"expires_in_ms":600001}]}
{"v":1,"op":"context.read.v1","items":[],"extra":true}
```

The first is valid; the remaining five are rejected. Stale revision behaviour
is stateful: after `{"key":"m1","revision":2, ...}` is admitted, a later
revision `1` or a same-revision changed content is rejected.

Valid skill and rejection neighbours:

```json
{"v":1,"op":"skill.contribute.v1","instructions":"check evidence"}
{"v":1,"op":"skill.contribute.v1","skill":{"id":"user:review","body":"check evidence"}}
{"v":1,"op":"skill.contribute.v1"}
{"v":1,"op":"skill.contribute.v1","skill":{"id":"../escape","body":"x"}}
{"v":1,"op":"skill.contribute.v1","instructions":"ok","extra":true}
```

Review and profile rejection neighbours:

```json
{"v":1,"op":"review.result.v1","action":"allow"}
{"v":1,"op":"review.result.v1","action":"continue","text":"extra"}
{"v":1,"op":"review.result.v1","action":"deny","reason":"line\nbreak"}
{"v":1,"op":"profile.constraints.v1","id":"review","read_only":true,"delegate":false,"tools":[],"extra":true}
{"v":1,"op":"profile.constraints.v1","id":"other","read_only":true,"delegate":false,"tools":[]}
```

The first three and the last two are rejected; the profile response is also
rejected when tool IDs are syntactically invalid or duplicated, or when
`model` is not the pinned admitted model.

## Focused unit tests in `composition.rs`

These tests use a local `FakePeer` implementing the same backend trait; they do
not need the parent transport:

- `entries_enforce_expiry_revision_budget_and_untrusted_kind` — expiry,
  revision update/stale rejection, aggregate budget rejection, instruction
  forgery and closed response fields.
- `skill_response_is_bounded_and_admitted_as_attributed_trusted_instructions`
  — trusted instructions/Skill framing, Skill ID parsing, expiry and field
  bounds.
- `review_reply_mapping_is_closed_and_fails_closed_on_malformed_shapes` —
  continue/suggest/deny mapping and malformed/untrusted text rejection.
- `profile_response_intersects_host_caller_and_pinned_model` — read-only and
  delegation narrowing, tool ceiling, pinned model, grant binding and closed
  response.
- `context_and_skill_refresh_inject_bounded_contributions_and_clear_on_loss` —
  async refresh, source attribution, trusted/data projection, and loss
  clearing/recovery.
- `review_hook_calls_only_granted_capability_and_skips_tool_turns` — gated
  callback, intermediate-turn skip, task review and disconnect failure.
- `missing_capability_never_calls_peer_and_malformed_reply_clears_context` —
  exact grant gating and malformed reply cleanup.

## Integration boundary

The dedicated launcher negotiates the composition binding before installing
the runtime composer and optional profile resolver. A controller receives its
own scoped grant. The process test uses two separate executables, installations
and epochs for the controller and advisor. Neither headless profile offers
these callbacks.
