# Task 26M — capability matrix, compatibility fixtures and freeze handoff

**Status:** Durable freeze reference for the `0.7` beta release (currently GitHub Latest) under the
[Task 26 operator matrix](../26-final-core-boundary-and-freeze.md). It records the
capability boundaries, fixture evidence, ownership, migration notes, feature-variant
metadata, Container omission/restoration, C3 disposition, Windows parity boundary and
handoff. Final tag, archive/payload digests, sizes, acceptance, review and publish
verification are recorded in [26m-release.md](26m-release.md). No stable `0.7.0`
release is planned in Task 26.

## 1. Capability matrix

| Capability / boundary | Status | Authority and transport / activation | Clients and supported behavior | Owner and evidence |
| --- | --- | --- | --- | --- |
| Private stdio v1 | **Shipped** | Trusted client spawns `nxa-headless --stdio` or multicall `nxa headless --stdio` over private stdin/stdout pipes; pipes are lifecycle, not authority. Runtime owns policy, approvals, credentials and persistence. v1 handshake (`hello`/`ready`), 1,048,576-byte LF-JSON frames, per-run ordering, no durable replay; EOF cancels active work and close rejects an active run. | Paired TUI (`--backend stdio`), Goal host and trusted private child clients. Revision-1 capabilities: `sessions`, `submit`, `submit-model`, `submit-read-only`, `helpers`, `helpers-late-model-v1`, `skills`, `skills-catalog`, `project-complete`, `cancel`, `approvals`, `snapshot`, `config`, `diagnostics`, `execution-report-v1`, `history`, `steer-v1`, and macOS/Linux `task-views-v1` (`session-tasks-internal` only). | `nxa-headless` ([`stdio.rs`](../../../crates/nxa-headless/src/stdio.rs)), `nxa-wire`; [Contract 06](../../contracts/06-stdio-protocol.md), [26A audit](26a-consumers.md), [26L regression](26l-regression.md). |
| Legacy operator HTTP/SSE | **Shipped** | Loopback Server with operator bearer from `--auth-token-env`/configuration; not an extension grant. Runs, approvals/cancel, queue/steer/inbox, snapshot, SSE (one reader/session, bounded buffer, snapshot recovery), `/btw`, skills/plugins/config/projects and Unix task views. | Web, desktop Server, independent HTTP/SSE clients. `independent-client` scenario proves start, inspect, operator approval, steer deduplication and cancel without integrated UI. | `nxa-server` ([`server.rs`](../../../crates/nxa-server/src/server.rs), [`cli.rs`](../../../crates/nxa-server/src/cli.rs)); [Contract 07](../../contracts/07-extension-control.md), [26A](26a-consumers.md), [26K](26k-external-acceptance.md). |
| Peer-v2 negotiation and transport | **Experimental / test path** (Unix only) | Explicit operator activation only; default is no peer. Wire revision 2, candidate 3: 32 required and 32 optional IDs per binding, `required ⊆ granted ⊆ supported ⊆ required ∪ optional`, refusal codes `invalid-hello`, `unsupported-revision`, `unsupported-capability`, `not-granted`, `unavailable`; no downgrade or automatic fallback. Profiles: `headless --peer-stdio` (`transport.check.v1` only, no runtime authority); `headless --peer-history ...` (`history.revision.v1` one-shot revision-6 read only); dedicated Unix `server --peer-runtime JSON` with 1–5 single-role bindings and separate role executables. Controller IDs: `session.create/list/inspect/history/restore/close.v1`, `run.submit/cancel/snapshot/observe/lifecycle.v1`, `queue.add.v1`, `run.steer.v1`, `receipt.read.v1`, `history.rewind.v1`. Callback IDs: `profile.constraints.v1`, `context.read/contribute.v1`, `skill.contribute.v1`, `review.result.v1`, `approval.decision.v1`, `tool.invoke.v1`, `backend.execute.v1`, `provider.stream.v1`, `checkpoint.capture/restore.v1`. Dedicated server disables `/extensions/v1/`; operator revocation is `POST /peer/operator/revoke`. | Reference host and deterministic test clients only; no production host, package manager, registry or default activation. No operator bearer, human approval pipe or grant issuance on the private peer channel. | `nxa-server` peer subsystem ([`peer.rs`](../../../crates/nxa-server/src/server/peer.rs), [`transport.rs`](../../../crates/nxa-server/src/server/peer/transport.rs)), `nxa-headless` ([`peer.rs`](../../../crates/nxa-headless/src/peer.rs)), `nxa-extensions`; [Contract 08](../../contracts/08-peer-negotiation.md), [peer-v2 schema](../../../extensions/protocol/peer-v2.schema.json), [26J](26j-default-candidate.md)/[26K](26k-external-acceptance.md)/[26L](26l-candidate.md). Task 27 owns production host behavior. |
| Scoped extension control | **Experimental** | Host-installed opt-in profile of Contract 07 draft 1: `Server::set_extension_control`, experimental `/extensions/v1/*` routes, grants bound to installation/connection/project/session/epoch, operation IDs/digests/receipts and revocation. No CLI or configuration flag installs the adapter; tokens are process-local; trusted embedder APIs (`set_runtime_composer`, `set_host_tools`, `set_host_provider`, `ConnectionGrant`) are not reachable from configuration, Plugin v2, MCP or peer frames. Scoped sessions are refused under Unrestricted. | Scoped controller, profile/context/Skill/review, approval, tool/backend and provider roles exercised only through an explicit trusted host or the dedicated peer runtime; Rust/Python/TypeScript SDKs implement the v1 client subset. Not a stable third-party API. | `nxa-extensions` ([`control.rs`](../../../crates/nxa-extensions/src/control.rs)), `nxa-server` ([`extension.rs`](../../../crates/nxa-server/src/server/extension.rs)); [Contract 07](../../contracts/07-extension-control.md), [26A](26a-consumers.md), [26E–I validation](26e-i-validation.md), [26J](26j-default-candidate.md). |
| Container execution | **Deferred distribution** | `container` remains an explicit compile-time feature and explicit build (`container-companion` for companion); omitted from default `0.7` packages. Unix TUI/Web/Server/Headless only, Docker default context with cached digest images; companion protocol revision 1 (`container.lifecycle-v1`) and worker v2 through `NXA_CONTAINER_BACKEND`; no local fallback; Windows, Strict mode and Helpers/tasks ineligible. Default builds refuse `--execution container` explicitly. | No supported first-party Container distribution in the `0.7` beta; source, tests, companion and explicit feature builds remain integrated for Task 29. | `nxa-container` ([`lib.rs`](../../../crates/nxa-container/src/lib.rs)), `extensions/apps/container`, surface feature wiring; [Contract 06](../../contracts/06-stdio-protocol.md), [26 Final](../26-final-core-boundary-and-freeze.md), [29A baseline](29a-baseline.md), [26J](26j-default-candidate.md), [26L](26l-candidate.md). |
| Windows `windows-beta` | **Shipped with frozen beta limits** | Windows x64 Full portable ZIP uses default `tui,web,app` plus `windows-beta`; Windows minimal uses `session-tasks-internal`. Managed configuration and private revision-6 checkout store; strict launcher with Read only and desktop `Auto in project` MXC modes. Explicitly refuses Development and Unrestricted local modes and Unix peer/headless-peer entry points; Container, task views, Skills, Helpers, plugins and `host_patch` remain unavailable in this Beta slice. | Windows Full desktop/console and minimal CLI only. Interactive desktop, WebView2, tray and real MXC component acceptance remain unverified for 26M and are 26WB work. | `nxa-windows`, `nxa-config` (`windows_store`), `nxa-tools` Windows tools, `packaging/windows`; [26M prerequisites](26m-prerequisites.md), [26L Windows](26l-windows.md), [26W](../26w-windows-platform-parity.md), [packaging README](../../../packaging/windows/README.md), [0.7 beta release notes](../../releases/v0.7.0-beta.0.md). |
| Standalone surfaces and feature variants | **Shipped as fixed compile-time variants** | `nxa-cli` surface features: base CLI, `headless --stdio` and Server API unconditional; optional additive `tui`, `web`, `app` (`app` implies `web`). Capability features `session-tasks-internal` and `container` stay orthogonal. No runtime package selection or feature negotiation. Disabled TUI exits 2 (`nxa tui: unavailable in this build`); bare interactive `nxa` prints usage; disabled Web leaves API only with explicit unavailable response (503); every App build includes Web. | Variants: minimal, server+web+tui, Full; Windows minimal and Full; unchanged i686 WebVM. Each variant has its own fixed feature set and published digest. | `nxa-cli` ([`Cargo.toml`](../../../crates/nxa-cli/Cargo.toml), [`main.rs`](../../../crates/nxa-cli/src/main.rs)), `nxa-tui`, `nxa-server`, `nxa-headless`; packaging scripts below, [26K R12](26k-external-acceptance.md), [26L](26l-candidate.md), [26M prerequisites](26m-prerequisites.md). |
| Local permission modes | **Shipped (macOS/Linux); refused on Windows Beta** | Operator-only startup selection: `--permission-mode strict|development|unrestricted` or `defaults.tools.permission_mode` / `profiles.<tui|server>.tools.permission_mode`; legacy `--strict-tools` and `launch.strict_tools` retain legacy resolution and conflict checks. Strict and Development are sandbox-enforced and fail closed without isolation; Unrestricted is explicit operator selection without sandbox dependencies, intended for environments where an external VM supplies isolation. No mode silently falls back to Unrestricted. Effective backend/mode is reported in `ready.execution` (`execution-report-v1`) and session creation/inspection/snapshot. | All Unix clients report the effective mode; CLI/Server include `execution` in `--print-effective-config`; TUI/Headless use in-process value or `ready.execution`; Web/desktop and independent clients use the negotiated/operator session report and treat absent reports as unknown. | `nxa-runtime` ([`policy.rs`](../../../crates/nxa-runtime/src/policy.rs)), `nxa-tools` executors, `nxa-bootstrap` ([`session.rs`](../../../crates/nxa-bootstrap/src/session.rs)); [Contract 08](../../contracts/08-peer-negotiation.md), [security design](../../design/06-security.md), [26L regression](26l-regression.md), [26L Linux](26l-linux.md), [26L Windows](26l-windows.md). |
| Approval, profile and Skill decisions | **Shipped standalone defaults; external providers experimental** | Approval policy is operator-selected: Manual (trusted operator surface) and Deny; decisions bind run/call/tool revision/arguments/scope/deadline and consume once. External decision provider is separately designated via `approval.decision.v1`; timeout, malformed reply, disconnect or revocation denies without human fallback. Agent profile defaults are Normal and ReadOnly with between-run switching, frozen run constraints and child lifecycle; external profiles use `profile.constraints.v1` to narrow tools/delegation and select an allowed model. Skills: basic local loading with bounded instruction inclusion; external contribution is attributed through `skill.contribute.v1`. Ordinary hooks cannot act as delegated decisions or acquire instruction authority. | TUI/Web/Server/Headless/stdio clients use built-in profiles and operator approvals; reference host proves external profile, external decision and Skill contribution; no LLM reviewer, profile catalog or production orchestrator is shipped. | `nxa-runtime`, `nxa-bootstrap` ([`delegation.rs`](../../../crates/nxa-bootstrap/src/delegation.rs)), `nxa-tools` ([`skills.rs`](../../../crates/nxa-tools/src/skills.rs)), `nxa-extensions`; [Task 26](../26-final-core-boundary-and-freeze.md), [Contract 08](../../contracts/08-peer-negotiation.md), [26J matrix](26j-external-matrix.md), [26K R3–R6](26k-external-acceptance.md). Production expansion is Tools/Tasks 27/34, not 26M. |

