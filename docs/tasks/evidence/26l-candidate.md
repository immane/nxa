# Task 26L.7–L.8 — final candidate, variants and pinned-digest matrix

**Status:** final local Task 26L candidate built and verified from clean commit
`64a35c3fedf316e2ad7571bbe35e09f536c43b7f` (2027-01-02). Both macOS arm64
default variants pass `codesign --verify --deep --strict`, `hdiutil verify`,
the strict `< 1,474,560`-byte DMG gate, mounted-image checks and the
pinned-digest 26-scenario matrix. Linux final archive verified on the Linux VM;
Windows native evidence is in [26l-windows.md](26l-windows.md). Release signing,
publishing and 26M freeze remain open; all macOS artifacts here are locally
ad-hoc signed.

## Final artifacts

Clean worktree at `64a35c3f`; build logs local `dist/26l-final-build.log`,
`dist/26l-final-macos.log`, `dist/26l-linux/docker-final-build.log` (ignored).
macOS build used the existing local Swift VFS overlay
`dist/26low.pRlpuX/swift-fresh-overlay/swiftc`, esbuild 0.28.2
`target/nxa-build/node_modules/@esbuild/darwin-arm64/bin/esbuild`,
`release-package` profile, macOS 26.3.1 (`25D771280a`), SDK 26.2, rustc/cargo
1.99.0 (`rustc 1.99.0 (b940084d7 2026-09-28)`) and `CARGO_NET_OFFLINE=true`:

```sh
OUT="$PWD/dist/26l-final-64a35c3f"
export CARGO_NET_OFFLINE=true
export SWIFTC="$PWD/dist/26low.pRlpuX/swift-fresh-overlay/swiftc"
export NXA_ESBUILD="$PWD/target/nxa-build/node_modules/@esbuild/darwin-arm64/bin/esbuild"
sh scripts/package-macos-dmg.sh --variant full "$OUT"
sh scripts/package-macos-dmg.sh --variant core-minimal "$OUT"
```

Provenance deltas relative to the clean Cycle 1 commit:

```sh
$ git diff --name-only 7f2d3eb3..dd1364d1
crates/nxa-server/src/server/peer/transport.rs
$ git diff --name-only dd1364d1..64a35c3f
docs/tasks/evidence/26l-linux.md
docs/tasks/evidence/26l-regression.md
docs/tasks/evidence/26l-windows.md
extensions/reference-host/fixtures/transfer.json
extensions/reference-host/host.py
scripts/check-linux-unrestricted.py
```

`dd1364d1` adds `#[cfg(test)]` transport failure tests only (no non-test
product source change); `dd1364d1..64a35c3f` contains docs, the reference-host
Linux portability harness/fixture and the new Linux check script, with no
`crates/` or `packaging/` product source changes.

| Platform / variant | Features | Payload bytes | Payload SHA-256 | Artifact bytes | Artifact SHA-256 | Gate |
| --- | --- | ---: | --- | ---: | --- | --- |
| macOS Full | `tui,web,app,session-tasks-internal` | 4,557,568 | `e9ae0b257013f8dca4bd3b4cd95f06bb34e79e4f02ee6c646e1a0a0122c9b8d4` | DMG 1,443,242 | `6a34d6d91342163add0943edc83a91ad8e00386d2619fa66ff78e6798d86decf` | Pass; 31,318 B below |
| macOS Core/Server-minimal | `session-tasks-internal` | 3,323,632 | `f8ac5fa4dd36fac87cb3570f9b32ef07865521ad5604574a2c0dacd97b03b1d6` | DMG 1,046,042 | `016dd3354cfb3cdf272ad731d5123cdffd7471d0cfb52323bceea75a1e55fe63` | Pass; 428,518 B below |
| Linux Full archive (`x86_64-unknown-linux-gnu`) | `tui,web,app,session-tasks-internal` | 5,751,808 | `7e94c18fa779f9e62b6871f3c7f580fa0c53d4f95d2378ebbd261c62469bc72b` | tar.gz 2,593,984 | `a756d1b0575cb5d888500daf463d75430affbdce3b4d71c3e69d974b0684f16b` | Release archive; installed/checked |

- macOS Full launcher links AppKit/WebKit; minimal launcher links only
  `/usr/lib/libSystem.B.dylib` (no AppKit/WebKit). `package-variant.txt`
  records the exact feature sets.
