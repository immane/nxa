#[test]
fn empty_composer_hints_insert_keys_only_in_normal_mode() {
    let (mut state, mut terminal) = harness(100, 24);
    draw(&mut state, &mut terminal, Focus::Viewport);
    assert!(screen(&terminal).contains("Type i / o to edit · : commands"));
    draw(&mut state, &mut terminal, Focus::Composer);
    assert!(!screen(&terminal).contains("Type i / o to edit"));
    assert!(screen(&terminal).contains("Type a task or ask a question · @ project files"));
    assert!(!screen(&terminal).contains(": commands"));
    state.composer_type('x');
    draw(&mut state, &mut terminal, Focus::Viewport);
    assert!(!screen(&terminal).contains("Type i / o to edit"));
    assert!(screen(&terminal).contains('x'));
}

#[test]
fn parked_approval_explains_how_to_restore_focus() {
    let (mut state, mut terminal) = harness(100, 30);
    started(&mut state, 0);
    assert!(state.apply_event(&approval_event(1, "run tool", "project")));
    draw(&mut state, &mut terminal, Focus::Viewport);
    assert!(screen(&terminal).contains("approval unfocused · Tab to focus"));
    draw(&mut state, &mut terminal, Focus::Composer);
    assert!(screen(&terminal).contains("approval unfocused · Esc then Tab to focus"));
    draw(&mut state, &mut terminal, Focus::ApprovalCard);
    assert!(screen(&terminal).contains("approval required"));
}

#[test]
fn frames_never_duplicate_the_composer_text_or_leave_stale_draft() {
    // Two consecutive frames through one backend (which keeps cells the
    // new frame never repaints, like a real terminal): a draft frame,
    // then submitted-and-cleared. The draft must vanish completely and
    // the empty-draft placeholder must appear exactly once.
    for (width, height) in [(80u16, 24u16), (100, 30), (120, 40)] {
        let (mut state, mut terminal) = harness(width, height);
        for char in "\u{7528}\u{8868}\u{683c}\u{5217}\u{51fa}\u{6765}".chars() {
            state.composer_type(char);
        }
        draw(&mut state, &mut terminal, Focus::Composer);
        assert_eq!(
            state.composer_take(),
            "\u{7528}\u{8868}\u{683c}\u{5217}\u{51fa}\u{6765}"
        );
        state.notice("run r1 finished: Completed");
        draw(&mut state, &mut terminal, Focus::Composer);
        let rows: Vec<String> = screen(&terminal).lines().map(str::to_owned).collect();
        let boxes = rows
            .iter()
            .filter(|row| row.contains("composer (fixed)"))
            .count();
        assert_eq!(boxes, 1, "one composer box at {width}x{height}: {rows:?}");
        let placeholders = rows
            .iter()
            .filter(|row| row.contains("Type a task"))
            .count();
        assert_eq!(
            placeholders, 1,
            "placeholder exactly once at {width}x{height}: {rows:?}"
        );
        assert!(
            !rows.iter().any(|row| row.contains("\u{7528}\u{8868}")),
            "no stale draft cells at {width}x{height}: {rows:?}"
        );
        assert!(
            rows[height as usize - 1].contains(concat!("v", env!("CARGO_PKG_VERSION"))),
            "footer pinned last at {width}x{height}: {rows:?}"
        );
    }
}
use super::*;
use nxa_core::{
    ApprovalId, ApprovalNotice, CallId, EventPayload, RequestId, RunEvent, SessionId,
    ToolStartedInfo,
};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use std::time::Duration;

fn harness(width: u16, height: u16) -> (AppState, Terminal<TestBackend>) {
    let backend = TestBackend::new(width, height);
    let terminal = Terminal::new(backend).expect("test terminal builds");
    (AppState::new(), terminal)
}

