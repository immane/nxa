# nxa Documentation

nxa is a Rust coding agent designed around very fast startup, low resource usage, and replaceable integrations. General-purpose capabilities can be added through plugins without turning the core into a large framework.

## Implementation Status

Status: **scoped M0 accepted on 2026-11-02**; the authoritative current
decision and baseline are in [M0 gates](tasks/04-m0-gates.md). The old sizes,
checks and measurements below remain historical context and are not promoted
to the accepted baseline. Subsequent milestones and production/security
readiness are not accepted by this decision.

The workspace contains a test-only M0 implementation driven by scripted
fakes (`nxa-fakes`) through one `nxa-runtime` policy boundary.
`cargo build --workspace --release` produces two release binaries over that
shared runtime: `nxa-headless` and `nxa-tui`. Historical size and timing
figures below were recorded before the project was renamed to `nxa`; the
current binary names are used here to avoid presenting the old name as a
current command.
The repository also contains engineering guidance and the
[MIT license](../LICENSE). Opt-in OpenAI-compatible live providers and
root-jailed file reads/writes are now implemented; see
[QUICKSTART.md](../QUICKSTART.md) for current wiring and limitations.
External plugins were not implemented at this baseline. The current Web
command-plugin implementation is documented in the [plugin guide](design/04-tool-plugins.md).
M0 persistence was an in-memory ephemeral store that self-identifies as non-durable. Historical
`cargo test --workspace`, `cargo fmt --check`, and clippy runs were recorded
as passing on macOS and Linux (137 tests at the time, 0 failures); because
implementation slices are still landing, those checks are pending
re-verification and are not current evidence.

The numbers below are historical spawn-to-exit characterization runs
(`tools/perf/startup.py`, warm `n=50` per mode unless noted), not the
first-interactive startup definition in the performance design; they cannot
be compared with the 100 ms target and are not acceptance evidence. The
macOS environment was Mac16,10 Apple M4, Darwin 25.3.0 arm64, rustc 1.94.0,
default release profile, no crate features. The Linux numbers were recorded
in a 6.12.76-linuxkit aarch64 container with rustc 1.99.0; no bare-metal
Linux run exists. Compiler versions are environment records only: no exact
compiler pin has been selected yet (the toolchain choice is still pending),
so they establish no stable pin or support matrix.

`nxa-headless "hello"` warm p50 4.7 ms / p95 6.0 ms / max 7.0 ms and
unprepared-cache p50 4.9 ms / p95 5.9 ms / max 10.8 ms; `nxa-tui`
(non-terminal fallback transcript; no PTY here) warm p50 5.4 ms / p95
11.1 ms / max 11.3 ms and unprepared-cache p50 5.0 ms / p95 10.4 ms / max
38.7 ms. The "cold" runs used no cache purge, so they are
unprepared-cache runs, not genuine cold-cache results. RSS results are
method-confounded and not baseline evidence: the harness reports the
cumulative `RUSAGE_CHILDREN` high-water mark, which includes other child
processes such as the cache-purge command and can charge unrelated memory
to the binary. The one-off `/usr/bin/time -l` readings (1,998,848 bytes
headless / 2,195,456 bytes TUI, 0 page faults) are single samples, and the
unreproduced 514 MB harness reading during the first Linux cold batch is
retained as an unresolved anomaly rather than discarded: it shows the
method cannot yet attribute RSS reliably.

Linux numbers (same harness and method, release build in-container):
`nxa-headless "hello"` warm p50 2.0 ms / p95 2.0 ms / max 2.1 ms
(`n=50`) and cold via `drop_caches` p50 2.8 ms / p95 19.8 ms / max 21.2 ms
(`n=20`); `nxa-tui` bare warm p50 2.0 ms / p95 5.0 ms / max 37.5 ms
(`n=50`) and cold p50 6.5-6.8 ms / p95 ~70-73 ms / max up to 169 ms (two
`n=20` runs). Linux child max RSS ≈ 12 MB by the harness and `time -v` on a
cold TUI launch reports 2,136 KB; both carry the RSS confound and small
samples, so neither is a baseline. PTY/TUI-readiness, idle-CPU, streaming,
buffer high-water, and dispatch-overhead numbers do not exist yet. Known
limits: ephemeral-only storage, no real provider/plugin support,
`RunFinished(Failed)` carries no provider detail, disconnect surfaces as
`LimitReached`, and CJK width handling is approximate. No verified
provider/platform compatibility claims beyond this.

