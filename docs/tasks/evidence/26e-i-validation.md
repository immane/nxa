# Task 26E–26I implementation validation

**Historical snapshot:** This document records implementation validation at the time of the 26E–26I joint review. Its implementation and host-boundary scope were accepted for code/task purposes (see final review below); the checkboxes were later marked complete and subsequent 26J–26M work is recorded in the Task 26 document and the 26J–26M evidence records. Statements below such as "checkboxes remain unchecked" and "26J–26M have not started" describe this historical snapshot.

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
- `a45a8dfe`, `1c463fe0`, `b08f3985`, `f9d0ad7b`, `5eeaa829` validation, contract and measurement records
- `4b79e052` feature-gated Full and core-minimal CLI variants
- `d4b4e24c`, `e3f37639` variant measurement and default-surface test records
- `c8a683c1` minimal C launcher for core-minimal variant
- `01acb62d` trusted host runtime composer, tool and provider installation APIs
- `a97c53b4`, `5d5114cc` host-API artifact record and host probe schema test fix
- `0706fc86`, `015d8f0d` ConnectionGrant transport token bridge and regression record
- `13010773` host provider/tool/side-question trust boundary fixes
- `84381b63` restore Container default for release packaging
- `48dfdaa6` single-model host provider port binding and cancellation-safe side questions
- `e11522ff` packaged HTML leading-whitespace trim
- `fa1a74ec` final 26E–26I validation and signed variant gate record
- `42c768e4` accepted 26E–26I status and preserved variant requirements

## Validation run locally

All commands below were run serially against the working tree at the listed
revision/code state. Logs are local under `dist/26low.pRlpuX/`.

| Check | Result | Log |
| --- | --- | --- |
| `nxa-extensions` library tests | 101 passed | `final-libs-2.log` |
| `nxa-context` library tests | 35 passed | `final-libs-2.log` |
| `nxa-runtime` library tests | 397 passed, 1 ignored | `reviewfix3-runtime-lib.log` |
| `nxa-server` library tests | 139 passed (also rerun after packaged HTML trim) | `reviewfix3-server-lib.log`, `final-server-lib-after-web.log` |
| `nxa-server --test behavior` | 204 passed (also rerun after packaged HTML trim) | `reviewfix3-server-behavior.log`, `final-server-behavior-after-web.log` |
| Peer v2 contract checker | PASS: 54 cases, 5 negotiation, 9 ready checks | `reviewfix-peer-contract.log` |
| Mixed legacy Strict tests | server, headless stdio and TUI targeted regressions passed | prior targeted logs |
| Core Clippy (`-D warnings`, lib + all targets) | passed for runtime/server after final review fixes; server rerun after packaged HTML trim | `reviewfix3-clippy.log`, `final-clippy-server-after-web.log` |
| Signed DMG mounted checks (Full default) | `scripts/check-macos-dmg.sh` passed (mounted install, strict signatures, CLI/PTY offline workflows, core coding workflow) | `final2-full-check.log` |
| Default Full Container-inclusive package gate | signed DMG 1,474,314 B passed strict 1,474,560 B gate | `final2-full-build.log` |
| Core/Server-minimal runtime checks | strict codesign, `libSystem`-only trampoline, bare usage, `tui` refusal, `/health` 200, Web `503`, and signed DMG verification passed | `final2-minimal-tui.log`, `final2-minimal-health.out` |
| Default Full feature surface tests | `nxa-server` lib 136, behavior 204, `nxa-cli` behavior 11 passed | `variant-surface-tests.log` |
| Full / core-minimal compile checks | `cargo check -p nxa-runtime -p nxa-server --all-targets` and `nxa-server --all-targets` package HTML changes passed | `review-fixes-3-check.log`, `html-min-check.log` |
| Host installation API regressions | composer/provider/tools, authentication predicate, two distinguishable model ports (cross-model port reuse rejected), and reverse config collision tests passed | `reviewfix-host-3.log` |
| Side-question authority/model-gate/cancellation regressions | authority, model gates, dropped-future blocked-provider cancellation, and queued-before-start zero-dispatch cancellation passed | `reviewfix-side-question-3.log` |
| ConnectionGrant transport token regression | `connection_owner_is_not_a_bearer_and_disconnect_withdraws_pending_work` passed | `connection-transport-token-release.log` |
| Python SDK tests | 21 passed | `final2-python-sdk.log` |
| TypeScript SDK + Goal tests on signed payload | 51 passed, 0 skipped | `final2-ts-goal.log` |
| Signed payload peer isolation check | PASS | `final2-check-peer.log` |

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
- Each host provider port is bound to one explicit model identity; two
  distinguishable host ports/models select their own adapter and reject mismatched
  model/provider pairs. Session creation, restore, submit and side questions
  reject model mismatches and host/config ID collisions in either registration
  order, and provider edits reject installed host IDs. Installed host
  providers/tools require bearer authentication; host tools require enabled
  tools mode, cannot be switched to disabled, and report `backend: "external"`,
  `permission_mode: null`, and a bounded `backend_id`. Side questions recheck
  live authority before dispatch, during provider work and before delivery,
  cancel a blocked provider promptly when the future is dropped or queued
  before start (with zero provider dispatch), refuse composer-installed model
  gates, and reject extension-owned sessions. Reusing one host ProviderPort
  under another registration is rejected.

## Final joint security and acceptance review

Read-only senior review examined the host-boundary APIs, feature variants,
side-question path and Candidate 3/stdio v1/transport-check boundaries across
three passes. Findings were fixed and rechecked:

