# Goal reference host

**Experimental, trusted local application.** This is the executable example
for [design 17](../../../docs/design/17-extensibility.md). It uses only the
[documented stdio profile](../../../docs/contracts/07-extension-control.md)
through the TypeScript SDK in
[`../../sdk/typescript/`](../../sdk/typescript/README.md). It is independent
of command-tool manifests in `plugins/`. Do not import it as a tool. Nothing
discovers it at NXA startup.

The shared protocol contract is [`../../protocol/`](../../protocol/), the
TypeScript SDK is in [`../../sdk/typescript/`](../../sdk/typescript/README.md),
and the dependency-free Python SDK is in
[`../../sdk/python/`](../../sdk/python/README.md).

The example solves a concrete planning problem: given tests and the labels
they cover, ask a model to select at most *k* tests covering **all** labels.
If a completed run returns an incomplete plan, the policy can request
another run with verified feedback. The answer must be a valid cover. This
proves selection against the operator's matrix, **not** that the tests ran,
that the matrix is accurate or that the answer is globally minimal.

## Experimental interfaces and tests

The shared [`../../protocol/v1.schema.json`](../../protocol/v1.schema.json) is
the revision-1 schema for stdio v1 discovery/one-run envelopes and the
experimental scoped HTTP adapter;
[`../../protocol/fixtures/v1-conformance.json`](../../protocol/fixtures/v1-conformance.json)
and the TypeScript SDK conformance test pin malformed, legacy, additive and
golden wire fixtures. The SDK in [`../../sdk/typescript/`](../../sdk/typescript/README.md)
provides the stdio/HTTP adapters and validator. `manifest.mts` validates a
closed, statically reviewed manifest/command registry; `evidence.mts` binds
deterministic goal evidence to project, revision, verifier, run and call;
`distribution.mts` builds and verifies the pinned local Goal artifact. These
are test-backed building blocks, not an activated extension loader or a
shipped shared-control API.

## Run offline tests

POSIX reference host, tested on macOS arm64 with Node 22.23.1. No npm
install, package publishing, live credentials or network service required.
From the repository root, run sequentially:

```sh
cargo build --locked --offline -p nxa-cli
node --test extensions/apps/goal/tests/*.test.mts
```

Set `NXA_TEST_BINARY` to an absolute integrated `nxa` path to test another
build. The integration fixture starts a loopback-only Chat Completions
provider, a real Node host and the real `nxa headless --stdio` child with
a disposable profile. The SDK tests in
[`../../sdk/typescript/tests/`](../../sdk/typescript/tests/) cover the shared
protocol helpers and Rust wire fixtures. If TypeScript and Node types are
already available, check both packages with:

```sh
tsc --noEmit --strict --target es2022 --module nodenext --allowImportingTsExtensions --types node extensions/sdk/typescript/*.mts extensions/sdk/typescript/tests/*.mts extensions/apps/goal/*.mts extensions/apps/goal/sdk/*.mts extensions/apps/goal/tests/*.mts
```

## Independent local distribution (experimental)

The pinned 1.0.0 host's error message names the former guide path
`extensions/typescript/README.md`. Use this guide at `extensions/apps/goal/README.md`.

The Goal host also ships as a small, pinned, first-party local artifact that
can be installed and activated outside the repository without a package
manager, registry, network service, dependency resolution or changes to NXA.
Nothing discovers, downloads, installs or activates it automatically; all
steps are explicit operator actions.

- **Identity and version:** `nxa.goal` `1.0.0`, distribution format `1`,
  protocol revision `1` (`min: 1, max: 1`). Required child capabilities are
  `sessions`, `submit`, `submit-read-only`, `cancel` and `snapshot`.
  The only command is the static `/goal`; there are no dependencies.
- **Hosts and platforms:** Node `>=22.18.0` with unflagged `.mts` support
  (tested on 22.23.1) on macOS (`darwin`) or Linux;
  POSIX only. Node is the host runtime and is not bundled. The artifact uses
  only Node built-ins and the existing Goal/SDK files.
- **Data locations:** each installed version is an explicit
  `$ROOT/<version>/` directory containing only its manifest and allowlisted
  files (`data.install` in `distribution.json`). There is no shared marker or
  mutable `current` link; activation names the chosen version directory.
  Goal objectives remain in operator-supplied private state directories
  outside the installation root and projects (`data.state`); the installer
  stores no user data there.
