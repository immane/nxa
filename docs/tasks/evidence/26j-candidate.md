# Task 26J.5C — signed candidate verification

**Status (historical, superseded for 26J acceptance):** signed local macOS
arm64 candidate verification on commit `0d3a4a68`. Both variants' signed
payload digests are pinned and the external matrix ran against those exact
payloads. **The Full DMG strict size gate failed** on this Container-inclusive
candidate. The subsequent default-package candidate, its pinned-digest rerun
and the final security/permissions review are recorded in
[26j-default-candidate.md](26j-default-candidate.md). This file remains the
historical J.5C failed-gate record; 26K–M and `0.7.0` remain open. This is not a
Linux/Windows, mounted-image or release-freeze result.

**Historical note:** This candidate was built when default packages included
Container. The operator subsequently approved omitting Container from default
`0.7.0` packages and restoring it through Task 29; fresh default-package
measurements are in [measurements](../../measurements.md#task-26j--default-packages-omit-container).
The pinned matrix and failed-gate record below remain historical.

## Build and artifacts

Built sequentially in a fresh output directory on macOS arm64, 2027-01-01,
using the existing local Swift VFS overlay and esbuild 0.28.2, the existing
Container-inclusive feature sets, `release-package` profile, HFS+ ULMO
repacking and ARM64 BCJ settings:

```sh
OUT=$(mktemp -d dist/26j5c.XXXXXX) # dist/26j5c.47KKEv
export CARGO_NET_OFFLINE=true
export SWIFTC="$PWD/dist/26low.pRlpuX/swift-fresh-overlay/swiftc"
export NXA_ESBUILD="$PWD/target/nxa-build/node_modules/@esbuild/darwin-arm64/bin/esbuild"
sh scripts/package-macos-dmg.sh --variant full "$OUT"
sh scripts/package-macos-dmg.sh --variant core-minimal "$OUT"
```

| Variant | Features | Signed payload | Payload SHA-256 | Repacked DMG | DMG SHA-256 | Strict gate |
| --- | --- | ---: | --- | ---: | --- | --- |
| Full | `tui,web,app,container,session-tasks-internal` | 4,952,208 B | `2a7d2a99f6b96be01fe53e16936519214f8555f14ac4d5cc7c78b0851b13531d` | 1,630,638 B | none (discarded before verification) | **Failed**; must save at least 156,079 B |
| Core/Server-minimal | `container,session-tasks-internal` | 3,701,824 B | `189dc8a7bb07716d1c1c86514ac394fc7057db2ffbff246e569fc1777d06a64d` | 1,186,266 B | `3808fa8c11f75b0157ceac2b807a5ac53d6da21edb5dfeb15091fd2a420c0f1b` | Passed; 288,294 B below limit |

Both app bundles passed `codesign --verify --deep --strict`. Full stock ULMO
was 1,917,890 B and repacked to 1,630,638 B, which is 156,078 B over the
1,474,560 B limit; the packager rejected and discarded the image before
`hdiutil verify`, so no Full DMG digest or mount result exists. Minimal stock
ULMO was 1,421,104 B and repacked to 1,186,266 B; `hdiutil verify` passed.

Size optimization was deferred by the operator at that checkpoint; the strict
gate was not relaxed. The later default-package decision and fresh
measurements are recorded separately.

## Pinned-binary matrix

`host.py` and `scripts/check-peer-history.py` verify the payload digest before
every launch. `scripts/check-peer.py` has no digest option and `variants.py`
checks each binary once before its surface checks. Commands:

```sh
FULL="$OUT/full/nxa.app/Contents/Resources/nxa"
MIN="$OUT/core-minimal/nxa.app/Contents/Resources/nxa"
python3 -B extensions/reference-host/host.py "$FULL" \
  --digest 2a7d2a99f6b96be01fe53e16936519214f8555f14ac4d5cc7c78b0851b13531d \
  --failures --transfer
python3 -B scripts/check-peer.py "$FULL"
python3 -B scripts/check-peer-history.py "$FULL" \
  2a7d2a99f6b96be01fe53e16936519214f8555f14ac4d5cc7c78b0851b13531d
python3 -B extensions/reference-host/host.py "$MIN" \
  --digest 189dc8a7bb07716d1c1c86514ac394fc7057db2ffbff246e569fc1777d06a64d \
  --failures --transfer
python3 -B scripts/check-peer.py "$MIN"
python3 -B scripts/check-peer-history.py "$MIN" \
  189dc8a7bb07716d1c1c86514ac394fc7057db2ffbff246e569fc1777d06a64d
python3 -B extensions/reference-host/variants.py \
  --minimal "$MIN" --full "$FULL" \
  --expected-minimal 189dc8a7bb07716d1c1c86514ac394fc7057db2ffbff246e569fc1777d06a64d \
  --expected-full 2a7d2a99f6b96be01fe53e16936519214f8555f14ac4d5cc7c78b0851b13531d
```

Results on both signed payloads:

- `host.py --digest ... --failures --transfer`: all 25 scenarios passed. This
  covers the 19 default scenarios including limits, runtime, memory/RAG,
  auto review, approval allow/deny, dynamic tools, provider/remote cleanup,
  tracked writes, allow/deny/bad-ack, bundled host, no-peer Core, external
  profile, built-in parity, supervisor, multi-agent, Plugin v2 and independent
  client, plus approval timeout/malformed/disconnect/revoked, composition
  revocation and foreground transfer.
- `scripts/check-peer.py`: transport isolation, negotiation, concurrent
  callbacks, cancellation and deadline passed.
- `scripts/check-peer-history.py`: all 16 saved-revision cases passed and
  verified the exact payload digest before each launch.
- `variants.py`: minimal and Full payloads matched their pinned digests and
  differed; CLI, headless peer handshake, loopback API and disabled/Full
  surface checks passed. These are locally ad-hoc signed macOS binaries; release
  signing/publishing is not done here.
- Source-level checks before the package build: `cargo fmt --all -- --check`,
  39 `server::peer` release tests, Clippy with warnings denied, 19 reference
  host unit tests on Python 3.13/3.9.6, `scripts/check-peer-contract.py`
  (76 cases/5 negotiation/9 ready checks) and `git diff --check`.

## Evidence boundary and remaining blockers

- The pinned candidate payload digests are recorded above. Any later binary
  change invalidates this matrix and requires rebuilding, repinning and
  rerunning it.
- **Full DMG strict size gate is unresolved at 1,630,638 B vs 1,474,560 B.**
  The signed Full app exists for the payload checks, but no Full DMG can be
  released at this size without an operator decision or later sizing work.
- Per [26j-external-matrix.md](26j-external-matrix.md) and
  [26j-reference-host.md](26j-reference-host.md), these are local macOS
  results only; Linux/Windows launch checks, mounted DMG/FAT images, release
  feature variants and platform checks remain for 26K/26L.
- Final joint security review/acceptance was open at the J.5C checkpoint and
  was subsequently completed for the default-package candidate in
  [26j-default-candidate.md](26j-default-candidate.md). No 26K row or J.5C
  acceptance is claimed here.
