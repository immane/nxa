# Decision 02: extensions coordinate runs from outside the engine

Status: **proposed architecture; scoped experiment authorized**. The accepted
[foundation](00-project-foundation.md), [defaults](01-first-release-defaults.md)
and [one-engine direction](../../tasks/17-shared-engine-bootstrap.md) stand.
Implementation and verification status live in [task 20](../../tasks/20-extensibility.md).

## Context

A user wants a durable objective to survive multiple runs and interruptions.
The existing runtime already executes a run and owns policy. A session ID is
not authority, an SSE consumer competes with the Web UI, and giving a plugin
the existing Server bearer would also delegate administration and approvals.

## Decisions

| ID | Status | Choice and consequence | Alternative and reason |
| --- | --- | --- | --- |
| E1 | Established boundary | One runtime makes all execution, provider, context, admission, cancellation, limit and persistence decisions. External policies submit ordinary work. | Replacing the loop or intercepting approval in a plugin creates a second policy path. |
| E2 | Pilot | Document a restricted v1 profile for an explicitly launched, exclusively owned child. Advertise read-only semantics additively. Fail closed on an older peer. | Private Rust imports lock clients to crate internals; guessing from a version string or relying on ignored JSON fields can silently lose a restriction. A second RPC stack adds parallel semantics. |
| E3 | Pilot | A separate, trusted TypeScript application with one statically known policy and fixed capabilities; no code discovery at runtime startup. Different implementations can speak the same frames. | In-process dynamic loading increases privilege. A separate Rust client is viable but still needs authorization; a general JS package manager, Wasm engine or container per plugin adds toolchain, isolation and lifecycle work before a demonstrated need. |
| E4 | Pilot | Keep state outside conversation history. Charge a slot and publish intent before submit. No retransmission after uncertainty; require human review, a new activation and a fresh request. | Session replay confuses conversation with authority. Two files cannot implement exactly-once tool execution. A central DB or durable broker is unnecessary here. |
| E5 | Experimental prototype | An in-process host ledger in the dedicated `nxa-extensions` crate issues opaque, expiring, project/model-bound grants with generation, installation, session ownership, operation and quota limits. Only a trusted host API can issue or revoke, and the server binary has no flag to enable it. Grants remain memory-only; the event-free discovery/snapshot/submit/cancel adapter is disabled by default and receipts/floors are memory-only unless the host explicitly opens a private durable ledger. | Passing a bearer, private pipe or mutable runtime object through a convenience SDK is ambient authority. A CLI/admin HTTP issuance route would add an operator surface before isolation and persistence are reviewed. |
| E6 | Deferred | Add transport features only with a second concrete consumer and conformance evidence. | Migrating the Web app, TUI, plugins or packages together would obscure cost and compatibility regressions. |

## E01: authority trace and issuer choice (2026-12-16)

The existing trace is short. `handle_connection` authenticates one server-wide
bearer, then `route` dispatches `CreateSession`, `SubmitRun` and `Cancel`.
`create_session_inner` resolves provider, credential and project before
`build_session`. `submit_run` checks the frozen session selection, helper
authority, queue and `read_only`, then `launch_run` reaches `runtime.submit`.
`PromptInbox` receipts are session-local and only deduplicate queued input;
`cancel`, `snapshot` and `decide` look up the live runtime by session/run ID.
No current check binds an extension installation or grant to those actions.

Options compared: (a) mint grants in an external daemon or database — adds a
mandatory service and duplicates runtime ownership; (b) expose a server admin
route that mints grants — extends the broad bearer into an extension
authorization oracle; (c) issue from a trusted in-process host ledger and
carry an opaque grant on an opt-in adapter — smallest prototype, explicit
trust boundary, invalidated by restart. Choose (c).

The **operator/trusted host** can mint, inspect and revoke grants through the
`ExtensionControl` API; the model, ordinary HTTP clients and extension code
cannot. Each grant binds a principal, 64-hex installation identifier,
non-reusable `(principal, installation, generation)`, project ID, permitted
model IDs, closed operation set, session/run quotas and expiry. The adapter
binds installation through a caller-supplied header for this prototype: this
is a testable identity check, not hardware attestation or protection against a
copied token that also copies its header. Session ownership also binds the
exact live Server session instance, not only the ID string. Revocation retains
bounded host-only inspection of accepted in-flight requests and operation
states for reconciliation; no HTTP route exposes inspection. Grants and tokens
remain memory-only, so restart drops authority and requires a new host-issued
generation. Contract 07 section 7 is implemented for E12–E14: the host may
explicitly open a private durable ledger for scoped operation receipts,
generation floors, normalized digests, explicit reconciliation and crash
recovery; without that opt-in receipts stay memory-only.

Remaining risks: grants/tokens are not durable and there is no cross-process
issuer authentication; the scoped adapter exposes the allowlisted projection
over a single-reader SSE route (E23), while the transport-neutral
multi-subscriber fan-out and durable event replay remain unexposed. Queued
extension follow-ups are withdrawn before dispatch on revocation/expiry, but
already dispatched active runs are not cancelled automatically; there is no
hostile-code isolation. These keep shared control disabled from the CLI.

## Open decisions

Shared-grant issuer/storage, same-user hostile-code isolation by platform,
bounded receipt retention across crashes, reliable per-turn billing and
independent multi-subscriber SSE fan-out need evidence before shared or
unattended operation.
None is a prerequisite for trusting one explicitly selected local application.
Revisit E2–E5 if an application must share a live user's session, load
untrusted code or guarantee a hard monetary ceiling.
