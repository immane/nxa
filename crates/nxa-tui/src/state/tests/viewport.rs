use super::*;

#[test]
fn configured_preview_applies_to_existing_and_future_entries_and_cached_heights() {
    let mut state = AppState::new();
    let mut entry = Entry::new(EntryKind::Tool, "tool");
    entry.push_line("parameters");
    entry.compact_prefix = Some(1);
    entry.folded = true;
    for index in 0..20 {
        entry.push_line(&format!("output-{index}"));
    }
    state.push_entry(entry.clone());
    let previous_height = state.entry(0).unwrap().wrapped_len(120);
    let mut settings = nxa_config::TuiSettings::default();
    settings.display.tool_preview_lines = 2;
    state.set_settings(settings).unwrap();
    state.push_entry(entry);
    for index in 0..2 {
        let entry = state.entry(index).unwrap();
        let lines = render_entry_lines(entry, 120);
        assert_eq!(entry.wrapped_len(120), lines.len());
        assert!(entry.wrapped_len(120) < previous_height);
        assert!(lines[0].contains("18 earlier lines"));
        assert!(lines.iter().any(|line| line.trim() == "parameters"));
        assert_eq!(
            lines
                .iter()
                .filter(|line| line.trim().starts_with("output-"))
                .count(),
            2
        );
    }
}
#[test]
fn approval_fields_visibly_escape_invisible_characters_before_bounding() {
    let (display, cut) = bounded_text("in\u{200B}voice.txt", 128);
    assert_eq!(display, "in\\u{200B}voice.txt");
    assert!(!cut);
    let (_, cut) = bounded_text("\u{200B}", 3);
    assert!(
        cut,
        "escaped display size participates in the approval bound"
    );
}
#[test]
fn retained_entries_are_bounded_with_visible_drops() {
    let mut state = AppState::new();
    assert!(state.apply_event(&started(0)));
    for index in 0..(MAX_RETAINED_ENTRIES + 10) {
        state.push_tool(format!("tool {index}"), vec!["x".to_owned()]);
    }
    assert_eq!(state.entry_count(), MAX_RETAINED_ENTRIES);
    assert!(state.dropped_entries > 0);
    let view = state.visible_lines(80, 20);
    assert!(view.retention_truncated);
}
#[test]
fn page_scroll_survives_viewport_recalculation() {
    let mut state = AppState::new();
    state.set_viewport(40, 8);
    assert!(state.apply_event(&started(0)));
    for index in 0..20 {
        state.push_tool(format!("tool {index}"), vec![format!("body {index}")]);
    }
    state.scroll_up(8);
    let scrolled = state.scrollback();
    assert_eq!(scrolled, 8);
    // A redraw recalculates the viewport: the scroll position persists.
    state.set_viewport(40, 8);
    assert_eq!(state.scrollback(), scrolled);
    let view = state.visible_lines(40, 8);
    assert!(view.hidden_above > 0);
    assert_eq!(view.lines.len(), 8);
    state.scroll_down(8);
    assert_eq!(state.scrollback(), 0);
}
#[test]
fn approval_gate_requires_measured_fully_visible_detail() {
    let mut state = AppState::new();
    assert!(state.apply_event(&started(0)));
    assert!(state.apply_event(&approval(1, "run tool host_write", "project scope")));
    assert!(state.pending_approval().is_some());
    assert!(
        !state.approval_decision_allowed(),
        "not allowed before the card was measured"
    );
    state.set_approval_geometry(ApprovalGeometry {
        inner_width: 60,
        inner_rows: 8,
        detail_rows: 6,
        clipped: false,
    });
    assert!(state.approval_decision_allowed());
    state.set_approval_geometry(ApprovalGeometry {
        inner_width: 20,
        inner_rows: 2,
        detail_rows: 9,
        clipped: true,
    });
    assert!(!state.approval_decision_allowed(), "clipped card is locked");
    state.inspect_approval();
    assert!(
        state.approval_detail_open(),
        "inspect opens the detail view"
    );
    assert!(
        !state.approval_decision_allowed(),
        "opening the detail view is not a grant"
    );
    state.record_approval_detail_view(0, 4, 9);
    assert!(
        !state.approval_decision_allowed(),
        "a partial first page stays locked"
    );
    // Jumping straight to the last page leaves a gap and never unlocks.
    state.approval_detail_scroll(5);
    state.record_approval_detail_view(state.approval_detail_scroll_position(), 4, 9);
    assert!(
        !state.approval_decision_allowed(),
        "a jump past hidden rows never unlocks"
    );
    // Paging from the first row to the last does unlock.
    state.open_approval_detail();
    state.record_approval_detail_view(0, 4, 9);
    state.approval_detail_page(1);
    state.record_approval_detail_view(state.approval_detail_scroll_position(), 4, 9);
    state.approval_detail_page(1);
    state.record_approval_detail_view(state.approval_detail_scroll_position(), 4, 9);
    assert!(state.approval_detail_seen_all());
    assert!(
        state.approval_decision_allowed(),
        "deliberate contiguous inspection unlocks the decision"
    );
    state.resolve_approval();
    assert!(state.pending_approval().is_none());
    assert!(!state.approval_decision_allowed());
    assert!(state.approval_geometry().is_none());
    assert!(!state.approval_detail_open());
}
#[test]
fn session_directory_option_is_visible_and_untrusted_detail_is_bounded() {
    use nxa_core::{ApprovalId, CallId};
    for oversized in [false, true] {
        let mut state = AppState::new();
        state.apply_event(&started(0));
        let (session, run) = session_run();
        let mut notice = ApprovalNotice::new(
            ApprovalId::new("a-directory").unwrap(),
            CallId::new("c-directory").unwrap(),
            "read external file",
            "path:/etc/hosts",
            Duration::from_secs(120),
        )
        .unwrap();
        notice.session_directory = Some(if oversized {
            "x".repeat(MAX_APPROVAL_FIELD_BYTES * 3)
        } else {
            "/etc".to_owned()
        });
        state.apply_event(&RunEvent::new(
            session,
            run,
            1,
            EventPayload::ApprovalRequired(notice),
        ));
        let preview = state.approval_args_preview().unwrap();
        assert!(preview.contains("[s] allow directory for this session"));
        assert!(preview.len() <= MAX_APPROVAL_FIELD_BYTES);
        assert_eq!(state.approval_detail_truncated(), oversized);
        if !oversized {
            assert!(preview.contains("/etc"));
        }
    }
}
#[test]
fn viewport_is_bottom_anchored_with_hidden_indicator() {
    let mut state = AppState::new();
    assert!(state.apply_event(&started(0)));
    for index in 0..30 {
        state.push_tool(format!("tool {index}"), vec![format!("body {index}")]);
    }
    let view = state.visible_lines(80, 10);
    assert_eq!(view.lines.len(), 10);
    assert!(view.hidden_above > 0);
    assert!(view.lines.iter().any(|line| line.contains("tool 29")));
}
#[test]
fn composer_caret_edits_at_the_insertion_point() {
    let mut state = AppState::new();
    assert_eq!(state.composer_caret(), 0);
    state.composer_type('a');
    state.composer_type('b');
    assert_eq!(state.composer_caret(), 2);
    state.caret_left();
    state.caret_left();
    state.caret_left();
    assert_eq!(
        state.composer_caret(),
        0,
        "the caret saturates at the start"
    );
    assert!(!state.composer_backspace(), "nothing before the caret");
    state.caret_right();
    state.composer_type('X');
    assert_eq!(state.composer(), "aXb");
    assert_eq!(state.composer_caret(), 2);
    assert!(state.composer_backspace());
    assert_eq!(state.composer(), "ab");
    assert_eq!(state.composer_caret(), 1);
    state.caret_right();
    state.caret_right();
    assert_eq!(state.composer_caret(), 2, "the caret saturates at the end");
    state.composer_newline();
    state.caret_left();
    state.composer_type('Y');
    assert_eq!(state.composer(), "abY\n");
    // Multibyte chars move the caret by one char, never into the
    // middle of a code point.
    let mut wide = AppState::new();
    wide.composer_type('中');
    wide.composer_type('x');
    assert_eq!(wide.composer_caret(), 2);
    wide.caret_left();
    assert!(wide.composer_backspace());
    assert_eq!(wide.composer(), "x");
    assert_eq!(wide.composer_caret(), 0);
    // Recall parks the caret at the end; taking the draft resets it.
    wide.record_submitted("hello");
    assert!(wide.recall_prev());
    assert_eq!(wide.composer_caret(), 5);
    wide.caret_left();
    assert_eq!(wide.composer_take(), "hello");
    assert_eq!(wide.composer_caret(), 0);
}
#[test]
fn composer_type_rejects_control_and_bidi_chars_directly() {
    let mut state = AppState::new();
    for rejected in [
        '\x1b', '\n', '\r', '\t', '\x07', '\u{202E}', '\u{2066}', '\u{200E}', '\u{061C}',
    ] {
        state.composer_type(rejected);
    }
    assert_eq!(state.composer(), "", "raw controls never enter the draft");
    state.composer_type('a');
    state.composer_newline();
    state.composer_type('é');
    assert_eq!(state.composer(), "a\né");
}