## Document Status and Authority

- **Accepted project direction** records requirements confirmed by the project owner, not implemented behavior.
- **Draft design** proposes how to satisfy those requirements.
- **Draft contract** proposes interfaces and invariants to review before implementation. Type names describe semantics, not an existing Rust API, ABI, or wire format.
- **Implemented behavior** must be identified with its implementation and tested scope when it exists.

Follow explicit user requirements and applicable repository guidance. Accepted decisions and contracts take precedence over draft proposals. A newer draft does not silently supersede an accepted decision. Update related documents together when an authorized change affects their assumptions.

## Design

Context Management is a central project priority. The
[context management design](design/12-context-management.md) records the
source-history/active-view architecture, evidence-system extension boundary,
benchmark metrics, and 92K -> 64K -> 32K validation direction. Its detailed
interfaces remain proposed; this link is not a claim of completed implementation.

| Document | Purpose | Status |
| --- | --- | --- |
| [00 - Overview](design/00-overview.md) | Goals, scope, and first-release boundaries | Draft design; confirmed requirements identified |
| [01 - Components](design/01-components.md) | Responsibilities, dependency direction, and extension boundaries | Draft design |
| [02 - Execution](design/02-execution.md) | Startup, agent loop, state ownership, and shutdown | Draft design |
| [03 - Model integration](design/03-model-integration.md) | Broad provider coverage without vendor SDK proliferation | Draft design |
| [04 - Tool plugins](design/04-tool-plugins.md) | Built-in Rust tools and Web-managed local command plugins | Command v1 and v2, including optional session processes |
| [05 - Performance](design/05-performance.md) | Startup acceptance, resource measurement, and optimization | Draft design; startup goal confirmed |
| [06 - Security](design/06-security.md) | Trust, authorization, side effects, and separate isolation work | Draft design |
| [07 - TUI and headless frontends](design/07-tui.md) | Grok Build-style layout, approvals, history, and script entry point | Draft design; product defaults accepted |
| [08 - API relay](design/08-api-relay.md) | Relay provider plugins and existing-service/local-executor boundaries | Draft design; integration scope accepted |
| [09 - Implementation readiness](design/09-implementation-readiness.md) | Engineering gates, M0 acceptance, and concise-code review | Draft engineering gates |
| [10 - Pi architecture reference](design/10-pi-reference.md) | Observed Pi patterns adopted in principle and explicitly excluded | Draft reference note |
| [11 - Optional container execution](design/11-container-execution.md) | Internal prototype status, target backend architecture, isolation gates, lifecycle, and acceptance | Feature-gated TUI/server integration; native Linux isolation unvalidated |
| [12 - Context management](design/12-context-management.md) | Source history, transactional compaction, evidence-system evolution, benchmark metrics, and shrinking-window validation | Owner-confirmed priority/direction; detailed design proposed; partial existing implementation |
| [13 - Tool execution reliability](design/13-tool-execution-reliability.md) | Global worker admission, process exit observations, bounded progress, long-call presentation, cleanup reconciliation, and compatibility boundaries | Draft design proposal; benchmark-only mitigations distinguished from proposed global behavior |
| [14 - Built-in web client](design/14-web-client.md) | Embedded HTML/CSS/JS session client, project selection, provider/model editing, authentication, streaming, recovery, and known limits | Live sessions and opt-in saved history |
| [15 - Prompt cache stability](design/15-prompt-cache.md) | Append-only request-prefix invariant, diagnosed cache-prefix drift, staged repair, accounting, and validation | Owner-confirmed direction; implementation in progress |
| [16 - Default tool network access](design/16-tool-network-access.md) | Default local/container networking, independent filesystem and approval boundaries, offline configuration, migration, and platform validation | Implemented; macOS local and Docker Desktop offline checks; native Linux validation outstanding |
| [17 - Extensibility](design/17-extensibility.md) | Implementation audit, trust boundaries, capability model, optional SDK/host and future applications | Proposal with an experimental [Goal pilot](../extensions/apps/goal/README.md) |
| [18 - Context compaction optimization](design/18-context-compaction-optimization.md) | Observed large-history compaction cost, comparison with Claude Code/Codex/OpenCode/DeepSeek Harness, and phased optimization proposal | Draft proposal; not implemented |
| [19 - Browser Linux demo](design/19-browser-linux-demo.md) | Website migration, 32-bit guest, TUI and Web integration, network bridge, snapshots, and release gates | P0 and P1 passed; P2+ pending |