## 2. Compatibility fixtures and evidence

Fixture, schema and offline checks prove contract shape, refusal rules and deterministic
behavior; they are not runtime acceptance. Runtime acceptance is the digest-pinned
matrix in [26J default candidate](26j-default-candidate.md), [26K](26k-external-acceptance.md),
[26L candidate](26l-candidate.md)/[26L regression](26l-regression.md)/[26L Linux](26l-linux.md)/[26L Windows](26l-windows.md),
and the final acceptance and publication checks in [26m-release.md](26m-release.md).

| Fixture / schema / script | What it proves | Evidence and revision |
| --- | --- | --- |
| [`peer-v2.schema.json`](../../../extensions/protocol/peer-v2.schema.json), [`fixtures/peer-v2.json`](../../../extensions/protocol/fixtures/peer-v2.json), [`scripts/check-peer-contract.py`](../../../scripts/check-peer-contract.py) | Closed bootstrap (`Hello`, `Ready`, `Refused`) and runtime/check/history frames; positive and negative schema values; version negotiation, refusal mapping (`invalid-hello`, `unsupported-revision`, `unsupported-capability`, `not-granted`), required/optional/ready containment and execution/profile/decision/receipt values. Offline, no runtime authority. | Peer v2 wire revision 2 candidate 3; contract check recorded as PASS (76 cases, 5 negotiation, 9 ready checks) at [26J](26j-default-candidate.md) and [26L](26l-candidate.md); also run on Windows in [26M prerequisites](26m-prerequisites.md). |
| [`v1.schema.json`](../../../extensions/protocol/v1.schema.json), [`fixtures/v1-conformance.json`](../../../extensions/protocol/fixtures/v1-conformance.json), [`fixtures/independent-v1.json`](../../../extensions/protocol/fixtures/independent-v1.json), [`nxa-wire` fixtures](../../../crates/nxa-wire/tests/fixtures/agent-error.json) | Extension v1 shared schema, discovery/read-only limits, create/run/receipt/error conformance, legacy v1 compatibility and the `independent-v1` observation projection; wire goldens pin revision-1 pipe encoding/round-trip. Kept parallel with v2; no v1 retirement. | [Contract 07](../../contracts/07-extension-control.md), [Contract 08](../../contracts/08-peer-negotiation.md), SDK conformance tests in `extensions/sdk/{rust,python,typescript}`; `nxa-extensions` observation tests and `nxa-wire` fixtures. |
| [`extensions/reference-host/`](../../../extensions/reference-host/README.md) ([`reference_host.py`](../../../extensions/reference-host/reference_host.py), [`fixtures/`](../../../extensions/reference-host/fixtures/limits.json), [`host.py`](../../../extensions/reference-host/host.py), [`launcher.py`](../../../extensions/reference-host/launcher.py), [`tests/test_reference_host.py`](../../../extensions/reference-host/tests/test_reference_host.py)) | Deterministic out-of-process peer and trusted test driver with no private crate access or registry. `host.py` scenarios cover `limits`, `runtime`, `memory-rag`, `auto-review`, `approval-allow-deny`, `tools`, `dynamic-tool`, `provider-execution`, `unrestricted-env`, `tracked-allow/deny/bad-ack`, `bundled-host`, `no-peer`, `external-profile`, `built-in-parity`, `supervisor`, `multi-agent`, `plugin-v2`, `independent-client`, approval faults/revocation, `composition-revoked` and `transfer`; `launcher.py` proves explicit trusted-bundle-only discovery and standalone Core startup without a host. | 19 reference-host unit tests; 25 scenarios at pinned candidate `3a54137b` ([26J](26j-default-candidate.md), [26K](26k-external-acceptance.md)); 26 scenarios at `64a35c3f` ([26L](26l-candidate.md), [26L Linux](26l-linux.md)); `unrestricted-env` fixture added in [26L Cycle 1](26l-cycle1.md); Transfer/Linux harness updated in [26L Linux](26l-linux.md). Test-only host, not Task 27. |
| [`scripts/check-peer.py`](../../../scripts/check-peer.py) | Packaged Unix multicall peer check: `headless --peer-stdio` transport isolation (no embedded business values on check frames), negotiation, concurrent callbacks, cancellation, mismatched/stale frames and the 3 s callback deadline on a partial frame; no extra arguments in practice. No digest flag; bound by binary path. | PASS in [26J](26j-default-candidate.md), [26K](26k-external-acceptance.md), [26L](26l-candidate.md), [26L Linux](26l-linux.md). |
| [`scripts/check-peer-history.py`](../../../scripts/check-peer-history.py) | 16 saved-revision cases against disposable revision-6 index fixtures: check-only/wrong capability isolation, wrong project/generation, retarget, continue/deny/cancel, stale revision, replaced/remapped binding, replay, wrong ID, malformed result, disconnect and partial-frame timeout; verifies the expected payload SHA-256 before every launch. | PASS on Full and minimal in [26J](26j-default-candidate.md)/[26K](26k-external-acceptance.md) and [26L](26l-candidate.md)/[26L Linux](26l-linux.md). |
| [`extensions/reference-host/variants.py`](../../../extensions/reference-host/variants.py) | Minimal, optional server+web+tui and Full payload digests/sizes differ; CLI help/version; headless peer handshake; loopback `/health`; unauthenticated 401/authenticated `/sessions` 200; minimal explicit TUI refusal and Web 503; Full/terminal TUI and embedded Web; `app = ["web"]` feature manifest check. Does not probe desktop App/Finder launch or interactive Web UI. | PASS in [26J](26j-default-candidate.md), [26K R12](26k-external-acceptance.md), [26L](26l-candidate.md); `--server-web-tui` added and verified in [26M prerequisites](26m-prerequisites.md). |
| [`scripts/check-release-cli.py`](../../../scripts/check-release-cli.py) | Installed binary has no simulation markers; rejects `--tools fake` and legacy `server_tools: fake` with migration guidance; rejects release `--scripted-provider` and removed scripted runner; Server config validation, one-shot entry, stdio Headless `ready`, TUI dispatch or minimal disabled-TUI refusal. | PASS on final macOS/Linux/Windows packages in [26m-release.md](26m-release.md), and in [26M prerequisites](26m-prerequisites.md), [26L Linux](26l-linux.md)/[26L Windows](26l-windows.md), and historical [26K](26k-external-acceptance.md). |
| [`scripts/check-unix-sessions.py`](../../../scripts/check-unix-sessions.py), [`scripts/check-windows-sessions.py`](../../../scripts/check-windows-sessions.py) | Installed revision-6 maintenance: listing, inspection, deletion preview/stale token, refusal of legacy/mixed layouts without mutation, untouched obsolete `.migration.lock`, shared lock/index/per-session coordination (Unix), TUI source-policy refusal and restart continuation (Windows). | PASS in [26L Linux](26l-linux.md), [26L Windows](26l-windows.md), [26M prerequisites](26m-prerequisites.md); contract [04](../../contracts/04-session-store.md). |
| [`scripts/check-terminal-package.py`](../../../scripts/check-terminal-package.py), [`scripts/test-release.py`](../../../scripts/test-release.py), [`scripts/check-linux-unrestricted.py`](../../../scripts/check-linux-unrestricted.py), [`scripts/check-development-env.py`](../../../scripts/check-development-env.py) | Archive sidecar/manifest/allowed files/modes/hashes/host platform, extraction, executable permissions, macOS strict signature and minimal/server-web-tui variant checks; offline packaging/installer/dispatch regressions (no Cargo build); Linux Unrestricted no-bwrap file/network/cleanup/bearer-absence checks; Development sandbox environment-marker isolation. `test-release.py` imports Unix-only `pty`/`termios` and is not part of the Windows release job. | [26M prerequisites](26m-prerequisites.md) records 44 packaging tests and terminal/Linux checks; [26L](26l-candidate.md)/[26L Linux](26l-linux.md) record development-env jobs; [26L Windows](26l-windows.md) records native Cargo checks including the tested `dd1364d1` revision. |

