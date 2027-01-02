//! Coverage for the renderer's private layout arithmetic.
//!
//! The public tests observe only whole frames. These tests reach the
//! private functions directly so each invariant is pinned on its own: the
//! reserved-chrome constants, the region split, the wrap-budget interaction
//! between the detail fields and the clip warning, the exact detail-field
//! text, the compact and expanded layout accounting, and the per-widget
//! title, hint, and style choices. Everything is a plain function over
//! fixed `Rect` and `PendingApprovalCard` values: no terminal, no clock, no
//! threads, no I/O.

use super::*;
use crate::state::MAX_TITLE_BYTES;
use nxa_core::{
    ApprovalId, ApprovalNotice, AssistantText, CallId, EventPayload, RequestId, RunEvent, RunId,
    SessionId, TurnId,
};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use std::time::Duration;

fn card(summary: &str, scope: &str) -> PendingApprovalCard {
    PendingApprovalCard {
        approval: ApprovalId::new("a1-0").expect("valid"),
        call: CallId::new("c1-0").expect("valid"),
        summary: summary.to_owned(),
        scope_summary: scope.to_owned(),
        expires_at_elapsed: Duration::from_secs(120),
    }
}

/// Reads a buffer as text rows, one string per frame row.
fn text_rows(buffer: &Buffer) -> Vec<String> {
    (0..buffer.area.height)
        .map(|y| {
            (0..buffer.area.width)
                .map(|x| buffer.get(x, y).symbol())
                .collect()
        })
        .collect()
}

/// Renders one region with the matching private renderer and returns the
/// text rows, so a single widget can be inspected without a full frame.
fn rows_of(area: Rect, draw: impl FnOnce(&mut Buffer)) -> Vec<String> {
    let mut buffer = Buffer::empty(area);
    draw(&mut buffer);
    text_rows(&buffer)
}

fn row_holding(rows: &[String], needle: &str) -> Option<usize> {
    rows.iter().position(|row| row.contains(needle))
}

fn started(seq: u64) -> RunEvent {
    RunEvent::new(
        SessionId::new("sess-1").expect("valid"),
        RunId::new("run-1").expect("valid"),
        seq,
        EventPayload::RunStarted {
            request: RequestId::new("req-1").expect("valid"),
        },
    )
}

fn text(seq: u64, body: &str) -> RunEvent {
    RunEvent::new(
        SessionId::new("sess-1").expect("valid"),
        RunId::new("run-1").expect("valid"),
        seq,
        EventPayload::AssistantTextDelta(
            AssistantText::new(TurnId::new("t1-0").expect("valid"), "item-0", body)
                .expect("fragment builds"),
        ),
    )
}

fn approval(seq: u64, summary: &str, scope: &str) -> RunEvent {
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
        RunId::new("run-1").expect("valid"),
        seq,
        EventPayload::ApprovalRequired(notice),
    )
}

#[test]
fn the_reserved_chrome_constants_are_pinned() {
    assert_eq!(MIN_WIDTH, 20);
    assert_eq!(CHROME_LINES, 4);
    assert_eq!(MAX_COMPOSER_BODY, 5);
    assert_eq!(APPROVAL_MIN_ROWS, 3);
    assert_eq!(
        APPROVAL_LOCK,
        "[!] detail clipped: press [i] to inspect before deciding"
    );
}

#[test]
fn split_reserves_the_fixed_chrome_and_hands_the_rest_to_the_body() {
    for (height, composer_body, approval_rows) in [
        (24u16, 1u16, 0u16),
        (24, MAX_COMPOSER_BODY, 0),
        (24, 1, 6),
        (16, 3, 4),
        (10, MAX_COMPOSER_BODY, 0),
    ] {
        let area = Rect::new(0, 0, 40, height);
        let regions = split(area, composer_body, approval_rows);
        assert_eq!(regions.header.height, 1, "the header is one row");
        assert_eq!(regions.footer.height, 1, "the footer is one row");
        assert_eq!(
            regions.composer.height,
            composer_body + 2,
            "the composer is its body plus two border rows"
        );
        assert_eq!(
            regions.approval.map(|rect| rect.height),
            if approval_rows == 0 {
                None
            } else {
                Some(approval_rows)
            },
            "the card region exists exactly when rows were measured for it"
        );
        // The regions tile the frame exactly once, top to bottom, at full
        // width, with no gap and no overlap.
        let total = regions.header.height
            + regions.body.height
            + regions.approval.map_or(0, |rect| rect.height)
            + regions.composer.height
            + regions.footer.height;
        assert_eq!(total, height, "{height} rows must be fully allocated");
        assert_eq!(regions.header.y, 0);
        assert_eq!(regions.body.y, 1);
        let after_body = regions.body.y + regions.body.height;
        let after_card = after_body + regions.approval.map_or(0, |rect| rect.height);
        assert_eq!(regions.composer.y, after_card);
        assert_eq!(
            regions.footer.y,
            regions.composer.y + regions.composer.height
        );
        assert_eq!(regions.footer.y + 1, height, "the footer ends the frame");
        for rect in [
            regions.header,
            regions.body,
            regions.composer,
            regions.footer,
        ] {
            assert_eq!(rect.x, 0, "every region spans the full width");
            assert_eq!(rect.width, area.width);
        }
    }
}

#[test]
fn push_wrapped_chunks_by_char_and_honours_an_absolute_row_budget() {
    let mut out = Vec::new();
    push_wrapped("abcdefgh", 3, usize::MAX, &mut out);
    assert_eq!(out, vec!["abc", "def", "gh"]);
    // A zero budget materializes nothing, not even an empty line.
    let mut out = Vec::new();
    push_wrapped("abc", 3, 0, &mut out);
    assert!(out.is_empty());
    // An empty line still occupies one row, so a blank field is not lost.
    let mut out = Vec::new();
    push_wrapped("", 3, 2, &mut out);
    assert_eq!(out, vec![String::new()]);
    // A zero width degrades to one character per row instead of dividing.
    let mut out = Vec::new();
    push_wrapped("ab", 0, usize::MAX, &mut out);
    assert_eq!(out, vec!["a", "b"]);
    // Chunks are cut by character, never by byte, so no grapheme is split.
    let mut out = Vec::new();
    push_wrapped("héllo", 2, usize::MAX, &mut out);
    assert_eq!(out, vec!["hé", "ll", "o"]);
    // The budget is absolute against the rows already present, so a later
    // call cannot push past it, and a call that would fill the budget stops
    // as soon as it is reached.
    let mut out = Vec::new();
    push_wrapped("abcdefgh", 3, 2, &mut out);
    assert_eq!(out, vec!["abc", "def"]);
    push_wrapped("zz", 3, 2, &mut out);
    assert_eq!(out, vec!["abc", "def"], "the budget is absolute");
    let mut out = vec!["kept".to_owned()];
    push_wrapped("abcdefgh", 3, 3, &mut out);
    assert_eq!(
        out,
        vec!["kept", "abc", "def"],
        "the budget counts prior rows"
    );
    // Materializing a whole line agrees with the measured height, which is
    // the invariant the layout relies on.
    for width in 1..=9usize {
        for text in ["", "x", "abcdef", "héllo wörld"] {
            let mut out = Vec::new();
            push_wrapped(text, width, usize::MAX, &mut out);
            assert_eq!(
                out.len(),
                wrapped_height(text, width),
                "{text:?} at width {width}"
            );
            assert_eq!(out.concat(), text, "no character is lost or reordered");
            assert!(
                out.iter().all(|row| row.chars().count() <= width),
                "{text:?} at width {width} produced an over-wide row"
            );
        }
    }
}

