# Task 26J.5B — external matrix preparation

**Status:** unsigned development preparation on macOS arm64. The subsequent
[signed candidate check](26j-candidate.md) pinned both variant payload digests
and reran the 25-scenario matrix against them; its Full DMG strict gate failed.
The later default-package candidate passed the gate and is accepted with the
pinned-digest rerun and final security/permissions review in
[26j-default-candidate.md](26j-default-candidate.md). This preparation
document itself is not acceptance or a 26K row result; `26K`–`26M` and `0.7.0`
remain open.

The independent reference host and its driver now exercise the matrix rows
through existing public peer, HTTP, plugin, provider and stdio surfaces. Each
check uses disposable projects/stores, loopback-only services, deterministic
fixtures and separate role executables. No package manager, production
registry, live provider credential or network service is used.

## Development artifacts and commands

Built sequentially on macOS arm64, 2027-01-01:

```sh
cargo build --locked --offline -p nxa-cli --features container,session-tasks-internal
cargo build --locked --offline -p nxa-cli --no-default-features \
  --features container,session-tasks-internal --target-dir target/core-minimal
```

| Debug variant | Features | SHA-256 | Bytes |
| --- | --- | --- | ---: |
| Full | `tui,web,app,container,session-tasks-internal` | `d631cfe9cc9fcbc1828300f6f99be69b21a0392e20778def9f594bc283a4bac1` | 44,761,752 |
| Core/Server-minimal | `container,session-tasks-internal` | `2b06c89506aea2366eeafea017b1b6611d7405e096e3d4be08121f7e23c6c25f` | 35,975,656 |

Checks run:

```sh
python3 -B -m unittest discover -s extensions/reference-host/tests -p 'test_*.py' -q
/usr/bin/python3 -B -m unittest discover -s extensions/reference-host/tests -p 'test_*.py' -q

python3 -B extensions/reference-host/host.py target/debug/nxa
python3 -B extensions/reference-host/host.py target/debug/nxa --failures --transfer
/usr/bin/python3 -B extensions/reference-host/host.py target/debug/nxa --failures --transfer

python3 -B extensions/reference-host/variants.py \
  --minimal target/core-minimal/debug/nxa --full target/debug/nxa
```

`host.py` default coverage is 19 scenarios; `--failures --transfer` adds the
five fail-closed approval/revocation cases and the local Development transfer
case (25 total). The driver verifies an optional `--digest` before every launch.
`variants.py` records each build's digest and byte count, checks that the
minimal and Full payload digests differ, and exercises the CLI, headless,
loopback API, explicit disabled surfaces and Full embedded Web UI.

## Row coverage (development preparation only)

