# Task 23: Unified engine and platform boundaries

**Status: 23A–F implemented and verified offline, 2026-12-27.** The
[Server / Headless audit](../review/SERVER_HEADLESS_AUDIT.md) is the starting
evidence. See the [verification ledger](#verification-ledger). This plan does
not grant new client capabilities. Per the clean-cut owner decision, old
Windows and v5 history is neither converted nor kept compatible.

## Goal

Make Server and interactive Headless use the same decisions for session
construction, store selection, Helper execution and inbox scheduling. For
the same effective inputs and grants, both hosts should produce equivalent
tool visibility, approvals, effects, usage and terminal outcomes. Preserve
the two transports, their process lifetimes and their different trust models.

Build on [Task 17](17-shared-engine-bootstrap.md) and the existing
[Task 22 store](22-append-only-session-store.md). The first deliverable for
[Windows 22W](22w-windows-session-store.md) is a shared way to select and open
history. Windows clients should not need their own session assembly or wait
for stdio to gain new Helper features.

## Order and handoff

```mermaid
flowchart TD
    T["22T: TUI workspace onboarding"] --> A
    A["23A: baseline and reliability fixes"] --> B["23B: session assembly"]
    B --> C["23C: store resolution"]
    C --> D["23D: shared Helper controls"]
    D --> E["23E: inbox transitions"]
    E --> F["23F: negotiated stdio capabilities"]
    C --> W["22W-D/E: Windows client integration"]
    N["22W-A/B/C: shared codec and native I/O"] --> W
    W --> G["Cross-platform verification"]
    F --> G
```

Capture the 23A behavior and package baselines with
[22T: TUI workspace onboarding](22t-tui-workspace-onboarding.md#verification-and-23a-handoff)
included on macOS and Linux. This follow-up to Task 22 lets users start
the TUI in a valid directory without first adding
it in the App or editing `tui.json`. Use the effective tools root as the
project root; Git discovery and parent-directory matching are out of scope.

[22U: reasoning budget and output-limit recovery](22u-reasoning-budget-and-output-limit-recovery.md)
was implemented and verified before 23A. Include its classification, bounded
retry and regression fixtures in the 23A baseline; record any separately
authorized live-gateway validation outside the offline suite.

23C is the common integration point. Native storage work and fixtures in
22W-A through C can be developed independently. Start 22W-D/E once both
inputs are ready. Validate each track separately before the combined check.
Keep Windows-specific changes independently measurable and reversible.

| Slice | Implementation boundary | Exit evidence |
| --- | --- | --- |
| 23A | Capture parity and package baselines. Separately address process-local mutation ownership, completed-run retention and Helper wait deadlines. | Same-file conflict and disjoint writes; both terminal/registration orders; timeout followed by successful collection. See [audit findings](../review/SERVER_HEADLESS_AUDIT.md#findings-and-merge-blockers). |
| 23B | Factor common new/restore assembly into `nxa-bootstrap`: provider preparation, tools, policy, instructions, runtime and store attachment. Keep session registries and transport replies in the hosts. | Preserve Server session binding and Headless accepted-run binding. Failed assembly releases reservations and leases. Restore starts no inference and restores no grants. |
| 23C | Centralize store selection and opening by verified workspace and intent. Exercise existing macOS/Linux paths first. | Both hosts and offline CLI pass the [storage checks](#storage-checks). Document the inputs, returned handles and errors for 22W-D/E. |
| 23D | Consolidate `nxa-server` exploration and Bootstrap delegation controls. Supply host-specific model bindings, grants and delivery options. | One role parser, proposal verifier and receipt encoder. Preserve Server Edit gates and stdio explicit collection. Test create, model selection and restore independently. |
| 23E | Extract bounded scheduling transitions from Server, keeping HTTP, extension reauthorization and stream ownership outside. | Server tests retain FIFO, retry identity, expiry, pause, cancellation, claim-once and reconnect behavior. |
| 23F | Decide optional stdio capabilities and update contracts before exposure. Separate Edit consent from automatic Explore delivery. | Old/new peers interoperate. Client adopts a follow-up before consuming events. No late result steers another run or revives cancelled work. |

## 23C: shared store resolution

Today [Server and TUI store openers](../../crates/nxa-bootstrap/src/lib.rs#L583)
already share the macOS/Linux append-only implementation. The remaining split
is **how a host chooses a store and binds it to a workspace**. Compare
[Server startup](../../crates/nxa-server/src/cli.rs#L569), its
[Windows desktop branch](../../crates/nxa-server/src/cli.rs#L826),
[Headless history selection](../../crates/nxa-headless/src/stdio.rs#L145)
and [offline CLI inspection](../../crates/nxa-cli/src/main.rs#L142).

Use existing crate boundaries. Define the following behavior before choosing
Rust types or adding abstractions:

1. **Host selects intent.** Distinguish no persistence requested, normal
   session use, read-only inspection and approved maintenance. Preserve Server
   opt-in, Desktop handoff, TUI source mapping and supported explicit paths.
   Only an interactive TUI launch (local or TUI-launched stdio) may request
   automatic workspace registration. Direct stdio use does not imply that intent.
   Offline inspection must not construct a provider, runtime or tool set.
2. **Bootstrap resolves the binding.** Resolve the actual tools root and
   authorized project before opening managed history. Validate source and
   override combinations. Preserve 22T: reuse a unique canonical path match,
   including an explicit `shared_default_project` mapping. On a verified
   first launch with no match, register the workspace in the selected store's
   catalog before opening history. Never infer `default` from the working
   directory, widen tool access or treat a catalog error as a missing project.
   Keep registration out of lookup, restore, migration and binding revalidation.
   For a multi-project Server, distinguish opening
   the store from deriving a project-scoped session handle. Revalidate on a
   project switch; never retarget an existing session to a different checkout.
3. **`nxa-session` owns storage semantics.** Share the v6 record codec, fold,
   validation, pagination, rewrite planning and recovery rules. Return the
   handle appropriate to the operation. Keep writer ownership until pending
   durable operations finish, even after cancellation or a client disconnect.
4. **Platform code owns filesystem guarantees.** Keep Unix filesystem
   operations and Windows Known Folder lookup, checkout identity, private
   NTFS access, locking, flush and replacement behind their platform gates.
   Windows-specific dependencies must not enter macOS or Linux builds.
5. **Hosts translate results.** Distinguish an intentionally ephemeral session
   from a failed requested open. Surface unavailable, busy and invalid binding
   states through the existing protocol or CLI. Advertise history only when
   usable. Do not send private store paths to the UI or add a production
   storage dependency to the thin TUI.

### Storage checks

| Scenario | Required observation |
| --- | --- |
| Explicitly ephemeral vs requested store unavailable | The first can run without history; the second reports failure without silently losing persistence. |
| Desktop → TUI → Desktop and direct stdio | Close the owning session between writers. Each client sees the new turn exactly once; restore replays no tools. |
| Concurrent clients | Different sessions in one checkout can progress. Another writer cannot continue, rewrite or delete an owned session. Delayed completion retains the lease. |
| TUI onboarding (22T) | With no preferences or catalog, local and TUI-launched stdio can start in a non-Git directory. Reopening the same directory reuses its project ID. Concurrent registrations neither duplicate a project nor overwrite another catalog update. |
| Project isolation | An unrelated checkout cannot discover, restore or delete the session. Ambiguous mappings and missing identities for existing sessions fail closed; never repair them by registering a project. |
| Offline list, records and dry-run | No directory creation, lock initialization, tail repair or metadata publication. A stale preview cannot authorize deletion. Partial deletion stays CLI-only. |
| Legacy history | Fail closed on old, mixed or unknown layouts without reading, migrating, modifying or hiding files. Direct the user to back up and reset manually; do not keep compatibility readers or converters. |

Run applicable checks on macOS/Linux at 23C. Repeat on native Windows 11
x64 MSVC with local NTFS at 22W-D/E. The [22W handoff](22w-windows-session-store.md)
owns native fixtures, clean-cut layout behavior and release evidence. A common
opener does not establish NTFS durability or replace that acceptance.

### 22W-D/E integration boundary

- `nxa_bootstrap::open_server_history(None)` means explicitly ephemeral.
  A requested directory opens a multi-project metadata handle after tool
  root validation. Resolve non-default IDs with `project_workspace` against
  the current catalog, then `project_history` derives a session handle.
  Server checks the same path before publishing and before dispatch from
  a persisted catalog. A stale binding rejects dispatch (409).
- Local TUI and stdio pass the directory override, scoped source (actual
  tools root, store, catalog and explicit default mapping), and interactive
  launch intent to `open_workspace_history`. Here `None` for the directory
  means **requested platform default**; ephemeral stdio skips the call.
  Only an interactive launch with a shared source may register. The host
  keeps `WorkspaceHistory.local_directory` for local legacy status and
  returns no private path to the UI. Unsupported defaults and failed opens
  are errors. Busy restore is retryable; it never falls back to a new store.
- Unix `DirectorySessionStore::open_unix` accepts `Normal`, `Inspect` or
  `Maintenance`. The offline CLI is an operator for the selected whole
  store, not a project session. Preview and inspection require existing
  private locks; a rewrite requires explicit confirmation and a matching
  version. No provider, tools or Runtime are constructed.
- 22W supplies the verified checkout identity and private native handles
  behind these operations. Keep the Windows desktop snapshot owner until the
  native codec/IO and release checks pass, then delete it with the other
  superseded v5/Windows snapshot implementations (22W-F). No NTFS or
  migration guarantees follow from the Unix checks.

## 23F capability decision

[Stdio v1](../contracts/06-stdio-protocol.md#handshake) remains additive.
`helpers-late-model-v1` describes the existing explicit registration path
tested in 23D. Clients also require `helpers` and `submit-model`. A create
reply confirms installation, not model availability, tool permission or
authority to write. Restore does not request Helpers. No launcher is
authorized for stdio Helper Edit, even if parent writes are available.
Approval for a parent call cannot be reused by a child. Future Edit would
need separate revocable opt-in, with explicit collection.

| Host | Delivery and adoption |
| --- | --- |
| Server | Explore can steer the original run or queue with adapter support. A late result requires parent success and a single inbox claim. The Web client adopts the accepted run from the inbox before attaching SSE. Follow-ups use the session model with read-only, tool-free input. Propose and authorized Edit use await. |
| Stdio, including packaged TUI | Explore and Propose use await. Each subsequent turn requires client submit and acceptance before event merge. No host-started runs, Edit, Steer or Queue. Unknown capability names confer nothing. |
| In-process TUI | Local live selection at construction, explicit collection only. The process owns the Runtime and run binding. |
| Restricted SDK clients | Read-only profile, no Helper request or automatic delivery. Extension HTTP scopes are independent. |

There is no unsolicited-run adoption message. A future automatic delivery
proposal needs independently negotiated origin, model, usage, cancellation,
queue controls and shutdown semantics. Late output cannot become user text.

## Handoff to Task 24

Session task scheduling is a proposed follow-up. Session assembly installs
the scoped tool registrations into Runtime on new/restore. The registry
owns the live session; close or eviction releases that owner. Last worker
release, not disconnect, retires retained handles. Controls reference the
Runtime weakly. The Server counts pending handoffs against reclamation.

The host checks registry identity and takes the session inbox lock before
offering a successful parent's result. Runtime arbitrates one claim against
explicit await. Only admission of typed child input consumes the offer;
capacity refusal permits retry until expiry (60 seconds). The watcher
checks both the session allocation and watched run. Dispatch checks project,
extension and Edit eligibility again, waits for stream release and pauses
on failure. Restoring history cannot reconstruct this queue. Use the
package and memory tables below as the comparison points.

Keep Helpers run-owned. A later session-owned command may reuse admission
and delivery decisions without sharing the Helper executor or changing
Helper lifetimes. Task 23 does not introduce background command tools,
new permissions or a general scheduler.

## Handoff to Task 24

[Session task scheduling](24-session-task-scheduling.md) is a proposed
follow-up. At 23E, document where a session acquires and releases its tools,
how the inbox claims a result and how the host rejects stale delivery.
Carry forward the measured package and memory baselines. Record which
delivery modes each transport can actually support after 23F.

Keep Helpers run-owned. A later session-owned command may reuse admission
and delivery decisions without sharing the Helper executor or changing
Helper lifetimes. Task 23 does not introduce background command tools,
new permissions or a general scheduler.

## Completion and size gates

Use the [audit verification plan](../review/SERVER_HEADLESS_AUDIT.md#verification-plan)
and [testing guide](../testing.md). Record each slice's source revision,
affected suites and unresolved platform checks. Remove superseded paths only
after parity is demonstrated. Document every retained host difference and
cover its denial or failure behavior.

Measure signed multicall and final DMG bytes, startup, idle RSS, parallel
Helper peak memory and retained state after repeated runs. Compare builds
using the same toolchain, features, assets, locales and signing procedure.
Target no net DMG growth for Task 23; size savings are not assumed. The
release gate remains **strictly below 1,474,560 bytes**.

For **22W**, zero macOS DMG growth is mandatory against a fresh pre-Windows
baseline. If shared work advances in parallel, compare the same shared
revision with and without the Windows changes. Savings from another slice
cannot offset a Windows regression. Verify mounted behavior as well as size.

## Verification ledger

macOS 26.3.1 arm64, rustc 1.99.0 (`b940084d7`), esbuild 0.28.2,
`scripts/package-macos-dmg.sh --five-surface`, offline, same checkout,
assets, locales, container feature, ad-hoc signing and ULMO repack. As in
22T, a temporary Swift VFS overlay masks the duplicate `SwiftBridging`
module map in Command Line Tools. Headroom excludes the forbidden limit.

The measurements below retain their original revision IDs. An external
branch split removed unrelated documentation during final validation;
`git diff` excluding README and docs confirmed identical source for
the measured revisions and their replacements:

| Slice | Measured / tested | On `task23-unified-engine` |
| --- | --- | --- |
| 23A compact registry, parity | `1532c94`, `353cdc7` | `238ca4d`, `ee539d3` |
| 23B | `988cec3` | `5e56699` |
| 23C, preview test | `6c40161`, `230575a` | `aa07e29`, `49d11f2` |
| 23D | `92d38a9` | `8eb6b45` |
| 23E | `cf317b6` | `6397cf3` |
| 23F, review fixes | `de52045`, `a375c2d` | `25a9727`, `cb0e13e` |

| Slice / source | Signed multicall (bytes) | DMG (bytes) | DMG vs previous | Usable headroom |
| --- | ---: | ---: | ---: | ---: |
| Before 23A `5f0743d8` | 4,427,376 | 1,467,474 | — | 7,085 |
| 23A `1532c94` | 4,427,392 | 1,469,158 | +1,684 | 5,401 |
| 23B `988cec3` | 4,410,896 | 1,466,294 | −2,864 | 8,265 |
| 23C `6c40161` | 4,410,912 | 1,467,090 | +796 | 7,469 |
| 23D `92d38a9` | 4,394,432 | 1,460,250 | −6,840 | 14,309 |
| 23E `cf317b6` | 4,394,448 | 1,460,514 | +264 | 14,045 |
| 23F + review `cb0e13e` | 4,394,464 | 1,461,714 | +1,200 | 12,845 |

At `5f0743d8`, `CreatePlan::build` passes no mutation ownership,
`ActiveState::finish` records even registered IDs and `close_session` can
remove an entry during preparation. Bootstrap's receiver timeout leaves
`await_exploration` running without a claim deadline.

`check-macos-dmg.sh` passed image and copied-App signature verification,
offline store maintenance, CLI dispatch, PTY input pressure and Stage 3
parity (approval, restore, model freeze, Plan and failed persistence).
`workspace_onboarding.py --multicall` on the signed binary passed the
zero-config, catalog failure and race cases and the desktop Server handoff
(foreign restore 409, original project 200, no inference replay).

Signed multicall Server, isolated homes, tool network disabled, loopback
provider: seven launches to readiness, one second idle, no startup model
traffic. Four concurrent Helpers crossed both barriers, each with a project
read and completed receipt. Peak is whole-process `wait4` high water. The
20-run settled RSS change includes session history and allocator effects;
it is not a count of retained stdio IDs.

| Source | Median startup (ms) | Median idle RSS (bytes) | Four-Helper peak (bytes) | Settled delta (bytes) |
| --- | ---: | ---: | ---: | ---: |
| `5f0743d8` | 21.768 | 8,372,224 | 13,549,568 | +2,031,616 |
| `1532c94` | 48.587 | 8,372,224 | 13,402,112 | +2,179,072 |
| `988cec3` | 34.866 | 8,372,224 | 13,320,192 | +1,916,928 |
| `6c40161` | 58.767 | 8,437,760 | 12,369,920 | +1,294,336 |
| `92d38a9` | 35.120 | 8,355,840 | 13,303,808 | +2,228,224 |
| `cf317b6` | 28.891 | 8,421,376 | 13,500,416 | +1,900,544 |
| `cb0e13e` | 61.862 | 8,437,760 | 13,516,800 | +1,376,256 |

On macOS and Linux arm64 (`rust:1.99-bookworm`, rustc 1.99.1, offline
container with loopback only, archived `5f0743d8`), `workspace_onboarding.py` passed on both standalone backends
and debug multicall. `output_limit_recovery.py` passed all six cases:
reasoning-only exhaustion stops and partial text retries once on the
generic route, across in-process TUI, stdio and Server.
The `output_limit` filter passed 14 Runtime and two OpenAI tests, including
Pi-size replay, classification and bounded retries. The original four
Headless parity scenarios passed (completion, denial, approval and cancel).
The offline Linux arm64 `package-release.py` archive measured 2,359,040
bytes (multicall 4,723,856 bytes, cached x64 esbuild 0.28.2 under emulation).
The extracted launcher passed CLI, onboarding, Stage 3 and input pressure.

### 23A reliability

- `0035adf`: a held Edit lease previously allowed a same-file write
  (`Succeeded` instead of `Denied`). Both session plans now use the same
  process-local table. Disjoint writes, cancellation and reuse pass.
- `58cfa23`: submit and close share a lock and revalidate entry identity
  after waiting. Both forced lock orders pass. Across 10,000 alternating
  terminal/registration orders at most one early terminal per admitting
  session remains, zero after registration. Early cancellation releases
  the live model binding.
- `8af0030`: a late await previously returned `collected`, and a timed-out
  start could still register. Both now check deadlines at admission/claim.
  Cancellation also exposed a missing wakeup when provider quarantine
  drained: both terminal events arrived but the Helper supervisor held its
  provider. Provider and summary cleanup now notify waiters.
- First package `8af0030`: 4,427,408 / 1,470,262 bytes (+2,788 DMG).
  `1532c94` replaces specialized hash tables with small lists for the
  eight-session host, recovering 1,104 compressed bytes. Startup varied
  across probes (baseline rerun 29.139 ms; first 23A build 63.907 ms);
  recheck at completion. Each 20-run probe added 9,028 store bytes.
- `353cdc7`: HTTP/stdio loopback Explore parity covers tool schemas, scoped
  child reads, one successful claim followed by `collected`, effects,
  per-turn and child usage, sequence and terminal routing. Run the Server
  fixture with an isolated HOME: an authenticated Server otherwise sees
  operator plugins. Provisional usage may cross the request-finished event;
  compare its ordered values separately from final usage.
- `cargo fmt --all --check`, all-target Clippy (`-D warnings`) and offline
  Nextest for Headless, Wire, Bootstrap and Runtime passed (741 passed,
  three skipped). An initial mounted CLI launch timed out during concurrent
  test discovery; standalone `check-macos-dmg.sh` passed unchanged. A
  15-pair alternating `/health` probe measured 13.279 ms median before and
  12.684 ms after, paired median difference −0.800 ms; the earlier startup
  gap did not reproduce. This does not establish a speedup.
- Linux arm64 on `5e24952`: 33 Bootstrap and 66 Headless library tests
  and all five parity tests passed in a clean offline container build.
  Reusing the prior bind-mounted debug target had failed to locate serde
  artifacts; the clean check used container-local build output.

### 23B assembly

`988cec3` shares provider preparation, built-ins, policy, instructions,
Runtime/store construction and idle restore. Server retains authentication,
plugins, session binding and launch refresh. Stdio reserves through restore
and freezes each accepted selection; a still-pending adapter returns Busy
instead of admitting a different model. The real store test rejects a second
writer, retries after release and checks that restore starts no run.

macOS: fmt, strict all-target Clippy and Nextest (Bootstrap, Server,
Headless, Wire: 550 passed); container-feature Server/Bootstrap Clippy
and 13 selected Server tests passed. Coverage includes no-model selection,
offline Free preparation, disabled providers, credentials, scoped Skill,
strict/Plan, failed reservations and restore. Mounted checks including
packaged PTY, fresh approval after restore and picker freeze passed.
The 20-run store delta was 9,028 bytes.

### 23C store resolution

- `6c40161`: macOS fmt and all-target Clippy passed. Across nine packages
  Nextest passed 1,756/1,760, 16 skipped. Two handshake timeouts passed on
  rerun; two Server startup errors exposed opening the listener too early.
  After restoring store errors before bind, all 528 Server, CLI, Headless
  and Wire tests passed. A worker retaining a real Runtime store handle
  blocks competing restore and delete after client drop until release.
  A removed or reassigned catalog ID rejects dispatch until the original
  root returns. Stdio rejects conflicting selectors and persistent cross-root
  overrides, retaining ephemeral override support.
- `230575a` (test only): a torn log permits committed-prefix reads but
  rejects rewrite planning. The fresh snapshot check confirms no change
  to files or timestamps. Missing locks fail without creation. Mounted
  checks including PTY and stale versions passed. Store growth: 9,028 bytes.
- Both macOS and offline Linux arm64 passed `workspace_onboarding.py`
  (local, stdio and multicall), including concurrent registration, ambiguous
  or unavailable catalog failures and Desktop → TUI → Desktop → direct
  stdio → Desktop. Four turns appeared once each; the approved write was
  not replayed. Linux storage, parity and 15 Runtime store cases passed.
  Three CLI `ETXTBSY` failures passed serially (11/11), the unwritable
  config case passed as `nobody` instead of root. Linux Server was 182/183:
  the writable Helper workflow reached its final parent exec but the
  container lacks the required sandbox program. No sandbox bypass.
  Native Windows is deferred to 22W as specified above.

### 23D Helper controls

`92d38a9` moves both hosts to the same tool schemas, argument checks,
provider selection, proposal verifier, scoped Edit preparation and receipt
encoder. Server supplies current run grants under the parent binding lock,
fresh configuration, project ownership and a weak-session handoff. Stdio
and local TUI use frozen selections, explicit collection and an executor
bridge for current-thread runtimes. The Edit deadline reaches admission.

macOS: 14 targeted Runtime/config tests and 1,041 affected tests passed
(three skipped). After rejecting unadvertised fields, fmt, strict Clippy
and 560 Bootstrap, Server, Headless, Wire and local TUI tests passed.
Coverage includes stale and ambiguous proposals, UTF-8 budgets, Edit
receipts, denied roles, delayed model selection with explicitly installed
tools, restore without registration, timeout and claim-once parity.
Mounted smoke and packaged PTY passed. Store growth: 9,028 bytes.

### 23E inbox

`cf317b6`: macOS fmt, strict Clippy, 812 Bootstrap/Runtime/Server tests
(three skipped), 15 Web inbox tests and the mounted PTY checks passed.
Cancellation at an approval barrier pauses three entries. Manual head
start resumes FIFO once each, with stable retries before and after start.
Tests cover stale watches, expiry versus explicit claim, full queues,
extension revocation and stream completion/reconnect. As before, the
128 KiB receipt eviction budget keeps the newest receipt even if larger
for image retry identity; the separate prompt image limit bounds it.
Store growth: 9,028 bytes.

### 23F protocol and independent review

`0255206` defines the v1 decision before `25a9727` advertises it. Strict
Clippy and 878 Headless/Wire/TUI tests passed (12 skipped); eight targeted
all-feature tests cover capability combinations, duplicate submit,
adoption and stale events. Loopback gates release an old child while the
next turn is active. Unknown authority fields at create and restore cannot
install Edit, automatic delivery or restored Helpers. The SDK compatibility
tests inspect requests and reject missing read-only support even with the
new capability.

`cb0e13e`: review found that a competing model submit could change the
active protocol identity after adapter consumption. The serialized submit
now checks active ownership before preparing a binding. Close and shutdown
signal outstanding Helpers even after parent completion. Worker registration
checks admission under the worker lock and after lease activation; expiry
revokes the lease without shortening a successfully admitted child. The
current-thread bridge cancels pending work at timeout and allows up to
100 ms for an already committed poll to return. This does not guarantee
receipt delivery under an indefinitely stalled executor or broken pipe.
The five-package rerun passed fmt, Clippy and 1,052 tests (three skipped).
Independent offline checks: 244 Web Node tests, 14 WebVM staging/guest
tests, 140 benchmark unit tests and the Python schema freshness check
passed. All 36 local file references in this task, the 22W handoff and
the stdio contract resolved.

`scripts/test-get.py` passed on macOS and Linux. The offline Linux
Python 3.12.13 image passed all 34 `test-release.py` cases; the Rust
image's Python 3.11.2 lacks the test's tar extraction filter. On macOS
the initial run and a retry with `TMPDIR` on the checkout volume reported
11 launcher timeouts. All 11 retry errors were `TimeoutExpired` (10 s).
An independent fresh `#!/bin/sh` file containing only `exit 0` took
33.398 s on first execution and 0.006 s on second execution; `/usr/bin/true`
took 0.006 s. Launcher, installer and release test sources match the base.
No timeout or system security setting was changed.
After the workspace test run ended, all 34 macOS cases passed in 3.974 s.

### Final acceptance

- Source `cb0e13e`, based on `5f0743d8`. Workspace `cargo fmt --all
  --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
  Rustdoc with warnings denied and the four debug binaries passed.
  Nextest discovered 3,444 applicable tests in 143 targets. Process
  startup delays affected seven container fixtures. Switching to the
  native harness interrupted ten more tests. All 17 passed in the batch.
  `cargo test --workspace --all-features --tests --no-fail-fast --locked
  --offline -- --include-ignored --test-threads=4` with the same offline
  exclusions passed 3,441 tests across 142 targets, counting the nested
  parity subprocess only once. `reasoning_echo` stalled at `_dyld_start`
  before entering Rust. After terminating that process, its separate
  all-feature run passed 3/3. Total: **3,444 passed**. A separate Nextest
  rerun with two workers passed 52/52, including all seven prior failures
  and ten interruptions, matched by target and test name. Seven exclusions:
  five Docker fixture cases, live catalog discovery and native MXC media.
- The pre-23F TUI with the new Headless and the new TUI with the pre-23F
  Headless passed onboarding, first selection without automatic Helper
  registration, approval, restore, model switching and Plan PTY checks.
  The new pair explicitly advertises and requests late registration; its
  first loopback request includes both delegation tools without files or
  delivery options. Five transport parity checks, TypeScript 44/44,
  Python SDK 20/20, migration 12/12, Unix inspection, input pressure,
  Stage 3, onboarding and all six 22U loopbacks passed. No paid inference.
- The final mounted DMG passed verification, copied app signing, CLI,
  storage maintenance and packaged PTY. The signed multicall passed the
  four-turn cross-client handoff. Relative to baseline: signed −32,912
  bytes, DMG −5,760, idle RSS +65,536, parallel peak −32,768 and settled
  delta −655,360. Twenty runs added 9,028 bytes to the store. The slower
  isolated startup sample did not reproduce across 15 alternating pairs:
  readiness median 13.390 → 12.408 ms, p95 16.363 → 15.207 ms; the final
  build was faster in 9/15 pairs. No consistent speedup is inferred.
- Linux arm64, network disabled: Bootstrap, Wire, local TUI, Headless
  (including the non-root config case), parity, Server (98 unit + 183
  behavior) and nine Runtime delegation tests passed. The previously
  documented sandbox-dependent Server case was excluded. Both standalone
  backends passed onboarding, Stage 3 and 22U. Installed in a path with
  spaces, the release passed CLI, multicall onboarding, Desktop handoff,
  Stage 3 and input pressure. Archive 2,345,944 bytes (−13,096);
  multicall 4,658,320 bytes (−65,536).
- Native Windows x64 MSVC/NTFS and managed credential behavior remain
  unverified. In particular, the shared child resolver does not receive
  a Windows managed credential store; tool registration does not establish
  that a stored credential can be resolved there. No Windows history
  migration, new command scheduler or automatic stdio follow-up was added.
