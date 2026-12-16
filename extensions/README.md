# Goal: an optional application-level extension

**Experimental, trusted local application.** This is the executable example
for [design 17](../docs/design/17-extensibility.md). It uses only the
[documented stdio profile](../docs/contracts/07-extension-control.md).
It is independent of command-tool manifests in `plugins/`. Do not import it
as a tool. Nothing discovers it at NXA startup.

The example solves a concrete planning problem: given tests and the labels
they cover, ask a model to select at most *k* tests covering **all** labels.
If a completed run returns an incomplete plan, the policy can request
another run with verified feedback. The answer must be a valid cover. This
proves selection against the operator's matrix, **not** that the tests ran,
that the matrix is accurate or that the answer is globally minimal.

## Experimental interfaces and tests

The new `protocol/v1.schema.json` is the revision-1 schema for the experimental
scoped adapter; `scripts/generate-types.mjs` deterministically produces
`sdk/protocol.generated.mts` (run it only after schema changes). The
`extensions/sdk/validate.mts` validator is used by `sdk/http.mts`, a
browser-compatible fetch/SSE adapter with no Node imports and no operator
bearer access. `manifest.mts` validates a closed, statically reviewed
manifest/command registry; `evidence.mts` binds deterministic goal evidence
to project, revision, verifier, run and call. These are test-backed building
blocks, not an activated extension loader or a shipped shared-control API.

## Run offline tests

POSIX reference host, tested on macOS arm64 with Node 22.23.1. No npm
install, package publishing, live credentials or network service required.
From the repository root, run sequentially:

```sh
cargo build --locked --offline -p nxa-cli
node --test extensions/*.test.mts
```

Set `NXA_TEST_BINARY` to an absolute integrated `nxa` path to test another
build. The integration fixture starts a loopback-only Chat Completions
provider, a real Node host and the real `nxa headless --stdio` child with
a disposable profile. `protocol.test.mts` also reads the Rust wire fixtures.
If TypeScript and Node types are already available, check with
`tsc --noEmit --strict --target es2022 --module nodenext --allowImportingTsExtensions --types node extensions/*.mts extensions/sdk/*.mts`.

## Use a configured model

Only `resume` and `recover` activate inference. They send the objective and
matrix to the selected provider and may incur usage charges. Use a trusted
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
node extensions/host.mts "$STATE" /goal create selection.json
node extensions/host.mts "$STATE" /goal status
node extensions/host.mts "$STATE" /goal resume --allow-run "$NXA" "$CONFIG" "$MODEL"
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
- Optional `maxTokens` (integer 1–10,000,000) is an **observed** limit, not
  a reservation. Use the final input + output sample for each single-turn
  result. Never add provisional samples or count cache counters twice.
  Missing counts, including unresolved attempts, block further work under
  this limit. Above the limit, block even a valid selection. A valid result
  at exactly the limit can finish. A request can overshoot. No price or
  hard spend guarantee exists. Do not launch when hard accounting is needed.
- `host.mts` is the trusted adapter; `state.mts` owns publication. `goal.json`
  v1 is `{version,id,spec,deadline,phase,attempts}`. Each attempt is
  `{request,session,run?,outcome?,tokens?,selection?}`. Store only the spec,
  identities, bounded counters, normalized candidate IDs and dispositions.
  No response transcript, credentials, approval or grant is serialized.
  Unknown versions and inconsistent verified answers are refused. A future
  migration must read old state explicitly, validate under the old rules,
  write a new version atomically and leave activation disarmed.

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
   objective text as a command.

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
supporting hard token/currency caps. See [task 20](../docs/tasks/20-extensibility.md)
for prerequisites.
