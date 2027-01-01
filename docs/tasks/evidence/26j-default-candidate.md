# Task 26J — default-package signed candidate acceptance

**Status:** accepted for Task 26J code/task purposes on local macOS arm64 at
commit `3a54137bb3a89d3f1ef457e1c0a6fbf9053f0de9` (2027-01-02). Both default
variants omit Container, pass the strict `1,474,560`-byte gate and passed the
pinned-digest external matrix. The final independent security and permissions
review (Claude Opus 5.5 via Kiro CLI, read-only, max effort) found no blocking
code defect; evidence conditions C1/C2 are closed by this record and the
medium condition C3 is tracked for 26L/26M. This is not a Linux/Windows,
release-signing, mounted-minimal-image or release-freeze result; 26K–M remain
open.

## Baseline and provenance

- Candidate revision: `3a54137bb3a89d3f1ef457e1c0a6fbf9053f0de9`.
- `git status --porcelain` was empty at acceptance before this evidence
  update. At build time the worktree differed from `becc3318` only by the
  packaging change now committed as `3a54137b`; the candidate was built from
  those two inputs.
- `git diff --name-only becc3318..3a54137b` contains no Rust, JavaScript,
  TypeScript, Swift or Cargo/lockfile changes. It changes documentation,
  packaging/install scripts and release tests
  (`scripts/package-macos-dmg.sh`, `scripts/package-release.py`,
  `scripts/install.sh`, `scripts/test-release.py`). The built feature sets match
  `scripts/package-macos-dmg.sh` at `3a54137b`, so the pinned payloads correspond
  to the clean check-in's binary sources and packaging defaults.
- Built 2027-01-02 in `dist/26j-default.atKMP5` with the existing local Swift
  VFS overlay, esbuild 0.28.2, `release-package` profile, HFS+ ULMO repacking and
  ARM64 BCJ settings:

```sh
OUT=$(mktemp -d dist/26j-default.XXXXXX) # dist/26j-default.atKMP5
export CARGO_NET_OFFLINE=true
export SWIFTC="$PWD/dist/26low.pRlpuX/swift-fresh-overlay/swiftc"
export NXA_ESBUILD="$PWD/target/nxa-build/node_modules/@esbuild/darwin-arm64/bin/esbuild"
sh scripts/package-macos-dmg.sh --variant full "$OUT"
sh scripts/package-macos-dmg.sh --variant core-minimal "$OUT"
```

## Signed artifacts

Both app bundles passed `codesign --verify --deep --strict`; both images passed
`hdiutil verify`. These are locally ad-hoc-signed macOS arm64 artifacts;
release signing and publishing are not done here.

| Variant | Features | Signed payload | Payload SHA-256 | Repacked DMG | DMG SHA-256 | Strict gate |
| --- | --- | ---: | --- | ---: | --- | --- |
| Full | `tui,web,app,session-tasks-internal` | 4,557,568 B | `376487daacc2b2255289664536f012338930bb9a407bc618f25b717f7bb417e7` | 1,442,882 B | `cc0db7eb7c35851991911f7e0c718c23842cf45fdcef7ba45ae8d1e280371274` | Passed; 31,678 B below limit |
| Core/Server-minimal | `session-tasks-internal` | 3,323,616 B | `4bb5fcf6d46ef4766431d01198652ad7fde4c302fae0726c5fdd29e2307776ac` | 1,045,722 B | `31564588e933a60f0feefae80006be4e49e5faeabffd89b10aa20cc90217005c` | Passed; 428,838 B below limit |

`--execution container` is explicitly refused by both default builds.
Container source, tests and explicit feature builds remain for Task 29.

## Pinned-digest verification

Commands re-run serially against the signed payloads inside the installed app
bundles (each exited 0):

```sh
FULL="$PWD/dist/26j-default.atKMP5/full/nxa.app/Contents/Resources/nxa"
MIN="$PWD/dist/26j-default.atKMP5/core-minimal/nxa.app/Contents/Resources/nxa"
FS=376487daacc2b2255289664536f012338930bb9a407bc618f25b717f7bb417e7
MS=4bb5fcf6d46ef4766431d01198652ad7fde4c302fae0726c5fdd29e2307776ac

python3 -B extensions/reference-host/host.py "$FULL" \
  --digest "$FS" --failures --transfer
python3 -B scripts/check-peer.py "$FULL"
python3 -B scripts/check-peer-history.py "$FULL" "$FS"

python3 -B extensions/reference-host/host.py "$MIN" \
  --digest "$MS" --failures --transfer
python3 -B scripts/check-peer.py "$MIN"
python3 -B scripts/check-peer-history.py "$MIN" "$MS"

python3 -B extensions/reference-host/variants.py \
  --minimal "$MIN" --full "$FULL" \
  --expected-minimal "$MS" --expected-full "$FS"

sh scripts/check-macos-dmg.sh \
  "$PWD/dist/26j-default.atKMP5/full/nxa-macos-arm64.dmg"
```

