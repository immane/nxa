# Task 26J.3 — public provider and tool/backend callback adapters

**Status:** integrated and tested in the dedicated runtime.
No 26K row, signed payload, reference host or release gate is claimed here.

**Scope:** new `crates/nxa-server/src/server/peer/ports.rs` and this evidence
file. The parent owns `server/peer.rs`, the private transport and capability
negotiation. This slice supplies:

```rust
pub(super) fn install(
    server: &mut crate::Server,
    peer: std::sync::Arc<super::Peer>,
    config: &serde_json::Value,
) -> Result<(), &'static str>;
```

The adapters use only the real `Server::set_host_provider` and
`Server::set_host_tools` installation points. `config` is the operator-owned,
closed object described below. Nothing is read from workspace files, user
configuration, Plugin v2, MCP, the environment or the peer.

Both core port traits are synchronous. Every callback therefore uses the
bounded synchronous `Peer::call` boundary; `Peer::call_async` is available in
the transport but no path in this slice runs on an async executor. A callback
body is an action object; the transport envelope owns `v:2`, `kind`, `id`,
`op` and `challenge`. No connection principal, installation, grant token,
operator bearer, credential value or credential reference is placed in a
callback body.

## Runtime scope and trust boundary

This adapter is only for a dedicated runtime server whose operator explicitly
selects a trusted peer for the workload. The private launcher selects the
installation, project, model and binding. A port cannot select another model,
provider, session, project, tool classification, execution backend or
connection. Provider and tool registrations are pinned at install time and
never replaced from peer data.

`provider.stream.v1`, `tool.invoke.v1` and `backend.execute.v1` are each
required separately through `Peer::has` before install and again before and
after every callback, together with `Peer::live`. Loss, revoke, timeout,
malformed data or a cancelled/deadline context fails closed. There is no
native provider, configured provider, built-in tool, Plugin v2 or MCP
fallback.

## Closed operator configuration

Each port binding supplies exactly one section: `provider` or `tools`.
The following two examples belong to separate bindings. Unknown keys, wrong types,
missing fields and duplicate JSON keys (already refused by the transport
parser) are rejected. All error strings returned by `install` are static;
raw configuration or peer data is never echoed.

```json
{
  "provider": {
    "id": "mock",
    "model": "m",
    "timeout_ms": 30000
  }
}
```

```json
{
  "tools": {
    "backend": "peer-backend",
    "timeout_ms": 30000,
    "entries": [
      {
        "id": "peer_read",
        "description": "Read through the trusted peer",
        "input_schema": {
          "type": "object",
          "properties": {"path": {"type": "string"}},
          "additionalProperties": false
        },
        "access": "read",
        "capability": "tool.invoke.v1"
      }
    ]
  }
}
```

### `provider` (optional)

Exactly `id`, `model` and optional `timeout_ms`:

| Field | Rule |
| --- | --- |
| `id` | 1–128 non-control bytes, not starting with `@`; passed to `Server::set_host_provider` |
| `model` | 1–128 non-control bytes; the exact model binding for that provider |
| `timeout_ms` | integer 100–60,000, default 30,000; upper bound for one invocation |

A `--peer-runtime` operator binding must set `provider.id` and
`provider.model` equal to the launch document's top-level `provider` and
`model`; the parent launcher enforces the same binding after installation.
The provider is installed under `provider.stream.v1`; the registration is
rejected if the peer does not grant that capability, is not live, or if
`Server::set_host_provider` refuses the ID/model (for example a configured
provider collision or reserved namespace).

### `tools` (optional)

Exactly `backend`, `entries` and optional `timeout_ms`:

| Field | Rule |
| --- | --- |
| `backend` | 1–64 ASCII letters, digits, `_`, `-` or `.`; reported as the host backend label |
| `timeout_ms` | integer 100–60,000, default 30,000; upper bound for one invocation |
| `entries` | array of 1–32 tool definitions |

Each entry is a closed object with exactly these five keys:

| Field | Rule |
| --- | --- |
| `id` | 1–64 ASCII letters, digits, `_` or `-`; unique within `entries`; registered at revision `0` |
| `description` | `ToolSpec` description, 1–1024 bytes |
| `input_schema` | JSON object root, serialized as the `ToolSpec` schema, at most 65,536 bytes |
| `access` | **required** explicit classification: `read`, `mutation` or `process` |
| `capability` | `tool.invoke.v1` or `backend.execute.v1` |

