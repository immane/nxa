# Task 26J.4 — independent reference host and deterministic fixtures

**Status:** J.4 implementation and development verification on macOS arm64,
plus the J.5 preparation fixtures recorded below. [The J.5C signed candidate
check](26j-candidate.md) records pinned payload digests and the pinned-binary
matrix; its Full DMG strict gate failed. The accepted default-package candidate,
its pinned-digest rerun and final security/permissions review are recorded in
[26j-default-candidate.md](26j-default-candidate.md). This is not a 26K matrix
result; `26K`–`26M` and `0.7.0` remain open.

## Delivered

The independent host lives in
[`extensions/reference-host/`](../../../extensions/reference-host/README.md):

- [`reference_host.py`](../../../extensions/reference-host/reference_host.py) —
  a standalone Python-standard-library role executable. Core launches a copied
  executable with no arguments, a cleared environment, working directory `/`
  and a private socket pair. A sibling `reference-host.json` selects one role,
  capabilities, expected binding/execution, deterministic behavior and a
  trace path. It uses no private NXA crate, package manager, production
  registry, live service or workspace file.
- [`fixtures/`](../../../extensions/reference-host/fixtures/) — closed JSON
  fixtures for scoped controller/composition callbacks, dynamic tool invocation,
  delegated approval outcomes, tracked writes with conflict and malformed
  capture acknowledgement, and local Development foreground transfer.
- [`host.py`](../../../extensions/reference-host/host.py) — the minimal trusted
  fixture driver. It verifies an optional candidate SHA-256 on every launch,
  installs copy-only role executables in `0700` directories outside the
  disposable project, starts the authenticated dedicated server, uses a
  loopback provider only for the runtime scenario, drives authenticated
  operator routes and checks deterministic traces.
- [`tests/test_reference_host.py`](../../../extensions/reference-host/tests/test_reference_host.py) —
  standard-library unit tests with a fake engine.

The reference peer validates closed configuration, duplicate-key rejection,
`ready` containment/revision/execution/epoch, callback binding fields, callback
challenge shape, forbidden environment names and forbidden callback body
substrings. It writes only safe summary events to its trace. Callback roles
implement the current peer-v2 adapter shapes; deterministic provider stream IDs,
pending polls, approval decisions, tool outcomes and tracked-file revisions do
not depend on randomness or the workspace.

The host-side driver never gives the reference peer the operator bearer. The
fixture checks that role traces start in `/` with no forbidden inherited
environment variable, that the loopback server has no `/extensions/v1/` route,
and that unauthenticated operator routes fail.

## Deterministic coverage

| Fixture / scenario | Observed in the development check |
| --- | --- |
| `runtime` | Missing auth option is refused. Controller uses its own grant to create/list/inspect, reject invalid project/session/id, submit and replay with a profile, detect intent conflict, read the receipt, observe a terminal event, snapshot, read indexed history preconditions, reject a stale head, fork once, replay the draft, verify the source page unchanged and read the branch receipt. Composition uses a separate principal/installation/epoch and answers all five granted callbacks (`profile.constraints.v1`, `context.contribute.v1`, `context.read.v1`, `skill.contribute.v1`, `review.result.v1`). Callback bodies exclude forbidden prompt/answer text. The loopback provider is called once; `/health` is 200, `/extensions/v1/sessions` is 404 and `/sessions` is 401. The controller publishes its completion trace before its optional intentionally unnegotiated probe, so the fixture does not depend on surviving that deliberate rejection. |
| `tools` | External provider streams `peer_read`; delegated approval allows it; the external tool backend answers `open`, a pending `pull`, the outcome `pull` and `close`; the operator run completes with `execution.backend = "external"` and `backend_id = "reference"`. |
| `tracked-allow` | External provider streams `host_write`; delegated approval allows it; the tracked backend plans, captures and compare-applies `{path:"note",content:"payload"}`. The operator restore route rejects unauthenticated (401) and wrong-file (403) requests, returns 409 for the injected conflict, 200 for the compare-and-swap restore and 409 for the repeated restore. No workspace file is created. |
| `tracked-deny` | Delegated approval denies; the tracked backend receives no plan, capture or apply callback; no workspace file is created. |
| `tracked-bad-ack` | Approval allows, planning and capture run, the capture acknowledgement is deliberately mismatched, and `apply` never runs; the run still reaches its terminal event and no workspace file is created. |
| `transfer` (`--transfer`) | A local Development session launches `host_exec` once. The operator transfer route rejects unauthenticated (401) and wrong-call (409) requests, transfers with a stable replayable `{started:true}` receipt, stops the task and completes the run with one launch line. |
| `--digest` | A wrong 64-hex digest is rejected before launch with `candidate binary digest mismatch`. |

