# Synthetic revision-6 golden fixtures

These are fixed, synthetic bytes for the shared revision-6 append-only log
engine (Task 22W-A step 1). They are authored independently of the Rust codec
and must not be regenerated from the codec under test. `.gitattributes` keeps
every file byte-identical, including LF line endings, on Unix and Windows.

All log fixtures use session `golden-session`, generation `1`, and profile
`synthetic-profile`. `complete.jsonl` is the reference log: header, initial
checkpoint (`logical_revision` 1), source batch 1-3, intent, outcome, source
batch 4-6, and updated checkpoint (`logical_revision` 2). Its derived title is
`Synthetic golden prompt` and its last source sequence is `6`.

| Fixture | Relationship | Expected result |
| --- | --- | --- |
| `complete.jsonl` | reference log | Valid. Checkpoint revision 2, 6 source records. |
| `exact_retries.jsonl` | `complete.jsonl` + exact duplicates of the final checkpoint, second source batch, intent, and outcome | Valid; folds to the same state; retries are no-ops. |
| `unfinished_intent.jsonl` | header, checkpoint revision 1, source batch 1-2 for `run-unfinished`, intent for `call-pending` with no outcome | Valid; last sequence 2; 1 intent without an outcome. |
| `unfinished_intent_resolved.jsonl` | `unfinished_intent.jsonl` + interrupted/unknown/uncertain outcome for `call-pending` | Valid; outcome can be recorded after the unmatched intent. |
| `unfinished_conflicting_intent.jsonl` | `unfinished_intent.jsonl` + intent with the same `(run, call)` and different scope | Rejected: conflicting session operation. |
| `conflicting_source.jsonl` | `complete.jsonl` + conflicting source sequence 1 | Rejected: conflicting source sequence. |
| `conflicting_intent.jsonl` | `complete.jsonl` + intent with the same `(run, call)` and different scope | Rejected: conflicting session operation. |
| `conflicting_outcome.jsonl` | `complete.jsonl` + outcome with the same `(run, call)` and different status/effect | Rejected: conflicting session operation. |
| `outcome_without_intent.jsonl` | `complete.jsonl` + successful outcome for a new call without an intent | Rejected: tool outcome has no intent in this session. |
| `stale_checkpoint.jsonl` | `complete.jsonl` + checkpoint at the same logical revision with different content | Rejected: stale or conflicting session checkpoint. |
| `malformed_complete_line.jsonl` | `complete.jsonl` + complete LF-terminated malformed JSON line | Rejected: invalid session log or index; complete line is not repaired. |
| `malformed_duplicate_key.jsonl` | `complete.jsonl` + complete line with duplicate JSON keys | Rejected: invalid session log or index. |
| `unknown_record_kind.jsonl` | `complete.jsonl` + complete line with an unknown event kind | Rejected: invalid session log or index. |
| `torn_tail.jsonl` | `complete.jsonl` + unterminated trailing partial record | Reads fold the committed prefix; only a writer repairs the tail. |
| `header_revision_5.jsonl` | `complete.jsonl` with header revision 5 | Rejected: only revision 6 is supported. |