#[test]
fn semantic_theme_colors_and_composer_geometry_are_configurable() {
    let (mut state, mut terminal) = harness(100, 30);
    let mut settings = nxa_config::TuiSettings::default();
    settings.theme.foreground = "#123456".into();
    settings.theme.background = "index:17".into();
    settings.theme.accent = "magenta".into();
    settings.theme.user_title = "index:200".into();
    settings.theme.markdown_code = "blue".into();
    settings.display.composer_max_rows = 2;
    state.set_settings(settings).unwrap();
    state.record_submitted("body");
    for ch in "one\ntwo\nthree\nfour".chars() {
        if ch == '\n' {
            state.composer_newline();
        } else {
            state.composer_type(ch);
        }
    }
    draw(&mut state, &mut terminal, Focus::Composer);
    assert_eq!(state.pointer_geometry().composer_rows, 2);
    let buffer = terminal.backend().buffer();
    assert_eq!(buffer.get(99, 29).bg, Color::Indexed(17));
    assert!(
        buffer
            .content
            .iter()
            .any(|cell| cell.fg == Color::Indexed(200))
    );
    assert!(
        buffer
            .content
            .iter()
            .any(|cell| cell.fg == Color::Rgb(18, 52, 86))
    );
    assert!(buffer.content.iter().any(|cell| cell.fg == Color::Magenta));
    let styled = markdown_style_with_theme(MdStyle::CODE, &state.settings().theme);
    assert_eq!(styled.fg, Some(Color::Blue));
}

#[test]
fn modal_background_is_configurable() {
    let (mut state, mut terminal) = harness(80, 24);
    let mut settings = nxa_config::TuiSettings::default();
    settings.theme.modal_background = "index:42".into();
    state.set_settings(settings).unwrap();
    state.open_help();
    draw(&mut state, &mut terminal, Focus::Composer);
    assert!(
        terminal
            .backend()
            .buffer()
            .content
            .iter()
            .any(|cell| cell.bg == Color::Indexed(42))
    );
}

#[test]
fn picker_window_and_page_step_share_configured_and_clipped_geometry() {
    let (mut state, mut terminal) = harness(80, 24);
    let mut settings = nxa_config::TuiSettings::default();
    settings.display.picker_visible_rows = 3;
    state.set_settings(settings.clone()).unwrap();
    state.open_model_picker(
        (0..20)
            .map(|index| crate::state::ModelChoice {
                id: format!("model-{index:02}"),
                provider: "provider".into(),
            })
            .collect(),
    );
    draw(&mut state, &mut terminal, Focus::Composer);
    assert_eq!(state.picker_page_rows(), 3);
    let text = screen(&terminal);
    assert!(text.contains("model-02"));
    assert!(!text.contains("model-03"));
    settings.display.picker_visible_rows = 100;
    state.set_settings(settings).unwrap();
    let area = Rect::new(0, 0, 80, 8);
    let mut buffer = Buffer::empty(area);
    render(&mut state, area, &mut buffer, Focus::Composer);
    assert_eq!(state.picker_page_rows(), 3);
}

fn screen(terminal: &Terminal<TestBackend>) -> String {
    let buffer = terminal.backend().buffer();
    let mut rows = Vec::new();
    for y in 0..buffer.area.height {
        let mut row = String::new();
        for x in 0..buffer.area.width {
            row.push_str(buffer.get(x, y).symbol());
        }
        rows.push(row);
    }
    rows.join("\n")
}

