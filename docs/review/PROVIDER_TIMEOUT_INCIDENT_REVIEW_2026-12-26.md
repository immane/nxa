# Provider Timeout Incident Review: 600-second call deadline

**Date:** 2026-12-26

**Code baseline:** nxa source at `1532c94` (branch `task23-unified-engine`).
The incident occurred on the Raspberry Pi TUI build dated 2026-12-25. That build
prints the earlier `ModelResponseDiscarded` wording (without "after a provider
stream or protocol failure", added in `5deb1ff5`); the timeout mechanics
described below are unchanged in the current tree.

**Scope:** Incident record, root-cause analysis, cross-harness comparison, and
follow-up recommendations only. No product code, configuration, or test-device
state was changed while preparing this review.

## 1. Incident

A long-running task session on a Raspberry Pi Zero W ended with a provider
timeout:

```text
system
  model response t69058ff6f03c31e9-1-31 was discarded as incomplete; its partial text and proposed actions were not accepted

system
  run r69058ff6f03c31e9-1 finished: Failed (source history saved) error=Timeout provider response timed out
```

- **Device:** Raspberry Pi Zero W, ARMv6, 432 MB RAM, deployed nxa TUI process
  (PID 13565, started 12:50 CST).
- **Session:** `sess-tui-34fd-18f4b482dc8e07d9-0` (project `world-box`),
  event log
  `~/.local/state/nxa/sessions/sessions/736573732d7475692d333466642d313866346234383264633865303764392d30/events.jsonl`.
- **Provider route:** `opencode-go` (`chat_completions`,
  `https://opencode.ai/inference/go/openai/v1`), model
  `deepseek-v4-1-flash`, 1,000,000-token discovered window,
  `request_max_output_tokens=65536` (planning reserve 65,536).
- **Failed run:** `r69058ff6f03c31e9-1`; failed turn
  `t69058ff6f03c31e9-1-31` (zero-based turn 31; run log reports `turns=31`,
  `calls=54`).
- **Persistence:** `source_persistence=Saved`; `data_dropped=false`.
  "source history saved" covers only accepted source history, not a saved
  terminal outcome (see `QUICKSTART.md`, logs section).

## 2. Timeline and evidence (CST, UTC+8)

From `~/.local/state/nxa/logs/tui-runtime.log` and the session `events.jsonl`:

| Time (CST) | Event |
| --- | --- |
| 12:50:29 | Session created; run `r69058ff6f03c31e9-1` starts (derived from `elapsed_ms=1774983` and finish time). |
| 13:09:02 | Turn `t...-1-30` dispatched. |
| 13:10:03 | Turn `t...-1-30` completes: provider usage `input_tokens=127287`, `cache_read_input_tokens=109824`, `output_tokens=14106`. Its tool calls wrote `src/sim_core.cpp` (44,508 bytes) and `src/sim_econ.cpp` (26,338 bytes). |
| 13:10:04 | Turn `t...-1-31` dispatched: `raw_estimated_input_tokens=159431`, `estimated_input_tokens=175056`, window 1,000,000, `request_max_output_tokens=65536`. Payload bytes: reasoning 282,825, arguments 130,591, tool_results 37,872. |
| 13:20:04 | Exactly 600 s later: provider usage telemetry records `input_tokens=unknown output_tokens=unknown cache_read_input_tokens=unknown`; run finishes `outcome=Failed error_category=Some(Timeout) source_persistence=Saved adapter=unknown-adapter turns=31 calls=54 elapsed_ms=1774983 output_limit_recovery_used=false data_dropped=false terminal_delivery=Sent`. |
| 13:22:25 | New run `r69058ff6f03c31e9-2` starts from durable history after a user `user_text` input `继续` (`events.jsonl` sequence 110). |
| 13:24:17 | Run 2 turn 0 completes: `input_tokens=141411`, `cache_read_input_tokens=141312`, `output_tokens=25222` (112 s). Turns 1–4 complete in 9–48 s each. |
| 13:26–19:37 | Run 2 continues without another timeout and completes at 19:37:45: `run finished ... outcome=Completed error_category=None ... turns=201 calls=377 elapsed_ms=22520469` (6h15m20s). It recorded 11 pre-compaction prunings (all `summary call skipped`) and 7 recovered `Protocol` retries. Final service: `0.0.0.0:8080`, `/health` `{"ok":true}`. See the [Pi Zero W live coding session](../measurements.md#raspberry-pi-zero-w-live-coding-session-2026-12-26) and [evidence](../tasks/evidence/pi-zero-w-live-session-2026-12-26.json). |

Key log lines:

```text
timestamp_unix_s=1798261804 nxa-runtime: context budget run=r69058ff6f03c31e9-1 turn=t69058ff6f03c31e9-1-31 stage=dispatch purpose=Task window_tokens=Some(1000000) ... raw_estimated_input_tokens=159431 estimated_input_tokens=175056 ...
timestamp_unix_s=1798262404 nxa-runtime: provider usage telemetry run=r69058ff6f03c31e9-1 turn=t69058ff6f03c31e9-1-31 purpose=Task input_tokens=unknown output_tokens=unknown cache_read_input_tokens=unknown ...
timestamp_unix_s=1798262404 nxa-runtime: run finished run=r69058ff6f03c31e9-1 outcome=Failed error_category=Some(Timeout) source_persistence=Saved adapter=unknown-adapter turns=31 calls=54 elapsed_ms=1774983 output_limit_recovery_used=false data_dropped=false terminal_delivery=Sent
timestamp_unix_s=1798285065 nxa-runtime: run finished run=r69058ff6f03c31e9-2 outcome=Completed error_category=None source_persistence=Saved adapter=unknown-adapter turns=201 calls=377 elapsed_ms=22520469 output_limit_recovery_used=false data_dropped=false terminal_delivery=Sent
```

The accepted `events.jsonl` history ends with the tool result for
`c69058ff6f03c31e9-1-53` (`wrote 26338 bytes`) and the subsequent `user_text`
`继续` for run 2. No tool intent or outcome from turn 31 exists, consistent
with the notice that proposed actions were not accepted.

**Uncertainty:** streaming fragments are neither logged nor persisted, and
usage shows `unknown` only because no terminal usage chunk was received. The
logs therefore cannot distinguish "the provider was streaming a very long
response and was cut at 600 s" from "the connection/provider was silent for
600 s". Both map to the same deadline timeout.

## 3. Root cause in the current implementation

The failure is the direct result of the current per-call deadline design:

1. `fallback_call_timeout_seconds` defaults to **600** s
   (`crates/nxa-config/src/settings.rs:164-173`; valid range 1–86,400; documented
   in `QUICKSTART.md` as "also the hard per-call cap when the run deadline is
   farther out"). The Pi configuration did not override it.
2. `call_deadline` caps every provider invocation, including all adapter
   retries, at `now + fallback_call_timeout_seconds`
   (`crates/nxa-openai/src/provider.rs:1458-1466`).
3. Once that deadline passes, `check_live` returns
   `provider_error(ErrorCategory::Timeout, "provider response timed out")`
   (`crates/nxa-openai/src/provider.rs:2553-2567`).
4. `provider_error` assigns `RetryGuidance::DoNotRetry`
   (`crates/nxa-openai/src/provider.rs:88-90`). The retry driver
   `retry_exchange` only retries retryable terminal failures while
   `retry_fits(deadline, delay)` holds, and a 600 s attempt has already
   consumed the entire call budget (`provider.rs:1240-1335`, `1475`).
5. The runtime's fresh-turn access recovery requires
   `provider_access_failure(error)`, which excludes `DoNotRetry`
   (`crates/nxa-runtime/src/runtime.rs:635-644`, `659-672`). Recovery is skipped,
   the runtime emits `ModelResponseDiscarded` (`runtime.rs:4309`), and the run
   terminates `Failed(Timeout)`.
6. The TUI renders the notice text in `crates/nxa-tui/src/state.rs:1397-1426`
   and the `source history saved` status at `crates/nxa-tui/src/state.rs:1687`.
   `ModelRequestRetrying` rendering exists (`state.rs:1428-1439`) but no retry
   was scheduled here.

The same 600 s cap also applies to retries of one call, so a slow or stalled
attempt gets no second chance once it consumes the budget. Raising
`defaults.provider.fallback_call_timeout_seconds` would only move the wall; it
does not change the "total generation deadline + DoNotRetry" model.

## 4. Local-device checks

Read-only checks on the Pi immediately after the failure ruled out obvious
local causes:

- **Process:** the TUI process remained alive continuously from 12:50 through
  the failure and the subsequent run; no restart or crash.
- **Resources:** 432 MB RAM total, ~245 MB available, 33 MB swap free;
  filesystem 15 GB with 7.6 GB available (45% used); no OOM or thermal entries
  in `/var/log/syslog` during 13:09–13:20.
- **Network:** no `wlan0` disconnect/reassociation entries in syslog during
  13:09–13:20 (only routine cron/rngd and IPv6 Router Advertisement lines).
  At inspection time from the Pi, `https://opencode.ai/...` returned HTTP 200
  with ~2.4 s total (TLS 1.55 s) and `ping opencode.ai` averaged ~211 ms.
- **Recovery:** the next run (`r...-2`) used the same provider, credentials,
  route and ~141k-token context and completed multiple turns quickly with high
  cache reuse, including a 25,222-token output turn in 112 s.

These checks were taken after the fact and cannot exclude a transient Wi-Fi or
provider stall during 13:10–13:20. They do exclude a persistent local
environment, credential, or store failure.

## 5. Assessment

- **Classification:** provider call exceeded the 600 s total per-call deadline
  before producing a complete accepted response. The most plausible proximate
  cause is the size/time of that generation (turn 30 alone produced 14,106
  output tokens and wrote 44.5 KB + 26.3 KB source files; the turn-31 request
  carried ~127k–175k input tokens and ~283 KB of accumulated reasoning bytes),
  or a transient provider/connection stall. It was not a Pi crash, disk/RAM
  exhaustion, credential failure, or store corruption.
- **Behavior is by design in the current baseline**, but it differs from
  mainstream coding harnesses in two load-bearing ways:
  1. it uses one **total** 600 s deadline (including retries) instead of
     idle/per-phase deadlines that reset as data arrives; and
  2. deadline expiry is **not retryable** (`DoNotRetry`), so the runtime's
     fresh-turn recovery never runs.
- **Data integrity:** accepted history is consistent and complete through the
  last completed tool call; the discarded response contributed no message and
  no tool action; the session legitimately resumed with `继续`.
- **Operational impact:** one manual `继续` was required after ~29.6 minutes of
  work (31 completed turns, 54 tool calls), followed by a 2m21s gap. Run 2 then
  completed all 201 turns and delivered the game service in 6h15m20s without
  another timeout; total session wall time was 6h47m16s. The single failure
  therefore cost one manual resume plus the stalled 600 s call, not the work
  itself. The same failure will recur on any similarly long single response
  until either the timeout policy changes or the configured timeout is raised.

## 6. Cross-harness comparison

Surveyed on 2026-12-26: Codex CLI 0.148.0 (`openai/codex` `main`), OpenCode
2.5.1 (`anomalyco/opencode` `dev`), DeepSeek Harness `@deepseek-ai/dsh`
0.1.1-rc.2 (installed package, repo `deepseek-ai/deepseek-harness`), and Claude
Code 2.1.358 (official docs; closed source).

| Harness | Timeout model and defaults | Timeout retry policy | Partial-output handling |
| --- | --- | --- | --- |
| **Codex CLI** | Per-read idle timeout `stream_idle_timeout_ms` default **300 s**; every SSE/WS read is wrapped in `timeout(idle, stream.next())` ([sse.rs](https://github.com/openai/codex/blob/main/codex-rs/codex-client/src/sse.rs), [model-provider-info](https://github.com/openai/codex/blob/main/codex-rs/model-provider-info/src/lib.rs)). | Stream retries `stream_max_retries` default **5** ("Reconnecting... n/m"); request retries default **4** (base 200 ms exponential ±10% jitter; 5xx + transport/timeout; Retry-After); WS falls back to HTTP; `RateLimit`/`ServerOverloaded` use server-directed delay ([responses_retry.rs](https://github.com/openai/codex/blob/main/codex-rs/core/src/responses_retry.rs), [retry.rs](https://github.com/openai/codex/blob/main/codex-rs/codex-client/src/retry.rs)). Stream/Timeout errors are `Backoff`; `ResponseIncomplete` is `Never` ([error.rs](https://github.com/openai/codex/blob/main/codex-rs/protocol/src/error.rs)). | Default `responses.process_mode=streaming`: completed items enter history as they finish; retry replays accepted history (lineage marked unknown when output was seen). Optional `after_complete_response` buffers until `Completed`. `response.incomplete` partial items are trace-only, never dispatched as tools. |
| **Claude Code** | Four independent timers: first-byte deadline (180 s direct API / 300 s gateway + 1 s per 32 KB body), event-level watchdog (300 s), byte-level watchdog (180 s direct / 300 s others), body idle (5 min for non-direct providers). `API_TIMEOUT_MS` default 600,000 only bounds waiting for response headers, not an already-streaming response; `CLAUDE_STREAM_IDLE_TIMEOUT_MS` min 5 min, byte watchdog capped at 30 min; `CLAUDE_BYTE_STREAM_IDLE_TIMEOUT_MS` 10 s–30 min ([network-config](https://code.claude.com/docs/en/network-config.md#streaming-idle-watchdogs), [env-vars](https://code.claude.com/docs/en/env-vars)). | `CLAUDE_CODE_MAX_RETRIES` default **10** (cap 15; `CLAUDE_CODE_RETRY_WATCHDOG=1` raises default to 300 / removes cap for 429/529); exponential backoff with jitter; 529 base delay 500 ms, cap 32,000 ms (configurable); first-byte retry waits `API_TIMEOUT_MS`−1 s (~10 min); non-streaming fallback if a stream fails before visible output ([errors](https://code.claude.com/docs/en/errors.md#automatic-retries)). | Retries only before any visible text/tool block exists (or while only thinking). Once a block completed or text/tool started, it does **not** re-send (avoid duplicate tool calls): keeps completed output, runs completed tools, shows "The response above may be incomplete"; interactive user types `continue`, non-interactive/subagents auto-continue a bounded number of times. |
| **OpenCode 2.5.1** | Per-phase `TimeoutConfig`: headers default **300 s** (600 s for deepseek/gemini families), chunk default **900 s** (comment notes DeepSeek asked for ≥15 min because reasoning can be silent for minutes), total default **unbounded**; provider `settings.timeout/headerTimeout/chunkTimeout` override ([provider.ts](https://github.com/anomalyco/opencode/blob/dev/packages/core/src/provider.ts), [options.rs](https://github.com/anomalyco/opencode/blob/dev/packages/ai-rs/crates/opencode-ai/src/schema/options.rs), [transport](https://github.com/anomalyco/opencode/blob/dev/packages/ai-rs/crates/opencode-ai/src/transport/mod.rs)). | General schedule: exponential 2 s→10 s cap, jitter, ~10 attempts; **Timeout failures capped at 3 retries**; unreachable network codes get a separate 2 s→30 s schedule for up to 1 h; certificate failures never retried; Retry-After treated as minimum delay and clamped at 15 min; session-level `RetryScheduled` events drive TUI countdown ([model-retry.ts](https://github.com/anomalyco/opencode/blob/dev/packages/core/src/model-retry.ts), [retry.ts](https://github.com/anomalyco/opencode/blob/dev/packages/core/src/session/runner/retry.ts)). | Before visible output, retry reuses the same assistant message. After output started, retries only read-interrupted streams (`incomplete-stream` or read-phase Network/Timeout) with a fresh assistant message ID; `length` finish triggers explicit continuation prompts up to 2 times; empty response likewise ([step.ts](https://github.com/anomalyco/opencode/blob/dev/packages/core/src/session/runner/step.ts), [llm.ts](https://github.com/anomalyco/opencode/blob/dev/packages/core/src/session/runner/llm.ts)). |
| **DeepSeek Harness 0.1.1-rc.2** | `streamIdleTimeoutMs` default **300,000 ms**, enforced by `dsh-timeout`'s `idleWatchdog`: armed only while a provider read is outstanding, rearmed by data/activity pulses, explicitly "not a total deadline" (`dsh-timeout` README/`lib/index.js`; `dsh-llm-deepseek` sets `DEFAULT_STREAM_IDLE_TIMEOUT_MS = 300000`). | Per-provider `retryPolicy`: Normal default `maxRetries=5`, retryable codes `EMPTY_RESPONSE, RATE_LIMIT, SERVER, TIMEOUT, TRANSPORT`, backoff 500 ms→10 s with 10% jitter; `Retry-After` overrides backoff when ≤ maxDelay; `mode: always` unbounded for unattended runs (`dsh-llm` `RetryPolicySchema`, `dsh-llm-retry`). Retries run at the agent loop's closed-step boundary as a fresh numbered turn; durable `llm/retry` and `llm/retry-started` events are appended. | Failed partial output is discarded and never enters durable/model-visible history; adapters make one attempt per `stream()` (SDK retries forced to zero for pi-ai), so each retry reconstructs the request from accepted history and cannot replay partial tool calls. |
| **nxa (current)** | One total per-call deadline `fallback_call_timeout_seconds` default **600 s**, including adapter retries (`provider.rs:1458-1466`). No separate header/idle phase. | Adapter retries only while remaining budget fits; deadline expiry returns `Timeout` with `DoNotRetry` (`provider.rs:88-90`, `2553-2567`); runtime fresh-turn recovery excludes `DoNotRetry` (`runtime.rs:635-644`). | Incomplete/failed response discarded and never committed; accepted history persisted; no automatic fresh-turn retry after deadline timeout. |

**Common pattern across the other four:**

1. **Idle/per-phase timeouts, not a total generation cap.** They let a response
   run longer than the nominal timeout as long as chunks/events keep arriving
   (Codex/DSH 5 min per read; OpenCode 15 min per chunk and unbounded default
   total; Claude Code 3–5 min idle watchdogs plus a header-only
   `API_TIMEOUT_MS`). DeepSeek models are explicitly called out as needing
   generous chunk/idle windows because reasoning can pause silently.
2. **Timeouts are retryable at clean history boundaries** with bounded budgets,
   exponential backoff + jitter, and Retry-After handling. DSH's design (single
   attempt per adapter call, fresh turn replay from accepted history, failed
   partial never visible) is the closest match to nxa's persistence model.
3. **Partial-output policy is explicit and side-effect-aware**: discard and
   retry (DSH; OpenCode before output), keep completed content and notify/pause
   (Claude Code after visible output), or keep completed items with an optional
   all-or-nothing buffering mode (Codex). Every design avoids blindly replaying
   tool calls that might already have executed.
4. **Retry state is observable**: Codex `Reconnecting... n/m`, OpenCode
   `RetryScheduled` countdown/attempt, DSH durable `llm/retry` events, Claude
   Code `retrying in Ns · attempt x/y`.

Under the other four policies, the Pi incident (a ~130k–175k-token context
generation cut at exactly 600 s) would not have failed at 600 s solely for
elapsed wall time: Codex and DSH would abort only after a 5-minute silent read
and then retry; OpenCode allows a 15-minute inter-chunk gap and up to 3 timeout
retries with no default total cap; Claude Code's `API_TIMEOUT_MS` does not limit
an already-started stream and it would either retry (if nothing visible was
accepted) or keep the completed output and prompt to continue.

## 7. Recommendations (follow-up, not implemented)

| ID | Priority | Recommendation | Rationale / validation |
| --- | --- | --- | --- |
| PT1 | P1 | Split the single per-call deadline into phases: response-headers/first-byte deadline and stream idle/chunk deadline reset by provider activity (including keepalive/SSE comments if applicable), plus an optional total cap. Alternatively, at minimum make the 600 s cap idle/activity-aware rather than a hard wall-clock total. | Matches Codex/DSH/OpenCode/Claude Code behavior and removes false kills of long reasoning or large file-writing generations. Validate with a test server that streams slowly/continuously past 600 s and one that goes silent. |
| PT2 | P1 | Make idle/deadline `Timeout` eligible for bounded fresh-turn recovery when no partial output was accepted (keep `DoNotRetry` only for exhausted run budgets or non-recoverable categories). Add bounded retries with jitter and Retry-After handling, replaying from accepted durable history with all unfinished output/proposed tools discarded. | Currently one stalled attempt consumes the full budget and yields zero retries. DSH Normal uses 5 retries; OpenCode caps timeout retries at 3; Codex uses 5 stream retries. Ensure no duplicate tool execution and that `ModelRequestRetrying` status is emitted. |
| PT3 | P2 | Add durable retry/attempt observability (attempt/max, reason, delay, timeout phase) to runtime logs and session events, and surface countdown/retry status in TUI/Web. | `ModelRequestRetrying` already exists in TUI state (`state.rs:1428-1439`) but no retry path fires for deadline expiry, and no durable record explains a retry history after log rotation. |
| PT4 | P2 | Document the partial-output policy explicitly: keep current discard-on-incomplete (safe, DSH-like) or consider Claude-Code-style "keep completed output + incomplete notice / prompt to continue." Do not auto-replay any proposed tool call from an unaccepted response. | Prevents accidental duplicate side effects while giving users a clear recovery path beyond manually typing `继续`. |
| PT5 | P3 | Interim mitigation for constrained devices: raising `defaults.provider.fallback_call_timeout_seconds` (e.g. to 900–1800) avoids the exact 600 s cliff but does not fix the underlying model; record it only as an operational stopgap. | Configurable in `~/.config/nxa/config.json`; range 1–86,400 (`settings.rs:184`). |

## 8. Sources and validation

- **Local incident data:** read-only SSH inspection of
  `/home/pi/.local/state/nxa/logs/tui-runtime.log` and the session
  `events.jsonl`; process list, `free -m`, `df -h`, `/var/log/syslog` window
  13:09–13:20, `ping`/`curl` to `opencode.ai`. No files or settings on the Pi
  were modified. Final run 2 outcome, token/cache totals, timing gaps, memory
  and deployed-service state are recorded in the
  [Pi Zero W live coding session](../measurements.md#raspberry-pi-zero-w-live-coding-session-2026-12-26)
  and its [evidence snapshot](../tasks/evidence/pi-zero-w-live-session-2026-12-26.json).
- **nxa source:** [`crates/nxa-openai/src/provider.rs`](../../crates/nxa-openai/src/provider.rs),
  [`crates/nxa-runtime/src/runtime.rs`](../../crates/nxa-runtime/src/runtime.rs),
  [`crates/nxa-tui/src/state.rs`](../../crates/nxa-tui/src/state.rs),
  [`crates/nxa-config/src/settings.rs`](../../crates/nxa-config/src/settings.rs),
  [`QUICKSTART.md`](../../QUICKSTART.md).
- **Cross-harness material:** openai/codex `main` source (`codex-rs` provider
  info, client retry/SSE, Responses retry, protocol error, session turn);
  anomalyco/opencode `dev` source (`packages/core/src/{provider.ts,model-retry.ts}`,
  `packages/core/src/session/runner/*`, `packages/ai-rs/crates/opencode-ai/src/*`);
  installed `@deepseek-ai/dsh` 0.1.1-rc.2 packages (`dsh-timeout`, `dsh-llm`,
  `dsh-llm-retry`, `dsh-llm-deepseek`, `dsh-llm-pi-ai`); Claude Code official
  docs (`errors.md`, `env-vars.md`, `network-config.md`, v2.1.358).
- **Validation:** documentation-only record; relative links checked to resolve.
  No application tests were run for this review.
- **Limitations:** single observed incident; streamed fragments are not logged,
  so active-slow-generation vs silent-stall cannot be separated; Pi network
  checks happened after the failure; Claude Code findings rely on official docs
  rather than source; other harnesses' defaults reflect the versions and dates
  above and may change.