- Linux archive manifest records clean source `64a35c3f`, `source_dirty:false`,
  `rustc/cargo 1.101.0`, profile `release-linux-package`. It was verified and
  installed to a path with spaces on the Linux VM as user `nxa`;
  `check-release-cli.py` and `check-unix-sessions.py` passed. The payload
  SHA-256 is identical to the Linux VM payload that passed the full Linux
  runtime/sandbox/peer matrix in [26l-linux.md](26l-linux.md).
- Windows package evidence [26l-windows.md](26l-windows.md) was built at
  `dd1364d1`. `dd1364d1` adds only test-only transport tests under
  `crates/`, and `dd1364d1..64a35c3f` changes only docs, reference-host
  harness files and the new Linux check script; no Windows product or
  `packaging/` source changed between `7f2d3eb3` and `64a35c3f`, so the Windows
  product sources are identical.

## Verification executed on the final macOS artifacts

```sh
OUT="$PWD/dist/26l-final-64a35c3f"
FULL="$OUT/full/nxa.app/Contents/Resources/nxa"
MIN="$OUT/core-minimal/nxa.app/Contents/Resources/nxa"
FS=e9ae0b257013f8dca4bd3b4cd95f06bb34e79e4f02ee6c646e1a0a0122c9b8d4
MS=f8ac5fa4dd36fac87cb3570f9b32ef07865521ad5604574a2c0dacd97b03b1d6

codesign --verify --deep --strict "$OUT/full/nxa.app"
codesign --verify --deep --strict "$OUT/core-minimal/nxa.app"
hdiutil verify "$OUT/full/nxa-macos-arm64.dmg"
hdiutil verify "$OUT/core-minimal/nxa-macos-arm64.dmg"
sh scripts/check-macos-dmg.sh "$OUT/full/nxa-macos-arm64.dmg"

python3 -B extensions/reference-host/variants.py \
  --minimal "$MIN" --full "$FULL" \
  --expected-minimal "$MS" --expected-full "$FS"
python3 -B extensions/reference-host/host.py "$FULL" --digest "$FS" --failures --transfer
python3 -B extensions/reference-host/host.py "$MIN" --digest "$MS" --failures --transfer
python3 -B scripts/check-peer.py "$FULL"
python3 -B scripts/check-peer.py "$MIN"
python3 -B scripts/check-peer-history.py "$FULL" "$FS"
python3 -B scripts/check-peer-history.py "$MIN" "$MS"
python3 -B scripts/check-peer-contract.py
python3 -B crates/nxa-tui/tests/core_workflow.py "$FULL" --multicall
python3 -B crates/nxa-tui/tests/core_workflow.py "$MIN" --multicall
```

Pinned DMG-to-payload linkage (mounted read-only into temporary mountpoints,
hash `nxa.app/Contents/Resources/nxa`, detach):

```sh
for v in full core-minimal; do
  work=$(mktemp -d ".../dmg-hash.XXXXXX"); mount="$work/$v"; mkdir "$mount"
  hdiutil attach -readonly -nobrowse -mountpoint "$mount" \
    "dist/26l-final-64a35c3f/$v/nxa-macos-arm64.dmg" >/dev/null
  shasum -a 256 "$mount/nxa.app/Contents/Resources/nxa"
  hdiutil detach "$mount" >/dev/null
done
# Full mounted payload: e9ae0b257013f8dca4bd3b4cd95f06bb34e79e4f02ee6c646e1a0a0122c9b8d4
# Minimal mounted payload: f8ac5fa4dd36fac87cb3570f9b32ef07865521ad5604574a2c0dacd97b03b1d6
```

Minimal DMG mount/copy/disabled-surface commands (no `check-macos-dmg.sh`,
which runs TUI suites unavailable in minimal):