#[test]
fn push_fields_fills_its_budget_in_order_and_stops() {
    let fields: Vec<String> = vec![
        "one".to_owned(),
        "two three four".to_owned(),
        String::new(),
        "five".to_owned(),
    ];
    // A zero budget writes nothing at all.
    let mut out = Vec::new();
    push_fields(&fields, 7, 0, &mut out);
    assert!(out.is_empty());
    // Everything fits: order and content are preserved, wrapped to width.
    let mut out = Vec::new();
    push_fields(&fields, 7, usize::MAX, &mut out);
    assert_eq!(out, vec!["one", "two thr", "ee four", "", "five"]);
    // A partial budget cuts the tail, never the head or the middle.
    let mut out = Vec::new();
    push_fields(&fields, 7, 3, &mut out);
    assert_eq!(out, vec!["one", "two thr", "ee four"]);
    let mut out = Vec::new();
    push_fields(&fields, 7, 1, &mut out);
    assert_eq!(out, vec!["one"]);
    // No fields means no rows.
    let mut out = Vec::new();
    push_fields(&[], 7, 5, &mut out);
    assert!(out.is_empty());
    // Whatever the budget, the result never exceeds it.
    for budget in 0..=9usize {
        let mut out = Vec::new();
        push_fields(&fields, 5, budget, &mut out);
        assert!(out.len() <= budget, "budget {budget} exceeded");
        assert!(out.iter().all(|row| row.chars().count() <= 5));
    }
}

#[test]
fn push_detail_range_tiles_the_detail_rows_without_gaps_or_repeats() {
    let fields = vec!["abcdefgh".to_owned(), String::new(), "ij".to_owned()];
    // The full materialization matches per-field wrapping and the measured
    // height, including the single row an empty field occupies.
    let mut full = Vec::new();
    push_detail_range(&fields, 3, 0, usize::MAX, &mut full);
    assert_eq!(full, vec!["abc", "def", "gh", "", "ij"]);
    let expected: usize = fields.iter().map(|field| wrapped_height(field, 3)).sum();
    assert_eq!(full.len(), expected, "layout and measurement cannot drift");
    // A zero take materializes nothing, even with rows already present.
    let mut out = vec!["kept".to_owned()];
    push_detail_range(&fields, 3, 0, 0, &mut out);
    assert_eq!(out, vec!["kept"]);
    // Every window is exactly the matching slice of the full rows, so a
    // scrolled view can never skip or repeat a detail row.
    for skip in 0..=full.len() {
        for take in 0..=4usize {
            let mut window = Vec::new();
            push_detail_range(&fields, 3, skip, take, &mut window);
            let end = (skip + take).min(full.len());
            assert_eq!(window, full[skip..end], "skip {skip} take {take}");
        }
    }
    // A zero width degrades to one character per row rather than dividing.
    let mut narrow = Vec::new();
    push_detail_range(&["ab".to_owned()], 0, 0, usize::MAX, &mut narrow);
    assert_eq!(narrow, vec!["a", "b"]);
}

#[test]
fn approval_detail_fields_name_the_exact_operation_scope_and_binding() {
    let card = card("run tool host_write", "project scope");
    let fields = approval_detail_fields(&card, Some("run-1"), Some("path=src/main.rs"));
    assert_eq!(
        fields,
        vec![
            "operation: run tool host_write",
            "scope: project scope",
            "args: path=src/main.rs",
            "call:c1-0 run:run-1",
            "grant:a1-0 runtime-bound; deadline 120s run-elapsed (monotonic, rechecked at dispatch)",
        ]
    );
    // An absent preview contributes no row at all, and an unknown run is
    // reported explicitly rather than omitted.
    let bare = approval_detail_fields(&card, None, None);
    assert_eq!(
        bare,
        vec![
            "operation: run tool host_write",
            "scope: project scope",
            "call:c1-0 run:?",
            "grant:a1-0 runtime-bound; deadline 120s run-elapsed (monotonic, rechecked at dispatch)",
        ]
    );
    assert!(
        !bare.iter().any(|field| field.starts_with("args:")),
        "an absent preview must not fabricate an args row"
    );
    // The deadline is the monotonic run-elapsed reading, never a wall clock
    // and never a remaining time.
    let expired = PendingApprovalCard {
        expires_at_elapsed: Duration::from_secs(0),
        ..card.clone()
    };
    let fields = approval_detail_fields(&expired, None, None);
    assert!(
        fields[3].contains("deadline 0s run-elapsed (monotonic"),
        "{}",
        fields[3]
    );
}

#[test]
fn a_fitting_compact_card_shows_every_field_and_both_decisions() {
    let card = card("run tool host_write", "project scope");
    let args = Some("path=src/main.rs");
    let fields = approval_detail_fields(&card, Some("run-1"), args);
    let area = Rect::new(0, 0, 120, 30);
    let layout = approval_layout(&card, Some("run-1"), args, area, 1, false, 0);
    let detail: usize = fields.iter().map(|field| wrapped_height(field, 118)).sum();
    assert_eq!(
        layout.inner_width, 118,
        "the inner width is the card width minus its borders"
    );
    assert_eq!(
        layout.detail_rows, detail,
        "the measured detail is the sum of the field heights"
    );
    assert!(!layout.clipped);
    assert!(!layout.expanded);
    assert_eq!(layout.scroll, 0, "the compact view never scrolls");
    let rows_cap = 30 - 6;
    assert_eq!(
        layout.view_rows,
        (rows_cap - 2) as usize,
        "the compact card may use the inner rows it was measured for"
    );
    assert!(
        layout.detail_rows <= layout.view_rows,
        "the detail fits, so the card is not clipped"
    );
    // The full detail plus both decision rows are present, in order.
    let text = layout.lines.concat();
    assert!(text.contains("operation: run tool host_write"));
    assert!(text.contains("scope: project scope"));
    assert!(text.contains("args: path=src/main.rs"));
    assert!(text.contains("call:c1-0 run:run-1"));
    assert!(text.contains("grant:a1-0 runtime-bound"));
    assert!(text.contains("[a] allow once   [d] deny"));
    assert!(text.contains("decisions go through the runtime only"));
    assert!(
        !text.contains("[!] detail clipped"),
        "a fitting card must not claim it clipped"
    );
    // The card claims exactly the rows it drew, plus its two border rows.
    assert_eq!(layout.rows, layout.lines.len() as u16 + 2);
    // The geometry reported to the gate is the geometry the card was given.
    let geometry = layout.geometry();
    assert_eq!(geometry.inner_width, layout.inner_width);
    assert_eq!(geometry.inner_rows, layout.view_rows);
    assert_eq!(geometry.detail_rows, layout.detail_rows);
    assert!(!geometry.clipped);
}

#[test]
fn a_clipped_compact_card_hides_every_decision_row() {
    let card = card(&"s".repeat(900), &"c".repeat(900));
    let area = Rect::new(0, 0, 48, 16);
    let layout = approval_layout(&card, Some("run-1"), None, area, 1, false, 0);
    assert_eq!(layout.inner_width, 46);
    assert!(layout.clipped, "the detail cannot fit the measured rows");
    assert!(layout.detail_rows > layout.view_rows);
    assert!(!layout.expanded);
    // No decision affordance survives the clip: the leading detail consumes
    // the budget before a decision row would be reached.
    for forbidden in ["[a] allow once", "[d] deny", "[esc] park", "decisions go"] {
        assert!(
            !layout.lines.iter().any(|line| line.contains(forbidden)),
            "{forbidden:?} must not survive a clip: {:?}",
            layout.lines
        );
    }
    // The card stays within the rows it was measured for.
    assert!(layout.lines.len() <= layout.view_rows);
    assert!(
        layout.rows <= 16 - 6,
        "the card never exceeds the spare rows"
    );
    assert_eq!(layout.rows, layout.lines.len() as u16 + 2);
    let geometry = layout.geometry();
    assert!(geometry.clipped, "the gate is told the detail did not fit");
    assert_eq!(geometry.detail_rows, layout.detail_rows);
}

