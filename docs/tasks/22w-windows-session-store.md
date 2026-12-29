# 22W — Unified Windows session history: implementation handoff

**Status (2026-12-29): 22W-A through 22W-F implemented and natively tested on
Windows 11 x64 MSVC; not yet shipped.** Native storage, backend, client,
maintenance CLI, legacy-removal, installed portable-package smoke and
history read/working-set measurement evidence is recorded below and in
[measurements](../measurements.md). Remaining release gates are explicit
public-flag confirmation and hardware power-loss durability evidence.
Packaged Beta desktop/MXC, branded startup and disposable-profile
GUI/WebView2 acceptance passed at `86a381c6` (recorded below). The signed
macOS DMG comparison passed at `69078f30`. Start from the published
[v0.6.0-beta](../releases/v0.6.0-beta.md) code (`22556d0a`, 2026-12-28).
Tasks 23–25 are delivered work. Preserve their store resolution, task
behavior and core boundaries. The [Task 25 release record](25-core-stabilization-and-modularization.md#25h--release-060-beta-and-freeze-criteria)
documents the shipped Windows CLI checks; native v6 storage and the
packaged desktop/MXC acceptance are recorded below. Check the current
branch and diff before starting; do not reset to the tag.

**Owner decision:** Windows has no installed history to support. Ship only
revision 6. No Windows/v5 reader, converter, migration, downgrade support
or old-writer interoperability is required. Existing macOS/Linux v6 stores
must continue to work.

## 1. Assignment and boundaries

Deliver the [Task 22](22-append-only-session-store.md) user experience on
**Windows 11 x64, native MSVC, local NTFS**. A user can save in Desktop,
close a session, continue it from the packaged TUI, and inspect the same
history with `nxa-cli.exe sessions`. A different checkout cannot discover,
restore, continue or delete it. Two processes may write different sessions
in one checkout. At most one may own a given session.

Read [AGENTS.md](../../AGENTS.md), [testing](../testing.md),
[Windows port](16-windows-native-port.md) (private storage, managed history,
desktop and acceptance sections), [Windows packaging](../../packaging/windows/README.md),
[store](../contracts/04-session-store.md), [configuration](../contracts/05-configuration.md)
and [stdio](../contracts/06-stdio-protocol.md). Use the current code for
implemented behavior. Some earlier Windows notes describe only the first
snapshot reader. This document is a plan, not evidence of native acceptance.

### Decisions to preserve

- No product quota on saved sessions, total bytes, one log's size, total
  source/intent/outcome records or total JSON nodes. Retain strict individual
  record, parser, request, page, transport, context and live-session bounds.
  Never truncate valid history to fit a prompt. Crossing **256 MiB** emits
  an advisory warning, not a write failure. Rearm after shrinking below it.
- Persist accepted input and required source batches in order; acknowledge
  a side-effecting intent durably **before** dispatch. Preserve exact retries,
  conflicts, uncertainty and cancellation semantics. Restore is inert: no
  replay, automatic resubmission, restored grants, credentials or live tools.
- Explicit workspace ownership. Reject `session.source = "local"`, ambiguous
  mapping, missing required identity and unsupported overrides with actionable
  guidance. Never infer ownership from a title, a drive-letter spelling,
  the last viewed session or the string `default`.
- Partial deletion is CLI-only. Keep existing whole-session controls and
  their authorization checks. No automatic pruning, compression, cloud sync,
  replacement of the Windows sandbox, or expansion of tool permissions.
- **Owner decision: no legacy compatibility is required.** Do not read,
  convert, relabel or migrate existing v5 or Windows snapshot history.
  After the v6 cutover, remove the superseded snapshot implementations and
  decoders rather than preserving compatibility readers. On an existing old
  layout, fail closed without modifying or deleting user files, and document
  a clean reset/backup path. A converter is out of scope.
- Match current macOS/Linux revision-6 behavior on Windows. Client, CLI,
  stdio and Server semantics (startup, listing, restore, dispatch durability,
  project isolation, `session.source = "local"` rejection and legacy-layout
  refusal) must be the same on Windows. Do not add Windows-only observable
  behavior, and do not change shipped macOS/Linux behavior while sharing the
  engine.
- Keep Chinese translation enabled. Shared-code changes must keep the
  signed macOS DMG **strictly below 1,474,560 B** (warning at 1,450,000 B).
  The published v0.6.0-beta DMG was **1,453,034 B**; the earlier
  [local integrated build](../measurements.md#task-25-combined-macos-builds)
  was 1,457,770 B. Neither is a substitute for the fresh comparison below.
  Do not remove safety checks, locales or shipped features to make it fit.
- **Zero macOS package growth.** Windows support must not increase the signed
  macOS DMG. Measure a fresh baseline from the pre-Windows source revision
  using the same toolchain and build settings, then require the final DMG
  to be **less than or equal to that baseline** and strictly below 1,474,560 B.
  Keep Windows-only code and dependencies behind the target-specific `cfg`
  boundary. Shared Rust code must avoid new generic instantiations, trait
  objects, dispatch registries or formatting paths visible on macOS. Merely
  placing code in a Windows module does not excuse growth elsewhere.
  If a shared change increases the DMG, rework it without removing features,
  Chinese translations, safety checks or tests. If zero growth cannot be met,
  stop and report the measured delta for an explicit owner decision; do not
  silently ship a larger macOS package.

### Proposed Windows choices to confirm before public cutover

These platform storage and selector choices must preserve the current
macOS/Linux revision-6 user-visible behavior described above.

1. Keep one managed store **per existing NTFS checkout identity**, shared
   by all Windows clients of that checkout. Use a `v6` child and one
   `session-projects.json` there. Do not collapse all Windows projects into
   one global `default`. If a global store is required, stop for a project
   registry design before implementing the binding layer.
2. Treat a verified Desktop folder selection or explicit `--tools-root` as
   the Windows project binding, and preserve current macOS/Linux first-run
   behavior: an interactive TUI in a valid workspace starts and opens its
   checkout store without preconfiguration, while ambiguous or missing
   ownership fails with actionable guidance. Never infer ownership from a
   title, a drive-letter spelling, the last viewed session or a historical
   `default` from another checkout. Document a working PowerShell command.
3. Keep standalone Server and direct Headless persistence opt-in with the
   same user-visible history semantics as macOS/Linux. Proposed standalone
   Server flag: `--history-default --tools-root DIR`. Proposed maintenance
   selector: `--project DIR` (required on Windows). Do not enable arbitrary
   `--session-store`, `--history DIR` or Unix `--store` paths because the
   Windows private-storage boundary requires the verified Known Folder.
   Confirm naming and CLI flag behavior before shipping.

Begin with platform-independent tests and private I/O work if decisions
are pending. Record the chosen policy in the contracts before wiring user
defaults. Do not describe a proposed command as already available.

## 2. Starting map: inspect these symbols first

### F0 — Prepare for removal before 22W-A

Capture the pre-change test and signed DMG baseline first. Use the following
as separate OpenCode Go / DeepSeek Flash Max assignments. Review each diff
before starting the next. F0 changes tests and fixtures only; production
removal stays in 22W-F.

| Assignment | Scope and exit condition |
| --- | --- |
| F0-1: read-only inventory | Trace each legacy definition to production and test callers, target/feature gates, v6 replacement and deletion prerequisite. Include scripts, public exports and non-Unix fallbacks. Report in the handoff, not a new tracking file. |
| F0-2: Runtime tests | In `crates/nxa-runtime/src/runtime.rs`, `runtime/archive.rs` and `runtime/context_compaction.rs`, move applicable persistence tests to real v6 stores. Preserve close/reopen, compaction, archive retrieval, uncertainty and no-replay assertions. |
| F0-3: client tests | Work one crate at a time: Server, Headless, local TUI, then TUI. Replace legacy writers in rejection tests with synthetic on-disk entries. Assert refusal and unchanged files. Identify obsolete compatibility-only tests for removal in F. |
| F0-4: shared fixtures | Prepare the fixed bytes and independent expected results in 22W-A step 1. Use the same inputs for Unix and native Windows; do not regenerate expectations with the codec under test. |

Keep tests that need a native v6 backend until their replacement can run.
Do not substitute an in-memory store, skip tests, narrow target coverage or
change production behavior to make fixtures pass. Report semantic differences
with the failing case and defer that case to the integration owner.

After F0, Flash can handle isolated test registration, CLI argument tests,
installed ZIP smoke tests, CI wiring and documentation. The integration
owner defines and reviews the I/O boundary, NTFS access checks, lock order,
lease lifetime, publication and recovery protocol, then verifies native
evidence and package size. Assign mechanical removals only after confirming
their callers have moved.

### Current implementation

| Area | Baseline and required change |
| --- | --- |
| `crates/nxa-windows/src/app_data.rs`, `ntfs.rs`, `ntfs/private.rs` | `AppData::open_project_sessions` binds the Known Folder and `BoundRoot::storage_key()` and acquires the legacy `owner` lock exclusively. Keep the identity check; replace `owner` with the v6 checkout/maintenance guard, split binding from lifetime ownership. `open_child` can create directories. A read-only inspection needs a genuine open-existing path. |
| `crates/nxa-session/src/windows_snapshots.rs` and `windows_snapshots/{store,journal,operations,selection}.rs` | Distinguish `WindowsSessionSnapshots` from the runtime `WindowsSessionStore`. The latter scans bounded entries, takes a project-wide lease and folds bounded history. This is legacy code: remove it after the Windows v6 cutover instead of preserving a compatibility reader or tests. `WindowsDesktopSelection` maintains two presentation slots that move to the v6 path. |
| `crates/nxa-session/src/lib.rs`, `shared.rs`, `append.rs`, `append/{index,log,unified,tests}.rs`, `append/log/rewrite.rs` | Unix and Windows x64 MSVC share the v6 reader, fold, pagination and dependency planner. Runtime writers remain Unix-only. Keep one evidence validator and isolate host I/O. Delete superseded v5 stores and legacy readers once no supported path uses them. |
| `crates/nxa-core/src/store.rs`, `crates/nxa-runtime/src/` | Trace `SessionStore`, `SessionStoreHandle`, `StoreWrite`, indexed handles, runtime forks, restore windows, worker timeouts and size notices. Preserve durability and lease ownership through delayed worker completion. |
| `crates/nxa-bootstrap/src/lib.rs`, `session.rs` | Extend the shipped 23C entry points `open_server_history`, `project_history` and `open_workspace_history`. Replace the non-macOS/Linux `FileSessionStore::open` fallback with verified Windows opening or an explicit unsupported error. Never convert a failed managed open to `None`. |
| `crates/nxa-server/src/{cli,server}.rs` | Currently `windows_beta && windows_desktop_handoff` opens `WindowsSessionStore::open_for_project`; `set_windows_session_store` attaches selection and `startup_project_history`. Audit every use of `windows_selection`, `session_project`, `indexed()` and project routing, not just startup. |
| `crates/nxa-headless/src/stdio.rs`, `crates/nxa-tui/src/{cli,session_source}.rs`, `crates/nxa-tui-local/src/lib.rs` | `--history-default` currently calls `default_data_dir()` which returns `None` on non-Unix. Resolve managed history **after** the actual tools root is known. Keep stdio TUI independent of filesystem implementation details. |
| `crates/nxa-cli/src/main.rs`, `tests/behavior.rs` | Reuse the existing parser, safe previews, JSON, confirmation and exit status handling. Split platform store selection from command logic. |
| `packaging/windows/{main.cpp,owned_server.cpp,build.py,package.py}`, `.github/workflows/{windows-port,release}.yml` | Verify the sibling executable, explicit project handoff, startup error path, packaging and installed command checks. Only change launcher code if the existing handoff is insufficient. |

Check `Cargo.toml` target dependencies and feature propagation for each
crate. Use the existing `all(target_os = "windows", target_arch = "x86_64",
target_env = "msvc")` support boundary. Storage and offline maintenance
must work without MXC. Keep `windows-beta` for the existing Beta tool and
desktop paths. Do not widen all `cfg(unix)` or `cfg(target_os = "macos")`
branches: clipboard, terminal, diagnostics, Unix lock and launcher code differ.

## 3. Storage design and invariants

Proposed layout, relative to the **verified** Local AppData Known Folder.
Names in angle brackets are derived internally, never concatenated user paths.

```text
nxa/sessions/<existing-storage-key>/
  desktop-view/                 last-view-a, last-view-b (presentation only)
  v6/
    session-index.json          sorted metadata, revision and epoch
    session-projects.json       same key order, one binding per live session
    sessions/<session-hex>/
      events.jsonl              authoritative per-session history
      ...                       lease and transaction artifacts as required
```

Legacy `owner/` and `initial-<hex>.*` entries are not read, migrated or
updated, and no compatibility lock domain is required. Only `v6/` and the
presentation-only `desktop-view/` belong at this level. If the target
checkout directory contains legacy or unknown entries outside those
permitted entries, fail closed without modifying them and direct the user to
back up and remove or reset the old store manually. A `desktop-view/`
selection never authorizes history: load it only after validating the
referenced ID in this checkout's v6 store.

Preserve the existing storage key (volume/file identity plus creation
information); never derive it by lowercasing or hashing a path string.
Use the existing v6 ID encoding and validation, including case-distinct
session IDs. Check maximum encoded component length on NTFS. Distinguish
the Windows physical key from v6 logical project IDs: `index::project_id`
accepts `default` or positive `project-N`, not arbitrary NTFS keys. Under
the proposed design `default` is valid **only inside the verified checkout**.
Reject named projects without a verified mapping. Do not leak an ID,
preview or cursor across checkouts, even when two fixtures use the same ID.

### 22W-A — Separate the common engine from host I/O

1. Freeze example v6 logs and expected results using synthetic data. Cover
   header, checkpoint, `source_batch`, `intent`, `outcome`, malformed lines,
   exact/conflicting retries and an intent without an outcome. Use the same
   fixture bytes on Unix and Windows. Keep format revision 6 unless the
   owner approves a schema change. Do not add Windows-only event variants.
2. Inventory `std::os::unix`, `rustix`, `fs::`, `File`, `Path`, metadata
   comparisons, locking, generation creation, truncation, staged rename and
   sync calls throughout `append`, including `rewrite.rs`. Extract only the
   operations that differ. Prefer small target-specific modules with the
   same internal contract over a generic filesystem framework.
3. Keep type parsing, sequencing, duplicate comparison, sparse offsets,
   bounded restore, metadata streaming, `Plan` and `Log::verify_evidence`
   common. Keep `ProjectMapping`'s Unix path resolution and Unix startup guards
   out of the Windows build. Split shared tests from Unix fixtures that
   assume `mode`, inode numbers, symlinks or a Unix temporary directory.
4. Verify Unix tests and package size before introducing a new Windows
   writer. **Exit:** one engine with unchanged Unix behavior and no fake
   Windows success branch. Compare a signed macOS DMG from the unchanged
   fixture commit with one from 22W-A using the same toolchain; avoid
   abstracting or monomorphizing paths that exist on macOS unless the final
   DMG remains at or below its baseline.

### 22W-B — Implement native private I/O in `nxa-windows`

Keep unsafe code and OS handles behind this crate's existing boundary.
Follow existing safety comments and ownership rules. Keep it independent
of session formats, tools and frontends. Before coding, verify any new
native calls against the pinned bindings and official Windows documentation.

| Required operation | Acceptance condition |
| --- | --- |
| Bind/create or inspect existing | Resolve Known Folder and verified project handles; reject overlap in either direction, reparse traversal, unsafe ACL/owner, unexpected streams, nonregular files and multiply linked data. Validate and use the same handle. No fallback to environment paths, the workspace or temp. |
| Bounded reads and stable identity | Use independent positioned reads for retry lookups; never disturb a sequential fold. Bind offsets to file identity, generation and checked length/change state. Revalidate after replacement or external mutation. Handle short reads and integer overflow. |
| Append and repair | Write complete LF-terminated UTF-8 records against the expected committed end under the writer lease. Acknowledge only after the required flush. Allow repair of an incomplete final record only under exclusive ownership. Never repair a corrupt complete line by skipping it. |
| Create, replace and retire | Stage in the same verified private volume; publish new files without clobbering unexpected entries. For replacement, validate original and staged identities, preserve private access and fail closed on stale targets or sharing conflicts. Retire only known transaction-owned files. |
| Reader/writer coordination | Define allowed sharing for read, append, replacement and retirement. Test held readers, process exit, handle inheritance, antivirus-style sharing violations and independently opened handles. Busy is not missing. |
| Metadata durability | Document actual data and namespace guarantees. Prove the recovery protocol under interrupted publication. Do not substitute a no-op for Unix directory sync or claim power-loss durability based only on process-kill tests. Block production cutover if the required guarantee cannot be shown. |

**Open release blocker (2026-12-28):** The existing
[NTFS create primitive](../../crates/nxa-windows/src/ntfs/create.rs) flushes
the staged file *before* a no-replace rename. This does not prove that the
new name survives power loss. The documented
[file flush](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-flushfilebuffers)
and [rename](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-file_rename_info)
operations alone do not establish the required ordering for a standard
user. Before enabling a writer, document how the pending marker, body,
bindings and index remain recoverable if any namespace change is lost.
Prove the ordering or supply a recovery state table and native evidence for
an alternative publication protocol. Inspection tests and cross-builds do
not clear this gate.

**Native directory flush investigation (2026-12-29).** Microsoft describes
[NTFS directory metadata flushes in MS-FSA](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-fsa/0de7dc40-9627-437e-a4df-c4696cdc3d02)
and [data and metadata flushing with zero flags](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/ntifs/nf-ntifs-ntflushbuffersfileex).
These are reasons to test a writable, verified directory handle. They do
not establish that a standard user can obtain that handle and persist the
required sequence through the user-mode API. The opt-in probe below tries
directory `sync_all` after publication, move, retirement and child creation.
Record the actual OS error on failure. Success establishes API acceptance
only. Before relying on it, test loss of power at each barrier, including
first creation of every parent and the transaction intent itself.

**Recovery review (pre-cutover).** The [shared recovery code](../../crates/nxa-session/src/append/index.rs)
can use only evidence that survives the interruption:

| Visible state | Recovery boundary |
| --- | --- |
| Pending marker and old epoch | Match the old row, validate the body and any required stage, then finish publication. An incomplete append can roll back only at its recorded, validated boundary. |
| Pending marker and next epoch | Verify the new row and final body. A surviving staged binding map can complete creation or deletion. Missing committed data cannot be reconstructed from the index. |
| Missing marker with changed body or abandoned stages | There is no pending transaction to replay. A valid older index alone cannot prove the latest acknowledged state. |
| Unexpected epoch or inconsistent evidence | Refuse recovery rather than choosing files by timestamps. |

Preallocated slots still require durable first creation and a way to detect
rollback of all visible generations. The private stream, guard and update
primitives cover existing-file I/O only. A reader excludes updates until
closed, so a future Windows adapter must release idle read handles before
releasing the session lease. It must revalidate a fresh stamp on reopen and
reconcile uncertain bytes under exclusive ownership before retrying.

**Candidate for fixed-name Windows publication (not enabled).** A
[rename](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/ntifs/ns-ntifs-_file_rename_information)
identifies the source by handle but has no expected target ID field.
The [replacement probes](../../crates/nxa-windows/tests/ntfs/replace.rs)
exercise the race where a different object now occupies the target.
Do not use an overwrite rename after a separate target check. Instead,
consider two same-directory moves, each to an unoccupied name. This
creates a visible gap; it is **not** an atomic replacement.

The following is a per-file recovery requirement, not a new v6 format.
It assumes a proven durable intent identifying the checkout, transaction,
old object O, staged object N and reserved backup name. All cooperating
readers must check for pending publication under the metadata guard before
interpreting a missing name. Validate identity, privacy and contents on
reopen; a stamp captured before closing or moving a file may be stale.

| Live | Stage | Backup | Action with matching intent |
| --- | --- | --- | --- |
| O | N | absent | Move verified O by handle to the unused backup name. |
| absent | N | O | Promote verified N without replacement. A collision leaves both objects for recovery. |
| N | absent | O | Verify the complete new generation, including bindings and operation evidence. Keep O until the transaction commit is durable. |
| N | absent | absent | Accept only with independent proof of commit and authorized retirement. |
| Other combination or unknown occupant | — | — | Stop; never overwrite, unlink or infer ownership from a filename. |

Each transition still needs fault injection and two reopens. A missing
intent, namespace rollback or unprovable first creation cannot be resolved
by this table. The existing v6 marker alone does not record those physical
identities. Do not change its schema or enable this protocol without the
required design approval and native evidence.

`PrivateWriter::append_existing` compares the complete old byte buffer
and takes a total size limit. It is useful for the older bounded files,
not for an unbounded v6 hot path. Do not pass `usize::MAX` and reread
the entire log. Likewise do not implement v6 listing via `SCAN_LIMIT`,
`MAX_SESSIONS` or a single capped directory listing. `try_writer()` alone
does not establish per-session cross-process ownership.

**Exit:** native tests prove access checks, no-create inspection, streaming
I/O, same-volume publication, shared readers and exclusive writers with
separate processes. Include error injection on write, flush and publication.

### 22W-C — Integrate logs, leases, metadata and recovery

**Partial implementation (2026-12-29).** `ManagedV6::coordinate` holds
`v6/checkout.lock` and revalidates the checkout layout and project key.
Normal opens may create the shared guard; inspection and exclusive
maintenance require it to exist. `WindowsHistoryInspection` uses the
shared index reader, log fold and deletion planner. It rejects pending
publication, requires `default` bindings and releases pinned body streams
before dropping each session lease. A one-session cache retains the fold
without a file handle. Each read reacquires the lease, checks metadata,
opens a fresh private stream and compares the full row and file stamp
before reusing sparse offsets. Bounded restore uses the shared exchange
window. A Windows test traces body read offsets for cold and warm pages.

The synthetic-only append probe takes an exclusive existing lease and
refolds independently of that cache. It validates one LF-terminated event
before tail repair, refuses changes requiring index publication, closes
all readers before opening the expected object for update, and checks
identity, length and exact retry after reopening. It cannot mutate a
managed checkout. This covers existing-file integration in tests; it does
not supply a runtime writer or transaction recovery.

Windows cursor scope is `w6-` plus the SHA-256 hex digest of the verified
checkout key. Preview versions include generation, committed length and a
digest binding checkout scope, session ID, file identity, physical length
and write/change stamps. These are stale-read checks, not authorization. Unix token
formats are unchanged. Update Windows CLI version parsing before cutover.

`WindowsHistoryInspection::open_existing` resolves the Known Folder,
requires the existing checkout guard and reads the first metadata page.
It does not create a store. The synthetic rewrite probe reacquires an
exclusive session lease, refolds, checks the version and streams a new
`events.new` without replacing any occupant. It reopens and checks the
stage, checkpoint and operation bytes; it never publishes the live name.

**Core Windows v6 backend (2026-12-29).** `WindowsManagedStore` now opens
normal or maintenance checkouts through the verified Known Folder and
checkout guard, initializes a clean v6 store, and implements the common
`SessionStore` writer operations (create, source batches/title, checkpoints,
intent/outcome appends, restore windows, whole deletion and maintenance
record rewrites) with the shared v6 codec, fold, sparse offsets and
dependency planner. Metadata publication stages index/bindings, writes a
durable pending marker, uses same-directory no-replace moves for the live
index, bindings and rewrite body, flushes the verified directory namespace
after every namespace change, and resolves pending create/delete/rewrite/
append transactions from content validation without timestamps. Native
fixture tests cover every create/delete/append/rewrite publication boundary,
torn append rollback, unproven rewrite refusal, two reopens, managed Known
Folder initialization, maintenance rewrite evidence preservation and legacy
layout refusal. `nxa-windows` also exposes the verified directory namespace
flush used by these moves. Native Windows 11 x64 execution of the library
and probe tests passed locally; hardware power-loss validation and the
pending public binding/selector choices remain release gates, and production
clients still use the old backend.

Windows CI registers synthetic checkout contention, read-only inspection,
two-session child contention, interrupted appends, rewrite staging
and interrupted two-move tests. The two-move harness keeps identities
in the parent, so it tests process termination, not persistent intent or
power-loss ordering. Native Windows 11 x64 NTFS execution and the durable
publication design remain outstanding. Production clients still use the
old backend.

- Establish one lock order: checkout/maintenance guard, session lease,
  short metadata publication lock. Do not wait for a session
  while holding the metadata lock. Define recovery's acquire/recheck loop.
  Listings must not hold a writer lease or open every log. Give runtime
  forks independent session owners. Keep leases alive while a storage
  worker can still finish a write after cancellation.
- Use a new private checkout/maintenance guard owned by the managed store;
  no legacy `owner` lock interop is required. Prove two v6 clients can share
  the checkout and that a second maintenance or incompatible store cannot
  coexist. Old binaries are unsupported and must not be run against a v6
  store; document that downgrade risk rather than fencing them.
- Match the common append order and logical revisions. An identical
  retry is idempotent; conflicting payload, owner or sequence fails.
  Accept only the established pre-dispatch exception (`Denied`/`Failed`,
  `NotStarted`, `HostObserved`) without a dispatch intent. Do not invent
  evidence. After uncertain I/O, stop writing and reconcile on reopen.
- Stream sorted metadata and bindings in tandem. Preserve epoch, offsets
  and project scope; reject stale cursors, duplicate/missing keys and
  inconsistent generations. A filtered empty page with a cursor is not EOF.
  Check cursor behavior across two checkout roots with equal epochs.
- Follow `index.rs` pending transactions for create, delete and rewrite.
  Validate staged data before mutation; make recovery intent durable before
  irreversible publication. Reconcile old/new identities, log, bindings
  and index before clearing the marker. Preserve evidence on both sides
  of replacement. Never guess which file wins from modification time.
  If native replacement semantics require a different publication scheme,
  document a state table and platform tests before adopting it.
- Rebuild sparse offsets in one cold validation pass. Avoid prefix scans
  for warm reads, bound previews and restore frames, invalidate caches
  on replacement, and feed the existing size-warning path. Verify new
  generation creation uses the project's supported entropy/identity path.

**Recovery oracle:** before publication, a failed operation leaves a
recoverable old generation; after publication, recover the validated new
one. A durable pending record may require completion, not rollback. Mixed
or unknown identities, corruption or evidence disagreement must block
writes. Reopen twice after each injected fault and compare the session,
binding, generation, source sequence, operation evidence and visible list.

## 4. Client cutover

Indexed Server extension restore checks the saved project in the index
before binding a grant. Attaching an indexed store discards any previously
loaded sidecar. The clean-cut policy also applies to Unix: a legacy
snapshot beside a valid v6 index must block startup without modifying
either history. See [22W-G](#22w-g--complete-legacy-v5-cleanup).

Reuse the shipped [23C integration boundary](23-unified-engine-and-platform-boundaries.md#22w-de-integration-boundary)
once 22W-A through C supply the native backend.
The Windows cutover does not depend on Helper or inbox changes. Keep the
pre-Windows package comparison separate from concurrent engine refactoring.

### 22W-D — Bootstrap, Desktop, Server, Headless and TUI

Use a single managed opener accepting a verified workspace and opening
intent (normal, inspection or maintenance). Pass an indexed store handle,
not a serialized private path. Keep project identity tied to the actual
tools root through selection, restore and dispatch. Revalidate on project
switch; close or reject stale handles rather than retargeting them.

| Client | Required behavior and test |
| --- | --- |
| Desktop | Keep `nxa.exe` → sibling `nxa-cli.exe server` handoff, selected folder, authentication, ready signal and existing Beta prerequisites. Attach the managed indexed store before readiness. Load `desktop-view` only after validating the referenced ID in this checkout. Missing/deleted selection cannot resurrect history. |
| Standalone Server | Preserve ephemeral mode when no persistence is requested. With the approved managed opt-in, reuse the same checkout store. Do not enable arbitrary Windows storage paths, relax strict tools, or advertise MXC for storage-only operations. Test pre-Beta and Beta builds. |
| Headless | Resolve `--history-default` using the selected project rather than `default_data_dir()` on Windows. Reject conflicting selectors before opening. A requested open failure returns a sanitized startup error before `ready`; advertise `history` only for a real handle. No history request remains ephemeral. Route list/restore/delete through project-scoped handles. Reject legacy snapshot import with the same `migration-required` behavior as current macOS/Linux instead of implementing compatibility. |
| TUI | Trace `load_session_config`, `resolve_tools_root`, `ResolvedSessionSource` and the child arguments/environment. Preserve `OsString` paths and the packaged self-stdio launch. Do not add a production `nxa-session` dependency to the thin TUI. Cover the supported local backend separately. Avoid a shell or `PATH` lookup. Show actionable mapping, busy and unavailable errors; do not enter a misleading empty session picker. |
| Web and wire | Reuse generation-aware history reads, stale refresh, pagination and the advisory warning. Verify selecting a session causes no provider call. Re-check access for every root switch and mutation. Do not add partial-deletion endpoints or require a protocol revision for an unchanged schema. |

Exercise both directions: Desktop saves → closes → TUI restores and
continues → closes → Desktop sees the new turn. Repeat with direct stdio.
While one client holds A, another can write B but must not continue,
rewrite or delete A. Verify that closing a view actually releases the
session owner; distinguish a UI tab change from closing the runtime.

### 22W-E — CLI maintenance

Proposed syntax after approval, shown for an **isolated test checkout**:

```powershell
$cli = '.\nxa-cli.exe'
$project = 'C:\fixtures\nxa test\checkout-a'
& $cli sessions list --project $project --limit 50 --json
& $cli sessions records demo --project $project --after 0 --limit 50 --json
& $cli sessions delete-records demo --project $project --seq 2,3 --dry-run
```

Follow `next_cursor`/`--cursor` and `next_after`/`--after` to completion.
Pass the complete returned version string verbatim, including the Windows
scope digest; never round-trip its numeric parts through floating point.
For automation, require `--yes` and
`--if-version` with the exact preview version for that session and project.
For interactive use require the existing terminal confirmation. No redirected
stdin consent. Exit 0 success, 1 refusal/storage failure, 2 invalid usage.
Handle PowerShell quoting, Unicode and spaces. Keep stdout machine-readable,
diagnostics on stderr, and tool arguments, scopes and secrets out of previews.

1. Inspection and dry-run must not create a root, initialize locks on disk,
   repair tails, publish metadata or write a replacement. Fail closed on
   missing, pending or invalid state. Test with before/after directory trees.
2. Reuse `Plan::build` and `emit`. Validate selected sequences, expand
   prompt exchanges and dependent call/result/reasoning groups, preserve
   image/continuation associations and reject dangling or ambiguous evidence.
   Show resolved sequences and temporary bytes before confirmation.
3. Reacquire ownership and validate the token under the exclusive lease.
   Recompute the plan; reject stale length, generation, file or project.
   Stream retained records to a private stage, renumber sources, regenerate
   the bounded checkpoint, issue a fresh generation and preserve every
   intent/outcome byte and uncertainty state. Verify before publication
   and during interrupted rewrite recovery. Invalidate old pages and caches.
4. Test stale retries, disk full, held reader, failed replacement and
   interruption between every publication step. Explain that logical
   deletion is not secure erasure: operation evidence, snapshots, backups
   and storage media may retain content.

### 22W-F — Remove superseded implementations

After Windows clients are fully on v6 and the native evidence passes, remove
the old storage implementations instead of keeping compatibility readers:

- Delete `crates/nxa-session/src/windows_snapshots.rs` and its submodules
  (snapshot, journal, operation and desktop-selection adapters) and their
  compatibility tests.
- Delete the v5 `FileSessionStore`, `LazyFileSessionStore`, bounded
  `DirectorySessionStore` snapshot store and revision 2–5 decoders once no
  supported path references them. Keep only shared codecs that v6 uses.
- Delete legacy `ReadOnlyFileSessionStore`/shared-source fallbacks,
  `tui-session-projects.json` binding support, legacy `owner` lock interop
  and `initial-<hex>`/deletion-marker handling.
- Delete legacy conversion scripts, docs and tests, non-Unix fallbacks and
  old-layout guidance that no longer has a supported path.
- Update contracts, documentation and tests to expect one v6 format on every
  supported platform. Leave no dead cfg branch or stub success path.

Before deletion, reconcile the F0 inventory against the current tree:

- `DirectorySessionStore` also hosts v6 `open_unix`, `open_unified`,
  `inspect_unified` and `open_append_only` entry points. Preserve those
  operations and their callers when removing the bounded implementation.
- `SharedHistorySource` still resolves workspace bindings and checks for
  orphaned project history. Preserve these checks while removing snapshot I/O.
- Trace Unix `migration_guard`, `_legacy_guard`, `.migration.lock` and
  `session-store.lock` through normal opens, inspection and maintenance.
  Preserve existing v6 coordination and on-disk compatibility. Do not copy
  obsolete lock interoperability into the Windows design.
- Keep `migration-required` as a wire rejection, with no import path. Keep
  negative fixtures and historical release evidence distinct from live
  compatibility code and current upgrade instructions.

**Legacy removal status (2026-12-29).** Removed the Windows snapshot store,
journal, operation and desktop-selection adapters (the two-slot desktop
selection moved beside the v6 store), the v5 `FileSessionStore` and lazy
variant, bounded snapshot `DirectorySessionStore`, revision 2–5 decoders,
`ReadOnlyFileSessionStore` and `tui-session-projects.json` fallbacks, legacy
TUI import UI/backend paths, legacy owner lease helpers, the Python macOS
migration script/test and their CI/documentation references. Native Windows
libraries, clients, maintenance CLI and regression tests compile and run on
the shared v6 engine; macOS/Linux v6 coordinator/locks and the negative
legacy-layout refusal behavior were preserved. Native macOS/Linux build/DMG
verification remains a separate host gate.

**Exit:** repeat the inventory across source, tests, manifests, scripts and
current guides. Account for each remaining legacy reference by purpose.
No supported build, including Windows default and Beta, may read, write,
convert or fall back to revision 2–5 snapshots. Verify that existing Unix
v6 stores still reopen and that rejected layouts remain untouched.

**Client cutover and maintenance CLI status (2026-12-29).** Bootstrap now
opens the verified Windows checkout store for normal or maintenance use and a
read-only inspection capability without creating files. Server attaches the
managed indexed store for the approved `--history-default --tools-root DIR`
opt-in or the Windows desktop handoff before readiness, binds the private
desktop selection only after the managed store validates it, and filters
deleted selections from listings. Headless resolves `--history-default`
against `--tools-root`, rejects explicit `--history` paths on Windows, reports
`migration-required` for `history.import`, and refuses wire `project_root`
values that differ from the verified workspace. TUI rejects `session.source =
"local"` and custom shared paths on Windows; its stdio child receives
`--history-default` plus `--tools-root`. `nxa sessions` now supports the
`--project DIR` Windows selector, read-only list/records/dry-run via a
no-create inspection open, full `generation:offset:w6-digest` version
checking, and offline maintenance deletion with stale-token refusal. Native
Windows 11 x64 tests cover managed Server round trips, desktop selection
persistence and deletion across restarts, two-process history contention,
restore/continue/delete, legacy layout refusal without changes, CLI read-only
inspection snapshots and stale-token retry, and Server↔Headless continuity on
one checkout. TUI tests cover restore-and-continue through the shared Windows
store, rejection of `session.source = "local"` and custom shared paths, and
stdio `--history-default` forwarding. The Windows behavior suite also runs
the extracted/multicall `nxa-cli.exe` over ConPTY in Server → TUI → Server →
direct stdio → Server order: the real TUI restores and continues a saved
checkout session and Server observes the new turn, then direct stdio does the
same, with no replayed inference. `scripts/check-windows-sessions.py`
validates the extracted production `nxa-cli.exe` with an isolated profile,
loopback provider and synthetic checkout; it passed listing, inspection,
dry-run deletion, non-interactive refusal, stale-token refusal, TUI
source-policy refusal, restart continuation and legacy-layout refusal.
`scripts/check-windows-package.py`
verified the release-package manifest/checksum/hashes/subsystems/CLI version,
and the Windows release workflow wires both scripts plus
`check-release-cli.py`; `windows-port.yml` runs the history smoke against the
built CLI. Ignored Windows measurements at 8/64/256 batches record cold
selection, warm 64-item tail, reverse 100-item pages, peak working set and
data-log read counts. These public selector names remain the proposed choices
above and await explicit owner confirmation before shipping. The published
pinned MXC Release asset was later verified from the packaged Windows Beta
desktop on the `86a381c6` build; see the packaged desktop acceptance record
below.

### 22W-G — Complete legacy v5 cleanup

**Implemented; native Windows verification recorded below.** The owner advanced this cleanup independently of the
remaining H/I desktop acceptance checks.
22W-F removed the v5 implementations; this follow-up covers residual references
and coordination code.

- [x] Audit `.migration.lock`, `session-store.lock` and migration markers.
      Remove only obsolete machinery. Verify that concurrent v6 clients,
      read-only inspection and maintenance still coordinate safely.
- [x] Remove unused v5 helpers and rename misleading snapshot terminology
      where it now describes v6 behavior.
- [x] Review `requires_migration()` and `legacy_server_present()`. Keep
      legacy-layout detection and tell users to back up and reset unsupported
      stores instead of directing them to a removed converter.
- [x] Review `history.import` against the wire contract. Preserve the
      `migration-required` rejection unless a protocol change is approved.
- [x] Retain regression tests proving that rejected legacy stores are not
      converted, overwritten or deleted.
- [x] Verify v6 reopen, restore and maintenance on macOS.
- [x] Verify v6 reopen, restore and maintenance on Linux.
- [x] Repeat the signed macOS DMG zero-growth comparison and mounted checks.
- [x] Verify v6 reopen, restore and maintenance on native Windows x64 MSVC.

Unix clients ignore any leftover sibling `.migration.lock`. They retain the
shared `session-store.lock`, the index lock and per-session leases. A sibling
`.migration.json` blocks startup even when the store does not yet exist;
`session-pending.json` inside a valid v6 store still drives recovery. The
Headless restart regression checks that a mixed store is refused unchanged,
then restores and continues the saved session after removing the test marker.

On macOS, formatting and all-target Clippy with warnings denied passed.
The eight-package nextest run passed 1,289 tests with 13 skipped at `-j 3`
after eight Headless handshake timeouts at default concurrency.
The signed macOS arm64 DMG measured 1,456,246 bytes against 1,456,250 at
`d3b77017` (−4 bytes). Mounted signature and workflow checks, packaged
maintenance and cross-client onboarding passed. Listing, reading and
previewing deletion against a baseline v6 store preserved all file hashes.
Eight concurrent Headless clients opened each of 12 fresh stores; CLI
inspection confirmed empty history and no sibling migration lock was created.

**2026-12-30 Windows native retest (`80b1d4fb`).**
`nxa-session --lib --test-threads=1` passed 51 tests (3 ignored), including
shared v6 inspection, lease, interruption and rewrite coverage.
`nxa-headless --test stdio -- history_` passed all 4 Windows history/restore
tests, including legacy-layout refusal without changes, and the packaged
`check-windows-sessions.py` / `check-release-cli.py` / `windows_tui_continuity.py`
checks passed. The packaged GUI also reopened, restored and deleted synthetic
history on the captured checkout and isolated another checkout. Two test
fixtures that wrote configuration with the Unix-only `nxa_config::save` were
updated to write serialized JSON directly so `nxa-bootstrap --lib` (31 passed)
and `nxa-server startup_exits::` (7 passed) run on native Windows. Full
`nxa-headless --test stdio` still has 13 Windows-only fixture failures from
assuming Unix development-tool mode or path-based config writes; the required
`history_` subset passes.

Offline Linux amd64 Docker passed 37 session tests (one manual measurement
ignored), 11 Headless history/restore tests and the CLI maintenance regression.
Both `check-unix-sessions.py` and `check-release-cli.py` passed. The baseline
v6 store reopened read-only with all 33 fixture entries unchanged. Two other
CLI one-shot tests failed their home-directory entry count because Rosetta
created `.cache/rosetta`, also reproduced independently of the CLI.

### 22W-H — Default desktop workspace and consistent startup screens

**Implemented at `dfc26ac5`; hands-on acceptance pending.** Repeat desktop
acceptance on Windows and macOS after 22W-I.

- [x] Honor an explicitly configured startup workspace first. Otherwise
      create or reuse `%USERPROFILE%\nxa-workspace` on Windows and
      `~/nxa-workspace` on macOS without opening a folder picker. Keep
      credentials, configuration and session storage outside the workspace.
- [x] Validate the workspace before enabling real tools. Preserve sandbox,
      approval and execution settings. Never silently grant access to a
      broader directory. Keep CLI and TUI working-directory behavior intact.
- [x] Remember a successful **Open Project** selection across launches.
      If the saved workspace is unavailable, offer another folder or an
      explicit return to the default. If default creation fails, offer retry
      and manual selection.
- [x] Match the Windows startup screen in `packaging/windows/startup.cpp`
      on macOS: `#141719` background, centered existing 72-point app icon,
      `nxa` wordmark, concise stage text and a `#66E1A4` indeterminate bar.
      Keep native window controls and respect reduced motion. Show recovery
      actions only on failure. Reuse native UI and existing assets.
- [ ] Show the startup surface even on fast launches, with no artificial
      delay. Check cold start, restart and the transition to the loaded
      workspace for blank frames on both platforms.

The [Windows build](https://github.com/immane/nxa/actions/runs/52459968101)
passed all four jobs. The 2,893,864 B portable ZIP matched its checksum and
manifest revision. An isolated macOS startup-root probe covered creation,
reuse, a saved project, missing-folder recovery and file/symlink refusal.
Both signed DMGs passed the mounted checks. The owner approved the 22W-H
increase from 1,453,898 B (`d3988884`) to 1,456,226 B (+2,328 B) for this
change only. The 1,474,560 B hard limit remains in force. The prior Windows
desktop pass predates automatic folder selection; verify it on fresh and
returning profiles, including a missing saved folder.

**2026-12-30 Windows post-22W-I acceptance (`80b1d4fb`).** The packaged
0.6.1-beta app passed fresh-profile synthetic startup and first-run MXC
download (moving bar, MXC hint, WebView hidden until navigation), Open
Project tray switches with restart confirmation and StartupWorkspace
registry persistence, every loopback-provider/MXC checklist item, startup
failure and **Try again** recovery, quit/reopen automatic checkout and
saved-thread restoration with no extra provider request, the missing-saved-
folder prompt with cancel/choose/default recovery paths, another-checkout
thread isolation and sidebar deletion. The real standard-user profile also
opened the default `C:\Users\Duck\nxa-workspace` without a picker and recovered
to it after a missing saved workspace; temporary workspace, registry and
empty checkout-store artifacts were removed and existing production session
stores were left unchanged. A clean no-config profile showed Free (Auto) and
no simulated tools/conversations, although the desktop WebView did not
automatically open Settings → Providers (the Web DOM test expects it to).
Hardware power-loss ordering remains unverified.

### 22W-I — Remove simulated tools and models from production builds

**Implemented; native acceptance pending.** Applies to macOS, Windows and
Linux release packages.

Use `none` for the standalone Server default, `--tools none`,
`launch.server_tools: "none"` and the projects API mode. This means no
workspace, local tool registrations or implicit access to the current
directory. Reject legacy `fake` inputs with migration guidance; never
reinterpret them as `real`. Desktop launchers explicitly request `real`
and retain the authenticated default-workspace path. WebVM smoke launches
use `none`; scripted fixtures belong only in tests. Preserve Headless and
TUI user behavior. Free (Auto) remains a real, consent-gated choice.

- [x] Remove Fake Tools, Demo Script, simulated providers, canned responses
      and their production registrations, CLI options, configuration and UI.
      Update help, installation guides and affected compatibility notes.
- [x] Keep test doubles behind test-only build boundaries and isolate WebVM
      Playground demonstrations from native production builds.
- [x] Check release dependencies on all three platforms and scan the packaged
      macOS and Linux executables for residual simulation paths.
- [x] Scan the packaged Windows executable and run the release CLI checks.
- [x] With a configured model, open the real workspace directly. Otherwise
      guide the user to Provider setup without a simulated conversation.
      Removing fake mode must not implicitly grant standalone Server access
      to files or commands without a selected workspace.
- [ ] Verify clean and returning profiles on both desktops, including real
      model/tool use, permissions and session continuity.
- [x] Record matched before/after Linux archive sizes.
- [x] Record matched before/after Windows package sizes.
- [x] Repeat the signed macOS DMG zero-growth and mounted checks with Chinese
      assets enabled.

On the first authenticated Web connection, open Settings → Providers when
no configured model is selectable, unless restoring a session. Closing the
dialog leaves Free (Auto) available with its existing consent prompt.
Reconnects do not reopen the dialog. The website CI job runs the full
`web_*.mjs` suite, including first-connection and restore coverage. The
release CLI smoke check scans for known simulation markers in addition
to checking legacy input rejection and the test-only Headless flag.

**2026-12-29 retest.** Checking `nxa-tui-local` alone and alongside
`nxa-cli` exposed inconsistent fixture fields when only the frontend's
testing feature was enabled. Both backends now construct their selections
in `nxa-frontend`; the mixed all-target check runs in CI.
`cargo tree -e normal` for `nxa-cli` with the respective release features
excluded `nxa-fakes` on macOS arm64, Linux x86_64 and Windows x64 MSVC.
After releasing the Headless history fixture's writer lease before the
child process starts, the seven affected packages passed 1,313 default
tests (12 skipped), formatting and Clippy. All 279 Web tests passed.

The original signed macOS comparison was 1,455,494 → 1,454,758 B. After
the fixture fix, rebuilding `d71b2e77` and the candidate in the same
directory with Chinese assets, esbuild 0.28.2 and the documented Swift
overlay gave **1,456,766 → 1,456,250 B (−516 B)**. Both passed mounted
acceptance. The marker check rejected the old binary and passed on the
candidate. Packaged `workspace_onboarding.py --multicall` passed the
Desktop → TUI → Desktop → stdio → Desktop handoff with an approved write
and no replay, using a loopback provider.

Chromium against the packaged macOS Server verified `none` without a
workspace, authenticated desktop startup and reuse of `~/nxa-workspace`,
Provider setup on an empty profile, dismissal of Free consent, direct
entry with a configured model and delivery of the Chinese asset. This
does not cover native WebKit/WebView2 or a live model.

The offline Linux x86_64 comparison in Docker (`linux/amd64`, Rust 1.99.0,
esbuild 0.28.2) gave **2,450,076 → 2,449,583 B (−493 B)** for the `.tar.gz`
archives. The unpacked executable grew by 16 B. Both archives passed
checksum and manifest checks. The candidate passed `check-release-cli.py`
and the baseline failed the new simulation marker check as expected.

**2026-12-30 Windows native retest (`80b1d4fb`).** The documented
clean-checkout build produced
`nxa-0.6.1-beta-x86_64-pc-windows-msvc.zip` at **2,901,319 B** (SHA-256
`e7ec3cf1f85dccf52e1f695d37e47b4b1efe81953291ecc1e9e6e61dabf38e12`);
the matched baseline build at `d71b2e77` was **2,897,444 B** (SHA-256
`6f74e1d998c28a9747438be2100d5f58c00f7f78ceadd36be486c6ffa68d290f`,
**+3,875 B**). Extracted to a path with spaces/non-ASCII characters,
`check-windows-package.py`, `check-release-cli.py` (including legacy
`--tools fake` / `server_tools: fake` rejection and simulation-marker
checks), `check-windows-sessions.py` and `windows_tui_continuity.py`
passed. The same simulation-marker scan found none in either packaged
`nxa-cli.exe` or `nxa.exe`. Native tests passed: `nxa-config --lib` 44,
`nxa-bootstrap --lib` 31, `nxa-session --lib` 51 (3 ignored),
`nxa-server windows_native` 8 default / 11 Beta, `startup_exits` 7,
`nxa-cli behavior` 11 default / 11 Beta, and `nxa-headless stdio history_`
4. The synthetic-profile GUI run verified a configured model, real tools and
MXC permissions, Read only/denials, cancellation, protected path, search,
palette/image, failure/Try again, returning-profile thread restore and
checkout isolation. The real-profile minimal run verified default
`%USERPROFILE%\nxa-workspace` creation/recovery with test artifacts cleaned.
A clean no-config WebView showed `Free (Auto)` and no Fake Tools/Demo script;
it did not automatically open Settings → Providers in this desktop probe
despite the Web DOM test expecting that first-connection behavior. Two Windows test-harness
writes were fixed to use `UserConfig::to_json()` directly instead of
Unix-only `nxa_config::save` (`nxa-bootstrap` and `nxa-server
startup_exits`). The full
`nxa-headless --test stdio` still has 13 Windows fixture failures from Unix
development-tool/config-write assumptions; the required `history_` subset
passes.

### 22W-J — Make Free (Auto) a configured built-in provider

**Withdrawn from 22W by owner decision.** A different approach will be
handled separately. The current [Free (Auto) contract](../contracts/05-configuration.md#free-auto-built-in-boundary)
remains in effect.

## 5. Legacy data and downgrade policy: clean cut

The owner decision is that legacy Windows and v5 history needs no
compatibility. Do not implement a migration or converter, do not preserve
legacy readers, and do not fall back to or merge old snapshots.

- Normal v6 opens require a clean checkout or a valid v6 store. If the target
  location contains legacy `initial-<hex>.*`, `owner/` or other entries
  outside the permitted `v6/` and `desktop-view/` layout, fail closed with an
  actionable unsupported-layout error. Do not read, rewrite, delete or hide
  those files. Give manual backup/reset guidance without leaking private
  paths to UI clients.
- A clean checkout with no history may initialize v6 for a normal writer;
  inspect-only and dry-run commands must not initialize it. A valid v6 store
  opens its verified generation, and only the writer recovery path resolves
  pending transactions.
- `WindowsSessionStore::open` and the old snapshot adapters must not be used
  for inspection or as a compatibility probe; they are removed after cutover.
- Old binaries do not understand v6. Downgrading or running an old build
  against a v6 store is unsupported and can strand or corrupt history.
  Document the risk and require a backup before resetting a legacy store.
  Do not keep legacy lock interoperability solely to fence old binaries.
- Never run legacy cleanup or tests against real user history.

## 6. Test plan and release gates

### Native harness

Run as a standard user on a disposable Windows 11 x64 NTFS machine.
Use test-only injected Known Folder roots and synthetic workspaces for
library tests; for installed production binaries use an isolated disposable
Windows user/profile or VM. Changing `HOME`, `APPDATA` or `LOCALAPPDATA`
alone is not proof of isolation. Do not ship a test path override, loosen
ACL checks, or direct tests at a developer's real history. Verify cleanup
after closing all handles. Use separate processes with explicit barriers,
not sleeps, for ownership and crash tests.

Register TUI and Server behavior modules in their `tests/behavior.rs`
entry points, NTFS cases in `crates/nxa-windows/tests/ntfs.rs`, and CLI
cases in `crates/nxa-cli/tests/behavior.rs`. Check file-level Unix gates
before extending existing tests. Verify the native test listing actually
contains each new group; a filtered run of zero tests is not acceptance.

| Group | Minimum evidence |
| --- | --- |
| NTFS security | Wrong owner/ACL, reparse point or junction in each component, hard link, ADS, unexpected directory, project/private-root overlap, held handle, rename race, path aliases, Unicode, spaces, project rename and same-path replacement. No unauthorized creation, read or removal. |
| Limits and paging | More than 64 sessions, old binding/entry caps, metadata larger than one document, a log beyond 16 MiB and 200,000 cumulative nodes, each old record cap exceeded separately, oversized individual record rejected. Every ID exactly once at stable epoch; stale/cross-project cursors rejected. |
| Log correctness | Valid retries, conflicts, bad complete line, partial tail, missing outcome, pre-dispatch refusal, stale revision, operation owner mismatch, cancellation during flush. A fake dispatch counter stays zero before durable intent and during restore. |
| Transactions | Inject before/after each stage, flush, pending marker, replacement, binding/index publication and cleanup. Cover create, append, whole deletion and partial rewrite. Reopen twice; never lose uncertainty or resurrect deleted content. |
| Clients | Two writers on distinct sessions, contention on one ID, independent checkouts with equal IDs, list while writing, project change, stale selection, no fallback on unavailable storage, stale version refusal, new approval after restore. Legacy/unknown layouts fail closed with files untouched; no compatibility command or reader remains. |
| Size and performance | Injectable warning threshold plus a real crossing probe; warm reopen, rearm after rewrite. Measure cold selection, warm 64-item tail, reverse 100-item pages and peak working set at increasing sizes. Match the [Unix fixture](../measurements.md) where possible. Count data-log reads: zero for normal listing, one cold fold and no full warm prefix rescan. Record CPU, OS, profile, cache state and fixture size. |
| Packaging | Extract ZIP to a path with spaces and non-ASCII characters. Test `nxa-cli.exe` without a sibling Headless, then the actual `nxa.exe` desktop handoff with approved prerequisites. Verify no real provider traffic, tool replay or environment-secret output. |

### Commands

Start from the repository root in PowerShell. Run Cargo commands **one
at a time**. Use `--offline` when the locked dependency cache is complete.
Check `$LASTEXITCODE` after each native command and investigate failures.
The following are baseline and target checks, not results from this handoff.

```powershell
$t = 'x86_64-pc-windows-msvc'
git status --short --branch
rustc -vV
cargo fmt --all -- --check
cargo check --locked --target $t -p nxa-cli
cargo check --locked --target $t -p nxa-cli --features windows-beta
cargo test --locked --target $t -p nxa-windows --lib
cargo test --locked --target $t -p nxa-windows --test ntfs -- --test-threads=1
cargo test --locked --target $t -p nxa-session --lib -- append::host:: --test-threads=1
cargo test --locked --target $t -p nxa-session --lib -- --test-threads=1
cargo test --locked --target $t -p nxa-bootstrap -p nxa-runtime -p nxa-wire --lib
cargo test --locked --target $t -p nxa-headless --test stdio -- --list
cargo test --locked --target $t -p nxa-headless --test stdio -- history_ --test-threads=1
cargo test --locked --target $t -p nxa-tui --test behavior
cargo test --locked --target $t -p nxa-server --features windows-beta --test behavior windows_native::
cargo test --locked --target $t -p nxa-cli --test behavior
cargo test --locked --target $t -p nxa-cli --features windows-beta --test behavior
cargo clippy --locked --target $t -p nxa-windows -p nxa-session -p nxa-bootstrap -p nxa-headless -p nxa-tui -p nxa-server -p nxa-cli --all-targets --no-deps -- -D warnings
cargo clippy --locked --target $t -p nxa-cli --features windows-beta --all-targets --no-deps -- -D warnings
git diff --check
```

If a test target is Unix-only, add a Windows-native equivalent rather
than changing unrelated platform assertions. Run the new tests explicitly
in both feature configurations where applicable. Include affected client,
local backend, config, runtime and wire tests when editing their behavior.
The hosted `windows-2025` synthetic job does not substitute for Windows 11
standard-user evidence. Run the directory flush probe and both large-log
tests explicitly on the disposable acceptance machine. Check for exactly
one and two tests respectively:

```powershell
cargo test --locked --target $t -p nxa-windows --lib -- ntfs::private::durability::directory_flush_after_private_namespace_changes --exact --ignored --nocapture
cargo test --locked --target $t -p nxa-session --lib -- append::host::tests::limits:: --ignored --test-threads=1
```

Keep optional MXC downloads, ignored probes and paid/live providers out
of the default suite. Follow [testing](../testing.md) for broader runs.

For packaging, use a clean reviewed revision and the
[documented build](../../packaging/windows/README.md). Example with an
already verified SDK archive and a fresh output directory:

```powershell
python -B packaging/windows/build.py --offline --webview2-sdk-archive $sdkArchive --output-dir $freshOutput
```

After extraction, run `python -B scripts/check-release-cli.py $cli` with
the absolute installed CLI path in the disposable profile. Add a Windows
installed-history smoke test to the Windows release workflow. The Unix
`scripts/check-unix-sessions.py` fixture assumes Unix paths and locks;
do not run it unchanged on Windows. Verify ZIP manifest, checksum, CLI and
launcher versions, startup failure diagnostics and selection persistence.
Keep `.github/workflows/windows-port.yml` native tests independent of real
MXC. Report missing WebView2/MXC acceptance as blocked, not passed.

Run affected Linux and macOS suites serially per target directory after
shared changes. On Linux test the installed archive with the Unix sessions,
release CLI, input-pressure and Stage 3 parity checks from `release.yml`.
On macOS rebuild the signed package and run `sh scripts/check-macos-dmg.sh`
with the fresh DMG path. Record exact sizes, feature flags and remaining
headroom. A cross-compile is not a native runtime test.

## 7. Completion and handoff

Complete F0 first, then work in reviewable slices A–F, with native evidence
at each applicable boundary.
After each slice report changed files, invariants tested, commands and
counts, unresolved decisions, blockers and the next step. Keep the tree
reviewable; commit or push only on explicit request. If context is short,
resume from `git status`, the diff, this document and the latest test
results rather than reimplementing earlier slices.

Before marking 22W complete:

- [ ] Confirm the Windows binding and selector policies; confirm no legacy
      compatibility path remains in the shipped build.
- [ ] Demonstrate native private I/O, durability, recovery, bounded reads
      and same-session exclusion without a project-wide writer bottleneck.
- [x] Demonstrate Desktop ↔ TUI ↔ Headless continuity and project isolation.
      (Installed multicall Server/TUI/Headless ConPTY fixture, native
      project-isolation tests, and the packaged `nxa.exe` desktop/WebView2/MXC
      acceptance below.)
- [x] Pass installed CLI preview/deletion and stale-token tests without MXC.
- [ ] Pass native default/Beta tests, ZIP acceptance and Unix regressions;
      distinguish any unrun native GUI, sandbox and power-loss checks.
- [x] Remove superseded v5/Windows snapshot implementations and compatibility
      code (22W-F) and verify no dead legacy branches remain.
- [x] Rebuild the signed macOS package from the Windows-ready commit and
      show that its DMG is no larger than the pre-Windows baseline, strictly
      below 1,474,560 B, with Chinese translation still enabled and mounted
      acceptance passing.
- [x] Update `README.md`, `QUICKSTART.md`, `packaging/windows/README.md`,
      `packaging/windows/START-HERE.txt`, contracts 04/05/06,
      `docs/testing.md`, `docs/measurements.md` and Task 22 status to match
      shipped behavior.
      Include clean-cut reset/backup guidance, downgrade limitations and
      deletion semantics.

### Verified on native Windows (2026-12-29)

`nxa-session --lib` (51 passed, 3 ignored), both ignored large-log tests,
the ignored 8/64/256-batch history measurement probe, `nxa-windows --lib`
(98 passed, 6 ignored), directory namespace flush probe, `nxa-bootstrap
--lib` (29 passed), `nxa-runtime --lib` (353 passed, 1 ignored with `HOME` set
for permission-policy tests), `nxa-server` `windows_native` (8 default, 10
Beta), `nxa-headless --test stdio -- history_` (4 passed), `nxa-tui --test
behavior` (166 passed, 2 ignored), targeted `nxa-tui --lib` restore/continue
and stdio `--history-default` tests (2 passed), `nxa-cli --test behavior` (11
default, 11 Beta, including the ConPTY Server/TUI/Server/direct-stdio/Server
continuity fixture), and Windows clippy `-D warnings` passed. The clean
portable package build at `fee2159d` produced a 2,887,764 B ZIP; extraction to
a path with spaces/non-ASCII passed `check-windows-package.py`,
`check-release-cli.py` and `check-windows-sessions.py` (listing, inspection,
preview, deletion, stale-token refusal, TUI source-policy refusal, restart
continuation and legacy refusal); the ConPTY multicall TUI continuity fixture
also passed on the extracted package. The native packaging CTest suite
(`-DNXA_BUILD_WORKSPACE_VIEW=OFF`) passed 4/4. Pre-existing
`nxa-windows --test ntfs` ReplaceFileW DACL probes and
six unrelated `nxa-tui --lib` local config/tool-policy tests fail on this
host; neither path is used by revision-6 publication. Full logs/counts are in
[measurements](../measurements.md#windows-11-x64-native-revision-6-acceptance-2026-12-29).

**Cross-platform follow-up (2026-12-29).** The
[Windows run at `74d3683b`](https://github.com/immane/nxa/actions/runs/52446732665)
passed native synthetic tests, probe compilation, portable ZIP checks and
published MXC archive verification, partial installation and offline reuse.
The three Task 16 `ReplaceFileW` DACL probes remain failing diagnostics
(`probe_replace_metadata=true`); this run did not exercise them or launch MXC.

**Packaged desktop and MXC acceptance (2026-12-29).** A clean rebuild at
`86a381c6` (with the branded startup surface) produced a 2,894,227 B ZIP
(SHA-256
`cb62fcffd2e4feb36899b661dd250b6261d86f161fc6efba58246cfbd7167740`).
The extracted package passed the portable manifest/PE, release-CLI, installed
revision-6 session and ConPTY TUI continuity checks. On a disposable synthetic
profile, `nxa.exe` passed native startup checks: cancel the initial picker,
verify the idle startup surface and **Choose folder**, reopen the picker,
trigger and recover from a startup failure with **Try again**, observe the
moving activity bar and first-download MXC hint during first-run download, and
confirm the WebView stayed hidden until navigation completed. The automatic
pinned MXC download installed `LICENSE.md`, `manifest.json` and `wxc-exec.exe`
with the pinned SHA-256 and owner-only `Kana\Duck:(F)` ACL, then connected the
WebView workspace. Using the loopback-only `acceptance_provider.py` fixture,
the GUI passed hello, Read only denials (no approval cards or files), automatic
`host_write`, existing-file no-clobber refusal, automatic MXC `host_exec`,
cancellation (late marker absent past the 30 s sleep), `.env` protection,
exact search results, `@` project browsing, embedded green image, sidebar
deletion and tray **Quit nxa** (exit code 0). The acceptance helper now uses
the exact PowerShell path advertised by the Server because the authorized
scope is case-sensitive.

Fresh signed arm64 DMGs from `22556d0a` and `69078f30` measured 1,456,642 B
and 1,453,830 B respectively (−2,812 B, still above the warning threshold).
Both used the default `container,session-tasks-internal` package, Chinese
assets enabled, esbuild 0.28.2 and the same invocation-only Swift overlay
from [testing](../testing.md). Both passed `scripts/check-macos-dmg.sh`,
including mounted signature verification and installed CLI workflows.

Open before release: explicit owner confirmation of the proposed Windows
binding/flag names (`--history-default --tools-root DIR`, maintenance
`--project DIR`, no arbitrary storage paths) and hardware power-loss
validation at each barrier. The installed multicall Server/TUI/direct-stdio
ConPTY fixture covers continuity through the real TUI executable, while the
packaged `nxa.exe` launcher/WebView2/MXC handoff passed on the `86a381c6`
package with the published pinned MXC Release asset.

### Copyable Flash kickoff prompt (F0-1 only)

> Read AGENTS.md, docs/testing.md and docs/tasks/22w-windows-session-store.md.
> The published baseline is v0.6.0-beta (`22556d0a`); Tasks 23–25 are delivered.
> Inspect the checkout and perform F0-1 only, read-only. Trace Windows and
> revision 2–5 snapshot dependencies, including tests, scripts and cfg gates.
> For each, report the production and test callers, v6 replacement and safe
> deletion point. Identify v6 behavior hidden behind legacy names. No migration
> or compatibility reader is wanted. Do not edit files or open user history.
> Respond in Chinese and suggest the first isolated F0-2 test change.

### Integration kickoff after F0

> Implement Task 22W following `docs/tasks/22w-windows-session-store.md`.
> Read repository instructions and inspect the current checkout first.
> Review the F0 inventory, fixtures and pre-change baseline. Explain the NTFS
> ownership model and identify pending public decisions. Start 22W-A by
> verifying the shared fixtures and defining the I/O boundary, then
> implement and validate each slice in order. Keep the Unix engine shared,
> preserve Windows private storage, and never touch production history.
> Compatibility with old Windows/v5 history is not required: do not implement
> migration or compatibility readers, and remove superseded snapshot code
> after the v6 cutover. Do not weaken tests or ship an unverified durability
> path. Keep Windows support behind target-specific gates and do not increase
> the signed macOS DMG; verify its size and mounted behavior against a fresh
> baseline. Report native evidence separately from cross-builds and stop at
> unresolved release gates. Respond in Chinese; keep source, tests and
> documentation in English. Do not commit or push unless asked.
