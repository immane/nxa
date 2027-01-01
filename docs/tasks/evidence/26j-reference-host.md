# Task 26J.4 — independent reference host and deterministic fixtures

**Status:** J.4 implementation and development verification on macOS arm64.
This is not 26J acceptance, a signed candidate measurement or a 26K matrix
result. J.5 still pins one signed candidate digest, runs the matrix against it
and completes joint security review; 26J–M and `0.7.0` remain incomplete.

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
# 6 tests passed

/usr/bin/python3 -B -m unittest discover -s extensions/reference-host/tests -p 'test_*.py' -q
# Python 3.9.6: 6 tests passed

python3 -B extensions/reference-host/host.py target/debug/nxa --transfer
# PASS: runtime, tools, tracked-allow, tracked-deny, tracked-bad-ack, transfer

/usr/bin/python3 -B extensions/reference-host/host.py target/debug/nxa --transfer
# Python 3.9.6: same scenarios PASS

python3 -B scripts/check-runtime-peer.py target/debug/nxa --transfer
# PASS through the compatibility entry point

python3 -B scripts/check-runtime-peer.py target/debug/nxa --digest 0000...0000
# Exit 1: candidate binary digest mismatch
```

`scripts/check-runtime-peer.py` now delegates to the reference host driver
rather than carrying a second embedded peer implementation.

## Limits and remaining work

- No signed payload was pinned or rebuilt for J.4. The measured 26J.2 Full
  digest/size and rejected Full strict size gate are unchanged; size
  optimization remains deferred.
- The external storage fixture simulates private durable capture, revisions
  and compare-and-swap in the reference process. It is not production storage
  evidence and has no restart/reopen service.
- The check ran on macOS arm64 with a debug build. Linux and Windows launch
  behavior, mounted DMG variants and feature-variant matrices remain for
  26J.5/26K/26L.
- Many failure modes (timeouts, disconnect mid-dispatch, revocation, malformed
  callback replies, stale/incompatible versions and feature variants) are
  covered by the Rust unit/integration suites or separate 26L work, not by
  this host fixture set. No 26K row is claimed complete.
- Task 27 manifest discovery, installation, upgrade/removal, production
  registry and package manager behavior are intentionally absent.