#[test]
fn entry_titles_are_colored_without_tinting_bodies_or_losing_selection() {
    use nxa_core::{
        AssistantText, EffectState, Evidence, ExecutionStatus, RunId, ToolFinishedInfo,
        ToolOutcome, TurnId,
    };
    let mut state = AppState::new();
    state.notice("plain system body");
    state.record_submitted("plain user body");
    let session = SessionId::new("color-session").unwrap();
    let run = RunId::new("color-run").unwrap();
    state.apply_event(&RunEvent::new(
        session.clone(),
        run.clone(),
        0,
        EventPayload::RunStarted {
            request: RequestId::new("color-request").unwrap(),
        },
    ));
    state.apply_event(&RunEvent::new(
        session.clone(),
        run.clone(),
        1,
        EventPayload::AssistantTextDelta(
            AssistantText::new(
                TurnId::new("color-turn").unwrap(),
                "text",
                "plain assistant body",
            )
            .unwrap(),
        ),
    ));
    state.apply_event(&RunEvent::new(
        session,
        run,
        2,
        EventPayload::ToolFinished(ToolFinishedInfo {
            call: CallId::new("color-call").unwrap(),
            outcome: ToolOutcome::new(
                ExecutionStatus::Succeeded,
                EffectState::KnownNotApplied,
                Evidence::HostObserved,
                "plain tool body",
                false,
            )
            .unwrap(),
        }),
    ));
    let area = Rect::new(0, 0, 65, 35);
    let mut buffer = Buffer::empty(area);
    render_body(&mut state, area, &mut buffer);
    let view = state.visible_lines(state.viewport_width(), state.viewport_height());
    let geo = state.pointer_geometry();
    let mut kinds = Vec::new();
    for (row, kind) in view.titles.iter().enumerate() {
        let cell = buffer.get(0, geo.content_offset as u16 + row as u16);
        if let Some(kind) = kind {
            assert_eq!(cell.fg, entry_title_style(*kind).fg.unwrap());
            kinds.push(*kind);
        } else if !view.lines[row].is_empty() {
            assert_eq!(
                cell.fg,
                Color::Reset,
                "title color must not bleed into body indentation"
            );
        }
    }
    for kind in [
        EntryKind::User,
        EntryKind::Assistant,
        EntryKind::Tool,
        EntryKind::System,
    ] {
        assert!(kinds.contains(&kind));
    }
    let row = view
        .titles
        .iter()
        .position(|kind| *kind == Some(EntryKind::Tool))
        .unwrap();
    state.begin_body_selection(row, 0);
    state.extend_body_selection(row, 4);
    render_body(&mut state, area, &mut buffer);
    let cell = buffer.get(
        0,
        state.pointer_geometry().content_offset as u16 + row as u16,
    );
    assert_eq!(cell.fg, Color::Yellow);
    assert!(cell.modifier.contains(Modifier::REVERSED));
    state.scroll_up(4);
    render_body(
        &mut state,
        Rect::new(0, 0, 25, 12),
        &mut Buffer::empty(Rect::new(0, 0, 25, 12)),
    );
    let sliced = state.visible_lines(state.viewport_width(), state.viewport_height());
    assert_eq!(sliced.titles.len(), sliced.lines.len());
    assert_eq!(sliced.styles.len(), sliced.lines.len());
}

#[test]
fn selected_runs_union_onto_existing_styles_without_gaps() {
    use crate::markdown::MdStyle;
    let runs = vec![
        StyledRun {
            start: 0,
            len: 4,
            style: MdStyle::BOLD,
        },
        StyledRun {
            start: 7,
            len: 3,
            style: MdStyle::PLAIN,
        },
    ];
    let merged = merge_selected(&runs, 2, 6);
    assert_eq!(
        merged,
        vec![
            StyledRun {
                start: 0,
                len: 2,
                style: MdStyle::BOLD
            },
            StyledRun {
                start: 2,
                len: 2,
                style: MdStyle::BOLD.union(MdStyle::SELECTED)
            },
            StyledRun {
                start: 4,
                len: 3,
                style: MdStyle::SELECTED
            },
            StyledRun {
                start: 7,
                len: 1,
                style: MdStyle::PLAIN.union(MdStyle::SELECTED)
            },
            StyledRun {
                start: 8,
                len: 2,
                style: MdStyle::PLAIN
            },
        ],
        "straddling heads survive, gaps highlight plain"
    );
}

#[test]
fn selected_style_maps_to_reversed_video() {
    use crate::markdown::MdStyle;
    let line = styled_line(
        "ab",
        &[StyledRun {
            start: 0,
            len: 2,
            style: MdStyle::SELECTED,
        }],
    );
    assert_eq!(line.spans.len(), 1);
    assert_eq!(line.spans[0].style.add_modifier, Modifier::REVERSED);
}