#[test]
fn a_narrow_clipped_card_still_spends_every_row_on_the_lock_not_a_decision() {
    // In a card too small for the leading detail to matter, the clip
    // warning alone can consume the whole inner budget. Every row must then
    // belong to the warning: no decision may leak into a clipped card.
    let card = card(&"s".repeat(900), &"c".repeat(900));
    let area = Rect::new(0, 0, 24, 10);
    let layout = approval_layout(&card, Some("run-1"), None, area, 1, false, 0);
    assert!(layout.clipped);
    assert_eq!(layout.inner_width, 22);
    let rows_cap = 10 - 6;
    assert_eq!(
        layout.rows, rows_cap,
        "the card claims exactly its spare rows"
    );
    assert_eq!(
        layout.lines.len(),
        layout.view_rows,
        "the inner rows are fully used"
    );
    assert!(
        layout
            .lines
            .iter()
            .all(|line| line.chars().count() <= layout.inner_width),
        "{:?}",
        layout.lines
    );
    // Whatever fills the card, the rows are the warning text or detail, and
    // never a decision.
    for line in &layout.lines {
        assert!(!line.contains("[a]"), "{line:?}");
        assert!(!line.contains("[d] deny"), "{line:?}");
        assert!(!line.contains("[esc] park"), "{line:?}");
    }
    // The warning is present when the budget could fit it.
    let warning = std::iter::once(APPROVAL_LOCK)
        .flat_map(|lock| lock.as_bytes().chunks(layout.inner_width))
        .map(|chunk| String::from_utf8_lossy(chunk).into_owned())
        .collect::<Vec<String>>();
    let expected = warning.len().min(layout.view_rows);
    let reconstructed = layout.lines[..expected].concat();
    assert_eq!(
        reconstructed,
        warning[..expected].concat(),
        "the warning text is materialized verbatim"
    );
}

#[test]
fn the_expanded_layout_keeps_deny_reachable_and_reports_its_window() {
    let card = card(&"s".repeat(900), &"c".repeat(900));
    let fields = approval_detail_fields(&card, Some("run-1"), None);
    let inner_width = 46;
    let detail_rows: usize = fields
        .iter()
        .map(|field| wrapped_height(field, inner_width))
        .sum();
    let rows_cap = 16 - 6;
    let inner_rows = (rows_cap - 2) as usize;
    let view_rows = inner_rows - 1;

    let first = expanded_approval_layout(&fields, detail_rows, inner_width, rows_cap, 0);
    assert_eq!(
        first.rows, rows_cap,
        "the expanded view uses every spare row"
    );
    assert_eq!(
        first.lines.len(),
        view_rows + 1,
        "the detail rows plus exactly one hint row"
    );
    assert_eq!(first.scroll, 0);
    assert!(first.expanded);
    assert!(first.clipped, "the detail is taller than the window");
    assert_eq!(first.geometry().inner_rows, view_rows);
    assert_eq!(first.geometry().detail_rows, detail_rows);
    // The hint row is last and keeps deny reachable while allow is locked.
    let hint = first.lines.last().expect("hint row");
    assert!(hint.contains("[d] deny"), "{hint:?}");
    assert!(!hint.contains("[a] allow once"), "{hint:?}");
    assert!(
        !first
            .lines
            .iter()
            .any(|line| line.contains("[a] allow once")),
        "allow must not appear mid-detail"
    );
    // The displayed detail rows are exactly the rows at that offset.
    let mut full = Vec::new();
    push_detail_range(&fields, inner_width, 0, usize::MAX, &mut full);
    assert_eq!(full.len(), detail_rows);
    assert_eq!(first.lines[..view_rows], full[..view_rows]);

    // Scrolling clamps to the last page, which then reports the whole
    // detail as seen and unlocks allow without ever hiding deny.
    let max_scroll = detail_rows - view_rows;
    let last = expanded_approval_layout(&fields, detail_rows, inner_width, rows_cap, usize::MAX);
    assert_eq!(
        last.scroll, max_scroll,
        "the scroll clamps to the last page"
    );
    assert_eq!(last.lines[..view_rows], full[max_scroll..]);
    let hint = last.lines.last().expect("hint row");
    assert!(hint.contains("[d] deny"), "{hint:?}");
    assert!(hint.contains("all detail seen"), "{hint:?}");
    assert!(hint.contains("[a] allow once"), "{hint:?}");
    // An intermediate page is still locked.
    let middle =
        expanded_approval_layout(&fields, detail_rows, inner_width, rows_cap, max_scroll - 1);
    let hint = middle.lines.last().expect("hint row");
    assert!(hint.contains("allow locked until detail end"), "{hint:?}");
}

#[test]
fn an_expanded_layout_that_fits_reports_every_row_and_no_scroll() {
    let card = card("run tool host_write", "project scope");
    let fields = approval_detail_fields(&card, Some("run-1"), None);
    let detail_rows: usize = fields.iter().map(|field| wrapped_height(field, 78)).sum();
    assert_eq!(detail_rows, 5, "four fields, one of which wraps");
    let layout = expanded_approval_layout(&fields, detail_rows, 78, 24, usize::MAX);
    assert_eq!(layout.scroll, 0, "a detail that fits never scrolls");
    assert!(!layout.clipped, "a detail that fits is not clipped");
    assert_eq!(
        layout.lines.len(),
        detail_rows + 1,
        "every detail row plus the hint row"
    );
    let hint = layout.lines.last().expect("hint row");
    assert!(hint.contains("all detail seen"), "{hint:?}");
    assert_eq!(layout.geometry().inner_rows, layout.view_rows);
    assert_eq!(layout.geometry().detail_rows, detail_rows);
}

#[test]
fn an_expanded_card_too_small_for_a_hint_row_still_shows_detail() {
    // A card of the minimum size has a single inner row: no hint row is
    // possible, and the layout must degrade to showing detail only.
    let fields = vec!["only row".to_owned()];
    let layout = expanded_approval_layout(&fields, 1, 20, APPROVAL_MIN_ROWS, 0);
    assert_eq!(layout.rows, APPROVAL_MIN_ROWS);
    assert_eq!(layout.lines, vec!["only row"]);
    assert_eq!(layout.geometry().inner_rows, 1);
    assert!(!layout.clipped);
    assert!(layout.expanded);
}

#[test]
fn header_reports_run_identity_without_duplicate_status() {
    let mut state = AppState::new();
    let area = Rect::new(0, 0, 80, 1);
    let header = rows_of(area, |buf| {
        render_header(&state, area, buf, Focus::Viewport)
    })[0]
        .clone();
    assert!(header.contains("nxa-tui"), "{header:?}");
    assert!(
        header.contains(concat!("v", env!("CARGO_PKG_VERSION"))),
        "{header:?}"
    );
    assert!(header.contains("run:no run"), "{header:?}");
    assert!(!header.contains("idle"), "{header:?}");
    assert!(!header.contains("focus:"), "{header:?}");

    assert!(state.apply_event(&started(0)));
    let header = rows_of(area, |buf| {
        render_header(&state, area, buf, Focus::Viewport)
    })[0]
        .clone();
    assert!(header.contains("run:run-1"), "{header:?}");
    assert!(!header.contains("running"), "{header:?}");
    assert!(!header.contains("focus:"), "{header:?}");
}