The context-management design also records the exposed Sphinx endurance-run
findings and a staged follow-up proposal for bounded context and stagnation
recovery. These are investigation results and proposed work, not implemented
behavior.

## Contracts

| Document | Purpose | Status |
| --- | --- | --- |
| [00 - Common](contracts/00-common.md) | Shared identifiers, data ownership, errors, limits, and compatibility | Draft contract |
| [01 - Provider](contracts/01-provider.md) | Requests, normalized streaming events, and continuation correctness | Draft contract |
| [02 - Tool](contracts/02-tool.md) | Tool registration, execution, authorization, and outcomes | Draft contract |
| [03 - Commands and events](contracts/03-command-events.md) | Frontend/runtime interaction, ordering, and backpressure | Draft contract |
| [04 - Session store](contracts/04-session-store.md) | Persistence, durability, interrupted operations, and recovery | Draft contract |
| [05 - Configuration](contracts/05-configuration.md) | Configuration snapshots, credentials, permissions, and bounded defaults | Draft contract |
| [06 - Interactive stdio protocol](contracts/06-stdio-protocol.md) | Private TUI ↔ `nxa-headless --stdio` pipe mapping of commands and events | Revision 1 implemented; contract draft |
| [07 - Extension control](contracts/07-extension-control.md) | Existing transport map, application profile, observations, safe reconciliation and proposed scoped control | Experimental private-child profile; shared control proposed |
| [08 - Peer negotiation](contracts/08-peer-negotiation.md) | Separate peer discovery, permission reporting, profile constraints and delegated decisions | Experimental Unix transport check; policy contracts proposed |

## Research

- [Agent benchmarks](research/agent-benchmarks.md): benchmark fit, integration gaps, safe bring-up, and error accounting for nxa.

## Decisions

- [00 - Project foundation](design/decisions/00-project-foundation.md): accepted project direction.
- [01 - First-release defaults](design/decisions/01-first-release-defaults.md): accepted permissions, UI, sessions, entry points, authentication, relay scope, and code-simplicity requirements.
- [02 - Extension boundary](design/decisions/02-extension-boundary.md): pilot choices, alternatives, proposed and deferred decisions.

## Phase 1 Tasks

| Document | Purpose | Status |
| --- | --- | --- |
| [00 - Overview](tasks/00-overview.md) | M0 scope, task map, and operating rules | Draft task plan |
| [01 - Pipeline](tasks/01-pipeline.md) | Stage order, dependencies, and parallel lanes | Draft task plan |
| [02 - Workflow](tasks/02-workflow.md) | Orchestration steps, handoffs, and verification loops | Draft task plan |
| [03 - Subagents](tasks/03-subagents.md) | Logical roles mapped to `explore` and `general` subagents | Draft task plan |
| [04 - M0 gates](tasks/04-m0-gates.md) | Entry/exit criteria and completion evidence | Draft task plan |
| [05 - TUI brief](tasks/05-tui-brief.md) | Grok Build / Pi interaction research for P5B | Draft research brief |
| [06 - M0 lock](tasks/06-m0-lock.md) | Accepted M0 semantics for P2-P5 (P0 exit) | Accepted for M0; test-only |

## Follow-on migration

The [native Windows milestone](tasks/16-windows-native-port.md) and
[shared Engine Bootstrap and thin-client migration](tasks/17-shared-engine-bootstrap.md)
record platform and packaging gates. Packaged TUI builds use interactive stdio.

The [Server / Headless shared-capability audit](review/SERVER_HEADLESS_AUDIT.md)
maps the two production paths, identifies remaining differences and proposes
merge gates without changing either transport's permissions.

The follow-on [shared and remote container environments task](tasks/18-shared-and-remote-environments.md)
covers Shared allocation with project-scoped file tools in one trust domain,
Dedicated allocation with separate project mounts, Web/TUI/desktop options,
and a later SSH-based remote workspace pilot.

