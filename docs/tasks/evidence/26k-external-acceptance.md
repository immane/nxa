# Task 26K — external acceptance

**Status:** accepted for Task 26K code/task purposes on local macOS arm64 on
the pinned Task 26J default candidate. All 13 external-proof rows and the
per-binding capability-limit check passed against both the Full and
Core/Server-minimal signed payloads; independent read-only review verdict:
**PASS**. This is not Linux/Windows, production-host, mounted-minimal-image or
release evidence; 26L/26M remain open.

## Candidate, platform and artifacts

Candidate source reference: `3a54137b`; documentation HEAD during this
acceptance run: `d38bf6b4` (no binary changes since the accepted 26J
candidate). Platform: macOS 26.3.1 (`25D771280a`), arm64, captured by `sw_vers`
during this K.0 run on 2027-01-02. Local tools: Python
3.13.5 (primary), `/usr/bin/python3` 3.9.6, cargo/rustc 1.99.0, Kiro CLI
3.14.0. Artifacts are locally ad-hoc-signed app bundles under
`dist/26j-default.atKMP5`:

| Variant | Features (`package-variant.txt`) | Payload SHA-256 | Payload bytes | DMG SHA-256 | Strict gate |
| --- | --- | --- | ---: | --- | --- |
| Full | `tui,web,app,session-tasks-internal` | `376487daacc2b2255289664536f012338930bb9a407bc618f25b717f7bb417e7` | 4,557,568 | `cc0db7eb7c35851991911f7e0c718c23842cf45fdcef7ba45ae8d1e280371274` | 1,442,882 B; passed |
| Core/Server-minimal | `session-tasks-internal` | `4bb5fcf6d46ef4766431d01198652ad7fde4c302fae0726c5fdd29e2307776ac` | 3,323,616 | `31564588e933a60f0feefae80006be4e49e5faeabffd89b10aa20cc90217005c` | 1,045,722 B; passed |

Both app bundles passed `codesign --verify --deep --strict`; both DMGs passed
`hdiutil verify`. No source, binary, signing or candidate change was needed
for 26K.

## Commands executed

Run serially on 2027-01-02; local logs are `dist/26k-d38bf6b4/matrix.log`
(SHA-256 `122e0ad5e8eb2b4e4172e604f183c1829b8017fff4cda4a740b0c9b8a5143ff8`)
and `dist/26k-d38bf6b4/aux.log` (SHA-256
`ced8ec68372367936071606a96d41ed76efdebd006e14a55105227809a270b23`). Both
command groups exited 0. Platform, artifacts and digests are above; each
`host.py` launch verifies the pinned digest before starting. `check-peer.py`
has no digest option, so its two runs are bound to the binary path only; the
other candidate checks verify the pinned digests.

```sh
FULL="$PWD/dist/26j-default.atKMP5/full/nxa.app/Contents/Resources/nxa"
MIN="$PWD/dist/26j-default.atKMP5/core-minimal/nxa.app/Contents/Resources/nxa"
FS=376487daacc2b2255289664536f012338930bb9a407bc618f25b717f7bb417e7
MS=4bb5fcf6d46ef4766431d01198652ad7fde4c302fae0726c5fdd29e2307776ac

python3 -B extensions/reference-host/host.py "$FULL" --digest "$FS" --failures --transfer
python3 -B scripts/check-peer.py "$FULL"
python3 -B scripts/check-peer-history.py "$FULL" "$FS"
python3 -B extensions/reference-host/host.py "$MIN" --digest "$MS" --failures --transfer
python3 -B scripts/check-peer.py "$MIN"
python3 -B scripts/check-peer-history.py "$MIN" "$MS"
python3 -B extensions/reference-host/variants.py \
  --minimal "$MIN" --full "$FULL" \
  --expected-minimal "$MS" --expected-full "$FS"

python3 -B -m unittest discover -s extensions/reference-host/tests -p 'test_*.py' -q
/usr/bin/python3 -B -m unittest discover -s extensions/reference-host/tests -p 'test_*.py' -q
python3 -B scripts/check-peer-contract.py
python3 -B scripts/test-release.py
git diff --check
```

Observed results:

- `host.py --digest … --failures --transfer`: **all 25 scenarios passed on
  both payloads**. The scenario list printed by both runs was `limits`,
  `runtime`, `memory-rag`, `auto-review`, `approval-allow-deny`, `tools`,
  `dynamic-tool`, `provider-execution`, `tracked-allow`, `tracked-deny`,
  `tracked-bad-ack`, `bundled-host`, `no-peer`, `external-profile`,
  `built-in-parity`, `supervisor`, `multi-agent`, `plugin-v2`,
  `independent-client`, `approval-timeout`, `approval-malformed`,
  `approval-disconnect`, `approval-revoked`, `composition-revoked`, `transfer`.
  This output and the pinned-digest checks are the shared evidence for the row
  table below.
