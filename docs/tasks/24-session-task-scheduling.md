# Task 24: Session task scheduling

**Status: proposal, 2026-12-26.** No background command API, shortcut or
transport capability is enabled by this plan. Names below are provisional.

## Goal

Let an agent start a sandboxed command, continue working, then inspect,
wait for or stop that command within the same live session. For example,
start a test suite, investigate a failure with a Helper, and collect the
test exit status and a bounded output tail before reporting the result.
Starting the suite successfully is not evidence that the tests passed.

The agent decides what work depends on what. The host enforces admission,
ownership, limits, delivery and cleanup. Start with local macOS and Linux
development sessions. Keep foreground execution the default.

## Dependencies and ownership

Review readiness after [Task 23E](23-unified-engine-and-platform-boundaries.md#handoff-to-task-24).
Use 23A's reliability evidence, 23B's session assembly, 23D's Helper
boundaries and 23E's inbox transitions. Prefer completing 23F before
rollout; automatic stdio delivery requires a negotiated capability and
follow-up adoption. Windows storage acceptance is independent.

| Owner | Responsibility |
| --- | --- |
| Host and Bootstrap | Bind controls to an eligible live session and verified workspace. Initiate cleanup on teardown. |
| Runtime | Check permissions and budgets, associate the originating run and tool call, and coordinate cancellation and delivery. |
| Local execution adapter | Reuse the [sandboxed executor](../../crates/nxa-tools/src/exec.rs) for spawn, pipe draining, process-group termination and reaping. |
| Clients | Render authorized snapshots and request actions by task ID. Never manage OS process IDs directly. |

[Helpers](12-background-delegation.md) remain run-owned model work with
their own grants and collection rules. Background commands are session-owned
OS work. Reuse the [inbox](13-session-prompt-queue.md) where appropriate;
do not convert commands into Helpers or give Helpers command access.

## Delivery sequence

| Slice | Scope | Exit evidence |
| --- | --- | --- |
| 24A | Measure a fresh baseline. Exercise session ownership, admission, bounded output and cleanup behind an internal execution boundary. | Demonstrate cancellation and process cleanup under load before exposing a tool. |
| 24B | Add explicit start, list, output, wait and stop for eligible local sessions. | A second turn can collect a command from the first. Foreground behavior and unsupported hosts remain unchanged. |
| 24C | Add opt-in completion delivery where the host and model protocol support it. | Explicit collection and automatic delivery cannot inject duplicate results. |
| 24D | Add TUI and Web task views, running counts and stop controls. Evaluate foreground transfer separately. | Switching sessions, reconnecting and slow clients preserve ownership and bounded memory. |

24A–B are the minimum useful release. Gate each later slice on measured
cost and demand. Before exposure, update the affected [tool](../contracts/02-tool.md),
[event](../contracts/03-command-events.md), [limits](../contracts/05-configuration.md)
and [stdio](../contracts/06-stdio-protocol.md) contracts, including denial
behavior and compatibility tests. Record actual support in the user guides.

## Proposed controls

- **Start:** `host_exec` with `background: true` requests asynchronous
  execution. Preserve direct `argv`, workspace, network policy and sandbox
  checks. Show background lifetime in the approval. A foreground-only grant
  cannot silently authorize a process that outlives its run.
- **Observe:** one `task` tool with `action: "list"` or `"output"` returns
  bounded session-local snapshots. Use an opaque task ID, stream offsets,
  truncation indicators and a next cursor. Reading logs is repeatable and
  never consumes a completion notification.
- **Wait:** `action: "wait"` returns a terminal result or a still-running
  status within the caller's remaining budget. Timing out a wait neither
  stops the command nor loses its result.
- **Stop:** `action: "stop"` requests idempotent cancellation. Distinguish
  stopping from confirmed termination. Report the observed outcome if
  normal exit won the race. Stopping cannot undo file or network effects.

Omitting `background` preserves existing behavior. Reject unsupported
requests explicitly; never fall back to unsandboxed execution or silently
start a blocking command. Do not expose background controls to read-only
sessions or enable them through history restore.

## Lifetime and limits

1. **Admit before spawning.** Bind the task to the live session instance,
   workspace, initiating run and call identity. Recheck authority and reserve
   capacity before spawn. Return an ID only after ownership is registered.
   A failed registration must clean up any started process. Reconcile lost
   acknowledgments by call identity rather than launching a second process.
2. **Own until cleanup.** A successful run may leave a task running for
   later turns. Cancellation, failure or budget exhaustion of the originating
   run stops its unfinished tasks. Cancelling a later observer only ends
   its wait. On session close, authority revocation, workspace invalidation
   or host shutdown, reject new starts and stop affected tasks. Switching
   views is not teardown. A disconnected client can reconnect only while
   the host still owns the same live session; stdio EOF ends ownership.
3. **Bound execution.** Charge starts to existing tool limits. Returning a
   start receipt must not free active execution capacity. Bound active jobs
   per session and host, reserve capacity for control operations, and reject
   excess starts promptly. Fix a finite execution deadline at admission
   within applicable tool and run deadlines. Repeated waits cannot renew it.
4. **Bound output.** Drain both pipes independently of UI and model speed.
   Keep a capped in-memory tail, count discarded bytes, and bound each read
   and aggregate retention. Treat output as untrusted data. Do not stream
   raw logs into prompts, history or telemetry automatically.
5. **Finish once.** Distinguish exit status, signal, timeout, cancellation
   and cleanup failure. Keep ownership through process-group cleanup and
   reaping, including when descendants retain pipes. Do not advertise a
   freed slot or confirmed stop while cleanup is unresolved. Expire completed
   records by age and count; never evict a live owner or reuse its ID.

Before 24B, specify numeric limits, expiry behavior and errors in the
contracts. A restored transcript may contain prior receipts, but it cannot
reattach a process, replay a command or restore a grant. No durable queue,
automatic retries, cron, dependency graph or cross-session control is planned.

## Completion delivery

Default to explicit collection. A completion carries the task identity,
origin and terminal summary, not a new user instruction. The start call
already received its receipt; never append a second tool response to it.

For 24C, let explicit collection and automatic delivery compete for a
single notification claim. Keep status queryable after the claim. Steer
only at a safe boundary of the originating run. Queue a typed follow-up
only with permission to start another model turn, fresh budget checks and
an eligible session. Respect FIFO, pause, expiry and cancellation. If a
claim cannot be delivered, keep the result available for explicit inspection.
Never steer an unrelated run or revive cancelled work. Older peers remain
explicit-only.

For 24D, consider `/tasks` and a running count. A possible `Ctrl+B` action
must transfer the existing process without re-execution, renewed deadlines
or broader grants. Defer it if safe transfer or key availability is unclear.
Container and Windows execution need separate lifecycle and sandbox evidence.

## Acceptance and size gates

Follow the [testing guide](../testing.md). Use deterministic clocks and
controlled local processes; no live provider is required.

| Scenario | Required observation |
| --- | --- |
| Approval denied, expired or revoked; sandbox unavailable | No unauthorized spawn, fallback or leaked reservation. |
| Concurrent starts at capacity; lost start reply | Limits hold, stop remains usable and reconciliation observes one process. |
| Short command exits during registration; stop races completion | One terminal outcome, one cleanup owner and no duplicate notification. |
| Output flood on both pipes; slow or absent reader | Bounded memory, visible truncation, responsive cancellation and no pipe deadlock. |
| Wait timeout, successful parent completion, later collection | Same ID and actual exit result remain available within retention. |
| Session switch, foreign ID, reconnect, restore and EOF | No cross-session visibility, restored authority or orphaned owned process on teardown. |
| Descendant holds a pipe; repeated start/stop cycles | Bounded cleanup, explicit failures, no accumulating children, descriptors or retained state. |
| Late completion, full inbox, cancellation and older peer | No stale steering, duplicate model turn or silent loss of inspectable status. |

Before 24A, rebuild the signed multicall and final DMG from the actual
post-23 revision. Do not budget against an old local artifact or anticipated
deduplication. For each slice record the revision, toolchain, features,
assets, signing procedure, byte deltas, startup, idle RSS and peak memory
under concurrent output. Compare equivalent builds and verify mounted
behavior using the [release packager](../../scripts/package-macos-dmg.sh).

The final DMG must remain **strictly below 1,474,560 bytes**. If the
measured headroom cannot accommodate a slice, reduce scope or recover space
and measure again. Keep cleanup, sandboxing and output limits mandatory.
Measure Windows work independently under the [22W gate](22w-windows-session-store.md).