#[test]
fn footer_running_animation_is_colored_and_keeps_context_position() {
    let mut state = AppState::new();
    assert!(state.apply_event(&started(0)));
    let area = Rect::new(0, 0, 100, 1);
    let mut first = Buffer::empty(area);
    render_footer(&state, area, &mut first, Focus::Viewport);
    let spinner_x = (0..area.width)
        .find(|x| first.get(*x, 0).symbol() == "⠋")
        .expect("running spinner is visible");
    assert_eq!(
        first.get(spinner_x, 0).fg,
        color(&state.settings().theme.info)
    );
    assert_eq!(first.get(spinner_x + 2, 0).symbol(), "r");
    assert_eq!(
        first.get(spinner_x + 2, 0).fg,
        color(&state.settings().theme.info)
    );
    assert!(state.tick_tool_animation());
    let mut next = Buffer::empty(area);
    render_footer(&state, area, &mut next, Focus::Viewport);
    assert_eq!(next.get(spinner_x, 0).symbol(), "⠙");
    for x in spinner_x + 1..area.width {
        assert_eq!(first.get(x, 0), next.get(x, 0), "stable footer column {x}");
    }
}

#[test]
fn footer_switches_on_cancel_approval_and_detail_state() {
    let mut state = AppState::new();
    let area = Rect::new(0, 0, 200, 1);
    let footer = rows_of(area, |buf| {
        render_footer(&state, area, buf, Focus::Viewport)
    })[0]
        .clone();
    assert!(
        footer.ends_with(concat!("v", env!("CARGO_PKG_VERSION"))),
        "{footer:?}"
    );
    assert!(footer.contains("idle"), "{footer:?}");
    assert!(
        !footer.contains("ctrl+c cancel"),
        "an idle run offers no cancel: {footer:?}"
    );
    assert!(!footer.contains("[i]"), "{footer:?}");
    assert_eq!(
        footer.trim_start(),
        format!(
            "idle  --.-K (--%)  {}",
            concat!("v", env!("CARGO_PKG_VERSION"))
        ),
        "{footer:?}"
    );

    assert!(state.apply_event(&started(0)));
    let footer = rows_of(area, |buf| {
        render_footer(&state, area, buf, Focus::Viewport)
    })[0]
        .clone();
    assert_eq!(
        footer.trim_start(),
        format!(
            "⠋ running  --.-K (--%)  {}",
            concat!("v", env!("CARGO_PKG_VERSION"))
        ),
        "{footer:?}"
    );

    assert!(state.apply_event(&approval(1, "run tool host_write", "project scope")));
    let footer = rows_of(area, |buf| {
        render_footer(&state, area, buf, Focus::Viewport)
    })[0]
        .clone();
    assert!(
        footer.trim_start().starts_with("awaiting approval"),
        "{footer:?}"
    );

    state.inspect_approval();
    let footer = rows_of(area, |buf| {
        render_footer(&state, area, buf, Focus::Viewport)
    })[0]
        .clone();
    assert!(
        footer.trim_start().starts_with("awaiting approval"),
        "{footer:?}"
    );
}

#[test]
fn footer_shows_task_context_estimate_and_ignores_summary_requests() {
    let mut state = AppState::new();
    let area = Rect::new(0, 0, 80, 1);
    assert!(state.apply_event(&started(0)));
    let request = |seq, purpose, input, window| {
        RunEvent::new(
            SessionId::new("sess-1").unwrap(),
            RunId::new("run-1").unwrap(),
            seq,
            EventPayload::ModelRequestStarted {
                turn: TurnId::new("t1-0").unwrap(),
                purpose,
                estimated_input_tokens: input,
                raw_estimated_input_tokens: input,
                estimate_scale_millis: 1000,
                context_window_tokens: window,
                context_trigger_percent: 65,
                context_target_percent: 10,
                compaction_strategy: nxa_core::ContextCompactionStrategy::Summarize,
                max_output_tokens: None,
                projected_tool_outputs: 0,
            },
        )
    };
    assert!(state.apply_event(&request(
        1,
        nxa_core::ModelRequestPurpose::Task,
        Some(12_345),
        Some(100_000)
    )));
    let footer = rows_of(area, |buf| {
        render_footer(&state, area, buf, Focus::Viewport)
    })[0]
        .clone();
    assert!(
        footer.ends_with(concat!(
            "running  ~12.3K (12%)  v",
            env!("CARGO_PKG_VERSION")
        )),
        "{footer:?}"
    );
    assert!(state.apply_event(&request(
        2,
        nxa_core::ModelRequestPurpose::Summary,
        Some(99),
        Some(100)
    )));
    assert_eq!(
        state.context_estimate(),
        Some((Some(12_345), Some(100_000)))
    );
    assert!(state.apply_event(&request(
        3,
        nxa_core::ModelRequestPurpose::Task,
        Some(1500),
        None
    )));
    let footer = rows_of(area, |buf| {
        render_footer(&state, area, buf, Focus::Viewport)
    })[0]
        .clone();
    assert!(footer.contains("~1.5K (--%)"), "{footer:?}");
}

#[test]
fn footer_marks_a_pending_colon_command() {
    let mut state = AppState::new();
    let area = Rect::new(0, 0, 160, 1);
    let plain = rows_of(area, |buf| {
        render_footer(&state, area, buf, Focus::Viewport)
    })[0]
        .clone();
    assert!(!plain.trim_end().ends_with(" :"), "{plain:?}");
    state.arm_colon();
    let armed = rows_of(area, |buf| {
        render_footer(&state, area, buf, Focus::Viewport)
    })[0]
        .clone();
    assert!(armed.trim_start().starts_with(":▊"), "{armed:?}");
    let version = concat!("v", env!("CARGO_PKG_VERSION"));
    assert!(armed.trim_end().ends_with(version), "{armed:?}");
    assert!(
        armed.find(":▊").expect("left command") < armed.find(version).expect("right status"),
        "command precedes version/status: {armed:?}"
    );
}

#[test]
fn composer_shows_the_draft_and_marks_the_caret_only_while_focused() {
    let mut state = AppState::new();
    for char in "hello".chars() {
        state.composer_type(char);
    }
    let area = Rect::new(0, 0, 40, 3);
    let mut focused = Buffer::empty(area);
    render_composer(&state, area, &mut focused, Focus::Composer);
    let text = text_rows(&focused);
    assert!(text[0].contains("composer (fixed)"), "{text:?}");
    assert!(text[1].contains("hello"), "{text:?}");
    assert!(text[1].contains('▊'), "{text:?}");
    assert_eq!(
        focused.get(0, 0).fg,
        Color::Green,
        "the focused composer border is green"
    );

    let mut blurred = Buffer::empty(area);
    render_composer(&state, area, &mut blurred, Focus::Viewport);
    let text = text_rows(&blurred);
    assert!(text[1].contains("hello"), "{text:?}");
    assert!(!text[1].contains('▊'), "{text:?}");
    assert_ne!(blurred.get(0, 0).fg, Color::Green);
}