- `scripts/check-peer.py`: transport isolation, negotiation, concurrent
  callbacks, cancellation and deadline **PASS** on both payloads.
- `scripts/check-peer-history.py`: **16 cases PASS** on both payloads; payload
  SHA-256 verified before each launch (`376487da…` and `4bb5fcf6…`).
- `variants.py`: both payloads matched their expected digests and differed;
  CLI, `headless --peer-stdio` transport handshake, loopback API, minimal
  disabled TUI/Web and Full `tui --help`/embedded Web checks **PASS**. Output
  records each binary's byte count and SHA-256.
- Reference-host unit tests: **19 passed** on both Python versions; includes
  the limits fixture assertions and the peer-side rejection of 33 optional
  capabilities.
- `scripts/check-peer-contract.py`: **PASS** (76 cases, 5 negotiation, 9
  ready checks). `scripts/test-release.py`: **36 passed**. `git diff --check`:
  passed.

## Capability-limit check

The largest real per-binding required offer is the **controller** operation
set: 15 capability IDs (`session.create/list/inspect/history/restore/close.v1`,
`run.submit/cancel/snapshot/observe/lifecycle.v1`, `queue.add.v1`,
`run.steer.v1`, `receipt.read.v1`, `history.rewind.v1`), below the 32-required
cap. Other roles are smaller: composition 5, tools 4, approval 1, provider 1.
No implemented binding has more than 15 required IDs.

Evidence and bounds:

- `extensions/reference-host/fixtures/limits.json` offers all 15 real
  controller IDs as required plus **32** synthetic optional capabilities. The
  `limits` scenario checks that the ready frame reports
  `granted == supported == required`, that no optional ID is granted, and that
  the dedicated server stays running. The ready frame echoes the configured
  granted set, so this proves acceptance of the largest real documented offer,
  not an independent server computation of that set. No implemented role
  currently has real optional capabilities; synthetic unknown IDs exercise the
  optional bound.
- Server negotiation caps both `required` and `optional` arrays at 32 and
  rejects duplicate names, required/optional overlap, extra required IDs and
  missing configured IDs (`crates/nxa-server/src/server/peer.rs:120-207`,
  `crates/nxa-server/src/server/peer/transport.rs:318-366`). The launch-document
  required-capability array is also capped at 1–32. The server's rejection of
  33 required or 33 optional IDs is supported by source inspection only; there
  is no Rust or pinned-binary negative test for those server-side caps.
- Reference-host `test_limits_rejects_more_than_32_optional_capabilities`
  passes (33 optional rejected with error, no stdout), but this is a peer-side
  self-check before handshake, not core-server evidence. Headless hello parsing
  independently enforces 32/32 and rejects required/optional overlap
  (`crates/nxa-headless/src/peer.rs:213-224`); that endpoint is different from
  the dedicated server and is supplementary only.
- Binding identity rules in `crates/nxa-server/src/server/peer.rs:120-207`:
  at most 5 bindings, unique installation per binding, at most one binding per
  role (`roles.insert`), roles cannot be mixed inside a binding, configured
  required capabilities are 1–32, and controller-only operations require their
  dependencies (lifecycle requires observe, queue-add requires submit, rewind
  requires inspect/history and indexed store). No identity merging was used to
  fit the limits.

## External proof rows

