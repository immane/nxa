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
| E5 | Proposed | One attenuating broker per trust domain, with explicit scopes, bounded observation and per-action checks before admitting shared clients. | Passing a bearer, private pipe or mutable runtime object through a convenience SDK is ambient authority. |
| E6 | Deferred | Add transport features only with a second concrete consumer and conformance evidence. | Migrating the Web app, TUI, plugins or packages together would obscure cost and compatibility regressions. |

## Open decisions

Shared-grant issuer/storage, same-user hostile-code isolation by platform,
bounded receipt retention across crashes, reliable per-turn billing and
independent SSE fan-out need evidence before shared or unattended operation.
None is a prerequisite for trusting one explicitly selected local application.
Revisit E2–E5 if an application must share a live user's session, load
untrusted code or guarantee a hard monetary ceiling.