- **Pinned integrity:** `distribution.json` pins each allowlisted file's
  SHA-256 and byte count. Its manifest matches one closed template exactly
  except canonical semver and file hashes. `releases/goal-1.0.0.json` pins the
  complete deterministic gzip artifact (only the zlib OS header byte is
  normalized): `nxa-goal-1.0.0.json.gz`, SHA-256
  `1b98d2332dc76c3e3e6a23f1686d54c735ecc619f7fdce20b476dad9bf6d6cf0`,
  9,163 bytes (installed logical bytes: 28,209). Unknown fields, files,
  paths, digests or noncanonical versions fail closed. The installer requires
  the expected artifact SHA-256, verifies it before decompressing or writing
  anything, verifies every bundled file and its allowlisted path, then writes
  only new files under the explicit version directory.

Build an artifact locally (deterministic on the same Node host) and compare
its printed `sha256` with the release pin above:

```sh
ARTIFACTS=$(mktemp -d "$HOME/nxa-goal-artifact.XXXXXXXX")
node extensions/apps/goal/scripts/package-goal.mts --out "$ARTIFACTS"
```

`package-goal.mts` refuses to overwrite an artifact or package if source files, `distribution.json` or
the release pin disagree. It never uploads or downloads anything. Maintainers
can deliberately refresh both pinned files with `--refresh-pin` after a
reviewed source change. The frozen 1.0.0 bundle layout and hashes are preserved:
packaging reads the bundled `sdk/protocol.mts` and `sdk/stdio.mts` entries from
[`../../sdk/typescript/`](../../sdk/typescript/README.md). The local
`extensions/apps/goal/sdk/` files only forward repository-source imports to
that SDK package.

### Clean installation and activation

Choose an installation root whose parent exists, is owned by you and is
private enough that the root is not group/world writable. The root must be
absent or empty; the installer creates it with mode `0700` if absent and
never changes permissions of existing files. Copy the artifact path from the
command above:

```sh
ROOT="$HOME/.local/share/nxa-goal"
node extensions/apps/goal/scripts/goal-dist.mts install \
  --root "$ROOT" \
  --artifact "$ARTIFACTS/nxa-goal-1.0.0.json.gz" \
  --sha256 1b98d2332dc76c3e3e6a23f1686d54c735ecc619f7fdce20b476dad9bf6d6cf0
```

Installation creates only the immutable `$ROOT/1.0.0/` directory (staged and
atomically renamed). `verify --root "$ROOT" --version 1.0.0` rechecks that
version's manifest template, allowlisted layout and file digests. The root may
contain only explicit semver version directories.

Activation is still only the existing explicit operator invocation of the
installed host. The trust constraints are unchanged: `/goal` remains static,
no third-party manifest or plugin is loaded, no approval or provider
configuration is added, and only `resume`, `recover` and `rotate` launch the
private `nxa headless --stdio` child with a fresh explicit `--allow-run`
grant, read-only plan profile, empty tools root and disabled tool network.
Use one private `0700` state directory per objective outside all projects:

```sh
STATE=$(mktemp -d "$HOME/nxa-goal.XXXXXXXX")
NXA=/absolute/path/to/configured/nxa
CONFIG=/absolute/path/to/your/config.json
MODEL=your-configured-model-id
node "$ROOT/1.0.0/host.mts" "$STATE" /goal create selection.json
node "$ROOT/1.0.0/host.mts" "$STATE" /goal status
node "$ROOT/1.0.0/host.mts" "$STATE" /goal resume --allow-run "$NXA" "$CONFIG" "$MODEL"
```

Stop or cancel an active foreground host (`/goal cancel` or SIGTERM) before
updating, rolling back or removing it. Its grant is process-local and is not
persisted or inherited by a replacement.

### Compatible update, manual rollback and incompatible rejection

A compatible update installs the next pinned artifact alongside the retained
version: same id and major version, strictly newer version, same closed
template (protocol `1`, capabilities, platforms, Node floor, static `/goal`,
no dependencies) and valid file hashes. There is no update/rollback manager
or shared pointer; manual activation selects the version directory:

```sh
node extensions/apps/goal/scripts/goal-dist.mts install \
  --root "$ROOT" --artifact "$NEXT_ARTIFACT" --sha256 "$NEXT_SHA256"
node "$ROOT/1.1.0/host.mts" "$STATE" /goal status
# Roll back by activating the retained directory explicitly:
node "$ROOT/1.0.0/host.mts" "$STATE" /goal status
```

Installing adjacent `1.1.0` leaves `$ROOT/1.0.0/` untouched. Incompatible or
tampered installs fail before writing a version directory: changed identity,
closed-template mismatch, downgrade, same version, major-version change,
unsupported platform or Node below `22.18.0`, non-empty dependencies, changed
command, bad pin/digest, malformed bundle, path escape, extra/missing file,
noncanonical version or symlink/unexpected root entry. `verify --root "$ROOT"
--version VERSION` checks a retained version offline. Already installed
versions are never overwritten.

