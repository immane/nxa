# Interactive stdio Protocol

Status: Draft contract, wire revision `1`. Implemented in `nxa-headless`;
the source installer and Unix CLI archive builder compile the TUI with
this transport only. Development builds that include the in-process backend
can select it with `--backend stdio`. This is the private pipe mapping of the
[command/event contract](03-command-events.md) between a terminal client
(the TUI) and its own interactive Headless child.
It is not a network API, a replacement for the HTTP/SSE mapping, or the
One-shot Mode report. See [task 17](../tasks/17-shared-engine-bootstrap.md).

The Task 24D stdio build (`session-tasks-internal`, macOS/Linux only) can
explicitly negotiate session-scoped command views with
`session.create-tasks` and `task.inspect`, as described below. It adds no
automatic completion, inbox/follow-up delivery or run adoption: commands are
collected explicitly with the existing `task` tool or `task.inspect`. Builds
without the feature, Windows and older builds advertise no task-view
capability and reject the new
operations; their `session.create` and `history.restore` behavior is unchanged.

Ordinary user steering is separate from task views and Helpers: every build
advertises `steer-v1`, and `steer` only stages bounded user text for the
currently active run that owns the named session. It starts no run, changes no
authority and never falls back to submit or queue.

## Process model

- The client starts the child itself and owns its lifetime. It resolves the
  executable by trusted path from its own installation: the sibling
  `nxa-headless` in the standalone layout, or its own executable with
  `headless --stdio` in the multicall candidate. It never uses a `PATH` search,
  port or running service.
- stdin carries client → child frames, stdout carries child → client frames
  only, and stderr carries redacted diagnostics only. Neither side writes
  terminal control sequences, banners or Rust `Debug` output to the protocol
  streams.
- The child never initializes terminal state, binds a listener or reads a TTY.
- The child uses the production Bootstrap with the TUI settings profile.
  Pipes are a lifecycle boundary, not authorization: the runtime still owns
  policy, approvals and grants.

Invocation:

```text
nxa-headless --stdio [--config FILE] [--base-config FILE] [--config-overlay FILE]...
                     [--tools-root DIR] [--strict-tools]
                     [--execution local|container] [--gateway-image REF] [--workload-image REF]
                     [--network enabled|disabled] [--history DIR|--history-default]
                     [--local-reasoning] [--diagnostics-log FILE|--diagnostics-default]
                     [--scripted-provider]
```

Omitting both history options requests an ephemeral child. `--history DIR`
selects an explicit store; `--history-default` uses the child's own platform
default history directory (the same one the in-process TUI uses) and is the
form the TUI passes, so the client does not need session-storage path helpers.
The options are mutually exclusive. A requested store that cannot be opened
fails startup. On macOS and Linux the writer lease is per session. With
history enabled, `session.create.project_root` must resolve to the launch
workspace; it cannot select a different tools root for the same history.
Ephemeral sessions retain their existing per-session override behavior.
`--scripted-provider` is test-only and accepted only by standalone
`nxa-headless` builds compiled with fixture/testing support; release binaries
reject it as a usage error. In testing builds it allows `session.create`
without a model to use the scripted offline provider. Without
the flag, `session.create` without a model still succeeds. A workspace session
can later receive an explicit `submit.model` after onboarding. Without a
resolved selection, `submit` is rejected with a static error whose message is
`no model configured: add a model`; no run starts. A live selection never
falls back to a scripted run, and there is no simulated conversation fallback.
Usage errors exit `2` before any frame is written.

`--execution container` runs each session's tools in the child-owned container
environment instead of the local workspace. It requires `--tools-root`, the
development tool policy (not `--strict-tools`), both `--gateway-image` and
`--workload-image`, and a child built with the `container` feature. Images must already be present in the local
Docker daemon: the child resolves each reference to its immutable `sha256:`
image ID with the same resolver as the in-process TUI and never pulls. The
startup rules and static diagnostics match the in-process TUI. Container
startup failures are a `protocol-error` with code `startup-failed` before any
other frame; details go to stderr. `--execution local` is the default and
rejects image flags. `--execution container` over `--stdio` requires an
interactive terminal on the client, exactly like the in-process path; Helpers
remain unavailable in container mode.

