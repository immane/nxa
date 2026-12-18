# Context Compaction Optimization

Date: 2026-12-18.

Status: Implemented on 2026-12-18 and hardened after full review on 2026-12-19
(P0.1 through P2.11). This document records an observed large-history
compaction problem, a comparison with four reference agents, and the phased plan
that was implemented behind the existing security, source-history, and
fail-closed compaction constraints in the
[context management design](12-context-management.md). Offline validation now
includes bounded chunk failure, byte-limit fallback, pruned commit views,
parallel summary ordering and turn reservations, independent summary budgets,
steering preservation, opaque-continuation invalidation, quarantine lifetimes,
dynamic restore bounds, and concurrent telemetry attribution. Provider-reported
usage and compaction telemetry remain observations; heuristic token estimates
are explicitly labeled as estimates. Live-model latency, cost, and
repair-quality improvement still require a paired benchmark run; they are not
claimed from offline validation alone. The 1 MiB byte ceiling remains a floor
for unknown or small windows, while configured large windows scale it for both
active runs and session restoration. Independent summary routes use their own
frozen context window and output cap.

## 1. Observed Problem

A local 0.5.0-beta.0 session with a discovered 1,000,000-token window showed two
compaction passes with poor latency and premature triggering:

- A previous single user task produced 90 model turns and 141 tool calls in
  56 minutes. Its source history was about 983 KB serialized (about 1.10 MB
  including item framing), with 78 `host_write` calls contributing 661 KB of
  full file contents, 147 KB of reasoning traces, and 149 KB of tool results.
- The first compaction triggered around 593 KB retained bytes / 239,567
  estimated input tokens (23.9% of the 1M window) and split the source into 36
  serial summary chunks.
- A later short prompt triggered a second compaction at about 983 KB retained
  bytes / 436,718 estimated input tokens (43.6% of the 1M window). It split the
  source into 58 serial summary chunks and spent roughly 10-11 minutes in
  online summary requests before the task could run.
- The run containing that second compaction and the following task took
  725,781 ms end to end (`turns=63`, `calls=4`). The compaction reduced the
  estimate from about 442k tokens to 32,213 tokens and retained bytes from
  983,172 to 60,251.

