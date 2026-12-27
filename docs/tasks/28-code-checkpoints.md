# Task 28: Code checkpoints

**Status: Proposed after [Task 27](27-foreground-to-background.md).** Not part
of `0.6.0-beta`; later scheduling must follow the
[Task 25 freeze policy](25-core-stabilization-and-modularization.md#version-and-freeze-policy).
Reuse the turn boundaries from [Task 26](26-conversation-rewind.md) and
validate the [Task 25 extension boundary](25-core-stabilization-and-modularization.md)
with an optional first-party extension.

## Goal

Offer three explicit choices: restore conversation, restore code, or restore
both. Show the affected files and any gaps in coverage before confirmation.
Start with edits made through tracked workspace file tools. Arbitrary command
writes, network effects and external services cannot be assumed reversible.

## Ownership

The host mediates access to file contents, confirms capture before mutation,
checks for conflicts and applies authorized restores. The extension manages
private snapshots, retention, diffs and proposed restore plans. A plan grants
no write authority. Missing support must leave conversation rewind usable.

## Delivery sequence

1. **28A — Mutation contract.** Capture each tracked file's pre-edit state once per turn, including absence
   for new files. Record the expected post-edit state. Cover creation, edits
   and deletion across multiple turns without copying the entire workspace.
   Define what happens if capture fails or times out before a write. A later
   event alone cannot establish that the original contents were saved.
2. **28B — Restore contract.** Pause conflicting writers, revalidate workspace and path identity, and
   compare current files with expected post-edit states. Flag intervening user
   edits and refuse unsafe paths. Never silently overwrite conflicting changes.
3. **28C — Checkpoint engine.** Associate captures with turn boundaries,
   compute diffs and propose a restore plan without applying it.
4. **28D — Storage.** Define private storage, byte and count limits, expiry
   and deletion alongside the [session store](../contracts/04-session-store.md).
   Surface missing or incomplete checkpoints before offering restoration.
5. **28E — Integration.** Preview the restore plan in Web and TUI. Specify interruption recovery and
   report file and conversation outcomes separately if either step fails.

## Acceptance

- Restore a file edited over several turns, a newly created file and a deleted
  file. Preserve pre-existing uncommitted changes and unrelated files.
- Test concurrent edits, path replacement, symlink escape, expired snapshots,
  storage exhaustion and interrupted restore. No silent data loss or false
  complete-restore message.
- Verify each restore mode independently, including after reopening a session.
  Measure checkpoint storage, edit latency and package growth before release.
