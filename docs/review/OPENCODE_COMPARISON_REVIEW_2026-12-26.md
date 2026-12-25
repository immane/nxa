# OpenCode vs nxa comparison: token efficiency and context management

**Date:** 2026-12-26

**Code baseline:** nxa `0.5.2-beta.3` (installed macOS app/server binary used
during the runs). Source tree was on `feat/web-session-activity-order` near
`ea1dd6c`, with later work committed as `3a96e84` after the measurements.
OpenCode `2.5.1`.

**Scope:** Eight side-by-side runs (four cases, OpenCode and nxa on each) on
separate copies of `dream-studio-china/ns-ultimate` at commit
`4fff5fa72402dec2c54b1f5ee90f449d79c416c3`. Both sides used the same OpenCode Go
API key and `opencode-go/deepseek-v4.1-flash` (1214). The original repository was
never modified (`git status --porcelain` remained empty).

**Deliverable:** Comparison record and improvement recommendations only. No
product code or configuration in this repository was changed for this review.

## 1. Method

### Setup

- **Repository isolation:** each case/tool pair received its own APFS clone of
  the original `ns-ultimate` snapshot. R1/R2 prompts instructed read-only
  analysis; W1/W2 ran in full build mode on the disposable copies.
- **OpenCode:** isolated XDG config/data/cache/state directories seeded with the
  benchmark credential; no user MCP servers or plugins; `--standalone --auto`,
  `--agent plan` for R1 and `--agent build` for R2/W1/W2. JSONL output and
  SQLite history (including `session_part` tool calls) were retained for each
  turn.
- **nxa:** installed `nxa` `0.5.2-beta.3` server, isolated user config with an
  environment credential reference, separate port and `--session-store` per
  case, `--tools real --tools-root <clone>`, and the same environment credential
  as OpenCode. Every run attached and consumed the SSE stream (with automatic
  approval of approval-gated plugin calls) so terminal delivery and run limits
  matched normal Web-client use. R1 submitted `mode: "read_only"`; R2/W1/W2 used
  the default build mode.

### Cases

| Case | Turns | Mode (OC / nxa) | Task |
| --- | ---: | --- | --- |
| R1 | 2 | `plan` / `read_only` | Embedded issue #184 + #175 bodies in turn 1, then #97 in turn 2; implementation plans, affected files, edge cases, tests, and comparison. |
| R2 | 3 | `build` / build | Read-only analysis using `gh`: list and prioritize all open issues; deep-dive #184; analyze #175 and #97 and compare risk/order. |
| W1 | 1 | `build` / build | Implement GitHub issue #97 (Xpyun printer-device registration validation) with tests; no commits or pushes. |
| W2 | 1 | `build` / build | Implement GitHub issue #184 (customer payment cancellation/release for H5 checkout) with tests; no commits or pushes. |

### Metric definitions and normalization

- **Prompt total:** sum of provider prompt tokens over all model requests.
  OpenCode `input` is fresh non-cached input, with `cache.read` and
  `cache.write` reported separately. nxa logs OpenAI-style `input_tokens`, which
  includes `cache_read_input_tokens`; this review reports
  `fresh = input_tokens - cache_read_input_tokens`.
- **Generation:** OpenCode reports `output` and `reasoning` separately; the
  combined `output + reasoning` is used when comparing total generation. nxa
  telemetry reports only `output_tokens` (reasoning is not split out, so the
  comparison with OpenCode generation is approximate).
- **Tool calls:** OpenCode counts `tool` parts in `session_part`; nxa counts
  `assistant_call` records in `events.jsonl` (including denied calls, notably
  four `host_exec` denials in R1 `read_only`).
- **Estimate ratio (nxa):** `estimated_input_tokens` from the dispatch
  `context budget` log divided by provider-reported `input_tokens` for the same
  request.
- **Cost estimate:** list prices for `deepseek-v4.1-flash`: fresh input
  $0.15/M, cache read $0.003/M, output and reasoning $0.6/M. Actual OpenCode Go
  subscription billing may differ; these are comparable estimates only.
- **Peak prompt:** maximum measured prompt tokens in a single request
  (`input + cache read + cache write` on OpenCode, `input_tokens` on nxa).

## 2. Results

