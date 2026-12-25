# Tool Call Failure Diagnosis

**Date:** 2026-12-25

**Status:** Diagnostic record and follow-up list. The `host_search` single-file
gap is fixed in `c45788d`. Layer 1 and Layer 2 fixes are implemented in this
follow-up: precise file-tool and validation diagnostics, `delegate_start`
allowed-value normalization and descriptions, and `host_exec` non-zero exit
status/output semantics. Layer 3 is recorded only as a policy follow-up in
[Security and trust boundaries](../design/06-security.md); no read-only mode
tool-exposure behavior changed here.

## Sources and sample

- Active session store:
  `~/Library/Application Support/nxa/sessions/sessions/*/events.jsonl`
  - 29 session files, about 3,230 tool-result records at the time of the scan.
  - One session was still being written during the scan, so totals are a
    snapshot and may move by a few records.
  - Only unique `(session, call)` tool results were counted.
- Runtime log: `~/Library/Application Support/nxa/logs/tui-runtime.log`
  - Contains run/context-budget diagnostics only; no per-tool failure records.
- Repository `logs/`: benchmark and older `nexus-agent` server logs; no usable
  per-tool result history.
- `~/Library/Application Support/nxa/desktop/sessions/` and the session backup
  directory duplicate sessions in the active store (or older TUI records with
  the same failure signatures), so they were not added to the counts.
- No secrets or credential values are reproduced here. Examples are limited to
  tool names, static diagnostics, counts, and project-relative paths.

## Overall tool outcomes

Non-success means `failed`, `denied`, or `cancelled`.

| Tool | Total | Succeeded | Failed | Denied | Cancelled | Non-success rate |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `host_exec` | 1118 | 1009 | 72 | 37 | 0 | 9.7% |
| `host_search` | 555 | 493 | 61 | 1 | 0 | 11.2% |
| `host_read` | 755 | 732 | 14 | 9 | 0 | 3.0% |
| `host_patch` | 324 | 312 | 8 | 4 | 0 | 3.7% |
| `host_list` | 244 | 237 | 4 | 3 | 0 | 2.9% |
| `host_write` | 149 | 138 | 0 | 11 | 0 | 7.4% |
| `delegate_start` | 38 | 29 | 9 | 0 | 0 | 23.7% |
| `delegate_await` | 26 | 26 | 0 | 0 | 0 | 0% |
| Plugin browser/MCP calls | about 21 | about 11 | 7 | 2 | 1 | about 48%, small sample |

Most `denied` results are policy outcomes, not adapter failures. In
particular, 56 denials across 12 sessions were
`confirmation required but the run is read-only` (`host_exec` 35,
`host_write` 9, `host_patch` 4, `host_list` 2, `host_read` 2,
`host_search` 1, browser navigate 1).

## Failure patterns and follow-up items

### Already fixed

| Pattern | Count / sessions | Observed symptom | Cause | Resolution |
| --- | ---: | --- | --- | --- |
| `host_search` given a file path | 61 / 9 | `{"path":".../FormAdmin.vue","query":"plugin"}` returned `tool input is invalid` | Search required a directory even though the schema accepted any string path; errors collapsed to one generic message | Fixed in `c45788d`: `host_search` accepts a single file and reports the file name as the result prefix. All 61 failures were existing non-directory file paths. |

The remaining `host_search` non-success was one read-only denial. The 61
failures were spread across 9 sessions and 37 distinct paths, predominantly
`.php`, `.rs`, `.js`, `.vue`, and `.md` files. After a failure the model usually
fell back to `host_read` (26 times), another search (20 times, including 7
retries with the parent directory and the same query), `host_exec` (6), or
`host_list` (1).

### Layer 1 — precise tool feedback