All rows passed on **both Full and Core/Server-minimal** pinned payloads with
the commands above. Assertions are in `extensions/reference-host/host.py`,
`extensions/reference-host/variants.py`, and the preserved harness tests; the
row-to-scenario mapping and detailed 26J observations are in
[26j-external-matrix.md](26j-external-matrix.md#row-coverage-development-preparation-only).

| ID | Required observation (Task 26K) | Scenario / observed assertion | Full | Minimal |
| --- | --- | --- | --- | --- |
| R1 | Memory/RAG: scoped read, retrieval, injection, expiry and budget rejection | `memory-rag`: context read/contribute, durable/contributed/instruction and Skill injection into provider request; 100 ms entry expires before turn 2; 64 KiB budget admits first three 16 KiB items and omits the fourth over-budget item while admitting a later smaller item; approval/composition callback bodies exclude markers. Unit-level revision/budget rejection cases are recorded in [26j-composition.md](26j-composition.md), not rerun in this 26K run | PASS | PASS |
| R2 | Goal/Supervisor: observe alongside a client, continue across runs, cancel and reconcile | `supervisor`: controller creates session and submits three sequential runs; independent operator SSE client attaches alongside controller projection; run 3 cancellation observed; controller reads cancel receipt and validates run/lifecycle/outcome snapshots; provider open/close and 200 status  | PASS | PASS |
| R3 | Auto Review: inspect allowed result and propose validation before completion | `auto-review` (`review-suggest`, `review-deny`): closed `review.result.v1` turn/task shape; suggest returns bounded validation suggestion and run completes; deny refuses further work without second provider request; result/prompt markers excluded from callback body | PASS | PASS |
| R4 | External approval decision: deterministic allow/deny before execution; timeout, malformed, disconnect and revocation deny without human prompt | `approval-allow-deny`, `approval-timeout`, `approval-malformed`, `approval-disconnect`, `approval-revoked` plus `composition-revoked`: authorized peer allows one pending call and denies another; each failure/revocation denies without operator prompt or dispatch; revocation covers pending, existing and new sessions | PASS | PASS |
| R5 | External agent profile: allowed model, review instructions, local Skill, tool narrowing, read-only against direct write/exec | `external-profile` (`profile-external`, `profile-delegate`): pinned model `m`; review instructions and Skill contributed; advertised/enabled tools narrowed to `host_read`; direct `host_write`/`host_exec`/`delegate_start` denied without approval prompt; files untouched; profile model/delegation limits enforced; Unrestricted scoped extension admission refused (400/403) with no provider callback | PASS | PASS |
| R6 | Built-in profile parity: Normal/ReadOnly switching without host; built-in and external read-only denials across all three modes including delegated work | `built-in-parity`: Normal → ReadOnly → Normal between runs under strict, development and unrestricted; ReadOnly denies direct write/exec without prompt and workspace remains unchanged; second Normal write succeeds; delegated ReadOnly child receives no mutation/process tools and denies both denied calls. External profile strict/development denies direct write/exec/`delegate_start` without prompt; under Unrestricted scoped external session creation is refused at admission (400/403) with no provider callback, so no direct tool denial is observed there (intended contract behavior) | PASS | PASS |
| R7 | Rewind/Checkpoint: recover history boundary independent of file restore; reject stale writes | `runtime` indexed history rewind forks once, rejects stale head, replays draft and preserves source page; `tracked-allow`, `tracked-deny`, `tracked-bad-ack`: external storage fixture plans/captures/compare-applies, rejects injected conflict, restores once and refuses stale/repeated restore; denied/bad-ack never apply. Rewind semantics are described in [26j-tasks.md](26j-tasks.md); Task 30 next-model-context verification is not claimed here and remains for 26M/Task 30 | PASS | PASS |
| R8 | Multi-agent/background transfer: bound children, transfer once without restart, cancel and reap | `multi-agent`: parent with configured `max_tool_calls_per_run=2` starts two bounded children; third attempt ends `limit-reached`/`ResourceLimit` with no third child request; contract 08 defines the shared per-run tool-call ceiling as the concurrent-child bound. `transfer`: one foreground `host_exec` transfer/replay without restart, operator stop + process reap, one launch, terminal run outcome and absent process via signal-zero probe (the transferred task was stopped, not observed completing) | PASS | PASS |
| R9 | Dynamic tool and Plugin v2: invoke through policy; revoke/unload without stale access | `dynamic-tool` (`tools-revoked`): policy/approval invocation then operator revocation denies next pending call (`NotStarted`/`HostObserved`) with no stale tool callback; `plugin-v2`: disabled import, enable, strict-approved invocation, disable while approval pending prevents dispatch, removal denies old/new sessions without prompt and new sessions stop advertising. Old session may retain registration record but dispatch is denied | PASS | PASS |
| R10 | Custom provider/remote execution: stream, cancel, fail, cleanup under separate backend authority | `provider-execution` (`provider-fail`, `provider-cancel`, `remote-cancel`) plus `tools`, `tracked-*`: external provider streams incrementally under separate principal/installation; cancel waits for recorded pending pull; failed terminal cleans up every attempted stream once; cancelling pending provider poll closes once; cancelling pending backend pull closes once and starts no second provider turn; separate provider/approval/tool or backend principals and installations. External backend reports are checked in `tools`/`tracked-*` (`execution.backend == external`, `check_tools_run` and `run_tracked`); `remote-cancel` itself does not separately assert no native fallback | PASS | PASS |
| R11 | Independent client: start, inspect, approve as operator, steer and cancel without integrated UI | `independent-client`: standard-library HTTP/SSE client starts loopback server, checks `/health` and auth listing, creates session, inspects pending approval, approves as operator, steers run and replays identical steering (single `user-steered`, one write), cancels another run during approval (no tool/file) | PASS | PASS |
| R12 | Feature variants: minimal starts/serves CLI/headless/API, Full keeps all surfaces, disabled components fail explicitly, App requires Web, each variant publishes its own signed digest | `variants.py` + `package-variant.txt` + candidate table: minimal serves CLI help/version/sessions help, explicit `nxa tui: unavailable in this build`, `headless --peer-stdio` ready frame, `/health`, unauthenticated 401/auth 200 `/sessions`, explicit Web 503/startup message; Full serves CLI/headless handshake/API, `tui --help`, embedded Web HTML; source manifest check confirms `app = ["web"]` at `d38bf6b4`; distinct signed payloads/digests below strict gate. Desktop App entry, bare interactive `nxa` without TUI, documented `headless --stdio` workflow and behavior beyond `tui --help` are not probed here (carried in Boundaries) | PASS | PASS |
| R13 | Optional bundled host: explicit trusted bundle discovery/on-demand launch only, no workspace/PATH search; independent Core startup without peer | `bundled-host` and `no-peer`: reference-host `extensions/reference-host/launcher.py` (outside the pinned binary) discovers/stages only an explicit canonical trusted bundle; workspace/PATH decoys and unselected workspace bundle ignored; bundled host starts on demand. Core receives the explicit executable, validates its canonical non-writable path, clears its environment and uses `/` as cwd (`crates/nxa-server/src/server/peer.rs:242-250`, `crates/nxa-server/src/server/peer/transport.rs:378-399`) and refuses executables under the project root; with no peer installed Core starts independently without `--peer-runtime`, peer bindings or traces and completes a loopback model run | PASS | PASS |

## Boundaries and carried-forward work

- This acceptance is local macOS arm64 against the 26J default candidate; no
  Linux/Windows, mounted minimal-image or release-signing result is claimed.
- The all-three-mode per-tool denial comparison holds directly on the built-in
  side. External profile denial is observed under strict/development; under
  Unrestricted the scoped external session is refused at admission, which is
  intended contract behavior and not a per-tool denial observation.
- Memory/RAG expiry (100 ms entry across 64 pending polls) and supervisor
  pending-poll/cancellation windows depend on local timing; these are
  deterministic loopback fixtures, not real-time scheduling guarantees. The
  Memory/RAG fixture is not a production vector index, embedding service or
  durable memory store.
- The tracked-storage fixture simulates private durable revisions/compare-and-
  swap in the reference process; it is not production storage. Production
  distribution/storage work remains 26L/26M/27.
- `transfer` observes operator stop and process reaping; its signal-zero PID
  probe can in theory be confused by PID reuse. Multi-agent bound evidence is
  the contract-defined shared per-run tool-call limit (completed children
  count; no waiting queue), not a separate child concurrency queue. Plugin v2
  old-session advertisement is not asserted absent; dispatch denial after
  revocation/unload is verified.
- Variants checks do not probe the desktop App entry, bare interactive `nxa`
  without TUI, the documented `headless --stdio` workflow or TUI behavior beyond
  `tui --help`; `app = ["web"]` is a source manifest check at `d38bf6b4`.
  Bundled-host discovery/staging is implemented by
  `extensions/reference-host/launcher.py`, outside the pinned binary; Core
  receives and validates an explicit executable. Disabled-surface and mounted
  image probes remain for 26L.
- 26J review condition C3 (operator bearer isolation under Unrestricted peer
  launch) remains tracked in 26L/26M; no 26K row relies on that launch mode for
  its claimed observation.
- 26L/26M remain open: stalled/crashing/incompatible peers, Linux VM modes,
  mounted minimal DMG, TUI/App disabled behavior, release signing and freeze.
  Task 30 next-model-context verification after rewind is not claimed here and
  remains for 26M/Task 30 if not covered elsewhere.

## Independent review and acceptance record

Independent read-only review by **Claude Opus 5.5** through **Kiro CLI 3.14.0**
(`--effort high`, `--workspace-trust untrusted`, tools restricted to
`fs_read,grep,glob`) on 2027-01-02. The review was static: it did not run
commands or modify files and did not read every fixture/script/evidence file;
the orchestrator ran the commands above and recorded outputs/log digests.

- First pass: `PASS WITH CONDITIONS` — no code or test blocker; required
  evidence wording and caveat corrections (R1, R6–R8, R10, R12, R13, capability
  caveats, path-only `check-peer.py`, log hashes/scenario list, carried 26J
  limitations).
- Corrections applied to this document; focused recheck: **PASS** with no
  required corrections. Optional source-only negative tests for server 33-ID
  limits and additional headless/App probes remain optional and are not
  claimed.
- Reviewer acceptance: 26K accepted for code/task purposes at candidate source
  reference `3a54137b` with documentation reviewed at `d38bf6b4`, scope local
  macOS arm64 only; 26L and 26M remain open.

**Sign-off:** verification and record preparation — DeepSeek V4.1 Flash
(orchestrator); independent acceptance review — Claude Opus 5.5 (Kiro CLI,
read-only, high effort), verdict `PASS`, 2027-01-02.
