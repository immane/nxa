# Session Store Contract

Status: Draft contract, revision `draft-1`. Automatic local saves and manual restoration are accepted in [Decision 01](../design/decisions/01-first-release-defaults.md). `nxa-session` stores revision-6 append-only per-session logs with streamed metadata; the runtime's opt-in store mode persists accepted source items and operation records. The interactive TUI opens the private default local store, lists saved metadata, and exposes explicit restore by session ID. Server persistence is opt-in; [interactive Headless](06-stdio-protocol.md) supports configured history. [Goal state](../../extensions/apps/goal/README.md) is independent of this store. Read the [common contract](00-common.md) first.

## Unified store (revision 6)

The macOS desktop Server and TUI share `~/Library/Application Support/nxa/sessions`
and its `session-projects.json`. Linux uses the XDG path below; native Windows
revision 6 is delivered by [22W](../tasks/22w-windows-session-store.md).
**Revision 6 is the only supported format.** Revision-5 snapshot stores,
legacy import and old Windows snapshot history are not read, converted or
migrated; startup fails closed on an old or mixed layout without modifying
it. Under the clean-cut owner decision, compatibility readers and converters
are removed after the Windows cutover. Revision-5 details below are retained
only as historical design context, not supported behavior.
See [Task 22](../tasks/22-append-only-session-store.md) for the rollout.

Linux uses `${XDG_STATE_HOME:-$HOME/.local/state}/nxa/sessions` for the TUI,
`nxa sessions` and Headless `--history-default`. Server persistence is opt-in:
point `--session-store` at this same directory. Headless also accepts
`--history DIR`. Use absolute XDG paths and a private store (mode `0700`).

Interactive TUI startup (local or TUI-launched stdio) reuses the unique
canonical workspace binding. If none exists, it registers the validated tools
root in the matching Server catalog. Catalog writers lock and reload before
publishing changes. A generated ID with existing history cannot be claimed
by a new workspace. Restore, inspection and direct Headless use never
register projects.

To associate the reserved startup project's existing sessions with one
workspace, explicitly map it in `tui.json` before first use:

```json
{"revision":1,"session":{"source":"shared","shared_default_project":"/absolute/workspace"}}
```

`source: "local"`, an ambiguous match or failed registration stops startup.
Different sessions can have concurrent writers. Close the owning session
before continuing it in another client. Restore never replays a tool.

### Compatibility and legacy layouts (clean cut)

Revision 6 is the only supported format. No conversion command, script,
importer or compatibility reader is supported; old compatibility code and
scripts are removed with the 22W cleanup. Startup refuses old, mixed or
interrupted layouts without creating, modifying or hiding files. To start
fresh, close all clients, back up the old store if needed and manually reset
or remove the old location. Old builds do not understand revision 6;
downgrading is unsupported and can strand history.

### Inspecting and removing source records (CLI)

```sh
nxa sessions list --limit 50 --json
nxa sessions records SESSION_ID --after 0 --limit 50 --json
nxa sessions delete-records SESSION_ID --seq 12,15 --dry-run
```

All three commands accept `--store DIR`. Follow `next_cursor` with `--cursor`
for sessions, or `next_after` with `--after` for source records. Stop at
`null`. The records page contains bounded previews, not tool arguments.

Close the session in all clients before previewing a rewrite. Check the
resolved `sequences` and `temporary_bytes`: selecting a prompt includes its
exchange, and selecting a tool call or result includes its contiguous
call/result group. Incomplete pairs and selections that would orphan
operation evidence are refused. No intent, outcome or uncertainty evidence
is deleted. Old checkpoint text is replaced with a bounded view of retained
sources. The new log has a fresh generation and contiguous sequences.

Omit `--dry-run` to confirm interactively. For unattended use, pass
`--yes --if-version GENERATION:OFFSET` with the exact `version` returned by
the preview. A stale token requires a fresh inspection. Exit codes are 0 for
success, 1 for refusal or failure, and 2 for invalid usage. This CLI-only
rewrite is not secure erasure: APFS snapshots, SSD storage, operation
evidence, backups and storage media may still contain the data.

### Storage layout