#[test]
fn composer_selection_highlights_and_parks_the_caret_at_the_head() {
    let line = composer_selected_line("hello", 1, 3, true);
    let content: String = line
        .spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect();
    assert_eq!(content, ["hell", "\u{258a}", "o"].concat());
    let marked: String = line.spans[1..4]
        .iter()
        .map(|span| span.content.as_ref())
        .collect();
    assert_eq!(marked, "ell");
    assert!(
        line.spans[1..4]
            .iter()
            .all(|span| span.style.add_modifier == Modifier::REVERSED),
        "every selected char reverses"
    );
    let plain = composer_selected_line("hello", 1, 3, false);
    let flat: String = plain
        .spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect();
    assert_eq!(flat, "hello");
}

#[test]
fn styled_line_splits_runs_without_changing_text() {
    let plain = styled_line("hello", &[]);
    assert_eq!(plain.spans.len(), 1);
    assert_eq!(plain.spans[0].content, "hello");

    let styled = styled_line(
        "  a bold word",
        &[StyledRun {
            start: 4,
            len: 4,
            style: MdStyle::BOLD,
        }],
    );
    let content: String = styled
        .spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect();
    assert_eq!(content, "  a bold word", "gaps stay, text is unchanged");
    assert_eq!(styled.spans.len(), 3);
    assert_eq!(styled.spans[1].content, "bold");
    assert_eq!(
        styled.spans[1].style.add_modifier,
        Modifier::BOLD,
        "the bold run maps to the bold modifier"
    );
    assert_eq!(styled.spans[0].style, Style::default());
    assert_eq!(styled.spans[2].style, Style::default());
}

#[test]
fn styled_line_keeps_multibyte_runs_on_char_boundaries() {
    let styled = styled_line(
        "日本語 bold",
        &[StyledRun {
            start: 4,
            len: 4,
            style: MdStyle::CODE,
        }],
    );
    let content: String = styled
        .spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect();
    assert_eq!(content, "日本語 bold");
    assert_eq!(styled.spans[1].content, "bold");
    assert_eq!(styled.spans[1].style.fg, Some(Color::Yellow));
}

fn draw(state: &mut AppState, terminal: &mut Terminal<TestBackend>, focus: Focus) {
    terminal
        .draw(|frame| render(state, frame.size(), frame.buffer_mut(), focus))
        .expect("test draw succeeds");
}

fn started(state: &mut AppState, seq: u64) {
    let event = RunEvent::new(
        SessionId::new("sess-1").expect("valid"),
        nxa_core::RunId::new("run-1").expect("valid"),
        seq,
        EventPayload::RunStarted {
            request: RequestId::new("req-1").expect("valid"),
        },
    );
    assert!(state.apply_event(&event));
}

fn text_event(seq: u64, text: &str) -> RunEvent {
    use nxa_core::{AssistantText, TurnId};
    RunEvent::new(
        SessionId::new("sess-1").expect("valid"),
        nxa_core::RunId::new("run-1").expect("valid"),
        seq,
        EventPayload::AssistantTextDelta(
            AssistantText::new(TurnId::new("t1-0").expect("valid"), "item-0", text)
                .expect("fragment builds"),
        ),
    )
}

fn approval_event(seq: u64, summary: &str, scope: &str) -> RunEvent {
    let notice = ApprovalNotice::new(
        ApprovalId::new("a1-0").expect("valid"),
        CallId::new("c1-0").expect("valid"),
        summary,
        scope,
        Duration::from_secs(120),
    )
    .expect("notice builds");
    RunEvent::new(
        SessionId::new("sess-1").expect("valid"),
        nxa_core::RunId::new("run-1").expect("valid"),
        seq,
        EventPayload::ApprovalRequired(notice),
    )
}

#[test]
fn initial_frame_keeps_composer_and_footer_visible() {
    let (mut state, mut terminal) = harness(80, 24);
    draw(&mut state, &mut terminal, Focus::Composer);
    let frame = screen(&terminal);
    assert!(frame.contains("nxa-tui"), "header present");
    assert!(frame.contains("composer (fixed)"), "fixed composer present");
    assert!(
        frame.contains(concat!("v", env!("CARGO_PKG_VERSION"))),
        "footer present"
    );
    assert!(frame.contains("no run"), "accurate not-ready state");
}