#[test]
fn composer_scrolls_to_keep_caret_visible() {
    let mut state = AppState::new();
    for ch in "first\nsecond\nthird\nfourth".chars() {
        if ch == '\n' {
            state.composer_newline();
        } else {
            state.composer_type(ch);
        }
    }
    let area = Rect::new(0, 0, 14, 4);
    let mut buf = Buffer::empty(area);
    render_composer(&state, area, &mut buf, Focus::Composer);
    let rows = text_rows(&buf);
    assert!(rows[2].contains("fourth▊"), "{rows:?}");
    for _ in 0.."third\nfourth".chars().count() {
        state.caret_left();
    }
    let mut buf = Buffer::empty(area);
    render_composer(&state, area, &mut buf, Focus::Composer);
    assert!(text_rows(&buf)[1].contains("second"));

    let mut long = AppState::new();
    for ch in "abcdefghijklmnop中文".chars() {
        long.composer_type(ch);
    }
    let mut buf = Buffer::empty(area);
    render_composer(&long, area, &mut buf, Focus::Composer);
    let rows = text_rows(&buf);
    assert!(
        rows[1].contains('中') && rows[1].contains('文') && rows[1].contains('▊'),
        "{rows:?}"
    );
}

#[test]
fn composer_caret_covers_its_character_without_reflowing() {
    let mut state = AppState::new();
    for char in "ab".chars() {
        state.composer_type(char);
    }
    state.caret_left();
    let area = Rect::new(0, 0, 40, 3);
    let mut focused = Buffer::empty(area);
    render_composer(&state, area, &mut focused, Focus::Composer);
    let text = text_rows(&focused);
    assert!(text[1].contains("ab"), "{text:?}");
    assert!(!text[1].contains('▊'), "{text:?}");
    assert!(
        focused.get(2, 1).modifier.contains(Modifier::REVERSED),
        "the caret covers `b` in place: {text:?}"
    );
    assert!(
        !focused.get(1, 1).modifier.contains(Modifier::REVERSED),
        "only the caret cell reverses: {text:?}"
    );
}

#[test]
fn empty_composer_pins_the_caret_over_the_hint() {
    let state = AppState::new();
    let area = Rect::new(0, 0, 40, 3);
    let mut shown = Buffer::empty(area);
    render_composer(&state, area, &mut shown, Focus::Composer);
    let text = text_rows(&shown);
    assert!(text[1].contains("Type a task"), "{text:?}");
    assert!(!text[1].contains('▊'), "{text:?}");
    assert!(
        shown.get(1, 1).modifier.contains(Modifier::REVERSED),
        "the caret covers the hint in place: {text:?}"
    );
    // The hidden phase renders the very same cells: blinking never
    // shifts the invitation by a column.
    use crate::state::CARET_BLINK_TICKS;
    let mut blinking = AppState::new();
    for _ in 0..CARET_BLINK_TICKS {
        blinking.tick_caret();
    }
    assert!(!blinking.caret_visible());
    let mut hidden = Buffer::empty(area);
    render_composer(&blinking, area, &mut hidden, Focus::Composer);
    let dark = text_rows(&hidden);
    assert_eq!(dark[1], text[1], "both phases occupy the same cells");
    assert!(
        !hidden.get(1, 1).modifier.contains(Modifier::REVERSED),
        "hidden means no caret cell: {dark:?}"
    );
}

#[test]
fn composer_caret_blinks_off_and_back_on() {
    use crate::state::CARET_BLINK_TICKS;
    let mut state = AppState::new();
    state.composer_type('a');
    assert!(state.caret_visible(), "edits re-show the caret");
    let area = Rect::new(0, 0, 40, 3);
    for _ in 0..CARET_BLINK_TICKS {
        state.tick_caret();
    }
    assert!(!state.caret_visible(), "one half-period hides the caret");
    let mut hidden = Buffer::empty(area);
    render_composer(&state, area, &mut hidden, Focus::Composer);
    let text = text_rows(&hidden);
    assert!(text[1].contains('a'), "{text:?}");
    assert!(!text[1].contains('▊'), "{text:?}");
    assert!(
        !hidden.get(1, 1).modifier.contains(Modifier::REVERSED),
        "no reversed cell while hidden: {text:?}"
    );
    for _ in 0..CARET_BLINK_TICKS {
        state.tick_caret();
    }
    assert!(state.caret_visible(), "the next half-period shows it again");
    // An edit during the hidden phase re-shows the caret at once.
    for _ in 0..CARET_BLINK_TICKS {
        state.tick_caret();
    }
    assert!(!state.caret_visible());
    state.composer_type('b');
    assert!(state.caret_visible(), "typing never lands in a blink gap");
}

fn picker_choices() -> Vec<crate::state::ModelChoice> {
    vec![
        crate::state::ModelChoice {
            id: "m0".to_owned(),
            provider: "demo-provider".to_owned(),
        },
        crate::state::ModelChoice {
            id: "m1".to_owned(),
            provider: "demo-provider".to_owned(),
        },
    ]
}

#[test]
fn completion_candidates_render_above_the_footer() {
    let mut state = AppState::new();
    state.arm_colon();
    state.set_completion_items(vec![
        crate::state::CompletionItem {
            insert: "model".to_owned(),
            label: "model".to_owned(),
            info: "Select or inspect the active model".to_owned(),
        },
        crate::state::CompletionItem {
            insert: "model set ".to_owned(),
            label: "model set".to_owned(),
            info: "Set an exact configured model ID".to_owned(),
        },
    ]);
    let area = Rect::new(0, 0, 80, 16);
    let composer = Rect::new(0, 12, 80, 3);
    let footer = Rect::new(0, 15, 80, 1);
    let rows = rows_of(area, |buf| render_completions(&state, area, composer, buf));
    assert!(rows.iter().any(|row| row.contains("commands")), "{rows:?}");
    assert!(
        rows.iter()
            .any(|row| row.contains("model set") && row.contains("Set an exact")),
        "{rows:?}"
    );
    assert!(
        rows[composer.y as usize].trim().is_empty(),
        "popup does not paint over the composer: {rows:?}"
    );
    assert!(
        !rows[footer.y as usize].contains("model"),
        "footer stays clear: {rows:?}"
    );
}

#[test]
fn model_picker_lists_choices_and_marks_the_cursor() {
    let mut state = AppState::new();
    state.set_active_model(Some("m0".to_owned()), Some("demo-provider".to_owned()));
    state.open_model_picker(picker_choices());
    let area = Rect::new(0, 0, 80, 24);
    let rows = rows_of(area, |buf| render_overlay(&state, area, buf));
    assert!(rows.iter().any(|row| row.contains(" model ")), "{rows:?}");
    assert!(
        rows.iter().any(|row| row.contains("m0 @ demo-provider")),
        "{rows:?}"
    );
    assert!(
        rows.iter().any(|row| row.contains("m1 @ demo-provider")),
        "{rows:?}"
    );
    assert!(
        rows.iter().any(|row| row.contains("●")),
        "the active model is marked: {rows:?}"
    );
    assert!(
        rows.iter().any(|row| row.contains("▸")),
        "the cursor names its row: {rows:?}"
    );
}