Results:

- `host.py --digest ... --failures --transfer`: both signed payloads passed all
  25 scenarios: `limits`, `runtime`, `memory-rag`, `auto-review`,
  `approval-allow-deny`, `tools`, `dynamic-tool`, `provider-execution`,
  `tracked-allow`, `tracked-deny`, `tracked-bad-ack`, `bundled-host`,
  `no-peer`, `external-profile`, `built-in-parity`, `supervisor`,
  `multi-agent`, `plugin-v2`, `independent-client`, `approval-timeout`,
  `approval-malformed`, `approval-disconnect`, `approval-revoked`,
  `composition-revoked` and `transfer`.
- `scripts/check-peer.py`: transport isolation, negotiation, concurrent
  callbacks, cancellation and deadline passed on both payloads.
- `scripts/check-peer-history.py`: all 16 saved-revision cases passed on both
  payloads and verified the exact payload digest before each launch.
- `variants.py`: both payloads matched their pinned digests and differed; CLI,
  headless peer handshake, loopback API, disabled-surface and Full-surface
  checks passed.
- `scripts/check-macos-dmg.sh` (Full): strict mount/copy signatures, mounted
  CLI/Server/TUI/Headless offline workflows, multicall approval/restore/plan/
  persistence checks and both core coding workflows passed.
- Direct checks: `codesign --verify --deep --strict` passed for both app
  bundles; `hdiutil verify` reported valid checksums for both DMGs.

## Source and packaging checks

Run on the clean acceptance head (`3a54137b`) before this evidence update:

| Check | Result |
| --- | --- |
| `cargo fmt --all -- --check` | passed |
| `cargo test --release --locked --offline -p nxa-server --lib server::peer` | 40 passed, 0 failed |
| `cargo clippy --locked --offline -p nxa-server -p nxa-headless -p nxa-runtime -p nxa-extensions --all-targets -- -D warnings` | passed |
| `python3 -B scripts/check-peer-contract.py` | PASS: 76 cases, 5 negotiation, 9 ready checks |
| `python3 -B -m unittest discover -s extensions/reference-host/tests -p 'test_*.py' -q` | 19 passed (Python 3.13) |
| `/usr/bin/python3 -B -m unittest discover -s extensions/reference-host/tests -p 'test_*.py' -q` | 19 passed (Python 3.9.6) |
| `python3 -B scripts/test-release.py` | 36 passed |
| `sh -n scripts/package-macos-dmg.sh scripts/install.sh scripts/check-macos-dmg.sh` | passed |
| `git diff --check` | passed |

## Final security and permissions review

Independent read-only review by **Claude Opus 5.5** through **Kiro CLI 3.14.0**
(`--effort max`, `--workspace-trust untrusted`, tools restricted to
`fs_read,grep,glob`), orchestrated by DeepSeek V4.1 Flash on 2027-01-02.
The reviewer read the task/contracts, evidence and source statically and did
not modify files or run commands.

**Verdict: PASS WITH CONDITIONS** — no code defect blocks 26J acceptance.
Conditions C1/C2 are closed by this record; C3 is a tracked condition for
26L/26M.

### Conditions

