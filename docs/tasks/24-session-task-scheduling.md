# Task 24: Session task scheduling

**Status: Shipped in `0.5.4-beta.1`, 2026-12-28.** The default Cargo
build has no background command tools. The macOS DMG, Linux release archive
and `scripts/install.sh` enable `nxa-cli/session-tasks-internal` (forwarding
to the Server, Headless and TUI crates), which enables explicit collection,
opt-in delivery and 24D task views in new authenticated local development
sessions on macOS/Linux. Ubuntu sandbox tests and macOS arm64 size and
mounted checks passed. Extracted Linux package acceptance remains open.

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

[Task 23A–F](23-unified-engine-and-platform-boundaries.md#handoff-to-task-24)
is implemented and verified offline. Use 23A's reliability evidence, 23B's
session assembly, 23D's Helper boundaries and 23E's inbox transitions.
23F retains explicit stdio collection; automatic delivery still requires a
negotiated capability and follow-up adoption. Windows storage acceptance is independent.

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

### 24C architecture decision: `nxa-schedule`

The [scheduler](../../crates/nxa-schedule/src/lib.rs) depends only on
`nxa-core`. Each live session owns its scheduling state.

| Crate | Responsibility after extraction |
| --- | --- |
| `nxa-schedule` | Manage bounded FIFO queues, pause/resume, Steer eligibility, background task state transitions, single-claim completion delivery, expiry and cancellation decisions. |
| `nxa-tools` | Spawn sandboxed processes, drain and retain bounded output, terminate process groups, reap children and report cleanup outcomes. |
| `nxa-runtime` | Enforce permissions and budgets, bind run and call identities, and apply delivery decisions at safe model boundaries. |
| `nxa-bootstrap` | Assemble session-scoped controls and connect the scheduler, Runtime and execution adapter to the host-owned session lifetime. |

The [inbox](../../crates/nxa-schedule/src/inbox.rs) and [command transitions](../../crates/nxa-schedule/src/command.rs)
take time, identities and observed outcomes as inputs. Bootstrap binds the
opaque skill key to `nxa_tools::skills::SkillId`. Hosts retain
session identity checks, reauthorization, stream ownership and follow-up adoption.

Verify the extraction independently: preserve FIFO and retry identity,
reject stale steering, keep execution capacity charged until cleanup is
confirmed, and allow only one completion claim across explicit and automatic
collection. Exercise these transitions with a controlled clock and no OS
process or model provider.

## Delivery sequence

| Slice | Scope | Exit evidence |
| --- | --- | --- |
| 24A | Measure a fresh baseline. Exercise session ownership, admission, bounded output and cleanup behind an internal execution boundary. | Demonstrate cancellation and process cleanup under load before exposing a tool. |
| 24B | Add explicit start, list, output, wait and stop for eligible local sessions. | A second turn can collect a command from the first. Foreground behavior and unsupported hosts remain unchanged. |
| 24C | Extract `nxa-schedule`, then add opt-in completion delivery where supported. | Existing scheduling behavior is preserved. Explicit collection and automatic delivery cannot inject duplicate results. |
| 24D | Add TUI and Web task views, running counts and stop controls. | Switching sessions, reconnecting and slow clients preserve ownership and bounded memory. |

24A–B are the minimum useful release. Gate each later slice on measured
cost and demand. Before exposure, update the affected [tool](../contracts/02-tool.md),
[event](../contracts/03-command-events.md), [limits](../contracts/05-configuration.md)
and [stdio](../contracts/06-stdio-protocol.md) contracts, including denial
behavior and compatibility tests. Record actual support in the user guides.

## Session controls

- **Start:** `host_exec` with `background: true` requests asynchronous
  execution in eligible local development sessions. Preserve direct `argv`,
  workspace, network policy and sandbox checks. Ordinary background starts,
  `delivery: "steer"`, and `delivery: "queue"` inherit the same per-call
  permission decision as the equivalent foreground command and add no separate
  approval: forbidden calls are denied, automatic calls remain automatic, and
  calls that require confirmation still prompt. Background, steer, queue and
  foreground execution keep independent approval scopes so grants cannot be
  mixed. Show background lifetime in any approval. A foreground-only grant
  cannot silently authorize a process that outlives its run.
  `delivery: "queue"` starts a new read-only model turn with usage charges
  after the originating run succeeds.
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

Same-session `task` `list`, `output`, `wait` and `stop` calls are automatic
without per-call approval under the session-bound scope and never authorize
another session or tool. Client UI manual stop confirmation remains unchanged.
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

For 24C, explicit collection and automatic delivery compete for a
single notification claim. Keep status queryable after the claim. Steer
only at a safe boundary of the originating run. Queue a typed follow-up
only with permission to start another model turn, fresh budget checks and
an eligible session. Respect FIFO, pause, expiry and cancellation. If a
claim cannot be delivered, keep the result available for explicit inspection.
Never steer an unrelated run or revive cancelled work. Older peers remain
explicit-only.

For 24D, `/tasks` and a running count are implemented for new local
development sessions on macOS/Linux when `nxa-cli/session-tasks-internal` is
enabled (the 0.5.4-beta packages enable it by default). Web exposes `/tasks` and a running task count button that opens a
**Background commands** dialog for explicit stdout/stderr paging, refresh and
stop. The stdio TUI accepts `:tasks` and `/tasks` and shows a running count in
the header; `←`/`→` select a task, `o`/`e` view stdout/stderr, `n` loads the
next page, `s` then `y` confirms stop, and `r` returns to the list. Task
views provide explicit observation and stop only and never claim completion
notifications. Automatic model-facing `task` stop does not change this client
UI manual stop confirmation. In-process TUI and restored-session task views
are not implemented. Container and Windows execution need separate lifecycle
and sandbox evidence.

## Follow-up: move a running command to the background

While a foreground command is running, the user could press `Ctrl+B` to
let the agent continue working while the same command finishes in the
background. The user could then check its output or stop it in `/tasks`.
See [Task 31](31-foreground-to-background.md) for the proposal. The shortcut
is tentative and no release is assigned.

## Acceptance and size gates

Follow the [testing guide](../testing.md). Use deterministic clocks and
controlled local processes; no live provider is required.

| Scenario | Required observation |
| --- | --- |
| Approval denied, expired or revoked; sandbox unavailable | No unauthorized spawn, fallback or leaked reservation. |
| Foreground policy inheritance and scope isolation; automatic same-session `task` controls | Background, steer, and queue match foreground allow/confirm/deny; grants never cross scopes or sessions; same-session controls need no approval while foreign or restored controls are denied. |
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

## Internal verification

Post-23 baseline `8443dc6`, macOS arm64, rustc 1.99.0 (`b940084d7`),
esbuild 0.28.2, integrated assets and locales, `container`, release-package,
ad-hoc signing and ULMO repack with the same temporary Swift module-map
overlay as 23F: signed multicall **4,394,464 B**, DMG **1,461,718 B**,
usable growth **12,841 B**. `check-macos-dmg.sh` passed. The offline
Task 23 probe measured median ready **26.894 ms** and idle RSS **8,421,376 B**
over seven starts. This baseline does not include command workers.

The combined internal 24A/B working tree on `8443dc6` used the identical
packager with only `nxa-server/session-tasks-internal` added to the Cargo
features. Signed multicall **4,427,440 B** (+32,976), DMG **1,473,194 B**
(+11,476; **1,365 B** usable growth). Mounted checks passed. Seven starts
gave median ready **29.814 ms**, idle RSS **8,323,072 B**. These are local
samples, not a latency guarantee. The macOS debug test process reached
4,538,368 B maximum RSS during the two-command, four-pipe cancellation test.
In a separate signed Server run, an authenticated loopback fixture started
two commands, released them together using a workspace marker and collected
both zero exits. Each of the four streams produced 10,000,000 bytes and
reported 9,983,616 discarded bytes, leaving 16,384 bytes per stream.
Server high-water RSS through collection was **10,878,976 B** (not child RSS).

At `8f897e2`, using the same toolchain and overlay with XZ 5.8.4, the
original packager produced a **1,478,830 B** internal 24A–C DMG. The revised
[ULMO repacker](../../scripts/repack-macos-dmg.py) locates the signed
multicall in contiguous HFS+ data, splits at sector-aligned Mach-O section
boundaries and applies ARM64 BCJ only to the code region. It retains the
4 MiB run cap and checks each compressed block by decoding it.

| Build | Signed multicall | Rebuilt DMG | Usable growth |
| --- | ---: | ---: | ---: |
| `container` | 4,394,464 B | 1,439,898 B | 34,661 B |
| `container,nxa-server/session-tasks-internal` | 4,443,968 B | 1,454,250 B | 20,309 B |

Both rebuilt images passed `check-macos-dmg.sh` on macOS 26.3.1. To isolate
compression from small image creation differences, repacking the same
internal stock image with both strategies yielded **1,478,826 → 1,454,250 B**
(24,576 B saved). All 14,950 internal and 14,580 default logical sectors
matched their respective inputs. Older macOS versions remain unverified.

Second size pass on `e1e854f`, same build settings: losslessly re-encoding
the 192, 512 and 1024 px PNGs brought the internal DMG to **1,445,390 B**.
Decoded RGBA pixels, sRGB and EXIF metadata matched the originals. Minifying
both locale modules with the existing packaged Web build and adding `bt2`
as an ARM64 match-finder candidate brought it to **1,444,478 B** (signed
multicall **4,427,552 B**). The default DMG measured **1,429,126 B** (signed
multicall **4,378,048 B**). Both passed mounted checks.

After the lifecycle, budget and FIFO review fixes (working tree based on
`d5168d0`), the internal macOS arm64 build measured **4,444,048 B** signed
multicall and **1,449,062 B** DMG. Mounted checks passed. This leaves
**25,497 B** of usable growth before 24D.

Size pass on `ae3c221`, same internal configuration: computing the terminal
budget from validated ID lengths yielded **1,448,822 B**. Adding `bt2`
candidates for code and unwind data yielded **1,448,406 B** (signed multicall
**4,444,048 B**). Mounted checks passed. Usable growth is **26,153 B**;
small differences between freshly created images are expected.

With 24D, R11 and the Web/TUI composer changes, the macOS arm64 package
(`container,nxa-cli/session-tasks-internal`) measured **4,509,936 B** signed
multicall and **1,470,466 B** DMG. This leaves **4,093 B** of usable growth
under the strict `< 1,474,560 B` limit. Image verification, mounted checks
and the offline multiline/queue/steer PTY fixture passed.

On the `0.5.4-beta.0` tree with `session-tasks-internal` enabled by the
default package scripts, the macOS arm64 package measured **4,526,384 B**
signed multicall and **1,472,046 B** DMG, leaving **2,513 B** of usable
growth. Signature, image and mounted checks passed.

The existing `0.5.4-beta.0` arm64 DMG passed a second
`sh scripts/check-macos-dmg.sh dist/update-0.5.4-beta.0/nxa-macos-arm64.dmg`
check on 2026-12-27, including mounted signature verification, CLI dispatch
and stdio TUI checks. The checked image's SHA-256 was
`fb18c7330584c19c6f00b49a44ac8174c329f6fe2b307e2c5c7023fad9039497`.

### Packaged resource measurements

On 2026-12-27, the signed macOS arm64 `0.5.4-beta.0` multicall (SHA-256
`3d797c8c9594010a984ace527cc633036f367fc2994edef07fba1ed0362adf8b`)
ran with isolated homes, real local tools and tool networking disabled.
Across seven launches with no configured provider, median time from spawn
to a successful `/health` response was **28.451 ms**. All seven advertised
`task_views: true`. Median Server RSS after one second idle was **8,404,992 B**.

Three separate runs with an authenticated loopback provider repeated the
two-command output test above. Both commands exited zero in every run.
Each of the four streams produced 10,000,000 B, discarded 9,983,616 B and
retained 16,384 B. Server high-water RSS (`wait4`, excluding command
processes) was 10,747,904, 10,977,280 and 11,059,200 B, a median of
**10,977,280 B**. These are local samples, not performance guarantees.

### Focused regression checks

Run these offline from the repository root, one Cargo command at a time.
On Linux, first provision `bubblewrap` and pass the sandbox probe in
[CI](../../.github/workflows/ci.yml). The focused `--include-ignored`
selection includes tests that require that sandbox.

```sh
cargo test --locked --offline -p nxa-schedule -p nxa-server -p nxa-tools -p nxa-runtime \
  --features nxa-server/session-tasks-internal --lib --test behavior -- \
  --include-ignored command::tests inbox::tests exec::tasks background_command \
  background_commands_inherit_foreground_consent command_steer_requires command_queue \
  task_delivery_requires task_tool normal_task_session task_views task_view_polling

cargo test --locked --offline -p nxa-headless --test stdio -- task_views_capability
cargo test --locked --offline -p nxa-headless --features session-tasks-internal \
  --test stdio -- task_ stalled_stdout_teardown
cargo test --locked --offline -p nxa-tui --features session-tasks-internal \
  --lib -- task_views task_session task_inspect task_client tasks::tests
node --test crates/nxa-server/tests/web_tasks.mjs
```

The macOS fixtures include a real Server process
with two live jobs, external project removal, SIGTERM cleanup, and single-request
follow-ups under output truncation and HTTP 503. No live provider is needed.

On 2026-12-27, the macOS arm64 working tree based on `0254b82` passed
52 focused scheduler, Runtime, Server and Tools tests, 6 Headless tests
across both feature selections and 10 TUI tests. All 258 Web tests passed,
including 6 task-view tests. The offline release and installer suites passed
35 and 1 tests respectively.

Linux arm64 preflight on `2f4d2bf` (Docker Desktop, `rust:1.99-bookworm`,
offline) passed 48 tests: 36 across Runtime, Schedule, Server and Tools,
2 Headless capability and mode checks, and 10 TUI tests. The image lacked
`bwrap`. The 15 ignored sandbox tests and four Headless process tests
compiled but did not run. This preflight does not establish sandbox support.

At `cfe9996`, [Ubuntu CI](https://github.com/immane/nxa/actions/runs/52109646565)
provisioned `bubblewrap` and passed all 19 process tests (11 Tools, 4 Server
and 4 Headless). Linux stdio cleanup checks track an inherited file descriptor
because sandbox PIDs are not host PIDs. The real Server SIGTERM/project-revocation
fixture remains macOS-only. The overall run failed Clippy and the HTTP/stdio
Explore parity test, which compared sessions with different tool capabilities.

### Release evidence

- [CI on `bf0e1077`](https://github.com/immane/nxa/actions/runs/52162472907)
  passed Clippy and the complete Ubuntu and macOS suites, including
  [HTTP/stdio Explore parity](../../crates/nxa-headless/tests/parity/explore.rs).
  Only README translations, README and release notes changed between that
  revision and `baae8ca2`; the tag's documentation-only CI skipped Rust jobs.
- The [release workflow](https://github.com/immane/nxa/actions/runs/52162972714)
  published [v0.5.4-beta.1](https://github.com/immane/nxa/releases/tag/v0.5.4-beta.1)
  at `baae8ca2`. Keep the [shipped eligibility rules](../releases/v0.5.4-beta.1.md)
  and `session-tasks-internal` enabled in both Task 25A images. The published
  Linux x86_64 GNU archive is 2,438,049 B; the macOS arm64 DMG is 1,452,790 B.

### Linux package preflight

At `baae8ca2`, Docker Desktop on Apple Silicon running Linux amd64
(`rust:1.99.0-bookworm`, esbuild 0.28.2) built a local 2,454,410 B archive
with `python3 scripts/package-release.py --offline --output-dir /dist`.
The installed ELF was 5,450,384 B. Installation into a path with spaces and
the [release workflow](../../.github/workflows/release.yml) Unix session,
CLI, input pressure and stage 3 parity checks passed. These local sizes
are distinct from the published archive above.

The standard `bwrap` probe could not create a namespace on Docker Desktop.
Runs with modified container security settings or substituted `/proc`
mounts are excluded from acceptance. The independent guest below passed
both [unmodified sandbox probes](../../.github/workflows/ci.yml).

### Remaining release checks

- [x] **Linux release baseline, 2026-12-28.** Downloaded the published
  `nxa-0.5.4-beta.1-x86_64-unknown-linux-gnu.tar.gz` (SHA-256
  `ee38a6886cb137c343223a6e5e133543af887af1f4c0d494b360906fe35229d2`),
  verified the GitHub asset digest and installed into a path with spaces.
  QEMU TCG booted an independent Debian x86_64 kernel
  `6.1.0-50-cloud-amd64` with no external NIC. UID 1000 ran Debian
  `bubblewrap` 0.8.0 with the original namespace and `/proc` settings.
  The [installed CLI check](../../crates/nxa-tui/tests/linux_release_tasks.py)
  negotiated `task-views-v1`, collected exit 7 and `collected` stdout,
  and verified the live command's inherited descriptor disappeared on close.
  Additional loopback probes passed HTTP task paging, stop, capacity,
  failed-origin cancellation and SIGTERM, stdio EOF cleanup, strict and
  missing-sandbox denials, both coding loops and workspace handoff.
  The TUI initially reported `sandbox unavailable` under emulation; the
  same `:tasks` check passed alone on a fresh boot, including confirmed
  stop and process cleanup. Debian 12 also printed a weak `GLIBC_2.39`
  symbol-version warning for the published executable. These results
  establish the task baseline, not a new minimum glibc support promise.

The 24D task views add Web `/tasks` with running-count/dialog
controls and stdio TUI `:tasks`/`/tasks` views as described above; `Ctrl+B`,
in-process TUI and restored-session task views remain unimplemented. R11
keeps valid UTF-8 characters intact across output page boundaries; discarded
or invalid bytes decode lossily while byte cursors remain absolute. The
macOS tests cover paging, task controls, workspace removal, session close,
EOF and stalled stdout cleanup.