### Removal: keep or delete Goal state

Removing a version never deletes Goal state by default. Stop the host first,
then remove the explicit version directory:

```sh
node extensions/apps/goal/scripts/goal-dist.mts remove \
  --root "$ROOT" --version 1.0.0
```

Removal verifies the root contains only semver version directories and the
target version matches the exact allowlisted layout, closed manifest template
and file content hashes, then unlinks only those files and empty directories.
The root is removed only when it becomes empty. It never recursively deletes
an arbitrary path: a wrong directory, extra entry, missing/extra file,
symlink, mismatched manifest or modified content is refused and preserved.
Existing Goal state directories, the NXA executable and unrelated sessions
are untouched.

To explicitly delete verified Goal state as part of removal, pass private
state directories (or remove them later with `remove-data`):

```sh
node extensions/apps/goal/scripts/goal-dist.mts remove \
  --root "$ROOT" --version 1.0.0 --delete-data "$STATE"
node extensions/apps/goal/scripts/goal-dist.mts remove-data --dir "$STATE"
```

Data deletion validates every supplied directory before deleting anything:
it must be an absolute, canonical, private (`0700`), owner-owned directory
outside the installation root containing only a valid `goal.json`. Each
`writer.lock` is acquired with exclusive create (`wx`) before validation and
held through deletion, then released in `finally` on failure; an already
active/uncertain `writer.lock`, symlink, unexpected entry or overlapping path
fails closed, and validation of any later directory releases all acquired
locks without deleting code or data. Invalid, missing or unverified data is
never treated as disposable.

### Local measurements (macOS arm64, Node 22.23.1, 2026-12-28)

Against the fixed `measurement-no-container` signed multicall, one warm-up
and seven fresh installs of the paused Goal were timed from spawning the
installed host until the loopback provider consumed its first request;
RSS was sampled at that point (Node host plus its direct `nxa headless`
child, summed RSS, not PSS; includes the request fixture, not provider
latency).

| Measurement | Result |
| --- | ---: |
| Artifact `nxa-goal-1.0.0.json.gz` | 9,163 B |
| Installed logical bytes (5 files + manifest) | 28,209 B |
| Start to first loopback request, median | 70.29 ms |
| Node host RSS, median | 83,132,416 B (81,184 KiB) |
| Headless child RSS, median | 8,863,744 B (8,656 KiB) |
| Combined host + child RSS, median | 91,930,624 B (89,776 KiB) |

The artifact and installation add no bytes to the NXA binary and no Cargo or
Node package dependencies. The optional Node host remains a material
opt-in process cost; do not start it by default or assume one process per
Goal scales. Linux measurements were not run on this host.

## Use a configured model

Only `resume`, `recover` and `rotate` activate inference. They send the
objective and matrix to the selected provider and may incur usage charges. Use a trusted
host installation, executable and provider configuration. Use one private
directory per objective under an operator-owned parent outside all projects.
The host runs as your OS account; it is not a sandbox for third-party code.
Keep it and its inputs out of model-controlled command paths. Run the
following as the operator, never as a model-invoked tool.

Save this example as `selection.json`:

```json
{
  "objective": "Plan a short release check for CLI, Web and API.",
  "tests": [
    {"id": "smoke", "covers": ["cli", "api"]},
    {"id": "navigation", "covers": ["web"]},
    {"id": "provider", "covers": ["api"]}
  ],
  "maxTests": 2, "maxRuns": 4, "seconds": 600
}
```

```sh
STATE=$(mktemp -d "$HOME/nxa-goal.XXXXXXXX")
NXA="$PWD/target/debug/nxa"
CONFIG=/absolute/path/to/your/config.json
MODEL=your-configured-model-id
node extensions/apps/goal/host.mts "$STATE" /goal create selection.json
node extensions/apps/goal/host.mts "$STATE" /goal status
node extensions/apps/goal/host.mts "$STATE" /goal resume --allow-run "$NXA" "$CONFIG" "$MODEL"
```

`/goal` is local to this host. Existing Web and TUI command lists do not
change. The invocation binds one child, model, fresh session and remaining
budget. There is no `approve`, configuration update, install, tool, shell,
external workspace, history or arbitrary RPC action on the policy interface.
An older child missing `submit-read-only` is refused.