1. Authentication predicate now covers installed host providers/tools; host
   providers bind explicit models; host tools require enabled mode and report
   the actual external backend; side questions enforce authority/model gates;
   reverse-order host/config collisions are rejected; ordinary packaging
   retains Container.
2. Execution reports external host tools as `backend: "external"`,
   `permission_mode: null`, `backend_id`; each host provider port is bound to
   one explicit model and cross-model port reuse is rejected; side-question
   watchdog/cancellation is drop-safe and rechecks activity before dispatch.
3. Reusing one ProviderPort under another registration is rejected; a queued
   blocking side-question worker checks cancellation before provider dispatch
   and zero provider calls occur after cancellation.

The final review response was: "No blocking issue remains. Both findings are
resolved, with corresponding regression coverage and consistent contract
documentation." Task 26E–26I implementation and host-boundary scope are
accepted for code/task purposes. Task 26L/26M release work remains open; both
default Container-inclusive variants are below the strict size gate, while
Full remains above the 1,420,000 B planning target.

## Distribution and remaining acceptance work

- Previous temporary no-Container measurement for archive `3c6fa165`:
  signed DMG 1,417,054 B (57,506 B below the 1,474,560 B strict limit);
  historical Container-inclusive 26E–G image was 1,483,634 B (over limit).
- Ordinary packaging retains the Container-inclusive feature set
  (`container,session-tasks-internal`); no-Container is an explicit
  measurement-only selector. Packaged Web builds trim leading HTML indentation
  from `index.html` into build output only, keeping the source asset unchanged.
- Current default-variant measurement (`dist/26final2.1798733361`) after all
  review fixes, with fresh Rust payloads and current Swift launcher where
  applicable (temporary VFS overlay for local CLT duplicate `SwiftBridging`):
  - Full (`tui,web,app,container,session-tasks-internal`): signed payload
    4,524,176 B SHA-256
    `8d08e054b144d13ed0b85a68e359766d7372a4f0d63cd4d5f172285f82eb5519`;
    signed DMG 1,474,314 B SHA-256
    `58c2ebe859f051da9716ae41a1f910f974300fe57c2c72f225b6afe843c55e00`;
    246 B below the strict limit and 54,314 B above the 1,420,000 B planning
    target. `check-macos-dmg.sh`,
    signed-payload `check-peer.py`, Python SDK 21 tests and TypeScript/Goal 51
    tests passed.
  - Core/Server-minimal (`container,session-tasks-internal`): signed payload
    3,257,344 B SHA-256
    `c6d29d51cb39b5953c9ad315285543dc36611253f9ec5b37d248a621f6bb2a88`;
    signed DMG 1,076,558 B SHA-256
    `b308d2ab8338b3c9681d188e4e3e62940ef28624917309b8d9a1b1795927b9e2`;
    398,002 B below the strict limit. The packaged launcher is a C trampoline
    linked only to `libSystem` (no AppKit/WebKit); strict codesign, hdiutil
    verification, bare usage, explicit `tui` refusal, `/health` 200 and Web
    `503` checks passed.
  - Measurement-only Full no-Container experiment
    (`tui,web,app,session-tasks-internal`): signed payload 4,359,488 B
    SHA-256 `10726fbd4db15ce7afb28a09958ff99b6f8cd2a14493ad8cfe319ad4c64bfeeb`;
    signed DMG 1,425,034 B SHA-256
    `84d7a278cc07a9928a6898b2dde61e48a363d4b5823890d60aa22e651a350ee3`;
    49,526 B below the strict limit. Omitting Container is not replacement
    evidence, is not a default variant, and does not satisfy 26G.
  - This does not settle 26L or 26M.
- The earlier read-only security review confirmed the response-review-before-
  retry fix (`7bbc6aed`) and reported no remaining blocker in the reviewed
  changes.
- Host composition is wired through trusted server installation APIs:
  `Server::set_runtime_composer` (context source/decision provider/hooks),
  `Server::set_host_tools` (external trusted ToolPort/backend with explicit
  access classification, enabled-tools requirement, and external execution
  report with bounded backend_id and null permission_mode) and
  `Server::set_host_provider` (trusted ProviderPort bound to one explicit model
  identity per port; distinct models require distinct IDs and ports; reserved
  ID and config collision checks in both orders). Installed host providers/tools
  require bearer authentication; creation, restore, submit and side questions
  reject model/config conflicts and cross-model port reuse.
  Ordinary config, workspace, Plugin v2 and MCP cannot call them;
  `ConnectionGrant` remains the process-local transport-owner boundary
  documented at
  `docs/contracts/08-peer-negotiation.md#host-composition-and-transport-boundaries-26f26i`.
  A host-owned synchronous transport can bridge
  `ConnectionGrant::transport_token()` into the existing scoped HTTP header
  contract, and dropping the owner revokes it. Side questions recheck live
  runtime authority before dispatch, during provider work and before delivery,
  cancel queued/blocked providers on future drop, refuse composer-installed
  model gates and reject extension-owned sessions.
- Feature-gated surface variants are implemented in `nxa-cli` (`tui`, `web`,
  `app`; `app` implies `web`), with `nxa-server/web` gating Web assets and
  explicit `503` UI responses when disabled. The packaging script supports
  `--variant full|core-minimal` and records the selected feature set.
- Task 26J–26M and `0.7.0` release work have not started. Entry conditions for
  26J: use a pinned signed candidate (both default variants below strict gate;
  currently Full 1,474,314 B and Core/Server-minimal 1,076,558 B), keep
  Container retention, preserve Candidate 3/stdio v1 and host-only trust
  boundaries, and do not publish or start 26J–26M in this task.
