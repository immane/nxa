# Task 31: Foreground to background extension

**Status: Planned after [Task 29](29-external-feature-parity.md).**
[Task 26](26-final-core-boundary-and-freeze.md) tests supervised transfer
with a minimal peer. After `0.7.0`, the extension owns target selection,
transfer requests, task management and notifications. Task 36 owns independent
client controls.
Extends [Task 24](24-session-task-scheduling.md) under the
[Task 25 core boundary](25-core-stabilization-and-modularization.md).
The runtime retains process ownership. Automation may suggest a
transfer but cannot grant background authority.
`Ctrl+B` is a candidate TUI shortcut, not a current binding.

## Goal

Let the user move an eligible running `host_exec` command into `/tasks` so the
agent can continue. The same process keeps running. The original call receives
one start receipt; the user or agent can inspect, wait for or stop the task.

## Runtime guarantees verified in Task 26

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

## Extension delivery after the freeze

1. Discover transfer support and identify the exact call when multiple commands
   are active. Submit the user's choice through the published protocol.
2. Reconcile the receipt before showing the task in `/tasks`. Expose inspect,
   wait and stop actions without taking over the process or its pipes.
3. Report outcomes to independent clients, including originating-run cleanup
   during [rewind](30-conversation-rewind.md).

## Acceptance

- Use a controlled local command that records one launch and emits output
  before and after transfer. Verify one process, one tool response, continuous
  output accounting and the actual final exit status through `/tasks`.
- Race transfer with normal exit, cancellation, timeout, duplicate requests
  and disconnect. Verify one cleanup owner, no leaked capacity or children,
  and no false success if exit wins.
- Exercise denied approval, unsupported peers, full capacity and slow readers.
  Repeat the Task 24 platform, resource and package checks before exposure.
