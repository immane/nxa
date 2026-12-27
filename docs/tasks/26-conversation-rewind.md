# Task 26: Conversation rewind

**Status: Proposed after [Task 25](25-core-stabilization-and-modularization.md).**
Not part of `0.6.0-beta`; later scheduling must follow the
[Task 25 freeze policy](25-core-stabilization-and-modularization.md#version-and-freeze-policy).
Keep basic rewind, context reconstruction and Web/TUI controls in the core.
Branch management and advanced history views can build on this later.

## Goal

Let the user select a message, return to the conversation immediately before
that message and edit its text in the composer. Sending the draft is a separate
action. Files and external effects remain as they are; file restoration belongs
to [Task 28](28-code-checkpoints.md).

## Delivery sequence

1. **Withdraw pending input.** Reuse the [inbox](13-session-prompt-queue.md)
   for queued prompts and unconsumed Steer messages. If delivery wins the race,
   report that outcome and offer the applicable run-level action.
2. **Rewind an active turn.** Confirm cancellation, wait for the run to settle
   and stop work owned by discarded turns. Prevent late events, Helper results
   and command notifications from entering the revised conversation. Preserve
   earlier work and resolve unrelated queued input explicitly before resuming.
3. **Rewind history.** Runtime validates the session and selected boundary.
   Rebuild model context from retained source history, invalidating summaries
   and provider continuation state that include discarded turns. Specify how
   the [append-only store](../contracts/04-session-store.md) records the active
   history without rewriting prior records. Reject unreconstructable boundaries.
4. **Expose Web and TUI controls.** Propose a message action on Web and double
   `Esc` from an empty TUI composer. Preview affected turns and running work,
   preserve existing drafts and distinguish cancelling the picker from confirming.

## Acceptance

- With a fake provider, verify the next request excludes discarded text and
  tool results, including after compaction and save/restore. Keep tool calls
  paired with their results; never replay tools or refund usage.
- Race rewind against delivery, completion and a second client. Reject stale
  selections and prevent duplicate submissions or revived work.
- Inject a persistence failure. Report any cancellation already performed and
  keep the last committed conversation recoverable. Verify files are untouched.