The experimental `container-companion` multicall uses the same stdio
contract. The operator supplies `NXA_CONTAINER_BACKEND` in the host
environment, never in a session request. Its [private lifecycle channel](../../extensions/apps/container/README.md#protocol-and-failure-behavior)
is independent of stdio revision 1. A missing or incompatible backend
fails image resolution at startup; a later lost connection never authorizes
local execution or replay.

`--local-reasoning` enables sensitive reasoning events on every session
runtime the child creates. It is only for a client that owns and displays the
child's event stream locally, such as the TUI over its private pipe; such a
client must never forward those events beyond that local presentation.
Without the flag no reasoning delta is published. `nxa-server` and one-shot
Mode never set it.

`--diagnostics-log FILE` opens one private runtime metadata log and attaches
it to every session runtime, exactly like the in-process TUI. The file and its
rotation/lock siblings use the same private permissions and bounds as the TUI
log. `--diagnostics-default` instead uses the child's own platform default log
path; the TUI passes that form so the client never depends on `nxa-session`.
Without either flag the runtime keeps writing only to redirected stderr. A
sink that cannot be opened does not fail startup or a run; it is reported once
through `diagnostics.status`.

## Framing

- UTF-8 JSON, one object per line, terminated by `\n` (JSON escapes
  newlines inside strings). No other bytes appear on the protocol streams.
- A frame, including its newline, is at most `MAX_FRAME_BYTES` = 1,048,576
  bytes in both directions. A receiver that sees a longer frame, invalid
  UTF-8, invalid JSON, a non-object, or a truncated final frame at EOF treats
  the stream as broken (see [Failure handling](#failure-handling)). It does
  not try to resynchronize.
- Every frame has `"v": 1` and a `"kind"`. Unknown fields are ignored. An
  unknown `kind` or `op` is answered with an `unsupported` error when it has
  an `id`; otherwise it is a protocol error.

## Handshake

1. The client writes `{"v":1,"kind":"hello","protocol":{"min":1,"max":1},"client":"nxa-tui/<version>"}`.
2. The child answers with
   `{"v":1,"kind":"ready","protocol":1,"server":"nxa-headless/<version>","capabilities":[...],"limits":{...},"workspace":{"root":<canonical tools root or null>,"execution":"local"|"container"}}`
   only after configuration, the history store (if any) and the runtime
   executor are ready to accept a command. `limits` reports
   `max_frame_bytes`, `max_pending_requests` and `max_sessions`. `workspace`
   reports the canonical `--tools-root` used as the working directory, or `null`
   when the child runs without a real workspace, so the client shows the same
   project. Older children omit `workspace`; the client then keeps its local
   header and does not attempt the identity-preserving restore below.
   With `execution-report-v1`, `ready` also includes a top-level `execution`
   object with exactly `backend` and `permission_mode`. Local tools report
   `local` and `strict`, `development` or `unrestricted`. Container tools
   report `container` and null; disabled tools report `none` and null while
   retaining legacy `workspace.execution:"local"` and a null root. A missing
   capability means unknown. A report is not permission to enable tools.
3. If no compatible revision exists, the child writes
   `{"v":1,"kind":"protocol-error","code":"unsupported-version","supported":{"min":1,"max":1}}`
   and exits `3`. If startup fails (invalid configuration, locked history),
   it writes a `protocol-error` with code `startup-failed` and a static
   message, writes details to stderr, and exits `1`.
4. Before `ready`, the child accepts no other frame. Without `hello` within
   10 seconds it exits `3`.

Revision-1 capabilities: `sessions`, `submit`, `submit-model`, `submit-read-only`, `helpers`,
`helpers-late-model-v1`, `skills`, `skills-catalog`, `project-complete`, `cancel`, `approvals`,
`snapshot`, `config`, `diagnostics`, `execution-report-v1`, `history` (only after opening a
store with `--history` or `--history-default`), `steer-v1`, and `task-views-v1`
(only for `session-tasks-internal` builds on macOS/Linux).
The client must not send an
operation whose capability is absent. If it does, the child replies `rejected`
with `error.category` `unsupported-capability` (for example
`history-unavailable` without `--history`) and executes nothing. A client must
not send `submit.model` unless the child advertises `submit-model`; older
children keep the bind-at-create behavior. `session.create` carries `helpers`
only when the child advertises `helpers`; older children ignore the field and
report no `result.helpers`, so the client keeps its unavailable notice. A client must not send `config.*`
unless the child advertises `config`; older children keep the client's local
configuration document. A client must not send `skills.list`/`skills.preview`
unless the child advertises `skills-catalog`, or `project.complete` unless it
advertises `project-complete`; older children keep the client's local Skills
and path behavior. A client must not send `steer` unless the child advertises
`steer-v1`; older children reply `unsupported` to the unknown operation, and
the client surfaces an explicit error while keeping the draft rather than
falling back to `submit` or queue. A client must not send
`session.create-tasks` or `task.inspect` unless the child advertises
`task-views-v1`, and then only for a new local development workspace session;
older children reply `unsupported` to the unknown operations and keep their
foreground-only behavior.

## Requests and replies

Client request: `{"v":1,"kind":"request","id":"<id>","op":"<op>",...fields}`.
Child reply: `{"v":1,"kind":"reply","id":"<id>","reply":"<name>",...}`.

- `id` is a client-chosen string of 1–128 bytes, unique among the client's
  in-flight requests. Reusing an in-flight `id` is answered with
  `reply:"rejected"`, `error.code:"duplicate-request"`, and the original
  request is unaffected. Correlation does not promise exactly-once execution.
- `reply` is the existing `CommandReply` name: `accepted`, `rejected`,
  `finalized`, `stale`, or `busy`. A refusal may include a bounded safe
  `error` (`category`, `code`, `message`, `retry`). Operation results are in
  `result`.
- At most `max_pending_requests` (64) requests may be unanswered. Beyond
  that, the child replies `busy` with `error.code:"too-many-requests"` and
  does not execute the request.
- Replies and events travel on the same stream, but their relative order is
  not a contract. The client correlates by `id`, run identity and sequence.

| `op` | Fields | `result` on `accepted` |
| --- | --- | --- |
| `session.create` | `model?`, `project_root?`, `helpers?` | `session`, `model`, `writable`, `helpers` |
| `session.create-tasks` | `model?`, `project_root?`, `helpers?` | `session`, `model`, `writable`, `helpers`, `task_views` (`true` only when explicitly enabled) |
| `session.close` | `session` | none. Rejected while a run is active. Accepted close signals any remaining Helpers to stop and stops/waits owned command process groups; it does not imply Helper worker exit or immediate lease release. |
| `submit` | `session`, `request`, `input`, `profile`, `read_only?`, `images?`, `skill?`, `model?` | `run`, `model` |
| `steer` | `session`, `run`, `request`, `text` | none |
| `cancel` | `request`, `run` | none |
| `approve` / `approve-session-directory` / `deny` | `request`, `run`, `call`, `approval` | none |
| `snapshot` | `request`, `run` | the bounded snapshot |
| `history.list` | `limit?`, `cursor?` | session metadata page |
| `history.restore` | `target` (saved session id) | `session`, `restored` |
| `history.status` | none | `legacy_present` |
| `history.import` | none | rejected (`migration-required`) |
| `history.delete` | `target` | none |
| `config.get` | none | the safe configuration snapshot |
| `config.reload` | none | re-read the existing local provider document and return its safe snapshot |
| `config.record-use` | `model` | the safe configuration snapshot |
| `config.set-show-reasoning` | `show` | the safe configuration snapshot |
| `skills.list` | none | `{entries:[{id, description}]}` |
| `skills.preview` | `skill` (source-qualified ID) | `{title, text, truncated}` |
| `diagnostics.status` | none | `{write_failed: bool}` |
| `project.complete` | `prefix`, `limit` | `{paths, truncated}` |
| `task.inspect` | `session`, `action`, `task_id?`, `stream?`, `offset?` | direct array for `list`, snapshot for `stop`, page for `output` |

`submit-read-only` advertises enforcement of the existing `read_only` boolean
(default false). True denies non-read and approval-required calls without
prompting. The `profile` label alone is insufficient. New applications
requiring this restriction must refuse peers without the capability; existing
paired clients keep their behavior. See the experimental
[application profile](07-extension-control.md). Support is not a grant.

`submit.request` is the `RequestId` that `RunStarted` echoes. The `model` from
`session.create` is the session default. `submit.model`, when present,
overrides it for that run; a submit without `model` uses the session default.
The model is resolved before acceptance and frozen for the accepted run: an
unknown model, disabled provider, invalid configuration or capability-admission
failure replies `rejected` with an invalid-input error and a static message from
`nxa-bootstrap`; an unavailable credential replies `rejected` with
`error.category` `authentication` and retry guidance. In every failure case no
run starts and no per-run binding is retained. An accepted submit result is
`{"run":"<id>","model":"<model id or null>"}`; `model` is null only for a
test-only scripted run without a selected model. A later picker or `submit.model`
change affects only later runs, never an accepted one.

`steer` requires `steer-v1`. Its `session` must own the currently active
`run`, and `text` must be 1–65,536 UTF-8 bytes (`MAX_INPUT_BYTES`). Empty or
oversized text replies `rejected` with `error.category` `invalid-input` and
`error.code` `invalid-steer-request`. Missing, foreign, finished or otherwise
non-active targets, including a run that stops accepting steering before
staging (for example cancellation, deadline, or a full bounded staging queue),
reply `stale` with `error.code` `unknown-target`. An accepted result has no
fields and means only that the text is staged: the runtime starts no run,
changes no mode,
model or Helper authority, wakes no provider and creates no queued successor.
At the next safe model boundary the run may consume the staged text and
publish one ordinary `user-steered` event whose `payload.id` is `request` and
`payload.text` is `text`; only that event establishes consumption. A run that
finishes or cancels first publishes no event and does not turn the text into
a queued prompt. A timed-out, rejected or unsupported steer is never retried
automatically and never becomes a `submit` or queued prompt.

The `session.create` reply issues the opaque session ID the client must use
in subsequent requests; a UI slot label is not that ID. A new session gets a
fresh identity even after a child restart.

`session.create` prepares a container session when the child was started with
`--execution container`. Preparation happens inside the request's own task, so
other requests stay responsive while it runs. If the container environment
cannot be prepared, the request is `rejected` with `error.category`
`unavailable`, a static message, and host-side details only on stderr; this is
the stdio equivalent of the Server's `503` response. The result otherwise
matches the in-process container session, and Helpers remain unavailable.

`session.create.helpers` defaults to false. When true and the child has a tools
root, local execution, and live model binding, it registers the same read-only
`delegate_start` and `delegate_await` tools, policy exploration permission and
environment note as the in-process TUI. Helper children get only project
read/list/search tools and must be collected explicitly with `delegate_await`;
writable Helpers and automatic child-result Steer or Queue delivery are not
offered on this transport. Ordinary user steering remains the separate
explicit `steer` operation above. The result reports `helpers: true` only
when the tools were registered; otherwise the session still succeeds with
`helpers: false`, and the client shows its existing Helpers-unavailable
notice. Helper events stay
ordinary run events (for example child completion); no new event kinds are
added.

**Optional late binding (23F).** `helpers-late-model-v1` describes support
for requesting those same tools before selecting a model. Clients require
all three of `helpers`, `submit-model` and `helpers-late-model-v1` for
that request, plus a local, non-scripted project. Older clients can ignore
the extra name. With an older child, request Helpers only at create with
a selected model and `helpers`. An absent or false registration result
means unavailable. Changing model cannot install tools. Restore takes no
Helper option and reinstates no grants. Registration does not guarantee
model availability: each accepted run freezes its selection; child model
identity, allowlist, credentials and thinking still have to validate.

**Authority and adoption.** No launcher is trusted for stdio Helper Edit
in v1. There is no consent flag; `writable`, approval of a parent tool,
and omission of fields cannot opt in. Any future Edit requires separate
launcher policy and positive, revocable per-run consent, never inherited
by read-only runs, restore or child follow-ups. Propose remains await-only.
There is no automatic delivery, inbox operation or unsolicited run.
For a subsequent turn the client submits again and adopts only the accepted
session/run before merging events, even if already buffered. Busy and
rejected replies adopt nothing. Usage, approval, cancellation and terminal
events belong to that run. Late child output cannot target a new selection.
Close, EOF and writer failure cannot enqueue a successor. A future automatic
delivery capability would require separate negotiation and typed origin,
model and run adoption before events; never submit a child result as user text.

`history.list` may include `shared_unavailable: true` in an accepted result
when a selected shared source or required mapping is unavailable. The
`sessions` array retains verified local sessions and any independently verified
`default` sessions if only the catalog failed. The field is omitted for
complete listings, including when no shared source was selected.

**Unified history (macOS, Linux and native Windows x64 MSVC).** Under [Task 22](../tasks/22-append-only-session-store.md),
`history.list` limits apply to one metadata page. The client must be able to
reach all saved sessions in scope, following the continuation cursor even
when filtering leaves a page empty. A stale cursor requires a refreshed
listing. The child's `session-limit` still protects live slots; it must not
be used to impose a saved-session quota.
Pass `result.cursor` unchanged to the next `history.list` until omitted.
The cursor is scoped to the project and index epoch. A terminal
`run-finished` payload may include `session_size_warning: true` on crossing
256 MiB; this is independent of the persistence result. Revision 6 is the
only supported format. On Unix a sibling `<store>.migration.json` blocks
opening the store; a leftover `<store>.migration.lock` is ignored.
`history.import` returns `rejected` with `error.category`
`unsupported-capability` and `error.code` `migration-required` on every
supported platform; no compatibility importer exists.

`history.restore` creates a new live session whose session id is the saved
`target` and loads the saved history into it with the runtime's restore
operation (no replay and no restored grants). Restore does not select a
default model or resolve credentials. To continue a restored production
session, start the child with `--tools-root` and send an explicit
`submit.model`. Without a workspace the child can still restore history
but cannot submit a production run from it. An accepted reply is
`{"session":"<target>","restored":<encoded RestoreSession CommandResponse>}`;
`restored` is the same bounded presentation payload the in-process restore
reply carries (`restored_history` and `restored_omitted_items`), so the
client builds the transcript through its existing decoder. A target already
live in this child is `rejected` with `error.code` `already-open`; an unknown
or out-of-scope target is `stale` with `error.code` `unknown-target`. Capacity
failures use `session-limit`; other restore, import, and delete failures retain
their safe category, retry guidance, and static diagnostic with `error.code`
`history-unavailable`. The live-session limit applies. `history.status`
reports whether `session-store.json` exists in the local Unix history
directory, which can differ from the selected shared store. The selected
store must pass [layout validation](04-session-store.md#clean-cut-reset-downgrade-and-deletion)
before `ready`. Old or mixed stores are refused without modification;
back them up before resetting. The status operation is available only
with the `history` capability. On native
Windows, `--history-default` requires `--tools-root DIR` and binds the
verified checkout; explicit `--history DIR` is rejected before opening.

## Session task views (Task 24D)

`task-views-v1` is a capability advertised only by macOS/Linux
children built with the `session-tasks-internal` feature. It is a negotiation
precondition, not authority: the client may request task views only for a new
local, writable development workspace session by sending the independent
`session.create-tasks` operation with the same `model?`, `project_root?` and
`helpers?` fields as `session.create`. The child rejects the operation with
`error.category` `unsupported-capability` and `error.code`
`task-views-unavailable` when the feature/platform, execution mode, tools
mode, workspace or lifecycle is ineligible. Test-only scripted providers,
`--strict-tools`, `--execution container`, workspace-less sessions, restored
sessions and shutdown all make task views unavailable; there is no silent
fallback session or foreground-only downgrade.

On success the reply result is the ordinary `session.create` result
(`session`, `model`, `writable`, `helpers`) plus `"task_views": true`. An
ordinary `session.create` reply keeps its existing shape without `task_views`
and never registers command tools. `history.restore` never enables task views:
its reply is unchanged, grants no command authority and rejects `task.inspect`.
The TUI must require both the `task-views-v1` capability and an explicit
`result.task_views: true` boolean before offering task views; a missing,
non-boolean or false value means unavailable. Older peers that do not implement
the capability/operation reply `unsupported` and remain compatible.

A task-view session installs the same local development `host_exec`
background form and `task` control tool described in the
[command/event contract](03-command-events.md#live-session-task-views-task-24d),
with explicit collection only: no automatic completion delivery, inbox
follow-up, `task_completions` field or run adoption is offered. `plan`/
read-only runs still omit command tools. Approval, policy, limits and output
bounds follow the [tool contract](02-tool.md#session-task-commands-task-24).
Task views stay bound to the exact live session or workspace authority; a
closed, restored, foreign or revoked session cannot inspect or control them.

`task.inspect` carries `session`, `action` (`list`, `stop` or `output`),
optional `task_id`, optional `stream` (`stdout` or `stderr`) and optional
`offset` (absolute byte cursor, default `0`). Invalid action/argument
combinations are `rejected` with `error.category` `invalid-input` and
`error.code` `invalid-task-request`. A missing session or unknown/expired or
foreign task identity is `stale` with `error.code` `unknown-target`; an
ordinary, restored, ineligible or revoked session is `rejected` with
`error.category` `unsupported-capability` and `error.code`
`task-views-unavailable`. Results are returned directly in `result`:

- `list` -> a bounded JSON array of current task snapshots (`task_id`, `run`,
  `call`, `status`, and terminal exit code or signal when observed);
- `stop` -> a direct current snapshot after requesting idempotent stop;
  nonterminal states remain observable;
- `output` -> a direct repeatable page
  `{offset,next,end,discarded,truncated,text}`. `offset` and cursors are byte
  positions; `text` is untrusted bounded output and may contain lossy UTF-8
  replacement. Reading never consumes a notification or claims a task.

## Lifetime and failure cleanup

Session close, stdin EOF, broken framing, child shutdown and stdout failure or
stall all revoke task admission and stop owned command process groups. The
child waits for supervised cleanup/reaping before completing an accepted
`session.close` reply or exiting from EOF/error/stall paths, so losing stdio
cannot orphan an owned background command. A timed-out active-run drain still
does not permit orphaned process groups; closing a session does not wait for
unrelated Helper workers. Workspace removal or replacement revokes the
session's command authority. Switching clients/views or restoring history
never reattaches or restores command ownership.

## Configuration

With the `config` capability the child owns the configuration document at
runtime, so the client builds its picker, favourites, recents, custom modes,
default mode, boot model, and reasoning visibility from the child's snapshot.
The snapshot never contains secret values, credential references, or provider
endpoints: providers expose only `id`, `display_name`, and `enabled`.

`config.get` returns the current snapshot. The paired terminal uses
`config.reload` after saving a provider locally. It accepts no path or
credentials. A missing or invalid document returns `config-reload-failed`
and retains the in-memory snapshot. `config.record-use` and
`config.set-show-reasoning` apply one change under the same in-process lock
the child uses to resolve a submit model, so a configuration write and a model
resolution never observe a torn document. With a configuration path they use
the D4 cross-process lock from `nxa-config`: re-read the latest file, apply the
change, save atomically, and refresh the snapshot. A concurrent external edit
therefore survives. On Windows, normal workspaces without an explicit
path use their managed configuration store. Otherwise, without a path, the
change stays in memory and the reply is still `accepted`.

A reply's `result` is the snapshot after the operation, including on a
rejected save. `config.record-use` rejects `error.code` `unknown-model` for a
model that is not configured. A save-stage or lock failure replies `rejected`
with `error.code` `config-save-failed` (category `storage-failure`) while the
validated in-memory change remains visible in the next `config.get`, matching
the in-process TUI's "config save failed" notice and in-memory-first behavior.

The snapshot is:

```json
{
  "models": [{"id": "m", "provider": "p", "name": "vendor-model",
              "context_window_tokens": 32768, "max_output_tokens": 2048,
              "task_reasoning_effort": "low"}],
  "providers": [{"id": "p", "display_name": "Provider", "enabled": true}],
  "favourites": ["m"],
  "recent": ["m"],
  "modes": [{"id": "review", "label": "Review", "read_only": true}],
  "default_mode": "review",
  "show_reasoning": true,
  "revision": 3
}
```

`models` keeps admission order; `context_window_tokens` and
`max_output_tokens` are null when unset, and `task_reasoning_effort` is
omitted when unset. `providers` keeps admission order. `modes` lists only
custom modes; built-in `plan` and `build` are implicit. `default_mode` is
omitted when unset. `revision` is a child-local counter incremented whenever
the in-memory document changes.

## Skills and project completion

With `skills-catalog` the child owns Skills discovery and preview against its
own configuration document. `skills.list` returns the same bounded, ordered
catalog the in-process TUI builds (user Skills, plus project Skills only when
the caller explicitly enabled that source), with entries
`{"id":"user:<name>"|"project:<name>","description":"..."}`. `skills.preview`
reads one body with the same size bound as the in-process reader and returns
`{"title":"...","text":"...","truncated":false}`; an oversized body is
rejected rather than silently cut. The request carries the Skill identity in
`skill` because the frame's `id` is the request correlation identity. A
malformed identity is `rejected` with `error.code:"invalid-skill"`; a valid
identity that cannot be read from an enabled source is `stale` with
`error.code:"unknown-skill"`.

With `project-complete`, `project.complete` computes the TUI's `@path`
completion relative to the child's canonical `ready.workspace.root`: the same
hidden/control filters, excluded directories, prefix-first ordering, per-request
entry/time budget and result maximum. `limit` is capped by the child's current
maximum, and `truncated` reports a scan or result cut. Absolute prefixes, any
prefix containing `..`, and symlinks (including ones leaving the root) are
never returned.

Neither operation starts a run, creates a session, or touches the runtime.

With `diagnostics`, `diagnostics.status` reports whether the child's shared
runtime metadata sink has failed (`write_failed`). It is `false` without
`--diagnostics-log` and remains `true` for the process once the requested file
could not be opened or a write failed. The stdio TUI queries it after each
run's terminal event and shows its existing diagnostics notice once.

## Events

`{"v":1,"kind":"event","session":"<id>","run":"<id>","seq":<n>,"payload":{"type":"<name>",...}}`

- Payload names and fields follow the event table in the
  [command/event contract](03-command-events.md). The encoding round-trips:
  decoding an encoded event yields an equal `RunEvent`. Fixtures pin each
  payload. `model-response-discarded` omits `output_limit` and `retry` for
  unclassified discards; when present, `output_limit` is one of `reasoning`,
  `text`, `tool`, `oversized_edit`, or `empty`, and a missing `retry` defaults
  to `false`. These optional fields are additive within wire revision 1.
- `seq` is the runtime-assigned per-run sequence, not a stream counter. The
  client routes each event to the slot that owns `session`, applies only the
  run it adopted from an `accepted` submit reply, and rejects stale runs.
- The child adds no events and never fabricates `RunFinished`.

## Flow control

- The child reads stdin on its own task. Command handling never waits behind
  event output.
- Within a session, run events are written in runtime sequence order and a
  terminal event is written last. Each session's forwarder merges its control
  and data receivers through one ordered, bounded path; no event of a run is
  written after a higher-sequence event of the same run. Replies may be
  written ahead of queued events. Data events reach the writer through the
  runtime's existing bounded channels, so a slow client applies the runtime's
  backpressure and saturation reporting. No second unbounded buffer exists.
- If one stdout write stays blocked for `STALL_TIMEOUT` = 30 seconds, the
  child treats the client as gone (see below).
- The client drains stdout and stderr on separate tasks, independent of input
  handling. The full-screen TUI only forwards child diagnostics if its own
  stderr is redirected, so diagnostic lines cannot overwrite the terminal UI.
  Per-session queues are bounded. When the client must drop data
  for a slot, it records the gap and resolves it with `snapshot`. It never
  drops approvals or terminal events silently.

## Failure handling

| Condition | Child | Client |
| --- | --- | --- |
| stdin EOF (normal quit or parent death) | Stop new dispatch, revoke task admission, stop owned command process groups and wait/reap them, cancel active runs, wait up to 5 s for terminal events, write what it can, exit `0` | n/a |
| Broken framing from the client | Write `protocol-error` (`invalid-frame`, `frame-too-large`), then handle as EOF, stop/wait owned process groups, exit `3` | Shows the error; does not reconnect automatically |
| stdout broken or stalled | Handle as EOF, revoke task admission, stop owned command process groups and wait/reap them, exit `1` | n/a |
| Child exits or crashes | n/a | Marks active runs as "backend exited; outcome unknown". Never synthesizes `RunFinished`. Reaps the child. Keeps drafts. Does not resubmit |
| Broken framing from the child | n/a | Closes stdin, waits up to 5 s, then kills and reaps the child, and reports the error |
| Client quits | Closes stdin first. Waits up to 5 s for exit, then kills and reaps | Restores the terminal even if the child failed to start |

A timeout does not prove that a worker stopped or that its effects were
rolled back. A disconnect is never consent: pending approvals are denied or
cancelled, never approved.

## Compatibility

- One-shot Mode (`nxa-headless "<task>"`), its `rev=m0-test-1` records and its
  exit codes are unchanged. `--stdio` is a separate mode.
- The HTTP/SSE JSON shapes are backward-compatible; optional
  `model-response-discarded` fields are additive and older clients ignore them.
  Equivalent configurations must give equal replies, effects and terminal
  states over both transports, not equal bytes.
- `task-views-v1`, `session.create-tasks` and `task.inspect` are additive
  macOS/Linux capabilities gated by `session-tasks-internal`. Older clients
  ignore the capability and keep `session.create`; older children reject the
  unknown operations with `unsupported`; restored sessions and ordinary
  creates keep their prior behavior.
- `steer-v1` and `steer` are an additive revision-1 capability and operation.
  Older children reject the unknown operation with `unsupported`; clients
  without the advertised capability report steering unavailable and keep the
  draft without a queue fallback.
- A future wire revision adds capabilities; it does not change the meaning
  of revision-1 frames.

## Required tests

Handshake success, unsupported version, startup failure and handshake
timeout; frame too large, invalid UTF-8/JSON and truncated final frame in
each direction; duplicate and stale request ids; too many pending requests;
create → submit → stream → approve, deny, cancel → snapshot → shutdown with
the test-only scripted provider; a session created without a model accepts
`session.create` but rejects `submit` without a model; EOF during a
tool; child crash mid-run; stalled client
(blocked stdout) under an output flood with cancel staying responsive;
round-trip fixtures for every command, reply and event payload including
`ready.workspace`, `session.create` helpers, `session.create-tasks`,
`task.inspect`, `steer`, `history.restore`,
`history.status`, `skills.list`,
`skills.preview`, `diagnostics.status` and `project.complete`; reasoning
events only with `--local-reasoning`; a diagnostics log written with private
permissions and an unwritable log reported through `diagnostics.status`
without failing the run; restore into a
new child that keeps the saved session id, rejects a second restore as
already open and an unknown target as stale, and reports honest clean-cut
legacy-layout status; config
snapshot secrecy plus record-use/set-show-reasoning persistence under a
concurrent external edit and an unwritable path; Skills catalog and preview
equal to the in-process reader with invalid/unknown identities refused;
project completion against a nested, hidden-file, escaping, symlink and
over-budget/limit fixture; and an
HTTP-vs-stdio comparison of replies, effects and terminal outcome.

Task-view regressions additionally require: `task-views-v1` omitted by default
and advertised only by `session-tasks-internal` macOS/Linux builds; `session.create-tasks`
success with explicit `task_views: true` and rejection for test-only scripted, strict,
container, workspace-less, restored and older-peer paths without fallback;
ordinary `session.create` and restore result shapes unchanged; `task.inspect`
returning direct list array, stop snapshot and output page with repeatable
pages, plus invalid-argument rejection and foreign/expired/session ownership
denial; and session close, EOF, broken framing and stalled stdout stopping and
reaping an owned background process group before replying/exiting.

Steering regressions additionally require: `steer-v1` advertised in every
build; an accepted `steer` for the owned active run staged without immediate
`user-steered`, then delivering one matching `user-steered` event only at the
next safe boundary; foreign session, wrong run and finished run targets
rejected as stale `unknown-target`; empty and oversized text rejected; and
older peers without `steer-v1` returning an explicit error that keeps the
draft with no automatic submit, queue or timeout retry.
