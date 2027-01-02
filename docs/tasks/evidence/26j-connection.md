# Task 26J.0–J.2 — first public connection

Scope: first read-only operation and callback on the `6fd30080` baseline.
See the [pre-review](26j-architecture-prereview.md) and
[wire contract](../../contracts/08-peer-negotiation.md#private-saved-revision-read).
This slice tests the saved-session boundary. It does not settle the live
runtime adapters, the reference host or any 26K row.

## J.0 — capability map

Only `transport.check.v1` and `history.revision.v1` have runnable peer
profiles, on **different** private connections. `profile.constraints.v1`
and `approval.decision.v1` have typed policy values but neither is offered
by these profiles. The following is a design inventory for the remaining
proofs, not an advertisement of new IDs. Each future grant needs an exact
schema, limits, failure handling and fixtures before becoming negotiable.

| Consumer | Core operation and boundary still needed |
| --- | --- |
| Memory / RAG | Scope reads to a live projection and attribute contributions; check trust, expiry and per-attempt budget. |
| Goal / Supervisor | Separate observer and controller rights. Bind lifecycle, snapshot, submit, cancel and receipt reads to the owned instance. |
| Auto Review | Disclose only authorized result evidence; permit a bounded suggestion before completion, never rewrite the effect. |
| External approval | Bind `approval.decision.v1` separately to a pending dispatch. Fail closed on loss; never delegate a human-only call. |
| External profile | Intersect `profile.constraints.v1` with the initiating ceiling. Authorize model, instructions and local Skill separately. |
| Built-in parity | Compare the same frozen restrictions across standalone clients and externally constrained child work. |
| Rewind / Checkpoint | Saved revision read is a freshness observation only. History branching and conflict-checked file restore need separate mutations and receipts. |
| Multi-agent / transfer | Bind child quota, cancellation and single transfer to the supervisor and exact task. |
| Dynamic tool / Plugin v2 | Pin schema, registration and policy through invocation and revocation; keep Plugin v2 independent. |
| Provider / remote execution | Authorize model streaming and backend dispatch separately; cancel, withdraw and reap without native fallback. |
| Independent client | Retain operator stdio v1 / HTTP semantics and keep human approval outside the peer channel. |
| Feature variants | Exercise each build with its own signed payload digest. No runtime feature switching. |
| Optional bundle | Trusted explicit launcher path and on-demand startup; standalone use must not depend on discovery. |

The largest implemented profile has one granted capability. The 32 required
and 32 optional bounds apply **per binding**; measuring these two small
profiles cannot prove the largest 26K offer.

## J.1 — trust and data flow

The operator's trusted broker selects a single installation, project,
saved session and generation before discovery. The process and its exclusive
pipes are the one-shot grant. Identity labels are launcher assertions, not
credentials. The test broker never passes the pipe to extension code.
This deliberately avoids granting a live session lease for an archived
record. Live session work will still need the connection owner's grant
and delivery checks described in the peer contract.

`nxa-headless` opens the existing project-filtered revision-6 store in
`Inspect` mode and reads the runtime's `SessionStoreHandle::saved_identity`.
No operator configuration, transcript, model, tool or history mutation is
needed. The callback can suppress delivery; it cannot change the scope.
Recheck the saved generation, project and logical revision after the callback.
Closing the child retires the binding. Reconnect with fresh pipes and an
independent epoch. No live state or receipt can be recovered by ID.

## J.2 — signed checkpoint, Full size gate failed

Local macOS arm64, `0.7.0-beta.0`, working tree based on `6fd30080`,
output `dist/26j2.eJtwJd/`. The existing local Swift VFS wrapper and
esbuild 0.28.2 were used for Full. Build sequentially in a fresh `OUT`:

```sh
export CARGO_NET_OFFLINE=true
export SWIFTC="$PWD/dist/26low.pRlpuX/swift-fresh-overlay/swiftc"
export NXA_ESBUILD="$PWD/target/nxa-build/node_modules/@esbuild/darwin-arm64/bin/esbuild"
sh scripts/package-macos-dmg.sh --variant full "$OUT"
sh scripts/package-macos-dmg.sh --variant core-minimal "$OUT"
```

| Variant | Features | `Contents/Resources/nxa` SHA-256 |
| --- | --- | --- |
| Full | `tui,web,app,container,session-tasks-internal` | `a102beeccfa818eb559cdb8d803fa16c280fd8094d9b838b97d652888a7674c4` |
| Core/Server-minimal | `container,session-tasks-internal` | `46b308992ef50542b4d10651763cb7d173887d3412473d1789dfe8e508e1664d` |

Both `.app` bundles passed `codesign --verify --deep --strict`. Full ULMO
went from 1,754,801 to **1,476,890 B** and was rejected before DMG verification.
The signed app remained available for the peer checks. Minimal went from
1,262,028 to **1,078,186 B**, passed `hdiutil verify` and its image SHA-256
was `a582000f52491f1f98a23804b147738ccd8117794530db1a4a9c1f750ad8adf5`.
See [measurements](../../measurements.md#task-26j2--one-shot-saved-revision-read).

For each variant, with `BIN` pointing to the signed payload and `SHA256`
set from the corresponding row:

```sh
python3 -B scripts/check-peer-history.py "$BIN" "$SHA256"
python3 -B scripts/check-peer.py "$BIN"
```

Both profiles passed on each payload. The history check verified the digest
before each of 16 child launches. A disposable index returned revision `17`
only after a matching `continue`. Changing project, generation or revision
during the callback withheld the value. Veto, cancellation, malformed result,
stale challenge, mismatched ID, timeout, EOF, retargeting, mismatched launch
scope and cross-profile negotiation were also exercised.

- `python3 -B scripts/check-peer-contract.py`: 63 cases, 5 negotiation and
  9 ready checks passed.
- `cargo test --release --locked --offline -p nxa-headless --test peer`:
  9 passed.
- `cargo clippy --locked --offline -p nxa-headless -p nxa-cli --all-targets -- -D warnings`:
  passed.

**Decision point:** Full must lose at least 2,331 B to pass the strict gate.
Size optimization was deferred by the operator. No 26K matrix, mounted Full image,
live model call, delegated approval or release freeze is claimed here.

## 26J.3 runtime adapters

The [dedicated Unix launcher](../../contracts/08-peer-negotiation.md#dedicated-runtime-peer)
binds scoped control, [composition](26j-composition.md),
[provider and tool ports](26j-ports.md), [approval](26j-approval.md) and
[history, transfer and checkpoint actions](26j-tasks.md). The operator
chooses the launch and each installation. The private control connection
owns its own grant; callbacks do not receive its credentials.

Development checks on macOS use the [runtime peer commands](../../testing.md)
and a debug multicall built with `container,session-tasks-internal`.
The process fixture checks scoped create/submit replay, metadata projection,
profile and review callbacks, provider streaming, delegated allow/deny,
rejection of a mismatched capture acknowledgement, restore conflict and
single-use restore. The optional transfer case checks unauthenticated and
wrong-call refusal, an identical retry receipt, one launch and task stop.
The external storage fixture simulates compare-and-swap in a child process.

The indexed-store controller case passed with the same debug build: it
reads the history page, rejects a stale head, forks once, replays the draft,
checks the receipt and compares the original page after branching. The
server unit test separately rejects a source run absent from the ownership
registry. `cargo test --release --locked --offline -p nxa-server --lib --test behavior`
passed, including 204 behavior tests. All-target Clippy passed with warnings
denied for `nxa-server`, `nxa-cli`, `nxa-extensions` and `nxa-headless`.

These are development fixtures. No J.3 signed payload, DMG measurement,
26K result or release freeze is claimed.

## 26J.4 reference host

The independent reference host lives in
[`extensions/reference-host/`](../../../extensions/reference-host/README.md)
with [implementation evidence](26j-reference-host.md). It is a
standard-library-only out-of-process role executable, deterministic fixture
set, host-side driver and unit tests; it has no dependency on private NXA
crates, a package manager or a production registry. The existing runtime peer
command now delegates to it. Its `--digest` option is ready for the 26J.5
signed candidate pin; no signed candidate was pinned or measured for J.4.
