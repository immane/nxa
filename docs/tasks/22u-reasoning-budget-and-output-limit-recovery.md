# Task 22U: Reasoning budget and output-limit recovery

**Status: implemented and verified, 2026-12-25.** Included before
[Task 23A](23-unified-engine-and-platform-boundaries.md#order-and-handoff).
The following measurements describe one recorded run, not every reported
recurrence. No live gateway inference was requested for verification.

## Raspberry Pi incident

On Raspberry Pi Zero W (ARMv6, Raspbian 10), nxa `0.5.2-beta.2` built from
`b456e61` used OpenCode Go with `deepseek-v4.1-flash`. The TUI reported
`model response ... was discarded as incomplete` followed by `LimitReached
(source history saved) error=ResourceLimit model output limit reached`.
These describe the discarded response and the terminal outcome of the same run.

Source: `~/.local/state/nxa/logs/tui-runtime.log`, run `r8cbba93d8b8c31e8-1`,
2026-12-25 (UTC+08:00). Token counts are provider-reported. Byte counts
come from the runtime's output-limit diagnostics.

| Turn suffix | Input tokens | Output tokens | Reasoning bytes | Text bytes | Result |
| --- | ---: | ---: | ---: | ---: | --- |
| `-0` | 1,375 | 132 | — | — | Continued |
| `-1` | 1,534 | 16,384 | 55,221 | 0 | Discarded at 03:14:47; recovery requested |
| `-2` | 1,582 | 16,384 | 58,294 | 0 | Discarded at 03:16:30; run stopped |

Both truncated responses had `candidate_count=0`, `argument_progress_bytes=0`
and `oversized_edit=false`. Together they consumed 32,768 output tokens with
no visible answer or tool proposal. The run lasted 214,067 ms and saved its
accepted history. The log establishes reasoning-only exhaustion, not why the
model kept thinking or whether its reasoning repeated.

## Why the original recovery failed

- The discovered context window was 1,000,000 tokens. No explicit
  `max_output_tokens` was configured. The [planning reserve](../../crates/nxa-core/src/context.rs)
  and actual request cap were both 16,384 tokens on all three dispatches.
  A context window does not establish the model's maximum output.
- The [recovery instruction](../../crates/nxa-runtime/src/runtime/context_compaction.rs)
  requested a concise next step, but the [runtime](../../crates/nxa-runtime/src/runtime.rs)
  retried with the same output cap. The second response exhausted it again.
- The [adapter](../../crates/nxa-openai/src/provider.rs) supports explicit
  [task reasoning controls](../contracts/05-configuration.md#provider-task-reasoning-effort)
  for official DeepSeek and detected Ollama endpoints, not OpenCode Go.
  A model name alone does not establish gateway support. Hiding reasoning
  in the TUI does not reduce generation.

## Implemented fixes

- **Classified the failure without retaining content.** `OutputLimitNotice`
  distinguishes `reasoning`, `text`, `tool`, `oversized_edit` and `empty`.
  Tool proposals or argument progress outrank text, then reasoning-only output,
  then empty output; whitespace-only text is not an answer. Truncated tool
  call metadata now emits argument progress without admitting a candidate,
  so an incomplete tool call cannot masquerade as reasoning-only output.
  `ModelResponseDiscarded` carries the optional classification and whether a
  recovery retry is planned; old wire frames and unclassified discards retain
  their existing shape. TUI, Web and Headless notices name the cause and
  retry outcome without claiming that a discarded proposal ran.
- **Made the single retry useful or stopped early.** Reasoning-only exhaustion
  retries only when the bound adapter confirms it can request lower effort.
  The retry does not increase the generation cap and uses the existing
  discarded-response note; its guidance is separate from summary recovery.
  Text and tool progress request a concise/small next step; oversized edits
  retain their split-edit path. If the adapter cannot lower effort, the budget
  is unavailable, a continuation/control blocks it, or a second output limit is
  reached, the run ends with actionable guidance. The original 22U change did
  not raise the output cap or global default; the 64K default follow-up below
  records the later decision. A successful accepted response resets the allowance.
- **Verified the OpenCode Go route before adapting it.** On 2026-12-25,
  `GET https://opencode.ai/inference/go/v1/models` advertised
  `deepseek-v4.1-flash` with reasoning effort `["low", "high", "max"]`,
  Chat Completions base `https://opencode.ai/inference/go/openai/v1`, and
  context/output metadata 1,000,000/384,000; OpenCode's Chat Completions
  request lowering sends `reasoning_effort: "low"` for that effort. Go has no
  declared `none` setting, so the adapter neither guesses one nor raises the
  output cap. `OpenAiProvider` sends `low` only for that exact HTTPS route and
  model on a fresh task retry, or for official DeepSeek's existing explicit
  hint. Other endpoints and model names remain unchanged.
- **Expanded diagnostics.** Output-limit diagnostics record byte counts,
  candidate/progress counts, classification, the runtime request cap when
  known (adapter-delegated defaults stay unknown), adjustment action and the
  previous failure class. No raw reasoning, prompts, credentials or argument
  contents are logged. Provider access-recovery diagnostics also record the
  error category, safe error message, correlation phase and HTTP status when
  present; partial output and request content stay unlogged. Repeating
  exhaustion is still bounded by the single consecutive recovery; no separate
  cross-run loop detector was introduced.

## Verification (22U recovery baseline, before 64K follow-up)

Performed on 2026-12-25 against the working tree based on `b456e61`:

- **macOS 26.3.1 arm64:** `cargo fmt --all --check`; all-target Clippy with
  `-D warnings` for `nxa-core`, `nxa-runtime`, `nxa-openai`, `nxa-wire`,
  `nxa-tui-local`, `nxa-tui`, `nxa-headless` and `nxa-server`; Nextest for the
  same packages (**2,259 passed, 19 skipped**); `node --test
  crates/nxa-server/tests/web_*.mjs` (**241 passed**). Both standalone TUI
  backends passed `stage3_parity.py --compare-backends`.
- **Integration fixture:** `python3 -B crates/nxa-tui/tests/output_limit_recovery.py
  target/debug/nxa-tui` passed for in-process, stdio and Server: a generic
  unsupported endpoint stopped after reasoning-only exhaustion with one
  provider request and a reasoning/output-limit message; partial text retried
  once with concise guidance, returned the accepted answer, made two requests,
  and kept discarded text out of retry payloads and saved history. The fixture
  used isolated temporary homes and a loopback SSE provider only.
- **ARMv6:** cross-compiled `arm-unknown-linux-musleabihf` (static,
  `Tag_CPU_arch v6`) and ran on the Raspberry Pi Zero W (armv6l, Raspbian 10).
  The same isolated PTY/Server integration script produced all six passes.
  Targeted ARM tests passed: **16/16** runtime output-limit/oversized-edit
  cases (including recorded Pi byte sizes, explicit cap 512 in a 4,096-token
  window, repeated exhaustion, cancellation/deadline/turn guards) and **8/8**
  OpenAI reasoning/id-less-SSE cases. No live inference or user history was
  used. The verified ARM build was then installed over the Pi's previous
  binaries (retaining `nxa-config`, configuration and history) and the same
  isolated fixture passed against `~/.local/libexec/nxa/nxa-tui`.
- **Packaging:** reproducible `package-macos-dmg.sh` build from the baseline
  `b456e61` and the verified tree, using the same Swift overlay, esbuild 0.28.2,
  signing and compression. `check-macos-dmg.sh` passed signature, listing,
  preview, deletion, CLI, Server, Headless/Multicall TUI and restart checks.

| Artifact (bytes) | `b456e61` baseline | Pre-64K 22U build | Delta |
| --- | ---: | ---: | ---: |
| Signed multicall | 4,410,944 | 4,410,944 | 0 |
| DMG | 1,461,998 | 1,464,294 | +2,296 |

That pre-64K DMG remained below the 1,474,560-byte limit (10,266 bytes
headroom). The earlier `739dee1` 22T DMG was 1,454,638 bytes.

## Cross-harness comparison and 64K default follow-up

Researched on 2026-12-25 from the public sources below. Claude Code is closed
source, so its row uses official documentation only; no paid live inference
probe was run. All four harnesses count reasoning/thinking tokens against the
model request's output allowance.

| Harness | Requested output budget | Reasoning controls | At the output limit |
| --- | --- | --- | --- |
| Codex (current `main`) | Does not put `max_output_tokens` in `ResponsesApiRequest`; provider/account/model default controls the cap | Responses API `reasoning.effort` and summary settings, not a token budget | Maps `response.incomplete` (`max_output_tokens`) to a failed attempt; no automatic lower-effort retry. A truncated function call may still be replayed ([#56850](https://github.com/openai/codex/issues/56850)); support for an explicit cap is open ([#36180](https://github.com/openai/codex/issues/36180)) |
| OpenCode (current `dev`) | Model catalog `limit.output`, fallback 32,000, capped at 256,000, then fitted to remaining context window (1% window headroom, 15% input-estimate margin, minimum 1,024) | Provider-specific effort/thinking budgets/adaptive thinking variants; Anthropic Messages budget variants are capped at 32,000 | `finish=length` continues automatically with a synthetic "break work into smaller pieces" prompt, up to two continuations; three consecutive truncated assistant replies end with `output-limit`. Tool-required continuation uses the normal step path. Older releases had a 32K global cap ([#40146](https://github.com/anomalyco/opencode/issues/40146)) |
| Claude Code | `CLAUDE_CODE_MAX_OUTPUT_TOKENS`; model-dependent defaults/caps, with 32,000 default and 128,000 cap for unknown models | Adaptive effort on newer models; legacy/fixed `MAX_THINKING_TOKENS` is clamped to 1,024..request max-1 and must be below `max_tokens` (`0` disables where supported) | Reports output-token maximum errors and asks the user to continue; "last attempt reached the limit while still thinking" advises lowering effort. When input + max_tokens cannot fit, retries by reducing max_tokens, then stops/compacts; public docs do not describe unlimited automatic continuation |
| DeepSeek Harness (`dsh`) | Official DeepSeek adapter defaults `maxTokens=256,000`; generic pi-ai fallback `defaultMaxTokens=128,000`; before dispatch `fitOutputCap` reserves `min(32,768, room/4)` (floor 1,024) against estimated input | `thinking=enabled` by default; `reasoningEffort` default `high` with `off/low/high/max`; thinking shares the output allowance | Maps `finish=max-tokens` to turn end reason `max-tokens` (sticky for the turn), records an assistant message for stream/usage but keeps empty content out of derived history; `llm-retry` retries provider failures/empty-stop/invalid arguments, not `max-tokens`; UI shows a max-tokens notice |

Sources:

- Codex: [`ResponsesApiRequest`](https://github.com/openai/codex/blob/main/codex-rs/codex-api/src/common.rs),
  [#36180](https://github.com/openai/codex/issues/36180),
  [#38831](https://github.com/openai/codex/issues/38831),
  [#56850](https://github.com/openai/codex/issues/56850), and the
  [OpenAI reasoning guide](https://developers.openai.com/api/docs/guides/reasoning).
- OpenCode: [`model-request.ts`](https://github.com/anomalyco/opencode/blob/dev/packages/core/src/session/model-request.ts),
  [`variant.ts`](https://github.com/anomalyco/opencode/blob/dev/packages/core/src/variant.ts),
  [`step.ts`](https://github.com/anomalyco/opencode/blob/dev/packages/core/src/session/runner/step.ts),
  and [`llm.ts`](https://github.com/anomalyco/opencode/blob/dev/packages/core/src/session/runner/llm.ts).
- Claude Code: [environment variables](https://code.claude.com/docs/en/env-vars),
  [model configuration](https://code.claude.com/docs/en/model-config), and
  [error reference](https://code.claude.com/docs/en/errors).
- DeepSeek Harness: [`fitOutputCap`](https://github.com/deepseek-ai/deepseek-harness/blob/master/packages/llm/llm/src/output-cap.ts),
  [`llm` README](https://github.com/deepseek-ai/deepseek-harness/blob/master/packages/llm/llm/README.md),
  [DeepSeek adapter README](https://github.com/deepseek-ai/deepseek-harness/blob/master/packages/llm/llm-deepseek/README.md),
  [agent loop](https://github.com/deepseek-ai/deepseek-harness/blob/master/packages/core/agent-loop/src/agent.ts),
  [session subsystem](https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/subsystems/session.md),
  and [DeepSeek thinking mode](https://api-docs.deepseek.com/guides/thinking_mode).

**Decision.** Raise the default output-reserve ceiling from 16,384 to 65,536
tokens: `(window / 4).clamp(1, 65_536)`. This gives 65,536 for 1M and 256K
windows, 32,768 for a 128K window, and preserves 8,192 for a 32K window. An
explicit model `max_output_tokens` still takes precedence, the summary default
stays 4,096, and the 22U one-retry/lower-effort policy remains unchanged. nxa
still does not automatically infer provider output caps from a model catalog;
low-cap endpoints should set `max_output_tokens` explicitly. This raises the
worst-case output allowance of one reasoning-heavy attempt, so the existing
single-retry bound is still required.

### Follow-up verification

- `cargo fmt --all --check` passed after updating the budget tests.
- **macOS 26.3.1 arm64:** Nextest passed across `nxa-core`, `nxa-context`,
  `nxa-config`, `nxa-runtime`, `nxa-tui`, `nxa-tui-local`, `nxa-headless`,
  `nxa-server`, `nxa-openai` and `nxa-wire` (**2,402 passed, 19 skipped**).
  `output_limit_recovery.py` passed all six backends/host cases against the
  rebuilt binaries.
- **Linux aarch64 offline container (rustc 1.99.1):** library suites for
  `nxa-core`, `nxa-context`, `nxa-config`, `nxa-runtime`, `nxa-tui`,
  `nxa-tui-local`, `nxa-headless`, `nxa-server`, `nxa-openai` and `nxa-wire`
  passed (1,253 passed, 14 ignored). The full test run for those packages passed
  every suite except the container-sandboxed
  `nxa-server::writable_helpers_edit_front_and_back_collect_partial_receipts_and_parent_runs_tests`
  (helper command denied in the container); the read-only-directory test
  `nxa-headless::unwritable_config_path_rejects_but_keeps_the_in_memory_change`,
  which fails as root, passed when rerun as a non-root user.
- **Linux integration fixture:** `output_limit_recovery.py` passed all six
  in-process/stdio/Server cases using a model configuration with no explicit
  `max_output_tokens`; every provider request carried `max_tokens: 65536`,
  confirming the new default end-to-end.
- **ARMv6/Pi:** the final `0.5.2-beta.3` static ARMv6 binaries were built,
  staged and installed on the Raspberry Pi after the previous build. The
  isolated six-case fixture passed against `~/.local/libexec/nxa/nxa-tui`,
  confirming the new default (`max_tokens: 65536`) on ARMv6 with retained
  configuration and history.
- **Live ARMv6/Pi long session (2026-12-25):** the installed build completed a
  Tetris build-and-deploy run (`rae096b32e02631e8-1`, 113 turns, 130 calls) in
  47 min 27.8 s with `data_dropped=false`. All 114 dispatches used the 65,536
  planning reserve and request cap; no output limit occurred and
  `output_limit_recovery_used=false`. One turn-12 `Protocol` failure recovered
  on its first retry (1 s delay), and the deployed service answered `GET /`
  with 200. Memory and timing details, including the 67.6 MiB TUI peak RSS and
  the post-run 5.8% idle CPU sample, are recorded in the
  [Pi Zero W long-session probe](../measurements.md#raspberry-pi-zero-w-long-session-probe-052-beta3).
  This is a single provider-dependent observation, not a soak or efficiency
  acceptance.
- **Packaging (64K follow-up):** rebuilt the signed multicall and DMG from the
  verified tree with the same Swift overlay, esbuild 0.28.2 and signing.

| Artifact (bytes) | `b456e61` baseline | Final (64K) | Delta |
| --- | ---: | ---: | ---: |
| Signed multicall | 4,410,944 | 4,410,928 | -16 |
| Final DMG | 1,461,998 | 1,464,050 | +2,052 |

`check-macos-dmg.sh` passed signature, listing, preview, deletion, CLI, Server,
Headless/Multicall TUI and restart checks on the final DMG. It remains below
the 1,474,560-byte limit with 10,510 bytes headroom; compared with the
`739dee1` 22T DMG it is +9,412 bytes.

## Boundaries and follow-up

- **OpenCode Go live behavior was not re-tested with billable inference.**
  Public catalog/request-construction evidence and local adapter tests establish
  the wire shape; actual reasoning-token reduction for this gateway is not
  measured. Any separately authorized live test must record its model, route,
  token usage/cost and whether the retry failed again. No live gateway test was
  authorized or run here, so its billable gateway inference cost is **0**.
- A single retry with reduced reasoning may still exhaust; after that the run
  stops intentionally rather than looping or raising the default cap. If
  recurrence persists, collect the new `model output limit` diagnostic class,
  cap and `previous` fields before adding loop detection or other changes.
- macOS and ARMv6/Linux were exercised. Windows, other architectures and a
  live browser UI path were not part of this offline verification.

## Acceptance mapping

- Deterministic local fixtures cover reasoning-only, partial text, tool
  arguments, oversized edits, empty output, code 512 caps, small windows,
  cancellation, deadlines, opaque continuations, turn limits and successful
  recovery; tested outcomes preserve budgets, no-progress safety and summary
  separation.
- TUI cause/retry messaging and equivalent outcomes are checked across
  in-process, stdio and Server; Web notice rendering has unit coverage.
