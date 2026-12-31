# Task 26E–26I implementation validation

This is implementation evidence for joint review, not acceptance of Task 26.
The Task 26E–26I checkboxes remain unchecked until the joint security and
acceptance review and final distribution gates complete.

## Baseline and commits

Implementation began from `949188cc`. Local commits since that baseline:

- `779922bb` connection-owned grants and independent lifecycle fixture
- `0049c31b` contribution marker and item framing budgets
- `e3bbc9b2` shared scoped child budgets and authority withdrawal
- `44bbc265` scoped authority rechecks before queue/restore mutation
- `111d245b` session gate resolution reports
- `00d63672` mixed legacy Strict launcher tests
- `8d86a492` contract clarifications for authority, lifecycle and context
- `28b74368` detached cleanup and close reviews
- `1720a443` frozen task gates through a submitted parent
- `8d885c51` queued `202` receipt run correlation
- `64bc93f3` authority-withdrawal refusal during a pending entry gate
- `af2376de` scoped restore, queue insertion and receipt hardening
- `5cc15630` separate authority-withdrawal terminal marker
- `341b3339` scoped restore replay and queue identity race fixes
- `bf6273cf` reconnected restore execution-report assertion
- `9cd03b49` scoped restore replay-before-gate regression
- `c6cbffd9` summary gates, cancellation and accepted-run event ordering
- `8a0ce09c` all authorized scoped contribution candidates for runtime fitting
- `0e4a4224` profile resolution only for fresh scoped dispatch
- `c507d4b3` first queued correlation after revocation coverage
- `7bbc6aed` response review before provider recovery retry selection

## Validation run locally

All commands below were run serially against the working tree at the listed
revision/code state. Logs are local under `dist/26low.pRlpuX/`.

| Check | Result | Log |
| --- | --- | --- |
| `nxa-extensions` library tests | 101 passed | `final-libs-2.log` |
| `nxa-context` library tests | 35 passed | `final-libs-2.log` |
| `nxa-runtime` library tests | 394 passed, 1 ignored | `final-libs-2.log` |
| `nxa-server` library tests | 136 passed | `final-libs-2.log` |
| `nxa-server --test behavior` | 204 passed | `final-behavior.log` |
| Peer v2 contract checker | PASS: 54 cases, 5 negotiation, 9 ready checks | `peer-contract.log` |
| Mixed legacy Strict tests | server, headless stdio and TUI targeted regressions passed | prior targeted logs |
| Core Clippy (`-D warnings`, lib + all targets) | passed for extensions/context/runtime/server | `clippy-final-all-targets.log` |
| Signed DMG mounted checks | `scripts/check-macos-dmg.sh` passed | `final-dmg-check.log` |
| Python SDK tests | 21 passed | `final-python-sdk.log` |
| TypeScript SDK + Goal tests on signed payload | 51 passed, 0 skipped | `final-ts-goal.log` |
| Signed payload peer isolation check | PASS | `final-check-peer.log` |

`cargo clippy --all-targets -- -D warnings` now also passes after replacing
the two test-only closure tuple annotations in
`crates/nxa-extensions/src/decision.rs` with local type aliases.

## Review fixes covered by regressions

- `BeforeModelRequest` / `AfterModelResponse` gates cannot be bypassed by
  optimized parallel summary-map or background summary workers; sequential
  summary requests use the ordered gate path. A required response-review
  denial prevents a second summary attempt before recovery scheduling.
- One-shot approval and denial are rejected after cancellation, terminal
  selection or deadline expiry.
- An accepted run whose authority is withdrawn during blocked durable input
  admission publishes `RunStarted` before `RunFinished(Refused)`.
- `ScopedContext` returns all live authorized candidates in priority order;
  final marker/framing-aware fitting remains in the runtime.
- Scoped profile resolution runs only in fresh dispatch, preserving recorded
  replay responses after resolver withdrawal.
- Scoped restore HTTP routes gate before saved-identity metadata lookup while
  scoped replay returns before a later fresh-dispatch gate.
- Queue/steer insertion rechecks live authority, refunds refused quota, and
  rejects mismatched operation identities under the inbox lock.
- Queue receipt correlation is bound to the admitted operation scope, remains
  usable after later grant revocation/expiry, reserves capacity for the
  unresolved run identity, and requires positive `QueueAdd` proof.
- Cleanup and close hooks run detached and best-effort; pending callbacks do
  not delay terminal delivery, resource release, session drop or notices.

## Distribution and remaining acceptance work

- Previous temporary no-Container measurement for archive `3c6fa165`:
  signed DMG 1,417,054 B (57,506 B below the 1,474,560 B strict limit);
  historical Container-inclusive 26E–G image was 1,483,634 B (over limit).
- Current working-tree implementation measurement (`HEAD 7bbc6aed` plus the
  final Clippy-only test cleanup, existing uncommitted TUI render and
  temporary packaging default): signed payload 4,359,488 B SHA-256
  `b6e131cfbccae37398fc3b60fcbf6bd2a36c669df4e8675e7a05f3b1dbabb7bf`;
  signed DMG 1,422,850 B SHA-256
  `2eb18ae0590de05e3a270c0d183f052b34b302bb5b84ec209ce3ce6c08ed27a6`,
  51,710 B below the strict limit and 2,850 B above the 1,420,000 B planning
  target. Mounted checks passed. Both Rust payload and Swift launcher were
  freshly built; a temporary VFS overlay worked around the local CLT duplicate
  `SwiftBridging` module map without changing the SDK or source tree. This
  does not settle final variant packaging, 26L or 26M.
- The final read-only security review confirmed the response-review-before-
  retry fix (`7bbc6aed`) and reported no remaining blocker in the reviewed
  changes. `cargo clippy --all-targets -- -D warnings` passes for the affected
  core crates after the final test-only cleanup.
- Host composition boundaries are explicitly documented in
  `docs/contracts/08-peer-negotiation.md#host-composition-and-transport-boundaries-26f26i`:
  scoped context/decision primitives, external trusted providers/backends and
  `ConnectionGrant` remain trusted embedder-host APIs, not default CLI/Server
  activation or v1 wire features. This matches Task 26's host-interface scope
  and avoids adding implicit authority paths.
- Task 26J–26M and `0.7.0` release work have not started.