- **C1 — closed (evidence).** The pinned-digest commands, flags, scenario list
  and output for payloads `376487da…` and `4bb5fcf6…` are recorded above and in
  the [default-package measurements](../../measurements.md#task-26j--default-packages-omit-container).
  [The historical J.5C candidate](26j-candidate.md) is marked superseded.
- **C2 — closed (provenance).** Clean-tree HEAD `3a54137b`, the
  `becc3318..3a54137b` diff showing no binary-source changes, and matching
  packaging feature defaults are recorded above.
- **C3 — tracked (Medium, 26L/26M).** The operator bearer can be reached by a
  peer-provider launch under Unrestricted mode: `crates/nxa-server/src/cli.rs`
  reads `--auth-token-env` with `std::env::var` without removing the variable;
  `crates/nxa-tools/src/exec/native.rs` spawns native commands without clearing
  the inherited environment; `crates/nxa-server/src/server/peer.rs` restricts
  only the tools role to Strict. Under an explicit
  `--peer-runtime --permission-mode unrestricted` launch with a
  `provider.stream.v1` binding, peer-supplied model output can trigger
  `host_exec` and read the bearer. The peers themselves are spawned with a
  cleared environment. This is non-blocking for 26J because Unrestricted
  explicitly removes approval and scoped extension sessions are already refused
  there, but it conflicts with "never give an extension the operator bearer"
  and must be resolved in 26L/26M. Minimal remediation options: refuse peer
  runtime under Unrestricted, or remove the bearer from the environment that
  native commands inherit, with a regression test; the Linux VM Unrestricted
  check must include bearer inheritance.

### Non-blocking findings carried forward

- **Low (profile ceiling):** `crates/nxa-server/src/server/peer/composition.rs`
  sets host and caller `allowed_tools` to the peer's own list, so the external
  profile's tool ceiling does not narrow it further; safety relies on forced
  `read_only`/`delegate:false` and intersection with registered session tools.
  Derive the host ceiling from the pinned session registry in 26L.
- **Low (audit accuracy):** `crates/nxa-runtime/src/runtime.rs` consumes the
  permit and records `allowed-provider` before a post-`ToolStarted` refusal
  check, so a refused call can carry an allowed audit record; execution still
  fails closed. Correct the ordering in 26L.
- **Low (executable trust):** `crates/nxa-server/src/server/peer/transport.rs`
  checks mode bits and canonical path but not file owner, writable ancestors or
  check-to-spawn races; acceptable for the test peer, descriptor-relative checks
  remain Task 27 production-host work.
- **Low (Linux packaging intent):** `scripts/package-release.py` and
  `scripts/install.sh` build with `--no-default-features` plus only
  `session-tasks-internal`, dropping `tui`/`web`/`app` from those packaging
  paths; confirm intended release variant behavior in 26L.

### Verified controls (static review)

- No default peer activation: dedicated peer server starts only with
  `--peer-runtime` as first argument and requires bearer, real tools and
  `--tools-root`; only the peer install path installs extension control and
  delegated decisions.
- Scoped routes: `/extensions/v1/` is unavailable on the dedicated server;
  `/peer/operator/*` is routed after bearer authentication; peer sessions are
  pinned to the configured project/provider/model and scoped sessions are
  refused under Unrestricted.
- Peer process launch: absolute canonical executable outside the project, not
  group/world-writable, cleared environment, `/` working directory, private
  socketpair.
- Negotiation/framing: bounded revisions/capability IDs, unknown required IDs
  refused, one role per binding, at most 5 bindings, distinct installations,
  controller-only increasing requests, fresh callback challenges, late/foreign
  results rejected.
- Revocation, approval delegation, modes/profiles, restore/checkpoint,
  `transport.check.v1`, bundled-host launcher and Container omission/refusal
  were checked against the contract and source; `transport.check.v1` opens no
  store and grants no runtime authority; bundled-host discovery reads only an
  explicit canonical trusted directory with owner/mode/size/digest validation.
- Signature seal: the `files2` `hash2` entries for `Resources/nxa` in both
  bundles' `CodeResources` decode to the pinned payload digests.

### Evidence boundary

The model review was static read-only; shell execution was denied, so it could
not hash artifacts, run signatures/tests/matrix or diff commits itself. Those
checks were independently run by the orchestrator and recorded above. The
reviewer did not inspect all `ExtensionControl` internals,
`CheckpointTracker`, transfer/supervisor internals, the stdio v1 decoder,
sandbox profiles, Swift launcher or TUI container handling. This record is
local macOS arm64 only.

Still open for **26K**: per-row records, offers larger than the controller's,
independent child-concurrency quota, old-session Plugin v2 advertisement,
PID-reuse-safe process reaping and production storage.

Still open for **26L**: minimal-DMG mounted workflows, TUI refusal of
`--execution container` in Full, Unrestricted Linux VM check including bearer
inheritance, Development-sandbox environment visibility, stalled/crashing/
incompatible peers, Linux/Windows, and the findings above.

Still open for **26M**: release signing (artifacts are ad-hoc signed), Container
extraction/restoration record, final artifact re-verification and release
freeze.

## Acceptance record

- **26J scope:** accepted on local macOS arm64 candidate `3a54137b`; both
  default variants pass the strict gate and the pinned-digest matrix; final
  security/permissions review conditions C1/C2 are closed and C3 is tracked.
- **Sign-off:** independent security/permissions reviewer — Claude Opus 5.5
  (Kiro CLI, read-only, max effort), verdict `PASS WITH CONDITIONS` with C1/C2
  closed and C3 tracked; follow-up read-only verification pass (effort high)
  confirmed C1/C2 closure and acceptance wording with verdict `PASS`. Verification
  and record preparation — DeepSeek V4.1 Flash (orchestrator), 2027-01-02.
- **Not claimed:** 26K/26L/26M acceptance, Linux/Windows support, mounted
  minimal-image smoke, release signing/publishing or `0.7.0` freeze. Any later
  binary change invalidates these pinned digests and requires rebuilding,
  repinning and rerunning the matrix. 26M must record the default Container
  omission and Task 29 restoration in the extraction list.