| Pattern | Count / sessions | Observed symptom | Cause / needed diagnostic | Planned fix |
| --- | ---: | --- | --- | --- |
| `host_read` / `host_list` guessed nonexistent paths | 22 / 7 (`host_read` 18, `host_list` 4) | `file cannot be read`, `tool path cannot be resolved`, and `host_list` reporting `file cannot be read` | Model guesses files/directories that do not exist; adapter flattened not-found, wrong-type, and wrong-tool errors into generic messages | Distinguish file not found, directory not found, parent missing, read-on-directory with hint to use `host_list`, and list-on-file with hint to use read/search |
| `host_patch` exact-match failure | 8 / 2 | `patch did not match exactly once` | `old_text` not found vs matched multiple times were indistinguishable | Report whether `old_text` was absent or matched more than once |
| `host_read` offset inside a UTF-8 character | 2 / 2 | Initial read returned `tool input is invalid`; a later aligned offset succeeded | Model guessed a byte offset instead of following `next_offset`; adapter reported generic invalid input | Report that the offset is not on a UTF-8 boundary and to use `next_offset` |
| `host_write` missing parent directory | 2 / 1 | `tool path cannot be resolved` | Policy requires an existing parent, but the denial did not state that the parent was missing | Report `parent directory does not exist` |
| Invalid tool arguments denied at admission | 2 / 2 | `host_read` limit 18000 exceeded the schema maximum; one `host_exec` arguments JSON was incomplete | Runtime discarded the static validation reason and emitted `invalid tool arguments` | Surface the safe static validation diagnostic (type/bounds/JSON/property reason) |

### Layer 2 — tool contract and environment clarity

| Pattern | Count / sessions | Observed symptom | Cause / needed diagnostic | Planned fix |
| --- | ---: | --- | --- | --- |
| `delegate_start` rejected role/thinking values | 9 / 4 (23.7% of calls) | `unsupported exploration role` for `"Explore"` (3); `exploration model or thinking is unsupported` (5); endpoint does not support explicit thinking (1) | Schema can only declare `role` and `thinking` as strings; description did not enumerate exact allowed values; role matching was case-sensitive | Normalize role/thinking case-insensitively, list allowed values in descriptions, and include valid choices in rejection messages |
| `host_exec` exit status and environment ambiguity | 72 failed calls (plus related denials) | `grep` with no matches returned `Failed` with empty content; child exit status was absent from local output; models retried commands after `php`/`vendor/bin` PATH misses, `HOME=/nonexistent` cargo failures, blocked SSH/network listeners, and missing Python packages | Local executor discarded numeric exit status even though container exec already prefixes `exit status N`; tool description did not state cleared-environment constraints | Prefix non-zero local results with `exit status N` (or signal termination) to match container exec; document inherited PATH, unavailable HOME, existing `write_dir`, and non-zero exit output |

Other `host_exec` failures in the sample were ordinary command results rather
than tool faults: 31 test/build failures, 15 non-zero commands with no output
(mostly `grep` no-match), 6 other command failures, 7 auth/network failures,
3 grep syntax/quote mistakes, and 3 missing Python packages.

### Layer 3 — read-only mode tool exposure (recorded only)

| Pattern | Count / sessions | Observed symptom | Recorded follow-up |
| --- | ---: | --- | --- |
| Read-only runs repeatedly attempt denied mutation/exec calls | 56 / 12 | `confirmation required but the run is read-only` for `host_exec`, `host_write`, `host_patch`, and occasional read tools | Recorded in [Security and trust boundaries](../design/06-security.md). Do not change authorization behavior in this pass. Consider filtering tool definitions for read-only runs or a stronger model-visible notice, while keeping deny-at-dispatch as the enforcement boundary. |

### Low-frequency plugin/environment failures

| Pattern | Count | Note |
| --- | ---: | --- |
| Browser `file:` navigation blocked, localhost refused, MCP HTTP 403, browser navigation EPERM | about 7 failed plugin calls | External/plugin environment conditions; small sample; no tool-contract change planned here |
| Cancelled browser evaluation while awaiting approval | 1 | Expected cancellation path |

## Suggested sequence

1. Layer 1 diagnostics: missing/type-specific file errors, UTF-8 offset hint,
   patch match diagnosis, parent-directory error, and validation reasons.
2. Layer 2 contracts: `delegate_start` allowed values and normalization;
   `host_exec` exit-status prefix and sandbox-environment description.
3. Layer 3 separately: decide whether read-only runs should filter immutable
   tool definitions; keep dispatch-time denial as the security boundary.

## Validation notes

The findings are diagnostic observations from one local session store, not a
controlled benchmark. Counts for plugin tools and `delegate_start` have small
samples. The code fixes are validated by the package test/clippy commands
reported with their commits; no live provider calls were made.