On Unix, `DirectorySessionStore::open_append_only` selects v6; native Windows
uses the same revision-6 semantics under 22W.
Each `sessions/<hex>/events.jsonl` starts with a header and checkpoint.
Each subsequent LF-terminated document is validated independently. Writers
sync before acknowledging; only a writer may truncate an incomplete tail.
The streamed `session-index.json` has an epoch header and sorted metadata
rows. Every row requires `title`: null until the first usable user prompt,
otherwise its whitespace-compacted first 80 characters plus `…` if truncated
(`Image attachment` for an image-only prompt). The first prompt and title
publish together; deleting records recomputes the title from retained history.
Listings read only the index and project bindings.

Stores created by earlier development builds without this field are
unsupported; back them up and reset. No index-title compatibility script is
provided.

Use `SessionStore::list_page` until `next` is absent; refresh on epoch
change. Runtime uses `restore_window` for whole exchanges and keeps the
original source high-water mark. Size crossings generate an advisory
diagnostic. No production directory is converted by this entry point.

- The unified store has no application quota on saved session count,
  retained records, per-session bytes or total bytes. This applies to
  creation and continued use. Index and project-binding formats must not
  reintroduce a quota through whole-document limits.
- Bound individual records, page sizes, restored context and live runtimes
  independently. A full page or lack of a free runtime slot says nothing
  about whether another session can be saved. All in-scope IDs must remain
  reachable through pagination and direct lookup.
- Crossing 256 MiB in one log triggers a warning. It does not reject a save,
  evict history or authorize cleanup. Actual I/O failures remain explicit.
  Test concurrent creation beyond 64 IDs, access to later pages after restart
  and clean-cut rejection of old layouts with files untouched.

## Scope and Operations

The store persists accepted conversation and operation records. It does not decide authorization, schedule tools, or treat stored prompts as executable instructions.

`nxa-session` is the session-state and recovery boundary. Its intended scope
includes original history, active-view checkpoints, record validation, and
recovery assembly. It now exposes an explicit, bounded-page recovery helper
that checks the selected checkpoint and contiguous source sequence. Runtime owns
model calls, tool dispatch, approvals, cancellation, and run lifecycle, including
when persistence is required. `nxa-context` retains context-selection and
projection algorithms. Moving session state into this crate must not move
execution control or make restoration execute stored actions.

The revision-6 directory store uses `session-index.json`,
`session-projects.json` and per-session append-only logs. The former
`session-store.json`, revision-2–5 snapshot/journal layouts and their
upgrade/import readers are unsupported and will be removed under the
clean-cut decision (22W-F). Runtime
commands invoke bounded metadata listing and selected-session recovery only
when a store was explicitly injected.

The earlier Windows initial-snapshot and journal adapter is legacy code
superseded by the shared revision-6 store delivered under 22W. It is not a
compatibility path and is removed after the Windows cutover.

Semantic operations include bounded/paged session metadata listing, loading a selected session, saving a versioned checkpoint, recording tool intent, and recording tool outcome. Actual method signatures and physical layout remain open.

`nxa-core` defines a `SessionStore` port and bounded checkpoint/operation
types. `nxa-session` provides a file-backed implementation, including
append-only, paged source records for complete original model-context items.
Runtime exposes an opt-in constructor that initializes a checkpoint, persists
accepted user input, complete assistant context items, and tool results, and
writes tool intents before dispatch. Source items are committed before the run
advances to dispatch/another model turn; write failure terminates the run.
On cancellation or deadline expiry, runtime observes an already-started storage
worker for up to 250 ms per write before treating an unresolved write as
interrupted. Writes required to record an already-decided tool outcome and its
source batch instead get up to 5 s after cancellation, never beyond the run
deadline: cancellation stops
new model/tool work, not the durability of an observed effect, and a normal but
slow filesystem must not turn that finalization into `SaveFailed`. A confirmed
commit does not poison the session: cancelled tool outcomes and source records
can finish saving, and the next run may continue normally. This grace period
grants no model/tool execution authority and never retries the write. If the
worker remains unresolved past its bound, runtime retains it, marks persistence
failed, and refuses new submissions until the host reopens/reconciles the store
and explicitly restores history. Late completion after that bound does not
automatically clear the protection.
TUI storage uses the platform default user data directory outside the project.
Its streamed metadata index is opened at startup; each session's history and
operation records live in one independent append-only log and are decoded only
when that session is selected or updated. At most one selected session body
and its bounded cache are kept; switching sessions or publishing a checkpoint
consumes that cache. An invalid session body therefore does not prevent listing
or creating another session. It is not application-encrypted.

