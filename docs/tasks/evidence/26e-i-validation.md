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
| Signed DMG mounted checks (Full variant) | `scripts/check-macos-dmg.sh` passed | `full-variant-final-check.log` |
| Core/Server-minimal runtime checks | bare usage, `tui` refusal, `/health` and Web `503` passed | `minimal-tui.log`, `minimal-server-health.out` |
| Default Full feature surface tests | `nxa-server` lib 136, behavior 204, `nxa-cli` behavior 11 passed | `variant-surface-tests.log` |
| Full / core-minimal compile checks | `cargo check -p nxa-cli` and minimal features both passed | `full-check.log`, `minimal-check-2.log` |
| Host installation API regression | `host_composer_provider_and_tools_are_trusted_server_installation_points` passed | `host-api-test-release.log` |
| ConnectionGrant transport token regression | `connection_owner_is_not_a_bearer_and_disconnect_withdraws_pending_work` passed | `connection-transport-token-release.log` |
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
- Current two-variant measurement under the temporary no-Container default
  (`dist/26variants-host.1798728137`), with fresh Rust payload and Swift
  launcher (temporary VFS overlay for local CLT duplicate `SwiftBridging`):
  - Full (`tui,web,app,session-tasks-internal`): signed payload 4,359,488 B
    SHA-256 `d47369bb962562a8340e1578194fe5aaba18267bc75e294650d4552551a6dce3`;
    signed DMG 1,424,290 B SHA-256
    `2c9f140dea8371fe96fa40fc39b40fde2b5d31c7fe326d10439ca78215e0828f`;
    50,270 B below the strict limit and 4,290 B above the planning target.
  - Core/Server-minimal (`session-tasks-internal`): signed payload 3,092,656 B
    SHA-256 `4d550376d97d4d99fcc4d4a4604e807b644411065f253cc5b654b8d015b47774`;
    signed DMG 1,023,530 B SHA-256
    `15c8704e171b8b67db9cb284000053f8e92e9ff384ebce36cb340db7331164d2`;
    451,030 B below the strict limit. The packaged launcher is a C trampoline
    linked only to `libSystem` (no AppKit/WebKit); strict codesign and
    hdiutil verification passed, along with bare usage, explicit `tui`
    refusal, `/health`, and Web `503` checks.
  - `scripts/check-macos-dmg.sh` passed for Full.
  - This does not settle 26L or 26M.
- The final read-only security review confirmed the response-review-before-
  retry fix (`7bbc6aed`) and reported no remaining blocker in the reviewed
  changes. `cargo clippy --all-targets -- -D warnings` passes for the affected
  core crates after the final test-only cleanup.
- Host composition is now wired through trusted server installation APIs:
  `Server::set_runtime_composer` (context source/decision provider/hooks),
  `Server::set_host_tools` (external trusted ToolPort/backend with explicit
  access classification) and `Server::set_host_provider` (trusted ProviderPort
  with reserved-ID/config-collision checks). Ordinary config, workspace,
  Plugin v2 and MCP cannot call them; `ConnectionGrant` remains the
  process-local transport-owner boundary documented at
  `docs/contracts/08-peer-negotiation.md#host-composition-and-transport-boundaries-26f26i`.
  A host-owned synchronous transport can bridge
  `ConnectionGrant::transport_token()` into the existing scoped HTTP header
  contract, and dropping the owner revokes it. The server host API compiles
  with `--all-targets` in both default and feature-gated builds; the host API
  and transport-token regressions passed in release test binaries.
- Feature-gated surface variants are implemented in `nxa-cli` (`tui`, `web`,
  `app`; `app` implies `web`), with `nxa-server/web` gating Web assets and
  explicit `503` UI responses when disabled. The packaging script supports
  `--variant full|core-minimal` and records the selected feature set.
- Task 26J–26M and `0.7.0` release work have not started.