Missing, `unknown`, inferred or peer-supplied access is rejected; the
classification comes only from this operator object and is attached with
`ToolRegistration::classified`. The peer never supplies a tool spec,
description, schema, access class, evidence class or approval preview at
runtime. All entries install together through one `Server::set_host_tools`
call in configuration order; the backend label is shared. The peer must
grant each distinct capability used by the entries and be live before
installation.

`install` validates the complete configuration and capability set before
calling the server. If `Server::set_host_provider` or `Server::set_host_tools`
then rejects the server-side condition (for example disabled tools mode or a
configured-ID collision), `install` returns a static error and the dedicated
launcher treats startup as refused. The adapters themselves perform no I/O
outside `Peer::call`.

For the parent `--peer-runtime` launcher, the `ports` value is this object
for each provider or tools binding. A minimal two-binding excerpt:

```json
{
  "provider": "mock",
  "model": "m",
  "bindings": [
    {
      "principal": "provider-peer",
      "installation": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
      "epoch": 11,
      "executable": "/opt/nxa-test/provider-peer",
      "capabilities": ["provider.stream.v1"],
      "ports": {"provider": {"id": "mock", "model": "m"}}
    },
    {
      "principal": "tools-peer",
      "installation": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
      "epoch": 12,
      "executable": "/opt/nxa-test/tools-peer",
      "capabilities": ["tool.invoke.v1", "backend.execute.v1"],
      "ports": {
        "tools": {
          "backend": "peer-backend",
          "entries": [{
            "id": "peer_read",
            "description": "Read through the trusted peer",
            "input_schema": {"type": "object"},
            "access": "read",
            "capability": "tool.invoke.v1"
          }]
        }
      }
    }
  ]
}
```

The provider binding's `ports.provider.id`/`model` must match the launch
document's top-level `provider`/`model`, as the parent launcher rechecks the
installed host provider registration.

## Callback timing, bounds and failure behaviour

- Every `peer.call` receives a positive timeout no larger than 500 ms and no
  larger than the remaining effective invocation deadline. The effective
  deadline is `min(context.deadline(), start + timeout_ms)`; the legacy
  context's missing live deadline is still bounded by `timeout_ms`.
- `open`, `pull` and `close` callbacks must return promptly. A `pull` may
  explicitly return `pending`; the adapter waits 20 ms and polls again while
  checking context cancellation/deadline. A blocked or lost callback is not
  retried: `None` from `Peer::call` fails closed. Cleanup `close` is attempted
  with its own 500 ms bound even after cancellation, timeout or protocol
  failure.
- Context cancellation and deadline are checked before and after every
  callback and between chunk events/polls. A normal successful stream or tool
  result requires the final `close` acknowledgement; a close loss turns an
  otherwise complete result into a failure with unknown or no claimed tool
  effect.
- Every request and result is a closed JSON object; extra fields, wrong
  types, non-integral counters, duplicate keys, unknown event/tool/status
  values and malformed IDs are rejected. No payload may serialize above
  512 KiB; larger requests/results fail closed with `resource-limit`.
- No callback body carries a credential reference, operator bearer,
  `ConnectionGrant` token or environment. Provider requests omit
  `ProviderContext.credential` and host context-management policy. Logger
  output never includes callback bodies. Error messages are static except the
  bounded peer provider failure message, which passes `AgentError::new`'s
  length and secret-marker validation.

Common enum labels:

- execution status: `succeeded`, `failed`, `denied`, `cancelled`, `timed_out`,
  `interrupted`
- effect: `not_started`, `known_not_applied`, `known_applied`, `unknown`
- evidence (host-outgoing only): `host_observed`, `plugin_reported`,
  `uncertain`
- finish reason: `stop`, `tool_calls`, `output_limit`, `refusal`, `incomplete`
- usage finality: `provisional`, `final`
- retry guidance: `do_not_retry`, `retry_after_backoff`, `safe_to_retry`
- error category: the stable kebab labels `invalid-input`,
  `unsupported-capability`, `authentication`, `permission-denied`,
  `rate-limited`, `protocol`, `timeout`, `cancelled`, `resource-limit`,
  `unavailable`, `tool-failure`, `storage-failure`, `uncertain-outcome`,
  `internal`

## Provider callback: `provider.stream.v1`