| Case | Side | Requests / steps | Tool calls | Fresh input | Cache read | Output (+reasoning) | Prompt total | Cache hit | Peak prompt | Wall time | Est. cost | Changed files |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| R1 | OpenCode | 37 | 52 | 104,278 | 2,111,232 | 12,401 (+25,848) | 2,215,510 | 95.29% | 101,435 | 305 s | $0.045 | 0 |
| R1 | nxa | 44 | 239 | 395,892 | 4,042,752 | 70,003 | 4,438,644 | 91.08% | 225,318 | 471 s | $0.114 | 0 |
| R2 | OpenCode | 42 | 136 | 534,889 | 9,449,088 | 54,742 (+42,308) | 9,983,977 | 94.64% | 533,619 | 635 s | $0.167 | 0 |
| R2 | nxa | 103 | 262 | 251,856 | 14,580,480 | 108,740 | 14,832,336 | 98.30% | 305,093 | 1014 s | $0.147 | 0 |
| W1 | OpenCode | 32 | 77 | 119,386 | 3,076,608 | 16,754 (+22,049) | 3,195,994 | 96.26% | 141,024 | 577 s | $0.050 | 6 |
| W1 | nxa | 45 | 112 | 144,714 | 4,411,520 | 46,868 | 4,556,234 | 96.82% | 145,759 | 430 s | $0.063 | 6 |
| W2 | OpenCode | 61 | 137 | 322,605 | 14,147,840 | 34,933 (+53,569) | 14,470,445 | 97.77% | 317,445 | 893 s | $0.144 | 15 |
| W2 | nxa | 88 | 280 | 321,058 | 16,139,776 | 115,310 | 16,460,834 | 98.05% | 315,971 | 1650 s | $0.166 | 18 |
| **Total** | **OpenCode** | **172** | **402** | **1,081,158** | **28,784,768** | **262,604** | **29,865,926** | **96.4%** | — | **40.2 min** | **$0.406** | — |
| **Total** | **nxa** | **280** | **893** | **1,113,520** | **39,174,528** | **340,921** | **40,288,048** | **97.2%** | — | **59.4 min** | **$0.490** | — |

Both tools completed all four tasks. In W1 both produced 6 changed files. In W2
OpenCode changed 15 files and nxa changed 18 (including a migration and
translation files). Each implementation run reported passing relevant PHPUnit
suites, PHPStan, and documentation-link checks in its final answer; those test
results are self-reported and were not independently re-run for this review.
The OpenCode W1 process exited with status 1 only after its final answer,
because a follow-up Web Search request could not be answered interactively; its
implementation and test claims were already complete. The nxa W1 and W2 runs
completed cleanly after the SSE/approval harness fix.

Patch files for all four implementation runs are preserved outside the
repository at `/Volumes/Nayuki/Development/tmp/nxa-bench-20261226/patches/`
(`w1-oc.patch`, `w1-nxa.patch`, `w2-oc.patch`, `w2-nxa.patch`). Raw per-turn
logs, JSON results, SSE streams, and final answers are under the same benchmark
directory (`results/`, `runs/`).

## 3. Findings

### 3.1 Overall assessment

On these four tasks nxa is already a usable real coding agent: it completed two
end-to-end backend implementations with tests on disposable copies, and its
implementation scope was comparable to OpenCode's. Relative to OpenCode as
100, the practical maturity observed here is approximately **80/100**:

- **Task completion and code delivery: ~90.** Both completed every case; W1 and
  W2 produced multi-file implementations and claimed full relevant checks.
- **Token and cost efficiency: ~78–82.** nxa used 35% more prompt tokens, 63%
  more model requests, and 2.22× as many tool calls; estimated total cost was
  21% higher and total wall time was 48% longer. R2 was an exception: nxa cost
  ~12% less than OpenCode because of its higher cache-hit rate.
- **Context and cache management: ~65–75.** Cache hit rate was slightly higher
  for nxa, but the heuristic estimator consistently overstates real input
  tokens (median 1.26–1.47× across cases). These short cases stayed below the
  pruning threshold and did not exercise nxa's known pruning failure mode.
- **Observability and self-tuning: ~50–60.** OpenCode persists per-message
  usage, separate reasoning, model identity, and context-window measurements.
  nxa's session events contain no token usage; usage exists only in
  `server.log`, without reasoning split or model recording.

### 3.2 Efficiency is dominated by tool/request fragmentation

OpenCode issued fewer model requests and far fewer tool calls in every case
(402 vs 893 tool calls total; 172 vs 280 requests). Representative patterns:

- R2: nxa issued 103 requests / 262 tool calls (261 `host_exec`, 1
  `host_archive`) vs OpenCode 42 requests / 136 shell calls, while asking the
  same three analysis questions. nxa's total prompt was 1.49× OpenCode's.
- W2: nxa issued 88 requests / 280 tool calls vs OpenCode 61 requests / 137
  tool calls; total prompt was 1.14× and wall time 1.85×.
- R1: with `read_only`, nxa denied 4 `host_exec` calls and relied on
  `host_read`/`host_list`/`host_search` (239 calls); OpenCode's plan agent
  could run shell commands (52 calls) and produced the plan in 37 steps.
- nxa generated 30% more tokens overall (output tokens vs OpenCode output +
  reasoning); W2 was the largest gap (115,310 vs 88,502 including OpenCode
  reasoning) and took 1,650 s vs 893 s.

### 3.3 nxa cache behavior is not the main problem, but has edge anomalies

nxa's cache hit rate was slightly higher than OpenCode's in R2, W1, and W2
(98.30%, 96.82%, 98.05% vs 94.64%, 96.26%, 97.77%). Its requests are more
numerous and smaller, so more of each request is cached.

Two cache anomalies were observed:

- **R1 turn boundary:** the first request of turn 2 had 192,309 input tokens
  with `cache_read=0`, immediately after turn 1 completed. This single miss
  accounts for a large part of R1's fresh input and lowered R1 hit rate to
  91.08%. It is unclear whether the prompt prefix changed between turns or the
  provider evicted the cache under concurrent test traffic; this needs
  reproduction.
- **R1/W1 peak fresh spikes:** other fresh-input spikes in nxa were mostly
  ordinary incremental tool results. No compaction or pre-compaction pruning
  occurred in any of these controlled runs (`prunes = 0` for all nxa cases;
  OpenCode `compactions = 0` for all cases): peak provider prompts were
  533,619 (OpenCode R2) and 316k (nxa W2), below both tools' reduction
  thresholds. A longer-context case is still required to compare pruning and
  compaction behavior directly.
- As prior context, an earlier uncontrolled long nxa session on this machine
  (`sess-web-898c662b412cf0f465ec7bdd10147d21`, 16 turns / 238 requests) showed
  55 pre-compaction pruning events, a median estimate/actual ratio of ~1.49,
  and one pruning event followed by a 289k fresh-input request. That session
  motivated this comparison but is not part of the controlled table above.

### 3.4 nxa context estimator bias

For every nxa case the dispatch estimate was higher than the provider-reported
prompt:

| Case | Median estimated/actual | p90 ratio | Min–max |
| --- | ---: | ---: | ---: |
| R1 | 1.47 | 1.63 | 1.43–1.76 |
| R2 | 1.37 | 1.38 | 1.33–1.68 |
| W1 | 1.26 | 1.47 | 1.14–1.61 |
| W2 | 1.43 | 1.46 | 1.41–1.61 |

This confirms the estimator is intentionally conservative but consistently
overstates context. In the earlier long session that bias triggered pruning
well below the model's 1M window. The current code logs the heuristic estimate
in `server.log` but does not persist measured context alongside it in session
state. Relevant implementation locations:
[`context_compaction.rs`](../../crates/nxa-runtime/src/runtime/context_compaction.rs)
telemetry/estimation,
[`outcomes.rs`](../../crates/nxa-core/src/outcomes.rs) usage model, and
[`provider.rs`](../../crates/nxa-openai/src/provider.rs) usage parsing.

### 3.5 Observability gap

- OpenCode stores token fields (`input`, `output`, `reasoning`, cache
  read/write) on every assistant message and exposes `context/usage` with
  measured window, limit, compaction trigger, compaction count, and cache
  summary.
- nxa stores turn/tool events in `events.jsonl` without token usage. Its only
  usage record is `nxa-runtime: provider usage telemetry ...` in the
  diagnostics log, which includes prompt total (`input_tokens`), cache read,
  provider usage measurement, and heuristic estimate, but not a separate
  reasoning field and not the selected model/provider. Session records and API
  responses cannot answer "how many tokens did this session use?" after logs
  rotate.

### 3.6 Read-only mode constraint

