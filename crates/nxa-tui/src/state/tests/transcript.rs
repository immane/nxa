use super::*;

#[test]
fn footer_spinner_advances_only_while_model_or_tool_runs() {
    let mut state = AppState::new();
    assert!(!state.tick_tool_animation());
    assert_eq!(state.tool_spinner_frame(), 0);
    state.status = "running".to_owned();
    for expected in 1..=10 {
        assert!(state.tick_tool_animation());
        assert_eq!(state.tool_spinner_frame(), expected % 10);
    }
    state.status = "executing tool".to_owned();
    assert!(state.tick_tool_animation());
    state.status = "awaiting approval".to_owned();
    assert!(!state.tick_tool_animation());
    state.status = "finished: Completed".to_owned();
    assert!(!state.tick_tool_animation());
    assert_eq!(state.tool_spinner_frame(), 1);
}
#[test]
fn large_tool_results_are_folded_but_retained_for_expansion() {
    use nxa_core::{EffectState, Evidence, ExecutionStatus, ToolFinishedInfo, ToolOutcome};

    let mut state = AppState::new();
    assert!(state.apply_event(&started(0)));
    let (session, run) = session_run();
    let content = (0..12)
        .map(|line| format!("entry-{line}"))
        .collect::<Vec<_>>()
        .join("\n");
    let outcome = ToolOutcome::new(
        ExecutionStatus::Succeeded,
        EffectState::KnownNotApplied,
        Evidence::HostObserved,
        &content,
        false,
    )
    .expect("bounded test output builds");
    let event = RunEvent::new(
        session,
        run,
        1,
        EventPayload::ToolFinished(ToolFinishedInfo {
            call: CallId::new("call-1").expect("valid"),
            outcome,
        }),
    );
    assert!(state.apply_event(&event));
    let entry = state.entry(1).expect("tool result is retained");
    assert!(entry.folded, "large output starts collapsed");
    assert!(entry.lines.iter().any(|line| line == "entry-11"));
    assert!(entry.title.contains("12 lines / 97 chars"));
    assert!(entry.lines[0].contains("12 lines"));
    let compact = render_entry_lines(entry, 160);
    assert!(compact[0].contains("2 earlier lines"));
    assert!(!compact.iter().any(|line| line.trim() == "entry-0"));
    assert!(!compact.iter().any(|line| line.trim() == "entry-1"));
    assert_eq!(
        compact
            .iter()
            .filter(|line| line.trim().starts_with("entry-"))
            .count(),
        10
    );
    assert!(compact.iter().any(|line| line.trim() == "entry-11"));
    assert!(state.toggle_fold(1), "the selected output can be expanded");
    assert!(!state.entry(1).expect("entry remains").folded);
    assert!(
        render_entry_lines(state.entry(1).unwrap(), 160)
            .iter()
            .any(|line| line.trim() == "entry-0")
    );
}
#[test]
fn compact_tool_retains_parameters_and_tail_with_consistent_wrapping() {
    let mut entry = Entry::new(EntryKind::Tool, "host_exec · Succeeded");
    entry.push_line(r#"host_exec {"argv":["cargo","test"]}"#);
    entry.compact_prefix = Some(1);
    for n in 0..25 {
        entry.push_line(&format!("output-{n}: 中文"));
    }
    for folded in [true, false] {
        entry.folded = folded;
        for width in [1, 7, 30, 120] {
            let rendered = render_entry_lines(&entry, width);
            assert_eq!(entry.wrapped_len(width), rendered.len());
            let mut slice = Vec::new();
            entry.render_range(width, 2, 5, &mut slice, &mut Vec::new());
            assert_eq!(
                slice,
                rendered.iter().skip(2).take(5).cloned().collect::<Vec<_>>()
            );
        }
    }
    entry.folded = true;
    let compact = render_entry_lines(&entry, 120);
    assert_eq!(compact[1].trim(), r#"host_exec {"argv":["cargo","test"]}"#);
    assert!(compact[2].contains("output-15:"));
    assert!(compact[11].contains("output-24:"));
}
#[test]
fn long_tool_output_preserves_the_tail_within_retention_budget() {
    let mut state = AppState::new();
    let mut entry = Entry::new_stream(
        EntryKind::Tool,
        "host_search",
        StreamKey::ToolOutput {
            call: CallId::new("tail-call").unwrap(),
        },
    );
    entry.compact_prefix = Some(0);
    entry.folded = true;
    state.push_entry(entry);
    state.mutate_tail(|entry| entry.append_text(&format!("{}\n", "x".repeat(MAX_ENTRY_BYTES))));
    for n in 0..500 {
        state.mutate_tail(|entry| entry.append_text(&format!("line-{n}: {}\n", "x".repeat(80))));
        // Exercise cache reuse while eviction keeps line counts stable.
        let entry = state.entry(0).unwrap();
        assert_eq!(entry.wrapped_len(50), render_entry_lines(entry, 50).len());
    }
    let entry = state.entry(0).unwrap();
    assert!(entry.truncated);
    assert!(entry.retained_bytes() <= MAX_ENTRY_BYTES);
    assert_eq!(state.retained_bytes(), entry.retained_bytes());
    let compact = render_entry_lines(entry, 160);
    assert!(compact.iter().any(|line| line.contains("line-499:")));
    assert_eq!(
        compact
            .iter()
            .filter(|line| line.trim().starts_with("line-"))
            .count(),
        10
    );
    assert!(
        compact
            .iter()
            .any(|line| line.contains("presentation bound"))
    );
}
#[test]
fn tool_start_and_result_show_the_same_safe_invocation() {
    use nxa_core::{
        EffectState, Evidence, ExecutionStatus, M0_REVISION, ToolFinishedInfo, ToolId, ToolOutcome,
        ToolStartedInfo,
    };
    let mut state = AppState::new();
    state.apply_event(&started(0));
    let (session, run) = session_run();
    let call = CallId::new("visible-call").unwrap();
    let preview = r#"host_exec {"argv":["printf","hello world"]}"#;
    state.apply_event(&RunEvent::new(
        session.clone(),
        run.clone(),
        1,
        EventPayload::ToolStarted(ToolStartedInfo {
            call: call.clone(),
            tool: ToolId::new("host_exec", M0_REVISION).unwrap(),
            args_preview: Some(preview.to_owned()),
        }),
    ));
    state.apply_event(&RunEvent::new(
        session,
        run,
        2,
        EventPayload::ToolFinished(ToolFinishedInfo {
            call,
            outcome: ToolOutcome::new(
                ExecutionStatus::Succeeded,
                EffectState::KnownApplied,
                Evidence::HostObserved,
                "hello world",
                false,
            )
            .unwrap(),
        }),
    ));
    assert!(
        state.entry(1).unwrap().folded,
        "started calls default to collapsed"
    );
    assert!(
        !render_entry_lines(state.entry(1).unwrap(), 160)
            .iter()
            .any(|line| line.trim() == preview)
    );
    state.toggle_fold(1);
    for index in [1, 2] {
        let entry = state.entry(index).unwrap();
        assert!(entry.title.contains("host_exec"));
        assert!(
            render_entry_lines(entry, 160)
                .iter()
                .any(|line| line.trim() == preview)
        );
    }
    assert!(
        render_entry_lines(state.entry(2).unwrap(), 160)
            .iter()
            .any(|line| line.trim() == "hello world")
    );
}
#[test]
fn discarded_model_response_is_visibly_marked_in_transcript() {
    for retry in [false, true] {
        let mut state = AppState::new();
        assert!(state.apply_event(&started(0)));
        let (session, run) = session_run();
        assert!(state.apply_event(&RunEvent::new(
            session,
            run,
            1,
            EventPayload::ModelResponseDiscarded {
                turn: nxa_core::TurnId::new("t1-0").expect("valid"),
                output_limit: None,
                retry,
            },
        )));
        let notice = render_entry_lines(state.entries.back().unwrap(), 200).join("\n");
        assert!(notice.contains("discarded as incomplete"));
        assert!(notice.contains("provider stream or protocol failure"));
        assert!(notice.contains("partial text and proposed actions were not accepted"));
        assert_eq!(notice.contains("retry planned"), retry);
        assert!(!notice.contains("output limit"));
    }
}
#[test]
fn oversized_entry_text_sets_truncation_flag_with_safe_prefix() {
    let mut state = AppState::new();
    assert!(state.apply_event(&started(0)));
    state.push_line(
        EntryKind::Assistant,
        "assistant".to_owned(),
        "x".repeat(MAX_ENTRY_BYTES + 1),
    );
    let entry = state.entry(state.entry_count() - 1).expect("entry exists");
    assert!(entry.truncated);
    assert!(entry.bytes <= MAX_ENTRY_BYTES);
    let retained: usize = entry.lines.iter().map(String::len).sum();
    assert!(retained > 0, "a safe prefix is kept, not dropped wholesale");
}
#[test]
fn empty_lines_and_titles_charge_overhead_against_the_entry_bound() {
    let mut state = AppState::new();
    assert!(state.apply_event(&started(0)));
    for _ in 0..(MAX_ENTRY_BYTES / LINE_OVERHEAD + 10) {
        state.push_line(EntryKind::Assistant, "assistant".to_owned(), String::new());
    }
    let entry = state.entry(state.entry_count() - 1).expect("entry exists");
    assert!(entry.truncated, "empty-line overhead exhausts the bound");
    assert!(entry.bytes <= MAX_ENTRY_BYTES);
    let line_overhead = entry.lines.len() * LINE_OVERHEAD;
    assert!(
        line_overhead + entry.title.len() <= MAX_ENTRY_BYTES,
        "per-line overhead is charged, not just text bytes"
    );
    assert_eq!(
        entry.lines.len(),
        (MAX_ENTRY_BYTES - entry.title.len()) / LINE_OVERHEAD,
        "empty lines are capped by overhead, not unbounded"
    );
}
#[test]
fn restored_history_is_visible_sanitized_and_recallable_without_live_state() {
    use nxa_core::provider::ModelContextItem;

    let mut state = AppState::new();
    let items = vec![
        ModelContextItem::user_text("saved question").unwrap(),
        ModelContextItem::assistant_text("saved-answer", "saved answer\x1b[2J").unwrap(),
    ];
    state.record_restored_history(&items);
    assert_eq!(state.entry_count(), 2);
    assert_eq!(state.entries[0].kind, EntryKind::User);
    assert_eq!(state.entries[1].kind, EntryKind::Assistant);
    assert!(state.entries[1].lines.join("\n").contains("saved answer"));
    assert!(!state.entries[1].lines.join("\n").contains('\x1b'));
    assert!(state.active_run.is_none());
    assert!(state.pending_approval.is_none());
    state.recall_prev();
    assert_eq!(state.composer(), "saved question");
}
#[test]
fn folded_live_reasoning_follows_the_latest_line_in_one_row() {
    let mut entry = Entry::new_stream(
        EntryKind::Reasoning,
        "thinking",
        StreamKey::Reasoning {
            turn: TurnId::new("t1-0").unwrap(),
        },
    );
    entry.folded = true;
    entry.append_text("first");
    assert_eq!(render_entry_lines(&entry, 40)[0], "▸ thinking · first");
    entry.append_text("\nnew 最新内容\n\n");
    let width = display_width("▸ thinking · 内容");
    assert_eq!(render_entry_lines(&entry, width), ["▸ thinking · 内容", ""]);
    for width in 1..40 {
        assert_eq!(entry.wrapped_len(width), 2);
        assert_eq!(render_entry_lines(&entry, width).len(), 2);
    }
    entry.folded = false;
    assert!(render_entry_lines(&entry, 40).join("\n").contains("first"));
}
#[test]
fn live_reasoning_fragments_are_folded_and_expandable() {
    let mut state = AppState::new();
    assert!(state.apply_event(&started(0)));
    let (session, run) = session_run();
    for (seq, body) in [(1, "private\u{1b}[2J "), (2, "thought")] {
        let fragment =
            nxa_core::AssistantText::new(TurnId::new("t1-0").unwrap(), "reasoning", body).unwrap();
        assert!(state.apply_event(&RunEvent::new(
            session.clone(),
            run.clone(),
            seq,
            EventPayload::AssistantReasoningDelta(fragment)
        )));
    }
    let index = state
        .entries
        .iter()
        .position(|entry| entry.kind == EntryKind::Reasoning)
        .unwrap();
    assert_eq!(
        state
            .entries
            .iter()
            .filter(|entry| entry.kind == EntryKind::Reasoning)
            .count(),
        1
    );
    assert!(state.entries[index].folded);
    assert!(!state.transcript().join("\n").contains("private"));
    assert!(!state.entries[index].lines.join("\n").contains('\u{1b}'));
    state.set_viewport(80, 30);
    let row = (0..30)
        .find(|row| state.tool_header_at(*row) == Some(index))
        .unwrap();
    assert!(state.toggle_tool_at_row(row));
    assert!(state.transcript().join("\n").contains("thought"));
}
#[test]
fn adjacent_fragments_join_into_one_line_and_newlines_stay_separate() {
    let mut state = AppState::new();
    assert!(state.apply_event(&started(0)));
    assert!(state.apply_event(&text(1, "he")));
    assert!(state.apply_event(&text(2, "llo")));
    let first = state.entry(state.entry_count() - 1).expect("entry exists");
    assert_eq!(first.lines, vec!["hello".to_owned()]);
    assert!(state.apply_event(&text(3, "\nworld")));
    assert!(state.apply_event(&text(4, "!")));
    let joined = state.entry(state.entry_count() - 1).expect("entry exists");
    assert_eq!(joined.lines, vec!["hello".to_owned(), "world!".to_owned()]);
    assert!(state.apply_event(&text(5, "\ntail\n")));
    let trailing = state.entry(state.entry_count() - 1).expect("entry exists");
    assert_eq!(
        trailing.lines,
        vec!["hello".to_owned(), "world!".to_owned(), "tail".to_owned()],
        "a trailing newline closes the line without a stray blank"
    );
    assert!(!trailing.open_line, "the next fragment starts a fresh line");
    assert!(state.apply_event(&text(6, "next")));
    let continued = state.entry(state.entry_count() - 1).expect("entry exists");
    assert_eq!(
        continued.lines,
        vec![
            "hello".to_owned(),
            "world!".to_owned(),
            "tail".to_owned(),
            "next".to_owned()
        ]
    );
}
#[test]
fn empty_fragments_are_ignored_without_fragmenting_the_stream() {
    let mut state = AppState::new();
    assert!(state.apply_event(&started(0)));
    assert!(state.apply_event(&text(1, "")));
    assert!(state.apply_event(&text(2, "he")));
    assert!(state.apply_event(&text(3, "")));
    assert!(state.apply_event(&text(4, "llo")));
    let entry = state.entry(state.entry_count() - 1).expect("entry exists");
    assert_eq!(entry.lines, vec!["hello".to_owned()]);
    assert_eq!(state.last_seq(), Some(4), "empty fragments still advance");
}
#[test]
fn truncation_never_splits_utf8_characters() {
    let mut state = AppState::new();
    assert!(state.apply_event(&started(0)));
    // Multi-byte chars sized to overflow the remaining budget.
    let line = "é".repeat(MAX_ENTRY_BYTES);
    state.push_line(EntryKind::Assistant, "assistant".to_owned(), line);
    let entry = state.entry(state.entry_count() - 1).expect("entry exists");
    assert!(entry.truncated);
    let stored = entry.lines.join("");
    assert!(stored.chars().all(|char| char == 'é'), "no split char");
    assert!(entry.bytes <= MAX_ENTRY_BYTES);
}
#[test]
fn wrapped_heights_match_rendered_lines_at_available_width() {
    let mut entry = Entry::new(EntryKind::Assistant, "assistant");
    // Body width at total width 80 is 78: 79 chars wrap to two lines,
    // plus the title row and the trailing separator row.
    entry.push_line(&"a".repeat(79));
    assert_eq!(entry.wrapped_len(80), 4);
    assert_eq!(render_entry_lines(&entry, 80).len(), 4);
    assert_eq!(entry.wrapped_len(40), 5);
    assert_eq!(render_entry_lines(&entry, 40).len(), 5);
    let mut folded = Entry::new(EntryKind::Assistant, "assistant");
    folded.push_line("body");
    folded.folded = true;
    let expected = wrapped_height(&folded_text("assistant", 1), 40) + 1;
    assert_eq!(folded.wrapped_len(40), expected);
    assert_eq!(render_entry_lines(&folded, 40).len(), expected);
    let mut truncated = Entry::new(EntryKind::Assistant, "assistant");
    truncated.push_line("body");
    truncated.truncated = true;
    let expected = 3 + wrapped_height(TRUNCATION_MARKER, 38);
    assert_eq!(truncated.wrapped_len(40), expected);
    assert_eq!(render_entry_lines(&truncated, 40).len(), expected);
    for line in render_entry_lines(&truncated, 40) {
        assert!(line.chars().count() <= 40, "rendered within the frame");
    }
}
#[test]
fn truncated_card_fields_stay_locked_even_after_inspection() {
    use nxa_core::{ApprovalId, CallId};
    let mut state = AppState::new();
    assert!(state.apply_event(&started(0)));
    let (session, run) = session_run();
    let notice = ApprovalNotice {
        approval: ApprovalId::new("a1-0").expect("valid"),
        call: CallId::new("c1-0").expect("valid"),
        summary: "s".repeat(MAX_APPROVAL_FIELD_BYTES * 3),
        scope_summary: "scope".to_owned(),
        args_preview: None,
        expires_at_elapsed: Duration::from_secs(120),
        session_directory: None,
        run_tool: false,
    };
    let event = RunEvent::new(session, run, 1, EventPayload::ApprovalRequired(notice));
    assert!(state.apply_event(&event));
    let card = state.pending_approval().expect("card exists");
    assert!(card.summary.len() <= MAX_APPROVAL_FIELD_BYTES);
    assert!(state.approval_detail_truncated());
    state.set_approval_geometry(ApprovalGeometry {
        inner_width: 60,
        inner_rows: 8,
        detail_rows: 2,
        clipped: false,
    });
    state.inspect_approval();
    state.record_approval_detail_view(0, 100, 3);
    assert!(state.approval_detail_seen_all());
    assert!(
        !state.approval_decision_allowed(),
        "lost detail can never be approved even after full inspection"
    );
}
#[test]
fn valid_notice_bidi_expansion_is_not_truncated_and_can_be_approved() {
    use nxa_core::{ApprovalId, CallId};
    let mut state = AppState::new();
    assert!(state.apply_event(&started(0)));
    let (session, run) = session_run();
    // 1018 ASCII + 2 U+202E = 1024 raw bytes; the visible escapes grow
    // the display form to 1018 + 2 * 8 = 1034 bytes. The display bound
    // must not cut this valid notice into a permanently locked card.
    let summary = format!("{}\u{202E}\u{202E}", "a".repeat(1018));
    assert_eq!(summary.len(), 1024);
    let notice = ApprovalNotice::new(
        ApprovalId::new("a1-0").expect("valid"),
        CallId::new("c1-0").expect("valid"),
        summary,
        "project scope",
        Duration::from_secs(120),
    )
    .expect("runtime accepts the bounded notice");
    let event = RunEvent::new(session, run, 1, EventPayload::ApprovalRequired(notice));
    assert!(state.apply_event(&event));
    let card = state.pending_approval().expect("card exists");
    assert_eq!(
        card.summary.len(),
        1018 + 2 * 8,
        "the escape is visible in the display form"
    );
    assert!(card.summary.contains("\\u{202E}"));
    assert!(
        !state.approval_detail_truncated(),
        "valid post-sanitize expansion is not cut"
    );
    assert!(state.approval_args_preview().is_none());
    // Once the renderer measured a complete compact card, approving is
    // possible; the expanded path unlocks after a complete render too.
    state.set_approval_geometry(ApprovalGeometry {
        inner_width: 78,
        inner_rows: 24,
        detail_rows: 6,
        clipped: false,
    });
    assert!(state.approval_decision_allowed());
    state.set_approval_geometry(ApprovalGeometry {
        inner_width: 20,
        inner_rows: 2,
        detail_rows: 6,
        clipped: true,
    });
    assert!(!state.approval_decision_allowed());
    state.inspect_approval();
    state.record_approval_detail_view(0, 64, 6);
    assert!(state.approval_detail_seen_all());
    assert!(state.approval_decision_allowed());
}
#[test]
fn folding_collapses_entries_to_their_title() {
    let mut state = AppState::new();
    assert!(state.apply_event(&started(0)));
    assert!(state.apply_event(&text(1, "line one\nline two")));
    let index = state.entry_count() - 1;
    assert!(state.toggle_fold(index));
    assert!(!state.toggle_fold(state.entry_count() + 5));
    let view = state.visible_lines(80, 20);
    assert!(
        view.lines
            .iter()
            .any(|line| line.contains("[folded, 2 lines]"))
    );
    state.unfold_all();
    let view = state.visible_lines(80, 20);
    assert!(view.lines.iter().any(|line| line.contains("line two")));
    state.fold_all();
    assert!(state.entry(0).expect("entry").folded);
}
#[test]
fn scrollback_clamps_to_available_lines() {
    let mut state = AppState::new();
    state.set_viewport(80, 10);
    assert!(state.apply_event(&started(0)));
    state.push_tool("solo".to_owned(), vec!["one".to_owned()]);
    state.scroll_up(1_000_000);
    assert!(state.scrollback() <= 4, "clamped to available lines");
    state.scroll_down(1_000_000);
    assert_eq!(state.scrollback(), 0);
}
#[test]
fn composer_editing_is_bounded_and_multiline() {
    let mut state = AppState::new();
    state.composer_type('a');
    state.composer_newline();
    state.composer_type('b');
    assert_eq!(state.composer(), "a\nb");
    assert!(state.composer_backspace());
    assert_eq!(state.composer(), "a\n");
    let draft = state.composer_take();
    assert_eq!(draft, "a\n");
    assert_eq!(state.composer(), "");
    assert!(!state.composer_backspace());
}
#[test]
fn composer_recall_walks_submissions_and_restores_the_draft() {
    let mut state = AppState::new();
    assert!(!state.recall_prev(), "no history recalls nothing");
    assert!(!state.recall_next(), "no recall in progress");
    state.record_submitted("first");
    state.record_submitted("second");
    state.composer_type('d');
    state.composer_type('r');
    assert_eq!(state.composer(), "dr");
    assert!(state.recall_prev());
    assert_eq!(state.composer(), "second");
    assert!(state.recall_prev());
    assert_eq!(state.composer(), "first");
    assert!(state.recall_prev());
    assert_eq!(state.composer(), "first", "recall stops at the oldest");
    assert!(state.recall_next());
    assert_eq!(state.composer(), "second");
    assert!(state.recall_next());
    assert_eq!(state.composer(), "dr", "the stashed draft is restored");
    assert!(!state.recall_next(), "recall ended");
}
#[test]
fn composer_edits_and_new_submits_abandon_recall() {
    let mut state = AppState::new();
    state.record_submitted("first");
    state.record_submitted("second");
    assert!(state.recall_prev());
    assert_eq!(state.composer(), "second");
    state.composer_type('!');
    assert_eq!(state.composer(), "second!");
    // The edit abandoned recall: Up restarts from the newest entry.
    assert!(state.recall_prev());
    assert_eq!(state.composer(), "second");
    state.record_submitted("third");
    assert!(!state.recall_next(), "a submit abandons recall");
    assert!(state.recall_prev());
    assert_eq!(state.composer(), "third");
}
#[test]
fn composer_history_is_bounded_and_skips_empty_submits() {
    let mut state = AppState::new();
    state.record_submitted("");
    assert!(!state.recall_prev(), "empty submits leave no history");
    for index in 0..(MAX_HISTORY_ENTRIES + 10) {
        state.record_submitted(&format!("task {index}"));
    }
    // The oldest entries were forgotten; the newest is recalled first.
    assert!(state.recall_prev());
    assert_eq!(
        state.composer(),
        format!("task {}", MAX_HISTORY_ENTRIES + 9)
    );
}
