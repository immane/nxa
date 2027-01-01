# 26J.3 — history, supervised tasks and tracked writes

Only history branching is a controller request. The `/peer/operator/`
actions require the authenticated operator listener of a dedicated runtime
launch. They reject extension-owned sessions. Body objects are closed.

## History

`history.rewind.v1` requires `session.inspect.v1`, `session.history.v1`
and indexed storage. A dedicated controller with these grants receives
`revision` and `head` alongside `items` from `session.history.v1`. These
are optimistic preconditions, not a snapshot lease. The selected record
must belong to a run retained under the same controller and session;
restoring a session does not confer ownership of its old runs.
Supply `{session,operation_id,target,revision,head}`.
The numbers select the user source sequence, logical revision and observed
source high-water mark. `Server::fork_before` checks idle settlement and
uses the serialized store operation. The result is
`{branch,draft:{source_sequence,text,images}}` with `{mime,base64}` images.
The source is preserved. Restore the new saved identity explicitly. No
implicit submission, task transfer or file restore.

`history.rewind` shares the grant's operation ID space, receipt lookup and
live-incarnation checks. Normalize one target (session) and three decimal
fields in order: `target`, `revision`, `head`. Preflight the 32 KiB draft
reply bound before branching. The dedicated server has one synchronous
controller dispatcher and an in-memory ledger. Do not retry uncertainty.

## Task transfer

On a supported Development session with an active command supervisor,
`POST /peer/operator/transfer` accepts `{session,run,call}`. The existing
`Server::transfer_foreground` resolves the authenticated operator session,
rechecks authority and transfers the same process. The supervisor retains
the identity-bound `{task_id,started:true}` receipt. Use the existing
operator task list, output and stop routes. No model or scoped controller
can request transfer or borrow the operator registry.

## External tracked workspace

Grant the tools binding `backend.execute.v1` and `checkpoint.capture.v1`,
and optionally `checkpoint.restore.v1`. Register **only** `host_write`,
classified `mutation`, with capability `backend.execute.v1`. The port
accepts exactly `{path,content}`: `path` is a single opaque file label
(`[A-Za-z0-9_-]{1,64}`), `content` is text. The trusted external backend
owns private durable capture, actual revision identities and atomic
compare-and-apply/restore. Core opens no local file for this write.

`tracked_mutation` serializes one `CheckpointTracker` and backend, checks
approved file scope before capture, checks cancellation before apply and
prevents repeat dispatch. In the callback bodies below, `B` is the complete
object `{session,run,call,file,before,after}` and `T` is `{checkpoint,binding:B}`.
`before` is a revision string or `null` for absence; `after` is a revision
string. `checkpoint` is a unique bounded label.

| Capability | Request | Required response |
| --- | --- | --- |
| `checkpoint.capture.v1` | `{action:"plan",session,run,call,file,content}` (read-only) | `{before,after}` |
| `checkpoint.capture.v1` | `{action:"capture",binding:B}` | `T`, after storing the pre-image |
| `backend.execute.v1` | `{action:"apply",target:T,arguments_json}` | `{applied:T}` or `{conflict:true}` |
| `checkpoint.restore.v1` | `T` | `{restored:T}` or `{conflict:true}` |

The operator obtains the capture identity from the trusted backend and
uses `POST /peer/operator/restore` with `{session,run,call,file,checkpoint}`.
Under the workspace lock Core verifies the live binding and exact capture,
then constructs a short-lived `RestoreGrant` from the stored revisions.
No caller supplies grant, time or replacement bytes. A conflict returns
409 and preserves the current state; a repeated completed restore also
returns 409. Uncertain application or restoration prevents further restore.
The tracker is local to this activation, with no reopen or retention service.
The development process test uses simulated state in an independent child;
it does not validate a production storage implementation.

## Operator binding revocation

`POST /peer/operator/revoke` is available only on the dedicated authenticated
loopback server. Its closed body `{principal,installation}` selects exactly one
live launched binding. A first revocation returns `200 {"revoked":true}`, a
repeat or already disconnected/expired binding returns `409`, an unknown or
mismatched binding returns `403`, and an unauthenticated request returns `401`.

Revocation serializes with disconnect, sets the binding's revoked flag, shuts
down its socket and clears pending callbacks before returning success; child
reaping completes asynchronously on the reader thread. Every live capability
check fails thereafter, and a pending delegated approval observes
`provider-revoked` rather than waiting for its timeout or a human prompt.
Mandatory approval and required review adapters use the immutable launch
configuration, not current capability membership, so existing and new sessions
continue to deny or refuse without falling back. A permit consumed before the
revocation is linearized as dispatched; later calls cannot use the binding. It
does not alter other bindings, create a reusable grant, or expose a scoped
`/extensions/v1/` route. The independent reference host exercises pending,
existing-session and new-session cases with `approval-revoked` and
`composition-revoked` under `--failures`.