The TUI opens the shared revision-6 store directly. The earlier read-only
view of the legacy `FileSessionStore`, TUI-local `DirectorySessionStore`
copies, `tui-session-projects.json` sidecar, legacy local sessions and the
`session.source = "local"` mode are unsupported and will be removed under
the clean-cut decision (22W-F). Unified hosts (macOS, Linux and native
Windows after 22W) reject `source: "local"` at startup with mapping
guidance; the TUI never falls back to, imports or copies a legacy snapshot.
Restore only populates the runtime's
bounded history cache; unfinished calls are represented as unknown effects and
are never replayed. A completed run reports saved only after its source records
and operation records have passed the applicable durable write protocol
(log append-and-sync and recoverable metadata publication). See the
[context-management design](../design/12-context-management.md) for the current
gap and the source-history/active-view boundary.

Prefer a small file-backed implementation first. The current implementation uses revision-6 per-session append-only logs and streamed metadata; a database or full event-sourcing system requires a concrete need. Do not persist every token merely because runtime events exist.

**Historical revision-5 snapshot/journal design (removed; not supported):** The old `nxa-session` store used `serde_json`, existing strict JSON validation,
and `rustix` for descriptor-based Unix journal access. It capped the encoded file
at 16 MiB and applied existing per-record
and record-count limits. Its final format was revision 5 and rejected duplicate
keys, unknown fields, and unsupported revisions. Tool intents and outcomes could
also be appended to a private, revisioned JSONL journal beside the snapshot.
Original source batches used one complete JSONL line per batch in the same
journal. A partial trailing batch exposed no prefix of that batch. Sequence gaps
and conflicting source duplicates were rejected; equal duplicates in overlapping
snapshot/journal history were idempotent. Source appends in the directory store
did not stage or rewrite the session snapshot or metadata index.
Each append is synced before the operation is reported as recorded; a complete
snapshot is written at checkpoint commits, and the journal is then
removed only after directory publication. Older snapshots are upgraded before
the first journal append. Journal reads, appends, and recovery truncation use
validated descriptors without following a final-component symlink; this does not
protect against concurrent modification of an already-open inode. Reopening merges
snapshot and journal
records idempotently, rejects conflicting duplicate identities, and may discard
only a trailing incomplete journal record. This format is an initial
implementation detail, not yet the complete session format promised by this
contract.

The removed v5 TUI directory store capped the metadata index at `MAX_SESSIONS` (64) entries.
Tool intents, outcomes, and source records were bounded per session rather than
globally. Revision 6 removes these aggregate quotas; no automatic age-based or
silent deletion is performed. When live-session slots are full, old sessions
remain reachable through pagination and can be explicitly deleted with
`:session delete <id>` only when not open in a live runtime. Deletion is
permanent. Per-record limit errors are explicit; the user can restart in a
fresh session and delete an unneeded saved session separately.

Deletion runs in one background maintenance worker per TUI. The UI
keeps handling input and rendering, and reports completion to the originating
conversation even after a switch. While maintenance is outstanding, additional
storage commands are refused and new submissions preserve their drafts rather
than waiting for the same storage lock. Quitting does not cancel or roll back a
blocking filesystem operation; existing bounded process shutdown still applies.
Failures retain safe diagnostic details and advise reopening to reconcile any
partially published work before retrying. A disconnected worker is an uncertain
failure, never a success acknowledgement.

### Legacy import (unsupported; removed with 22W-F)

Revision-6 clients do not read, import or copy legacy snapshots.
`history.import` is rejected with the existing unsupported-capability
`migration-required` error on macOS/Linux, and Windows must return the same
rejection rather than add an importer. Startup fails closed on a legacy
layout without reading, importing or modifying it; the remaining legacy
notice/import code paths and conversion scripts are removed under 22W-F
without changing revision-6 behavior.

