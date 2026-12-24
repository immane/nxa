# Task 22: Unified append-only session store

**Status: 22A–22C implemented for macOS and Linux, 2026-12-24.**

Windows follow-up: [22W implementation handoff](22w-windows-session-store.md)
(proposal, not shipped behavior).
`DirectorySessionStore::open_append_only` selects revision 6 in an isolated
directory. The [storage implementation](../../crates/nxa-session/src/append.rs)
and Runtime support streamed validation, sparse reads, bounded restore,
per-session leases and recoverable metadata publication. The operation offset
map keeps up to 65,536 keys; misses after saturation scan the validated prefix.
This bounds memory but can make very large operation histories slow.

22B switched macOS clients to shared project bindings, session leases,
UI warnings and explicit conversion. 22C adds CLI-only inspection and
version-checked partial deletion. See the [operator instructions](../contracts/04-session-store.md)
and [measurements](../measurements.md). Linux now uses the same clients
with XDG state paths instead of desktop discovery.

**Superseding decision:** To reduce package size, macOS and Linux no longer
ship the conversion code or CLI. Only the standalone macOS script supports
conversion. The original built-in migration requirements below are historical;
startup still refuses legacy and interrupted stores.

## Original problem

The desktop Server uses the legacy `FileSessionStore` at
`~/Library/Application Support/nxa/desktop/sessions`: one `session-store.json`
snapshot containing every session, its operation journal, and a 16 MiB /
200,000-node limit. On 2026-12-23 the desktop store held 27 sessions and was
16,008,034 bytes against the 16,777,216-byte limit, with a 781,028-byte
operation journal. A normal run exceeded the remaining snapshot budget and
failed with:

- category `ResourceLimit`, guidance `Do not retry`
- persistence `SaveFailed`
- message `session merged snapshot capacity is exhausted; restart in a new session`

The TUI already uses an indexed `DirectorySessionStore` at
`~/Library/Application Support/nxa/sessions`, with per-session snapshots and
journals (about 2.2 MB locally). Today TUI treats the desktop store as a
read-only shared history source and copies a restored session into its own
store; continued turns are written only to the TUI copy. Project bindings also
have two formats in two files: desktop `session-projects.json` maps session to
catalog project id, while TUI writes workspace paths into
`tui-session-projects.json`.

The owner's direction is to remove the session-capacity failure by using
append-only session logs, unify the desktop and TUI paths, keep no hard session
size limits, and add manual partial-record deletion only through the CLI.

## Owner decisions

1. Desktop Server and TUI share one append-only directory for sessions:
   `~/Library/Application Support/nxa/sessions` on macOS. Do not keep a
   separate `desktop/sessions` production store.
2. Both clients share one `session-projects.json` beside the store. Do not use
   a separate TUI binding file.
3. Migration is exposed through the `nxa` CLI
   (`nxa sessions migrate --from legacy-v5`), not a standalone script. It only
   needs macOS path support because there are few users and no Windows
   migration is required.
4. Add a sparse offset index and/or rebuildable cache so loading, restoring,
   and paging do not scan the entire session log for every request.
5. Compression is reserved as an optional later phase, not part of the first
   implementation.
6. No hard limits on saved session count, cumulative storage or individual session size.
   Emit a soft warning when an individual session crosses 256 MiB. Keep
   per-record validation bounds for parser and memory safety.
7. Add manual partial-record deletion through the `nxa` command line.
8. Determinism and existing durability rules remain: side-effecting tool
   intents are durable before dispatch, conflicting records fail closed, and
   recovery never replays tools or erases uncertainty implicitly.

## Review and release constraints

The per-session log removes the failing merge step. Three changes must ship
together: stop budgeting future snapshots, bound **materialized** history
independently of retained history, and make every client use the same writer
and binding protocol. The implementation choices below are proposals, not
additional owner decisions.