`ProviderPort` reports text, streaming, tool-call and usage-reporting
capabilities, no structured output, and no claimed context/output bounds.
Streaming is genuinely incremental: provisional events are delivered to the
sink as chunks arrive; `ToolCallReady` candidates and terminal events are
withheld from the sink and returned only in the final batch. Adapter identity
is `peer-provider-v1`; continuation scope is the profile name.

### Pull protocol

The peer keeps stream state under an opaque `stream` ID (1–64 ASCII letters,
digits, `_` or `-`). The transport wraps each body in a callback envelope
such as
`{"v":2,"kind":"callback","id":1,"op":"provider.stream.v1","challenge":"0123456789abcdef0123456789abcdef","body":{...}}`;
the fixtures below show the `body` object only, and a peer result uses the
matching `id`/`challenge` with the returned `body`.

Engine → peer:

```json
{"action":"open","request":{"run":"run-1","turn":"turn-1","session":"session-1","profile":"profile-a","output_budget_bytes":1024,"max_output_tokens":512,"reasoning_effort":"low","enabled_tools":[{"name":"peer_probe","revision":0}],"tool_definitions":[{"name":"peer_probe","revision":0,"description":"Peer probe","schema":"{\"type\":\"object\",\"properties\":{},\"additionalProperties\":false}"}],"instructions":{"agent":"agent instructions","environment":"environment instructions"},"context_note":"","conversation":[{"type":"user_text","text":"hello"}],"continuation":{"adapter":"peer-provider-v1","scope":"profile-a","bytes_hex":"010203"}}}
{"action":"pull","stream":"stream-1"}
{"action":"close","stream":"stream-1"}
```

Peer → engine (`open` result must be exactly `stream`; `close` must
acknowledge the same stream with `closed:true`):

```json
{"stream":"stream-1"}
{"stream":"stream-1","pending":true}
{"stream":"stream-1","events":[{"type":"text_delta","item_key":"item-1","text":"hel"}],"done":false}
{"stream":"stream-1","events":[{"type":"text_delta","item_key":"item-1","text":"lo"},{"type":"turn_finished","reason":"stop","usage":{"input_tokens":3,"output_tokens":4,"cache_read_input_tokens":null,"cache_write_input_tokens":null,"finality":"final"},"continuation":null}],"done":true}
{"stream":"stream-1","closed":true}
```

Rules:

- A chunk has at most 64 events. Across one invocation the adapter bounds
  the returned batch to 4,096 events and the same 2 MiB aggregate payload
  ceiling used by the runtime provider batch validator. Exact payload bytes
  are counted per event (identities, text, reasoning, candidate arguments,
  continuation bytes and failure diagnostics).
- Exactly one terminal event (`turn_finished` or `failed`) must be the last
  event of the last chunk, and it must arrive in a chunk with `done:true`.
  `done:true` without a terminal, a terminal with `done:false`, or any event
  after a terminal fails closed with `protocol`.
- `pending:true` is allowed for a slow peer and is not a stream failure. A
  chunk with an empty `events` array and `done:false` is treated as pending.
- The `close` acknowledgement is required on success. On cancellation/timeout/
  failure after a stream ID was received, `close` is still attempted once
  with the cleanup bound; its failure cannot turn the failure into success.
- Cancellation or deadline maps to `ProviderEvent::Failed` with category
  `cancelled` or `timeout`; loss maps to `unavailable`; malformed chunks or
  close replies map to `protocol`; size limits map to `resource-limit`. A
  malformed `open` reply has no stream ID to close.
- Host-outgoing `reasoning_effort` is `none`, `low` or `null`.
  `continuation` is `null` or `{adapter, scope, bytes_hex}` with lowercase
  hex; decoded continuation bytes are bounded by
  `MAX_CONTINUATION_BYTES` (65,536). Unknown keys are rejected.

### Provider request conversation items

Each item is a closed object discriminated by `type`:

| `type` | Fields |
| --- | --- |
| `user_text` | `text` |
| `user_image` | `text` (`string` or `null`), `images:[{mime,base64}]` |
| `child_completion` | `parent`, `job`, `status` (child status kebab label), `text`, `truncated`, `follow_up`, `usage` (`usage` or `null`) |
| `assistant_text` | `item_key`, `text`, `reasoning` (`string` or `null`) |
| `assistant_call` | `item_key`, `provider_ref`, `call:{run,turn,call,tool:{name,revision},arguments_json}`, `reasoning` (`string` or `null`) |
| `assistant_denied_call` | `call`, `candidate:{item_key,provider_ref,tool,arguments_json}`, `reasoning` (`string` or `null`) |
| `assistant_reasoning` | `reasoning` |
| `tool_result` | `call`, `item_key`, `provider_ref`, `tool:{name,revision}`, `outcome:{status,effect,evidence,content,truncated}` |

