# Independent reference host

Minimal out-of-process peer and fixture harness for
[Task 26J](../../docs/tasks/26-final-core-boundary-and-freeze.md) and the dedicated
Unix `server --peer-runtime` profile. It uses only the Python standard library:
no private NXA crate, package manager, production registry, live service or
network service is required. It is a test host, not the Task 27 production
host.

## Layout

- `reference_host.py` — standalone executable role process. Core starts one
  copy per binding with no arguments, a cleared environment, working directory
  `/` and a private socket pair on stdin/stdout. A sibling
  `reference-host.json` supplies the role, configured capabilities, expected
  binding, deterministic behavior and an optional trace file.
- `fixtures/` — closed JSON fixtures installed into disposable peer
  directories by the host driver:
  - `limits.json` — largest real controller offer: all 15 controller
    capability IDs required (including non-callable `run.lifecycle.v1`) plus 32
    unknown optional capabilities; the negotiated grant and supported set must
    contain only the required IDs.
  - `runtime.json` — scoped controller plus composition role: list/create,
    invalid and replay paths, inspect, submit, observe, snapshot, indexed
    history/rewind and all five composition callbacks.
  - `tools.json` — dynamic `tool.invoke.v1` tool with a pending poll and
    delegated approval.
  - `approval-allow-deny.json` — one run with two pending writes: the first is
    allowed and applied, the second is denied before backend planning.
  - `tracked-allow.json`, `tracked-deny.json`, `tracked-bad-ack.json` — external
    provider streaming, approval decision, tracked write
    (`backend.execute.v1` + `checkpoint.capture.v1`), capture acknowledgement
    and compare-and-swap restore fixtures.
  - `approval-timeout.json`, `approval-malformed.json`,
    `approval-disconnect.json`, `approval-revoked.json` — fail-closed approval
    faults and authenticated operator revocation, including existing-session
    and new-session denials after revocation; execution and backend planning
    never start.
  - `composition-revoked.json` — mandatory `review.result.v1` remains installed
    after composition-binding revocation; later runs in existing and new
    sessions refuse instead of completing.
  - `memory-rag.json` — provider assertions over scoped context injection,
    expiry, store-budget skipping and one-shot contribution/Skill loading.
  - `review-suggest.json`, `review-deny.json` — positive Auto Review
    suggestion/completion and required denial.
  - `profile-external.json`, `profile-delegate.json` — external profile
    model/tool narrowing, Skill and review instructions, read-only
    write/exec/delegation denial, rejection of a model call to an unregistered
    tool named by the profile and (reusing the same configured fixture)
    Unrestricted scoped-session refusal.
  - `supervisor.json` — multi-run observation alongside an operator client,
    controlled cancellation, receipt/snapshot reconciliation.
  - `tools-revoked.json` — operator revocation of a dynamic tool before a
    pending second call.
  - `provider-fail.json`, `provider-cancel.json`, `remote-cancel.json` —
    external provider failure/cancellation and pending remote backend cleanup.
  - `unrestricted-env.json` — a provider peer requests native `host_exec`;
    the child checks the operator variable is absent without printing its
    value and returns an inherited benign marker to the provider.
  - `transfer.json` — local Development `host_exec` foreground transfer fixture.
- `launcher.py` — explicit optional bundle discovery. A bundle is a canonical
  absolute directory owned by the current user and not group/world writable,
  containing a closed `reference-host-bundle.json` manifest
  (`{"v":1,"sha256":"<64 lowercase hex>","bytes":<n>}`) and the fixed host entry
  `host/reference-host`. Missing manifest and fixed entry means no host is
  installed; a partial, malformed, symlinked or mismatched bundle fails closed.
  Only the explicitly selected directory is read; the workspace, `PATH`,
  environment and default locations are never searched. Path validation assumes
  the selected bundle's ancestor directories remain stable for the selection;
  production reuse should use descriptor-relative traversal.
- `host.py` — minimal trusted-side driver and launcher path. It verifies an
  optional candidate SHA-256, installs copy-only role executables in `0700`
  directories outside the disposable project from either the repository source
  or the validated explicit bundle, writes the role configuration, starts the
  dedicated server only when a host is installed, drives authenticated operator
  HTTP routes (including binding revocation), parses SSE/traces strictly and
  checks server audit reasons. It never gives the reference peer an operator
  token.