| Operator action | Result |
| --- | --- |
| `/goal create FILE` | Validate and persist one paused objective. Refuse replacement. No child. |
| `/goal status` | Read an atomic snapshot, even while another process owns the lock. A `running` record is the last intent, not a liveness check. |
| `/goal resume --allow-run NXA CONFIG MODEL` | Only from `paused`. Explicit foreground activation. The NXA and config paths must be absolute. |
| Type `/goal pause` or press Ctrl-C in the foreground host | Disarm follow-ups, acknowledge and let the current run settle. A verified or blocked result still wins. Resume explicitly in a fresh session. |
| Type `/goal cancel` or send SIGTERM to the foreground host | Revoke scheduling immediately, ask the owned run to cancel when identified, close the pipe, reap the child. A cancelled **Goal** need not have a confirmed cancelled **Run**. |
| `/goal cancel` in a separate invocation | Retire a non-completed objective only when the writer lock is free. A competing writer is refused. |
| `/goal recover --reviewed REQUEST --allow-run NXA CONFIG MODEL` | After manual reconciliation only. `REQUEST` is the latest charged request ID (Goal ID if none). A fresh session and request consume remaining budget. |
| `/goal rotate --reviewed REQUEST --allow-run NXA CONFIG MODEL` | Explicit context rotation only when blocked by a `limit-reached` outcome and a remaining slot exists. `REQUEST` is the latest charged request ID. Uses a fresh session, request and child; bounded history is retained and no grant or approval is transferred. |

Example output fields: `id`, `phase`, `deadline` (Unix milliseconds),
`runs` (charged slots), last `request`, `run`, `outcome` when known, a
`reason` for blocked decisions or the verified `selection`. Exit 0 for a
successful local command or verified activation, 2 for an activation that
returns paused/blocked/cancelled, 1 on command, state or transport error.
Inspect status after an interruption. No automatic background restart.

## Policy and state specification

- `goal.mts` is a pure policy. Input is a closed object, at most 16 KiB,
  with a nonblank objective up to 2,048 UTF-16 code units, 1–64 distinct
  tests, 1–32 coverage labels per test and IDs matching `[A-Za-z0-9_-]{1,64}`.
  `maxTests` is 1 through the number of tests; `maxRuns` is 1–16; `seconds`
  is 1–3,600 from creation, **including pauses**. The active deadline also
  uses a monotonic clock. Operator clock integrity is assumed across restart.
- Each normal round uses the same live session. One request may be pending.
  Only one validated task response with a correlated completed terminal and
  matching untruncated final snapshot is eligible. The SDK caps the answer
  at 8,192 UTF-16 code units, 4,096 events per run, 128 pre-reply observations
  and the v1 frame limit. Unknown events, tool use, approval, summary turns,
  retries with discarded drafts or unsupported continuations fail closed.
  No automatic context reset on exhaustion. A `limit-reached` outcome
  blocks; inspect and start a separately scoped objective if needed.
- Parse the entire answer as a JSON array of unique known IDs. Sort for
  comparison. Invalid text, unknown IDs or duplicates yield no evidence.
  Verify cardinality and the union of covered labels locally. A run ending
  `completed` without a passing answer supplies feedback, never a success
  flag. A repeated normalized selection (including repeated invalid answers),
  two further attempts without improving the best missing-label count plus
  excess test count, a non-completed terminal or exhausted slots stop work.
  Retry **only** a failed acceptance check within budget. No automatic retry
  of failed or ambiguous execution. A blocked decision does not prove
  infeasibility.
- Optional `maxTokens` (integer 1–10,000,000) is an **observed** per-turn
  accounting limit, not a reservation or hard cap. Use the final input +
  output sample for each single-turn result; provisional samples and cache
  counters are never added and unknown counters stay unknown. Missing counts,
  including unresolved attempts, block further work under this limit. Above
  the limit, block even a valid selection. A valid result at exactly the limit
  can finish. A request can overshoot. There is no price or hard spend
  guarantee; hard-budget fields are rejected by the closed spec (never treated
  as supported), and callers needing hard accounting must refuse to launch.
  Estimated token counts are never presented as a spend guarantee.
- `host.mts` is the trusted adapter; `state.mts` owns publication. `goal.json`
  v1 is `{version,id,spec,deadline,phase,attempts}`. Each attempt is
  `{request,session,run?,outcome?,tokens?,selection?}`. Store only the spec,
  identities, bounded counters, normalized candidate IDs and dispositions.
  No response transcript, credentials, approval or grant is serialized.
  Unknown versions and inconsistent verified answers are refused. A future
  migration must read old state explicitly, validate under the old rules,
  write a new version atomically and leave activation disarmed.

### Versioned coding-goal acceptance evidence (version 1)