The [container MCP proposal](tasks/19-container-mcp.md) explores exposing
NXA's container tools to external agents over stdio, then running third-party
MCP services in separate containers.

The [extensibility execution plan](tasks/20-extensibility.md) records the
contract-first roadmap, Goal pilot, measured cost and remaining security gates.
Use the [Coding Agent runbook](tasks/21-extension-agent.md) for individual
work items, verification, independent review and restart instructions.

[Task 22: Unified append-only session store](tasks/22-append-only-session-store.md)
records the macOS and Linux implementation, including shared history,
paged listing and CLI-only partial deletion. See the
[session store contract](contracts/04-session-store.md) for current behavior
and the [22W completion record](tasks/22w-windows-session-store.md) for Windows implementation and acceptance.

[Task 23: Unified engine and platform boundaries](tasks/23-unified-engine-and-platform-boundaries.md)
plans shared session assembly and store resolution, followed by Helper and
inbox consolidation. The storage milestone is the integration point for 22W.

[Task 24: Session task scheduling](tasks/24-session-task-scheduling.md)
implements bounded background commands behind the opt-in
`nxa-cli/session-tasks-internal` feature (enabled by default in the macOS and
Linux 0.5.4-beta packages and `scripts/install.sh`), with explicit collection
and opt-in completion delivery through `nxa-schedule`.

Release order: **Task 25 → Task 26 (`0.7.0`) → Tasks 27+**.

Planned macOS distribution: [NXA Core and NXA Standard](tasks/29-external-feature-parity.md#macos-distribution).
Core ships at Task 26 under the floppy limit. Standard follows at Task 29
with the same core binary, the Extension Host and restored first-party features.
The same [distribution profiles](tasks/27-external-extension-host-and-ecosystem.md#distribution-profiles)
will support [i686 WebVM images](design/19-browser-linux-demo.md#planned-i686-distribution-profiles)
with different preinstalled tools and extensions.

1. [Task 25: Core stabilization and modularization](tasks/25-core-stabilization-and-modularization.md) — [0.6.0-beta release](releases/v0.6.0-beta.md), [core inventory](tasks/25-core-stabilization-and-modularization.md#release-inventory), [distribution and migration](tasks/25-core-stabilization-and-modularization.md#25f--independent-distribution-and-migration) and [extension boundary review](tasks/25-core-stabilization-and-modularization.md#check-the-boundary-against-three-extensions). `0.6.x` is the final core repair window.
2. [Task 26: Final core boundary and freeze](tasks/26-final-core-boundary-and-freeze.md) — verify reusable primitives with minimal external probes, then release **`0.7.0`** with the full integrated agent under the floppy limit.
3. [Task 27: Production Extension Host](tasks/27-external-extension-host-and-ecosystem.md#task-27--production-extension-host) — install and manage extensions externally.
4. [Task 28: Developer APIs and shared services](tasks/27-external-extension-host-and-ecosystem.md#task-28--developer-apis-and-shared-services) — publish SDKs, commands, state and services.
5. **[Task 29: Restore externalized features](tasks/29-external-feature-parity.md)** — verify Rust-first feature parity and ship the Standard DMG before starting new features.
6. [Task 30: Conversation rewind extension](tasks/30-conversation-rewind.md).
7. [Task 31: Foreground to background extension](tasks/31-foreground-to-background.md).
8. [Task 32: Code checkpoints extension](tasks/32-code-checkpoints.md).
9. [Tasks 33–36](tasks/27-external-extension-host-and-ecosystem.md#task-33--memory-and-retrieval) — memory, automation, adapters and independent clients.

## Reading Order

1. Read the overview and accepted decisions for confirmed scope and defaults.
2. Read component and execution designs for boundaries and lifecycle.
3. Read common contracts before the relevant component contract.
4. Read security and performance requirements before introducing integrations or dependencies.

## Before Implementation

Follow [implementation readiness](design/09-implementation-readiness.md) and the [Phase 1 task plan](tasks/00-overview.md). Review the relevant draft contracts before relying on their detailed semantics; accepted product defaults do not automatically accept every proposed interface. Select the toolchain and dependency features for M0, then choose storage/schema/external-protocol details before their respective integrations. Establish Linux and macOS reference environments for measurements. Do not add placeholder crates, runbooks, or validators just because a document mentions a future component.
