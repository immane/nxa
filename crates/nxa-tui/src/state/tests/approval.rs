use super::*;

#[test]
fn discarded_model_response_names_output_limit_cause_and_retry_plan() {
    for (cause, label) in [
        (nxa_core::OutputLimitNotice::Reasoning, "reasoning"),
        (nxa_core::OutputLimitNotice::Text, "mid-answer"),
        (nxa_core::OutputLimitNotice::Tool, "tool"),
        (
            nxa_core::OutputLimitNotice::OversizedEdit,
            "argument byte limit",
        ),
        (
            nxa_core::OutputLimitNotice::Empty,
            "without returning content",
        ),
    ] {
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
                    output_limit: Some(cause),
                    retry,
                },
            )));
            let notice = render_entry_lines(state.entries.back().unwrap(), 200).join("\n");
            assert!(notice.contains("no proposed actions ran"));
            assert!(notice.contains(label), "{label} missing from {notice}");
            assert_eq!(
                notice.contains("output limit"),
                cause != nxa_core::OutputLimitNotice::OversizedEdit
            );
            if retry {
                assert!(notice.contains("retry planned"), "{notice}");
            } else {
                assert!(notice.contains("no retry"), "{notice}");
                assert!(!notice.contains("retry planned"), "{notice}");
            }
        }
    }
}
#[test]
fn restored_reasoning_is_hidden_until_clicked_and_sanitized() {
    use nxa_core::provider::ModelContextItem;

    let mut state = AppState::new();
    state.record_restored_history(&[
        ModelContextItem::assistant_text_with_reasoning(
            "answer",
            "visible",
            Some("secret\x1b[2J thought".to_owned()),
        )
        .unwrap(),
        ModelContextItem::assistant_reasoning("another thought".to_owned()).unwrap(),
        ModelContextItem::assistant_text("no-trace", "plain").unwrap(),
    ]);
    assert_eq!(
        state
            .entries
            .iter()
            .filter(|e| e.kind == EntryKind::Reasoning)
            .count(),
        2
    );
    assert!(state.entries[0].folded);
    assert!(!state.transcript().join("\n").contains("secret"));
    assert!(!state.entries[0].lines.join("\n").contains('\x1b'));
    state.set_viewport(80, 30);
    let row = (0..30)
        .find(|row| state.tool_header_at(*row) == Some(0))
        .unwrap();
    assert!(state.toggle_tool_at_row(row));
    assert!(state.transcript().join("\n").contains("secret"));
    assert!(state.toggle_tool_at_row(row));
    assert!(!state.transcript().join("\n").contains("secret"));
}
#[test]
fn hostile_titles_are_sanitized_bounded_and_flattened_on_every_insertion() {
    let mut state = AppState::new();
    assert!(state.apply_event(&started(0)));
    let hostile = format!("preview \x1b[2J{}", "t".repeat(MAX_TITLE_BYTES * 4));
    let event = {
        let (session, run) = session_run();
        RunEvent::new(
            session,
            run,
            1,
            EventPayload::ToolCallPreview {
                item_key: hostile.clone(),
            },
        )
    };
    assert!(state.apply_event(&event));
    state.notice(&format!(
        "notice \x1b[31m{}",
        "n".repeat(MAX_TITLE_BYTES * 2)
    ));
    for index in 0..state.entry_count() {
        let entry = state.entry(index).expect("entry exists");
        assert!(entry.title.len() <= MAX_TITLE_BYTES, "title is bounded");
        assert!(!entry.title.contains('\x1b'), "title cannot inject escapes");
        assert!(!entry.title.contains('\n'), "title is one line");
    }
    let transcript = state.transcript();
    assert!(
        transcript.iter().all(|line| !line.contains('\x1b')),
        "transcript carries no terminal escapes"
    );
    assert!(
        transcript
            .iter()
            .all(|line| line.len() <= MAX_TITLE_BYTES + MAX_ENTRY_BYTES),
        "transcript lines stay within presentation bounds"
    );
}
#[test]
fn approval_args_preview_is_sanitized_bounded_and_cleared() {
    use nxa_core::{ApprovalId, CallId};
    let mut state = AppState::new();
    assert!(state.apply_event(&started(0)));
    let (session, run) = session_run();
    // A forged notice: the runtime bounds previews, but the presentation
    // boundary must not trust that.
    let hostile = format!("path\x1b[2J{}", "a".repeat(MAX_APPROVAL_FIELD_BYTES * 2));
    let notice = ApprovalNotice {
        approval: ApprovalId::new("a1-0").expect("valid"),
        call: CallId::new("c1-0").expect("valid"),
        summary: "run tool host_write".to_owned(),
        scope_summary: "project scope".to_owned(),
        args_preview: Some(hostile),
        session_directory: None,
        run_tool: false,
        expires_at_elapsed: Duration::from_secs(120),
    };
    let event = RunEvent::new(session, run, 1, EventPayload::ApprovalRequired(notice));
    assert!(state.apply_event(&event));
    let args = state.approval_args_preview().expect("preview retained");
    assert!(!args.contains('\x1b'), "preview is sanitized");
    assert!(args.starts_with("path"), "text after the escape survives");
    assert!(args.len() <= MAX_APPROVAL_FIELD_BYTES, "preview is bounded");
    assert!(
        state.approval_detail_truncated(),
        "a cut preview locks the decision"
    );
    state.set_approval_geometry(ApprovalGeometry {
        inner_width: 60,
        inner_rows: 8,
        detail_rows: 2,
        clipped: false,
    });
    state.inspect_approval();
    state.record_approval_detail_view(0, 64, 2);
    assert!(state.approval_detail_seen_all());
    assert!(
        !state.approval_decision_allowed(),
        "a preview cut before storage can never be approved"
    );
    state.resolve_approval();
    assert!(state.approval_args_preview().is_none());
    assert!(!state.approval_detail_open());
}
#[test]
fn approval_card_lifecycle_and_cancel_availability() {
    use nxa_core::{ApprovalId, CallId};
    let mut state = AppState::new();
    assert!(!state.can_cancel());
    assert!(state.apply_event(&started(0)));
    assert!(state.can_cancel(), "streaming is cancellable");
    let (session, run) = session_run();
    let notice = ApprovalNotice::new(
        ApprovalId::new("a1-0").expect("valid"),
        CallId::new("c1-0").expect("valid"),
        "run tool host_write",
        "project scope",
        Duration::from_secs(120),
    )
    .expect("notice builds");
    let event = RunEvent::new(session, run, 1, EventPayload::ApprovalRequired(notice));
    assert!(state.apply_event(&event));
    assert!(state.pending_approval().is_some());
    assert!(state.can_cancel(), "pending approval is cancellable");
    state.resolve_approval();
    assert!(state.pending_approval().is_none());
    assert!(state.apply_event(&finished(2)));
    assert!(!state.can_cancel());
    assert!(state.is_finished());
}
#[test]
fn untrusted_text_is_sanitized_at_the_boundary() {
    let mut state = AppState::new();
    assert!(state.apply_event(&started(0)));
    assert!(state.apply_event(&text(1, "ok\x1b[2J overwritten")));
    let view = state.visible_lines(80, 20);
    assert!(view.lines.iter().all(|line| !line.contains('\x1b')));
    assert!(
        view.lines
            .iter()
            .any(|line| line.contains("ok overwritten"))
    );
}