The observed issue is tracked in
[issue #144](https://github.com/immane/nxa/issues/144). The relevant
implementation currently has four compounding constraints:

1. **Byte ceiling drives the trigger.** `MAX_CONVERSATION_BYTES` is a fixed
   1,048,576 bytes. `byte_pressure_reached` multiplies the configured
   `trigger_percent` (default 65%) by that fixed ceiling, so retained bytes
   reach the soft trigger at about 681 KB regardless of whether the model
   window is 128K or 1M tokens. In the observed 1M-token session, compaction
   started at 24%-44% token occupancy.
2. **The target is aggressively low.** `compaction_target` uses
   `min(model_window, byte_ceiling_tokens) * target_percent`. For a 1M window,
   the byte ceiling's token estimate is about 437k, so the default 10% target
   is about 43.7k tokens, forcing almost the whole history to be summarized.
3. **Full payloads and old reasoning stay in context.** Complete tool call
   arguments, including full `host_write` file contents, remain in active
   history. Historical reasoning traces are retained and replayed as
   `reasoning_content` where present. Both count against the byte ceiling and
   the request estimate.
4. **Summary generation is bounded into many serial calls.** Fixed
   `MAX_SUMMARY_CHUNK_BYTES = 24 KiB` and `MAX_SUMMARY_RECORD_BYTES = 16 KiB`
   slice records into fragments that underfill chunks (two 16 KiB fragments do
   not fit in 24 KiB). Chunks are summarized serially with rolling memory.
   Each chunk is a separate online model request using the session model.

The main problem is therefore not only that summarization is slow; the
compaction policy compacts too early for large-window models, retains payloads
that can be cheaply pruned first, and then performs the remaining work in many
serial model requests.

## 2. Reference Agents

The following summarizes documented behavior and inspected source on
2026-12-18. These are moving references; implementation details must be
rechecked before adopting a specific threshold or wire behavior.

| Agent | Trigger and target | Pre-summary pruning | Summarization execution | Other relevant behavior |
| --- | --- | --- | --- | --- |
| Claude Code | Automatic compaction approaches the model's configurable auto-compact window. Current native 1M models default near 400K tokens; `/autocompact` can set a window; `/compact` is manual and can take focus instructions | Anthropic context editing supports clearing old tool results and old thinking blocks; subagents isolate large reads; startup instructions/memory reload after compaction | Structured conversation summary, with documented reload of startup content and recent modified-file paths | Idle compaction, partial-range summarize via rewind, `/clear` for unrelated work |
| Codex | Auto-compaction is based on the resolved model context window (configured limits are capped relative to that window); supports pre/mid/post-turn phases and a separate token-budget reset path | Tool output truncation applies to live history while full rollout payloads are retained; retained context and selected tool outputs survive replacement | One handoff-summary request (`SUMMARIZATION_PROMPT`) over history; local compaction trims oldest history on context overflow; provider-native remote compaction is supported | Async/background compaction for supported remote paths; hooks around compaction; provider usage plus estimates |
| OpenCode V2 | Default buffer is 15% of the model window (minimum 16k), so a 1M model compacts around 850K; `keep.tokens` keeps about 15k recent tokens verbatim | Long tool output is shortened in retained recent context; earlier messages remain stored outside the active request | One summary request over the full current conversation, reusing the normal prompt cache; later compactions update the previous summary; optional separate compaction model | Background pre-summary held until threshold; native provider compaction for supported OpenAI Responses deployments; one retry after provider reports too-long |
| DeepSeek Harness | Token-meter driven: trigger `min(W * thresholdRatio, W - O - headroomTokens)` with defaults `thresholdRatio=0.8`, `headroomTokens=65536`; retain recent `16%` of `W - O` | Optional tool-result pruner runs before summary selection: default trims results over 8,192 characters to 4,096 head + marker + 1,024 tail, with full original in the append-only log | One extra model request summarizes the selected old region into a structured checkpoint; optional separate summarization provider/model; system prompt rebuilt before the next attempt | Compaction is an optional capability/plugin; per-model policies; overflow retry; durable lock/transaction events; image offload |

Common patterns across the references:

- Trigger from the **model token budget** (or a provider-tuned token window),
  not from a small fixed byte ceiling.
- Retain a bounded recent tail verbatim and compact only older history.
- Perform **model-free pruning** of oversized tool results (and large payloads)
  before spending model calls.
- Prefer **one summary request** over the eligible range when it fits; avoid
  fixed tiny chunks and serial fan-out.
- Keep original history outside the model view; active context is a replaceable
  projection.
- Separate summarization model choice, background/async summaries, and
  provider-native compaction are optional optimizations with explicit cost
  tradeoffs.

## 3. Proposed nxa Optimization Plan

The plan preserves nxa's existing boundaries: source records remain
authoritative, call/result pairing and uncertain-effect evidence are never
discarded as known-not-applied, failed compaction leaves the active conversation
unchanged, and approval/authorization rules are untouched.

### P0: Fix policy and reduce payload before summarization

1. **Use token occupancy when the model window is known.**
   - Keep the model window and output reserve as the primary compaction policy.
   - Proposed default formula for known windows:
     `trigger = min(floor(window * trigger_percent / 100), window - output_reserve - safety_headroom)`.
   - Revisit the default trigger for large windows: current references use
     roughly 80%-85% of the window (with provider/agent-specific exceptions);
     nxa's current 65% of a byte ceiling is not a token-window policy.
   - Treat the fixed 1 MiB byte ceiling as a hard memory/request guard only,
     not as the soft compaction trigger. Scale or remove it for known large
     windows after measuring memory and serialization behavior.

2. **Make the target retention-oriented.**
   - Keep a recent token tail verbatim (for example 15k-24k tokens, or a
     configurable ratio such as DeepSeek Harness's recent 16% of usable window).
   - Set the summary target from the token window and output reserve, not from
     `min(window, byte_ceiling_tokens) * target_percent`.
   - Separate the soft target from the hard byte limit in diagnostics and
     configuration. For 1M windows, avoid an implicit target near 44k tokens
     unless the operator selects it.

3. **Prune before summarizing (no model call).**
   - Add a deterministic pre-compaction tool-result pruner for old results:
     retain a bounded head and tail with an explicit omission marker; keep the
     complete original in the source archive/`host_archive`.
   - Replace large tool call arguments in the active view after their effect is
     observed, especially full-file `host_write` content, with a bounded
     reference containing path, size, digest, and outcome. The original source
     record remains available for replay/retrieval.
   - Run this pruning before selecting the summary range; if the remeasured
     request falls below pressure, skip the LLM summary entirely.

4. **Make historical reasoning replay provider-aware.**
   - Retain only the reasoning required by the selected provider/protocol or
     the recent turns that need continuity. Old reasoning traces should not be
     counted or replayed by default when the provider does not require them.
   - Preserve provider compatibility: any protocol/model that requires echoing
     a thinking trace must retain the needed trace and pass regression tests.

### P1: Make summarization fast and bounded

5. **Single summary request when eligible history fits.**
   - If the selected history plus summary instructions fits the model request
     budget (after output reserve), send one summary request over the range and
     reuse the normal prompt prefix where possible.
   - Use a structured checkpoint prompt: objective, constraints, decisions,
     progress, files/symbols, tests/evidence, open questions, next steps.

6. **Dynamic chunking and parallel map-reduce when splitting is required.**
   - Replace the fixed 24 KiB / 16 KiB split with chunk sizing derived from the
     remaining model request budget, with efficient packing of records.
   - For histories that still require multiple chunks, summarize independent
     chunks with bounded concurrency and merge them in a final reduction step,
     or keep a rolling strategy only when required for correctness.
   - Preserve existing cancellation, deadline, retry-bound, validation, and
     atomic-commit behavior for every chunk and the final replacement.

7. **Allow an explicit summary model/profile.**
   - Add an optional operator setting for a faster/cheaper summarization
     provider/model and output cap, with a documented fallback to the session
     model when unavailable.
   - Keep summary request usage distinct from task usage.

8. **Improve summary acceptance and recovery.**
   - Keep the current fail-closed validation and original-conversation
     preservation. Add one bounded overflow recovery retry after a provider
     reports the request is too long, and consider provider-native compaction
     as an optional capability where supported.

### P2: Hide latency and make costs observable

9. **Optional background pre-summary.**
   - Follow the OpenCode/Codex async pattern only as an opt-in optimization:
     start a held summary before the threshold, swap it in at the threshold,
     and discard it on restart/model/prefix invalidation.
   - Document that unused held summaries still consume tokens and that the
     provider prompt-cache behavior affects the tradeoff.

10. **Persist provider-reported usage and compaction telemetry.**
    - Record per-invocation provider input/output/cache tokens separately for
      task and summary requests, plus summary latency, chunk count, retry
      count, before/after estimates, and retained bytes.
    - Keep estimates labeled as estimates; do not claim billed-token accuracy
      from the heuristic estimator.

11. **Validation and measurements.**
    - Deterministic tests for token-based triggers on 128K/1M windows, hard
      byte-guard behavior, target retention, tool-result and argument pruning,
      reasoning replay per protocol, single-call versus chunked summarization,
      cancellation, retry bounds, and failed-summary preservation.
    - Measure peak request occupancy, cumulative input/output tokens, summary
      call count and latency, and task completion quality separately on the
      same workload. Lower token use or faster compaction is not success if
      repair quality or evidence preservation regresses.

## 4. Implementation Order

1. P0.1-P0.2: decouple soft compaction from the fixed 1 MiB byte ceiling and
   make the target token-window/retention based.
2. P0.3-P0.4: deterministic tool-result/large-argument pruning and
   provider-aware reasoning retention.
3. P1.5-P1.6: single summary when possible, dynamic chunking and bounded
   parallel/reduce summarization.
4. P1.7-P1.8 and P2: optional summary model, overflow recovery, background
   summaries, and persisted usage metrics.

Each step should be independently measured and land behind existing policy and
validation boundaries; none of these proposals authorizes bypassing sandbox,
approval, source-history, or evidence-retention rules.

## 5. Sources

- nxa: [context management design](12-context-management.md),
  [issue #144](https://github.com/immane/nxa/issues/144), and
  `crates/nxa-runtime/src/runtime/context_compaction.rs`.
- Claude Code:
  [Explore the context window](https://code.claude.com/docs/en/context-window),
  [Model configuration and auto-compaction](https://code.claude.com/docs/en/model-config#default-auto-compact-thresholds),
  [Context editing](https://platform.claude.com/docs/en/build-with-claude/context-editing).
- Codex:
  [`compact.rs`](https://github.com/openai/codex/blob/main/codex-rs/core/src/compact.rs),
  [`compact_token_budget.rs`](https://github.com/openai/codex/blob/main/codex-rs/core/src/compact_token_budget.rs),
  [`async_compaction.rs`](https://github.com/openai/codex/blob/main/codex-rs/core/src/session/async_compaction.rs),
  [`context_manager/history.rs`](https://github.com/openai/codex/blob/main/codex-rs/core/src/context_manager/history.rs),
  and [`prompts/templates/compact/prompt.md`](https://github.com/openai/codex/blob/main/codex-rs/prompts/templates/compact/prompt.md).
- OpenCode V2: [Compaction](https://opencode.ai/v2/docs/compaction/).
- DeepSeek Harness:
  [Compaction subsystem](https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/subsystems/compaction.md),
  [compaction-basic](https://github.com/deepseek-ai/deepseek-harness/blob/master/packages/compaction/compaction-basic/README.md),
  [compaction-tool-result-pruner](https://github.com/deepseek-ai/deepseek-harness/blob/master/packages/compaction/compaction-tool-result-pruner/README.md),
  and [architecture](https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/architecture.md).
