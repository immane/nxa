# Task 27: Foreground to background

**Status: Proposed after [Task 26](26-conversation-rewind.md).** Not part of
`0.6.0-beta`; later scheduling must follow the
[Task 25 freeze policy](25-core-stabilization-and-modularization.md#version-and-freeze-policy).
Extends [Task 24](24-session-task-scheduling.md) under the
[Task 25 core boundary](25-core-stabilization-and-modularization.md).
Keep supervision and manual transfer in the core. Automation may suggest a
transfer but cannot grant background authority.
`Ctrl+B` is a candidate TUI shortcut, not a current binding.

## Goal

Let the user move an eligible running `host_exec` command into `/tasks` so the
agent can continue. The same process keeps running. The original call receives
one start receipt; the user or agent can inspect, wait for or stop the task.

## Delivery sequence

1. Share process supervision between foreground and background execution.
   Keep one owner for draining both pipes, enforcing deadlines, terminating
   the process group and reaping children. Preserve ordinary foreground results.
2. Bind transfer to the exact live session, run and call. Require explicit
   background authority under the [tool contract](../contracts/02-tool.md),
   recheck workspace eligibility and reserve capacity before committing.
   Denial or a full registry leaves the command in the foreground.
3. Serialize transfer with exit, cancellation and teardown. Publish the task
   before acknowledging transfer. Reconcile retries by call identity. Preserve
   the original deadline, sandbox, bounded output and truncation information.
4. Specify capability negotiation and outcomes for Web and stdio TUI.
   Identify the target when multiple commands are active. Apply the same
   originating-run cleanup rules during [rewind](26-conversation-rewind.md).

## Acceptance

- Use a controlled local command that records one launch and emits output
  before and after transfer. Verify one process, one tool response, continuous
  output accounting and the actual final exit status through `/tasks`.
- Race transfer with normal exit, cancellation, timeout, duplicate requests
  and disconnect. Verify one cleanup owner, no leaked capacity or children,
  and no false success if exit wins.
- Exercise denied approval, unsupported peers, full capacity and slow readers.
  Repeat the Task 24 platform, resource and package checks before exposure.
