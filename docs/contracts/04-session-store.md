# Session Store Contract

Status: Draft contract, revision `draft-1`. Automatic local saves and manual
restoration are accepted in
[Decision 01](../design/decisions/01-first-release-defaults.md).
`nxa-session` stores **revision-6** append-only per-session logs with streamed
metadata. Revision 6 is the only supported format on macOS, Linux and native
Windows x64 MSVC; revision-2–5 snapshot/journal layouts and old Windows
snapshot history are not read, converted, migrated or downgraded.

The runtime's opt-in store mode persists accepted source items and operation
records. The interactive TUI opens the private checkout store, lists saved
metadata and exposes explicit restore. Server persistence is opt-in;
[interactive Headless](06-stdio-protocol.md) supports configured history.
[Goal state](../../extensions/apps/goal/README.md) is independent of this
store. Read the [common contract](00-common.md) first.

## Revision 6 stores

### Locations and ownership

- **macOS:** the TUI and unified App/Server store use
  `~/Library/Application Support/nxa/sessions` and its
  `session-projects.json`.
- **Linux:** `${XDG_STATE_HOME:-$HOME/.local/state}/nxa/sessions` serves the
  TUI, `nxa sessions` and Headless `--history-default`. Server persistence is
  opt-in with `--session-store` pointing at the same directory. Headless also
  accepts `--history DIR`.
- **Native Windows x64 MSVC:** one managed store exists per verified NTFS
  checkout identity under the current user's Local AppData Known Folder:
  `nxa\sessions\<storage-key>\v6`. `desktop-view/` beside `v6/` is
  presentation-only state. The storage key is derived from verified volume and
  file identity plus creation information, never by hashing or lowercasing a
  path string. Windows has no arbitrary storage-path flags: `--session-store`,
  `--history DIR` and Unix `--store` are rejected. The verified project folder
  selects the checkout:
  - TUI and its stdio child use the selected workspace (`--tools-root` or the
    current directory).
  - Standalone Server requires `--history-default --tools-root DIR` with
    `--tools real --strict-tools`.
  - The Windows desktop handoff binds the selected folder before readiness.
  - Maintenance uses `nxa sessions ... --project DIR`; `--project` is required.

TUI startup (local or TUI-launched stdio) reuses the unique canonical workspace
binding. If none exists, interactive startup registers the validated tools root
in the matching Server catalog. Catalog writers lock and reload before
publishing changes. A generated ID with existing history cannot be claimed by
a new workspace. Restore, inspection and direct Headless use never register
projects.

To associate the reserved startup project's existing sessions with one
workspace on Unix, explicitly map it in `tui.json`:

```json
{"revision":1,"session":{"source":"shared","shared_default_project":"/absolute/workspace"}}
```

`source: "local"`, an ambiguous match or failed registration stops startup.
Native Windows binds history to the verified checkout; custom shared-store
paths are rejected. Different sessions can have concurrent writers. Close the
owning session before continuing it in another client. Restore is inert: it
never replays a tool, resumes a killed run or restores approvals/grants.

### Storage layout and invariants

```text
<store>/
  session-index.json          sorted metadata, revision and epoch
  session-projects.json       same key order, one binding per live session
  sessions/<session-hex>/
    events.jsonl              authoritative per-session history
  locks/                      per-session leases and metadata locks
```

On Windows the same layout is under the checkout's `v6/` directory; the
checkout directory itself may contain only `v6/` and `desktop-view/`.

- Each `events.jsonl` starts with a header and checkpoint. Every subsequent
  LF-terminated document is validated independently. A partial final record
  may be repaired only under exclusive writer ownership; a corrupt complete
  line is never skipped.
- Writers persist accepted input and required source batches in order;
  side-effecting intent is durable before dispatch. Identical retries are
  idempotent; conflicting payload, owner or sequence fails. After uncertain
  I/O, stop writing and reconcile on reopen.
- The streamed `session-index.json` has an epoch header and sorted metadata
  rows. Every row requires `title`: null until the first usable user prompt,
  otherwise its whitespace-compacted first 80 characters plus `…` if truncated
  (`Image attachment` for an image-only prompt). The first prompt and title
  publish together; deleting records recomputes the title from retained
  history.
- Listings read only metadata and bindings. Use `SessionStore::list_page`
  until `next` is absent; stale/cross-project cursors are rejected. Runtime
  uses `restore_window` for whole exchanges and keeps the original source
  high-water mark.
- There is no product quota on saved sessions, total bytes, one log's size,
  total source/intent/outcome records or JSON nodes. Individual records,
  parsers, requests, pages, transport and live runtimes retain strict bounds.
  Crossing 256 MiB in a file emits an advisory warning, never a write failure;
  the warning rearms after shrinking below it.
- On Unix, access is current-user-only (`0700` directories, `0600` files,
  single-link regular files, no symlink following on private paths) with
  single-writer coordination and shared inspection locks. On native Windows,
  the Known Folder, pinned NTFS directory ancestors, explicit protected
  current-user DACL, single-link unnamed-stream validation and verified
  directory public namespace flush bound the same semantics. Process-kill
  recovery tests do not prove hardware power-loss durability.

