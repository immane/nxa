# Distribution and compatibility measurements

These are local measurements, not published release sizes or a platform support
matrix. Figures recorded before the project was renamed to `nxa` keep their
original measurements; current binary and artifact names are used in this
document. See [M0 gates](tasks/04-m0-gates.md) for accepted startup and runtime
evidence, and [GitHub Releases](https://github.com/immane/nxa/releases)
for current downloads and checksums.

## Task 26J — default packages omit Container

On 2027-01-02 the operator approved omitting `container` from the default
`0.7.0` packages while retaining `session-tasks-internal`, the Container source,
tests and explicit feature builds. Restoration remains in
[Task 29](tasks/29-external-feature-parity.md#29b--restore-the-first-party-packages).
`scripts/package-macos-dmg.sh`, `scripts/package-release.py` and
`scripts/install.sh` now use the default feature set
`session-tasks-internal`. The `--measurement-no-container` option remains a
compatibility alias for the historical output directory layout.

Built both default variants fresh on `becc3318` plus this packaging change in
`dist/26j-default.atKMP5`, using the existing local Swift VFS overlay,
esbuild 0.28.2 and `release-package`:

```sh
OUT=$(mktemp -d dist/26j-default.XXXXXX) # dist/26j-default.atKMP5
sh scripts/package-macos-dmg.sh --variant full "$OUT"
sh scripts/package-macos-dmg.sh --variant core-minimal "$OUT"
```

| Variant | Features | Signed payload | Payload SHA-256 | Repacked DMG | DMG SHA-256 | Strict gate |
| --- | --- | ---: | --- | ---: | --- | --- |
| Full | `tui,web,app,session-tasks-internal` | 4,557,568 B | `376487daacc2b2255289664536f012338930bb9a407bc618f25b717f7bb417e7` | 1,442,882 B | `cc0db7eb7c35851991911f7e0c718c23842cf45fdcef7ba45ae8d1e280371274` | Passed; 31,678 B below limit |
| Core/Server-minimal | `session-tasks-internal` | 3,323,616 B | `4bb5fcf6d46ef4766431d01198652ad7fde4c302fae0726c5fdd29e2307776ac` | 1,045,722 B | `31564588e933a60f0feefae80006be4e49e5faeabffd89b10aa20cc90217005c` | Passed; 428,838 B below limit |

Both app bundles passed `codesign --verify --deep --strict` and both images
passed `hdiutil verify`. Full passed `scripts/check-macos-dmg.sh`, including
mount, strict signatures and the offline TUI/Server/Headless coding workflows.
Both signed payloads passed all 25 reference host scenarios with `--digest …
--failures --transfer`, transport, 16 history cases and paired variant checks;
commands, flags, outputs and the final security/permissions review are recorded
in [26j-default-candidate.md](tasks/evidence/26j-default-candidate.md). Server
and Headless explicitly refused `--execution container` in both default builds.
`sh -n` on the changed shell scripts and all 36 `scripts/test-release.py` cases
passed. Task 26J is accepted for code/task purposes at `3a54137b`; this changes
the default package selection without deleting Container support, and 26L–M
remain open after [26K acceptance](tasks/evidence/26k-external-acceptance.md).
The medium Unrestricted peer/bearer condition from the final review
is tracked for 26L/26M in that record.

## Task 26J — size-aware block placement and shared Server paths

Local macOS arm64 on `80a47833` plus the sixth size trial (fifth skipped).
Repeated the fourth trial's build and [signed payload checks](tasks/evidence/26j-candidate.md)
in `dist/26j-six.2UmAHq/shared`. All four builds retain background tasks
and panic unwinding. The only compiler change is `--apply-ext-tsp-for-size`
at final link. Server shares configuration edits with matching result types,
avoids cloning a removed provider and shares receipt completion across routes.

| Variant | Signed payload | Payload SHA-256 | Repacked DMG | Change vs fourth trial |
| --- | ---: | --- | ---: | ---: |
| Full | 4,705,840 B | `036353f3d995fd247796d762ae7056a8a1740fc6275191bc5cabbf84051939a4` | 1,489,394 B | −25,644 B |
| Core/Server-minimal | 3,488,304 B | `1ff1fe581cf602c4e8a000f796a31f63632b434f25405043df87ed7207c3b239` | 1,093,346 B | −22,032 B |
| Full without Container | 4,557,568 B | `e45be03308c56456d41829cd06ef3b2d22300646b06a5a42c053eb1e47df9cef` | 1,442,826 B | −25,700 B |
| Core/Server-minimal without Container | 3,323,616 B | `8b8dbc5543708ded13ae8e48d0a898bb5cf20b8958060975a87d02c8146f9d2b` | 1,045,714 B | −21,520 B |

Without Container, block placement alone gave 1,444,282 B Full and
1,047,022 B minimal. The Server changes saved another 1,456 and 1,308 B.
Three warm batches of 50 direct `headless --stdio` launches per no-Container
Full binary gave median spawn-to-ready ranges of 4.25–4.58 ms before and
4.26–4.45 ms after. This is a local startup sample only.

At the time of this trial default packaging still retained Container; Full
needed **14,835 B** and was discarded before verification. The operator later
changed the default package selection above. The three verified DMG SHA-256
digests are:

- Default minimal: `09254500c7980d2bcf093e9dd8cc52cbe0dc3567d9f15b3dd0cb9871ee20d5ee`
- Full without Container: `6849ca5a72fd1cbd35713666d50c0bfbc7058906fc4560d6bb25265e3ac1a929`
- Minimal without Container: `447ca59c5aa0c1f6ef6d9bef0e342986855dad9e33c168ecd883c674831fcfe5`

All four signed payloads passed 25 reference host scenarios, transport,
16 history cases and paired variant checks. The no-Container Full image
passed `scripts/check-macos-dmg.sh`. Server and Headless explicitly refused
Container on both measurement builds. The strict gate still applies to the
default variants. With all six package LLVM flags in target `RUSTFLAGS`,
`release-package` passed 40 Server peer tests and 10 runtime/TUI panic tests.

Repeating the minimal probe without either capability gave a 3,224,608 B
payload (`e24ff2e82af7fefaff2416219d1425c9d2fb8c36473cfefc2951fc8e9c50a8c6`)
and verified 1,015,006 B DMG (`110dead16e60ca4d6bd6bae777a323b03ac7fc76e4d9a48f038df7365cc2d085`).
It passed transport, history, variant and 24 host scenarios without
`--transfer`, which requires background tasks. It needs another 15,007 B
to fall strictly below 1,000,000 B.

## Task 26J — SSE state and basic register allocation

Local macOS arm64 on `fce72fb7` plus the fourth size trial, outputs under
`dist/26j-four.OnDUlO`. Used the [candidate procedure](tasks/evidence/26j-candidate.md)
with `--variant full` and `--variant core-minimal`, repeating both with
`--measurement-no-container`. All four builds retain `session-tasks-internal`
and panic unwinding. The Provider now parses live Chat SSE records once,
keeps open state with each Messages block and tracks at most 16 streamed
tool argument buffers for Responses and Messages.

| Variant | Signed payload | Payload SHA-256 | Repacked DMG | Change vs same features on `fce72fb7` |
| --- | ---: | --- | ---: | ---: |
| Full | 4,738,672 B | `e2afee5bdf22830783454c3649151d82847f2880cc4896bfafe32ecb1d66cdcb` | 1,515,038 B | −39,312 B |
| Core/Server-minimal | 3,504,720 B | `0fce9a7d17f6b10299736d22a2965c3656ea141e4fe174b489d55cbc42dcaad0` | 1,115,378 B | −33,436 B |
| Full without Container | 4,573,968 B | `d2f6868a1a5040cf3d67527d12f6a4fb8d1afa18a742dea1c8b38bc847932c82` | 1,468,526 B | −36,020 B |
| Core/Server-minimal without Container | 3,356,432 B | `73e5ddb0965a0b871d1771ad1b5a1efc8a16305a012a754f2d848dbf11074899` | 1,067,234 B | −30,792 B |

Before the SSE changes, `--regalloc=basic` at final link grew the signed
no-Container Full payload from 4,557,600 to 4,590,480 B but reduced the sum
of its separately compressed sections from 1,412,796 to 1,378,496 B.
Three warm batches of 50 direct `headless --stdio` launches per binary
gave spawn-to-ready medians of 4.50–5.38 ms before and 4.94–6.10 ms after
on a busy machine. These samples do not establish throughput equivalence.

Default Full was rejected before verification and needs another **40,479 B**.
The other three images passed `hdiutil verify`. DMG SHA-256:

- Default minimal: `00e3e66487c314c33bfd12c59cb2ae52a9c5efe64bdbe000cc300304828ee38a`
- Full without Container: `35d444b59af1158667c1971feccb3c0a072c7202ddaca3777088691a9ade5d7b`
- Minimal without Container: `2e874b2dbaa93087a50ab929d692f46e39cce89fb60d73c8a59265b21397e890`

The no-Container Full image passed `scripts/check-macos-dmg.sh` including
mount, signatures and offline workflows. Both no-Container payloads explicitly
refused `--execution container` in Server and Headless. This is size evidence,
not a public Container replacement or a default release pass.
All four payloads passed transport, 16 history cases each, paired variant
checks and all 25 reference host scenarios. Initial host runs reset during
provider execution or timed out in `limits`. The prior round's Full also
timed out in `limits`; fresh Python scripts timed out after 25 seconds in
both temp and `dist/`. Once script startup recovered, the full matrix and
51 TypeScript/Goal tests passed without changing the binaries or timeouts.
With the five final-link LLVM settings in target `RUSTFLAGS`, the
`release-package` panic filters passed 2 runtime and 8 TUI tests and the
`provider_openai` SSE filter passed 22 tests, including interleaved sparse
Messages tool indices.

Separate size probe: rebuilding minimal with `--no-default-features` and
neither capability, then re-signing and repacking the same minimal bundle,
gave a 3,241,024 B payload (`4bb6e6b7b4066d34722ca5a21cdd8c62266dc13c204cfd36f8c5300373c38970`)
and verified 1,035,974 B DMG (`6eb6072f9d6db12a8169b83bcd08038d1f04dc42b637b4955df9eea2bfb64ab6`).
This is below 1 MiB but needs another 35,975 B for strictly under 1 MB.
Transport, history and variant checks passed; the reference host's final
`--transfer` scenario received HTTP 403 because foreground transfer requires
`session-tasks-internal`. This probe cannot replace the tested minimal build.

## Task 26J — sorting, peer JSON and final-link tuning

Local macOS arm64 on `2fb920db` plus the third size trial, using the
[26J.5C build and matrix](tasks/evidence/26j-candidate.md) in
`dist/26j-round3.ufci8h/final`. Both feature manifests matched the previous
round byte for byte. Panic unwinding remains enabled.

| Variant | Signed payload | Payload SHA-256 | Repacked DMG | Change vs compact unwind |
| --- | ---: | --- | ---: | ---: |
| Full | 4,705,888 B | `317cbe673a6e7bfc409243c6344ea66a348d4fd2e82965872cd8969ef1bcd076` | 1,554,350 B | −6,556 B |
| Core/Server-minimal | 3,488,336 B | `01730be602472aebf3764cd278bd8021468169d1af6b3029f8e60eb6b7cfdfba` | 1,148,814 B | −5,760 B |

Full measured 1,560,978 B with shared headless rejection paths and moved
JSON subtrees, then 1,559,126 B after replacing redundant sorts. With
machine scheduling disabled, inline thresholds 0, 5, 15, 30 and 60 gave
section-compressed payloads of 1,470,208 / 1,462,564 / 1,480,256 /
1,512,328 / 1,583,484 B respectively (screening only, not DMGs). The
packager uses 5 at the final link. Recheck on compiler changes.

Three warm batches of 50 `tools/perf/stdio_ready.py` launches per Full
binary through the same `exec ... headless` wrapper gave median ranges
6.38–7.20 ms before and 6.49–6.91 ms after; p95 varied from 8.42–13.66
and 8.54–12.31 ms respectively. These local samples include wrapper
overhead and do not measure sustained throughput.

Both signed payloads passed the 25 host scenarios, 16 history cases,
transport and variant checks. Minimal passed `hdiutil verify`. Full was
discarded before verification; the strict gate still needs **79,791 B**.

## Task 26J — compact unwind and short XZ tails

Local macOS arm64, `bedde416` plus shared server responses and the packaging
changes below. Used the [26J.5C commands](tasks/evidence/26j-candidate.md)
with `dist/26j-round2.BUNqiE/final`, rustc 1.99.0 / LLVM 23.1.1 and both
standard Container-inclusive variants.

| Variant | Signed payload | Payload SHA-256 | Repacked DMG | Change vs bounded collections |
| --- | ---: | --- | ---: | ---: |
| Full | 4,722,320 B | `f874b1fbec46dd263b8a22c45f70c7c535fbe1acb353fd5fa1a37135632d6385` | 1,560,906 B | −33,100 B |
| Core/Server-minimal | 3,504,784 B | `1f6b244b1e5b9c68c83a333a108fb29ccf522f360341efc7de2284aeacc15617` | 1,154,574 B | −26,564 B |

The final LTO link allows Mach-O compact unwind for Rust's personality.
Full `__eh_frame` fell to 38,768 B. Panic unwinding stays enabled. With
`MACOSX_DEPLOYMENT_TARGET=13.0`, `CARGO_PROFILE_RELEASE_PACKAGE_OPT_LEVEL=z`
and `RUSTFLAGS="-C llvm-args=--enable-machine-outliner=never -C llvm-args=--emit-compact-unwind-non-canonical=true"`,
`cargo test --locked --offline --target aarch64-apple-darwin --profile release-package -p nxa-runtime -p nxa-tui --lib panic`
passed 2 runtime and 8 TUI tests.

Repacking the same recreated 26J.5C stock image before and after including
the trailing 48-sector XZ run gave 1,630,630 and 1,598,350 B. Previously
the missing tail prevented whole-file matching. The diagnostic image passed
verification, read-only mounting, signature checks and payload comparison.
This explains most of the previous round's gain; do not count it twice.

Both new signed payloads passed the 25 host scenarios, 16 history cases,
transport and variant checks. The first minimal host run hit a connection
reset; a complete rerun passed. Minimal DMG verified. Full was rejected
before verification and still needs **86,347 B** of savings.

## Task 26J — bounded collection size trial (Full still over budget)

Local macOS arm64, `56ee0e68` plus the bounded callback, subscriber and
session collections and shared provider/tool envelopes. Repeated the
[26J.5C build and matrix](tasks/evidence/26j-candidate.md) in
`dist/26sizej.0p7T7W/check` with the same features and panic unwinding.

| Variant | Signed payload | Payload SHA-256 | Repacked DMG | Change vs 26J.5C |
| --- | ---: | --- | ---: | ---: |
| Full | 4,935,728 B | `15c20149b9eb4e35598ac0b4b4ad43129e623ef6d1eba63884e1cb7d820cf2e3` | 1,594,006 B | −36,632 B |
| Core/Server-minimal | 3,685,360 B | `05ab90c3293b9ff5d51a628e4bc7680bc2f51ecdaae10ef9eeb1885f809a2567` | 1,181,138 B | −5,128 B |

Both signed payloads passed the 25 reference-host scenarios, transport,
16 history cases and variant checks. Minimal passed `hdiutil verify`.
Full was discarded before verification and needs at least **119,447 B**
more savings. Its stock ULMO decreased only 6,556 B, so the repacked delta
should not be attributed entirely to code removal.

An earlier diagnostic Full build with shared envelopes and
`CARGO_PROFILE_RELEASE_PACKAGE_PANIC=abort` measured 1,312,626 B. It is
not a candidate: abort bypasses run-driver supervision and tool-worker
unknown-effect reporting in `nxa-runtime`. No release profile change.

## Task 26J.5C — signed candidate measurement (Full size gate failed)

Local macOS arm64 build on commit `0d3a4a68` using the standard
Container-inclusive feature sets, the existing Swift VFS overlay, esbuild
0.28.2, `release-package` LTO profile and the same ARM64 packaging settings
as 26J.2. Both app bundles passed `codesign --verify --deep --strict`.

| Variant | Features | Signed payload | Payload SHA-256 | Repacked DMG | DMG SHA-256 | Strict gate |
| --- | --- | ---: | --- | ---: | --- | --- |
| Full | `tui,web,app,container,session-tasks-internal` | 4,952,208 B | `2a7d2a99f6b96be01fe53e16936519214f8555f14ac4d5cc7c78b0851b13531d` | 1,630,638 B | none (rejected before verification) | **Failed**; 156,078 B over limit; must save at least 156,079 B |
| Core/Server-minimal | `container,session-tasks-internal` | 3,701,824 B | `189dc8a7bb07716d1c1c86514ac394fc7057db2ffbff246e569fc1777d06a64d` | 1,186,266 B | `3808fa8c11f75b0157ceac2b807a5ac53d6da21edb5dfeb15091fd2a420c0f1b` | Passed; 288,294 B below limit |

Full stock ULMO was 1,917,890 B, repacked to 1,630,638 B and discarded by the
packager before `hdiutil verify`; no Full DMG digest or mounted result exists.
Minimal stock ULMO was 1,421,104 B and its DMG passed `hdiutil verify`. Both
signed payloads passed the pinned-digest 25-scenario reference-host matrix,
transport check, 16-case history check and feature-variant checks; see
[candidate evidence](tasks/evidence/26j-candidate.md). Size optimization and
any decision about the failed Full gate remain open.

## Task 26J.2 — one-shot saved revision read

Local macOS arm64 build of the [first peer read](tasks/evidence/26j-connection.md)
on `6fd30080` plus the working-tree changes, using both standard
Container-inclusive feature sets, the same local Swift overlay and esbuild
as 26E–I. Both apps passed strict signature checks.

| Variant | Signed payload | Repacked DMG | Change from 26E–I | Strict gate |
| --- | ---: | ---: | ---: | --- |
| Full | 4,524,176 B | 1,476,890 B | +2,576 B | Rejected; must save at least 2,331 B |
| Core/Server-minimal | 3,273,776 B | 1,078,186 B | +1,628 B | Passed; 396,374 B below limit |

Full is 56,890 B above the planning target. The packager discarded its
oversized image before verification. No Full DMG digest or mounted result
exists for this checkpoint. See the linked evidence for payload digests,
the verified minimal image digest and the scope of the tests.

## Task 26E–G — integrated size gate (failed)

An isolated `git archive ad06fbd8` using the 26D arm64 packaging settings
produced a signed, verified app. The signed `Contents/Resources/nxa` SHA-256
was `49b98bf0033d7c23842679e63667e349d218190f5c5e3fc290fa758829a3958c`.
Stock ULMO was 1,765,717 B; repacked ULMO **1,483,634 B**, up 22,576 B
from 26D. At least 9,075 B must be saved for the strict gate. The packager
rejected and discarded this image before DMG verification; no DMG digest
or mount result is available. This excludes the pending 26H changes.
An isolated final-link trial enabling LLVM function merging and homogeneous
prologues/epilogues increased the same repacked image to 1,489,982 B.
Those options were rejected.

## Task 26 — temporary no-Container measurement (experiment)

An isolated `git archive 3c6fa165` built with the temporary package default
`FEATURES=session-tasks-internal` (Container code and feature retained, not
compiled) produced a verified signed arm64 app. Same macOS 13,
`release-package`, Swift overlay, esbuild 0.28.2, 16 KiB signature pages,
HFS+ ULMO repacking and ARM64 BCJ settings as the 26E–G measurement.

| Artifact | Bytes | SHA-256 |
| --- | ---: | --- |
| Signed `Contents/Resources/nxa` | 4,342,960 | `40455ae67c578a4b28d512225d2bb6b56fa3b151ba0a7c8f2d4e4726ae8453b3` |
| Repacked signed DMG | 1,417,054 | `f070995549175ea5e39c8fdc21287e07b6dd1ed3b03f9a6e014d8e2a2ccf9b0f` |

The image is 57,506 B below the 1,474,560 B strict limit and 2,946 B below
the 1,420,000 B recovery target. `hdiutil verify`, `scripts/check-macos-dmg.sh`
(mounted install, signatures, CLI and PTY offline workflows) and
`scripts/check-peer.py` passed. With `NXA_TEST_BINARY` set to the signed
payload above, `node --test extensions/sdk/typescript/tests/*.test.mts
extensions/apps/goal/tests/*.test.mts` passed 51 tests with none skipped.
The build used `--measurement-no-container`
with the temporary packaging default change; it is not a controlled
same-revision comparison against the historical 26E–G 1,483,634 B result,
does not remove or disable the Container feature in source, and does not
settle 26L extraction or 26M freeze decisions.

## Task 26E–26I — integrated implementation measurement (not final freeze)

Ordinary packaging retains the Container-inclusive release feature set
(`container,session-tasks-internal`); `--measurement-no-container` remains an
explicit measurement-only selector. Packaged Web builds also trim leading HTML
indentation from `index.html` into the build output directory while keeping the
source asset unchanged. This build used the review-hardened working tree
(including the existing uncommitted TUI render change), fresh Rust payloads and
the current Swift launcher where applicable. Local Command Line Tools had
duplicate `SwiftBridging` module maps; a temporary VFS overlay mapped the stale
duplicate module map to an empty file only for `swiftc`, without changing the
SDK or source tree.

| Variant | Feature set | Signed payload | Signed DMG | DMG SHA-256 |
| --- | --- | ---: | ---: | --- |
| Full | `tui,web,app,container,session-tasks-internal` | 4,524,176 B | 1,474,314 B | `58c2ebe859f051da9716ae41a1f910f974300fe57c2c72f225b6afe843c55e00` |
| Core/Server-minimal | `container,session-tasks-internal` | 3,257,344 B | 1,076,558 B | `b308d2ab8338b3c9681d188e4e3e62940ef28624917309b8d9a1b1795927b9e2` |

Payload SHA-256: Full
`8d08e054b144d13ed0b85a68e359766d7372a4f0d63cd4d5f172285f82eb5519`;
Core/Server-minimal
`c6d29d51cb39b5953c9ad315285543dc36611253f9ec5b37d248a621f6bb2a88`.

Full is 246 B below the strict 1,474,560 B gate and 54,314 B above the
1,420,000 B planning target. Core/Server-minimal is 398,002 B below the strict
gate. `scripts/check-macos-dmg.sh` passed for Full (mounted install, strict
signatures, CLI/PTY offline workflows, core coding workflow); its signed
payload also passed `check-peer.py`, Python SDK 21 tests and TypeScript/Goal 51
tests. The minimal package uses a tiny C trampoline linked only to `libSystem`
(no AppKit/WebKit); strict codesign, bare usage, explicit `tui` refusal, live
`/health` 200, explicit `503` Web unavailability and DMG verification passed.

For comparison only, the explicit no-Container Full measurement:

| Measurement variant | Feature set | Signed payload | Signed DMG | DMG SHA-256 |
| --- | --- | ---: | ---: | --- |
| Full no-Container experiment | `tui,web,app,session-tasks-internal` | 4,359,488 B | 1,425,034 B | `84d7a278cc07a9928a6898b2dde61e48a363d4b5823890d60aa22e651a350ee3` |

Its payload SHA-256 is
`10726fbd4db15ce7afb28a09958ff99b6f8cd2a14493ad8cfe319ad4c64bfeeb`.
It is 49,526 B below the strict gate. Omitting Container without replacement
evidence is not a default variant and does not settle Task 26L/26M.

## Task 26D — Candidate 3 joint review

macOS arm64, wire revision 2. Built an archive of `2915cb22` with the 26D
CLI, Headless and dependency changes, using the integrated 26B packaging
settings. No probe overlays or unrelated working-tree edits. The repeat
elided an explicit Rust lifetime; `cmp` verified identical signed payloads.

| Artifact | Bytes | SHA-256 |
| --- | ---: | --- |
| Integrated DMG | 1,461,058 | `7472ddaa62466dc457fecef5327240a2b467ac6045e2c833f62ca92c74105101` |
| Repeat DMG | 1,461,050 | `4ff2058a6c6d2fa68058c94940a7553859139e486149a3124a43a06ade22f926` |

Signed `Contents/Resources/nxa` SHA-256:
`1c97f306d80974baa40ae1f02234caa121d05c2ab13d0945609bfb455ab7ad77`.
The larger image is 4,596 B above the largest 26B Base, with 13,501 B
remaining under the strict limit. It passed `sh scripts/check-macos-dmg.sh`.
Measure again before expanding the integrated boundary.

Joint review against [Candidate 3](contracts/08-peer-negotiation.md):

- `python3 -B scripts/check-peer-contract.py`: 50 shape cases, five
  negotiations and nine offer/reply checks passed. The policy example
  binding is not the transport child's binding.
- `cargo test --locked --offline -p nxa-headless --test peer`: eight passed.
  Required unsupported operations refuse negotiation; optional policy IDs
  convey no authority. Attempts to submit work or answer approvals fail.
  No project, runtime, provider, ledger or session is opened. The broker
  remains responsible for private launch and authentication.
- `python3 -B scripts/check-peer.py "$APP/Contents/Resources/nxa"` passed.
  A fresh connection can reuse a numeric request ID; injecting a business
  operation ID, decision or receipt cannot settle a pending callback.
  Reverse-order completion, cancellation and a stalled partial frame were
  exercised. Five additional packaged transcripts checked output schemas,
  required policy refusal, missing grant, `run.submit` and `operation_id`
  rejection. A check reply never establishes a business outcome.
- The first live probe exceeded its 5 s response budget. A separate first
  launch of the copied binary took 83.68 s for `--version` alone. The check
  now warms the executable separately; the engine deadlines are unchanged.
  Cold startup variability remains unexplained.

This qualifies the isolated Unix transport to proceed to 26E, not runtime
authorization, cross-platform support or release acceptance.

## Task 26B — Integrated feasibility

2026-12-30, `6585d29193254391a862ccc10db1ed6825f1967f` (`0.7.0-beta.0`),
macOS 26.3.1 arm64, rustc 1.99.0 (`b940084d7`), esbuild 0.28.2.
These local rehearsal images are not release artifacts. All four retain
Container, session tasks and the same embedded clients. The only source
differences are measurement overlays applied inside a fresh `git archive`.
Use the [local Swift overlay and absolute esbuild path](testing.md#local-macos-app-build-and-update-rules)
as needed. From the repository root:

```sh
sh scripts/26b/build.sh
# Set OUT to the absolute "Outputs:" directory printed above.
for variant in base callback modes combined; do
  sh scripts/check-macos-dmg.sh "$OUT/$variant/nxa-macos-arm64.dmg"
done
python3 -B scripts/26b/measure.py "$OUT" combined callback modes base
```

[build.sh](../scripts/26b/build.sh) uses the stock locked offline macOS
packager, deployment target 13, `release-package`, `opt-level=z`, disabled
machine outlining, ad hoc signatures with 16 KiB pages, HFS+ and repacked
ULMO. Repeat packaging includes signing and repacking. Each signed multicall
was 4,474,816 B. Deltas compare the same packaging pass to Base.

| Variant | DMG B (two packs) | Fresh rebuild B (two packs) | Paired delta range B | Remaining B below strict limit (worst) |
| --- | ---: | ---: | ---: | ---: |
| Base | 1,456,458 / 1,456,458 | 1,456,462 / 1,456,458 | 0 | 18,097 |
| Callback | 1,456,526 / 1,456,526 | 1,456,534 / 1,456,526 | +68–72 | 18,025 |
| Modes | 1,456,978 / 1,456,982 | 1,456,978 / 1,456,974 | +516–524 | 17,577 |
| Combined | 1,457,574 / 1,457,574 | 1,457,574 / 1,457,578 | +1,112–1,120 | 16,981 |

The first driver invocation reported a shell parsing error after writing
all eight images when its source changed during execution. The final
driver completed from a fresh archive and `cmp` confirmed byte-identical
signed payloads for each variant across builds. Both packaging passes use
the same compiled code. No image from this experiment is a distribution.

SHA-256 for the first pass (DMG then signed `Contents/Resources/nxa`):

```text
base      fe4892a5964f091d37af70ed18fe110dfaa626a0c72a96f386a2ff0f73e00e01  27f0e333e51a3a47d9d4eff92b709d05ceccd00c96c0a38bff376a1bedce508c
callback  faf36d1f359607952ba9641af154f7afe440bbb3be7d593328c9ba0c231de997  0691955774c948d92026982a1ce10673399d0d7994396d9a8872b21f2029eebe
modes     565d5fd9bde87875170d37526925bbd19551d8baea25849c3b06e45358b50670  5723c7758ce18e71debc25a062a42c94fad36c571755b41deb9e7d2ca3e3934b
combined  a17f8d4bee95c4fa95a42e062766a855b6816351e11847a84ec65d01b2ee4924  ba8f872087566f14a98b969b39eecdf370662b561e1592fdd51c4ba4c85d3618
```

The [callback](../scripts/26b/callback.rs) holds a local Unix stream
through Server lifetime. It performs one startup request, nested callback,
matching reply and receipt with fixed eight-byte frames and one-second
socket I/O timeouts. This measures a transport floor, not authenticated
grants, multiplexing, absolute deadlines or an approval implementation.
The [mode probe](../scripts/26b/modes.rs) uses the existing Strict and
Development sandbox probes and command builders or a native process with
inherited environment. Its only command reads a disposable marker with
`/usr/bin/printenv`. It exposes no general command input. Neither overlay
is compiled into normal workspace builds. File policy, client settings,
delegated decisions and Linux VM acceptance remain 26C–L work.

### Server and external peer costs

[measure.py](../scripts/26b/measure.py) uses seven fresh isolated homes per
cell, no provider, `server --port 0` and a successful `/health` with task
views. Times are medians to that response from Server launch and from the
start of the whole process pair (including Python startup when present).
Idle is `ps` RSS one second later; peak is each child's `wait4` high-water
mark after three rounds fetching `/`, `/assets/app.js` and `/assets/app.css`.
These are independent process measurements, not additive peaks, WebView
metrics or the older Task 25 background-output stress workload.

With a host, a separate [fixture](../scripts/26b/peer.py) starts first
and checks loopback health on each variant. Only Callback and Combined
also exchange frames before Server readiness. Base and Modes are controls
for the extra process. The fixture uses existing Python 3.13.5 and its
standard library (1,254 B source, zero additional downloads here); its RSS
is not an estimate for the production host. The no-host path starts no
peer. Mode commands run in separate functional probes, not at every idle
startup. No inference or external network service is used.

| Variant | Host | Server ms | Pair ms | Server idle / peak B | Peer idle / peak B |
| --- | --- | ---: | ---: | ---: | ---: |
| Base | No | 6.310 | 6.310 | 7,847,936 / 8,617,984 | — |
| Base | Yes | 6.886 | 42.072 | 7,864,320 / 8,650,752 | 18,415,616 / 18,546,688 |
| Callback | No | 7.485 | 7.485 | 7,831,552 / 8,667,136 | — |
| Callback | Yes | 7.638 | 37.949 | 7,880,704 / 8,650,752 | 18,153,472 / 19,021,824 |
| Modes | No | 6.357 | 6.357 | 7,864,320 / 8,650,752 | — |
| Modes | Yes | 7.196 | 32.790 | 7,700,480 / 8,601,600 | 14,204,928 / 18,350,080 |
| Combined | No | 15.739 | 15.739 | 7,847,936 / 8,634,368 | — |
| Combined | Yes | 7.914 | 47.012 | 7,864,320 / 8,634,368 | 18,104,320 / 18,219,008 |

Both callback builds rejected wrong correlation, denial, EOF and a stalled
peer before opening the server. Both mode builds observed the marker only
in native execution. A passing fixture is not a production permission grant.
Reversing the order for another seven starts per cell gave no-host medians
of 8.916 / 6.972 / 6.462 / 7.190 ms (Base, Modes, Callback, Combined);
hosted pair medians were 39.078 / 35.467 / 32.307 / 45.949 ms. Server
peaks in the second pass ranged from 8,617,984 to 8,667,136 B. The first
Combined startup outlier did not reproduce. Development-machine load was
not controlled; do not attribute small timing changes to either prototype.

### Parity checks at the pinned revision

- `sh scripts/check-macos-dmg.sh` on all four first-pass images: verification,
  mount, copied signature, history, CLI/Server/Headless, TUI pressure and
  approval/model/Plan parity, and both offline coding loops passed.
- `node --test crates/nxa-server/tests/web_*.mjs`: 279 passed, including
  Free consent, mode selection, task views and presentation.
- `python3 -B scripts/test-config.py`: 18 passed with a temporary
  `nxa-server` on PATH forwarding arguments to the signed Base `nxa server`.
- `python3 -B crates/nxa-tui/tests/plugin_lifecycle.py "$OUT/base/nxa.app/Contents/Resources/nxa" --multicall`:
  installed LSP import, scoped execution, refusal, stale approval, revocation,
  update, rollback and removal passed against Base.
- Targeted `cargo test --locked --offline` runs below: 264 passing tests
  across the indicated selections, three Docker cases ignored. The first
  batch exceeded its outer timeout during Runtime; the remaining selections
  were rerun separately. With parallel test threads, three Container
  `worker_transport` fixtures hit `Deadline` at transport creation
  (`argv_cancellation`, `stdout_and_stderr_overflow`, `validates_context`).
  All 91 non-ignored Container tests passed serially without source changes.
  The parallel deadline sensitivity remains unresolved.

```sh
cargo test --locked --offline -p nxa-bootstrap -p nxa-config -p nxa-runtime -p nxa-tools --lib -- cli_launch_options_override_settings development_automatic_writes_are_denied_in_read_only_runs development_directory_grants_cover_queued_calls_and_stay_session_local executor_construction_defers_sandbox_probe side_question skills::tests presets::tests delegation:: context_compaction::
cargo test --locked --offline -p nxa-container --lib -- --test-threads=1
cargo test --locked --offline -p nxa-server --test behavior --features session-tasks-internal -- extension_control:: writable_helpers:: a_profile_override read_only_submission --test-threads=1
cargo test --locked --offline -p nxa-headless --test stdio --features session-tasks-internal -- helpers_run read_only_submit skills_catalog task_views_list strict_policy approval_denial --test-threads=1
cargo test --locked --offline -p nxa-runtime --features session-tasks-internal --lib read_only_plan_excludes_task_tools_from_every_tool_view
```

### Size decision

The combined cost exceeds the sum of the isolated compressed deltas. Use
the measured range, not the sum. At the largest observed size recovery
still needs 37,578 B for 1,420,000 B or 57,578 B for 1,400,000 B.
The full prototype fits; **the full protocol is not yet proven to fit**.
Repack each proposed extraction with its replacement before relying on it.

**Separate recovery experiment.** In the archive left by `build.sh` with
both overlays, run `sh scripts/package-macos-dmg.sh --measurement-companion OUT`
twice with fresh output paths. This changes only the Container feature
selection. The signed multicall was 4,409,024 B, the DMGs 1,439,410 and
1,439,394 B. Compared to 1,457,574 B this saves 18,164–18,180 B, leaving
the larger image 19,410 B over the first recovery target. The first image
passed `check-macos-dmg.sh` for standalone workflows. Running
`sh extensions/apps/container/package-backend.sh OUT/backend` in the same
archive produced a separate 348,047 B download. No Docker workload was
started; backend execution costs and parity are unverified here. Do not
count this variant towards the integrated gate or remove Container yet.

## Task 22W — first Unix I/O split

Local pre-cutover comparison on 2026-12-28, macOS 26.3.1 arm64, rustc
1.99.0 (`b940084d7`), esbuild 0.28.2. All builds used the same source
directory, [temporary Swift overlay](testing.md#local-macos-app-build-and-update-rules)
and `sh scripts/package-macos-dmg.sh OUT` with `CARGO_NET_OFFLINE=true`,
`container,session-tasks-internal` and Chinese translation enabled.

| Source | Signed multicall (B) | Signed app DMG (B) | DMG delta (B) |
| --- | ---: | ---: | ---: |
| `v0.6.0-beta` (`22556d0a`), rebuilt | 4,474,784 | 1,457,830 | — |
| 22W-A Unix I/O and index split (`4294d34f`) | 4,474,784 | 1,457,622 | −208 |
| 22W-A shared guards, staged I/O and single-pass fold | 4,474,800 | 1,457,450 | −380 |
| 22W recovery validation before binding replacement or tail repair | 4,474,800 | 1,457,750 | −80 |
| 22W-C coordinated Windows inspection and shared read path (2026-12-29) | 4,474,800 | 1,457,706 | −124 |
| 22W-C detached Windows read cache and shared restore window (2026-12-29) | 4,474,800 | 1,457,770 | −60 |
| 22W-C rewrite stage verification and indexed extension restore (2026-12-29) | 4,474,800 | 1,457,714 | −116 |

All images passed `sh scripts/check-macos-dmg.sh`, including mounted
session inspection, preview, deletion, stale-version refusal, inert restore
and Server/Headless coding workflows. All exceed the 1,450,000 B warning
threshold. The latest leaves 16,845 B below the strict size limit. Repeat
the comparison for the final Windows-ready revision; this intermediate
result does not establish Windows acceptance.

## Task 25A — macOS Container comparison

Preliminary local comparison on `baae8ca2` (`v0.5.4-beta.1`) with the
measurement switch added to the packager. Keep these builds separate from
the [published artifacts](tasks/24-session-task-scheduling.md#release-evidence).
On macOS 26.3.1 arm64 with rustc 1.99.0 (`b940084d7`), esbuild 0.28.2,
XZ 5.8.4 and the [temporary Swift overlay](testing.md#local-macos-app-build-and-update-rules),
use the same exported `SWIFTC` and `NXA_ESBUILD` for both builds:

```sh
set -eu
out=$(mktemp -d)
export CARGO_NET_OFFLINE=true
sh scripts/package-macos-dmg.sh "$out/release"
sh scripts/package-macos-dmg.sh --measurement-no-container "$out"
for image in "$out/release" "$out/measurement-no-container"; do
  sh scripts/check-macos-dmg.sh "$image/nxa-macos-arm64.dmg"
  wc -c "$image/nxa.app/Contents/Resources/nxa" "$image/nxa-macos-arm64.dmg"
done
```

Both target `aarch64-apple-darwin` (macOS 13), `release-package`, `opt-level=z`,
fat LTO, machine outliner disabled, integrated Web assets and locales,
16 KiB ad-hoc signature pages and HFS+ ULMO with the ARM64 BCJ repacker.
Both enable `session-tasks-internal`. The comparison excludes Container
without adding a replacement; the difference is not a migration saving.

| Build | Signed multicall (B) | DMG, first / repeat (B) | Minimum usable growth (B) |
| --- | ---: | ---: | ---: |
| Release features | 4,474,784 | 1,458,418 / 1,458,426 | 16,133 |
| Without Container | 4,326,528 | 1,408,374 / 1,408,378 | 66,181 |

All four mounted checks passed. Removing Container reduced the signed
binary by 148,256 B and the image by 50,044–50,048 B. The larger comparison
image leaves **11,622 B** for net adapter growth under the 1,420,000 B
recovery target. Remeasure the combined build before deciding on extraction.

| Repeat image | Median ready (ms) | Median idle RSS (B) | Concurrent output peak RSS (B) |
| --- | ---: | ---: | ---: |
| Release features | 19.000 | 7,913,472 | 11,288,576 |
| Without Container | 19.349 | 7,847,936 | 11,288,576 |

For each signed multicall, a temporary offline probe launched `nxa server
--port 0` seven times with fresh isolated HOME, XDG and temporary directories
and no provider. Time from spawn to the first successful loopback `/health`
response (`status=ok`, `task_views=true`); sample `ps -o rss= -p "$pid"`
one second later and multiply KiB by 1,024. These are Server measurements,
not launcher or WebView startup.

For one separate peak sample per binary, an authenticated loopback provider
started two local background commands with tool networking disabled. Release
both via a workspace marker; each runs `dd if=/dev/zero bs=10000000 count=1`
once per stream, concurrently. Both exited zero. Paging each of four streams
confirmed 10,000,000 bytes, 9,983,616 discarded and 16,384 retained. Record
the Server's `wait4` high-water RSS after SIGTERM, excluding children.
With `bs=100000 count=100` and each writer's exit checked directly, the
release-feature build reported `end=9,997,408` on stdout instead of
10,000,000. A short read could leave less than 8 KiB in a 64 KiB drain
quantum. The next read consumed a full block but only the portion fitting
the staging buffer reached the task's absolute byte cursor.

After bounding each read by the remaining quantum in the working tree on
`baae8ca2`, both rebuilt images passed the mounted checks. The short-read
regression `task_staging_drain_short_read_preserves_continuation` failed
before the fix and passed afterward. Repeating the **multi-block** workload
20 times per build yielded exact end, discarded and retained counts for
all 160 streams. Ready and idle are medians of seven starts; peak is the
median of the 20 Server high-water marks. Signed multicall sizes were unchanged.

| Fixed build | DMG (B) | Ready (ms) | Idle RSS (B) | Peak RSS (B) |
| --- | ---: | ---: | ---: | ---: |
| Release features | 1,457,706 | 19.057 | 7,880,704 | 10,469,376 |
| Without Container | 1,408,794 | 19.087 | 7,847,936 | 10,526,720 |

The fixed pair differs by 48,912 B, leaving 11,206 B for net adapter
growth at the first recovery target. Use this pair for follow-up estimates.

### Task 25 combined macOS builds

**Local `0.6.0-beta` candidate, 2026-12-28.** Both ad hoc signed images
passed the mounted checks. Same commands, sampling and release profiles
as below, after updating the workspace version and sharing one cancellation
deadline across sending and waiting for acknowledgement.

| Host | Signed multicall (B) | DMG (B) | Ready (ms) | Idle RSS (B) | Peak RSS (B) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Integrated | 4,474,784 | 1,457,770 | 18.545 | 7,897,088 | 10,608,640 |
| Companion | 4,425,408 | 1,440,710 | 18.812 | 7,733,248 | 10,469,376 |

The integrated image has 16,789 B of usable growth under the strict limit.
Compared with the fixed 25A integrated baseline, idle and peak medians rose
16,384 and 139,264 B respectively. Accept these small differences for this
candidate: all seven starts advertised task views and all 20 four-stream
runs completed on each host with the expected byte counts. Splitting saves
17,060 B but misses 1,420,000 B by 20,710 B. The backend archive adds
348,282 B (719,558 B extracted), bringing both downloads to 1,788,992 B.

Local SHA-256 values identify the tested artifacts, not published builds:

```text
ba62d8c5f785c3649530c4066c536ce67711b1c9974515258d5507da2ba594d5  nxa-macos-arm64.dmg
13a1af1b793b66a39fdcfe8579240264ef981de30ce5e273e8dc84f822eef3aa  measurement-companion/nxa-macos-arm64.dmg
f435fa9a113086a3f6a5bd63beb93176dc6628aa8bbfbd2bd3d0c1a9794eb5d2  nxa-container-backend-0.6.0-beta-aarch64-apple-darwin.tar.gz
```

**Pre-bump comparison (`0.5.4-beta.1`).**

Working tree on `baae8ca2`, same toolchain, version, signing and release
profile as above. Repeat the release command in a fresh directory and add
`sh scripts/package-macos-dmg.sh --measurement-companion "$out"`. Check
`$out/measurement-companion/nxa-macos-arm64.dmg` with the same mounted
script. Both passed, including the offline Server and Headless coding loop.
Repeat the seven-start and 20 multi-block output probes above on each app.

| Host | Signed multicall (B) | DMG (B) | Ready (ms) | Idle RSS (B) | Peak RSS (B) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Integrated, release features | 4,474,800 | 1,457,938 | 13.077 | 7,897,088 | 10,469,376 |
| `container-companion,session-tasks-internal` | 4,425,424 | 1,440,110 | 16.353 | 7,962,624 | 10,665,984 |

The integrated build leaves 16,621 B under the strict gate. Startup varied
between runs; do not infer a speedup over 25A. The companion saves 17,828 B
on the DMG, not the 48,912 B suggested by disabling Container. Relative to
the fixed no-Container control, the host's policy, leases, grants, tool
descriptors, framing and supervision cost 31,316 B. This misses the first
recovery target by 20,110 B. The higher local peak (+196,608 B versus the
combined integrated build) is a measured tradeoff, not evidence of a leak.

`extensions/apps/container/package-backend.sh "$out/backend"` produced a 348,045 B native
archive (719,560 B extracted: 717,728 B executable, 1,063 B license and
769 B manifest). The checksum and ad hoc signature verified after extraction.
Running Container therefore requires **1,788,155 B** for the two downloads,
excluding existing Docker and image prerequisites. Median spawn through
the first `ready` frame was 3.709 ms (one warm-up, seven fresh processes,
without image inspection). Sampling `ps -axo pid=,ppid=,rss=,comm=` about
every 120 ms during `core_workflow.py --multicall --container` and summing
the direct Server or Headless process and its backend gave peak samples of
11,780,096 and 12,419,072 B for the installed release binary before and
after rollback. These samples include shared pages twice, exclude Docker
and its guests, and are not comparable to the local output stress probe.

The separately installed [Goal package](../extensions/apps/goal/README.md)
was 9,163 B compressed and 28,209 B installed, excluding Node. Its measured
median start through the first loopback request was 70.29 ms; median summed
Node and Headless RSS was 91,930,624 B. Neither optional package is fetched
on first launch.

### Original build resource inspection

`size -m` reported `__text` of 3,004,492 vs 2,875,736 B. Counting exact
matches of the minified [build outputs](../crates/nxa-server/build.rs)
in both signed binaries found one copy each of `app.js` (251,648 B),
`app.css` (81,233 B), `i18n.mjs` (1,898 B) and `zh-CN.mjs` (28,719 B).
These are uncompressed sizes, not additive DMG savings.

The [Rust presets](../crates/nxa-config/src/presets.rs) and the separate
[configuration helper](../scripts/config.sh) both carry provider origins
and protocols, including DeepSeek, OpenCode Go and OpenAI. The helper
occupies 28,204 B before compression. Removing repeated labels or origins
would not remove the host's responsibility for validating destinations.

## macOS desktop package size

Local Apple Silicon builds of `0.3.0-alpha` compare the previous packaging
settings against the size-focused `release-package` profile. Both include the
same server features, including optional container support.

| Artifact | Previous build | Size-optimized build | Reduction |
| --- | ---: | ---: | ---: |
| `.app` on disk (`du -sk`) | 5,960 KiB | 4,124 KiB | 30.8% |
| Bundled `nxa-server` | 5,738,256 bytes | 3,913,024 bytes | 31.8% |
| DMG | 2,715,501 bytes | 1,468,701 bytes | 45.9% |
| App ZIP | 2,219,141 bytes | 1,671,112 bytes | 24.7% |

The `0.3.0-alpha` build used `opt-level = "s"`, full LTO, one codegen unit,
and symbol stripping, and stripped local symbols from the Swift launcher.
The DMG uses LZMA (`ULMO`), which
needs macOS 10.15 or later; the bundle targets macOS 13. Current packaging uses
HFS+ inside the DMG and rejects images of 1,474,560 bytes or more. At the time,
CLI archives used the standard `release` profile.

For `0.4.2-beta.3`, the [macOS packager](../scripts/package-macos-dmg.sh)
uses `opt-level = "z"` and disables LLVM machine outlining for the final
arm64 multicall binary. Local comparison with rustc 1.99.0 / LLVM 23.1.1,
the same Web assets and icons, and the same Swift SDK overlay:

| Machine outlining | Bundled `nxa` | Repacked DMG |
| --- | ---: | ---: |
| Default | 3,979,488 B | 1,488,317 B |
| Disabled | 4,315,776 B | 1,396,401 B |

Keeping repeated instruction sequences inline cost 336,288 bytes on disk
but saved 91,916 bytes in the compressed image. Recheck both sizes when
updating LLVM. Packaging warns at 1,450,000 bytes and still rejects a DMG
of 1,474,560 bytes or more.

The local command-plugin preview measured **1,314,257 bytes** as HFS+/ULMO
with the unchanged launcher reused from the previous macOS preview. The image
verified and mounted on macOS 26.3.1 arm64, and the mounted app passed
strict signature verification. At that time, a newly compiled Swift launcher
was not measured because the local Command Line Tools reported duplicate
`SwiftBridging` modules.

A `opt-level = "z"` build was also measured: about 90 KB smaller than this one
on every artifact, but demo-session round trips were 8–20% slower in both fresh
and long sessions. It was not adopted.

In 25 interleaved server launches per build, median time from process start to
loopback `/health` went from 3.6 ms to 4.1 ms (p95: 5.2 ms to 4.9 ms). The
optimized build had a 725.8 ms first-run sample. This measures server readiness,
not when the WebKit workspace becomes interactive.

### macOS packaged Web assets (0.5.2-beta.0)

On 2026-12-23, two local arm64 builds used Rust 1.99.0, the same Swift
module-map overlay, `container` and the normal signed HFS+/ULMO packager.
The second build minified `app.js` and `app.css` with esbuild 0.28.2 before
embedding. No minifier or extra decoder is installed with the app.

| Assets | Signed multicall binary | Repacked DMG | Usable headroom |
| --- | ---: | ---: | ---: |
| Original | 4,575,040 B | 1,466,278 B | 8,281 B |
| Minified | 4,378,048 B | 1,442,186 B | 32,373 B |

The measured DMG saving was 24,092 bytes in this pair of builds. The
installed CLI and PTY checks passed. A local Chrome smoke test against the
packaged server loaded the minified assets, opened Settings and switched
to Simplified Chinese. This did not exercise the native WebKit window.

### Runtime store writes (0.5.2-beta.0)

With the same minified assets, routing input, intent, outcome and source
writes through one blocking worker implementation reduced the signed binary
to 4,361,568 B and the DMG to **1,440,970 B** (33,589 B usable headroom).
The 16,480 B binary reduction translated to 1,216 B in this DMG comparison.
The source batch now moves into the worker instead of being cloned again.
The default runtime suite passed (478 tests, 3 skipped), as did the
installed CLI and PTY checks.

Two final-link probes produced 1,441,238 B with forced frame pointers and
1,440,946 B with explicit LLVM function merging. Neither justified changing
the packager: a 24 B difference in a single image pair is inconclusive.

### Unified macOS sessions (0.5.2-beta.0, 2026-12-24)

Apple Silicon, `release-package`, `container`, minified Web assets with
Simplified Chinese enabled. Same Swift module-map overlay as the baseline.
Headroom is measured against 1,474,559 B (the largest permitted image).

| Build | Signed multicall B | DMG B | Change from runtime baseline B | Headroom B |
| --- | ---: | ---: | ---: | ---: |
| 22B client cutover probe | 4,410,976 | 1,460,766 | +19,796 | 13,793 |
| 22C with session CLI | 4,443,856 | 1,472,922 | +31,952 | 1,637 |

The final image exceeded the 1,450,000 B warning threshold. The mounted
copy passed signature, CLI, Server, Headless and PTY checks. The installed
session fixture exercised v5 migration, read-only preview, version-checked
deletion, renumbering and rejection of a repeated stale command. Fresh
executable copies sometimes timed out before `--version` on this host;
the session fixture now runs before the timed dispatch checks.

After Linux integration, removing built-in revision 5 conversion reduced
the signed macOS multicall from 4,443,856 to 4,378,016 B and the DMG from
1,473,998 to 1,452,610 B (21,388 B saved, 21,949 B headroom). The image
still exceeds the warning threshold. Mounted checks passed with a direct
revision 6 fixture, including rejection of the removed command. The
standalone macOS script was tested separately against the signed binary.

Run the `nxa-session` `release-package` test binary with `--ignored
--nocapture measure_history_reads` under `/usr/bin/time -l`, in a fresh
process for each `NXA_BENCH_BATCHES` value. Each batch contains 256
one-KiB prompts. The minimum and default are four batches, enough for ten
100-record reverse pages. Cold means a new store handle, not a flushed OS file cache.
Warm tail (64 items) and reverse page (100 items) are means of ten calls.
Peak RSS includes fixture creation. Single local samples, not CI thresholds.

| Batches | Log B | List ms | Cold selection ms | Warm tail ms | Reverse page ms | Peak RSS B |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 8 | 2,276,760 | 0.154 | 2.866 | 0.422 | 0.489 | 4,816,896 |
| 64 | 18,226,737 | 0.066 | 16.744 | 0.313 | 0.351 | 4,521,984 |
| 256 | 72,939,633 | 0.048 | 67.440 | 0.383 | 0.347 | 4,620,288 |

### Full LTO adoption for writable Helpers

The writable Helpers candidate was measured on Apple Silicon macOS 26.3.1 with
rustc 1.99.0, the `aarch64-apple-darwin` target, the `release-package` profile,
and the same `nxa-server/container` feature set. Each clean build used a fresh
target directory and `CARGO_PROFILE_RELEASE_PACKAGE_LTO`; all three kept
`opt-level = "s"`, one codegen unit, and symbol stripping. The DMGs were built
by placing each server binary into the same signed app template, then signing,
verifying, and creating HFS+/ULMO images.

| LTO | `nxa-server` | DMG | Clean build (one sample) | Build peak RSS |
| --- | ---: | ---: | ---: | ---: |
| disabled | 4,420,880 B | 1,401,445 B | 29.6 s | 464 MiB |
| `thin` | 4,154,384 B | 1,348,977 B | 23.8 s | 603 MiB |
| `fat` | 3,286,512 B | 1,196,760 B | 35.9 s | 724 MiB |

Thirty launches per build were interleaved in randomized order. Warm startup is
the time from process spawn to loopback `/health`; the first launch after each
build was excluded because of first-execution security scanning. Helper,
Collect, and search timings came from one warm server per build and an offline
loopback model, so no live provider or paid request participated.

| LTO | Warm startup p50 / p95 | Idle RSS p50 | Helper workflow p50 / p95 | Search p50 / p95 |
| --- | ---: | ---: | ---: | ---: |
| disabled | 4.25 / 5.30 ms | 3,248 KiB | 52.07 / 173.96 ms | 7.17 / 21.13 ms |
| `thin` | 4.54 / 6.42 ms | 3,096 KiB | 53.70 / 80.45 ms | 6.37 / 10.54 ms |
| `fat` | 4.47 / 5.21 ms | 2,848 KiB | 47.71 / 138.30 ms | 7.12 / 14.92 ms |

Full LTO was adopted because it produced the smallest binary and DMG without a
measured startup or RSS regression. The final 1,196,760-byte DMG is 14.6% smaller
than the same build without LTO and 18.8% below the 1,474,560-byte gate. Workflow and
search p95 values varied between samples, so this run does not establish that
one configuration is faster in those paths. Clean build time was sampled once
per configuration; Thin LTO finishing first in this run is not a general claim.

The local Swift compiler still reports duplicate `SwiftBridging` modules. The
launcher for these images was compiled with a temporary, invocation-only VFS
overlay for that duplicate module map; no system toolchain files were changed.
This is a local packaging workaround, not a change to the packaging script's
requirements.

## Linux x86_64 integrated archive size

Local `0.4.1-beta.3` comparison: `x86_64-unknown-linux-gnu`, Rust 1.99.0,
Debian Bookworm under Docker Desktop on Apple Silicon, locked dependencies, and
the same multicall commands, embedded Web assets, `container` feature and
installer layout in all builds. Sizes are in bytes; these are not published
release sizes.

| Build | ELF | `.tar.gz` | XZ recompression trial |
| --- | ---: | ---: | ---: |
| Standard `release` | 15,148,928 | 5,099,878 | 3,005,460 |
| Full LTO, stripped, `opt-level = "s"` | 5,516,424 | 2,440,186 | 1,706,824 |
| `release-linux-package` (`opt-level = "z"`) | 5,063,920 | 2,214,005 | 1,572,424 |

The `s` trial substituted its rebuilt ELF and updated the manifest. The new
packager produced the `z` archive directly, reducing the `.tar.gz` by 56.6%.
Its SHA-256, offline install into a path with spaces, CLI smoke, both PTY
fixtures, Server health and all nine embedded Web assets passed. The `container`
feature was retained, but no workload container or live provider was run.
The experimental XZ column uses the x86 BCJ filter followed by LZMA2; it does
not change the release archive format.

The 500,000-byte target was not reached. The `z` build's `.text` section alone
is 1,067,716 bytes when compressed separately with the same XZ filters. That
is a diagnostic, not a prediction of its contribution inside the archive.

## Native CLI archives at M0 close

These local `0.2.4-alpha` archives used rustc 1.99.0, locked dependencies, the
standard release profile, and the `nxa-tui/container` and
`nxa-server/container` features. They differ from the default-feature TUI
startup builds. Sizes below are in bytes.

| Artifact / installed file | macOS arm64 | Linux x86_64 |
| --- | ---: | ---: |
| `nxa-tui` | 5,935,488 | 6,935,392 |
| `nxa-server` | 4,253,344 | 4,805,376 |
| `nxa-headless` | 2,456,624 | 2,808,864 |
| `nxa-config` | 26,191 | 26,191 |
| Four installed commands | 12,671,647 | 14,575,823 |
| Complete `.tar.gz` archive | 4,700,780 | 5,173,727 |

The archives include the offline installer, license, and checksum/provenance
manifest. The source trees were dirty; these are not published, signed,
notarized, or reproducible-build claims. Extracted installation and command
smoke checks passed on the two reference hosts. Per-file hashes and build
metadata: [macOS](tasks/evidence/distribution-release-macos-m0-close.json) ·
[Linux](tasks/evidence/distribution-release-linux-m0-close.json).

## Raspberry Pi 3 compatibility probe

Recorded on **2026-11-10** on one Raspberry Pi 3 Model B+ Rev 1.3 (4× ARMv7,
1.4 GHz configured, 927 MiB RAM, 802 MiB available), running Raspbian GNU/Linux 9
(Stretch), Linux 4.14.34-v7+, glibc 2.24, Python 3.5.3, and GCC 6.3.0. The custom
`0.3.0-alpha` build used rustc 1.99.0 and `armv7-unknown-linux-musleabihf` with
default features (no container support). `nxa-config` is a shell script.

| Installed command | Bytes |
| --- | ---: |
| `nxa-tui` | 6,083,936 |
| `nxa-server` | 4,717,064 |
| `nxa-headless` | 2,718,328 |
| `nxa-config` | 26,191 |
| Total | 13,545,519 |

| Measurement | Samples | Result |
| --- | ---: | --- |
| Server spawn → `/health` | 3 | 44.0 ms first; 14.2 / 14.4 ms subsequent |
| TUI `--check-config` | 3 | 6.8–7.1 ms |
| TUI `--help` | 3 | 5.9–6.1 ms |
| Headless scripted one-shot | 3 | 8.5–16.4 ms; peak RSS 4,512–4,524 KiB |
| Server idle RSS / VmHWM | 1 | 3,668 / 4,192 KiB; 6 threads |
| TUI idle RSS / VmHWM | 1 | 3,404 / 3,404 KiB; 1 thread |
| Server idle CPU | 10 s | 0.0% (process-specific sampling) |
| Loopback `/health` | 20 | p50 5.13 ms; max 35.87 ms |
| LAN `/health` through proxy | 20 | p50 34.00 ms; max 151.23 ms (Wi-Fi) |
| LAN proxy RSS / VmHWM | 1 | 12,964 / 13,176 KiB; 1 thread |
| Tetris Python test server RSS | 1 | 12,876 KiB; 2 threads |

Provider-dominated runs took 7.711 s (2 turns, 1 tool call), 16.230 s (7 turns,
10 tool calls), and 134.865 s (11 turns, 13 tool calls). A later run was
cancelled after 63.167 s. The session store was 212 KiB and the workspace 48 KiB.
The board was at 600 MHz (idle scaling) and 56.4 °C; background kernel/fbcp
activity made system load unsuitable as an agent CPU metric.

Stretch is end-of-life. This was not a supported deployment baseline, a
controlled benchmark, or a test of container mode, TUI interactivity, or
long-session memory growth. `host_exec` needed a locally built bubblewrap 0.3.3
and a `/usr/bin/true` compatibility symlink; otherwise it failed closed. The
LAN test used a separate header-rewriting proxy because the server accepts only
loopback Host/Origin. LAN HTTP was unencrypted and did not provide a secure
context for PWA installation.

## Raspberry Pi Zero W long-session probe (0.5.2-beta.3)

Recorded on **2026-12-25** on one Raspberry Pi Zero W Rev 1.1 (ARMv6 single-core,
432 MiB RAM, Raspbian GNU/Linux 10 Buster, Linux 4.19.97+), using the installed
`0.5.2-beta.3` ARMv6 build. These are post-run observations from one live
113-turn session, not a controlled benchmark or a memory-leak verdict.

Session `sess-tui-1c6e-18f45704ba8e370a-0` (Tetris build and HTTP service
deployment) ran `rae096b32e02631e8-1`:

| Measurement | Result |
| --- | ---: |
| Outcome | `Completed`; `data_dropped=false`; terminal delivered |
| Wall time | 2,847,788 ms (47 min 27.8 s) |
| Turns / calls | 113 / 130 |
| Tool intents persisted | 129: `host_exec` 102, `host_write` 13, `host_patch` 13, `host_list` 1 |
| Tool outcomes persisted | 118 succeeded, 11 failed, 1 denied |
| Output-limit recovery | Not used; no `LimitReached` |
| Planning reserve / request cap | 65,536 / 65,536 tokens |
| Provider-reported input / output maximum | 194,261 / 25,476 tokens |
| Heuristic estimated input maximum | 243,358 tokens |
| Provider access recovery | One turn-12 `Protocol` failure; first retry (1 s delay) recovered and the run completed |
| Provider round trips | 114 requests; 1,798 s total (mean 15.77 s, median 8.5 s, p90 28 s, max 148 s) |
| Post-response to next dispatch | 1,039 s total (median 1 s, p90 33 s, max 139 s) |
| `nxa-tui` RSS / PSS after completion | 5,748 / 5,748 KiB; one thread; 32 KiB `VmSwap` |
| `nxa-tui` peak RSS `VmHWM` / `VmPeak` | 69,260 / 73,948 KiB |
| `nxa-tui` CPU | 1,289.0 s over 6,895 s process elapsed (18.7% of one core); 10 s idle sample after completion: 5.8% of one core |
| System memory after completion | 432 MiB total, ~106 MiB used, ~256 MiB available; ~58 of 100 MiB swap used system-wide |
| Deployed Python service | `0.0.0.0:8080`, `GET /` 200 OK, 8,795 B page; RSS 12,996 KiB |
| Session event file | 1,040,356 B (`events.jsonl`, 505 lines) |

The system-wide swap in use was dominated by other desktop services, not this
process. The TUI's 32 KiB swap and the later 5.6 MiB RSS show no retained
memory growth in this session, while the 67.6 MiB peak is an observed transient
worth leaving headroom for on 432 MiB systems.

Provider latency and post-response work account for most wall time; the Pi was
mainly waiting. The post-response-to-dispatch gaps include tool execution,
local processing, persistence, rendering and request preparation, and were not
decomposed. The log field `estimate_scale_millis` (1,013–1,250 here) is a
token-estimate calibration factor, not elapsed time; token-estimation CPU cost
was not isolated. The idle 5.6 MiB RSS breaks down into 2,120 KiB of mapped
executable text (`nxa-tui`), 508 KiB of heap, 3,076 KiB across 75 unnamed
anonymous mappings, and 44 KiB of stack. The 10 s idle sample after the run
recorded 58 CPU ticks (5.8% of one core) and 80.6 voluntary context switches/s.
Together with the loop's 50 ms tick and 20 ms input poll, idle wakeup frequency
is a candidate, but the cause was not profiled; this is not proof of a
steady-state cost or a battery/always-on acceptance.

The raw memory snapshot, per-mapping aggregation, system process/swap tables,
file sizes, session/timing metadata and collection caveats are in the
[Pi Zero W memory baseline evidence](tasks/evidence/pi-zero-w-memory-baseline-2026-12-25.json).
That evidence contains only a post-run snapshot plus historical `VmHWM`/`VmPeak`;
it does not attribute the 67.6 MiB peak to a mapping. Capture active-run
`smaps_rollup` samples before optimizing that peak.

Sources: `~/.local/state/nxa/logs/tui-runtime.log`, the session's
`events.jsonl`, `/proc/<pid>/status`, `/proc/<pid>/stat`,
`/proc/<pid>/smaps`, `/proc/<pid>/smaps_rollup`, `/proc/meminfo`, and loopback
requests to the deployed service. Limitations: one live session,
provider-dependent latency, no reboot or service auto-start test, no
multi-session soak, and no interactive typing or display latency measurement.
The installed build predates the follow-up provider recovery observability
change, so the log records the error category but not the later phase, HTTP
status and safe message fields.

## Raspberry Pi Zero W live coding session (2026-12-26)

Recorded on **2026-12-26** on the same Raspberry Pi Zero W Rev 1.1 (ARMv6
single-core, 432 MiB RAM, Raspbian GNU/Linux 10 Buster, Linux 4.19.97+), using
the installed nxa binaries dated 2026-12-24/25. These are post-run
observations from one live coding session, not a controlled benchmark. The
session built and deployed a WorldBox-like 2D civilization
simulation (`world-box`: C++17 simulation engine + HTTP server + Canvas web
client) and ended with the game serving on `0.0.0.0:8080`.

The canonical single task prompt (English) was:

> Build an ambitious miniature civilization simulator inspired by WorldBox on this Raspberry Pi Zero W.
>
> Create a living procedural world with autonomous inhabitants, resource gathering, settlements, reproduction, trade, civilization development, and dynamic interactions. Allow players to observe and influence the world through a beautiful, interactive browser-based interface.
>
> The simulation engine must run on the Raspberry Pi itself, while the browser handles rendering and player interaction.
>
> Host the game on port 8080, binding to 0.0.0.0 so I can access it from another device on my local network. Provide the actual access URL when finished. Do not expose it to the public internet.
>
> You have complete creative and technical freedom. Choose the architecture, language, game mechanics, and visual style yourself.
>
> Optimize for the Pi's limited CPU and memory. Include an in-game performance panel showing actual server CPU usage, memory consumption, simulation tick rate, and population size.
>
> Test, debug, and optimize autonomously until the game is playable. Leave the game server running after completion.
>
> Surprise me with what this tiny computer can do.

Session `sess-tui-34fd-18f4b482dc8e07d9-0` (project `world-box`):

| Measurement | Result |
| --- | ---: |
| Run 1 (`r69058ff6f03c31e9-1`) | `Failed (Timeout)` after 1,774,983 ms (29m35s); 31 completed turns + timed-out turn 31; 54 calls |
| Manual resume | User input `go on`; 2m21s inter-run gap |
| Run 2 (`r69058ff6f03c31e9-2`) | `Completed`; 201 turns; 377 calls; `elapsed_ms=22,520,469` (**6h15m20s**) |
| Session wall time | **6h47m16s** (12:50:29–19:37:45 CST); `data_dropped=false`; terminal delivered |
| Persisted intents (both runs) | 430: `host_patch` 255, `host_exec` 152, `host_write` 22, `host_list` 1 |
| Run 2 tool outcomes | 349 succeeded, 27 failed (run 1: 52 succeeded, 2 failed); no denials |
| Provider round trips (run 2) | 201 dispatches; 3,922 s total wait (mean 19.5 s, median 12 s; 113.7 output tokens/s) |
| Post-response → next dispatch (run 2) | 18,598 s (5h09m58s; 82.6% of run time); 54 gaps >60 s totaling 17,993 s; longest 644 s after turn 185 |
| Transient retries | 7 `Protocol` retries (1–5 s backoff) all recovered; one run-1 `Timeout` failure was terminal (600 s cap) |
| Pre-compaction pruning | 11 events, all `summary call skipped`; no LLM summary call |
| Run 2 provider tokens | input 79,517,804 (cache read 78,955,776; fresh 562,028; **99.29%** hit), output 445,766; peak input 662,713 tokens |
| Run 1 provider tokens (31 usage rows) | input 1,497,638 (cache 1,366,784; fresh 130,854; 91.26% hit), output 125,477; timed-out turn unknown |
| Combined two runs | input 81,015,442 (fresh 692,882), output 571,243; cache hit **99.14%**; est. list cost ≈ **$0.69** |
| Run 2 limits used | 201/500 turns, 377/4,096 calls, 6h15m/24h duration |
| `nxa-tui` memory at end | RSS 10,640 KiB; VmHWM 69,580 KiB; VmPeak 74,192 KiB; VmSwap 616 KiB; 1 thread; lifetime CPU 37.3% of one core |
| `worldbox` service memory | RSS 4,912 KiB; VmHWM 4,964 KiB; VmSwap 0 KiB; lifetime CPU 4.9% |
| System memory at end | 432 MiB total, 285 MiB available; swap ~99 of 100 MiB used (earlier compile/Chromium peaks plus desktop services) |
| Deployed service | `0.0.0.0:8080`; `GET /` 200 (21,733 B); `/health` `{"ok":true}`; year 43.9, population 547, 16 settlements, 8 kingdoms; tick 2.61 ms, 10.0 tps, 4.8 MiB reported RSS |

Wall time was dominated by local execution on the single-core Pi: run 2
provider waits were only 1h05m, while 5h10m went to tool/local gaps. Heavy
operations included 38 shell commands referencing `g++`/`make` (full rebuilds
of six C++ translation units with `-O2`, ~2–4 minutes each), 28 `wbtest`
simulation regressions (multi-seed, 23-year presim loops), 22 headless
Chromium runs (page ready observed at 30–74 s), 16 `node --check` runs and 42
Python analysis invocations. Headless Chromium and compilation peaks also
explain the near-full system swap; `nxa-tui` itself ended at 10.6 MiB RSS and
the game process at 4.9 MiB.

The temporary deploy files (`deploy/start.sh`, `deploy/microcosm.service`)
launch `worldbox --port 8080 --host 0.0.0.0 --web web` as a transient
`microcosm-world` unit (`Restart=always`) through the user's systemd manager
(`DBUS_SYSTEM_BUS_ADDRESS=unix:path=/run/user/1000/bus`). It was active and
running at collection, but is not boot-enabled; after a reboot run
`deploy/start.sh` or install the unit. The built artifacts on the Pi total
224,084 bytes of C++ sources and header (six `.cpp` translation units
including `server.cpp`, plus `world.hpp`) and 262,700 bytes of Web assets;
`worldbox` is 322,660 bytes.

The run 1 provider timeout, root cause, and cross-harness comparison are in
the [provider timeout incident review](review/PROVIDER_TIMEOUT_INCIDENT_REVIEW_2026-12-26.md).
The raw aggregated snapshot, per-run token/cache totals, timing gaps, memory
and service state are in the
[Pi Zero W live-session evidence](tasks/evidence/pi-zero-w-live-session-2026-12-26.json).

Limitations: one live session on provider-dependent latency; timing gaps were
not decomposed per tool; cost is an estimate at list prices rather than
subscription billing; `output_tokens` does not separate reasoning. A later
follow-up session, titled `Add i18n to the whole game with English as the
default language`, adds English-default localization; it is recorded separately
below and later showcase work is outside these numbers.

### i18n follow-up (2026-12-26)

Follow-up session `sess-tui-34fd-18f4cbb5eb4fdc5c-1`, titled `Add i18n to the
whole game with English as the default language`, ran on the same Pi Zero W
and provider route. It added English-default localization (with Chinese
switchable) across the C++ engine server and the Canvas Web client.

| Measurement | Result |
| --- | ---: |
| Run 1 (`r95c9b6a74d64dfc-1`) | `Completed`; 289 turns; 397 calls; `elapsed_ms=9,172,397` (**2h32m52s**; 19:56:07–22:28:59 CST) |
| Run 1 persisted intents / outcomes | 397 (`host_exec` 216, `host_patch` 131, `host_read` 25, `host_write` 23, `host_list` 1, `host_search` 1); 380 succeeded, 17 failed |
| Run 1 provider tokens | input 75,326,451 (cache read 74,921,984; fresh 404,467; **99.46%** hit), output 193,264; peak input 410,966 tokens |
| Run 1 timing | provider wait 3,115 s (mean 10.8 s, median 9 s); post-response gaps 6,057 s (16 gaps >60 s totaling 5,093 s; longest 1,926 s after turn 235 during a hung smoke test) |
| Run 1 cost / resilience | est. list cost ≈ $0.40; 0 pre-compaction prunings, 0 provider retries; no `LimitReached` |
| Deployment follow-up (`r95c9b6a74d64dfc-2`) | `Completed` in 2m57s (7 turns, 6 `host_exec` calls) after user input `帮我重启吧`; restarted `microcosm-world`, verified live 8080 (PID 4549) |
| Follow-up tokens | input 2,901,676 (cache 2,896,128; 99.81% hit), output 3,188; ≈ $0.01 |
| Combined two runs | input 78,228,127 (fresh 410,015; 99.48% hit), output 196,452; est. cost ≈ $0.41 |
| Code changes | +`src/i18n.cpp` (785 lines), +`src/i18n.hpp` (115), +`web/i18n.js` (502); totals now 6,114 lines C++/headers and 5,181 lines Web JS/CSS/HTML; `README.md` 111 lines; `worldbox` 310,580 B (22:24) |
| Localization model | default `en`; `zh` toggle; `?lang=` → `localStorage` (`microcosm.lang`) → default; 280 English entries keyed by Chinese msgid, 88 static Chinese fallbacks, 277 `app.js` keys with 0 missing; server `lang` query and localized API payloads |
| Verification | new binary on test ports 8079/8078: `/`, `/i18n.js`, `/app.js` 200; headless DOM en (`html lang=en`, World, Microcosm) and zh (`zh-CN`, 世界, 方寸纪元); live 8080 after restart: `/i18n.js` 200 `application/javascript`, `/api/state?lang=en` English names/events vs `lang=zh` Chinese |

The first i18n run self-verified on test ports but ended without restarting the
live 8080 unit (still PID 14381 with the old binary), leaving the new
`index.html` referencing a `/i18n.js` the old server answered with `404
text/plain`; the user-triggered follow-up run restarted `deploy/start.sh` and
verified the live English deployment. Details and lessons are in the
[i18n follow-up review](review/I18N_FOLLOW_UP_REVIEW_2026-12-26.md); the
aggregated snapshot is in the
[Pi Zero W i18n evidence](tasks/evidence/pi-zero-w-i18n-session-2026-12-26.json).

Limitations: one follow-up session; translation quality was checked by scripted
key parity, HTTP and headless DOM checks, not by human review of every string;
helper scripts (`/tmp/gen_i18n_js.py`, `/tmp/smoke_client.js`) were not added to
the project; the `-O3 -pipe` full rebuild took about 10 minutes on the Zero W
and kept system swap near full; the transient service unit is not boot-enabled
and a restart resets the in-memory world.

## Task 17 Stage 2: stdio backend (macOS arm64)

Measured on 2026-12-06 on one local Apple Silicon host. The affected revision was
`a005c1fd652e168b3a7c13682aa676ca14b48adf`, built with rustc 1.99.0
(`b940084d7 2026-09-28`). Hardware: `sysctl -n machdep.cpu.brand_string` =
`Apple M4`; `hw.memsize` = 17,179,869,184 bytes (16 GiB). The build was the
ordinary `release` profile without the `container` or `demo` features:

```sh
cargo build --release -p nxa-tui -p nxa-headless --locked --offline
```

The release TUI was built with demo support disabled. With the requested empty
temporary `HOME`/XDG roots, the in-process TUI reached its first frame, but
`--backend stdio` exited before the first frame because the child rejected
`session.create` without a model; the PTY capture contained 916 bytes and ended
with `stdio backend rejected session creation`. The same change that added these
measurements fixes this: the child now accepts a session without a model and
rejects only `submit`, matching the in-process TUI. To obtain comparable startup
numbers for both modes, the readiness, RSS and CPU runs used one minimal
temporary user configuration instead of an empty one. It selects one
Chat Completions provider/model with a dummy environment credential and a
loopback endpoint; no run was submitted and no provider request was made:

```json
{"revision":2,"providers":[{"id":"perf","display_name":"Perf","adapter":"direct","protocol":"chat_completions","endpoint":"http://127.0.0.1:9/v1","credential":{"env":"NXA_PERF_KEY"},"default_model":"perf-model"}],"models":[{"id":"perf-model","provider":"perf","name":"perf-model"}],"favourites":[],"recent":[]}
```

The file was placed at `$XDG_CONFIG_HOME/nxa/config.json`, with
`NXA_PERF_KEY=offline-test-key`; `HOME`, `XDG_CONFIG_HOME`, `XDG_DATA_HOME` and
`XDG_STATE_HOME` pointed into one temporary directory per batch.

### PTY first echoed composer input

`tools/perf/readiness.py` sampled PTY `ECHO` off, wrote one random
16-character token into the focused composer, and observed the complete token
on one reconstructed screen row. One discarded launch warmed each mode before
the 20 measured warm launches. Command shape:

```sh
HOME="$TMP" XDG_CONFIG_HOME="$TMP/config" XDG_DATA_HOME="$TMP/data" \
XDG_STATE_HOME="$TMP/state" NXA_PERF_KEY=offline-test-key \
python3 tools/perf/readiness.py ./target/release/nxa-tui --mode ready --runs 20 \
  --require 'composer (fixed)' --probe-composer --json "$TMP/in-process.json" \
  -- --backend in-process

HOME="$TMP" XDG_CONFIG_HOME="$TMP/config" XDG_DATA_HOME="$TMP/data" \
XDG_STATE_HOME="$TMP/state" NXA_PERF_KEY=offline-test-key \
python3 tools/perf/readiness.py ./target/release/nxa-tui --mode ready --runs 20 \
  --require 'composer (fixed)' --probe-composer --json "$TMP/stdio.json" \
  -- --backend stdio
```

The table reports `input_probe.spawn_to_response_ms` (spawn to observed
composer response) and the harness's `ready.ms` (spawn to required frame
output) separately.

### Backend readiness

`tools/perf/stdio_ready.py` spawned the child, wrote one revision-1 `hello`
frame, and timed until the decoded `ready` frame. One warm-up launch was
discarded; the next 20 were measured. Each child used a fresh temporary
`HOME`/XDG set via `--home`.

```sh
python3 tools/perf/stdio_ready.py ./target/release/nxa-headless -n 20 \
  --warmup 1 --home "$TMP/ready-home" --build-profile release \
  --json "$TMP/child-ready.json"
```

`nxa-server` was not involved in this measurement.

### Memory and idle CPU

A small PTY launcher started the release TUI in each mode, waited for the
`composer (fixed)` frame, then waited 5 s. Three runs per mode were sampled.
RSS and cumulative CPU time came from
`ps -axo pid=,ppid=,rss=,cputime=,comm=`; the TUI's live descendants were
summed. RSS was read after the 5 s idle window. Idle CPU is the change in
cumulative `cputime` over the following 10 s divided by 10 s (so 0.01 s of CPU
time is 0.1%). The table reports the median of the three samples.

The first five rows below used the minimal temporary user configuration quoted
above, because an empty configuration could not create a stdio session at that
revision. The final row was measured separately after the child learned to
accept a model-less session: it used a genuinely empty temporary `HOME`/XDG set
with no `nxa/config.json` and no `NXA_PERF_KEY`. One discarded launch warmed
the binary; the next 20 stdio launches were measured, all 20 reported
`observed-composer-response`, and all 20 had outcome `ok`.

| Measurement (configuration) | In-process | `--backend stdio` |
| --- | ---: | ---: |
| PTY first echoed composer input, minimal config p50 / p95 / max | 46.34 / 53.92 / 64.26 ms | 46.99 / 75.92 / 270.90 ms |
| PTY frame-ready, minimal config p50 / p95 / max | 17.32 / 28.05 / 43.28 ms | 22.35 / 51.16 / 247.04 ms |
| Child spawn-to-`ready`, minimal config p50 / p95 / max | — | 2.14 / 2.35 / 2.52 ms |
| RSS after 5 s idle, minimal config (median of 3) | 4,432 KiB (TUI only) | 7,312 KiB sum: TUI 4,240–4,320 KiB + child 2,688–3,088 KiB |
| Idle CPU over 10 s, minimal config (median of 3) | 0.1% (0.01 s CPU) | 0.1% (0.01 s CPU) |
| PTY first echoed composer input, empty HOME/XDG p50 / p95 / max | — | 35.16 / 45.83 / 50.57 ms |


Summing RSS double-counts shared pages, including common library and binary
pages, so the stdio sum overstates the additional private memory. The
in-process row is one TUI process; the stdio row is the TUI plus its
`nxa-headless --stdio` child.

### Tail re-measurement

Re-measured on 2026-12-06 at revision
`6fe6e86dc9ebd829c18ba7397c7f7433a8a69fb6` (`git rev-parse HEAD`) on the
same Apple M4 / 16 GiB host with macOS 26.3.1 arm64 and rustc 1.99.0. The
release binaries were rebuilt with:

```sh
cargo build --release -p nxa-tui -p nxa-headless --locked --offline
```

Ten batches of 20 warm runs were measured, alternating modes between batches
(in-process, stdio, in-process, ...). Each batch used a fresh temporary
`HOME`/XDG set with the minimal configuration quoted above and was preceded by
one discarded launch of the same mode. Per-batch JSON was retained under
`target/tail-remeasure/batches/`. The command shape for each batch was
`MODE` alternating and `TMP` fresh per batch; the discarded launch used the
same command with `--runs 1`:

```sh
HOME="$TMP" XDG_CONFIG_HOME="$TMP/config" XDG_DATA_HOME="$TMP/data" \
XDG_STATE_HOME="$TMP/state" NXA_PERF_KEY=offline-test-key \
python3 tools/perf/readiness.py ./target/release/nxa-tui --mode ready --runs 20 \
  --require 'composer (fixed)' --probe-composer --json "$TMP/measured.json" \
  -- --backend "$MODE"
```

All 200 measured runs were `outcome=ok`; all 200 probes reported
`observed-composer-response`. Timing is
`input_probe.spawn_to_response_ms`.

| Batch | Mode | p50 / p95 / max (ms) |
| --- | --- | ---: |
| 01 | in-process | 32.11 / 40.37 / 40.82 |
| 02 | `--backend stdio` | 32.87 / 39.23 / 46.72 |
| 03 | in-process | 32.24 / 42.99 / 49.01 |
| 04 | `--backend stdio` | 33.92 / 46.27 / 88.21 |
| 05 | in-process | 31.69 / 43.69 / 90.89 |
| 06 | `--backend stdio` | 33.29 / 45.32 / 70.94 |
| 07 | in-process | 31.83 / 71.74 / 228.19 |
| 08 | `--backend stdio` | 32.74 / 47.49 / 50.24 |
| 09 | in-process | 31.61 / 35.66 / 39.48 |
| 10 | `--backend stdio` | 32.80 / 42.20 / 49.91 |

| Pooled (100 runs) | n | p50 | p95 | p99 | max | > 100 ms | > 200 ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| in-process | 100 | 31.94 | 43.69 | 90.89 | 228.19 | 1 | 1 |
| `--backend stdio` | 100 | 33.12 | 46.72 | 70.94 | 88.21 | 0 | 0 |

For child startup alone, `tools/perf/stdio_ready.py` measured 100 warm runs
after one discarded warm-up, with `--home` pointing at a fresh temporary home
containing the same minimal configuration:

```sh
python3 tools/perf/stdio_ready.py ./target/release/nxa-headless -n 100 \
  --warmup 1 --home "$TMP/ready-home" --build-profile release \
  --json "$TMP/child-ready.json"
```

| Child spawn-to-`ready` | n | p50 | p95 | p99 | max |
| --- | ---: | ---: | ---: | ---: | ---: |
| `nxa-headless --stdio` | 100 | 2.12 | 4.28 | 9.16 | 11.46 ms |

No `--backend stdio` run exceeded 150 ms; the largest was 88.21 ms (batch 04,
run index 6), whose JSON recorded `ready.ms` 66.40 ms and `input_probe.ms`
21.76 ms. The only run above 150 ms was in-process (batch 07, run index 3):
`spawn_to_response_ms` 228.19 ms, `ready.ms` 192.58 ms, `first_visible_ms`
189.69 ms, and `input_probe.ms` 35.47 ms. The harness records no finer
internal phases.

## Stage 4 macOS package size probe

Measured on Apple M4, macOS 26.3.1 arm64, Rust 1.99.0, from `d4c65460` plus
the TUI change that lets the stdio child validate container capability. The
Rust artifacts use `aarch64-apple-darwin` and the `release-package` profile
(size optimization, full LTO, one codegen unit, stripped symbols). Both
candidates enable container support in the engine and omit the in-process
backend and test/demo code from the production TUI. The scratch dispatcher
uses the existing Server, Headless and TUI entry-point implementations: A
dispatches Server and Headless from a shared engine with an adjacent thin
TUI; B links them with the thin TUI and adds `headless --stdio` when spawning
itself. Neither duplicates the embedded Web assets or bundles container
images or external runtimes.

The release packager rebuilt the Server baseline but could not compile the
launcher on this host: the local Command Line Tools reported duplicate
`SwiftBridging` modules. For this probe only, each app uses a copy of the
same installed launcher, plist and icon as a template, then is ad-hoc
re-signed and packed into an HFS+/ULMO DMG with the `Applications` link.
Installed bytes sum regular files (including signature resources), not
filesystem blocks or symlink targets. The desktop template is a control for
bundle overhead, **not** a feature-equivalent baseline.

| Layout | Rust files (bytes) | DMG bytes | Installed file bytes | Over size limit |
| --- | --- | ---: | ---: | ---: |
| Desktop template + freshly built Server | `nxa-server` 3,352,608 | 1,220,952 | 3,695,610 | — |
| A: engine + thin TUI | `nxa-engine` 3,965,168; `nxa-tui` 1,797,200 | 2,070,334 | 6,105,804 | 595,774 B |
| B: multicall | `nxa-cli` 4,909,264 | 1,770,018 | 5,252,363 | 295,458 B |

Each template also contains the 258,304 B launcher, 976 B plist and
81,058 B icon. The signature resource manifest is 2,664 B for the desktop
control, 3,098 B for A and 2,761 B for B. A's Server and Headless filenames
are relative symlinks to its engine; B's Server filename is a relative
symlink to its multicall binary.

Both images verified and mounted read-only. Smoke runs from copied apps in
paths with spaces passed ad-hoc signature verification, config validation,
Server health and embedded Web retrieval, scripted one-shot, and the stdio
TUI streaming/cancellation and terminal restoration fixture. A used its
paired engine; B invoked the `tui` subcommand directly and spawned itself.
Standalone handshakes passed 20/20 per layout, but B's standalone readiness
probe used a shell wrapper to adapt the test harness, so those timings are
not a matched A/B comparison. This is not native launcher acceptance.

B was 300,316 B smaller on download, but neither prototype meets the
strict `< 1,474,560 B` gate. Neither is a release candidate. A real cutover
must validate a fresh launcher build and update its process identity check
for the renamed executable instead of assuming that the compatibility
symlink changes the executable path reported by the OS. Finder, login and
restart, upgrade, container workflows, and matched cold/warm and combined
parent/child resource measurements remain release gates.

### B size-optimization follow-up

Repacked the `s` build, then rebuilt B from the same scratch source and
lockfile with only `CARGO_PROFILE_RELEASE_PACKAGE_OPT_LEVEL=z` changed.
Both packages use the original B app as the bundle template and the same
signing, filesystem and compression settings. The comparison keeps all five
surfaces and the container-enabled engine; all seven embedded Web assets
match the source bytes in both binaries. Repacking `s` changed the earlier DMG
measurement by 8 B without changing the installed files' sizes.

| `opt-level` | `nxa-cli` bytes | DMG bytes | Installed file bytes |
| --- | ---: | ---: | ---: |
| `s` | 4,909,264 | 1,770,026 | 5,252,363 |
| `z` | 3,780,352 | 1,628,016 | 4,123,451 |

`z` saved 142,010 B (8.0%) in the DMG. The smaller image still needs
another 153,457 B of savings to fall strictly below 1,474,560 B. The
experiment does not change the production profile or default backend.

The `z` DMG checksum and copied app signature verified. From a path with
spaces the copied app passed config validation, Server/Web and scripted
one-shot smoke, plus stdio TUI streaming, cancellation and terminal
restoration. The container feature was retained, but no container was run.

For warm PTY first echoed composer input, `readiness.py` ran 20 samples per
build in interleaved batches with an empty temporary home and one discarded
warm-up per build. Spawn-to-input p50 / p95 / max was 41.87 / 57.91 / 72.15 ms
for `s` and 40.98 / 64.53 / 99.90 ms for `z`. An earlier batch interrupted by
the outer timeout included a 156.87 ms `z` sample. These small samples do not
establish performance parity or measure full-session throughput.

### Integrated multicall candidate

The first in-tree Stage 4 candidate, `nxa-cli`, was built from the same
worktree with `opt-level = "z"`, full LTO, one codegen unit, stripped symbols,
the `aarch64-apple-darwin` target and container support. The production
binary is 3,796,992 bytes. Packed into the same app template and DMG settings
as the B probe, it produced a 1,633,464-byte image and 4,140,091 installed
file bytes. It is 158,905 bytes above the largest allowed image (1,474,559
bytes), so the package gate remains closed.

The mounted image verified and passed ad-hoc strict signature checking,
`--version`, Server config validation, scripted one-shot, `/health`, embedded
Web retrieval, and the stdio TUI streaming/cancellation fixture. The same
mounted binary passed every Stage 3 parity check through `nxa tui` with no
sibling Headless executable. This is a local candidate measurement, not a
release artifact; the App launcher, Finder/login/restart, installed upgrade
and container workflows are still untested.

### Standalone Unix CLI: stdio-only TUI

On Apple Silicon (macOS 26.3.1, Rust 1.99.0), rebuilt the Unix CLI archive
from `6e8e95f` before and after disabling the TUI's in-process backend.
Both use the same `aarch64-apple-darwin` target, standard `release` profile,
lockfile, archive builder and installation layout. Server and Headless keep
container support in both builds. This is not a DMG comparison.

| Artifact | In-process default (bytes) | Stdio-only TUI (bytes) |
| --- | ---: | ---: |
| `nxa-tui` | 8,140,928 | 3,739,680 |
| `nxa-server` | 6,560,480 | 6,560,496 |
| `nxa-headless` | 6,922,432 | 6,922,400 |
| Installed command files | 21,654,071 | 17,252,807 |
| Download (`.tar.gz`) | 7,884,488 | 6,320,095 |

The standalone TUI is 4,401,248 bytes smaller and the download is
1,564,393 bytes smaller (19.84%). Installed command bytes include the
launcher and config wizard, not the extracted installer, archive manifest,
or license. The existing desktop DMG does not contain this TUI.

On macOS, PTY streaming/cancellation, terminal restoration, and the Stage 3
parity fixture passed against the extracted TUI running from an install path
with spaces. The installed launcher passed bare interactive `nxa` startup,
Server config validation, scripted one-shot, config help, and refusal of
`--backend in-process`. The TUI reported a missing sibling Headless rather
than using one from `PATH`. Installing the stdio archive over the baseline
replaced the TUI at the same path without changing fixture config or history
files. This does not validate native Linux or real container execution.

Warm PTY measurements used an empty temporary HOME/XDG and 20 runs per
layout, interleaved in batches of five after one discarded launch per layout.
Spawn to first echoed composer input (p50 / p95 / max) was
35.46 / 53.05 / 60.47 ms in-process and 38.53 / 60.51 / 61.12 ms over stdio.
The standalone Headless spawn-to-`ready` probe was
4.49 / 5.63 / 6.00 ms over 20 warm launches. These are warm latency samples,
not cold-start, process memory, or five-surface release measurements.

### Five-surface candidate with a native launcher

Rebuilt on Apple Silicon macOS 26.3.1 with Rust 1.99.0, from `6e8e95f` plus
the multicall launcher and CLI changes. Unlike the template probes above,
these builds compile the Swift launcher from source. The local Command
Line Tools exposed two identical `SwiftBridging` module definitions; a
build-local VFS overlay hid the duplicate map without changing the SDK or
toolchain on disk. All images use a stripped launcher, ad-hoc signing,
HFS+/ULMO, and an `Applications` link. The desktop-only control uses the
release Server build (`opt-level = "s"`); the five-surface candidates share
the same container-enabled multicall executable (`opt-level = "z"`),
configuration wizard, icon and embedded Web assets.

| Layout | Swift launcher (bytes) | DMG (bytes) | Installed regular file bytes |
| --- | ---: | ---: | ---: |
| Desktop-only control (`-O`) | — | 1,218,824 | 3,695,594 |
| Five surfaces (`-O`) | 256,720 | 1,640,341 | 4,166,862 |
| Five surfaces (`-Osize`) | 241,184 | 1,638,828 | 4,151,326 |

Changing only the Swift optimization flag reduced the launcher by 15,536 B
and the image by 1,513 B. The `-Osize` image still needs 164,269 B of savings
to fall below 1,474,560 B. A fresh run of the updated packager produced
1,638,824 B with the same executable sizes, still 164,265 B over the
largest allowed image. The packed multicall executable is 3,797,008 B;
the seven embedded Web assets sum to 534,246 B before compression, the App
icon is 81,058 B, and the wizard is 28,204 B. As separate xz streams these
are 1,478,084 B for the executable (including Web), 113,604 B for the Web
assets alone, 39,072 B for the icon, and 7,436 B for the wizard. These
figures indicate where to investigate; they are neither additive nor
predictions of savings in the DMG.

The `-O` image mounted and passed strict signature verification after a
copy to an install path with spaces. From that copy, bare interactive
`nxa`, project/config validation, the paired wizard lookup, scripted
one-shot, and both multicall PTY fixtures passed. All seven served asset
bodies matched the source bytes, and the desktop-login HTTP exchange
accepted a code only once before and after a Server restart. Isolated
native launcher builds of both variants signed into WebKit, restarted
with a new managed Server PID after selecting a fixture project, signed in
again, and released the listener on quit. The isolated smoke used a
different port, bundle identity and data directory and did not touch the
existing App on port 8471. Launching the unmodified DMG copy from Finder,
the default-browser menu action, upgrade and a real container run are not
covered by these checks.

## Task 20: external Goal pilot

2026-12-16, local macOS 26.3.1 arm64, Rust 1.99.0, Node 22.23.1.
Base `46e72a5` versus the same workspace plus the additive
`submit-read-only` advertisement. No changes to features, lockfile or assets.
Both ad-hoc signed builds used `CARGO_NET_OFFLINE=true sh scripts/package-macos-dmg.sh OUT`
with separate empty outputs and the same temporary Swift duplicate-map
overlay described above. Both passed the script's signature, byte and DMG
verification checks. These are local comparisons, not release guarantees.

| Integrated macOS, extensions disabled | Base | Pilot |
| --- | ---: | ---: |
| `Contents/Resources/nxa` (release-package, container, `z`, fat LTO), B | 4,315,776 | 4,315,776 |
| Repacked DMG, B | 1,396,981 | 1,396,389 |
| Nine `web.rs` embedded files, raw B | 596,744 | 596,744 |
| Unique normal dependency tree entries, workspace + external | 18 + 57 | 18 + 57 |
| Spawn → decoded ready, ms p50 / p95 | 2.276 / 4.332 | 2.359 / 2.691 |
| Idle child RSS at ready, KiB p50 / p95 | 3,344 / 3,360 | 3,344 / 3,360 |
| Active child RSS at pending approval, KiB p50 / p95 | 4,432 / 4,528 | 4,464 / 4,496 |
| Scripted submit → terminal, ms p50 / p95 | 1.219 / 1.838 | 1.256 / 1.335 |
| Submit + one reply + 17 events including LF, B | 4,595 | 4,595 |

The new ready array entry adds 19 encoded bytes once per handshake. The
small compressed-size difference is not a predicted saving. Count versions
with `cargo tree -p nxa-cli --features container --locked --offline --edges normal --prefix none`,
strip trailing ` (*)`, sort uniquely and split on `nxa-`. This includes
the CLI itself and excludes dev/build edges.

**Timing recipe:** one warm-up then 20 fresh integrated children per build,
nearest-rank percentiles using `tools/perf/stdio_ready.py`'s `HELLO`,
`isolated_environment` and `summarize_ms` helpers. Use `nxa headless --stdio
--scripted-provider`, unbuffered binary pipes, compact JSON lines, monotonic
clock and discarded stderr. After ready and a `ps -o rss= -p PID` sample,
create one session; time `submit` (`id:"0"`, `request:"task0"`, `input:"hello"`,
`profile:"default"`, `read_only:true`) through decoding `run-finished`.
Then submit `approval` with read-only false, sample RSS on the pending notice,
close stdin and reap. The first run includes a scripted provider and fake
tools, encoding, pipe I/O and Python decoding, **not** isolated Rust dispatch
time or TUI first input. RSS samples are neither peak nor tree-wide.

**Optional host cost, measured separately:** the same sample count and
percentiles with the candidate, Node and a local HTTP provider. Create a
paused two-candidate Goal in advance. Time a fresh `node extensions/apps/goal/host.mts
… /goal resume …` process until the server consumes its first full request,
then sample the Node PID before replying with a valid one-test selection.
Startup including Node, SDK, state I/O, child launch and first local request
was **64.51 / 70.80 ms** p50/p95; Node alone was **81,168 / 81,696 KiB**
RSS. This is a material opt-in cost. Do not start this host by default or
assume a process per Goal scales.

In a warm Node process, one warm-up and 20 batches of 1,000 in-memory
exchanges measured **4.17 / 4.35 µs** per exchange (p50/p95 of batch means).
Parse one accepted reply, six JSON events (start, task start, one text
fragment, validated task finish, final usage, terminal) and a matching
snapshot through `collect` and `confirm` with a no-op observer. This is SDK
decoding and dispatch, excluding byte framing, I/O, storage, authentication
and rendering. No standalone Rust event-cost, other OS, live model or
interactive startup regression claim. [Gates and interpretation](tasks/20-extensibility.md).

## Task 20 scoped control E10–E17 (local check)

2026-12-16, macOS 26.3.1 arm64, Rust 1.99.0. The prior release-package
multicall executable (`target/stage4-implementation/.../nxa`, 4,315,776 B,
built before the committed `471411c` scoped-control prototype, i.e. the 5a
pilot package) was compared with a fresh build of the current uncommitted
E10–E17 tree using the same target, features and link flags:
`CARGO_NET_OFFLINE=true CARGO_PROFILE_RELEASE_PACKAGE_OPT_LEVEL=z cargo rustc
--profile release-package --locked --target aarch64-apple-darwin -p nxa-cli
--features container --bin nxa -- -C llvm-args=--enable-machine-outliner=never`.

| Artifact / cost | Prior | E10–E17 tree |
| --- | ---: | ---: |
| Integrated `nxa` executable, B | 4,315,776 | 4,382,080 |
| Delta, B | — | +66,304 |
| Normal dependency tree entries (workspace + external) | 18 + 57 | 18 + 57 |

Investigation of the 4 KiB review trigger: no dependency, feature, Cargo.lock
or embedded-asset change; the growth is the in-process Rust extension control,
bounded ledger and observation module now compiled into the server binary even
though activation remains host-only and disabled by default. DMG compression,
warm startup latency and RSS were not remeasured for this delta; this is a
local executable comparison, not a release-size or cross-platform guarantee.

## Task 20 scoped protocol, SDK and host E20–E26 (local check)

2026-12-17, same macOS arm64 host, Rust 1.99.0, same release-package target,
features and link flags as the E10–E17 check. This compares the E10–E17
artifact with the current tree after scoped discovery, SSE observation,
queue/steer withdrawal and explicit restore were added:

| Artifact / cost | E10–E17 tree | E20–E26 tree | Delta |
| --- | ---: | ---: | ---: |
| Integrated `nxa` executable, B | 4,382,080 | 4,415,232 | +33,152 |
| Versus 5a pilot, B | 4,315,776 | 4,415,232 | +99,456 |
| Normal dependency tree entries | 18 + 57 | 18 + 57 | 0 |
| Embedded Web assets | unchanged | unchanged | 0 |

Investigation of the 4 KiB review trigger: no `Cargo.toml`, `Cargo.lock`,
feature, embedded asset or release-manifest change; the growth is the
host-only scoped adapter and observation projection routes in the server
binary (still disabled unless a trusted host calls `set_extension_control`).
The optional Node host/SDK remain outside the Rust distribution and were not
bundled. DMG compression, warm startup latency and process RSS were not
remeasured for this delta; this is a local executable comparison, not a
release-size or cross-platform guarantee.

## Task 20 E32 disabled-extension measurement (local check)

2026-12-17, same macOS arm64 host, Rust 1.99.0, integrated release-package
multicall binary `target/measurement-e26/aarch64-apple-darwin/release-package/nxa`
(4,415,232 B), extensions disabled by default (no extension control installed
and no host running). One warm-up then 20 fresh `nxa headless --stdio
--scripted-provider` children with isolated HOME, unbuffered binary pipes,
compact JSON lines, nearest-rank percentiles using `tools/perf/stdio_ready.py`
helpers; each sample measured spawn→decoded ready, idle RSS at ready, one
scripted `read_only` submit→decoded `run-finished`, and active RSS at the
pending approval notice before closing stdin and reaping.

| Integrated child, extensions disabled | 5a pilot | E32 tree |
| --- | ---: | ---: |
| Spawn → decoded ready, ms p50 / p95 | 2.359 / 2.691 | 2.484 / 2.765 |
| Idle child RSS at ready, KiB p50 / p95 | 3,344 / 3,360 | 3,264 / 3,280 |
| Scripted submit → terminal, ms p50 / p95 | 1.256 / 1.335 | 0.206 / 0.258 |
| Active child RSS at pending approval, KiB p50 / p95 | 4,464 / 4,496 | 4,144 / 4,208 |
| Integrated executable, B | 4,315,776 | 4,415,232 |
| Normal dependency tree entries (workspace + external) | 18 + 57 | 18 + 57 |
| Embedded Web assets | unchanged | unchanged |

The submit timing differs in method from the earlier pilot run (same scripted
provider and frame endpoint but a fresh unbuffered reader/warm-up batch), so
it is not used as a performance-regression claim; ready/RSS are local samples,
not peak/tree-wide, cross-platform or release guarantees. DMG compression,
interactive TUI first-input latency and browser-engine behavior were not
remeasured. Extensions are absent from the packaged binary's default path; the
compiled-in host-only adapter is not activated by CLI, environment or config.

## Task 20 extension crate extraction (local check)

2026-12-17, same macOS arm64 host and release-package flags. The
transport-neutral extension domain was extracted from `nxa-server` into the
new workspace crate `nxa-extensions` (`control`, `observation`, `protocol`);
the scoped HTTP/SSE adapter moved to `crates/nxa-server/src/server/extension.rs`.
Behavior and wire formats are unchanged.

| Artifact / cost | Before extraction | After extraction | Delta |
| --- | ---: | ---: | ---: |
| Integrated `nxa` executable, B | 4,415,232 | 4,398,688 | -16,544 |
| Versus 5a pilot, B | 4,315,776 | 4,398,688 | +82,912 |
| Normal dependency tree entries (workspace + external) | 18 + 57 | 19 + 57 | +1 workspace crate |
| External dependencies / embedded Web assets | unchanged | unchanged | 0 |
| Scoped/extension tests | server 305 total | 45 `nxa-extensions` + 263 `nxa-server` | 3 new protocol tests |

The workspace-entry increase is the explicitly added internal
`nxa-extensions` crate (no external dependency, feature, asset or release
script change). `cargo fmt --all --check`, Clippy `-D warnings` for both
crates, and sequential nextest runs passed; the server durable fault-injection
hook is enabled only through the crate's `test-hooks` feature in server
dev-dependencies, never in normal/package builds. This remains a local
executable comparison; DMG compression/RSS/cross-platform were not
remeasured for this refactor.

## Windows 11 x64 native revision-6 acceptance (2026-12-29)

Local native checks on this Windows 11 Pro 26300 x64 host (Intel Core
i7-8750H, 6 cores/12 logical processors, standard non-elevated user
`Kana\Duck`, local NTFS, disposable synthetic workspaces and injected
disposable Local AppData roots). Rust was 1.94.0 (`4a4ef493e 2026-03-02`)
targeting `x86_64-pc-windows-msvc`. This is test-suite evidence, not
installed GUI/MXC or hardware power-loss validation.

| Check | Result |
| --- | --- |
| `nxa-windows --lib` | 98 passed, 6 ignored |
| `nxa-windows` directory namespace flush probe (ignored, exact) | 1 passed |
| `nxa-windows --test ntfs --test-threads=1` | 35 passed, 3 failed pre-existing `ReplaceFileW` DACL probes |
| `nxa-session --lib --test-threads=1` | 51 passed, 3 ignored |
| `nxa-session` ignored large-log tests | 2 passed |
| `nxa-session` Windows history measurement probe (ignored, `release-package`, batches 8/64/256) | 3 passed |
| `nxa-bootstrap --lib` | 29 passed |
| `nxa-runtime --lib` (with `HOME` set to the user profile for permission-policy tests) | 353 passed, 1 ignored |
| `nxa-wire --lib` | 0 tests (no lib tests) |
| `nxa-server --test behavior windows_native::` | 8 passed default; 10 passed with `windows-beta` |
| `nxa-headless --test stdio -- history_` | 4 passed |
| `nxa-tui --test behavior` | 166 passed, 2 ignored |
| `nxa-tui --lib` targeted Windows store restore/continue and stdio `--history-default` tests | 2 passed |
| `nxa-cli --test behavior` | 11 passed default; 11 passed with `windows-beta` |
| `windows_tui_continuity.py` over ConPTY (multicall Server → TUI → Server → direct stdio → Server) | passed |
| Clippy `-D warnings` for Windows crates and clients | passed (default and CLI `windows-beta`) |

Coverage includes managed revision-6 create/append/checkpoint/restore/delete/
rewrite recovery, torn-tail rollback, two-process ownership, Server and
Headless cross-client continuation on one checkout, desktop selection
persistence/deletion across restarts, actual ConPTY TUI restore-and-continue
through the shared Windows store observed by Server and direct stdio, TUI
`session.source = "local"`/custom-path refusal and stdio `--history-default`
forwarding, legacy layout refusal without changes, read-only CLI inspection
trees, stale preview refusal, and Windows workspace path/project isolation. The three `nxa-windows --test ntfs` failures are
pre-existing ReplaceFileW environment/DACL probe failures; revision-6
publication does not use ReplaceFileW.

### Windows revision-6 history measurements

Each row used a fresh test process with `NXA_BENCH_BATCHES=8`, `64` or `256`
and the `release-package` profile:

```powershell
$env:NXA_BENCH_BATCHES = '8'
cargo test --locked --target x86_64-pc-windows-msvc --profile release-package `
  -p nxa-session --lib -- measure_windows_history_reads --ignored --nocapture --test-threads=1
```

The fixture writes 256 one-KiB user prompts per batch into one Windows v6 log.
Cold selection is the first `records` tail read after opening a new
`WindowsHistoryInspection` handle and folds the log from offset 0; warm tail
is the mean of ten `restore_window(64, 64*(1024+256))` calls; reverse page is
the mean of ten 100-record pages read from the tail backwards. Peak working set
is `GetProcessMemoryInfo` peak including fixture creation. Cold does not mean a
flushed OS file cache. Single local samples, not CI thresholds.

| Batches | Log B | List ms | Cold selection ms | Warm tail ms | Reverse page ms | Peak working set B |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 8 | 2,305,463 | 0.948 | 38.786 | 4.792 | 6.194 | 8,585,216 |
| 64 | 18,456,144 | 1.378 | 228.383 | 4.886 | 6.062 | 8,032,256 |
| 256 | 73,857,168 | 1.091 | 920.677 | 4.590 | 5.906 | 8,364,032 |

Data-log read checks passed in every row: normal metadata listing issued zero
body reads; cold selection started at offset 0; warm tail and reverse-page
reads used only nonzero offsets and never rescanned the full prefix. Read
calls/bytes were: 8 batches cold 319/2,593,754, warm 360/2,882,910, reverse
465/3,790,988; 64 batches cold 2,290/18,744,691, warm 360/2,885,470, reverse
465/3,792,012; 256 batches cold 9,053/74,145,715, warm 360/2,885,470, reverse
465/3,792,012. Cache hits were 20 after the ten warm and ten reverse-page
calls in every row.

### Windows portable package and installed CLI smoke

At commit `fee2159d` (`fee2159db42504d213938f165386b0226532f563`), the
documented clean-checkout build:

```powershell
python -B packaging/windows/build.py --fetch-build-sdk --output-dir <fresh-output>
```

produced `nxa-0.6.0-beta-x86_64-pc-windows-msvc.zip` (**2,887,764 B**, SHA-256
`3e596e7f106c5510754baf88bd7867914194a2e0dea6321fc51fe3214ace08f0`). The
manifest records `build_revision` `fee2159d...`, `cli_features`
`["windows-beta"]`, `cli_profile` `release-package`, static CRT, and the pinned
WebView2 SDK; `nxa.exe` is 353,280 B (GUI PE subsystem) and `nxa-cli.exe` is
7,101,952 B (console PE subsystem). After extraction into a path with spaces
and non-ASCII characters, all three checks passed:

- `python -B scripts/check-windows-package.py <zip> <extracted>` verified the
  checksum, manifest, file hashes, PE subsystems and CLI version.
- `python -B scripts/check-release-cli.py <nxa-cli.exe>` passed CLI, Server
  config, one-shot, stdio Headless and TUI dispatch checks without a sibling
  Headless executable.
- `python -B scripts/check-windows-sessions.py <nxa-cli.exe>` passed installed
  revision-6 listing, read-only inspection, dry-run deletion preview,
  non-interactive refusal, version-checked deletion, stale-token refusal, TUI
  source-policy refusal, restart continuation through Headless and
  legacy-layout refusal. It used a synthetic checkout, loopback provider and
  disposable profile; the script verified the Known Folder resolved inside
  that profile and checked the synthetic credential did not appear in output.
- `python -B crates/nxa-cli/tests/windows_tui_continuity.py <nxa-cli.exe>`
  passed over Windows ConPTY on the extracted package: multicall Server saved
  a turn and closed, the real packaged TUI restored and continued it, Server
  saw the new turn, direct stdio restored and continued it, and Server saw all
  three turns with exactly three loopback provider requests and no replay.

The native packaging CTest suite (`-DNXA_BUILD_WORKSPACE_VIEW=OFF`)
passed 4/4: loopback origin, Server ready protocol, Windows argument handling
and owned-Server handoff. The `fee2159d` launcher was not launched on that
host because the MXC release fetch returned HTTP 404; this was superseded by
the published release and the `86a381c6` desktop acceptance below.

### Windows packaged desktop, startup surface and MXC acceptance (2026-12-29)

A fresh clean-checkout build of `86a381c6`
(`86a381c62245752b0f176cefa818cd571f97052e`, including the branded startup
surface) produced a **2,894,227 B** ZIP with SHA-256
`cb62fcffd2e4feb36899b661dd250b6261d86f161fc6efba58246cfbd7167740`.
Its manifest records the same revision, `windows-beta` features,
`release-package` profile, static CRT and pinned WebView2 SDK; `nxa.exe` is
367,616 B and `nxa-cli.exe` 7,101,952 B. Extracted into a path with spaces
and non-ASCII characters, `scripts/check-windows-package.py`,
`scripts/check-release-cli.py`, `scripts/check-windows-sessions.py` and the
ConPTY `windows_tui_continuity.py` fixture all passed.

The extracted `nxa.exe` was run against a disposable injected profile,
synthetic checkout and the loopback-only `packaging/windows/acceptance_provider.py`
fixture (UI Automation drove the real window, native picker, WebView2 and tray;
no production history or paid provider was used). Results:

- Startup surface: cancelling the initial folder picker left the native idle
  screen with **Choose folder**; invoking it reopened the picker. Launching
  with an intentionally invalid config produced the failure message and
  **Try again**; repairing the config and invoking **Try again** started the
  Server. During first-run MXC download, four screenshots showed the
  "Preparing workspace…" screen with the "First launch may need to download and
  verify MXC." hint and the moving activity bar across 11 distinct sampled
  positions. No WebView workspace controls or nonzero-size WebView document
  appeared before navigation completed; the workspace then loaded and showed
  **Connected**.
- MXC component: automatic download into the disposable profile installed
  `LICENSE.md`, `manifest.json` and `wxc-exec.exe`; `wxc-exec.exe` SHA-256 was
  `6d466c6b0109bab4bcace6738e11f886d801ea977346db49707488fcbd3afc8a`.
  `icacls` reported only `Kana\Duck:(F)` on both the runtime directory and
  executable.
- Provider checklist: `hello` returned the synthetic reply; **Read only**
  `fixture create` returned `confirmation required but the run is read-only`
  with no file and no approval card; **Auto in project** created
  `fixture-native-write.txt` with `synthetic native write` and no approval;
  `fixture overwrite` was denied with `Destination already exists; Windows
  host_write only creates new files.` and left the bytes unchanged;
  **Read only** `fixture write` returned the read-only refusal with no file;
  **Auto in project** ran `host_exec` through MXC using the advertised
  `C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe`, showed the RUN
  card, returned `fixture created` and created the file; `fixture cancel`
  reached `Cancelled` and left the late marker absent 32 s after the ready
  marker; `fixture protected` returned `protected open denied` without the
  `.env` sentinel; `fixture search` returned exactly
  `fixture-example.txt:1:synthetic searchable sentinel`; `@` listed project
  files without `.env`; `fixture image` rendered the green SVG (812 exact
  `RGB(0,128,0)` pixels); sidebar deletion removed the saved conversation; and
  tray **Quit nxa** exited with code 0. The acceptance helper was updated to
  read the advertised `host_exec` program path because the authorized scope
  comparison is case-sensitive (`GetSystemDirectoryW` reports `system32` while
  the Server advertises `System32`).

Not established by these checks: hardware power-loss ordering at every
barrier (directory flush API acceptance only), and Linux-native regression
runs on this Windows host. Six unrelated `nxa-tui --lib` tests fail on this
Windows host around local config/tool-policy environment assumptions; the
required TUI behavior suite and targeted store/stdio tests pass.

### Windows 0.6.1-beta local real-machine acceptance (2026-12-30)

On Windows 11 Pro x64 (standard non-elevated `Kana\Duck`, local NTFS), commit
`80b1d4fb` (version `0.6.1-beta`) was built with the documented
`python -B packaging/windows/build.py --fetch-build-sdk --output-dir <fresh-output>`
command. The matched baseline at `d71b2e77` was built with the same command
and environment: **2,897,444 B** (SHA-256
`6f74e1d998c28a9747438be2100d5f58c00f7f78ceadd36be486c6ffa68d290f`)
versus candidate **2,901,319 B** (SHA-256
`e7ec3cf1f85dccf52e1f695d37e47b4b1efe81953291ecc1e9e6e61dabf38e12`,
**+3,875 B**). The candidate manifest records `build_revision`
`80b1d4fb72e7711b6b6c921d3fa299605e0626e2`, `windows-beta` features,
`release-package` profile, static CRT and pinned WebView2 SDK; `nxa.exe` is
371,200 B and `nxa-cli.exe` 7,131,648 B. Extracted into a path with spaces
and non-ASCII characters, all release checks passed:

- `scripts/check-windows-package.py`
- `scripts/check-release-cli.py` (version, `--tools none`, legacy `fake`
  rejection, scripted-runner rejection and simulation-marker scan)
- `scripts/check-windows-sessions.py`
- `crates/nxa-cli/tests/windows_tui_continuity.py` over ConPTY

Both packaged `nxa-cli.exe` and `nxa.exe` were separately scanned for the
release simulation markers (`demo script`, `scripted tools`, `scripted
provider unavailable`, `--tools fake`, `--scripted-provider`,
`NXA_STDIO_TEST_HOLD_REQUESTS`, `FAKE TEST-ONLY wiring`, `Demo script`,
`Fake Tools`); none were present.

Native tests: `nxa-config --lib` passed 44; `nxa-bootstrap --lib` passed 31;
`nxa-session --lib --test-threads=1` passed 51 with 3 ignored;
`nxa-server --test behavior windows_native::` passed 8 default and 11 Beta;
`nxa-server ... startup_exits::` passed 7; `nxa-cli --test behavior` passed
11 default and 11 Beta; `nxa-headless --test stdio -- history_` passed 4.
Two Windows test-harness writes were fixed to use
`UserConfig::to_json()` directly instead of Unix-only `nxa_config::save`
(`nxa-bootstrap` and `nxa-server startup_exits`). The full
`nxa-headless --test stdio` suite still reports 13 Windows fixture failures
from Unix development-tool or path-based configuration-write assumptions;
the required `history_` subset passes.

The packaged `nxa.exe` was exercised with UI Automation on a synthetic
injected profile/checkout and the loopback-only `acceptance_provider.py`
fixture:

- Synthetic profile: cold-start MXC download/verification (owner-only
  `Kana\Duck:(F)` ACL), 14 distinct activity-bar positions, WebView hidden
  until navigation, tray **Open Project…** round trip through two checkouts
  with restart confirmation and `StartupWorkspace` persistence, complete
  provider checklist (hello, Read only denials with no approval card/file,
  native write, no-clobber overwrite, automatic MXC `host_exec`, cancellation
  with late marker absent after 32 s, `.env` protection, exact search, `@`
  palette excluding `.env`, green SVG image, sidebar deletion), startup
  failure with **Try again**, quit/reopen automatic checkout and saved-thread
  restore with no extra provider request, missing-folder prompt → No →
  cancelled picker retaining the saved value → **Choose folder** to another
  checkout with old thread absent, and fresh-checkout deletion.
- Real profile minimal check (no messages): default
  `C:\Users\Duck\nxa-workspace` opened without a picker; a missing saved path
  produced the native prompt and **Yes** cleared the saved value and reopened
  the default workspace. The test-created default workspace, empty checkout
  store and `HKCU\Software\nxa` were removed; existing production session
  stores were metadata-inspected only and left unchanged.
- Clean no-config profile: the WebView showed `Free (Auto)` and no
  `Demo script`, `Fake Tools` or simulated conversation. The desktop probe
  did not automatically open Settings → Providers, although the Web DOM test
  `web_provider_setup.mjs` (4/4 passed) expects the first authenticated
  connection without a selectable configured model to open it. This remains
  an observed desktop discrepancy.
- One first-run MXC download attempt exceeded the startup timeout and showed
  **Try again**; a fresh attempt succeeded. This was treated as a transient
  network/startup timeout.

Not established by this run: native macOS WebKit desktop acceptance (macOS
checks used signed mounted packages and Chromium), full Windows
`nxa-headless --test stdio` suite, and hardware power-loss ordering. The
temporary acceptance harnesses and screenshots remain outside the repository
under `C:\Users\Duck\AppData\Local\Temp\opencode`.