`enabled_tools` and `tool_definitions` use `{name, revision}`; tool
definitions additionally carry `description` and the object-root `schema`
string. The request object contains exactly `run`, `turn`, `session`,
`profile`, `output_budget_bytes`, `max_output_tokens`, `reasoning_effort`,
`enabled_tools`, `tool_definitions`, `instructions:{agent,environment}`,
`context_note`, `conversation` and `continuation`. Any bytes beyond 512 KiB
for the whole callback body fail before `open`.

### Provider response events

Each event is a closed object discriminated by `type`:

```json
{"type":"text_delta","item_key":"item-1","text":"hello"}
{"type":"reasoning_delta","text":"thinking"}
{"type":"tool_call_delta","item_key":"call-1","assembled_bytes":12}
{"type":"tool_call_ready","item_key":"call-1","provider_ref":"ref-1","tool_name":"peer_read","arguments_json":"{\"path\":\"README.md\"}"}
{"type":"usage","usage":{"input_tokens":3,"output_tokens":4,"cache_read_input_tokens":null,"cache_write_input_tokens":null,"finality":"provisional"}}
{"type":"retrying","attempt":1,"max_attempts":2,"delay_seconds":1,"category":"rate-limited"}
{"type":"turn_finished","reason":"stop","usage":{"input_tokens":3,"output_tokens":4,"cache_read_input_tokens":null,"cache_write_input_tokens":null,"finality":"final"},"continuation":null}
{"type":"failed","error":{"category":"rate-limited","retry":"retry_after_backoff","message":"upstream busy"}}
```

- `turn_finished` requires final usage and may include `continuation`
  (`{adapter, scope, bytes_hex}` or `null`). `usage` always has all five
  counters (nullable unsigned integers) and `finality`.
- `retrying` requires `1 <= attempt <= max_attempts <= 64` and
  `delay_seconds <= 3600`.
- `failed` is a terminal peer-reported failure; its error message is
  bounded by `AgentError::new` (1–1024 bytes, secret markers rejected).
- `tool_call_ready` is never sent to the streaming sink; candidates remain
  proposals until runtime admission. No peer event grants permissions.

## Tool and remote-backend callbacks: `tool.invoke.v1` / `backend.execute.v1`

Each configured tool entry chooses one capability for its callbacks; the
same pull protocol and outcome schema apply to both. The adapter pins the
configured `ToolSpec`, explicit `ToolAccess`, backend label and capability.
`ToolPort::describe` always returns the pinned spec; `availability` is
`revocable` while live and granted and `revoked` otherwise; `backend_state`
is `ready` only while live and granted and `unavailable` otherwise;
`bind_dispatch_scope` returns the unchanged runtime scope only while live and
granted (otherwise `None`); `approval_preview` is always `None` and
`allows_run_approval` is false. The peer cannot change any of these.

The peer reports outcome `status`/`effect`/`content`/`truncated`; the host
always assigns `Evidence::PluginReported` (an extra `evidence` field is
rejected). `denied` with a non-`not_started` effect, invalid enum labels,
wrong tool/revision, oversized content or extra fields fail closed. The
valid outcome is bounded by the runtime context's output budget.

### Pull protocol

Engine → peer (`open` carries the exact admitted call and approved scope):

```json
{"action":"open","backend":"peer-backend","tool":"peer_read","revision":0,"call":{"run":"run-1","turn":"turn-1","call":"call-1","tool":{"name":"peer_read","revision":0},"arguments_json":"{\"value\":\"x\"}"},"scope":"project-read","output_budget_bytes":4096,"timeout_ms":29999}
{"action":"pull","handle":"handle-1"}
{"action":"close","handle":"handle-1"}
```

Peer → engine (`handle` is 1–64 ASCII letters, digits, `_` or `-`):

```json
{"handle":"handle-1"}
{"handle":"handle-1","pending":true}
{"handle":"handle-1","outcome":{"tool":"peer_read","revision":0,"status":"succeeded","effect":"known_applied","content":"ok","truncated":false}}
{"handle":"handle-1","closed":true}
```