#[test]
fn session_picker_shows_labels_without_session_ids() {
    let mut state = AppState::new();
    state.open_session_picker(vec![
        crate::state::SessionChoice {
            id: "sess-live-id".to_owned(),
            label: "s1 [active] · Ready".to_owned(),
            saved: false,
        },
        crate::state::SessionChoice {
            id: "sess-saved-id".to_owned(),
            label: "saved · revision 3".to_owned(),
            saved: true,
        },
    ]);
    let area = Rect::new(0, 0, 80, 24);
    let rows = rows_of(area, |buf| render_overlay(&state, area, buf));
    let frame = rows.join("\n");
    assert!(frame.contains("s1 [active] · Ready"), "{rows:?}");
    assert!(frame.contains("saved · revision 3"), "{rows:?}");
    assert!(!frame.contains("sess-live-id"), "{rows:?}");
    assert!(!frame.contains("sess-saved-id"), "{rows:?}");
}

#[test]
fn help_dialog_lists_commands_shortcuts_versions_and_scrolls() {
    let mut state = AppState::new();
    state.set_active_model(
        Some("example-model".to_owned()),
        Some("example-provider".to_owned()),
    );
    state.open_help();
    let area = Rect::new(0, 0, 100, 32);
    let rows = rows_of(area, |buf| render_overlay(&state, area, buf));
    assert!(
        rows.iter()
            .any(|row| row.contains("nxa") && row.contains("Help")),
        "{rows:?}"
    );
    assert!(
        rows.iter()
            .any(|row| row.contains(env!("CARGO_PKG_VERSION"))),
        "{rows:?}"
    );
    assert!(
        rows.iter().any(|row| row.contains(":session switch")),
        "{rows:?}"
    );
    assert!(rows.iter().any(|row| row.contains("Ctrl+S")), "{rows:?}");
    assert!(
        rows.iter().any(|row| row.contains("example-model")),
        "active model is included: {rows:?}"
    );
    state.scroll_help(26);
    let rows = rows_of(area, |buf| render_overlay(&state, area, buf));
    assert!(rows.iter().any(|row| row.contains("Shift+Enter")));
    assert!(rows.iter().any(|row| row.contains("Cmd/Ctrl+Enter")));
    assert!(
        rows.iter().any(|row| row.contains("Ctrl+J / Alt+Enter")),
        "{rows:?}"
    );
    assert!(
        rows.iter().any(|row| row.contains("CONVERSATION VIEWPORT")),
        "{rows:?}"
    );
    assert!(
        rows.iter().any(|row| row.contains("Ctrl+F / Ctrl+B")),
        "{rows:?}"
    );
    assert!(
        rows.iter().any(|row| row.contains("APPROVALS & CANCEL")),
        "{rows:?}"
    );
}

#[test]
fn model_picker_filter_narrows_and_empty_reports_explicitly() {
    let mut state = AppState::new();
    state.open_model_picker(picker_choices());
    state.picker_push('1');
    assert_eq!(state.picker_matches(), vec![1]);
    let area = Rect::new(0, 0, 80, 24);
    let rows = rows_of(area, |buf| render_overlay(&state, area, buf));
    assert!(
        rows.iter().any(|row| row.contains("m1 @ demo-provider")),
        "{rows:?}"
    );
    assert!(
        !rows.iter().any(|row| row.contains("m0 @")),
        "filtered rows stay hidden: {rows:?}"
    );
    state.picker_push('z');
    assert!(state.picker_matches().is_empty());
    let rows = rows_of(area, |buf| render_overlay(&state, area, buf));
    assert!(
        rows.iter().any(|row| row.contains("(no matches)")),
        "{rows:?}"
    );
}

#[test]
fn closed_picker_renders_no_dialog_chrome() {
    let state = AppState::new();
    let area = Rect::new(0, 0, 80, 24);
    let rows = rows_of(area, |buf| render_overlay(&state, area, buf));
    assert!(
        !rows.iter().any(|row| row.contains("▸")),
        "no cursor without a dialog: {rows:?}"
    );
    assert!(
        !rows.iter().any(|row| row.contains("(no matches)")),
        "{rows:?}"
    );
}

#[test]
fn model_picker_paints_an_opaque_backdrop() {
    use ratatui::style::Color;
    let mut state = AppState::new();
    state.open_model_picker(picker_choices());
    // Two choices at 80x24 center a 56x5 dialog at (12, 9).
    let area = Rect::new(0, 0, 80, 24);
    let mut buffer = Buffer::empty(area);
    render_overlay(&state, area, &mut buffer);
    for (x, y, symbol) in [(12, 9, "┌"), (67, 9, "┐"), (12, 13, "└")] {
        let cell = buffer.get(x, y);
        assert_eq!(cell.symbol(), symbol, "dialog corner at ({x}, {y})");
        assert_eq!(
            cell.bg,
            Color::Black,
            "the dialog covers the conversation behind it at ({x}, {y})"
        );
    }
}

#[test]
fn body_reserves_one_row_for_the_presentation_bound_notice() {
    let mut state = AppState::new();
    for index in 0..20 {
        state.record_submitted(&format!("message {index}"));
    }
    // A body region of seven rows: one is spent on the notice, six remain
    // for the window.
    let area = Rect::new(0, 0, 40, 7);
    let rows = rows_of(area, |buf| render_body(&mut state, area, buf));
    assert!(
        rows[0].trim_end().starts_with('…'),
        "the notice owns the first body row: {rows:?}"
    );
    assert!(rows[0].contains("presentation-truncated"), "{rows:?}");
    assert_eq!(
        state.viewport_height(),
        6,
        "the notice row is reserved before the window is materialized"
    );
    let view = state.visible_lines(39, state.viewport_height());
    // The scrollbar owns the last body column, so the notice text is
    // compared without it.
    let notice_text: String = rows[0].chars().take(39).collect();
    assert_eq!(
        notice_text.trim_end(),
        format!("… {}↑ presentation-truncated", view.hidden_above),
        "the notice reports the exact hidden-line count"
    );
    // The scrollbar owns the last body column here, so content rows are
    // compared without it.
    let text_of = |row: &String| row.chars().take(39).collect::<String>();
    assert!(
        rows.iter()
            .map(text_of)
            .rev()
            .find(|row| !row.trim().is_empty())
            .expect("body row")
            .contains("message 19"),
        "the live tail is never the row clipped away: {rows:?}"
    );

    // With nothing to bound, no row is reserved and the window is taller.
    let mut quiet = AppState::new();
    quiet.record_submitted("short");
    let rows = rows_of(area, |buf| render_body(&mut quiet, area, buf));
    assert!(
        !rows
            .iter()
            .any(|row| row.contains("presentation-truncated")),
        "{rows:?}"
    );
    assert_eq!(
        quiet.viewport_height(),
        7,
        "no row is wasted on a notice that is not needed"
    );
}

