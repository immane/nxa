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
| `nxa-runtime` library tests | 395 passed, 1 ignored | `final-runtime-lib.log` |
| `nxa-server` library tests | 139 passed | `final-server-lib.log` |
| `nxa-server --test behavior` | 204 passed | `reviewfix-server-behavior.log` |
| Peer v2 contract checker | PASS: 54 cases, 5 negotiation, 9 ready checks | `reviewfix-peer-contract.log` |
| Mixed legacy Strict tests | server, headless stdio and TUI targeted regressions passed | prior targeted logs |
| Core Clippy (`-D warnings`, lib + all targets) | passed for runtime/server after review fixes | `reviewfix-clippy.log` |
| Signed DMG mounted checks (Full no-Container measurement) | `scripts/check-macos-dmg.sh` passed | `reviewfix-full-nocontainer-check.log` |
| Default Full Container-inclusive package gate | rejected at 1,476,410 B (1,850 B over strict limit; recorded per 26G) | `reviewfix-full-build.log` |
| Core/Server-minimal runtime checks | strict codesign, `libSystem`-only trampoline, bare usage, `tui` refusal, `/health` 200 and Web `503` passed | `reviewfix-minimal-tui.log`, `reviewfix-minimal-health.out` |
| Default Full feature surface tests | `nxa-server` lib 136, behavior 204, `nxa-cli` behavior 11 passed | `variant-surface-tests.log` |
| Full / core-minimal compile checks | `cargo check -p nxa-cli` and minimal features both passed | `full-check.log`, `minimal-check-2.log` |
| Host installation API regressions | composer/provider/tools, authentication predicate, and reverse config collision tests passed | `host-boundary-tests.log` |
| Side-question authority/model-gate regression | `side_question_enforces_authority_and_refuses_model_gates` passed | `side-question-tests.log` |
| ConnectionGrant transport token regression | `connection_owner_is_not_a_bearer_and_disconnect_withdraws_pending_work` passed | `connection-transport-token-release.log` |
| Python SDK tests | 21 passed | `reviewfix-python-sdk.log` |
| TypeScript SDK + Goal tests on signed payload | 51 passed, 0 skipped | `reviewfix-ts-goal.log` |
| Signed payload peer isolation check | PASS | `reviewfix-check-peer.log` |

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
- Installed host providers bind explicit model IDs; session creation, restore,
  submit and side questions reject model mismatches and host/config ID
  collisions in either registration order, and provider edits reject installed
  host IDs. Installed host providers/tools require bearer authentication; host
  tools require enabled tools mode, cannot be switched to disabled, and report
  a bounded host backend label. Side questions recheck live authority before
  dispatch, during provider work and before delivery, refuse composer-installed
  model gates, and reject extension-owned sessions.

## Distribution and remaining acceptance work

- Previous temporary no-Container measurement for archive `3c6fa165`:
  signed DMG 1,417,054 B (57,506 B below the 1,474,560 B strict limit);
  historical Container-inclusive 26E–G image was 1,483,634 B (over limit).
- Ordinary packaging restored to the Container-inclusive feature set
  (`container,session-tasks-internal`); no-Container is an explicit
  measurement-only selector.
- Current default-variant measurement after the host-boundary review fixes,
  with fresh Rust payloads and the current Swift launcher where applicable
  (temporary VFS overlay for local CLT duplicate `SwiftBridging`):
  - Full (`tui,web,app,container,session-tasks-internal`): signed payload
    4,524,208 B SHA-256
    `bea9890714242be58c73995ffb05f04722f917fdb4a140bf85104e8334988e5b`;
    the packager reported a 1,476,410 B repacked candidate and rejected it at
    the strict 1,474,560 B gate (1,850 B over), so no candidate DMG/digest was
    retained. Task 26G records this integrated 26I overage and defers size
    recovery to 26L; at least 1,851 B must be recovered before the final Full
    gate can pass while retaining Container.
  - Core/Server-minimal (`container,session-tasks-internal`): signed payload
    3,273,792 B SHA-256
    `dbe8e68c7ce2eb95b38e203903ff30f9d36de254d6c9a1edb692b8404a3c989b`;
    signed DMG 1,076,454 B SHA-256
    `949ef031886efb1ce39371170bf9e6db598dbf82e2af3ecab3a017339e6aab0e`;
    398,106 B below the strict limit. The packaged launcher is a C trampoline
    linked only to `libSystem` (no AppKit/WebKit); strict codesign and
    hdiutil verification passed, along with bare usage, explicit `tui`
    refusal, `/health` 200, and Web `503` checks.
  - Measurement-only Full no-Container experiment
    (`tui,web,app,session-tasks-internal`): signed payload 4,375,936 B
    SHA-256 `aae4118cb8e4a2c25af690ae122edf63759ea5f2053f58518170672eca699c22`;
    signed DMG 1,426,030 B SHA-256
    `c72d031a96777adb0ecfc48f36cde5269123fb7fc764c203b83d4b99b2032fd2`;
    48,530 B below the strict limit. `scripts/check-macos-dmg.sh` passed.
    Omitting Container is not replacement evidence, is not a default variant,
    and does not satisfy the 26G retention requirement.
  - This does not settle 26L or 26M.
- The final read-only security review confirmed the response-review-before-
  retry fix (`7bbc6aed`) and reported no remaining blocker in the reviewed
  changes. `cargo clippy --all-targets -- -D warnings` passes for the affected
  core crates after the final test-only cleanup.
- Host composition is wired through trusted server installation APIs:
  `Server::set_runtime_composer` (context source/decision provider/hooks),
  `Server::set_host_tools` (external trusted ToolPort/backend with explicit
  access classification, enabled-tools requirement and bounded backend label)
  and `Server::set_host_provider` (trusted ProviderPort with explicit model-ID
  allowlist, reserved-ID rejection and config collision checks in both
  orders). Installed host providers/tools require bearer authentication;
  creation, restore, submit and side questions reject model/config conflicts.
  Ordinary config, workspace, Plugin v2 and MCP cannot call them;
  `ConnectionGrant` remains the process-local transport-owner boundary
  documented at
  `docs/contracts/08-peer-negotiation.md#host-composition-and-transport-boundaries-26f26i`.
  A host-owned synchronous transport can bridge
  `ConnectionGrant::transport_token()` into the existing scoped HTTP header
  contract, and dropping the owner revokes it. Side questions recheck live
  runtime authority before dispatch/delivery, refuse composer-installed model
  gates and reject extension-owned sessions.
- Feature-gated surface variants are implemented in `nxa-cli` (`tui`, `web`,
  `app`; `app` implies `web`), with `nxa-server/web` gating Web assets and
  explicit `503` UI responses when disabled. The packaging script supports
  `--variant full|core-minimal` and records the selected feature set.
- Task 26J–26M and `0.7.0` release work have not started.