Compatibility rules and current evidence:

- **stdio v1:** preserved on its existing path; v2 hello is never sent to a v1 child and no v1 rule is reinterpreted ([Contract 08](../../contracts/08-peer-negotiation.md)). Unknown operations reject explicitly; missing capabilities keep old behavior; `--peer-stdio` and `--peer-history` negotiate only their own single operation and never grant runtime operations. The stdio test suites and release `ready` smoke cover the legacy handshake.
- **Revision-6 stores:** revision 6 is the only supported format on macOS, Linux and native Windows x64 MSVC. Revision-2–5, old Windows snapshot layouts, `.migration.json`-marked, mixed and unknown layouts are refused without creating, modifying or deleting entries; `history.import` returns `migration-required`; no converter importer or downgrade exists ([Contract 04](../../contracts/04-session-store.md), [v0.6.1-beta notes](../../releases/v0.6.1-beta.md)).
- **Configuration and plugin grants:** existing revision-6 sessions, configuration and Plugin v2 grants remain compatible from v0.6.0-beta/v0.6.1-beta; `plugin-v2` runtime proof covers disabled import, enable, strict-approved invocation, disable while pending prevents dispatch, removal denies old/new sessions and new sessions stop advertising. Old-session advertisement after removal is not asserted absent; dispatch denial is the guarantee.
- **Legacy and migration refusal:** `--tools fake`, `server_tools: fake`, removed simulated modes, old desktop snapshot directories and unsupported session layouts fail explicitly with guidance; operators back up and reset manually. No silent conversion or partial acceptance.
- **Peer version negotiation and refusal:** the engine chooses only a common revision and never downgrades; unknown required IDs and unsupported/unauthorized required capabilities refuse the whole binding; a second handshake or work before readiness is rejected. Server/headless refusal tests, contract negotiation cases and `peer-v2.json` negative cases cover this.