The size gate applies to the **repacked arm64 DMG**, including the launcher,
multicall executable and resources. The [packager](../../scripts/package-macos-dmg.sh)
warns at 1,450,000 bytes and rejects **1,474,560 bytes or more**. Record
`1,474,559 - dmg_bytes` as usable headroom. Compare builds on the same
machine/toolchain with the same features; raw executable deltas do not
predict compressed size (see [measurements](../measurements.md)).

Baseline on 2026-12-23 (`f6ab8e2`, Rust 1.99.0, `release-package`,
`container`): signed `Contents/Resources/nxa` **4,575,072 bytes**, DMG
**1,466,666 bytes**, **7,893 bytes** remaining. Signing and image verification
passed. As in [Task 20](20-extensibility.md), a temporary `SWIFTC` overlay
hid the duplicate local `SwiftBridging` module map. This is one measurement,
not guaranteed room for new code.

Use the [0.5.2-beta.0 runtime baseline](../measurements.md#runtime-store-writes-052-beta0)
for the next comparison: 1,440,970 bytes, leaving 33,589 usable bytes.

- Repackage with `scripts/package-macos-dmg.sh <fresh-output-dir>` after the store
  replacement, client cutover and complete CLI, recording signed executable
  bytes, DMG bytes, delta and remaining headroom. Target no net DMG growth.
  If a slice consumes the remaining budget, recover space before proceeding.
- Extend the existing directory publication and journal codecs. Keep one
  strict record reader for validation, migration, paging and rewrite; retain
  v5 **reading** for migration but remove superseded Unix snapshot writers,
  merge reservations and shared-copy paths from the shipping call graph at
  cutover. Check Windows consumers before removing shared codecs.
- Use the multicall argument dispatcher and existing JSON, locking and
  diagnostic helpers. No second executable, database, compression library,
  general CLI framework or duplicate frontend migration logic. Start with
  sparse offsets in memory; justify a disk cache with cold-open measurements.
  Keep migration and safety checks in the actual release build.

## Target layout

One macOS store directory:

```text
~/Library/Application Support/nxa/sessions/
  index.lock                         # stable, never replaced with the index
  session-pending.json               # only during metadata publication
  session-index.json                 # session metadata, list index
  session-projects.json              # shared session -> project catalog id bindings
  locks/<hex>.lock                   # stable across log replacement/deletion
  sessions/<hex>/
    events.jsonl                     # authoritative append-only log
    offsets.cache.json               # optional, rebuildable sparse index/projection
```

`<hex>` is the existing lower-hex encoding of the session id. The store
directory is private (`0700`) and files are private (`0600`).

The desktop launcher (`packaging/macos/NXA/main.swift`) passes this directory
as `--session-store`, instead of `.../desktop/sessions`. The TUI default data
directory already resolves to this location. `nxa server --session-store DIR`
opens the same unified format for an explicitly selected directory.

### Append-only log

- `events.jsonl` starts with a versioned header line carrying the log format
  revision (new revision after the current snapshot revision 5), session id,
  and creation metadata.
- Each subsequent line is one typed record, reusing the existing record
  encoders/schemas:
  - `checkpoint`
  - `intent`
  - `outcome`
  - `source_batch`
- A source batch occupies one complete line so a crash cannot expose a prefix
  of a batch. A trailing incomplete line may be truncated during recovery, as
  the current operation journal already does. Complete but invalid,
  conflicting, or out-of-sequence records fail closed.
- Duplicate records with equal identity/content remain idempotent; conflicting
  duplicates and invalid ownership are rejected without modifying the log.
- Checkpoints are appended as records and the latest valid checkpoint wins.
  Stale logical revisions are rejected. No full-snapshot encode/rewrite occurs
  on checkpoint saves.
- Keep a per-record/per-append validation bound (the existing 16 MiB strict
  document limit) and checkpoint field bounds. Remove aggregate limits that
  apply to the whole session or all sessions.
- Source sequences remain contiguous per session during normal appends.
  Explicit partial deletion may rewrite the log and renumber remaining source
  records contiguously (see below).
- The format should allow future optional framed compression without changing
  record semantics or requiring a new logical format.

### Record and commit protocol

Use a distinct index format discriminator (the TUI already has a file named
`session-index.json`). Proposed header fields: `format`, `revision: 6`,
`session`, `generation`, `created_at`. A fresh opaque generation identifies
each creation or rewrite, including recreation with the same ID. Keep it
separate from checkpoint revision, index revision and source sequence.
Require a header and initial checkpoint before publishing a session.

1. Under the writer lease, check session identity, run ownership and checked
   sequence arithmetic. The first source is 1; cursor 0 means before it.
   Compare overlapping sources by sequence and full decoded value; validate
   the entire batch before appending only a contiguous new suffix. Compare
   operations by `(run, call, kind)` and full value; validate outcome against
   intent. Equal checkpoint revision requires equal content. Exact retries
   write nothing. Never dispatch again just because an intent matches.
2. Encode one strict UTF-8 JSON object plus LF. Apply the existing byte,
   node, depth and field checks to the encoded document including its envelope
   before I/O. Bound the reader **before** buffering a line. An oversized
   line, invalid header or invalid LF-terminated record is an error. Only
   an unterminated final record after a valid initial state is recoverable;
   readers ignore and report it, only the exclusive writer truncates and
   syncs to the last valid LF before appending.
3. Append through a validated private descriptor, sync the log, then advance
   the committed offset and acknowledge. Only the first source batch that
   establishes a title uses the indexed publication protocol; other source
   and operation appends skip the index. Keep the runtime's existing cancellation deadlines
   and worker ownership. A partial write or uncertain sync fences that
   session until reopen and reconciliation; no blind retry or tool dispatch.
   Removing merge reservations does not reserve physical disk for outcomes.
4. For create, checkpoint metadata changes, rewrite and whole deletion, adapt
   the [indexed publication protocol](../contracts/04-session-store.md#indexed-publication-and-recovery).
   Stage and sync new bodies outside the index lock. Under it, re-read the
   current index and bindings, validate the delta, then sync a pending entry
   with ID, expected/target revisions and generations, binding delta and
   action. For checkpoint append, include the old committed offset and
   intended revision; sync pending **before** appending. On recovery a
   missing/torn append leaves old metadata; a complete matching checkpoint
   rolls forward. Reject any other complete tail.
5. Sync affected directories after rename/unlink, publish bindings then index
   via synced private replacements, and clear and directory-sync pending last.
   All index readers check pending under lock; finish it idempotently before
   exposing either file. After uncertain publication block metadata access
   until reconciled. Never infer deletion from a missing or unreadable body.

### Locking and concurrent clients

The unified directory follows the per-session locking direction already
recorded in [task 17](17-shared-engine-bootstrap.md):

- An index lock is held briefly for session creation, deletion, index
  publication, and recovery.
- Each open session has an OS lock. A process holds the lock only while it has
  that session open for writing; different sessions can be active in the
  desktop Server, TUI, or Headless child at the same time.
- Opening a session already held by another writer fails with a clear
  "in use" error or an explicit read-only view. Do not break locks, fall back
  to memory, or silently allow two writers.
- This is shared persistent history, not live sharing: another process does
  not attach to a running session or inherit approvals/grants.
- `session-projects.json` updates happen under the appropriate lock and never
  hold it during model/tool work.

Take the stable session lock before the index lock; never wait for a session
while holding the index lock. If recovery finds pending work, release the
index lock, acquire the target lease and recheck pending under the index lock.
Return busy on contention. Never lock the replaceable log inode. Keep the
lease from create/explicit restore until runtime close or eviction **and**
completion of outstanding storage workers, including cancelled writes. A
failed restore releases its provisional lease. Track ownership within the
process too. For a read page pin one generation and committed extent; use
the owner's committed view or a short shared lease, otherwise report busy.

### Shared project bindings

`session-projects.json` is the canonical server format beside the store:
a map from session id to project catalog id (including `default`). Both
Server and TUI read and write this one file. TUI resolves workspace matching
through the same project catalog (`~/.config/nxa/projects.json` on macOS) and
the configured default project root.

The TUI-only `tui-session-projects.json` stays only in the backup. Existing
TUI workspace-path bindings are translated to catalog project ids by matching
canonical paths against the project catalog; unresolved or conflicting
bindings make migration fail with a report instead of being dropped silently.
With current local data, the four TUI bindings map to `project-7`.

The TUI no longer copies a session out of a separate desktop store: it opens
the unified store directly. Listing, restore, and continue use the same
persisted session; the per-session lock still prevents two writers.

Replace the Server's startup-only binding map as a source of truth. Resolve
paths in the host, pass validated IDs to the store, and recheck scope on
list, page, restore, update, delete and cache hits. Never infer `default`
from a missing binding or a startup label. Owner decision for macOS:
reject TUI `session.source = "local"` and unregistered or ambiguous
workspaces with explicit mapping guidance. Project removal must not
reassign history.

### Unlimited saved sessions and paged listing

- Remove `MAX_SESSIONS` from v6 creation, import, recovery and listing.
  Remove derived binding caps (`MAX_BINDING_ENTRIES`, `MAX_SERVER_BINDINGS`)
  from the unified path too. Legacy decoder bounds apply only to individual
  legacy inputs. Page sizes and concurrent runtime slots are not quotas on
  saved sessions. Never evict history to admit another session.
- Keep the two JSON files but stream entries in the same strictly increasing
  session-ID byte order. Validate each entry independently and reject
  duplicate or out-of-order keys. Do not apply the 16 MiB or node budget to
  either entire collection, or deserialize either into an unbounded map.
  Merge the ordered streams for project filtering. Stream updates into
  private replacement files outside the lock, then recheck the index revision
  under lock before publishing either file. Restage on conflict. Every
  binding change advances the index revision. Skip unchanged files.
- Add a metadata page operation to `SessionStore` with an exclusive cursor,
  bounded limit and explicit next cursor. Pin matching index and binding
  descriptors under the lock; read pages after releasing it. Bind cursors
  to revision and project scope, require refresh on mismatch, and resume
  after the last examined ID even when filtering yields an empty page.
  Apply this through Runtime, Server/Web, TUI and CLI. Exact-ID lookup and
  project removal must never infer absence from the first page.
- This first implementation trades linear metadata updates for a small
  package and bounded memory. Measure metadata update time and lock duration
  separately from log appends; consider sparse metadata seeks if needed.

## Sparse offset index and rebuildable cache

`events.jsonl` is authoritative. `offsets.cache.json` is advisory and can be
deleted, corrupted, or absent without losing data.

- On first selection stream-validate that session once, then maintain a
  per-open projection: generation, file identity, committed end, checkpoint
  offset, last source sequence and sparse `(first_seq, last_seq, line_start)`
  ranges at batch boundaries (~256 sources or ~1 MiB). Use checked 64-bit
  offsets. Never seek into a batch. Discard the projection on replacement,
  shrink or unexplained modification; fold only known append-only growth.
- Counts cannot validate operation retries. Index `(run, call)` to intent
  and outcome offsets, comparing original records on a hit. Keep payloads
  out of the index. Measure memory per entry; bound resident lookup tables
  by spilling sorted offset runs to private scratch space for large folds.
  Scratch failure may require a slower streaming lookup, never skipped checks.
- `load_source_records(after_sequence, limit)` seeks from the nearest sparse
  entry and reads only the requested page; it does not rescan from byte zero.
- `load_session` returns only the validated checkpoint. A persisted cache
  may hint at seeks but file size and identity alone cannot establish a valid
  prefix. Verify generation, bounds, line boundary, identity and requested
  sequence at the seek target; rebuild on mismatch. Never authorize writes
  or infer absence of unresolved operations from a disk cache. Do not encode
  an unbounded offset table as one strict JSON document.
- Cache writes are best-effort and never turn a durable log append into a
  failure. A failed or partial cache write is discarded/rebuilt on next open.
- `list_sessions` reads only metadata and bindings, never session logs.
  Server existence checks must use metadata instead of `load_session` to avoid
  materializing large histories.

### Bounded restore and caller changes

- [Current recovery](../../crates/nxa-session/src/lib.rs) collects every
  page in `RecoveredSession.source_records`, then [Runtime](../../crates/nxa-runtime/src/runtime.rs)
  restores images and trims the full vector. Replace that production path
  with a bounded window: start from `last_source_sequence`, read backwards
  in forward-ordered pages, retain whole exchanges within the existing item
  and byte budgets, then restore chronologically. Preserve omitted counts,
  image dependencies, interrupted calls and provider continuation rules.
  Never fabricate a context by splitting a dependency group. Fail explicitly
  if the required group cannot fit. Continue from the durable high-water
  mark, not the number retained.
- [SessionStore](../../crates/nxa-core/src/store.rs) promises **at most**
  `limit` records. Bound page bytes as well; advance by the last returned
  sequence, not requested count. A short page is not EOF. For reverse reads
  finish the requested range before reversing or use a bounded reverse
  window. Test a page boundary inside one batch.
- In [Server](../../crates/nxa-server/src/server.rs), replace `load_session`
  existence probes and per-row first-ten-source preview reads with scoped
  index metadata (omit unavailable previews). Distinguish missing, busy and
  storage errors. Cap scan work for filtered reverse history; return the
  next scanned cursor even on an empty filtered page. Bind pagination to
  generation so a rewrite forces refresh instead of mixing histories.

## Limits, warnings, and failure behavior

- Remove hard limits on total stored bytes across sessions and on individual
  session bytes; remove the 200,000-node merged-snapshot limit and the
  16,384 source-record / 4,096 intent / 4,096 outcome per-session counts.
- Retain per-record size/schema validation and checkpoint message/profile
  bounds.
- After sync, warn when `old_bytes < 268435456 <= new_bytes` for the log,
  excluding caches. Send a non-fatal diagnostic and TUI/Web notice from
  the writer. Reopen and cache loss cannot retrigger it; rewriting below
  threshold rearms it. Report already-large imports in the migration summary.
  Notification delivery is best effort across crashes, never a commit condition.
- If the disk or filesystem fails, report explicit `StorageFailure` /
  `SaveFailed`; do not silently fall back to ephemeral mode or clean history.
- No automatic age-based deletion or silent compaction. Explicit session
  deletion and explicit partial-record deletion are the only destructive
  paths.

## CLI entry points

Add a `sessions` subcommand group to the multicall `nxa` binary. Existing
commands remain unchanged.

### Migration

```text
nxa sessions migrate --from legacy-v5 [--dry-run] [--yes] [--store DIR]
```

- `legacy-v5` identifies the current old layouts:
  - desktop `FileSessionStore` snapshot revision 5 + operation journal
  - TUI `DirectorySessionStore` per-session snapshots + journals
- Reuse the existing strict decoders and validation code in `nxa-session`;
  report unsupported revisions clearly.
- `--dry-run` prints the migration plan (session counts, duplicates, TUI-only
  sessions, binding mapping, estimated bytes) without writing.
- Proposed `--store DIR` convention: `DIR` is the destination and old TUI
  root; look for desktop data only at `DIR/../desktop/sessions`. Reject
  aliasing roots. Never mix a custom store with the user's default history.
- Use read-only decoders rather than normal store open for inspection:
  no directory creation, pending recovery, truncation or cache writes.
  Report unfinished v5 transactions and require reconciliation before
  conversion. Validate journals as well as snapshots. Discover run ownership
  from legacy sources; reject ambiguous or missing owners. Verify that the
  staged ID set equals the full union, even when it exceeds 64 sessions.
- On confirmation:
  1. Require old clients to stay closed. Take a stable sibling migration
     lock also checked by new startup before it creates or opens the root.
     Hold both existing legacy `session-store.lock` leases in fixed path
     order through publication. Revalidate the plan under lock.
  2. Build in a private sibling staging directory **before** moving the TUI
     root. Keep TUI-only sessions and prefer desktop for duplicate IDs.
     Distinguish identical copies, prefixes and divergent histories. Report
     TUI-only turns and evidence left in backup for each losing copy; never
     splice branches by sequence. Reject conflicting project mappings or
     a choice that would hide unresolved effects from the active history.
  3. Reopen staging with the v6 reader; compare each selected checkpoint,
     ordered sources, operations, unresolved identities and binding. Sync
     files and directories. Persist and sync a sibling migration marker
     naming the staging, target and unique timestamped backup plus expected
     store identity. Leave `desktop/sessions` untouched.
  4. Rename the old TUI root if present to its backup, then rename staging
     into the vacant target without replacement. Sync the parent after
     each rename. These are **two** publications, not one atomic swap.
     Reopen and verify the target before clearing and syncing the marker.
  5. On retry inspect marker and identities under lock. Before the first
     rename validate inputs again; in the gap verify staging and backup
     before finishing publication; after the second rename recognize the
     matching target as published. Never overwrite a different target,
     guess from timestamps or auto-initialize in the gap. Report exact
     backup paths and any ambiguous state requiring manual recovery.
- After the new app is installed, startup with legacy files present and no
  unified index must fail with instructions to run the migration command, not
  create an empty store.
- Disk impact is small: observed old desktop data is about 16.8 MB (27
  sessions) and old TUI data about 2.2 MB. The new unified logs are expected
  to be comparable after deduplication; a staging copy adds roughly that much
  peak space, and backups can be deleted manually later.
- Only macOS paths are required for this migration command.

### Listing and selecting records

```text
nxa sessions list [--cursor TOKEN] [--limit N] [--json] [--store DIR]
nxa sessions records <session-id> [--after N] [--limit N] [--json] [--store DIR]
```

`records` shows source-history entries with sequence, kind, associated call id
(if any), size, and a bounded, control-escaped preview so users can choose
`--seq` values. Include the generation and committed byte offset as a
`generation:offset` version token. No raw operation arguments in previews.

### Manual partial deletion

```text
nxa sessions delete-records <session-id> --seq 12,15 [--dry-run] [--yes --if-version TOKEN] [--store DIR]
```

- CLI only for now; no TUI/Web partial-delete UI is required.
- Allowed only for an idle saved session with no active run; acquire the
  session's exclusive lock. Refuse if another process owns it.
- Select source-history records by `sequence`; backend resolves dependency
  groups (tool call/result pairing) and presents the resolved set in
  `--dry-run`/preview. Reject deletions that would leave an invalid tool
  call/result pair.
- Proposed stale-selection guard: return the version with dry-run output;
  require it with unattended `--yes`. Recheck after taking the lease and
  before applying an interactive preview. Reject zero, unknown or stale
  selections. Never hold the global index lock during confirmation.
- Resolve dependencies by owning run and call, including multi-call items,
  image references and continuation groups. Preserve **all** intents and
  outcomes with unchanged identities, even when associated sources disappear.
  Reject any rewrite that loses ownership or cannot preserve a valid context.
  Do not copy old checkpoints containing removed content: regenerate a
  bounded active view from retained sources with a newer logical revision,
  preserving compatible profile metadata. Reject if reconstruction is unsafe.
- Apply as an explicit atomic rewrite of that session's log: write a
  temporary file without the selected records, renumber remaining source
  sequences contiguously, validate recovery, fsync, rename, and rebuild cache
  and index revision using the pending protocol. Stream into a same-directory
  private replacement with fresh generation, omit empty batches and invalidate
  old previews, cursors and caches. Compare operation evidence before publish.
  This is the only normal operation allowed to rewrite a log.
- Default requires interaction confirmation; non-interactive use requires
  `--yes`; `--dry-run` performs validation with a counting sink and reports
  estimated net log-byte change and temporary space required without writing.
  Exit codes: 0 success, 1 operation/lock failure, 2 usage error.
- Document that physical rewrite cannot guarantee secure erase on APFS/SSD or
  in migration backups.

## Implementation slices

1. **Log store and format** in `nxa-session`: paged metadata without a
   session-count cap, per-session append-only log,
   streaming fold/recovery, record validation, removal of aggregate limits,
   256 MiB warning, per-session/index locks, and shared `session-projects.json`.
2. **Sparse index and Runtime**: per-open offsets, fast page seeks,
   bounded restore and corruption/staleness tests. Disk cache is optional.
3. **Unified clients**: server/bootstrap open the unified store; desktop
   launcher path change; TUI opens same store directly and removes
   `tui-session-projects.json`; update server existence checks to metadata;
   keep Windows/non-macOS behavior explicitly scoped.
4. **CLI**: `nxa sessions list`, `records`, `delete-records`, and `migrate`
   in the multicall executable, including `--dry-run`, confirmation, help, and
   exit codes.
5. **Documentation**: update [session store contract](../contracts/04-session-store.md),
   [web client design](../design/14-web-client.md), related task notes,
   storage/upgrade instructions, and CLI help.

Compression is intentionally deferred. If added later, it should preserve the
same record semantics and sparse-offset behavior without changing the public
CLI or requiring a second store migration.

## Compatibility and rollback

- Old snapshot revisions remain readable only through migration; production
  writes use the new append-only format.
- Old versions of the app expect the legacy snapshot path and must not write
  after upgrading without an explicit downgrade procedure. Keep backups and
  document that downgrading loses changes made after migration.
- The existing TUI legacy-import command may remain for old backups, but normal
  unified operation does not require import/restore copies.
- Migration preserves the selected copies; divergent TUI branches survive
  only in the backup. No tools are replayed and no approvals are restored.

## Validation

Add deterministic tests for:

- creating, reopening and continuing sessions beyond 64 and both old binding
  caps; page through every matching ID exactly once at a stable revision,
  including sparse project matches, and reject stale cursors after mutation;
- streaming index and binding fixtures beyond the old document budgets,
  without materializing all entries or silently dropping later sessions;
- appending source history and operations beyond 16 MiB and 200,000 JSON nodes
  and across multiple sessions with no cumulative cap;
- 256 MiB warning behavior using an injectable threshold; warning does not
  alter writes;
- restart/recovery with trailing partial line, corrupt complete record,
  conflicting duplicate, and stale logical revision;
- sparse cache hit, missing/corrupt cache rebuild, stale log identity, and
  paging correctness after seek;
- unified store access from two clients on different sessions, same-session
  writer exclusion, and shared `session-projects.json` updates;
- migration fixtures for desktop + TUI overlap, TUI-only sessions, project
  path-to-id mapping, dry-run, idempotent retry, interrupted staging, and
  legacy-startup refusal;
- manual delete: selection, paired tool call/result validation, preservation of
  uncertainty evidence, sequence renumbering, atomic rewrite failure, cache
  rebuild, and CLI exit codes/confirmation;
- server/TUI session listing, restore, continue, deletion, project removal,
  and history paging against the unified store.

Inject failures before and after each pending sync, log sync, rename and
directory sync. Reopen twice and assert one consistent generation, binding
and evidence set. Include simultaneous processes, cancelled workers, stale
deletion tokens, checkpoint content removal, backup-only divergent turns,
and a migration exceeding 64 distinct IDs. Test on macOS and Linux for the
Unix store; keep macOS migration fixtures separate.

Measure cold selection, warm tail restore, reverse paging and peak memory on
the same history at increasing sizes. Count log reads: zero for ordinary
listing, one validation pass on cold selection, no prefix rescan per warm
page. Exceed each old record count independently. Verify the final packaged
CLI against disposable fixtures and run
`scripts/check-macos-dmg.sh <fresh-output-dir>/nxa-macos-arm64.dmg`.

Run affected-package Cargo checks sequentially as required by
[docs/testing.md](../testing.md). Do not run concurrent Cargo commands against
the same target directory.

## Open decisions

- Whether `delete-records` should later accept call/run selectors in addition
  to source `--seq`, and whether a later explicit whole-run deletion command
  should remove paired operation evidence.
- Whether optional compression is worth adding after measuring real long-session
  write/read and disk costs.
