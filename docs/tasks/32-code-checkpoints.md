# Task 32: Code checkpoints extension

**Status: Planned after [Task 29](29-external-feature-parity.md).**
[Task 26](26-final-core-boundary-and-freeze.md) tests acknowledged capture
and authorized restore with a minimal peer. After `0.7.0`, the extension
owns the checkpoint workflow and Task 36 owns independent client previews.
Reuse the turn boundaries from [Task 30](30-conversation-rewind.md) and
validate the [Task 25 extension boundary](25-core-stabilization-and-modularization.md)
with an optional first-party extension.

## Goal

Offer three explicit choices: restore conversation, restore code, or restore
both. Show the affected files and any gaps in coverage before confirmation.
Start with edits made through tracked workspace file tools. Arbitrary command
writes, network effects and external services cannot be assumed reversible.

## Ownership

The runtime mediates access to file contents, confirms capture before mutation,
checks for conflicts and applies authorized restores. The extension manages
private snapshots, retention, diffs and proposed restore plans. A plan grants
no write authority. Missing support must leave conversation rewind usable.

## Delivery sequence

1. **32A — Capture.** Use the pre-mutation callback to save each tracked
   file's pre-edit state once per turn, including absence
   for new files. Record the expected post-edit state. Cover creation, edits
   and deletion across multiple turns without copying the entire workspace.
   Acknowledge only successful capture. Report failure or timeout under the frozen contract. A later
   event alone cannot establish that the original contents were saved.
2. **32B — Restore request.** Submit expected post-edit states to the runtime,
   which serializes conflicting writes and revalidates workspace, path and file identity. Flag intervening user
   edits and refuse unsafe paths. Never silently overwrite conflicting changes.
3. **32C — Checkpoint engine.** Associate captures with turn boundaries,
   compute diffs and propose a restore plan without applying it.
4. **32D — Storage.** Define private storage, byte and count limits, expiry
   and deletion alongside the [session store](../contracts/04-session-store.md).
   Surface missing or incomplete checkpoints before offering restoration.
5. **32E — Integration.** Preview the restore plan in independent clients. Specify interruption recovery and
   report file and conversation outcomes separately if either step fails.

## Acceptance

- Restore a file edited over several turns, a newly created file and a deleted
  file. Preserve pre-existing uncommitted changes and unrelated files.
- Test concurrent edits, path replacement, symlink escape, expired snapshots,
  storage exhaustion and interrupted restore. No silent data loss or false
  complete-restore message.
- Verify each restore mode independently, including after reopening a session.
  Measure checkpoint storage, edit latency and package growth before release.