Rules and failure mapping:

- The `open` result must contain only `handle`; `pull` contains either only
  `handle` and `pending:true`, or only `handle` and `outcome`; `close`
  acknowledges the same handle with `closed:true`. A successful outcome
  requires the `close` acknowledgement.
- Pre-dispatch cancellation returns `cancelled`/`not_started`/`host_observed`;
  pre-dispatch deadline returns `timed_out`/`not_started`/`host_observed`;
  missing live peer or grant returns `denied`/`not_started`/`host_observed`.
  No callback is made in those cases.
- Once `open` may have been sent, cancellation maps to
  `cancelled`/`unknown`/`uncertain`, deadline to
  `timed_out`/`unknown`/`uncertain`, protocol/malformed replies to
  `interrupted`/`unknown`/`uncertain`, and callback loss or failed close to
  `interrupted`/`unknown`/`uncertain`. Cancellation, timeout or loss after
  `open` attempts one bounded `close` when the peer is still live and
  granted; no completion, rollback or applied effect is inferred from that
  attempt.
- `open` includes the remaining monotonic deadline as `timeout_ms` (at least
  1, at most the configured `timeout_ms`); it is informational for the peer,
  and the host's deadline and cancellation always win.
- Invalid extra fields, including `evidence`, are rejected as closed-shape
  violations. Peer-failure content is never treated as host-observed
  evidence or as authority.

## Failure summary

| Condition | Provider result | Tool outcome |
| --- | --- | --- |
| Pre-cancelled context | `failed(cancelled)`, no callback | `cancelled/not_started/host_observed`, no callback |
| Pre-dispatch deadline | `failed(timeout)`, no callback | `timed_out/not_started/host_observed`, no callback |
| Peer not live or capability not granted | `failed(unavailable)`, no callback | `denied/not_started/host_observed`, no callback |
| `open`/`pull` callback `None` after dispatch | `failed(unavailable)` (close attempted if a stream ID was received) | `interrupted/unknown/uncertain` (close attempted if a handle was received) |
| Cancelled after dispatch | `failed(cancelled)` (close attempted if a stream ID was received) | `cancelled/unknown/uncertain` (close attempted if a handle was received) |
| Deadline after dispatch | `failed(timeout)` (close attempted if a stream ID was received) | `timed_out/unknown/uncertain` (close attempted if a handle was received) |
| Malformed reply or invalid closed shape | `failed(protocol)` (close attempted if a stream ID was received) | `interrupted/unknown/uncertain` (close attempted if a handle was received) |
| Payload/chunk/batch bound exceeded | `failed(resource-limit)` | `failed/not_started/host_observed` (pre-open) or `interrupted/unknown/uncertain` |
| Successful terminal but `close` lost/malformed | `failed(unavailable)` or `failed(protocol)` | `interrupted/unknown/uncertain` |

## Fixture classes exercised by unit tests in `ports.rs`

The offline unit tests cover:

- Closed config: valid provider/tools arrangements, optional sections, all
  three explicit access labels and both tool capabilities; rejection of
  unknown fields, missing/`unknown` access, bad capability, duplicate IDs,
  empty entries, bad backend label, reserved/bad provider IDs and timeout
  bounds.
- Provider: pull chunks delivered incrementally to the sink while candidates
  and terminal stay out of the sink; pending poll; exact open/pull/close
  action sequence and callback/deadline bounds; required close ack; peer
  `failed` terminal error mapping; loss, close failure and malformed chunk
  fail closed; prompt cancellation sends one close; pre-cancel/unsupported
  make no callbacks; credential reference is absent from the encoded
  request.
- Tool/backend: both `tool.invoke.v1` and `backend.execute.v1`; explicit
  host evidence (`plugin_reported`) and budget truncation; extra/invalid
  fields rejected fail closed; loss, malformed outcome and close failure map
  to uncertain effects; prompt cancellation runs cleanup; connection loss
  stops further dispatch and makes the tool unavailable without a close
  callback; pre-dispatch cancellation/unsupported/mismatched identity make no
  callbacks.

`ports::install` receives the `ports`
value of a provider or tools binding in `--peer-runtime`; a provider binding's
`ports` object supplies `provider.id`/`provider.model` matching the launch
document's top-level `provider`/`model`; the transport forwards the callback
`body` unchanged and returns the peer's result `body` object as the
`Peer::call` value.
