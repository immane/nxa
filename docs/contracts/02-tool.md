# Tool Contract

Status: Draft contract, revision `draft-1`. Read the [common contract](00-common.md) first. The default permission policy is accepted in [Decision 01](../design/decisions/01-first-release-defaults.md); remaining mechanics are proposed for both built-in and external executors.

## Semantic Operations

- `describe()`: return an immutable registered `ToolSpec` for the current implementation revision.
- `execute(call, context)`: execute one admitted call and return its actual `ToolOutcome`, optionally emitting bounded progress.

Registration is not permission to execute. The runtime controls resolution, validation, approval, dispatch, and outcome recording. A tool MUST NOT directly mutate the conversation, schedule another run, or grant itself capabilities.

## Session task commands (Task 24)

Only builds using the `nxa-cli/session-tasks-internal` feature (or the
component `session-tasks-internal` features it forwards) register these process
tools for new, authenticated, non-extension local development sessions on
macOS/Linux. The Server may also allow `task_completions` delivery;
stdio task-view sessions are explicit collection only. Plan requests
omit both tools and reject process dispatch. Strict, container, in-process,
restored and builds without the feature retain their existing schemas and behavior.

- `host_exec` without `background` or with `false` executes in the foreground.
  In these local development sessions, `background: true` with `delivery`
  omitted, `"steer"`, or `"queue"` inherits the same per-call permission
  decision as the equivalent foreground `host_exec` call and adds no separate
  background approval: automatic where foreground is automatic, denied where
  foreground is denied, and confirmation-bound where foreground requires
  approval. Direct `argv`, the configured sandbox/network policy and the
  unsupported `write_dir` restriction remain in force. Background
  (`exec:background`), steer (`exec:background:steer`), queue
  (`exec:background:queue`) and foreground execution retain independent
  approval scopes, so an approval granted for one form cannot authorize
  another. `delivery: "queue"` still starts a new read-only model turn with
  usage charges after the originating run succeeds. A receipt
  `{started:true,task_id}` confirms spawn only. Start requires enough output
  budget for that receipt, every terminal snapshot for its run/call
  identities and maximum task ID size, and a non-empty `output` page; lower
  budgets are denied before spawn without widening the caller's normal budget.
- In a task-enabled session, a trusted host can explicitly transfer a live
  foreground call by exact session, run and call identity. This is a separate
  authorization action; no model argument triggers it. Reserve capacity and
  publish the task before returning the start receipt. Exit, cancellation,
  expiry or loss of workspace authority can win instead. Preserve the same
  child, pipe cursors, deadline, sandbox and cleanup owner. A retained receipt
  reconciles duplicate requests without spawning a process.
- `task` `list`, `output`, `wait` and `stop` controls are automatic without
  per-call approval only in a live eligible local development session bound to
  the installed session command tools; their scope is `tool:task` and they
  authorize no other tool or session. `list` returns retained snapshots;
  `output`, `wait` and `stop` require the opaque `task_id`. `output` selects
  `stream` (`stdout` by default or `stderr`) and absolute byte `offset`
  (default zero). `offset`, `next`, `end`, `discarded`, `truncated` and
  `text` describe a repeatable untrusted page. Valid UTF-8 characters are not
  split across page boundaries; a page may complete a multibyte character
  beyond its nominal byte target. Discarded or truncated prefixes and invalid
  UTF-8 bytes are decoded lossily with replacement characters, while byte
  cursors remain absolute and advance past returned bytes. Use byte cursors,
  not decoded string length. `wait` accepts `timeout_ms` (0–30000, default
  30000); a running snapshot does not cancel or extend execution.
- `stop` is idempotent. `running`, `stopping` and `cleanup_pending` are
  nonterminal. Terminal snapshots distinguish `exited`, `signalled`,
  `timed_out`, `cancelled` and `cleanup_failed`, with observed exit code or
  signal where available. Only an observed zero exit establishes success.
  Once `stop` has applied, an over-budget response is a succeeded, explicitly
  truncated outcome rather than a denial claiming nothing started. Foreign and
  expired IDs share one denial. Missing authority, unavailable sandbox,
  capacity refusal and invalid cursors never trigger fallback.

When the Server confirms `task_completions` at session creation, background
starts can request `delivery: "steer"` or `"queue"`. Omission always means
explicit collection. Steering and queue inherit the foreground permission
decision and retain their own `exec:background:steer` and
`exec:background:queue` scopes; queue starts a new read-only model turn with
usage charges when the originating run succeeds. Foreground calls, unknown
delivery values and combinations with `write_dir` cannot request delivery.
Only a terminal `task.wait` claims the notification explicitly. Polling a
running task, listing or reading logs,
task views, and stopping do not claim it. Terminal status remains inspectable
after delivery. Task views reuse these snapshots and pages for
explicit observation and idempotent stop only; they grant no execution
authority and never claim completion notifications.

## Descriptor and Call

`ToolSpec` identifies a namespaced tool, implementation revision, description, object-root input schema, optional output schema, and declared requirements. The host associates it with authoritative permissions, limits, and conservative effect classifications.