nxa's `read_only` mode blocks `host_exec` (tool access `Process`) in addition
to mutations, while OpenCode's `plan` agent allowed shell reads. This made R1
asymmetric: nxa could not use `gh`, `git`, `grep`, or batch shell reads and
needed 239 tool calls / 44 requests vs OpenCode's 52 / 37. This is a product
policy choice, but it has a measurable token and latency cost for analysis
workflows. See
[`development.rs`](../../crates/nxa-tools/src/development.rs) tool access
classes and
[`runtime.rs`](../../crates/nxa-runtime/src/runtime.rs) read-only gating.

## 4. Improvement recommendations

| ID | Priority | Recommendation | Validation in a follow-up benchmark |
| --- | --- | --- | --- |
| N1 | P1 | Persist per-request usage in session records (fresh input, cache read/write, output, reasoning if provider reports it, measured prompt total, heuristic estimate, model/provider, reduction events). Expose a session usage summary in server API and UI. | A session summary can be reconstructed from persisted session data without `server.log`, includes reasoning when available, and matches provider telemetry within 1%. |
| N2 | P1 | Use provider-reported input tokens as the calibration anchor for the next estimate; stop relying primarily on the 1.25× heuristic. Align `context_management` trigger/target decisions with calibrated context and the model's discovered window. | Median estimate/actual ratio approaches 1.0 (suggest p90 ≤ 1.15–1.25); no pruning occurs while measured prompt is well below the configured trigger. |
| N3 | P1 | Make context reduction cache-friendly and less frequent: avoid changing the prompt prefix when pruning; prefer dropping/eliding old low-value tool results at a stable boundary, and compact only near the real trigger. Record cache-read deltas before/after each reduction. | A long-context replay or session shows no repeated per-request pruning; post-reduction requests retain a high cache hit rate and do not suffer full-prefix misses. |
| N4 | P2 | Reduce tool-loop round trips: encourage batched shell/read/search calls (multiple files or commands per turn), reduce redundant `host_list`/`host_read` probing, and cap or summarize oversized tool outputs before appending them. | On the same R2/W1/W2 tasks, target fewer requests and tool calls (e.g. closer to OpenCode's 42/32/61 and 136/77/137) and lower prompt total without losing task completion or test results. |
| N5 | P2 | Split reasoning tokens from output tokens in provider usage and nxa telemetry. Review default task reasoning effort and generation budget, especially for long implementation runs. | Usage output includes `reasoning_tokens` separately; W2-class tasks show generation token and wall-time reductions with equivalent test outcomes. |
| N6 | P2 | Revisit `read_only` tool policy: consider an opt-in read-only shell path with command allowlisting/restrictions (or richer batch read/search tools) so read-only analysis does not need hundreds of individual host calls. | R1 repeat with `read_only` uses substantially fewer requests/calls while preserving refusal of mutations and process hazards. Needs a security decision first; do not widen `read_only` silently. |
| N7 | P3 | Investigate cross-turn cache misses such as R1 turn 2 (`cache_read=0` at turn boundary): verify whether the prompt prefix changes between runs, and record per-turn cache hit/miss in telemetry. | Repeated turn-boundary requests show the expected provider cache hits unless the provider cache actually expired. |
| N8 | P2 | Add a repeatable benchmark harness for this comparison (fixed cases, model, prompt files, cost/metrics extraction, long-context case beyond the pruning threshold) and retain results under a stable location for regression tracking. | Re-running after each recommendation produces comparable metrics and exercises both pruning/compaction and normal sessions. |

## 5. Limitations

- Small sample: one run per case per tool, concurrent execution, single model
  and provider. Provider cache eviction and wall-clock times may be affected by
  contention. The 4 cases cover two read-only analysis tasks and two
  implementation tasks; they do not establish a general coding-agent score.
- OpenCode ran with an isolated minimal config (no user MCP/plugins), whereas
  nxa had its plugin bridge and approval flow available. Tool inventories are
  therefore not identical. W1's OpenCode process ended with exit code 1 from an
  unanswered Web Search request after its final answer.
- No pre-compaction pruning or OpenCode compaction was triggered in the
  controlled runs (peak measured prompts stayed below both thresholds), so
  reduction behavior was not directly A/B-tested here; the long-session
  observation above is uncontrolled prior evidence.
- Reasoning tokens are not split in nxa logs, so generation comparisons are
  approximate. Test results are taken from each agent's final answer and were
  not independently re-executed for this review.
- The nxa binary used for the runs was the installed `0.5.2-beta.3` build; the
  latest source/commit may include later fixes (the installed app was rebuilt
  again after the run completed).