| 26K external proof | Scenario / fixture | Observed in the development check |
| --- | --- | --- |
| Memory and RAG | `memory-rag` (`memory-rag.json`) | Separate provider, tools, approval and composition processes. Scoped context reads/contributes memory, reference, document, trusted instructions and a local Skill into the provider request. The provider assertions require the durable/contributed/instruction markers and the first three 16 KiB items, forbid the fourth over-budget marker and, on turn 2, forbid the expired 100 ms marker. The approval and composition callback bodies forbid every context/instruction marker via `forbid_body`; the approval trace records exactly one allow callback for the tool call. A 100 ms memory entry is injected on turn 1, expires while the provider holds 64 pending polls and is absent on turn 2 after a second empty read; durable, contributed and instruction entries persist. Four 16 KiB items plus existing entries exceed the 64 KiB store budget: the fourth is skipped while the later smaller item is admitted and injected. Context contribution and Skill load once per run; review replaces none of the effect. See [composition](26j-composition.md) for unit-level revision/budget rejection cases. |
| Goal and Supervisor | `supervisor` (`supervisor.json`) | A controller peer creates one session and submits three runs sequentially. Runs 1 and 2 complete; a separate authenticated operator HTTP client attaches SSE to all three runs (runs 1, 2 and 3) alongside the controller's independent projection. After SSE response headers arrive, the watcher re-reads the controller trace fresh and verifies no controller terminal result exists yet; for the slow run it also verifies no explicit `cancel_requested` marker or `cancel` call precedes attachment. The same operator observes run 3 terminal cancellation. The controller reads the cancel receipt and validates snapshot `run`/`lifecycle`/`outcome` fields for completed and cancelled runs. Provider opens/closes each stream once in order and `cancel`/receipt/snapshot calls return 200. |
| Auto Review | `auto-review` (`review-suggest.json`, `review-deny.json`) | A dedicated composition peer receives `review.result.v1` before completion. The closed `turn`/`task` review request shape rejects extra or nested fields; `forbid_body` excludes the loopback provider's result and user prompt markers from callback bodies. `suggest` returns a bounded validation suggestion and the run completes; `deny` reaches terminal `refused` without a second provider request. No content, prompt or credential is forwarded through the review channel. |
| External approval decision | Existing `approval-allow-deny`, `approval-timeout`, `approval-malformed`, `approval-disconnect`, `approval-revoked` | Deterministic authorized peer allows one pending call and denies another before execution; timeout/malformed/disconnect/revocation deny without a human prompt; revocation denies pending, existing-session and new-session calls. See [approval evidence](26j-approval.md). |
| External agent profile | `external-profile` (`profile-external.json`, `profile-delegate.json`) | Under strict and development, `profile.constraints.v1` selects the pinned model `m`, narrows advertised/enabled tools to `host_read`, contributes review instructions and a user Skill, and denies direct `host_write`/`host_exec` and `delegate_start` without an approval prompt. The provider's turn-2 request must contain the actual `seed-content` tool result plus exactly three `assistant_denied_call` records naming the denied tools; files/exec markers are untouched. A configured-provider strict/development subcase confirms `delegate=false` excludes `delegate_start` and no child model request starts. The same configured provider/composition fixture that succeeds under strict/development is then launched under Unrestricted and its scoped session creation is refused at admission (the extension route reports its generic 400) with no provider callback; no fallback to an unconstrained or native profile occurs. |
| Built-in profile parity | `built-in-parity` (loopback scripted provider) | Without any peer host, one session switches Normal → ReadOnly → Normal between runs under strict, development and unrestricted. Normal writes succeed (with exact operator approval only in strict); ReadOnly denies direct write and exec with no approval prompt and no file/marker; the second Normal write succeeds. ReadOnly delegated work also runs a child; the child receives no mutation/process tools, its two denied tool results arrive as `unknown tool` in the next provider request, and no workspace change occurs. This complements the external profile denials above. |
| Rewind and Checkpoint | Existing `runtime`, `tracked-allow`, `tracked-deny`, `tracked-bad-ack` | Indexed history rewind forks once, rejects stale heads and replays the draft while preserving the source page. Tracked external backend plans, captures, compare-applies, rejects injected conflict, restores once and rejects stale/repeated restore; denied/bad-ack paths never apply. See [rewind/checkpoint evidence](26j-tasks.md). |
| Multi-agent and background transfer | `multi-agent` (loopback scripted provider + `base-config`), existing `transfer` | A parent with configured `max_tool_calls_per_run=2` starts two bounded children; a third attempt reaches `limit-reached`/`ResourceLimit` with no third child request. This verifies the shared per-run parent tool-call bound, not an independent child-concurrency quota. Existing transfer scenario shows one foreground `host_exec` transfer/replay without restart, operator stop, one launch line, terminal completion and process absence via signal-zero PID probe. |
| Dynamic tool and existing Plugin v2 | `dynamic-tool` (`tools-revoked.json`), `plugin-v2` (loopback scripted provider) | Dynamic tool call succeeds through policy/approval; after operator revocation of its binding the next pending call is denied `NotStarted`/`HostObserved` and the tool process receives no stale callback. Plugin v2 imports disabled, enables, invokes through strict approval (`/bin/cat` JSON-stdin) and returns the echoed result; disabling while approval is pending prevents dispatch; removal leaves old and new sessions denying the tool without a prompt, and new sessions stop advertising it. An old session may retain the revoked registration record, but dispatch is denied; old-session advertisement is not asserted absent. |
| Custom provider and remote execution | Existing `tools`, `tracked-*` plus `provider-execution` (`provider-fail.json`, `provider-cancel.json`, `remote-cancel.json`) | External provider streams incrementally under separate provider authority. Cancellation waits until an actual pending `pull` callback is recorded before cancelling. A provider-reported `failed` terminal fails the run and cleanup closes every attempted stream once (this establishes cleanup, not a retry-count policy); cancelling a pending provider poll closes once with no further open; cancelling a pending external backend pull closes once and starts no second provider turn. Separate provider/approval/tool or backend principals and installations are used. No native fallback occurs. |
| Independent client | `independent-client` (loopback scripted provider) | A standard-library HTTP/SSE client starts against a loopback server, checks `/health` and authenticated session listing, creates a session, inspects a pending approval snapshot, approves as operator, steers a second run and replays the identical steering submission (same `202 steering` reply, single `user-steered` event), and cancels a third run during approval. Approved write occurs once; steer event and provider input match; cancelled run starts no tool and writes no file. No integrated TUI/Web/desktop UI is used. |
| Feature variants | `variants.py` against minimal and Full debug builds | Minimal serves CLI help/version/sessions help, explicit `nxa tui: unavailable in this build`, clean headless peer handshake, `/health`, authenticated `/sessions`, and explicit web-unavailable 503 with startup message. Full serves TUI help, headless handshake, API and embedded HTML at `/` with the embedded web startup report. Cargo feature manifest check confirms `app = ["web"]`. Digests and byte counts are recorded separately and differ. These are unsigned debug artifacts; the macOS desktop AppKit launcher is not probed by the multicall debug binary and release variants remain for 26J.5C/26L. |
| Optional bundled host | Existing `bundled-host`, `no-peer` and `launcher.py` | Explicit canonical trusted-bundle discovery/on-demand staging only; workspace/`PATH` decoys and an unselected workspace bundle are ignored; empty bundle starts Core independently without `--peer-runtime`, peer bindings or traces and completes a loopback model run. See [reference host evidence](26j-reference-host.md). |

