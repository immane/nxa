# Development tests

## CI selection

[CI](../.github/workflows/ci.yml) compares the PR merge result with its base,
or the entire push with the previous `main` tip. The `changes` job combines
the checks for all changed paths, including both sides of renames:

- Root guides, Markdown under `docs/`, `docs/images/` and issue templates
  only need path selection.
- Website and translation checker changes run `website`; `tools/perf/` runs `perf`.
- Rust workspace, extension and benchmark changes run `fmt`, `clippy`,
  the Linux/macOS `test` matrix and `doc` (Rust API documentation).
- Server web assets, server JavaScript tests and WebVM scripts or packaging
  also run `website`.

Unclassified paths, unavailable comparisons and manual runs select all checks.

## Normal workflow

The [Rust SDK](../extensions/sdk/rust/README.md) is a separate workspace.
For SDK or protocol changes, run its checks from the repository root:

```sh
cargo build --locked --offline -p nxa-cli
cargo fmt --manifest-path extensions/sdk/rust/Cargo.toml -- --check
cargo clippy --manifest-path extensions/sdk/rust/Cargo.toml --locked --all-targets -- -D warnings
NXA_TEST_BINARY="$PWD/target/debug/nxa" NXA_SDK_FIXTURE_KEY=fixture \
  cargo test --manifest-path extensions/sdk/rust/Cargo.toml --locked -- --include-ignored
```

The opt-in test uses a disposable workspace and a loopback-only provider.

The optional [TypeScript Goal profile](../extensions/apps/goal/README.md) has
separate Node tests. Build `cargo build -p nxa-cli --locked --offline`, then
run `node --test extensions/sdk/typescript/tests/*.test.mts extensions/apps/goal/tests/*.test.mts`. The tests exercise
v1 fixtures, a real private child with a loopback provider, verification,
cancellation and interruption. The dependency-free Python SDK has separate
standard-library tests:
`PYTHONPATH=extensions/sdk/python/sdk python3 -B -m unittest discover -s extensions/sdk/python/tests -p 'test_*.py'`.
Run the paired Rust suites and cross-transport parity with
`cargo nextest run -p nxa-headless -p nxa-wire --locked --offline`.
See [task 20](tasks/20-extensibility.md) for acceptance and measurement scope.

Check the [peer v2 candidate](contracts/08-peer-negotiation.md) with
`python3 -B scripts/check-peer-contract.py` (development-only Python
`jsonschema` with Draft 2020-12 support). This validates the schema, positive
and negative values, negotiation refusals and offer/reply relationships
offline. It does not exercise runtime authorization.