## 3. Ownership

| Contract / component | Owning crate, package or task | Source and evidence |
| --- | --- | --- |
| Core types, commands, ports and schema limits | `nxa-core` | [`crates/nxa-core/src/lib.rs`](../../../crates/nxa-core/src/lib.rs); [Contract 07](../../contracts/07-extension-control.md) naming `nxa-core::commands`. |
| Runtime execution, admission, approvals, permission enforcement, model/tool loop | `nxa-runtime`; session assembly and delegation in `nxa-bootstrap`; validation in `nxa-validation`; shared filesystem boundaries in `nxa-permissions` | [`runtime.rs`](../../../crates/nxa-runtime/src/runtime.rs), [`policy.rs`](../../../crates/nxa-runtime/src/policy.rs), [`session.rs`](../../../crates/nxa-bootstrap/src/session.rs), [`delegation.rs`](../../../crates/nxa-bootstrap/src/delegation.rs); [26A](26a-consumers.md), [security design](../../design/06-security.md). |
| Local tool adapters, sandbox/native execution, plugins, Skills, checkpoints/tasks | `nxa-tools` with `nxa-permissions` | [`exec.rs`](../../../crates/nxa-tools/src/exec.rs), [`native.rs`](../../../crates/nxa-tools/src/exec/native.rs), [`plugins.rs`](../../../crates/nxa-tools/src/plugins.rs), [`skills.rs`](../../../crates/nxa-tools/src/skills.rs); [26A](26a-consumers.md), [29A](29a-baseline.md). |
| Revision-6 session store, recovery and rewind | `nxa-core` port + `nxa-session` format/validation; Windows store uses `nxa-session`, `nxa-windows` primitives and `nxa-config::windows_store` | [`nxa-session/src/append.rs`](../../../crates/nxa-session/src/append.rs), [`rewind.rs`](../../../crates/nxa-session/src/rewind.rs), [`windows_store.rs`](../../../crates/nxa-config/src/windows_store.rs), [`nxa-windows/src/lib.rs`](../../../crates/nxa-windows/src/lib.rs); [Contract 04](../../contracts/04-session-store.md). |
| CLI, TUI, Web, desktop App, Server and Headless surfaces | `nxa-cli` (feature selection/multicall), `nxa-tui`, `nxa-server`, `nxa-headless`; native launchers in `packaging/macos/NXA` and `packaging/windows` | [`nxa-cli/Cargo.toml`](../../../crates/nxa-cli/Cargo.toml), [`main.rs`](../../../crates/nxa-cli/src/main.rs), [`main.swift`](../../../packaging/macos/NXA/main.swift), `packaging/windows`; [Task 26](../26-final-core-boundary-and-freeze.md), [testing](../../testing.md). |
| Extension SDKs and protocol | `extensions/protocol/` (schemas/fixtures); `extensions/sdk/{rust,python,typescript}` (separate Rust SDK workspace); scoped control types and observation in `nxa-extensions`; v1 pipe encoding in `nxa-wire` | [`extensions/README.md`](../../../extensions/README.md), [`control.rs`](../../../crates/nxa-extensions/src/control.rs), [`envelope.rs`](../../../crates/nxa-wire/src/envelope.rs); [Contracts 06/07/08](../../contracts/08-peer-negotiation.md). |
| Peer v2 negotiation, dedicated peer profiles, scoped HTTP | `nxa-server` peer subsystem and extension routes; `nxa-headless` peer profiles; `nxa-extensions` connection/control adapter | [`nxa-server/src/server/peer.rs`](../../../crates/nxa-server/src/server/peer.rs), [`extension.rs`](../../../crates/nxa-server/src/server/extension.rs), [`nxa-headless/src/peer.rs`](../../../crates/nxa-headless/src/peer.rs); [Contract 08](../../contracts/08-peer-negotiation.md). |
| Reference host and deterministic test clients | `extensions/reference-host/` (Task 26 test artifact only) | [reference-host README](../../../extensions/reference-host/README.md); Task 27 owns the production host. |
| Container | `nxa-container` and `extensions/apps/container`; feature wiring in `nxa-cli`/`nxa-server`/`nxa-headless`/`nxa-tui` | [`nxa-container/src/lib.rs`](../../../crates/nxa-container/src/lib.rs), [Container README](../../../extensions/apps/container/README.md), [29A](29a-baseline.md); restoration owned by Task 29. |
| Windows platform mechanics and Beta package | `nxa-windows`; `nxa-config` Windows store; `nxa-tools` Windows tools; `packaging/windows` desktop/portable packages | [`nxa-windows/src/lib.rs`](../../../crates/nxa-windows/src/lib.rs), [`build.py`](../../../packaging/windows/build.py), [`package.py`](../../../packaging/windows/package.py); [26W](../26w-windows-platform-parity.md), [Task 16](../16-windows-native-port.md). |
| Production host, first-party restoration, Windows parity | Task 27 (host), Task 28 (SDKs/profiles), Task 29 (restoration), Task 26W stages with Task 16 for stable Windows qualification | [Task 27](../27-external-extension-host-and-ecosystem.md), [Task 29](../29-external-feature-parity.md), [Task 26W](../26w-windows-platform-parity.md). |