### Historical indexed snapshot publication and recovery (v5; unsupported)

The following revision-5 snapshot publication and recovery design is
historical, not supported behavior. Revision 6 uses append-only logs,
streamed metadata and recoverable publication; per-record bounds do not
form an aggregate quota on retained history.

Each checkpoint change is first staged as a complete private snapshot. A synced
`session-pending.json` metadata journal then names the target session and revision
(or explicit deletion). Publication renames the staged body, syncs its directory,
atomically updates the index, and removes and syncs the journal. Deletion records
the same durable intent before removing the index entry and body. Any failure
after durable intent blocks further access until reopening; reopening finishes
the pending operation idempotently without decoding unrelated histories. A
staging failure before durable intent cannot change the published session.
Unpublished staging files are removed and the directory synced on reopening
after pending recovery, so deletion does not leave abandoned staging copies.
Body sync uncertainty also blocks the outer store until reopen.
An interrupted operation may have completed and must not cause tool replay.
Index revisions are updated in memory only after successful index publication.
Session filenames encode ID bytes as lowercase hexadecimal to avoid collisions
between case-distinct IDs on case-insensitive filesystems.

The legacy adapter was Unix-only and used this snapshot publication model.
Revision 6 adds native Windows support under 22W through verified NTFS
private I/O behind the same revision-6 semantics, not this legacy design.
The legacy adapter accepted a dedicated directory; it created it with mode
`0700` or rejected an existing directory with group/other permissions. It
created snapshot and temporary files with mode `0600`, flushed the temporary
file, atomically renamed it, and synced the directory. An OS file lock
rejected a second writer for the same directory and was released when the
store handle/process closed. A failure
after rename can mean publication occurred but
durability could not be confirmed; callers must not blindly repeat external
effects to repair such a storage error.
After a post-rename directory-sync failure, the adapter rejects further reads
and writes until reopened, so stale in-memory state cannot overwrite the
published snapshot. Reopening reconciles the visible snapshot, but does not
retroactively confirm durability of the failed write. Re-recording an identical
intent or outcome for the same run/call is idempotent, including at capacity;
conflicting records and inconsistent denied outcomes are rejected before writing.

Before publication, encoded snapshots are checked against the same complete
validation and parser limits used on reopen, including the JSON node budget.
Before accepting an intent (including an identical intent), the store
also checks the eventual merged snapshot's bytes and JSON nodes, reserving one
bounded outcome for every pending intent. Source appends, unrelated outcomes and
checkpoint changes cannot consume those reservations. The current checkpoint
plus accepted records and pending outcomes must remain mergeable; this does not
reserve arbitrary future checkpoint growth, tool-result source content, or future
conversation turns. Byte accounting is conservative (one comma per new record,
1,024 bytes per pending outcome); a session can therefore stop before the exact
16 MiB limit. The journal has its own independent 16 MiB bound and is only cleared
after checkpoint publication. Reads of older histories remain possible even when
new writes cannot meet the reservations; no automatic truncation or tool replay
is performed. A cold selected-session load still decodes/replays bounded history,
and checkpoint publication still encodes and validates the complete snapshot.
The runtime bounds store-worker waits by live cancellation and the run deadline;
required outcome/source recording writes get a 5 s post-cancellation grace
(bounded by the deadline) rather than the short cancellation grace. Interrupted workers remain owned until termination; further
store-backed runs are refused until the host reopens and reconciles the store,
even if the worker later succeeds. Input admission reserves the run slot without holding the runtime
state lock during storage I/O. A cancelled input save returns a rejected submit;
it may still have published data and must not be blindly retried.

## Records

| Record | Required information |
| --- | --- |
| Session/checkpoint | Session identity, format revision, logical revision, accepted messages, selected profile metadata |
| Continuation data | Adapter identity/version, compatibility scope, bounded original data |
| Tool intent | Run/call/tool identity, implementation revision, validated arguments or safe references, relevant approved scope |
| Tool outcome | Original execution/effect/evidence state, bounded result or content reference, relationship to the intent |
| Interrupted run | Prior run identity and unresolved operations without fabricated completion |