## Limits and remaining work (pre-candidate preparation)

- This B preparation slice used an unsigned debug multicall. The subsequent
  [J.5C signed candidate](26j-candidate.md) rebuilt both signed payloads,
  pinned their digests and reran the 25-scenario matrix; its Full DMG strict
  size gate failed.
- The J.2 Full DMG gate failed at `1,476,890 B` vs `1,474,560 B`; the J.5C
  signed Full measurement is `1,630,638 B` vs `1,474,560 B` (at least 156,079 B
  must be saved). At J.5C, size optimization remained deferred.
- Linux, Windows, mounted DMG/FAT images, release feature variants and desktop
  launcher probes remain for 26K/26L; the J.5C matrix ran on local macOS signed
  payloads only.
- The Memory/RAG fixture exercises scoped context retrieval/injection/budget
  and expiry through the reference host; it is not a production vector index,
  embedding service or durable memory store. Its expiry check relies on local
  pending-poll timing (100 ms item inside 64 pending polls); it is a deterministic
  loopback fixture, not a scheduler-timing guarantee.
- Supervisor observation relies on local pending-poll windows and a 1 s
  cancellation window while checking a fresh trace after SSE headers and an
  explicit `cancel_requested` marker; it is not a real-time scheduling
  guarantee.
- The multi-agent bound check intentionally ends at the configured tool-call
  limit (`limit-reached`) rather than completing a third child; transfer
  reaping covers the foreground-to-background process path separately. The PID
  liveness probe uses signal zero on a disposable positive PID and can in
  theory be confused by rapid PID reuse.
- The reference backend simulates tracked state in its process; no persistence
  across restart is claimed.
- No 26K row or 26J.5 acceptance is claimed here.