#[test]
fn approval_card_shows_exact_operation_and_choices() {
    let (mut state, mut terminal) = harness(80, 24);
    started(&mut state, 0);
    assert!(state.apply_event(&approval_event(1, "run tool host_write", "project scope")));
    draw(&mut state, &mut terminal, Focus::ApprovalCard);
    let frame = screen(&terminal);
    assert!(frame.contains("approval required"), "card is shown");
    assert!(
        frame.contains("run tool host_write"),
        "exact operation shown"
    );
    assert!(frame.contains("project scope"), "affected scope shown");
    assert!(frame.contains("c1-0"), "bound call shown");
    assert!(frame.contains("[a] allow once"), "allow-once offered");
    assert!(frame.contains("[d] deny"), "deny offered");
    assert!(
        !frame.to_lowercase().contains("always"),
        "no always-approve row"
    );
    let geometry = state.approval_geometry().expect("geometry recorded");
    assert!(!geometry.clipped, "card fits the frame");
    assert!(
        state.approval_decision_allowed(),
        "fully visible card may be decided"
    );
    assert!(
        frame.contains(concat!("v", env!("CARGO_PKG_VERSION"))),
        "footer remains present"
    );
}

#[test]
fn footer_and_titles_name_the_inspect_key_for_a_pending_approval() {
    let (mut state, mut terminal) = harness(120, 24);
    started(&mut state, 0);
    draw(&mut state, &mut terminal, Focus::ApprovalCard);
    assert!(screen(&terminal).contains(concat!("v", env!("CARGO_PKG_VERSION"))));
    assert!(state.apply_event(&approval_event(1, "run tool host_write", "project scope")));
    draw(&mut state, &mut terminal, Focus::ApprovalCard);
    let compact = screen(&terminal);
    assert!(
        compact.contains(concat!("v", env!("CARGO_PKG_VERSION"))),
        "minimal footer stays visible"
    );
    state.inspect_approval();
    draw(&mut state, &mut terminal, Focus::ApprovalCard);
    let expanded = screen(&terminal);
    assert!(
        expanded.contains("approval detail"),
        "expanded detail remains visible"
    );
}

#[test]
fn approval_card_shows_the_exact_arguments_preview_when_attached() {
    let (mut state, mut terminal) = harness(80, 24);
    started(&mut state, 0);
    let notice = ApprovalNotice::new(
        ApprovalId::new("a1-0").expect("valid"),
        CallId::new("c1-0").expect("valid"),
        "run tool host_write",
        "project scope",
        Duration::from_secs(120),
    )
    .expect("notice builds")
    .with_args_preview("path=src/main.rs")
    .expect("preview builds");
    let event = RunEvent::new(
        SessionId::new("sess-1").expect("valid"),
        nxa_core::RunId::new("run-1").expect("valid"),
        1,
        EventPayload::ApprovalRequired(notice),
    );
    assert!(state.apply_event(&event));
    draw(&mut state, &mut terminal, Focus::ApprovalCard);
    let frame = screen(&terminal);
    assert!(frame.contains("args: path=src/main.rs"), "preview shown");
    assert!(!state.approval_detail_truncated());
    assert!(state.approval_decision_allowed());
}