```sh
work=$(mktemp -d ".../nxa-min-dmg.XXXXXX"); mount="$work/mount"
mkdir "$mount" "$work/install with spaces"
hdiutil attach -readonly -nobrowse -mountpoint "$mount" \
  "$OUT/core-minimal/nxa-macos-arm64.dmg" >/dev/null
test "$(readlink "$mount/Applications")" = /Applications
codesign --verify --deep --strict "$mount/nxa.app"
cp -R "$mount/nxa.app" "$work/install with spaces/"
hdiutil detach "$mount" >/dev/null
app="$work/install with spaces/nxa.app"
codesign --verify --deep --strict "$app"
nxa="$app/Contents/Resources/nxa"
"$nxa" --version
"$nxa" tui >/dev/null 2>"$work/tui.err"; echo "rc=$?" # rc=2, stderr "nxa tui: unavailable in this build"
python3 -B scripts/check-unix-sessions.py "$nxa"
python3 -B crates/nxa-tui/tests/core_workflow.py "$nxa" --multicall
```

All commands exited 0 except the intentional disabled-TUI refusal (rc=2):

- Both App signatures and both DMG checksums passed; mounted payload hashes
  match the pinned digests above. Both DMGs are below the strict gate with
  31,318 B (Full) and 428,518 B (minimal) headroom.
- Full DMG `check-macos-dmg.sh`: mounted-image install, strict signatures,
  offline CLI/Server/TUI/Headless workflows and multicall approval/restore/
  plan/persistence checks passed.
- Minimal DMG mounted/copied checks: `/Applications` symlink, mounted and
  copied app strict signatures, extraction to a path with spaces, CLI version,
  explicit `nxa tui: unavailable in this build` (exit 2), explicit Server
  `web client unavailable in this build` startup alongside API/Headless core
  workflows, and `check-unix-sessions.py` passed; minimal `core_workflow.py
  --multicall` (Server + Headless) passed. `variants.py` confirmed minimal
  CLI/headless/API surfaces, explicit disabled TUI/Web failures,
  `app = ["web"]` manifest check, distinct pinned payloads/digests and Full
  CLI/headless/API/TUI/embedded-Web surfaces.
- Disabled App behavior: minimal launcher links only `/usr/lib/libSystem.B.dylib`
  (no AppKit/WebKit), Full launcher links AppKit/WebKit; `app = ["web"]`
  manifest regex passes. This is build-construction evidence; interactive
  App/Finder launch is not automated here.
- TUI container refusal in Full default build (no `container` feature): PTY
  run of `nxa tui --execution container --tools-root <ws> --gateway-image
  example/gateway@sha256:<64 zeros> --container-image example/workload@sha256:<64 zeros>`
  exited 1 with:
  `nxa-tui failed: stdio backend failed to start: child startup failed:
  container execution is not enabled in this build; rebuild nxa-headless with
  --features container`. (Without TTY the same command stops earlier at the
  stdio-backend TTY requirement.)
- Development-sandbox environment visibility:
  `python3 -B scripts/check-development-env.py "$FULL"` (macOS) and the same
  script on the Linux VM both printed `Development sandbox environment
  isolation: PASS`: `host_exec /usr/bin/env` tool finished `Succeeded` and
  returned real `PATH=…` output while `TEST_OPERATOR` and
  `NXA_DEVELOPMENT_MARKER` were absent. The checked property is absence of the
  two markers plus positive real env output, not an assertion about the exact
  full environment set.
- Reference Host pinned-digest matrix: all **26 scenarios passed on both
  Full and minimal payloads** (including `unrestricted-env`, strengthened
  `external-profile`, approval faults, provider/remote cancellation, plugin v2,
  bundled host and transfer).
- `check-peer.py` transport isolation/negotiation/callbacks/cancellation/deadline:
  PASS on both payloads. `check-peer-history.py`: 16 cases PASS on both with
  exact payload digests. Peer contract: PASS (76 cases, 5 negotiation, 9 ready
  checks). Server/Headless `core_workflow.py`: PASS on both payloads.

## Cross-platform and regression evidence

- [26l-cycle1.md](26l-cycle1.md): C3 bearer child-environment fix, approval
  audit staging, native Linux/macOS archive feature fixes, profile fixture
  strengthening; independent Opus 5.5 review PASS after evidence condition.
- [26l-regression.md](26l-regression.md): local macOS peer failure/lifecycle
  and client/mode regression (server 183/204, headless 9/61, backpressure 5,
  TUI 496, CLI 11, Web Node 281, Reference Host 19, transport/history/contract,
  stage3/core workflow).