For the separate [Unix peer check](contracts/08-peer-negotiation.md#private-transport-check),
run `cargo test --locked --offline -p nxa-headless --test peer`, then
`python3 -B scripts/check-peer.py /absolute/path/to/nxa` against the packaged
multicall. The latter keeps input open across a partial frame to check the
callback deadline. No model, workspace or extension credentials are needed.

For the separate [saved revision profile](contracts/08-peer-negotiation.md#private-saved-revision-read),
run `python3 -B scripts/check-peer-history.py /absolute/path/to/nxa EXPECTED_SHA256`
with the recorded signed **payload** digest for each build. The script checks
the digest before each launch and uses disposable revision-6 index fixtures.
It covers capability isolation, callback veto, cancellation, mismatched and
changing bindings, replay, disconnect and partial-frame timeout.

For the Unix [runtime peer](contracts/08-peer-negotiation.md#dedicated-runtime-peer),
run `cargo test --release --locked --offline -p nxa-server --lib server::peer`,
the independent-host unit tests
`python3 -B -m unittest discover -s extensions/reference-host/tests -p 'test_*.py' -v`,
and the fixture driver `python3 -B extensions/reference-host/host.py target/debug/nxa`
after building the multicall. The driver uses disposable projects, copy-only
role executables, deterministic JSON fixtures, loopback mock providers and
simulated storage in the reference backend process. Its default run includes
the optional trusted-bundle launcher proof (`bundled-host`), independent
no-host Core startup (`no-peer`) and matrix preparation scenarios for context,
review, profiles, supervisor, multi-agent, dynamic tools, provider/remote
cancellation, plugin v2 and an independent HTTP client; the launcher reads
only an explicit canonical trusted bundle directory and never searches the
workspace, `PATH` or environment; path validation assumes stable ancestor
directories (descriptor-relative traversal is left for production reuse).
`--digest SHA256` verifies the candidate before each launch; 26J.5
uses it for the signed candidate pin. Append `--failures` to add fail-closed
approval timeout, malformed-reply, disconnect and authenticated
operator-revocation scenarios. To check feature variants, build the minimal,
server+web+tui and/or Full multicalls and run
`python3 -B extensions/reference-host/variants.py --minimal PATH
[--full PATH] [--server-web-tui PATH]`.
The development evidence and row mapping are in
[tasks/evidence/26j-external-matrix.md](tasks/evidence/26j-external-matrix.md);
the accepted default-package candidate, pinned-digest commands, outputs and
final security/permissions review are in
[tasks/evidence/26j-default-candidate.md](tasks/evidence/26j-default-candidate.md);
[tasks/evidence/26j-candidate.md](tasks/evidence/26j-candidate.md) remains the
historical J.5C failed-gate record.
`python3 -B scripts/check-runtime-peer.py` is a
compatibility entry point for the same driver. On macOS, build with
`cargo build --locked --offline -p nxa-cli --features container,session-tasks-internal`
and append `--transfer` to exercise a supervised local Development command,
transfer replay and operator stop.

Command-plugin regressions cover v1 positional arguments, v2 schema validation
and complete approval previews, literal JSON stdin, concurrent input/output,
deadline handling, and catalog import/revocation. Run the focused Rust tests
with `cargo nextest run -p nxa-tools -p nxa-server --lib --locked --offline
-E 'test(plugins::tests)'`. The macOS sandbox checks use local commands, not a
provider or a real MCP service. Web Node tests cover manifest review and
displaying complete structured approvals without interpreting their content.
Session-mode tests additionally cover per-registration isolation, state reuse,
revocation, idle expiry, timeout, and mismatched response frames. Run
`cargo test -p nxa-tools --locked --offline --lib exec::session::tests` on
macOS for the focused lifetime tests. The optional Node bridge tests exercise
a fake stdio MCP service; see [browser session setup](../plugins/README.md#keep-a-browser-open-across-approved-calls)
for a real Playwright smoke check.

Tool-network regression tests cover configuration inheritance/CLI overrides and
macOS sandboxed TCP/UDP loopback connectivity/denial in strict and development
modes, including a spawned child and IPv6 TCP when available. The UDP test uses
`cc` to build a project-local client. They use a reachable local control service,
not public endpoints. Linux sandbox variants remain ignored unless selected;
the Linux CI job installs Ubuntu's packaged `bubblewrap` and runs a `bwrap`
probe with the executor's namespace and mount flags before the test suite,
leaving the distribution's AppArmor policy in place. Local Linux runs need a
working `bwrap` and its distribution AppArmor profile for unprivileged user
namespaces; run `network_policy_reaches_live_service` with `--run-ignored all`
on such a host. The container offline namespace/readiness
check is also opt-in: see [container network checks](../extensions/apps/container/README.md#tool-network-selection).
The `--network disabled` flag disables tool networking, not provider requests.

Release packaging has offline stdlib-only regression tests:
`python3 scripts/test-release.py` and `python3 scripts/test-get.py`. These cover
the piped installer (latest, beta fallback and corrupted downloads), archive
determinism, checksums, installation, tampering, symlink rejection, macOS ICNS payload replacement, and
CLI dispatch without compiling Rust. Clean-cut storage tests cover rejecting
legacy, `.migration.json`-marked or mixed layouts without writes, leaving a
leftover sibling `.migration.lock` untouched, preserving shared
`session-store.lock`, index and per-session coordination, and revision-6
operations. Legacy snapshot migration scripts are removed; do not run or
restore them. An actual native artifact requires
`python3 scripts/package-release.py --offline` and an extracted-install smoke
test on each intended platform; unit tests alone do not establish binary
compatibility.

Surface selection is compile-time only in `nxa-cli`: default features are
`tui`, `web` and `app` (`app` implies `web`). Release packages use these fixed
variants:

- **minimal:** `--no-default-features --features session-tasks-internal`
  (CLI, `headless --stdio`, Server API; TUI/Web/App disabled).
- **server+web+tui:** `--no-default-features --features
  tui,web,session-tasks-internal` (CLI, headless, Server, TUI and embedded Web;
  no desktop App).
- **full:** `--no-default-features --features tui,web,app,session-tasks-internal`
  (all surfaces; macOS Full DMG).

`scripts/package-release.py --variant minimal|server-web-tui|full` builds native
macOS arm64 and Linux x86_64 `.tar.gz` archives with install metadata and
SHA-256 sidecars. macOS builds use `release-package` and are code-signed with
`NXA_CODESIGN_IDENTITY` (default ad-hoc for the `0.7` beta; a future stable
release requires Developer ID).
Linux uses the size-focused `release-linux-package` profile. Windows builds
`--variant minimal` through `packaging/windows/build.py` as a deterministic
`.tar.gz`; its default `--variant full` keeps the existing desktop/portable ZIP.
The release matrix publishes minimal and server-web-tui for macOS arm64/Linux
x86_64, Full macOS DMG, Windows minimal `.tar.gz` plus Full ZIP, and the
unchanged i686 WebVM binary. Container remains omitted from default packages
and is enabled only by explicit feature builds. Disabled TUI/Web entry points
must fail explicitly. Full macOS uses the Swift AppKit/WebKit launcher; the
legacy `core-minimal` DMG measurement option remains for historical comparisons
only and is not a release artifact.

The Linux workflow verifies both native `.tar.gz` variants. Linux uses the
size-focused `release-linux-package` profile. `scripts/install.sh` builds
separate binaries with Server Web and session tasks enabled. Verify a terminal
archive and its manifest, checksums, signature and payload with
`python3 -B scripts/check-terminal-package.py ARCHIVE --variant
minimal|server-web-tui [--extract-to EMPTY_DIR]`. Generate macOS Homebrew
formulae after building the signed archives with
`python3 scripts/package-homebrew-formula.py ARCHIVE --variant
minimal|server-web-tui --tag vX.Y.Z --output FORMULA.rb`. The tap repository is
`immane/homebrew-tap`, tap name `immane/tap`, with formula `nxa` for
server-web+tui and `nxa-runtime` for minimal; both install the executable `nxa`
and conflict with each other. The tap repository and final release URLs are
operator metadata. The archive layout installs the signed binary and config
helper under `libexec/nxa`; the generated formula links `bin/nxa` to that
payload so the helper stays beside the executable.
The native archives and i686 WebVM package
build with esbuild 0.28.2 minifying the embedded Web assets by default; the
WebVM rootfs keeps the kernel-compatible gzip format (compressed
with zopfli) and does not require a kernel rebuild. The Linux workflow installs
into a path with spaces and runs the CLI and both PTY fixtures against the
installed `nxa`. With the distribution's `bubblewrap` installed, run
`python3 -B crates/nxa-tui/tests/linux_release_tasks.py /path/to/bin/nxa`
as an ordinary Linux user. This requires a working sandbox and visible
same-user `/proc` descriptors. It checks `task-views-v1`, collection of a
nonzero exit and output, and release of a live command's descriptor on
session close. The Linux release builds on Ubuntu 24.04 and verifies the
checksummed archive on Ubuntu 26.04 with the same sandbox probes as CI
and the local coding loop below. The 24.04 hosted runner denied `bwrap`
UID mapping; keep the stock security policy on both runners.
The WebVM guest QuickJS CGI/JSON helper and the 8 KiB guest
instruction bound are covered by
`node --test website/scripts/quickjs-guest.test.mjs`; Brotli package staging
and raw-fallback wiring are covered by
`node --test website/scripts/webvm-assets.test.mjs`. The macOS workflow
verifies and mounts the actual DMG, checks
the App signature and exercises the copied bundle's CLI and TUI. On all three
platforms, `check-release-cli.py` checks the installed multicall binary for
known simulation markers and tests rejection of obsolete tool modes and
test-only Headless options. Repeat these
checks with:

```sh
python3 -B scripts/check-release-cli.py /path/to/bin/nxa
python3 -B crates/nxa-tui/tests/input_pressure.py /path/to/bin/nxa --multicall
python3 -B crates/nxa-tui/tests/stage3_parity.py /path/to/bin/nxa --multicall
python3 -B crates/nxa-tui/tests/workspace_onboarding.py /path/to/bin/nxa --multicall
python3 -B crates/nxa-tui/tests/core_workflow.py /path/to/bin/nxa --multicall
python3 -B crates/nxa-tui/tests/plugin_lifecycle.py /path/to/bin/nxa --multicall
sh scripts/check-macos-dmg.sh /path/to/package.dmg
```

For [22T](tasks/22t-tui-workspace-onboarding.md), build `cargo build
--locked --offline -p nxa-tui -p nxa-headless` and run `python3 -B
crates/nxa-tui/tests/workspace_onboarding.py target/debug/nxa-tui` to cover
both standalone backends. The multicall invocation also exercises the live
desktop Server and saved-session handoff against a loopback fixture.
The multicall run continues the same session through Desktop, TUI,
Desktop, direct stdio and Desktop, checking each turn exactly once and
no replay of an approved write. On macOS/Linux also run
`python3 -B scripts/check-unix-sessions.py target/debug/nxa` for offline
inspection, missing shared guard, index and per-session locks, torn tails and
stale deletion previews.

For [25B](tasks/25-core-stabilization-and-modularization.md#25b--define-the-minimum-complete-product),
use the signed `nxa.app/Contents/Resources/nxa` from each comparison image.
Run the mounted checks (including `core_workflow.py`) and `workspace_onboarding.py`
above. The separate LSP lifecycle check requires Node and the repository's
sample plugin, installed into an isolated temporary directory. The coding
workflow requires a working local sandbox, a loopback provider fixture
and no external service. A missing sandbox is a failed prerequisite;
never substitute a local unsandboxed run. Use the packaged TUI and
interactive Headless for tool use; `nxa run` is a tool-free one-shot.

For [22U](tasks/22u-reasoning-budget-and-output-limit-recovery.md), build
`cargo build --locked --offline -p nxa-tui -p nxa-headless -p nxa-server`.
Run `python3 -B crates/nxa-tui/tests/output_limit_recovery.py target/debug/nxa-tui`
to check both TUI backends and Server with isolated stores and a loopback SSE
provider. A generic endpoint must stop after reasoning-only exhaustion and
retry partial text once. For the supported route, run `cargo test --locked
--offline --lib -p nxa-runtime -p nxa-openai output_limit` to verify the
recorded Pi response sizes, request caps and adapter encoding without inference.

The Windows release job builds the portable ZIP with `release-package` and
`windows-beta`, extracts it into a path with spaces and non-ASCII characters,
and verifies the archive checksum, manifest, hashes, PE subsystems and CLI
version with `scripts/check-windows-package.py`. It then runs
`scripts/check-release-cli.py` and `scripts/check-windows-sessions.py` on the
extracted `nxa-cli.exe` without a sibling Headless executable. The history
smoke uses a synthetic checkout, a loopback provider and a disposable Local
AppData root to exercise listing, read-only inspection, deletion previews,
stale-token refusal, TUI source-policy refusal, restart continuation and
legacy-layout refusal. The `windows-port.yml` synthetic job runs the same
history smoke plus the ConPTY Server/TUI/Headless continuity fixture against
the built CLI. These checks do not replace interactive Windows console,
WebView2/MXC or packaged desktop-launcher acceptance. The macOS job likewise
does not replace Finder App launch, upgrade, and mounting on the minimum
supported macOS version.

Native Windows x64 MSVC revision-6 storage and client behavior are exercised
with `cargo test --locked --target x86_64-pc-windows-msvc` for
`nxa-session --lib`, `nxa-server --test behavior windows_native::` (default
and `--features windows-beta`), `nxa-headless --test stdio -- history_`,
`nxa-tui --test behavior`, and `nxa-cli --test behavior` (default and
`--features windows-beta`). The managed-store tests cover session lifecycle,
interrupted create/append/delete/rewrite recovery, two-process contention,
restore and cross-client continuity, read-only inspection and maintenance CLI
dry-run/stale-token behavior. `nxa-cli` also checks Windows TUI rejection of
`session.source = "local"` and custom shared paths, and targeted `nxa-tui`
library tests cover restored-session continuation into the shared store and
stdio `--history-default` forwarding. Its Windows behavior suite runs
`crates/nxa-cli/tests/windows_tui_continuity.py` against the multicall binary
over Windows ConPTY: Server saves a turn and closes, the real TUI restores and
continues it, Server sees the new turn, direct stdio restores and continues it,
and Server sees all three turns with no replayed inference. The script uses
only a synthetic profile/checkout, a loopback provider and a non-ASCII/space
path. `windows-port.yml` runs this behavior suite before the installed history
smoke. Run the ignored directory-flush probe and
the two large-log session tests explicitly on a disposable Windows acceptance
profile. The ignored Windows history measurement runs one fresh process per
`NXA_BENCH_BATCHES` value (for example `8`, `64` and `256`) with
`cargo test --locked --target x86_64-pc-windows-msvc --profile release-package
-p nxa-session --lib -- measure_windows_history_reads --ignored --nocapture
--test-threads=1`; record wall-clock timings, peak working set and body-read
counts, and do not treat them as CI thresholds. Synthetic tests inject an
isolated Local AppData root; installed package acceptance must use a disposable
Windows user/profile or VM.
`scripts/check-windows-sessions.py` verifies the Known Folder resolves inside
its disposable profile before running and refuses legacy layouts without
mutation, but process environment injection alone is not proof of isolation
for general installed use. Process termination injection is not hardware
power-loss evidence. The Windows Beta desktop handoff requires the separately
delivered MXC component and remains blocked when that component is unavailable;
storage and CLI maintenance work without MXC.

Run checks for the affected packages, **sequentially**. Concurrent Cargo builds,
tests, and clippy commands share the target directory lock and do not accelerate
validation. Avoid checking the same code immediately before clippy (which already
checks it).

The local Skill reader's unit tests (`cargo test -p nxa-tools --locked
--offline --lib skills::tests`) cover metadata-only discovery, independent
user and project IDs, explicit project enablement, and descriptor-scoped
body and reference access. For frontend smoke checks, open `/skills` in the
authenticated Web client, or enter `:skills` then `:skills user:<name>` in the
TUI command line. Close the preview with Escape and confirm the draft and
transcript are unchanged. Previewing a Skill must not start a run.

With real tools in development mode, switch the Web tool-mode chip from
**Auto in project** to **Read only**, submit a task that proposes a write, and
confirm the write is denied while normal reads continue. Switch back to Auto
for the next task. Check that an active run and its queued prompt keep the mode
recorded at submission, and that steering rejects a mode change. Strict,
no-tools, and container configurations use static labels.

Cancellation/storage regressions in `nxa-runtime` cover completed writes after
cancellation or deadline expiry, saved tool outcomes followed by another run in
the same session without replay, and blocked writers that remain protected even
after late completion. Server tests assert storage refusals return HTTP 503 with
an explicit diagnostic and mint no run. These tests use local stores and gated
workers, not live providers.

Small-context runtime regressions include metadata-only budget diagnostics for
pre-reduction, protected-floor, summary-candidate, retained-view, and final
request stages. `cargo nextest run -p nxa-runtime budget_ --locked --offline`
covers disjoint payload-byte accounting, previewed versus original results,
task/summary generation caps, unknown windows, and exclusion of private payload
text from diagnostics. Byte-pressure regressions cover large token windows whose
fixed retained byte ceiling triggers archived summarization of pinned
unknown-effect reasoning, oversized candidates that exceed the request byte
ceiling before planning, and deferred hard byte projection through a complete
staged summary. These are heuristic estimates, not exact provider token
counts. `planning_output_reserve_tokens` is the task policy's headroom, including
on summary diagnostic lines; `request_max_output_tokens` is the separate cap on
that particular request. The retained view may be larger than the final
previewed request. Persistence formats are unchanged; the event stream adds the
`model-request-retrying` progress event. Detailed budget diagnostics require a
host-owned diagnostic writer; ordinary stderr receives one concise utilization
line per request. The test-only scripted headless runner retains its existing
stderr contract; `nxa-headless` CLI tests cover separate and merged streams and
a closed stdout pipe without relaxing their output assertions.

Runtime output-projection regressions cover a 128 KiB old warning log under large
and unknown windows, an untouched latest complete non-command exchange,
preserved unknown effects/arguments/reasoning, unchanged source records, no
extra summary calls, opaque continuation bypass, stable first-exposure command
bounds, deduplicated diagnostic lines, and emergency truncation provenance.
`host_archive` coverage verifies exact bounded references, invalid or path-like
arguments, missing records, range and search reads, long-line truncation,
active-session binding, cross-session refusal, store reopen, original-source
retention, and end-to-end retrieval without re-execution.
Server JSON tests keep cache counters independent from input and preserve null
for unknown values. Runtime usage tests verify terminal cache merging. A
synthetic multi-turn replay compares
cumulative estimates, not measured provider usage. Prompt-cache regressions in
`nxa-openai::provider::prompt_cache_tests` compare the encoded system message,
tool definitions, and message prefix across growing transcripts for Chat
Completions and Anthropic Messages, and `nxa-context`/`nxa-runtime` tests
assert that per-turn estimates do not enter the note and that normal requests do
not rewrite already-sent tool output. DeepSeek's alternate
`prompt_cache_hit_tokens` counter is covered beside native cache fields; none of
these tests measures a live provider's cache hit rate. Existing reduction fixtures
retain non-output pressure so their uncertainty-pinning and actual compaction
assertions remain exercised.

The opt-in provider `task_reasoning_effort` setting has offline coverage in
`nxa-config`'s `task_reasoning_effort` test target, `nxa-openai`'s
`reasoning_effort_tests`, and the existing server configuration integration
module. These verify strict configuration roundtrips, preserved historical
reasoning, explicit summary-hint precedence, unchanged generation caps, endpoint
rejection before network I/O, and preservation/clearing through configuration
updates. They verify request encoding, not a live model's compliance or repair
quality. Benchmark launcher tests separately verify experiment metadata.
Layered-thinking regressions additionally cover model/provider/global precedence,
canonical inheritance, atomic rejection of incompatible model/provider changes,
global HTTP updates, inherited unsupported-adapter rejection in both Server and
TUI resolution, and per-run TUI snapshots. Web Node tests cover hydration without
writes, explicit setting/clearing, authentication, busy state and save errors.

```sh
cargo fmt --all --check
cargo nextest run -p nxa-tools -p nxa-container -p nxa-tui -p nxa-server --locked --offline
cargo clippy -p nxa-tools -p nxa-container -p nxa-tui -p nxa-server --all-targets --locked --offline -- -D warnings
```

Use only the relevant `-p` arguments. To test one integration module, use its
name (for example `cargo nextest run -p nxa-tools fs_patch --locked --offline`).
For changes to frontend fixture fields, also run `cargo check -p nxa-cli
-p nxa-tui-local --all-targets --locked --offline`. This builds the stdio
client alongside local backend tests, a feature combination the full
workspace suite can mask.
TUI, server, tools, and container integration tests share one `behavior` target
per package instead of linking an executable for every source file. New
integration modules in these packages must be added to `tests/behavior.rs`;
automatic test target discovery is disabled in their manifests.
The `website` CI job runs the embedded Web client's regressions with Node.js:
`node --test crates/nxa-server/tests/web_*.mjs`. They exercise settings
navigation, tool argument presentation, literal code content, bounded
replacement diffs, streaming/final output, disclosure states, and the install
prompt flow, project-tree saved-session grouping and rendering, live-thinking
disclosure and bounded streaming previews, and busy-state wiring with a small DOM
double. Provider settings coverage includes stored-token create/update, no
secret echo, deletion through the authenticated route, a conflict when a model
still references the provider, and enabled/disabled selection enforcement.
First-connection coverage checks Provider setup, saved-session restoration,
reconnection and the Free consent reset.
Editor regressions cover separate list/create/edit states, unsaved draft protection,
duplicate-ID refusal, cross-editor save locking, failure preservation, and deletion
dependency hints. Palette tests cover the radio-card inventory, restored selection,
immediate application/persistence, system fallback, and unavailable browser storage.
Connection-liveness tests use an injected clock and fake HTTP responses to cover the
two-failure threshold, the quiet single failure, recovery that reloads saved
sessions, a foreground-run snapshot check, timeout abort, and pausing while the
page is hidden or unloaded. They do not run a live server.
The opt-in live context-endurance regression starts a real server using the default
configured provider, grows a saved session past the local 1 MiB byte budget,
restarts the server, and resumes the same session:
`python3 tools/benchmarks/live_context_endurance.py`. It makes real model requests,
so it is not part of the default suite; its report records run outcomes, request
estimates, context reductions, and preserved source-history size. Offline helpers
run with `python3 -B -m unittest discover -s tools/benchmarks -p 'test_*.py'`.

Background delegation has offline coverage in `nxa-runtime` (job claims,
parent cancellation on both sides of completion, out-of-order results, and
next-boundary steering), `nxa-session`/`nxa-openai` (typed child-result
provenance, saved-history round trips, Chat Completions replay, and explicit
protocol rejection elsewhere), `nxa-tools` (project-only read/list/search
jails), and `nxa-config` (model/thinking allowlist resolution). The loopback
`nxa-server` tests exercise `delegate_start`/`delegate_await`, explicit
`queue` delivery waking an idle session with a read-only tool-free follow-up,
and Propose returning a valid exact replacement or rejecting a stale one
without modifying the file. Helper preview tests cover incremental text before
completion, run and authentication checks, and the Web card and Markdown dialog
updating without replacing a completed reply with a stale poll. The TUI binary
tests verify that registrations require explicit collection (no delivery field)
and that the awaited result channel is driven by the TUI's current-thread
runtime. A manual live TUI run
has exercised parent/child Chat Completions inference and explicit await;
those tests do not run a live provider automatically, measure concurrency
capacity, or verify restart recovery; unconsumed child results are in-memory
only. The scripted one-shot Headless path is test-only. Interactive stdio
can register read-only Helpers with explicit collection, covered in
`nxa-headless/tests/stdio.rs`.

Writable Helper regressions use `-E 'test(helper)'` in `nxa-tools`,
`nxa-runtime`, and the server's `behavior` target.
Gated workers exercise descriptor-bound reservations, two independent commits,
alias and stale-file refusal, and revocation before and after commit admission.
The loopback Web fixture uses distinct frontend/backend files and a parent-owned
integration check, observes conflicts across sessions, and reads Edit effects
after a child reply fails. Run the Web Node tests for the opt-in, Inspect, and
Collect presentation. These mocks do not replace release footprint checks or
measure live provider usage.

Thinking also has a stylesheet contract
check for the clipped preview and bounded expanded panel; these do not replace
browser layout checks. Navigation tests cover direct session selection, restore
loading and failure cleanup, conflicting-action guards, and next-task model
switching with preserved session/project identity and explicit storage errors.
Project tests cover omitted/blank default names, authenticated native-picker
gating, serialized dialogs, safe result validation, cancellation, timeouts and
unavailable desktop tools. Node tests cover read-only folder selection, optional
names, preserved custom names/drafts, stale replies and overlapping-submit guards.
Picker tests use injected results and local subprocess fixtures, not interactive
desktop dialogs; the actual macOS/Linux desktop integration needs manual checking.

To check macOS first-click behavior, leave the nxa workspace visible and make
another app active. Without first clicking the title bar, click a session, the
Settings button, a menu trigger, or the composer. Switch away again before each
check. The first click should activate nxa and perform the action once (or put
the caret in the composer). Verify that the title bar still drags the window
and that actions with confirmation still prompt. Browser and Node tests do not
exercise this native window activation path.

`nxa-openai`'s `runtime_keeps_wire_prefix_stable_as_occupancy_and_calibration_change`
regression captures loopback HTTP requests from the real runtime and adapter,
with a known window and usage-driven estimator calibration, rather than using
a hard-coded runtime note. It checks the generated system, tools, and message
prefix. Server saved-session
listing, history, restore, and continuation are covered by the server test
suite with a reopened file store.
The default Unix TUI suite also requires Python 3 for its pseudo-terminal
credential-startup regression; it uses an isolated FIFO and loopback listener.
The default `input_pressure` regression also uses Python 3, a real PTY and a
loopback-only SSE provider. It verifies that an 80-character burst (larger than
one input batch) appears intact while output continues, then checks draft
clearing and cancellation. Its ten-second watchdog is a functional deadlock
bound, not the 100 ms performance acceptance threshold. No live service or
user credentials are used.
On Unix, run the same fixture against both backends to check submission,
streaming and cancellation in two slots, isolation when switching away from
a streaming slot, and terminal restoration on `:q`. The stdio runs also
verify that child diagnostics stay off a shared terminal but reach a
redirected stderr. Build the two executables together so the stdio client
can start its paired child:

```sh
cargo build --locked --offline -p nxa-tui -p nxa-headless
python3 -B crates/nxa-tui/tests/input_pressure.py "$PWD/target/debug/nxa-tui" --compare-backends
```

For the multicall TUI, exercise bracketed multiline paste, Shift+Enter,
Ctrl/Cmd+Enter queueing and Enter steering against a loopback provider:

```sh
cargo build --locked --offline -p nxa-cli
python3 -B crates/nxa-tui/tests/paste_newline.py "$PWD/target/debug/nxa" --multicall
```

The Stage 3 parity fixture runs approval slot switching, restore without
replay or grants, frozen model after acceptance, and Plan write denial through
the same offline provider for both backends. It also temporarily obstructs
the private fixture store to verify that an accepted run reports failed
persistence, while a rejected submission leaves its draft in the composer
without calling the provider:

```sh
python3 -B crates/nxa-tui/tests/stage3_parity.py "$PWD/target/debug/nxa-tui" --compare-backends
```

On Linux `input_pressure.py` also rejects native-readiness fallback and checks
that the observer does not change stdin's `O_NONBLOCK` bit. Linux-only
`input_ready` unit tests cover cancelled waits, stale readiness, later input,
batch cooldown and hangup errors. Native readiness requires the Linux Tokio
I/O driver; other platforms retain the periodic input path.

The experimental Stage 4 multicall candidate is an explicit build; it does not
replace the standalone binaries or the `scripts/nxa` install path:

```sh
cargo build --locked --offline -p nxa-cli --features container
target/debug/nxa --help
cargo nextest run --locked --offline -p nxa-cli
python3 -B crates/nxa-tui/tests/stage3_parity.py "$PWD/target/debug/nxa" --multicall
```

The multicall behavior tests copy only `nxa` into a path with spaces. They
check Server config validation and authentication, rejection of scripted tasks,
live one-shot replies and failures against a loopback provider fixture,
and the interactive Headless handshake. The Unix PTY cases run the
streaming/cancellation and Stage 3 parity fixtures through `nxa tui` with no
sibling Headless executable. These tests do not launch the macOS App or
exercise container isolation.

The macOS packager, Linux release archive and i686 WebVM package build require
esbuild 0.28.2. To use the same standalone binary as release CI on Apple
Silicon, run:

```sh
npm install --prefix "$PWD/target/nxa-build" --ignore-scripts --no-audit --no-fund @esbuild/darwin-arm64@0.28.2
export NXA_ESBUILD="$PWD/target/nxa-build/node_modules/@esbuild/darwin-arm64/bin/esbuild"
cargo test -p nxa-server --locked --offline --test behavior web_shell::
```

On Linux, use `@esbuild/linux-x64@0.28.2` and point `NXA_ESBUILD` at
`node_modules/@esbuild/linux-x64/bin/esbuild`. The WebVM Docker builder installs
and pins the same tool, and its rootfs archive uses standard gzip compressed by
zopfli so the existing kernel can decompress it without a rebuild. Unset
`NXA_ESBUILD` for ordinary development with the original Web sources.
Use `scripts/package-macos-dmg.sh "$OUT"` for a signed local Full App
candidate. The packager reports the repacked size and rejects oversized
images. Run `sh scripts/check-macos-dmg.sh "$OUT/nxa-macos-arm64.dmg"` to verify
the image and copied App signature and run the multicall PTY fixtures
against `nxa.app/Contents/Resources/nxa`, and check bare `nxa`, `nxa config`,
one-shot, and Server config/project validation. The App requires local port
8471 and must leave another listener untouched. With the port available on
a disposable profile, launch from Finder and verify embedded login, browser
login, project selection, restart with a new owned child, and quit with no
child left running.

### Local macOS App build and update rules

The macOS and Linux release scripts and `scripts/install.sh` enable
`session-tasks-internal` by default and omit `container`. Container remains an
explicit compile-time feature for development and companion builds; its
supported distribution is restored in Task 29. Only the macOS Full DMG is
subject to the strict `< 1,474,560` byte gate. Use the packaging scripts rather
than a plain `cargo build` when validating a release package: a plain build
omits `session-tasks-internal` unless requested, and omits Web asset minification
when `NXA_ESBUILD` is unset. These rules must be followed for any local package
update:

1. **Pinned Web minifier.** Set `NXA_ESBUILD` to esbuild 0.28.2 as shown above.
   `crates/nxa-server/build.rs` minifies `app.js`, `app.css`, `i18n.mjs` and
   `zh-CN.mjs` into `OUT_DIR`; `index.html`, the manifest, service worker and
   icons are embedded directly from `crates/nxa-server/web/`. Edit only files
   under `web/`, never generated output. The packager rejects a missing or
   wrong esbuild version.
2. **Fresh output directory.** `scripts/package-macos-dmg.sh` refuses to
   overwrite an existing `nxa.app` or `nxa-macos-arm64.dmg`. Build with:
   `NXA_ESBUILD=... CARGO_NET_OFFLINE=true sh scripts/package-macos-dmg.sh
   "$PWD/dist/<fresh-name>"`. It builds the `release-package` multicall with
   `--features session-tasks-internal`, signs with 16 KiB pages, repacks the
   ULMO DMG and enforces the strict `< 1,474,560` byte limit. The legacy
   `--variant core-minimal` and `--measurement-no-container` options remain
   compatibility paths for historical measurement layouts, not 26M release
   artifacts; `--measurement-no-container OUT` requires an explicit output
   directory and writes the same default feature set to
   `OUT/measurement-no-container/`. Packaged Web builds
   also trim leading indentation from `index.html` into build output only; the
   source asset stays unchanged. Run `scripts/check-macos-dmg.sh` on the Full
   DMG. This provides no replacement Container backend.
   For the experimental host, use `--measurement-companion OUT` instead.
   This selects `container-companion,session-tasks-internal` and writes to
   `OUT/measurement-companion/`. Follow the [backend installation steps](../extensions/apps/container/README.md#local-container-backend-companion)
   before testing Container mode.
3. **Known Command Line Tools Swift overlay.** If the local standalone
   Command Line Tools report duplicate `SwiftBridging` modules, compile the
   launcher through an invocation-only VFS overlay instead of modifying system
   files. For example:

   ```sh
   work=$(mktemp -d)
   : > "$work/empty.modulemap"
   printf '{"version":0,"roots":[{"name":"/Library/Developer/CommandLineTools/usr/include/swift/module.modulemap","type":"file","external-contents":"%s/empty.modulemap"}]}\n' "$work" > "$work/vfs.json"
   swiftc_path=$(xcrun --sdk macosx --find swiftc)
   printf '#!/bin/sh\nexec %s -vfsoverlay "%s" "$@"\n' "$swiftc_path" "$work/vfs.json" > "$work/swiftc"
   chmod +x "$work/swiftc"
   SWIFTC="$work/swiftc" NXA_ESBUILD="$NXA_ESBUILD" CARGO_NET_OFFLINE=true \
     sh scripts/package-macos-dmg.sh "$PWD/dist/<fresh-name>"
   ```

   Omit the `SWIFTC` override when the selected toolchain does not have the
   duplicate-module error. Run `sh scripts/check-macos-dmg.sh OUT/nxa-macos-arm64.dmg`
   before replacing an installed App.
4. **macOS scrollbars (#207/#208).** The launcher targets macOS 13.0
   but must record the selected build SDK in `LC_BUILD_VERSION`. The
   packager passes `-isysroot` through to Clang and checks the linked SDK
   after stripping. Inspect it with `xcrun vtool -show-build
   /Applications/nxa.app/Contents/MacOS/nxa`. With automatic scrollbars,
   scroll the sidebar and conversation, hover and drag each thumb, then
   move away. Check for a transparent track and native automatic hiding.
5. **Install verification.** Quit the running App cleanly before replacement,
   copy the new signed `nxa.app`, verify `codesign --verify --deep --strict`,
   launch it, and check that its `/health` response advertises
   `"task_views": true` (the task features are enabled by the package build).

The default `credential_env` regression (macOS and Linux) also needs `cc`,
which Rust already requires as its linker. It compiles a temporary shim and
preloads it into the TUI (`DYLD_INSERT_LIBRARIES` / `LD_PRELOAD`) to record
the names, never the values, passed to libc `getenv`. Startup must not look up
the selected or an unselected provider's credential variable; a submission to
a loopback listener must look up the selected one. On macOS the shim also
records `open`, `connect` and process-creation calls: startup must open the
configuration but no `credentials.json`, internet connection or process. Calls
that bypass these libc entry points are not observed.

The TUI has an opt-in real-terminal rendering regression (Unix and Python 3):

```sh
cargo nextest run -j 1 -p nxa-tui session_commands_preserve_the_terminal_screen --run-ignored all --locked --offline
```

It connects stdout and stderr to the same pseudo-terminal and checks incremental
rendering at three sizes while opening commands, creating/listing/switching
sessions, and opening/closing help. It uses an empty configuration and temporary
home without submitting a prompt. Runtime diagnostics must not write directly
to a terminal owned by the TUI.

Server and Headless integration tests enable `testing` through development
dependencies. Server fixtures explicitly use `Server::scripted_for_tests`.
For offline protocol experiments, build `cargo build -p nxa-headless --features testing`
and run `target/debug/nxa-headless --stdio --scripted-provider`. Regular builds
reject scripted tasks and provider flags.

Development/test builds retain line-table debug information, debug assertions,
overflow checks, and incremental compilation. Dependencies omit debug information.
The test profile inherits these dev settings. Full local-variable/type debugging
is available with `cargo build --profile debugging` (or
`cargo test --profile debugging`). Release settings are unchanged. The first
build after changing profiles must rebuild cached artifacts; subsequent runs
reuse the new profile.

## Low-value category

Low value means **low additional regression coverage in everyday development**,
not permission to remove the test. These tests are preserved:

| Tests | Why optional | Default behavior |
| --- | --- | --- |
| TUI `cov_keys`, `cov_keys_edges` | Exhaustive census of the published **test-only** keymap; the executable's actual key handling is tested separately | `low_value` target requires `low-value-tests`; not compiled or run normally |
| TUI `terminal_entry_points_keep_their_signatures` | Compile-time signature pin, not terminal cleanup behavior | Ignored with a `low-value:` reason |
| TUI `crate_root_reexports_alias_the_decision_builders` | Root/module aliases, not approval binding behavior | Ignored with a `low-value:` reason |
| Fakes `root_reexports_alias_their_defining_modules` | Re-export aliases, not fake execution behavior | Ignored with a `low-value:` reason |
| Core `root_reexports_alias_defining_modules`, `root_traits_alias_defining_modules`, `root_constants_alias_defining_modules` | Re-export/type aliases; actual public API callers already compile | Ignored with a `low-value:` reason |
| Nine pre-existing TUI `keys::tests` checks | Already marked redundant with the optional keymap census | Remain ignored |

Do **not** classify all `cov_*` tests as low value. Approval/stale-grant checks,
filesystem confinement, cancellation, deadlines, quarantine, output budgets,
protocol validation, terminal restoration, and observable rendering regressions
remain in the default suite. Ignoring individual checks avoids running them but
does not avoid compiling their containing target; feature gating avoids both.

Run the low-value and ignored checks explicitly:

```sh
cargo nextest run --workspace --all-features --locked --offline --run-ignored all
```

The macOS/Linux CI suite includes ignored tests except four checks that need
external fixtures. On Linux, the test job provisions and probes `bubblewrap`
first, so the sandbox-dependent ignored checks run against a real backend:

- `nxa-container`'s `gateway::tests::offline_gateway_and_shared_namespace_have_no_external_routes`
  needs a Docker daemon and a cached gateway image (`NXA_TEST_GATEWAY_IMAGE`).
  Run the [container network check](../extensions/apps/container/README.md#tool-network-selection)
  separately on a provisioned host.
- `nxa-container`'s `container_mode_switch_recreates_environment_and_revokes_old_scopes`
  and `docker_managed_sessions_reuse_and_release` also need a cached workload
  image and a disposable workspace. Set `NXA_TEST_GATEWAY_IMAGE` and
  `NXA_TEST_WORKLOAD_IMAGE` to immutable local image IDs and
  `NXA_TEST_CONTAINER_WORKSPACE` to an absolute, disposable project directory.
  Run both sequentially with `cargo test -p nxa-container --lib --locked --offline --
  container_mode_switch_recreates_environment_and_revokes_old_scopes
  docker_managed_sessions_reuse_and_release --ignored --test-threads=1`.
- `nxa-windows`'s `mxc::component::tests::verifies_the_real_candidate_without_launching_it`
  needs the exact MXC release ZIP (`NXA_MXC_COMPONENT_ZIP`). Use the
  [Windows MXC release verification job](../packaging/windows/README.md) once
  the asset is published. Synthetic archive-verification tests still run in
  the shared suite.

The unfiltered command above includes all four and requires their fixtures.
The **Windows native tests (x64)** job runs default native regressions
separately. Run ignored Windows acceptance probes only with their documented
fixtures and host requirements.

Routine local
validation does not enable `low-value-tests` or run ignored checks. Compile the
optional target when changing the test-only keymap or doing a complete review.

## macOS launcher smoke test

On a test macOS account with the previous nxa Keychain item still
present, launch the rebuilt app. It should open the built-in window and sign in
without a Keychain prompt. From the menu bar, choose **Restart Service** and
verify that the built-in window can still load saved sessions without signing
in again. Then quit and relaunch the app; verify that the window signs in
without a Keychain prompt and that saved sessions are still available. Close
the window, then choose **Open nxa** and verify it reuses the same
workspace. Verify the sidebar background extends under the system window
buttons and that the right-hand header aligns with those buttons. Verify
that the green button enters and exits native full screen. In full screen,
move the pointer to the top edge and verify the system chrome does not cover
the workspace. In windowed mode, drag next to the window buttons and from
the session title text and the gap beside it. Check that the
sidebar toggle, Settings, and New session button remain clickable. Drag the
workspace down to its 480 × 420 point minimum and relaunch. Verify that the
window stays at or above that size and the composer toolbar remains on one
line. Repeat with the sidebar closed and a non-default interface size. Check file
selection and confirmation dialogs in the built-in window. Open the model
menu and a usage breakdown to verify the WebKit popover path. Try **Open in
Default Browser** and verify it signs in without adding a title-bar inset
to the Web layout. With a project on an external drive, verify the built-in
window explains the startup delay until access is allowed.

With the desktop window focused, verify Command-comma opens Settings and
Command-A/X/C/V/Z and Shift-Command-Z work in the composer. Check
Control-Command-F, Command-M, Command-W and Command-Q. Closing the window
should leave the service and status-bar menu running; **Open nxa** should
restore the application menus when reopening the window.

With a local mock provider and an isolated session store, select a small UTF-8
file with **+** and paste another with Command-V if WebKit exposes it as a
clipboard file. If a Finder copy exposes no file, use the picker; plain text
paste must still work. Check that removing a file does not upload it. Confirm
that Send, Queue, and steering deliver the file text only when the prompt is
delivered, that a queued file appears in the follow-up rather than the active
request, and that saved history retains the accepted text. Try a non-UTF-8
file and confirm the error leaves the draft editable. Synthetic browser paste
events exercise the Web handler but do not verify Finder's native clipboard
behavior.

In the packaged macOS app, copy a small area with Control-Shift-Command-4
and paste it into the composer with Command-V. Check that a thumbnail appears.
In Finder, copy a small UTF-8 file and paste it into the composer; check that
it appears by name and that the file path was not inserted as text. Then use
**+** to select a PNG or JPEG under 10 MiB in the system file picker. Confirm
that cancelling the picker leaves the draft unchanged, and that Send delivers
the selected image as native image content to the local mock.
Repeat with a PNG over 10 MiB: the mock should receive a smaller JPEG, and
the original file should remain unchanged. Verify a later turn does not resend
image bytes if the uploaded attachment was over 192 KiB.
Select several images and text files at once. Remove one image from the draft
and check that the remaining images reach the mock as ordered native parts in
one user message, with the text files included as reference text.

With a container execution mode configured and Docker available, open a
project in the launcher and verify the service starts in that mode instead of
local execution. Then make the container unavailable, for example by stopping
Docker, and verify the app reports a stopped service that points at the log
rather than silently starting local tools. In Settings → Execution, switch
from Local to Container and back, using pinned image IDs. Verify that the
same project and saved conversation can continue after both restarts.
With the disposable Docker fixture variables set, run
`cargo test -p nxa-server --features container --lib -- docker_project_session_round_trip --ignored --test-threads=1`
to exercise the server-side round trip separately.

For image recovery, have the local mock reject an image request with HTTP 400.
**Edit without image** should restore the original text without submitting it.
An existing unsent draft must not be overwritten. After restarting the server
and restoring that session, confirm the transcript still records the attachment
while the next model request does not include the unacknowledged image.

## Measuring slowness

Separate compilation, test discovery, and test execution. A nextest test summary
does not include build/discovery time. Use `cargo test --no-run --timings` to
inspect Cargo's report under `target/cargo-timings/`, and time `cargo nextest list`
separately. Compare the same package selection and cache state; do not label a
warm-cache number as a clean-build speedup. Do not delete the target cache merely
to measure a normal incremental workflow.

### macOS first-launch delay

If Cargo reports a completed build but nextest pauses before listing/running
tests, check [nextest's macOS notes](https://nexte.st/docs/installation/macos/).
XProtect/Gatekeeper can inspect freshly linked executables, so the same command
may be fast on its second invocation. This workspace reproduced long discovery
pauses after relinking; system logs confirmed XProtect and TCC Developer Tools
waits before the test entry point started. Reducing executable count helps
reduce the work; Cargo profile settings alone cannot eliminate an OS-level delay.

On macOS this workspace confirmed a related TCC attribution trap with coding
agents. A long-lived PTY helper launched earlier from VS Code was reparented
to `launchd`, but macOS still attributed its children to `com.microsoft.VSCode`.
Each newly linked test executable waited tens of seconds for XProtect and TCC
Developer Tools checks while stuck in `_dyld_start`; a warm invocation took
0.01 seconds, and the same test later took 0.30 seconds from a fresh session
started directly in Ghostty. Continuing an old session can keep reusing the old helper even after opening
the intended terminal. Start the agent session from that terminal and verify
the tool process ancestry and `tccd` attribution before trusting timing
measurements.

The documented **operator opt-in**, not a repository setting, is to enable
Developer Tools for the application actually launching Cargo (terminal, IDE, or
agent host). On systems where the pane is absent, the official instructions use
`sudo spctl developer-mode enable-terminal`, then System Settings → Privacy &
Security → Developer Tools, followed by restarting that application. This exempts
its child processes from some XProtect/Gatekeeper checks: understand that security
tradeoff first. Do not disable Gatekeeper globally, remove quarantine attributes,
or silently grant this permission from automation. No system security setting is
changed by this repository's test configuration.