#[test]
fn clipped_approval_card_hides_decisions_and_locks_the_gate() {
    let (mut state, mut terminal) = harness(48, 16);
    started(&mut state, 0);
    let summary = "s".repeat(900);
    let scope = "c".repeat(900);
    assert!(state.apply_event(&approval_event(1, &summary, &scope)));
    draw(&mut state, &mut terminal, Focus::ApprovalCard);
    let frame = screen(&terminal);
    let geometry = state.approval_geometry().expect("geometry recorded");
    assert!(geometry.clipped, "long detail does not fit");
    assert!(
        !state.approval_decision_allowed(),
        "clipped card cannot be approved"
    );
    assert!(frame.contains("detail clipped"), "clip is explicit");
    assert!(
        frame.contains(concat!("v", env!("CARGO_PKG_VERSION"))),
        "footer remains visible"
    );
    assert!(
        !frame.contains("[a] allow once"),
        "no decision affordance on a clipped card"
    );
    // Opening the expanded detail is not a grant: the hidden rows must
    // actually be rendered, from the first row to the last.
    state.inspect_approval();
    draw(&mut state, &mut terminal, Focus::ApprovalCard);
    assert!(state.approval_detail_open(), "expanded detail is shown");
    assert!(
        !state.approval_decision_allowed(),
        "opening the detail view does not unlock the gate"
    );
    let expanded = screen(&terminal);
    assert!(
        expanded.contains("approval detail"),
        "detail view is titled"
    );
    assert!(
        expanded.contains("[d] deny"),
        "deny stays reachable while inspecting"
    );
    let mut steps = 0;
    while !state.approval_detail_seen_all() && steps < 256 {
        state.approval_detail_page(1);
        draw(&mut state, &mut terminal, Focus::ApprovalCard);
        steps += 1;
    }
    assert!(state.approval_detail_seen_all(), "every row was rendered");
    assert!(
        state.approval_decision_allowed(),
        "deliberate full inspection unlocks the same live identity"
    );
    let inspected = screen(&terminal);
    assert!(
        inspected.contains("[a] allow once"),
        "allow-once appears only after the full detail was seen"
    );
}

#[test]
fn large_composer_does_not_hide_or_falsely_measure_approval_detail() {
    let (mut state, mut terminal) = harness(60, 24);
    let mut settings = nxa_config::TuiSettings::default();
    settings.display.composer_max_rows = 100;
    state.set_settings(settings).unwrap();
    for _ in 0..19 {
        state.composer_type('x');
        state.composer_newline();
    }
    started(&mut state, 0);
    assert!(state.apply_event(&approval_event(1, &"s".repeat(500), "project scope")));
    let area = Rect::new(0, 0, 60, 24);
    let requested = approval_layout(
        state.pending_approval().unwrap(),
        Some("run-1"),
        None,
        area,
        19,
        false,
        0,
    );
    assert_eq!(
        split(area, 19, requested.rows).approval.unwrap().height,
        requested.rows
    );
    draw(&mut state, &mut terminal, Focus::ApprovalCard);
    assert!(screen(&terminal).contains("approval required"));
    assert!(!state.approval_decision_allowed());
    state.inspect_approval();
    draw(&mut state, &mut terminal, Focus::ApprovalCard);
    assert!(screen(&terminal).contains("approval detail"));
    assert!(!state.approval_decision_allowed());
    for _ in 0..256 {
        if state.approval_detail_seen_all() {
            break;
        }
        state.approval_detail_page(1);
        draw(&mut state, &mut terminal, Focus::ApprovalCard);
    }
    assert!(state.approval_detail_seen_all());
    assert!(state.approval_decision_allowed());
}

#[test]
fn long_operation_detail_is_readable_in_the_expanded_view() {
    let (mut state, mut terminal) = harness(60, 18);
    started(&mut state, 0);
    let summary = format!("deploy {} to production", "very-long-segment-".repeat(40));
    assert!(state.apply_event(&approval_event(1, &summary, "project scope")));
    state.inspect_approval();
    draw(&mut state, &mut terminal, Focus::ApprovalCard);
    let frame = screen(&terminal);
    assert!(frame.contains("approval detail"), "expanded view rendered");
    assert!(
        frame.contains("operation: deploy"),
        "operation detail stays readable"
    );
    assert!(
        frame.contains("PgUp/PgDn"),
        "scroll indicator names the keys"
    );
    assert!(frame.contains("i/esc close"), "expanded title names close");
    assert!(!state.approval_decision_allowed());
}

#[test]
fn empty_conversation_shows_the_left_aligned_banner() {
    let (mut state, mut terminal) = harness(100, 30);
    assert_eq!(state.entry_count(), 0, "a fresh view is empty");
    draw(&mut state, &mut terminal, Focus::Composer);
    let frame = screen(&terminal);
    assert!(frame.contains("██        ████████"), "banner present");
    assert!(frame.contains("nxa dev"), "subtitle present");
    let row = frame
        .lines()
        .find(|row| row.contains("██        ████████"))
        .expect("banner row");
    assert!(row.starts_with("██"), "banner is left-aligned: {row:?}");
}