- `variants.py` — checks a Core/Server-minimal multicall binary and Full (or an
  optional server+web+tui terminal) multicall binary: separate digests, CLI,
  headless peer handshake, loopback API, explicit disabled TUI/Web surfaces on
  minimal, TUI/embedded Web on enabled variants and the `app = ["web"]` feature
  requirement. It accepts optional expected SHA-256 values.
- `tests/test_reference_host.py` — standard-library unit tests that run the
  installed role executable directly with a fake engine, validate fixture
  shapes and reject untrusted or partial bundles.

## Roles and determinism

`reference_host.py` validates its closed configuration and the `ready` frame,
verifies the configured epoch/execution and callback binding fields, rejects
unexpected frames and duplicate JSON keys, and writes only safe summary events
to its trace. It refuses to start if a configured forbidden environment name is
present.

The callback roles implement the shapes documented in the
[peer contract](../../docs/contracts/08-peer-negotiation.md) and the
[26J evidence](../../docs/tasks/evidence/26j-reference-host.md):

- **Controller** — asserts scoped dispositions, replay equality, conflict
  handling, receipt status, projected observation/history content, stale head
  rejection, non-destructive rewind and replay, optional observation summaries
  and a supervisor scenario (multiple runs, cancellation, receipt/snapshot
  reconciliation), plus an optional final unnegotiated request that Core must
  reject. It publishes its completion trace before that last probe because
  Core terminates the binding on rejection.
- **Composition** — profile constraints, bounded context read/contribute
  items (including per-call sequences), trusted Skill instructions and review
  decisions, with independent principal/installation/epoch binding checks.
- **Provider** — deterministic stream IDs, incremental pull chunks, optional
  pending polls, close acknowledgement, expected enabled-tool/profile checks,
  per-turn request/agent content assertions and closed terminal failure events.
- **Approval** — deterministic allow/deny sequences with optional expected tool
  and forbidden-body checks. A decision row may also select the `timeout`
  (withhold the reply and ignore cancellation), `malformed` (closed-shape
  violation) or `disconnect` (close without a result) fault mode.
- **Tools/backend** — `tool.invoke.v1` and `backend.execute.v1` pull handles,
  plus an in-memory tracked-file compare-and-swap model for `plan`, `capture`,
  `apply`, conflict injection, bad-capture acknowledgement and single-use
  restore. The backend deliberately performs no host filesystem I/O.

All fixture behavior is fixed by the JSON files; no random decisions, network
calls, workspace reads or environment-dependent behavior are used by the peer.
The host driver uses loopback-only HTTP scripted providers for the runtime,
memory/review/profile/parity, multi-agent, plugin and independent-client
scenarios.

## Run

From the repository root, after building the multicall binary:

```sh
python3 -B -m unittest discover -s extensions/reference-host/tests -p 'test_*.py' -v
python3 -B extensions/reference-host/host.py target/debug/nxa
python3 -B extensions/reference-host/host.py target/debug/nxa --failures --transfer
python3 -B extensions/reference-host/variants.py \
  --minimal target/core-minimal/debug/nxa --full target/debug/nxa
```

The development row mapping and limits are in the
[external matrix preparation](../../docs/tasks/evidence/26j-external-matrix.md).

`--digest SHA256` checks the candidate payload on every launch; it is the hook
for pinning the signed candidate in 26J.5. The default run includes
`bundled-host` (discover and start the peer only from an explicit trusted
bundle while workspace and `PATH` decoys stay untouched) and `no-peer` (Core
starts and completes an independent model run with no host installed and
without selecting implicit locations, including workspace decoys and an
unselected valid bundle). `--failures` adds the approval timeout,
malformed-reply, disconnect and operator-revocation scenarios. On macOS, build with
`cargo build --locked --offline -p nxa-cli --features container,session-tasks-internal`
before using `--transfer`.

`scripts/check-runtime-peer.py` is a compatibility entry point for the same
host driver. No default CLI, configuration or workspace file discovers or
activates this host.

## Limitations

This host covers the runtime adapters implemented through 26J.3, the optional
trusted-bundle test-launcher proof and the 26J.5B deterministic matrix
preparation fixtures. It does not claim a signed candidate digest, release
variant measurement, DMG size, 26K matrix row, Task 27 manifest or installation
lifecycle, Linux/Windows launch verification, or a production durable backend.
The bundled-host layout here is a disposable test fixture, not a production
package manager or auto-discovery feature. The external backend fixture
simulates compare-and-swap in the reference process; persistence across restart
is out of scope.