The `/goal` selection example above remains the active bounded pilot and is
unchanged. The separate evidence envelope in `evidence.mts` specifies how a
future coding goal binds deterministic verification results without allowing a
model or a reviewer to assert success:

```json
{"version": 1, "project": "nxa", "revision": "abc123",
 "checks": [{"id": "tests", "verifier": "cargo-test"}]}
```

Each host-observed runtime tool outcome carries the closed binding
`{project, revision, verifier, run, call, status, effect, evidence, truncated}`.
A required check passes only when an observation matches the criteria's exact
project and revision, names the check's verifier, has valid run and call IDs,
and reports `status: "Succeeded"`, `effect: "KnownApplied"`,
`evidence: "HostObserved"` and `truncated: false`. Missing, stale
(project/revision/verifier mismatch), model-asserted (`ModelReported` or
plugin/uncertain evidence), denied, unknown-effect and truncated results fail
closed. Criteria version 1 is closed: unknown versions or fields, duplicate
check IDs, empty/oversized lists, more than 64 observations or 32 reviews are
rejected.

Review records bind
`{project, revision, run, checkId, verdict, authorization:{grant, reviewer}}`
to a known check and accept only `pass` or `fail` with a live, separately
issued review grant from the host's authorized grant list. A positive review
never overrides a missing check, an interrupted verification, or a failed
required deterministic check; unauthorized or stale reviewer grants fail
closed. No reviewer opinion or model completion claim is accepted as execution
evidence. The current selection example, recovery flow and `goal.mts` policy
are not replaced by this envelope.

### Recovery protocol

One writer holds an exclusive `writer.lock` across the activation. Save
each checkpoint to a new 0600 sibling, sync, rename and sync the parent.
Refuse symlinked state, non-private directories and records over 128 KiB.
These measures target accidental contention and interrupted local writes;
they do not authenticate files against a hostile account or provide
distributed fencing. Do not place state on a shared filesystem.

| Last durable point | What is known | Allowed next step |
| --- | --- | --- |
| Paused before dispatch | No pending attempt from this activation | Explicit grant to resume |
| Charged intent, no run ID | Dispatch may or may not have occurred | Stop, inspect; no retransmit |
| Run ID recorded, no validated terminal/snapshot | Child, provider or operation may have progressed | Stop; never infer success, failure or rollback |
| Accepted evidence published | Candidate and counters are available to recompute the decision | Completed/blocked/cancelled stay stopped. A paused objective needs new consent |
| Lock left or write/sync failure | Publication or ownership uncertain | Establish owner exit and inspect state; do not automatically steal or repair |

1. Stop the old activation. Confirm the owner and its child are gone using
   independent process evidence. PID alone can be reused. Inspect
   `writer.lock`, the selected `goal.json`, any checkpoint remnants and
   provider/effect records. Never promote a staging file by guessing.
   Only after confirming ownership has ended may the operator remove a
   stale lock in that private directory.
2. Distinguish conversation restore (manual runtime history), Goal restore
   (read-only state), execution reconciliation (what happened), replay
   (not performed) and authorization (fresh grant). The pilot uses an
   ephemeral conversation and cannot query a dead child's snapshot. Unknown
   outcomes stay unknown; account for possible provider usage. If effects
   cannot safely be separated from new work, retire the Goal.
3. For an explicitly reviewed, still-budgeted `running` or `interrupted`
   text-planning objective, run `recover` with the exact review ID and
   fresh model authorization. It submits the constraints anew, without
   replaying a tool, reinstating an approval or refunding the old attempt.
   The old record remains in the bounded history. Never execute saved
   objective text as a command. A blocked objective whose last outcome is
   `limit-reached` may instead use explicit `rotate --reviewed REQUEST` with
   a remaining attempt slot: it starts a fresh session, request and child,
   retains only the bounded attempt/selection history and transfers no grant,
   approval or context. Exhausted slots and stale review IDs fail closed.

### Extension beyond the pilot (proposed)

For coding goals, acceptance should bind evidence to the exact project,
revision, run, call, verifier version and artifact digest. Require
host-observed successful, complete results with known effects, not a
model's statement about test output. Any verification command must go
through ordinary runtime tool admission, scope, sandbox and approval. An
independent review run uses a separate grant and budget; model-assisted
judgment is explicitly labeled and cannot waive deterministic checks.
On context exhaustion rotate only with user-authorized bounded evidence
and fresh grants. Add per-turn accounting and reserved spend before
supporting hard token/currency caps. See [task 20](../../../docs/tasks/20-extensibility.md)
for prerequisites.