#[test]
fn scaled_banner_fits_a_narrow_terminal() {
    let (mut state, mut terminal) = harness(50, 20);
    draw(&mut state, &mut terminal, Focus::Composer);
    let frame = screen(&terminal);
    assert!(
        frame.contains("██        ████████"),
        "scaled banner present"
    );
    assert!(frame.contains("nxa dev"), "subtitle present");
}

#[test]
fn empty_conversation_falls_back_to_the_wordmark_on_small_frames() {
    // 43 cells is below the 44-cell banner width; 48 no longer exercises
    // the fallback after the banner was narrowed.
    for (width, height) in [(40, 10), (100, 8), (43, 30)] {
        let (mut state, mut terminal) = harness(width, height);
        draw(&mut state, &mut terminal, Focus::Composer);
        let frame = screen(&terminal);
        assert!(frame.contains("nxa"), "wordmark present");
        assert!(
            !frame.contains("██        ████████"),
            "no clipped banner at {width}x{height}"
        );
    }
}

#[test]
fn welcome_banner_uses_the_preview_chevron_color() {
    let (mut state, mut terminal) = harness(50, 20);
    draw(&mut state, &mut terminal, Focus::Composer);
    let green = Color::Rgb(57, 255, 136);
    assert!(
        terminal
            .backend()
            .buffer()
            .content
            .iter()
            .any(|cell| cell.symbol() == "█" && cell.fg == green),
        "chevron cells use the preview truecolor"
    );
}

#[test]
fn the_first_messages_share_the_body_with_the_hero() {
    let (mut state, mut terminal) = harness(100, 30);
    draw(&mut state, &mut terminal, Focus::Composer);
    assert!(
        screen(&terminal).contains("██        ████████"),
        "banner first"
    );
    state.record_submitted("hello");
    draw(&mut state, &mut terminal, Focus::Composer);
    let frame = screen(&terminal);
    assert!(
        frame.contains("██        ████████"),
        "hero stays while content fits"
    );
    assert!(frame.contains("hello"), "the message stays");
    for index in 0..30 {
        state.record_submitted(&format!("message number {index}"));
    }
    draw(&mut state, &mut terminal, Focus::Composer);
    let crowded = screen(&terminal);
    assert!(
        !crowded.contains("██        ████████"),
        "the hero yields every row once history overflows"
    );
    assert!(
        crowded.contains("presentation-truncated"),
        "overflow is marked, not clipped silently"
    );
}

#[test]
fn truncation_indicator_marks_the_presentation_bound() {
    let (mut state, mut terminal) = harness(40, 12);
    started(&mut state, 0);
    for index in 0..20 {
        state.record_submitted(&format!("message number {index}"));
    }
    draw(&mut state, &mut terminal, Focus::Viewport);
    let frame = screen(&terminal);
    assert!(frame.contains("presentation-truncated"), "truncation shown");
    assert!(frame.contains("message number 19"), "tail stays visible");
}

#[test]
fn scrollbar_thumb_reaches_the_ends_of_its_track() {
    let (mut state, mut terminal) = harness(40, 14);
    started(&mut state, 0);
    for index in 0..30 {
        state.record_submitted(&format!("message number {index}"));
    }
    let body_rows = |terminal: &Terminal<TestBackend>| {
        let frame = screen(terminal);
        let rows: Vec<String> = frame.lines().map(str::to_owned).collect();
        let composer_top = rows
            .iter()
            .position(|row| row.contains("composer (fixed)"))
            .expect("composer border is visible");
        rows[1..composer_top].to_vec()
    };
    draw(&mut state, &mut terminal, Focus::Viewport);
    let body = body_rows(&terminal);
    assert!(
        body.last().is_some_and(|row| row.contains('▐')),
        "at the live tail the thumb sits on the last body row: {body:?}"
    );
    state.scroll_landmark(crate::state::ViewportLandmark::Top);
    draw(&mut state, &mut terminal, Focus::Viewport);
    let body = body_rows(&terminal);
    assert!(
        body.first().is_some_and(|row| row.contains('▐')),
        "at the history top the thumb sits on the first body row: {body:?}"
    );
}

