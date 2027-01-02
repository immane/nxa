# Tasks 27+: External Extension Host and ecosystem

**Status: Planned after the [Task 26](26-final-core-boundary-and-freeze.md)
beta release (`v0.7.0-beta.0` is published) and Windows stages 26WA–26WB.** Use
the immutable published artifacts and digests in
[26M release record](evidence/26m-release.md). Follow the
[development order](26w-windows-platform-parity.md#development-order):
27 → 26WC → 28 → 26WD → 29. Use the published agent and public contracts. Develop,
package, update and remove the host, extensions, plugins, adapters and clients
independently. No task requires rebuilding NXA or adding bundled UI controls.

## Task 27 — Production Extension Host

Turn the Task 26 reference scenarios into an independently versioned host.
Support both separate installation and a read-only copy bundled with
[NXA Standard](29-external-feature-parity.md#macos-distribution). Use the
Task 26 launch contract and start components only when needed.
Implement manifests, discovery, capability negotiation, explicit activation,
on-demand process startup, shutdown, revocation and crash isolation. Own
configuration, per-extension limits, handler ordering, bounded event fan-out,
gap reporting and optional local replay. Keep operator credentials and
human approvals outside extension processes. An ordinary hook cannot act
as a [delegated decision provider](../design/06-security.md#approval-and-profile-rules).

**Acceptance:** activate two extensions alongside an independent client.
Stop, stall and revoke one without interrupting the others. Removing the host
leaves the original standalone agent usable.

## Task 28 — Developer APIs and shared services

Publish host SDKs and examples for Rust, Python and TypeScript. Provide
namespaced command descriptors and invocation, service discovery and scoped
RPC, private global/project/session state, quotas, deletion and migrations.
Support installation, upgrade, rollback and removal with version checks.
Resolve preinstalled packages from a versioned bundle manifest. Keep user
updates, enablement, grants and mutable data outside the signed application.
Define the shared [distribution profile](#distribution-profiles) format and
validate it with host-free and host-enabled fixtures before Task 29.
Test selection, rollback to the bundled version and revocation using the
[Standard update rules](29-external-feature-parity.md#macos-distribution).

Prioritize the [Rust SDK](../../extensions/sdk/rust/README.md) for first-party
migrations. Map the Task 26 inventory to typed public operations, callbacks,
events, cancellation and errors. Verify every interaction needed for Task 29
against the released binary, including denial and disconnect. Exercise trusted
backend and decision-provider contracts separately from ordinary extension
grants. Include examples for constrained profiles and Skill contributions.

**Acceptance:** independently packaged extensions in different languages
exchange authorized data, reject collisions and incompatible versions, and
cannot read another installation's private state. A standalone Rust consumer
must pass the migration contract cases without linking private NXA crates.

## Task 29 — Restore externalized features

Complete [Rust-first feature parity](29-external-feature-parity.md) after
26WD. Ship the Standard DMG, keep Core available separately and verify
applicable workflows on all three native platforms before starting Task 30.

## Tasks 30–32 — New extensions

After Task 29, deliver three optional external packages. Run each
specification's full acceptance suite against the unchanged published `v0.7.0-beta.0` binary (26M pinned
digests). Task 26 probes demonstrate feasibility only.

| Extension | Product acceptance |
| --- | --- |
| [Task 30: Conversation rewind](30-conversation-rewind.md#acceptance) | History selection, branch management, draft recovery and safe resubmission |
| [Task 31: Foreground to background](31-foreground-to-background.md#acceptance) | Transfer, monitoring, notifications and cleanup |
| [Task 32: Code checkpoints](32-code-checkpoints.md#acceptance) | Snapshots, diffs, retention, conflict checks and recovery of code alone or alongside conversation history |

Expose commands through the host before adding Task 36 client controls.
Checkpoint support is optional for rewind; neither depends on the transfer extension.

## Task 33 — Memory and retrieval

Build Memory, RAG, indexing, project rules and compaction assistance.

**Acceptance:** retrieve attributed context within budget, reject expired
entries and isolate project data.

## Task 34 — Automation and agent orchestration

Deliver Goal, Auto Review, Supervisor, scheduled work, notifications,
validation, workflow definitions, agent teams, delegation and retry policies.
Integrate automated suggestions with [Task 31](31-foreground-to-background.md)
without granting background authority.

**Agent Profiles.** Discover and manage global and project Markdown profiles.
Use metadata for role, model preference, tool restrictions, read-only
requirements and Skill references; use the body for role instructions.
Provide Plan and Review examples and a selector for future submissions.
Project files cannot grant authority or relax the built-in ReadOnly guarantee.

**Auto Approval.** Package a separately authorized pre-execution decision
provider. Evaluate the original task, proposed action, affected resources,
reversibility and operator rules with a configurable reviewer model in an
independent context. Treat tool output and workspace text as untrusted.
Return allow or deny with a bounded reason. On uncertainty or failure,
deny without prompting. Auto Review inspects results after execution;
it has no approval authority.

**Acceptance:** coordinate parallel work, review results and stop the tree
within budget. Reconcile interruption without duplicating uncertain effects.
Switch to a custom read-only reviewer and verify that its Skills cannot
enable writes. Run unattended with Strict and Development, verify which
calls reach Auto Approval, and show that reviewer failure causes neither
execution nor a human prompt.

## Task 35 — Tool and backend ecosystem

Support dynamic tools, MCP and LSP management, provider adapters, model
routing and fallback, plus SSH and remote workspace adapters. Keep backend
installation and trust distinct from tool registration.

**Acceptance:** add and remove a tool, provider and execution backend without
changing NXA. Verify cancellation, cleanup, isolation and failure reporting.

## Task 36 — Independent clients and distribution

Build independent Web, TUI, IDE or automation clients. Render commands,
progress, input requests, reviews, history, restore previews, task controls,
usage and audit views. Keep human approvals on a trusted operator surface. Provide
external distribution and compatibility checks; add a catalog or marketplace
only when distribution needs it.

Publish Core and Standard for Linux and Windows using the platform manifests,
prerequisites and size reports verified in Task 29. Consider a Full edition
only if a distinct use case justifies another distribution channel.

### Distribution profiles

Task 28 defines the format. Task 29 ships the first two macOS profiles and
validates Linux and Windows packages. Task 36 extends distribution to other
targets, including [i686 WebVM](../design/19-browser-linux-demo.md#planned-i686-distribution-profiles).
Profiles are build inputs for packagers, not runtime configuration parsed
by the core. Changing the package list must not require recompiling NXA.

| Profile input | Resolution rule |
| --- | --- |
| Name, revision, target and runtime requirements | Select a published core by version, OS, architecture, ABI and execution variant. Reuse its exact digest across compatible profiles. |
| Optional host, extensions, plugins and system tools | Select explicit package IDs and versions plus required dependencies. Check platform, protocol and runtime support. Reject unresolved requirements, including extensions without a compatible host. |
| Defaults and resource budgets | Set initial configuration and measure download, installed size, startup and memory. Inclusion does not grant access or change the execution policy. |

Resolve each profile to a pinned manifest listing all artifacts, versions,
byte lengths and digests. Package only that selection. Preserve the distinction
between an application extension, a trusted backend and a guest OS dependency.
Allow downstream packagers to supply their own profiles without maintaining
a core fork. Document prerequisites and licenses with each distribution.

**Acceptance:** complete an end-to-end workflow without bundled UI or private
Rust APIs. Verify clean installation, upgrade, rollback and uninstall outside
the source tree. Build two profiles for one target, verify identical core
digests and different package lists, and reject a mismatched architecture.

## Shared completion rule

From Task 30 onward, include macOS, Linux and Windows in feature design and
acceptance by default. Record platform-specific prerequisites and verify
explicit refusal on unsupported surfaces.

Record the tested NXA artifact digest, protocol capabilities, external
package versions, download and installed sizes, dependencies and runtime
costs. Test unsupported capabilities and revoked grants. If the released
contract cannot express a required operation, document the failing case and
follow the [freeze exception process](26-final-core-boundary-and-freeze.md#after-the-freeze).