- [26l-linux.md](26l-linux.md): Ubuntu 26.04 x86_64 KVM VM; Unrestricted check
  with no sandbox helpers; bubblewrap 0.11.1 sandbox/release workflows;
  core_workflow, linux_release_tasks, stage3_parity, input_pressure, host
  matrix 26, history 16, peer transport, test-release 37; Linux final archive
  provenance above. The VM ran the committed `host.py`/`transfer.json` hashes
  (`c356bed3…` / `76b420ca…`); final archive row is the one above.
- [26l-windows.md](26l-windows.md): Windows 11 x64 native tests, portable
  package build/checks, explicit platform failures and feature variants.
- New `scripts/check-development-env.py` (macOS + Linux PASS) and
  `scripts/check-linux-unrestricted.py` (Linux no-bwrap PASS) provide
  repeatable sandbox/Unrestricted environment checks.
- Cycle-1 baseline tests: test-harness Linux portability fixes are recorded in
  `host.py`/`transfer.json`/`scripts/check-linux-unrestricted.py`; no non-test
  product Rust source changed after `7f2d3eb3` (`dd1364d1` adds test-only
  transport tests; `64a35c3f` is docs/tooling/harness only).

## Boundaries and remaining work

- Local ad-hoc signing only; no release signing/publishing or 26M freeze.
- Windows interactive WebView2/MXC first-run GUI and opt-in MXC release-asset
  test remain unrun per [26l-windows.md](26l-windows.md).
- Web client verification is server API + embedded HTML + Web Node unit tests;
  no live browser GUI session was run in 26L. TUI and CLI Unrestricted rows use
  shared backend/unit evidence as labelled in [26l-regression.md](26l-regression.md).
- macOS signed-App/Finder launch acceptance was not run for Full or minimal
  (minimal App Finder launch would run the bare-server launcher); automated
  launcher link/feature checks above are the evidence boundary.
- Unrestricted still intentionally allows OS-user access. C3 removes bearer
  inheritance from native **children only**; under Unrestricted a provider
  peer's model output can still obtain the bearer from the parent server
  process with `cat /proc/$PPID/environ` on Linux (same-user parent environment
  read); the same-user `ps -E`/`KERN_PROCARGS2` read on macOS was not tested in
  26L. Do not treat C3 as protecting against deliberate same-user inspection.
- Any later binary change invalidates these pinned digests and requires
  rebuilding, repinning and rerunning the matrix; final release artifacts and
  26M sign-off remain open.

## Independent review and acceptance

Independent read-only review by **Claude Opus 5.5** through **Kiro CLI 3.14.0**
(`--effort high`, untrusted workspace, read-only tools) on 2027-01-02:
**PASS WITH CONDITIONS** (no blocking code defect). Required evidence/wording
corrections were applied to this record: DMG-to-mounted-payload hashes,
minimal-DMG commands and both-variant core workflow invocation, Full TUI
container refusal and Development environment-isolation probes, honest
same-user parent-environment boundary wording, exact provenance diffs, stale
statement fixes in `26l-cycle1.md`/`26l-linux.md`/`26l-regression.md`/`26l-windows.md`,
build provenance commands/toolchain/SDK, and completion of this review section.
Non-blocking weaknesses noted by the reviewer remain documented: `prepare`/
`prepare_with_allocation` still pass `None` for the optional auth env scrub
parameter (future call-site care needed), `without_env` has no dedicated unit
test, and `check-linux-unrestricted.py` checks the bearer variable name rather
than token value. Follow-up read-only recheck after corrections: **PASS**
(items 1–9 closed, 26L checkbox justified, 26M open); its non-blocking
suggestion to harden `check-development-env.py` (require real `PATH=` output
and tool `Succeeded`) was applied and rerun on macOS PASS; the initial probe
passed on Linux before the hardened rerun, but the VM SSH connection closed
before that post-review rerun (no product or candidate change involved).

**26L acceptance:** accepted for code/task purposes at candidate source
`64a35c3f` with the corrections above and cross-platform evidence in
`26l-regression.md`, `26l-linux.md` and `26l-windows.md`. **26M remains open**:
version bump off `0.7.0-beta.0` (requires rebuild/repin/matrix rerun), release
signing/notarization/publishing, capability matrix/compatibility fixtures/
migration notes/variant metadata, Container omission/restoration record,
Unrestricted same-user bearer boundary decision, Task 27 executable trust and
Windows interactive/MXC acceptance.