#[test]
fn wrapping_respects_frame_width_and_indentation() {
    let (mut state, mut terminal) = harness(30, 14);
    started(&mut state, 0);
    let long = "word ".repeat(40);
    assert!(state.apply_event(&text_event(1, &long)));
    draw(&mut state, &mut terminal, Focus::Viewport);
    let frame = screen(&terminal);
    for row in frame.lines() {
        assert!(
            row.chars().count() <= 30,
            "no row exceeds the frame width: {row:?}"
        );
    }
    let view = state.visible_lines(30, 20);
    assert!(
        view.lines.iter().all(|line| line.chars().count() <= 30),
        "presentation lines fit the available width"
    );
    assert!(
        view.lines.iter().any(|line| line.starts_with("  word")),
        "body continuation keeps the two-space indent"
    );
}

#[test]
fn page_scroll_persists_across_redraws() {
    let (mut state, mut terminal) = harness(40, 12);
    started(&mut state, 0);
    for index in 0..30 {
        state.record_submitted(&format!("entry {index}"));
    }
    draw(&mut state, &mut terminal, Focus::Viewport);
    assert!(screen(&terminal).contains("entry 29"), "tail first");
    state.scroll_up(state.viewport_height());
    draw(&mut state, &mut terminal, Focus::Viewport);
    assert!(state.scrollback() > 0, "page position survives the redraw");
    let scrolled = screen(&terminal);
    // Three rows per entry (title, body, separator) with a six-row
    // page: the window sits on entries 26-27.
    assert!(scrolled.contains("entry 26"), "older content is visible");
    assert!(!scrolled.contains("entry 29"), "tail moved out of view");
    draw(&mut state, &mut terminal, Focus::Viewport);
    assert_eq!(scrolled, screen(&terminal), "no drift between frames");
}

#[test]
fn untrusted_output_cannot_inject_control_sequences() {
    let (mut state, mut terminal) = harness(80, 24);
    started(&mut state, 0);
    assert!(state.apply_event(&text_event(1, "x\x1b[2Jy")));
    draw(&mut state, &mut terminal, Focus::Viewport);
    let frame = screen(&terminal);
    assert!(!frame.contains('\x1b'), "no raw escape reaches the frame");
}

#[test]
fn hostile_titles_stay_sanitized_and_bounded_on_screen() {
    use crate::state::MAX_TITLE_BYTES;
    let (mut state, mut terminal) = harness(80, 24);
    started(&mut state, 0);
    let event = RunEvent::new(
        SessionId::new("sess-1").expect("valid"),
        nxa_core::RunId::new("run-1").expect("valid"),
        1,
        EventPayload::ToolCallPreview {
            item_key: format!("\x1b[2J{}", "t".repeat(MAX_TITLE_BYTES * 8)),
        },
    );
    assert!(state.apply_event(&event));
    draw(&mut state, &mut terminal, Focus::Viewport);
    let frame = screen(&terminal);
    assert!(!frame.contains('\x1b'), "title cannot inject escapes");
}

#[test]
fn tool_execution_footer_animates_between_tick_frames() {
    let (mut state, mut terminal) = harness(100, 16);
    started(&mut state, 0);
    let tool_started = RunEvent::new(
        SessionId::new("sess-1").expect("valid"),
        nxa_core::RunId::new("run-1").expect("valid"),
        1,
        EventPayload::ToolStarted(ToolStartedInfo {
            call: CallId::new("call-1").expect("valid"),
            tool: nxa_core::ToolId::new("host_read", nxa_core::M0_REVISION).unwrap(),
            args_preview: None,
        }),
    );
    assert!(state.apply_event(&tool_started));
    draw(&mut state, &mut terminal, Focus::Viewport);
    let frame = screen(&terminal);
    assert!(!frame.lines().next().unwrap().contains("executing tool"));
    assert!(frame.lines().last().unwrap().contains("⠋ executing tool"));

    assert!(state.tick_tool_animation());
    draw(&mut state, &mut terminal, Focus::Viewport);
    assert!(
        screen(&terminal)
            .lines()
            .last()
            .unwrap()
            .contains("⠙ executing tool")
    );
}