## Checks run

On macOS arm64, 2027-01-01, against the development multicall built with
`cargo build --locked --offline -p nxa-cli --features container,session-tasks-internal`:

```sh
python3 -B -m unittest discover -s extensions/reference-host/tests -p 'test_*.py' -v
# 19 tests passed, including trusted-bundle and fixture validation cases

/usr/bin/python3 -B -m unittest discover -s extensions/reference-host/tests -p 'test_*.py' -q
# Python 3.9.6: 19 tests passed

python3 -B extensions/reference-host/host.py target/debug/nxa
# PASS: limits, runtime, memory-rag, auto-review, approval-allow-deny,
# tools, dynamic-tool, provider-execution, tracked-allow, tracked-deny,
# tracked-bad-ack, bundled-host, no-peer, external-profile,
# built-in-parity, supervisor, multi-agent, plugin-v2, independent-client

python3 -B extensions/reference-host/host.py target/debug/nxa --failures --transfer
# PASS: adds approval-timeout, approval-malformed, approval-disconnect,
# approval-revoked, composition-revoked, transfer (25 scenarios total)

/usr/bin/python3 -B extensions/reference-host/host.py target/debug/nxa --failures --transfer
# Python 3.9.6: same 25 scenarios PASS

python3 -B extensions/reference-host/variants.py \
  --minimal target/core-minimal/debug/nxa --full target/debug/nxa
# PASS: separate debug digests and minimal/Full surface checks

cargo fmt --all -- --check
cargo test --release --locked --offline -p nxa-server --lib server::peer
# 39 tests passed, including approval/transport revocation regression tests
# (composition review revocation is covered by the external host scenario)
cargo clippy --locked --offline -p nxa-server --all-targets -- -D warnings

python3 -B scripts/check-runtime-peer.py target/debug/nxa --transfer
# PASS through the compatibility entry point

python3 -B scripts/check-runtime-peer.py target/debug/nxa --digest 0000...0000
# Exit 1: candidate binary digest mismatch
```

`scripts/check-runtime-peer.py` now delegates to the reference host driver
rather than carrying a second embedded peer implementation.

## 26J.5 preparation fixtures

The reference host gained the following deterministic coverage after adding
the operator binding-revocation route to Core and rebuilding the development
multicall from the current worktree:

| Fixture / scenario | Observed in the development check |
| --- | --- |
| `limits` | A controller offers all 15 real controller capability IDs (including non-callable `run.lifecycle.v1`) as required and 32 unknown optional capabilities. The server accepts the offer, grants and supports only the 15 required IDs and stays running. This exercises the largest real controller offer against the 32 required and 32 optional bounds without combining roles or merging identities. Unit coverage also rejects 33 optional IDs before handshake. |
| `approval-allow-deny` | Structured SSE parsing rejects `approval-required` prompts and checks the terminal `run-finished` outcome. The run requests two `host_write` calls: the first reports `Succeeded`/`KnownApplied` and matches backend plan/capture/apply with `conflict:false`; the second reports `Denied`/`NotStarted`/`HostObserved` and never reaches backend callbacks. The provider completes exactly three turns and the approval peer answers exactly two decisions. No local file is created. |
| `approval-timeout` | The approval peer receives exactly one callback and withholds its reply; the same callback ID is paired with one cancellation frame. SSE reports one denied tool outcome and no prompt or retry; backend callbacks never run. |
| `approval-malformed` | The approval peer sends one closed-shape violation (`extra` field), with no cancellation. SSE reports one denied tool outcome and no prompt or retry; backend callbacks never run. |
| `approval-disconnect` | The approval peer closes once after receiving the callback without sending a result, recording the same callback ID. SSE reports one denied tool outcome and no prompt or retry; backend callbacks never run. |
| `approval-revoked` (`--failures`) | The approval peer withholds its reply. The authenticated operator route rejects unauthenticated (401) and wrong-binding (403) requests, revokes the approval binding once (200) and rejects a repeat (409). The pending decision denies without a cancellation frame, the exact `event=peer.decision outcome=denied reason=provider-revoked` audit record appears, backend callbacks never run and no local file is created. A second run in the same session and a run in a new session each report a distinct `reason=not-delegated` record and deny `NotStarted`/`HostObserved` without prompts or backend execution. |
| `composition-revoked` (`--failures`) | A run completes while `review.result.v1` is active. After authenticated operator revocation of the composition binding, a second run in the same session and a run in a new session both reach terminal `refused` without `approval-required`; the required review hook remains installed and the provider closes every turn exactly once. |
| `bundled-host` | The launcher discovers the fixed host entry only from an explicit canonical trusted bundle directory with a closed manifest (`v:1`, SHA-256 and byte count). Workspace and `PATH` decoys plus an implicit workspace manifest are ignored. The bundle source carries a unique harmless provenance marker that survives staging into private per-binding directories outside the project; the `tools` run completes and no decoy marker is created. Relative, missing, symlinked or group/world-writable bundle locations, a blocking FIFO manifest, malformed/duplicate-key/deeply nested/boolean or float version/oversized manifests and entries, and partial or mismatched bundles fail closed in unit tests. Path validation assumes stable ancestor directories; production reuse should use descriptor-relative traversal. |
| `no-peer` | An explicit trusted empty bundle reports no installed host, so Core starts without `--peer-runtime`, peer bindings or traces. `/health` is 200, unauthenticated `/sessions` is 401, and an authenticated session completes an independent loopback provider run. Workspace and `PATH` decoys remain unexecuted; a valid but unselected bundle placed inside the workspace is not selected or started and its entry is unchanged (file-read access is not instrumented). |