#[test]
fn approval_titles_track_the_state_of_the_card_they_render() {
    let short = card("run tool host_write", "project scope");

    // The compact, fully shown card names the bounded decision set.
    let compact = approval_layout(
        &short,
        Some("run-1"),
        None,
        Rect::new(0, 0, 120, 30),
        1,
        false,
        0,
    );
    assert!(!compact.clipped);
    let area = Rect::new(0, 0, 120, compact.rows);
    let rows = rows_of(area, |buf| render_approval(&compact, area, buf));
    let title = rows[0].clone();
    assert!(
        title.contains("approval required: allow-once / deny"),
        "{title:?}"
    );

    // A clipped compact card names the clip and the inspector instead. The
    // detail must be long enough to overflow this frame: the same short
    // card that fits above still fits here, so the long card is what makes
    // the title branch observable.
    let long = card(&"s".repeat(900), &"c".repeat(900));
    let clipped = approval_layout(
        &long,
        Some("run-1"),
        None,
        Rect::new(0, 0, 48, 16),
        1,
        false,
        0,
    );
    assert!(clipped.clipped);
    // Rendered wide enough for the whole title: at the clipping width the
    // border cuts the title itself, which says nothing about its text.
    let area = Rect::new(0, 0, 120, clipped.rows);
    let rows = rows_of(area, |buf| render_approval(&clipped, area, buf));
    let title = rows[0].clone();
    assert!(
        title.contains("approval required (detail clipped · [i] inspect)"),
        "{title:?}"
    );

    // The expanded view names its own scroll position and the keys.
    let expanded = expanded_approval_layout(
        &approval_detail_fields(&short, Some("run-1"), None),
        9,
        46,
        10,
        0,
    );
    let area = Rect::new(0, 0, 120, expanded.rows);
    let rows = rows_of(area, |buf| render_approval(&expanded, area, buf));
    let title = rows[0].clone();
    assert!(title.contains("approval detail 1-7/9"), "{title:?}");
    assert!(title.contains("PgUp/PgDn"), "{title:?}");
    assert!(title.contains("i/esc close"), "{title:?}");
    assert!(!title.contains("approval required"), "{title:?}");
}

#[test]
fn approval_styles_separate_the_decision_rows_from_the_detail_rows() {
    let card = card("run tool host_write", "project scope");
    let layout = approval_layout(
        &card,
        Some("run-1"),
        None,
        Rect::new(0, 0, 120, 30),
        1,
        false,
        0,
    );
    let area = Rect::new(0, 0, 120, layout.rows);
    let mut buffer = Buffer::empty(area);
    render_approval(&layout, area, &mut buffer);
    let rows = text_rows(&buffer);

    // The allow row is green wherever it appears, and the advisory row is
    // dimmed so it reads as a note rather than a control.
    let allow = row_holding(&rows, "[a] allow once").expect("allow row") as u16;
    assert_eq!(buffer.get(1, allow).fg, Color::Green);
    let note = row_holding(&rows, "decisions go").expect("advisory row") as u16;
    assert_eq!(buffer.get(1, note).fg, Color::Reset);
    assert!(buffer.get(1, note).modifier.contains(Modifier::DIM));
    // A plain detail row carries no decision styling.
    let detail = row_holding(&rows, "operation:").expect("detail row") as u16;
    assert_eq!(buffer.get(1, detail).fg, Color::Reset);
    assert_eq!(buffer.get(1, detail).modifier, Modifier::empty());
    // The border is always the loud, red framing the card is meant to have.
    assert_eq!(buffer.get(0, 0).fg, Color::Red);
    assert!(buffer.get(0, 0).modifier.contains(Modifier::BOLD));
}

#[test]
fn rendering_is_immediate_mode_and_agrees_with_a_terminal_draw() {
    let build = || {
        let mut state = AppState::new();
        assert!(state.apply_event(&started(0)));
        assert!(state.apply_event(&text(1, "hello world")));
        state.record_submitted("a typed draft");
        state
    };
    // Rendering into a buffer by hand and rendering through a Terminal must
    // produce identical cells: the renderer keeps no hidden frame state.
    let mut state = build();
    let area = Rect::new(0, 0, 80, 24);
    let direct: Vec<String> = rows_of(area, |buf| {
        render(&mut state, area, buf, Focus::Composer);
    });

    let mut state = build();
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("test terminal builds");
    terminal
        .draw(|frame| {
            render(
                &mut state,
                frame.size(),
                frame.buffer_mut(),
                Focus::Composer,
            );
        })
        .expect("test draw succeeds");
    assert_eq!(text_rows(terminal.backend().buffer()), direct);
}

#[test]
fn hostile_entry_titles_are_bounded_and_escape_free_at_insertion() {
    // A hostile tool-preview key is sanitized and bounded when it is
    // inserted, before any layout, width, or card ever sees it.
    let mut state = AppState::new();
    assert!(state.apply_event(&started(0)));
    let event = RunEvent::new(
        SessionId::new("sess-1").expect("valid"),
        RunId::new("run-1").expect("valid"),
        1,
        EventPayload::ToolCallPreview {
            item_key: format!("\u{202E}{}", "t".repeat(MAX_TITLE_BYTES * 8)),
        },
    );
    assert!(state.apply_event(&event));
    assert_eq!(
        state.entry_count(),
        2,
        "both the system and preview entries exist"
    );
    for index in 0..state.entry_count() {
        let entry = state.entry(index).expect("entry exists");
        assert!(entry.title.len() <= MAX_TITLE_BYTES, "{:?}", entry.title);
        assert!(!entry.title.contains('\x1b'), "{:?}", entry.title);
        assert!(!entry.title.contains('\u{202E}'), "{:?}", entry.title);
    }
    let preview = state.entry(1).expect("preview entry");
    assert!(
        preview.title.starts_with("preview \\u{202E}"),
        "the bidi override is escaped visibly: {:?}",
        preview.title
    );
    assert_eq!(
        preview.title.len(),
        MAX_TITLE_BYTES,
        "the bounded title is exactly the bound"
    );
}

#[test]
fn header_hides_the_session_label_until_one_is_recorded() {
    let state = AppState::new();
    let area = Rect::new(0, 0, 80, 1);
    let header = rows_of(area, |buf| {
        render_header(&state, area, buf, Focus::Viewport)
    })[0]
        .clone();
    assert!(!header.contains("sess:"), "{header:?}");
    assert!(!header.contains("focus:"), "{header:?}");
}

#[test]
fn header_hides_the_directory_until_one_is_recorded() {
    let state = AppState::new();
    let area = Rect::new(0, 0, 80, 1);
    let header = rows_of(area, |buf| {
        render_header(&state, area, buf, Focus::Viewport)
    })[0]
        .clone();
    assert!(!header.contains("dir:"), "{header:?}");
    assert!(!header.contains("focus:"), "{header:?}");
}

#[test]
fn header_shows_the_session_label_before_the_directory() {
    let mut state = AppState::new();
    state.set_session_label("s2");
    state.set_project_dir("/Volumes/work/proj");
    let area = Rect::new(0, 0, 120, 1);
    let header = rows_of(area, |buf| {
        render_header(&state, area, buf, Focus::Viewport)
    })[0]
        .clone();
    assert!(header.contains("sess:s2"), "{header:?}");
    assert!(
        header.find("sess:").expect("session") < header.find("dir:").expect("dir"),
        "the session slot precedes the directory: {header:?}"
    );
}

#[test]
fn header_shows_the_recorded_directory_after_run_identity() {
    let mut state = AppState::new();
    state.set_project_dir("/Volumes/work/proj");
    let area = Rect::new(0, 0, 120, 1);
    let header = rows_of(area, |buf| {
        render_header(&state, area, buf, Focus::Viewport)
    })[0]
        .clone();
    assert!(!header.contains("focus:"), "{header:?}");
    assert!(header.contains("dir:/Volumes/work/proj"), "{header:?}");
    assert!(
        header.find("run:").expect("marker") < header.find("dir:").expect("dir"),
        "narrow frames clip the path before run identity: {header:?}"
    );
}

#[test]
fn home_prefix_folds_to_a_tilde_on_component_boundaries() {
    assert_eq!(
        abbreviate_home_with("/home/user/proj", Some("/home/user")),
        "~/proj"
    );
    assert_eq!(abbreviate_home_with("/home/user", Some("/home/user")), "~");
    assert_eq!(
        abbreviate_home_with("/home/user2/proj", Some("/home/user")),
        "/home/user2/proj",
        "string prefixes that are not components never fold"
    );
    assert_eq!(
        abbreviate_home_with("/home/user/proj", None),
        "/home/user/proj"
    );
    assert_eq!(
        abbreviate_home_with("/home/user/proj", Some("")),
        "/home/user/proj"
    );
}

