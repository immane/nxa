# Task 30: Conversation rewind extension

**Status: Planned after [Task 29](29-external-feature-parity.md).**
[Task 26](26-final-core-boundary-and-freeze.md) tests cancellation, safe
history selection and context reconstruction with a minimal peer. After
`0.7.0`, the extension owns the workflow and Task 36 owns independent client
controls. No bundled client changes are required.

## Goal

Let the user select a message, return to the conversation immediately before
that message and edit its text in the composer. Sending the draft is a separate
action. Files and external effects remain as they are; file restoration belongs
to [Task 32](32-code-checkpoints.md).

## Delivery sequence

1. **Withdraw pending input.** Reuse the [inbox](13-session-prompt-queue.md)
   for queued prompts and unconsumed Steer messages. If delivery wins the race,
   report that outcome and offer the applicable run-level action.
2. **Rewind an active turn.** Confirm cancellation, wait for the run to settle
   and stop work owned by discarded turns. Prevent late events, Helper results
   and command notifications from entering the revised conversation. Preserve
   earlier work and resolve unrelated queued input explicitly before resuming.
3. **Rewind history.** Submit the selected boundary through the frozen protocol.
   The runtime validates it, rebuilds context from retained history and invalidates
   stale summaries and provider continuation state. Rely on the
   [append-only store](../contracts/04-session-store.md) through the runtime;
   never edit records directly. Surface unreconstructable boundaries.
4. **Expose independent client controls.** Propose a message action on Web and double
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