The optional bundled-host slice leaves Core unchanged. The committed
revocation lifecycle corrections (checking live availability before setting the
revoked flag, serializing `stop()` and `revoke()` under the lifecycle lock,
documenting asynchronous child reaping, and exact audit-record matching) remain
covered by the 39 release `server::peer` tests and the `--failures` scenarios.

The host driver exposes these approval faults through `--failures` and keeps
the default scenario set fast. The default set also exercises the matrix
preparation scenarios (`memory-rag`, `auto-review`, `dynamic-tool`,
`provider-execution`, `external-profile`, `built-in-parity`, `supervisor`,
`multi-agent`, `plugin-v2` and `independent-client`) documented in
[the external matrix preparation](26j-external-matrix.md). The driver parses SSE frames and traces strictly, requires
every event to belong to the requested run, matches complete `peer.decision`
denial records rather than arbitrary substrings, rejects prompt/error/retry/
unexpected-callback traces, and has negative unit tests for malformed frames,
wrong-run frames, prompts, incomplete runs and corrupt trace records. A wrong
digest still fails before every launch. The subsequent
[J.5C signed candidate](26j-candidate.md) pins both payload digests and reruns
the matrix; its Full DMG strict gate failed.

## Limits and remaining work

- At the J.4/J.5 preparation checkpoint, no signed payload had been pinned or
  rebuilt. The subsequent [J.5C signed candidate](26j-candidate.md) rebuilt
  both variants and pinned payload digests; its Full DMG strict gate failed at
  `1,630,638 B` vs `1,474,560 B` (at least 156,079 B must be saved). At J.5C,
  size optimization remained deferred.
- The external storage fixture simulates private durable capture, revisions
  and compare-and-swap in the reference process. It is not production storage
  evidence and has no restart/reopen service.
- The J.4/J.5B checks ran on macOS arm64 with debug builds; J.5C reran the
  matrix on local macOS signed payloads. Linux and Windows launch behavior,
  mounted DMG variants and release feature-variant matrices remain for
  26K/26L.
- Approval timeout, malformed reply, disconnect and operator-triggered
  revocation while a call is pending are exercised against the dedicated
  process and audit log. This preparation introduced a Core operator route
  (`POST /peer/operator/revoke`); J.5C rebuilt and measured the release
  artifacts afterward. The optional bundled-host proof is a trusted
  test-launcher path: it stages only a validated explicit bundle host and
  leaves Core untouched when no host is installed. It is not Task 27 host
  discovery, installation, upgrade/removal, a production registry or a package
  manager; those remain intentionally absent. Other callback failure modes,
  stale/incompatible versions and feature variants remain for 26L/26K.
  [External matrix preparation](26j-external-matrix.md) records the 26J.5B
  scenarios on unsigned debug builds; [J.5C candidate evidence](26j-candidate.md)
  records the signed-payload rerun and failed Full gate. No 26K row is claimed
  complete.