#[test]
fn composer_title_shows_the_variant_yellow_in_plain_parens() {
    use ratatui::style::Color;
    let mut state = AppState::new();
    state.set_active_model(Some("flash".to_owned()), Some("deepseek".to_owned()));
    // The default variant hides entirely.
    let area = Rect::new(0, 0, 80, 3);
    let mut bare = Buffer::empty(area);
    render_composer(&state, area, &mut bare, Focus::Composer);
    let flat: String = text_rows(&bare)[0].chars().collect();
    assert!(flat.contains("flash @ deepseek"), "{flat:?}");
    assert!(!flat.contains("flash("), "{flat:?}");

    // A named variant renders `flash(max)` with a bright-yellow
    // `max` inside normally-colored parens.
    for _ in 0..6 {
        state.cycle_variant();
    }
    assert_eq!(state.variant(), "max");
    let mut named = Buffer::empty(area);
    render_composer(&state, area, &mut named, Focus::Composer);
    let row = &text_rows(&named)[0];
    assert!(row.contains("flash(max) @ deepseek"), "{row:?}");
    let fg_of = |symbol: &str| {
        named
            .content
            .iter()
            .find(|cell| cell.symbol() == symbol)
            .map(|cell| cell.fg)
    };
    assert_eq!(
        fg_of("("),
        fg_of("f"),
        "parens match the surrounding title text, never the variant"
    );
    assert!(
        named
            .content
            .iter()
            .any(|cell| cell.symbol() == "m" && cell.fg == Color::LightYellow),
        "the variant renders bright yellow: {row:?}"
    );
}

#[test]
fn composer_title_names_the_selected_model_and_provider() {
    let mut state = AppState::new();
    let area = Rect::new(0, 0, 80, 3);
    let mut bare = Buffer::empty(area);
    render_composer(&state, area, &mut bare, Focus::Composer);
    let rows = text_rows(&bare);
    assert!(rows[0].contains("composer (fixed)"), "{rows:?}");
    assert!(rows[0].contains("· build"), "the default mode is labeled");

    state.set_active_model(Some("demo".to_owned()), Some("acme".to_owned()));
    let mut named = Buffer::empty(area);
    render_composer(&state, area, &mut named, Focus::Composer);
    let rows = text_rows(&named);
    assert!(rows[0].contains("composer (fixed)"), "{rows:?}");
    assert!(rows[0].contains("demo"), "{rows:?}");
    assert!(rows[0].contains("acme"), "{rows:?}");

    state.set_active_model(Some("demo".to_owned()), None);
    let mut model_only = Buffer::empty(area);
    render_composer(&state, area, &mut model_only, Focus::Composer);
    let rows = text_rows(&model_only);
    assert!(rows[0].contains("demo"), "{rows:?}");
}

#[test]
fn cjk_lines_measure_in_cells_like_the_terminal_shows() {
    // 79 CJK glyphs need 158 cells against a 78-cell body width:
    // title + 3 wrapped body rows + separator. The truncating
    // paragraph paints exactly those rows, so scrolling never drifts.
    let mut state = AppState::new();
    state.notice(&"\u{4e2d}".repeat(79));
    assert_eq!(state.total_height(80), 1 + 3 + 1);
    let area = Rect::new(0, 0, 80, 10);
    let mut buf = Buffer::empty(area);
    render_body(&mut state, area, &mut buf);
    let rows = text_rows(&buf);
    let painted: Vec<&String> = rows.iter().filter(|row| row.contains("\u{4e2d}")).collect();
    // 78 body cells hold 39 glyphs per row: 39 + 39 + 1 across 3 rows.
    assert_eq!(painted.len(), 3);
    for row in &painted {
        assert!(
            row.chars().count() <= 80,
            "no painted row exceeds the frame: {row:?}"
        );
    }
}

#[test]
fn header_toast_rides_top_right_only_while_live() {
    use std::time::Duration;
    let mut state = AppState::new();
    let area = Rect::new(0, 0, 80, 1);
    let plain = rows_of(area, |buf| {
        render_header(&state, area, buf, Focus::Composer)
    })[0]
        .clone();
    assert!(!plain.contains("copied"), "{plain:?}");

    state.set_toast("copied 3 chars", Duration::from_secs(3600));
    let marked = rows_of(area, |buf| {
        render_header(&state, area, buf, Focus::Composer)
    })[0]
        .clone();
    assert!(marked.contains("copied 3 chars"), "{marked:?}");
    assert!(
        marked.find("copied").expect("toast") > marked.find("run:").expect("header"),
        "the toast sits right of the content: {marked:?}"
    );

    state.set_toast("gone", Duration::ZERO);
    let faded = rows_of(area, |buf| {
        render_header(&state, area, buf, Focus::Composer)
    })[0]
        .clone();
    assert!(!faded.contains("gone"), "{faded:?}");
}

#[test]
fn composer_border_names_the_mode_and_marks_read_only() {
    use ratatui::style::Color;

    let mut state = AppState::new();
    let area = Rect::new(0, 0, 40, 3);
    // Build is the default: green border, labeled title.
    let mut build = Buffer::empty(area);
    render_composer(&state, area, &mut build, Focus::Composer);
    assert_eq!(build.get(0, 0).fg, Color::Green);
    assert!(text_rows(&build)[0].contains("· build"));

    // Plan is read-only: amber border, labeled title.
    assert_eq!(state.cycle_mode(), "plan");
    let mut plan = Buffer::empty(area);
    render_composer(&state, area, &mut plan, Focus::Composer);
    assert_eq!(plan.get(0, 0).fg, Color::Yellow);
    assert!(text_rows(&plan)[0].contains("· plan"));

    // Unfocused keeps the plain border whatever the mode.
    let mut parked = Buffer::empty(area);
    render_composer(&state, area, &mut parked, Focus::Viewport);
    assert_eq!(parked.get(0, 0).fg, Color::Reset);
}

#[test]
fn footer_stays_minimal_when_usage_changes() {
    use nxa_core::{EventPayload, RunEvent, RunId, SessionId, Usage, UsageFinality};
    let mut state = AppState::new();
    let area = Rect::new(0, 0, 200, 1);
    let plain = rows_of(area, |buf| {
        render_footer(&state, area, buf, Focus::Viewport)
    })[0]
        .clone();
    assert!(!plain.contains("ctx"), "{plain:?}");

    assert!(state.apply_event(&started(0)));
    let usage = |seq: u64, input: Option<u64>, output: Option<u64>| {
        RunEvent::new(
            SessionId::new("sess-1").expect("valid"),
            RunId::new("run-1").expect("valid"),
            seq,
            EventPayload::UsageUpdated(Usage::new(input, output, UsageFinality::Final)),
        )
    };
    assert!(state.apply_event(&usage(1, Some(10), None)));
    let shown = rows_of(area, |buf| {
        render_footer(&state, area, buf, Focus::Viewport)
    })[0]
        .clone();
    assert!(shown.contains("running  --.-K (--%)"), "{shown:?}");
    assert!(state.apply_event(&usage(2, Some(10), Some(3))));
    let shown = rows_of(area, |buf| {
        render_footer(&state, area, buf, Focus::Viewport)
    })[0]
        .clone();
    assert!(shown.contains("running  --.-K (--%)"), "{shown:?}");
}