## 4. Migration notes

Release notes for this beta: [nxa v0.7.0-beta.0](../../releases/v0.7.0-beta.0.md).

- **From v0.6.1-beta on macOS/Linux:** existing revision-6 sessions, configuration and plugin grants remain compatible; no migration is required for supported data ([v0.6.1-beta notes](../../releases/v0.6.1-beta.md)). The `0.7` beta default packages omit Container: a workflow that invokes `--execution container` needs an explicit feature build or waits for Task 29 restoration. All other 29B baseline candidates remain integrated and retained ([29A](29a-baseline.md)).
- **From v0.6.0-beta on macOS/Linux:** existing revision-6 sessions, configuration and plugin grants remain compatible, and the v0.6.1 clean-cut rules still apply. Old, mixed or `.migration.json`-marked stores are refused without changes; the standalone snapshot migration scripts are removed; a leftover old desktop snapshot directory blocks startup until backed up and removed. Close all clients, back up the store and marker, then reset manually ([Contract 04](../../contracts/04-session-store.md), [v0.6.1-beta notes](../../releases/v0.6.1-beta.md)).
- **From v0.6.1-beta on Windows:** the private revision-6 checkout store under the current user's Local AppData is unchanged; managed configuration and revision-6 history remain the supported format. Old, mixed or unsupported Windows snapshot/legacy layouts are refused without modification; arbitrary store paths remain rejected. Close clients, back up and reset manually.
- **From v0.6.0-beta on Windows:** v0.6.0-beta used the snapshot format, which revision 6 neither reads, imports nor converts. Backup old snapshot history and reset that location before saving new sessions; the same clean-cut refusal applies ([v0.6.1-beta notes](../../releases/v0.6.1-beta.md)).
- **Refused stores and downgrades:** close all clients, [back up the store and reset it](../../contracts/04-session-store.md#clean-cut-reset-downgrade-and-deletion) manually. There is no converter, importer or compatibility reader; `history.import` is rejected with `migration-required`; obsolete `.migration.lock` files are left untouched; downgrading can strand or corrupt revision-6 history. Deletion is logical removal, not secure erasure.
- **Removed simulated modes:** Fake Tools, Demo Script, simulated providers and canned responses are already absent from production packages since v0.6.1-beta. Standalone Server defaults to tool-free `none`; replace legacy `fake` settings with `none` (`--tools fake` and `server_tools: fake` are rejected with guidance). Free (Auto) remains consent-gated. No `0.7` tombstone removes an additional source feature: Container is omitted from default packaging only, with source and explicit feature builds retained.
- **What a `0.7` beta user must do:** choose the package variant matching needed surfaces (minimal omits TUI/Web/App; server+web+tui omits the desktop App; Full includes all and is the canonical Task 29 core reuse artifact); use the published acquisition path (Homebrew/tar.gz/DMG/Windows ZIP), expect ad-hoc-signed beta macOS artifacts, not Developer ID/notarized stable artifacts; on Windows expect the frozen `windows-beta` limits and separately supplied WebView2/MXC prerequisites; restore never replays tools, resumes a killed run or restores approvals/grants.

## 5. Feature-variant distribution metadata

Exact compile-time feature sets and surface behavior (source: [`scripts/package-release.py`](../../../scripts/package-release.py), [`scripts/package-macos-dmg.sh`](../../../scripts/package-macos-dmg.sh), [`packaging/windows/build.py`](../../../packaging/windows/build.py), [testing](../../testing.md), [Task 26](../26-final-core-boundary-and-freeze.md)):

| Variant / package | Platform and format | Compile-time features | Surface behavior and signing |
| --- | --- | --- | --- |
| Core/Server minimal | macOS arm64 `.tar.gz` + Homebrew `nxa-runtime`; Linux x86_64 `.tar.gz`; Windows x64 `.tar.gz` | `--no-default-features --features session-tasks-internal` | CLI, `headless --stdio`, Server API. TUI/Web/App disabled: `nxa tui` exits 2 with explicit refusal; Server serves API and returns 503 for `/` with startup `web client unavailable in this build`; bare interactive `nxa` prints usage. macOS archive payload ad-hoc signed via `NXA_CODESIGN_IDENTITY`; Linux unsigned; Windows portable archive unsigned (package signing is separate release work). |
| server+web+tui | macOS arm64 `.tar.gz` + Homebrew `nxa`; Linux x86_64 `.tar.gz` | `--no-default-features --features tui,web,session-tasks-internal` | CLI, `headless --stdio`, Server API, TUI and embedded Web (esbuild 0.28.2 minified assets, fixed CSP/sanitization, no arbitrary host-path reads); desktop App disabled. macOS payload ad-hoc signed; Linux unsigned. |
| Full | macOS arm64 DMG with Swift AppKit/WebKit launcher; Windows x64 Full desktop/portable ZIP | macOS: default `tui,web,app` plus explicit `session-tasks-internal` (`--features tui,web,app,session-tasks-internal`; no `--no-default-features`). Windows Full uses default `tui,web,app` plus `--features windows-beta` (no `--no-default-features`; the Windows manifest records `cli_features: ["windows-beta"]` alongside the default build). | macOS Full is the contract-complete desktop distribution and single multicall binary; `app = ["web"]` is mandatory, so no App-only variant exists. Windows Full keeps the `windows-beta` additions and `windows-cli` package layout with desktop launcher/MXC limits. macOS DMG ad-hoc signed (`codesign --verify --strict`, 16 KiB pages); final signatures/notarization status belongs to [26m-release.md](26m-release.md). |
| i686 WebVM | unchanged | Existing WebVM build | No Task 26 variant change; remains the existing i686 package. |

- **Full DMG build settings:** the macOS Full payload is built by `scripts/package-macos-dmg.sh` via `cargo rustc --profile release-package` with default features plus explicit `session-tasks-internal` (effective `tui,web,app,session-tasks-internal`; no `--no-default-features`), `CARGO_PROFILE_RELEASE_PACKAGE_OPT_LEVEL=z`, target macOS 13 and size-oriented LLVM flags (no machine outliner, compact non-canonical unwind, no misched, basic regalloc, ext-tsp, inline threshold 5); this explains its smaller payload relative to server-web+tui.
- **Size gate:** only the macOS arm64 Full DMG is subject to the strict `< 1,474,560` byte gate. Minimal and server+web+tui packages are measured and reported separately but are not gated. Each variant records its own sizes, archive digest and enclosed payload digest; Full also records its signed `Contents/Resources/nxa` payload digest separately from the DMG digest so [Task 29 macOS distribution](../29-external-feature-parity.md#macos-distribution) can reuse the exact Full binary unless a profile names another variant and its exact published digest. Do not reuse one signed Core digest across different feature builds. Final numbers are in [26m-release.md](26m-release.md); historical 26L minimal-DMG evidence is superseded by the `0.7` operator matrix.
- **Homebrew:** repository `immane/homebrew-tap`, tap `immane/tap`; formula `nxa` for server+web+tui and `nxa-runtime` for minimal; both install executable `nxa` (and `libexec/nxa/nxa` for the adjacent config helper), require macOS arm64 and declare a mutual conflict. Formula generation is [`scripts/package-homebrew-formula.py`](../../../scripts/package-homebrew-formula.py); the formulae are published in `immane/homebrew-tap` commit `2670fdecf95d04a3a878caf5666c35a263d0e6cf` and verified by actual installs; see [26m-release.md](26m-release.md).
- **Signing boundary:** the `0.7` line is a beta release and uses ad-hoc macOS signing; Developer ID signing and notarization/stapling for a future stable release are deferred. Windows installer/upgrade/uninstall/signing remains separate release work; Linux archives are not code-signed. No stable `0.7.0` or stable signing claim is made here.
- **Digest boundary:** archive digests and extracted-payload digests are distinct and both must be published per package; final archive/payload digests and publish verification are recorded in [26m-release.md](26m-release.md).

## 6. Container omission and Task 29 restoration

The 2027-01-02 operator packaging decision omits `container` from every default `0.7`
beta package (macOS minimal/server+web+tui/Full, Linux minimal/server+web+tui, Windows
minimal and `windows-beta` Full). This is an operator-approved package selection change,
not a completed external replacement proof and not evidence for Task 26G.

- **Retained:** Container source (`crates/nxa-container`), companion/worker assets
  (`extensions/apps/container`), tests and explicit feature builds (`container`,
  `container-companion`) remain. Capability features stay orthogonal to surface
  selection; default packages keep `session-tasks-internal` and every other retained
  standalone capability. Local Strict/Development/Unrestricted execution is unchanged.
- **Behavior without the feature:** default binaries refuse `--execution container`
  explicitly (TUI Full default refusal recorded in [26L](26l-candidate.md); Server/Headless
  startup rules in [Contract 06](../../contracts/06-stdio-protocol.md)). Container remains
  Unix-only, Development-mode, non-Helpers/tasks, Docker-cached-image constrained, and
  never falls back to local execution. A missing or incompatible companion backend
  rejects Container execution at startup or on loss without authorizing local replay.
- **Ownership and tests:** `nxa-container` owns allocation, worker/companion protocol,
  gateway/workload and teardown; `nxa-server`/`nxa-headless`/`nxa-tui` own feature
  wiring; 29A selectors remain the source checks (`cargo test -p nxa-container`,
  companion-client and `container_` headless/server feature tests, and
  `crates/nxa-tui/tests/core_workflow.py --container` with cached test images).
- **Task 29 restoration plan:** restore supported first-party Container delivery as the
  first priority after Task 28 ([Task 26](../26-final-core-boundary-and-freeze.md#extraction-and-restoration),
  [Task 29 29B](../29-external-feature-parity.md#29b--restore-the-first-party-packages)):
  deliver Docker allocation, images, gateway, workspace I/O, execution and teardown as a
  trusted external backend using the [Rust SDK](../../../extensions/sdk/rust/README.md)
  for authorized host interactions while keeping local execution, backend admission,
  cancellation and policy in the core; reuse the companion through its trusted backend
  contract, not as isolation replacement. The 29C validation expectation is to
  build/test Core and Standard on native Linux and Windows with pinned core digests;
  exercise Container separately on validated configurations; cover denial, missing
  prerequisites, disconnect, revocation, cancellation, cleanup, no duplicate effects and
  no privilege/local fallback; verify clean install/upgrade/rollback/uninstall and
  standalone recovery; close every parity gap before Task 30 (else freeze exception).

## 7. C3 — Unrestricted same-user bearer boundary

**Finding.** 26J review condition C3 found that under explicit Unix
`--peer-runtime --permission-mode unrestricted` with a `provider.stream.v1` binding,
peer-supplied model output could trigger `host_exec` and read the operator bearer from the
inherited environment: `--auth-token-env` was not removed before native spawn and only
the peer tools role was restricted to Strict
([26J](26j-default-candidate.md#final-security-and-permissions-review)).

**Resolution in 26L Cycle 1** ([26l-cycle1.md](26l-cycle1.md), `7f2d3eb3`): `Server`
carries the resolved Unix auth-token variable name; `SessionAssembly::prepare_with_launch_options`
passes it to the `Unrestricted` native executor through `NativeExecutor::without_env`,
which calls `Command::env_remove` for that variable before spawn. Other environment and
networking remain inherited; peers still use `env_clear`; no unsafe process-environment
mutation was added. The
[`unrestricted-env` fixture](../../../extensions/reference-host/fixtures/unrestricted-env.json)
and `host.py` scenario `unrestricted-env` prove a provider peer's native `host_exec` child
lacks `TEST_OPERATOR` while inheriting `TEST_INHERITED`, the marker reaches the provider,
and no operator prompt appears; native executor tests
([`exec/native/tests.rs`](../../../crates/nxa-tools/src/exec/native/tests.rs)) cover benign
inheritance (`native_executor_runs_in_external_cwd_with_inherited_benign_env_and_exact_scope`).
[`check-linux-unrestricted.py`](../../../scripts/check-linux-unrestricted.py) also verifies
on the no-bwrap Linux VM that the bearer variable is absent from the native child and no
provider request contains bearer evidence. The scenario passed on macOS and Linux as one
of the 26 pinned-digest scenarios ([26L](26l-candidate.md)/[26L Linux](26l-linux.md)).

**Residual risk (do not overstate security).** C3 removes the configured bearer variable
from native child environments only, and only the `SessionAssembly::prepare_with_launch_options`
path supplied with the server-resolved auth-token variable scrubs it; the
`prepare` and `prepare_with_allocation` callers still pass `None` for the optional scrub
parameter (future call-site care is required), and there is no dedicated unit test for
`NativeExecutor::without_env` beyond the fixture scenario. `check-linux-unrestricted.py`
checks that the `TEST_OPERATOR` variable name is absent from native children and provider
requests, not that a token value is absent. The parent Server still holds the bearer, so
under Unrestricted peer model output can still obtain it by deliberate same-user
inspection of the parent environment (`cat /proc/$PPID/environ` on Linux is expected
readable; the macOS `ps -E`/`KERN_PROCARGS2` path was not tested in 26L). Provider API-key
variables remain inherited by native children by design. Unrestricted permits broad
OS-user access and is not a sandbox for untrusted local code or mutually untrusted
same-user processes; it is operator-only, Unix-only, refused on Windows Beta, and scoped
extension sessions are refused under it.

**0.7 beta disposition.** C3 is resolved for the 26M gate as documented: accidental
native-child bearer inheritance is removed with fixture/test evidence, while deliberate
same-user parent-environment inspection is recorded as a known Unrestricted boundary, not
an isolation guarantee. The beta keeps Unrestricted as an explicit operator-selected mode
for externally VM-isolated environments, consistent with the
[security design](../../design/06-security.md) and
[Task 26](../26-final-core-boundary-and-freeze.md). Stronger same-user secrecy needs a
separate decision and is not claimed here or by default packages.

## 8. Windows parity boundary

- **Frozen set:** Task 26 freezes the existing `windows-beta` feature set, tool
  identities/schemas, approval scopes, configuration, revision-6 session formats and
  peer/stdio semantics. The Windows Full package uses default `tui,web,app` plus
  `--features windows-beta` (manifest `cli_features` is `["windows-beta"]`); the Windows
  minimal package uses `--no-default-features --features session-tasks-internal`.
  26M prerequisite Windows packages were built from clean `36ecd429` on native
  Windows 11 x64; the final release Windows packages were built by CI from clean
  `e0558d6a` on native `windows-2025-vs2026`, and their artifacts, digests and
  acceptance are recorded in [26m-release.md](26m-release.md).
- **Prerequisite-build local checks (`36ecd429`, historical, not final bytes):**
  `packaging/windows/build.py` built the Full portable ZIP and minimal `.tar.gz`;
  `check-windows-package.py`, `check-terminal-package.py` (ASCII-space and non-ASCII
  paths), `check-release-cli.py` (Full, fixed-name alias and minimal),
  `check-windows-sessions.py` and a minimal history smoke passed; loopback probes
  confirmed Full embedded Web 200/startup report and minimal Web 503 refusal; explicit
  Development/Unrestricted and peer-entry refusals were probed; `check-peer-contract.py`
  passed offline (76 cases). These are historical prerequisite evidence and were not
  rerun on final `e0558d6a` Windows bytes. Native Cargo evidence at `dd1364d1` is in
  [26L Windows](26l-windows.md); `git diff --name-only dd1364d1..e0558d6a -- crates`
  is empty (0 files), and 64a35c3f..e0558d6a has 0 `.rs` changes.
- **Final-byte Windows checks (`e0558d6a`):** the native `windows-2025-vs2026` CI job
  passed `check-windows-package.py`, `check-terminal-package.py` (minimal archive),
  `check-release-cli.py` (Full and minimal) and `check-windows-sessions.py` (Full);
  host-side checks verified sidecars, ZIP/minimal manifests and file hashes, PE headers,
  and that the fixed-name executable equals ZIP `nxa-cli.exe`. See
  [26m-release.md](26m-release.md).
- **Explicit unsupported behavior:** Server refuses `--permission-mode development`
  and `unrestricted` (exit 2); Headless refuses them (exit 1,
  `permission mode unavailable on this platform`); Windows Beta keeps its strict
  launcher and does not offer Unrestricted. `server --peer-runtime` and
  `headless --peer-stdio` are unrecognized usage (exit 2); dedicated Unix peer transport
  and `NativeExecutor` are Unix-only, so C3 and Unix peer failure scenarios do not run
  on Windows. Container, task views, Skills, Helpers, plugins and `host_patch` are
  unavailable; Windows registers `host_read`, `host_list`, `host_search`, `host_write` and `host_exec`.
  Desktop `Auto in project` runs MXC PowerShell and permits no-prompt new-file creation;
  `Read only` denies creation and commands; standalone strict Server still prompts. The
  store has no arbitrary `--session-store`/`--history DIR`/Unix `--store` flags and refuses
  old/mixed/legacy layouts.
- **Unverified for 26M:** interactive desktop, WebView2/Evergreen first-run, tray,
  real MXC download/use and packaged desktop handoff were not run in the available
  environment; the pinned MXC component and Evergreen Runtime are supplied separately
  (the ZIP ships neither). The three known NTFS `ReplaceFileW` DACL/metadata failures
  still block the experimental existing-file replacement path (26WA); process-kill tests
  do not prove hardware power-loss durability.
- **Follow-up order and dependencies:** work through [26W](../26w-windows-platform-parity.md)
  one stage at a time: publish the restricted Beta and limits (26M) → 26WA edit existing
  NTFS checkout/checks/failure fix → 26WB run-and-repair including interactive
  desktop/WebView2/tray/real MXC and Strict/Development/Unrestricted verification →
  Task 27 production host → 26WC standalone frontend parity → Task 28 SDK/host
  fixtures/profiles → 26WD production host and Rust SDK on Windows → Task 29 first-party
  workflows on all three platforms before Task 30. Keep mechanics in `nxa-windows` with
  narrow shared wiring; preserve frozen contracts; a missing primitive needs a separate
  decision, compatibility/authority review, measured costs and renewed acceptance.
  Windows stable qualification (including object-aware isolation) remains a separate
  Task 16 decision; keep the Beta label until it passes; stable promotion is not required
  for Tasks 27–30.

## 9. Handoff after the freeze

- **Task 27 production host and SDK:** turn the Task 26 scenarios into an independently
  versioned production host, shipped separately or bundled read-only with NXA Standard.
  Own manifests, discovery, capability negotiation, explicit activation, on-demand
  startup, shutdown, revocation, crash isolation, per-extension limits, ordered hooks,
  bounded fan-out, gap reporting and optional local replay. Keep operator credentials
  and human approvals outside extension processes; an ordinary hook cannot be a
  delegated decision provider. Acceptance: two extensions run alongside an independent
  client; one stops/stalls/is revoked without interrupting the others; removing the host
  leaves standalone use intact. Task 28 publishes Rust/Python/TypeScript host SDKs,
  typed operations, private state, quotas, migrations and distribution profiles
  ([Task 27](../27-external-extension-host-and-ecosystem.md),
  [Task 28](../27-external-extension-host-and-ecosystem.md#task-28--developer-apis-and-shared-services)).
- **Windows track:** hand off to 26WA and 26WB before Task 27, then 26WC, 26WD and Task 29
  in the order above ([26W development order](../26w-windows-platform-parity.md#development-order)).
  Windows follow-up builds must be verified separately from the immutable published Task
  26 artifacts; do not rebuild or relabel those artifacts.
- **Task 29 restoration:** after 26WD and Task 28, restore first-party packages against
  the unchanged published core binary, starting with Container; ship NXA Standard DMG
  and keep Core available separately; verify applicable workflows on macOS, Linux and
  Windows and close 29C before Task 30 ([Task 29](../29-external-feature-parity.md)).
  Reuse the exact published Full binary digest unless a distribution profile names another
  variant and its published digest; bundled packages are a read-only baseline and never
  grant execution authority or replace the core digest.
- **Freeze-maintenance rule:** use the published binary unchanged for new features. Core
  maintenance covers diagnosed security, correctness and platform compatibility defects
  and measured internal optimizations preserving behavior. A genuinely missing primitive
  requires a separate decision with a failing external consumer, compatibility and
  authority review, measured costs and renewed acceptance; never silently reinterpret a
  capability or make a core patch a dependency of a Task 27+ feature
  ([Task 26 after the freeze](../26-final-core-boundary-and-freeze.md#after-the-freeze),
  [Task 27 completion rule](../27-external-extension-host-and-ecosystem.md#shared-completion-rule)).
- **Immutable artifacts and final records:** the final release tag, per-package archive
  and payload digests, sizes, signing verification, publish checks and final 26M
  acceptance are recorded in [26m-release.md](26m-release.md); pin and reuse those
  published digests. Any later binary change invalidates pinned digests and requires rebuilding,
  repinning and rerunning the affected matrix before another release.