Input schemas use a declared JSON Schema dialect. The initial intended dialect is 2020-12; the validator and supported feature set require review before implementation. Unsupported validation features MUST cause registration failure rather than being silently ignored. Remote reference fetching is disabled; local reference processing must be bounded and explicitly supported.

`ToolCall` identifies the run, turn, host call identity, resolved tool revision, and immutable validated arguments. Stream fragments, unknown tools, invalid arguments, or unresolved schema support MUST NOT reach an executor.

## Execution Context

`ToolContext` supplies effective limits, cancellation/deadline information, approved resource scope, and host-issued access handles where applicable. It MUST NOT include unrestricted access to runtime state or unrelated credentials.

A narrow context does not remove the ambient OS privileges of trusted native code or a normal subprocess. Claims of enforced confinement require the separate isolation design.

## Authorization and Dispatch

Check authorization against the actual tool identity, revision, normalized arguments, current resource scope, and effective policy immediately before dispatch. An approval binds these values plus its run, call, expiry, and relevant policy revision.

The default policy automatically permits host-authorized project reads/searches and the bounded, session-local `host_archive` reader. `host_archive` accepts only an opaque call reference plus byte range or search query; it cannot accept a host path, read another session, or re-execute the referenced tool. Model-directed file mutations and all command execution require confirmation, even for commands described as read-only. Unknown or externally declared effect classifications do not independently earn automatic permission.

Without an explicitly configured approval handler, a headless confirmation-required call MUST be denied with not-started effects. It cannot wait for nonexistent terminal input, silently enable automatic approval, or execute via another adapter.

Host-managed session writes under the configured storage policy are not model-directed tool mutations. They grant no broader filesystem permission to the model or plugins.

Changed arguments, tool definitions, revocation, expiry, or run cancellation invalidate the approval. An already consumed approval cannot dispatch the call again. External read-only/idempotent annotations are not authoritative security evidence.

Carry validated immutable arguments into the executor without redundant structural checking. After approval or persistence waits, recheck mutable authorization/cancellation/deadline conditions at the actual dispatch boundary. A shorter code path MUST NOT bypass those checks.

In persistent mode, side-effecting dispatch MUST meet the [session-store intent requirements](04-session-store.md). If required validation, authorization, or intent recording fails, do not execute.

## Outcomes and Effects

`ToolOutcome` contains execution status, bounded content, effect state/evidence, relevant execution metadata, and an explicit truncation indication when applicable.

Execution statuses include succeeded, failed, denied, cancelled, and timed out. Effect states distinguish not started, known not applied, known applied, and unknown. Evidence distinguishes host observations from plugin reports.

In development/container policy checks, an unresolvable or disallowed tool path
is recorded as a denied, not-started tool result and returned to the model. It
does not grant approval or terminate the run solely because the path check
failed; the model may correct its request within the existing run budgets.

A successful command exit means the command met its execution convention; it does not prove the user's intended task. An interrupted plugin can have unknown effects even when no result arrived. The runtime MUST preserve the original outcome rather than replacing it with a fabricated success or rollback.

A tool with shared mutable execution state reports
`BackendState::Unavailable` only when that state is known to be unusable, not
merely because an outcome has unknown effects. The runtime records the current
outcome first, then stops the run before dispatching another call to the same
backend. This is a fail-closed run termination, not a retry or recovery; the
backend must be re-established separately.

## Output

Text, structured content, and resource references MUST have defined bounds and supported representations. Invalid structured output must be identified rather than silently accepted as matching its schema.

Progress and final output share the operation's resource budget. Truncation must preserve a clear indication that content is incomplete. Optional file-backed output needs separate storage limits and authorized access; do not move unlimited output from memory to disk.

Returned resources are references, not authorization to read a file or fetch a URL. Unsupported content variants fail explicitly or use a documented, deliberate conversion.

## Cancellation and Retry

Cancellation stops new dispatch and requests termination of active work. Executors MUST describe their cancellation limits. Record successful effects that raced with cancellation; do not rewrite them as not applied.

Unknown effects forbid blind retry. A caller timeout does not establish that an external process stopped. Do not reuse affected resources unsafely while work may remain active.

## Initial Coding Tool Requirements

- Reads/searches operate within approved scope and bounded results.
- Patch application validates targets and expected content; mismatch must not trigger an unrelated overwrite fallback.
- Command execution has explicit authorization, environment/scope handling, deadlines, exit metadata, and bounded stdout/stderr.
- Errors and previews do not leak secrets or emit uncontrolled terminal sequences.

## Required Tests

Cover registration/schema failure, incomplete calls, automatic scoped reads/searches, strict confirmation for mutations and apparently read-only commands, development project/temp automatic operations, external-path approval and session-directory reuse/isolation, read-only denial of automatic mutations, headless denial of confirmation-required calls without a handler, denied/stale/consumed approvals, changed arguments, scope enforcement, protected paths, output limits, cleanup, timeout with uncertain effects, prevention of blind replay, and session-command policy inheritance, independent background/steer/queue scopes, automatic same-session `task` controls, and foreground permission inheritance for queue delivery.

## Related Documents

- [Tool plugin design](../design/04-tool-plugins.md)
- [Security design](../design/06-security.md)
- [Commands and events](03-command-events.md)