Keep credentials out of records. Tool arguments, results, and continuation data may still be sensitive; apply retention/redaction policy without making recovery records misleading or unsafe to interpret.

## Accepted Save and Restore Defaults

Automatically save accepted input/turns and relevant operation records in configured local application storage outside the project. Do not place conversation history in the repository, upload it as model context by default, or persist each text delta.

Start a new conversation. Metadata listing and restoration occur only on explicit request and remain bounded; ordinary startup MUST NOT scan/materialize all history or restore the most recent session automatically.

Restoration loads history, not execution. It MUST NOT replay tools, restart interrupted tasks, or restore old per-call grants. It uses the current explicit profile/policy and validates compatibility before continuation. A later run receives a fresh identity.

Host-managed persistence under the selected storage policy does not require a model-tool approval for each checkpoint, and grants no arbitrary filesystem access. The physical data directory and format remain implementation choices.

On 2026-10-25, the project owner confirmed local persistent history for the next
implementation increment, rather than a runtime-only archive. Initial protection
is current-user-only filesystem access, without application-level encryption:
private storage directories and Unix files created with mode `0600`. Equivalent
protection on other platforms must be specified and verified separately. Do not
claim encryption or persist configured credentials. User/tool content may still
contain sensitive data; document that limitation and the retention policy.

Compaction changes the model-facing view, not original retained records. A
storage failure must prevent publishing a reduction that depends on recovering
unarchived sources. Persisting conversation, rebuilding model context, and
reconciling interrupted execution are separate operations; restoring a session
does not imply filesystem rollback or exactly-once execution.

## Modes and Durability

Persistent automatic-saving mode is the accepted default. Ephemeral mode MAY be selected explicitly for use cases or measurements; it must disclose that crash recovery and durable history are unavailable. Storage failure MUST NOT silently switch a normal session into ephemeral mode.

Every write acknowledgement MUST identify the promised durability level. Buffered acceptance is not crash-recoverable acknowledgement. A claim of crash recoverability requires an implemented and tested filesystem/database protocol, including relevant flush and atomicity behavior.

In persistent mode, side-effecting tool intent MUST reach the required durability level before dispatch. If that cannot be established, do not execute the operation. Side-effecting or uncertain external calls must be classified conservatively by host policy.

After execution, store the actual outcome without rewriting the original intent or erasing uncertainty. If outcome recording fails after effects occurred, surface storage failure and preserve the in-memory observation; do not retry the tool to repair a write.

## Crash Recovery

Recover a valid checkpoint and valid operation records without guessing away corrupted required data. A recoverable incomplete trailing record may be excluded only under the documented storage format, not arbitrary string repair.

Unmatched intents are uncertain after a crash, even if execution might never have started. Completed outcomes must not be replayed. Loaded unfinished runs are interrupted, not live runs, and require explicit reconciliation before any operation is repeated.

History loading MUST NOT execute tools, reconnect plugins, or reinstate expired approvals. Stored authorization history is evidence of an earlier decision, not a new grant.

## Consistency and Limits

Use an explicit single-writer or revision-conflict policy. A stale save MUST NOT overwrite a newer session silently. File identifiers and references must be validated through the storage/platform boundary rather than treated as trusted paths.

Load only the selected session on demand. Bound records, materialized history, and referenced output. Retention or compaction must preserve required call/result associations and provider continuation semantics; unsupported compaction fails explicitly.

Changing provider or adapter revision requires compatibility validation. Invalid or incompatible opaque state cannot be silently dropped while claiming lossless continuation.

## Required Tests

Cover automatic saves outside the project, default new-session startup, bounded explicit listing/restoration, no silent ephemeral fallback, interrupted writes, stale revisions, invalid formats, limits, intent durability failure, crash between intent and result, result-write failure after effects, recovery without replay, expired approvals, and incompatible continuation data.

Filesystem durability and recovery behavior require tests on Linux, macOS and,
after 22W, native Windows. Tests of an in-memory double alone are not evidence
of crash-safe file persistence.

## Related Documents

- [Execution design](../design/02-execution.md)
- [Security design](../design/06-security.md)
- [Tool](02-tool.md)
- [Configuration](05-configuration.md)