### Capability and recovery boundaries

`SessionStore` is narrow: bounded listing, selected-session load, versioned
checkpoint save, source records, operation records, explicit whole-session
deletion and explicit restore window. `nxa-core` defines the port and bounded
record types; `nxa-session` owns format validation, sequencing, duplicate
comparison, sparse offsets, dependency planning and evidence verification.
Runtime owns model calls, tool dispatch, approvals, cancellation and run
lifecycle. Moving session state into `nxa-session` must not move execution
control or make restoration execute stored actions.

Runtime writes persist accepted source items and operation records. Write
failure prevents dispatch or terminates a run conservatively; an already-known
effect is never replayed to repair a write. Cancellation stops new work, not
the durability of an observed effect; bounded grace applies as documented in
the runtime code. A confirmed commit does not poison the session; uncertain or
failed storage refuses further use until the host reopens/reconciles the store.

Restore loads history, not execution. Unfinished calls are represented as
unknown effects and are never replayed. A completed run reports saved only
after its source and operation records have passed the applicable durable write
protocol. Compaction changes the model-facing view, not original retained
records; a storage failure prevents publishing a reduction that depends on
unrecoverable evidence.

## Clean cut, reset, downgrade and deletion

Revision 6 is the only supported format. There is no conversion command,
script, importer or compatibility reader. Startup fails closed on an old,
mixed or interrupted layout without creating, modifying, hiding or deleting
files. To start fresh, close all clients, back up the old store if needed and
manually reset or remove the old location. Old builds do not understand
revision 6; downgrading is unsupported and can strand or corrupt history.
Deletion is logical removal of selected records or a whole session, not secure
erasure: operation evidence, snapshots, backups and storage media may retain
content.

`history.import` is rejected with the wire error `migration-required` on every
platform; no import path exists. On Windows, legacy `owner/`,
`initial-<hex>.*` and unknown entries beside `v6/` cause refusal without
mutation.

## Inspecting and removing source records (CLI)

```sh
nxa sessions list --limit 50 --json
nxa sessions records SESSION_ID --after 0 --limit 50 --json
nxa sessions delete-records SESSION_ID --seq 12,15 --dry-run
```

On macOS and Linux all commands accept `--store DIR` (default: the platform
private history directory). On native Windows every command requires
`--project DIR` and resolves the verified checkout store; arbitrary store
paths are rejected. Follow `next_cursor` with `--cursor` for sessions, or
`next_after` with `--after` for source records. Stop at `null`. The records
page contains bounded previews, not tool arguments.

Inspection, list and dry-run never create a root, initialize locks, repair
tails, publish metadata or write a replacement; they fail closed on missing,
pending or invalid state. Close the session in all clients before applying a
rewrite. Check the resolved `sequences` and `temporary_bytes`: selecting a
prompt includes its exchange, and selecting a tool call or result includes its
contiguous call/result group. Incomplete pairs and selections that would orphan
operation evidence are refused. Intent/outcome evidence and uncertainty state
are preserved byte for byte.

Omit `--dry-run` to confirm interactively through a terminal (redirected stdin
is refused). For unattended use, pass `--yes --if-version VERSION` with the
exact `version` returned by the preview; on Unix it is `GENERATION:OFFSET`, on
Windows `GENERATION:OFFSET:w6-<checkout-scope-digest>`, passed verbatim. A
stale token requires a fresh inspection. Exit codes are 0 for success, 1 for
refusal or failure, and 2 for invalid usage. Diagnostics go to stderr; stdout
carries the JSON result when requested or for deletion previews. This CLI-only
partial deletion does not remove a whole session; use the existing authorized
whole-session controls outside a live runtime.

## Scope and required tests

The store does not decide authorization, schedule tools, or treat stored prompts
as executable instructions. Host-managed persistence under the selected storage
policy does not require a model-tool approval per checkpoint and grants no
filesystem access. Initial protection is current-user-only filesystem access,
without application-level encryption. Do not claim encryption or persist
configured credentials. User/tool content may still contain sensitive data.

Test revision-6 metadata pagination beyond old caps, concurrent writers on
distinct sessions, same-session exclusion, close/reopen, compaction and restore
without replay, conflicting retries, stale revisions, malformed and torn
records, intent durability, outcome failure, interrupted publication/recovery,
clean-cut refusal of old layouts with files untouched, Windows private NTFS
access/identity/publication and Unix v6 regressions. Tests of an in-memory
double alone are not durability evidence.

## Related Documents

- [Configuration](05-configuration.md)
- [Interactive stdio protocol](06-stdio-protocol.md)
- [Task 22 rollout](../tasks/22-append-only-session-store.md)
- [Task 22W Windows store](../tasks/22w-windows-session-store.md)
- [Execution design](../design/02-execution.md)
- [Security design](../design/06-security.md)
- [Tool](02-tool.md)
