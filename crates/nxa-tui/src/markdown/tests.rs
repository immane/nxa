use super::*;

pub(super) fn visible(lines: &[RichLine]) -> Vec<String> {
    lines.iter().map(RichLine::visible_text).collect()
}

pub(super) fn body(text: &str) -> Vec<String> {
    text.lines().map(str::to_owned).collect()
}

#[test]
fn plain_text_passes_through_unchanged() {
    let lines = render_body(&body("just a line\nsecond line"), 78);
    assert_eq!(visible(&lines), vec!["just a line", "second line"]);
    assert!(lines.iter().all(|line| line.runs().is_empty()));
}

#[test]
fn single_newlines_stay_line_breaks_instead_of_merging() {
    // Soft breaks are rows, not spaces: streamed source lines never
    // collapse into one line the way HTML rendering would join them.
    let lines = render_body(&body("foo\nbar\nbaz"), 78);
    assert_eq!(visible(&lines), vec!["foo", "bar", "baz"]);
}

#[test]
fn inline_styles_combine_without_adding_width() {
    let lines = render_body(&body("a **bold** and *em* and `code` end"), 78);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].visible_text(), "a bold and em and code end");
    let runs = lines[0].runs();
    assert_eq!(runs.len(), 3);
    assert!(runs[0].style.contains(MdStyle::BOLD));
    assert!(runs[1].style.contains(MdStyle::ITALIC));
    assert!(runs[2].style.contains(MdStyle::CODE));
    assert_eq!(
        lines[0].visible_len(),
        "a bold and em and code end".chars().count()
    );
}

#[test]
fn strikethrough_needs_no_extra_width() {
    let lines = render_body(&body("a ~~gone~~ b"), 78);
    assert_eq!(visible(&lines), vec!["a gone b"]);
    assert!(lines[0].runs()[0].style.contains(MdStyle::STRIKE));
}

#[test]
fn heading_markers_are_stripped_and_styled() {
    let lines = render_body(&body("## Title here"), 78);
    assert_eq!(visible(&lines), vec!["Title here"]);
    let runs = lines[0].runs();
    assert_eq!(runs.len(), 1);
    assert!(runs[0].style.contains(MdStyle::HEADING));
    assert!(runs[0].style.contains(MdStyle::BOLD));
}

#[test]
fn closed_fence_renders_code_without_the_fence_lines() {
    let lines = render_body(&body("```rust\nlet x = 1;\n```"), 78);
    assert_eq!(visible(&lines), vec!["let x = 1;"]);
    assert!(lines[0].runs()[0].style.contains(MdStyle::CODE));
}

#[test]
fn unclosed_fence_stays_plain_text() {
    let lines = render_body(&body("```rust\nlet x = 1;\nstill coming"), 78);
    let text = visible(&lines).join("\n");
    assert!(
        text.contains("```rust"),
        "the opener stays literal: {text:?}"
    );
    assert!(text.contains("let x = 1;"));
    assert!(
        lines.iter().all(|line| line.runs().is_empty()),
        "no code styling while the fence is open: {lines:?}"
    );
}

#[test]
fn closing_the_fence_later_restores_code_styling() {
    let lines = render_body(&body("```rust\nlet x = 1;\n```"), 78);
    assert_eq!(visible(&lines), vec!["let x = 1;"]);
    assert!(!lines[0].runs().is_empty());
}

#[test]
fn tilde_fences_get_the_same_unclosed_treatment() {
    let lines = render_body(&body("~~~\ncode?"), 78);
    assert!(visible(&lines).join("\n").contains("~~~"));
    assert!(lines.iter().all(|line| line.runs().is_empty()));
}

#[test]
fn lists_gain_bullets_numbers_and_indent() {
    let lines = render_body(&body("- a\n- b\n\n1. one\n2. two"), 78);
    assert_eq!(visible(&lines), vec!["• a", "• b", "", "1. one", "2. two"]);
    assert!(lines.iter().all(|line| line.runs().is_empty()));
}

#[test]
fn nested_lists_indent_two_spaces_per_level() {
    let lines = render_body(&body("- a\n  - deep"), 78);
    assert_eq!(visible(&lines), vec!["• a", "  • deep"]);
}

#[test]
fn task_markers_render_as_brackets() {
    let lines = render_body(&body("- [ ] todo\n- [x] done"), 78);
    assert_eq!(visible(&lines), vec!["• [ ] todo", "• [x] done"]);
}

#[test]
fn quotes_keep_text_and_gain_quote_style() {
    let lines = render_body(&body("> quoted words"), 78);
    assert_eq!(visible(&lines), vec!["quoted words"]);
    assert!(lines[0].runs()[0].style.contains(MdStyle::QUOTE));
}

#[test]
fn links_keep_text_and_append_the_url_dimmed() {
    let lines = render_body(&body("[docs](https://example.com/x)"), 78);
    assert_eq!(visible(&lines), vec!["docs <https://example.com/x>"]);
    let runs = lines[0].runs();
    assert_eq!(runs.len(), 2);
    assert!(runs[0].style.contains(MdStyle::LINK));
    assert!(runs[1].style.contains(MdStyle::LINK_URL));
}

#[test]
fn rule_fills_exactly_the_given_width() {
    let lines = render_body(&body("a\n\n---\n\nb"), 40);
    let rule: String = "\u{2500}".repeat(40);
    assert_eq!(
        visible(&lines),
        vec![
            "a".to_owned(),
            String::new(),
            rule,
            String::new(),
            "b".to_owned()
        ]
    );
    assert_eq!(lines[2].visible_len(), 40);
}

#[test]
fn tables_fall_back_to_plain_paragraphs() {
    let lines = render_body(&body("| a | b |\n| c | d |"), 78);
    let text = visible(&lines).join("\n");
    assert!(text.contains("| a | b |"), "pipes stay literal: {text:?}");
}

#[test]
fn runs_cover_styled_spans_exactly_without_gaps() {
    let lines = render_body(&body("x **bold mid** y"), 78);
    let line = &lines[0];
    let text = line.visible_text();
    let runs = line.runs();
    assert_eq!(runs.len(), 1);
    let run = runs[0];
    assert_eq!(&text[run.start..run.start + run.len], "bold mid");
}

#[test]
fn empty_and_blank_bodies_render_no_lines() {
    assert!(render_body(&[], 78).is_empty());
    assert!(render_body(&body(""), 78).is_empty());
    assert!(render_body(&body("\n\n"), 78).is_empty());
}

#[test]
fn slice_runs_clips_and_rebases_to_the_window() {
    let runs = vec![
        StyledRun {
            start: 0,
            len: 5,
            style: MdStyle::BOLD,
        },
        StyledRun {
            start: 8,
            len: 4,
            style: MdStyle::CODE,
        },
    ];
    assert_eq!(slice_runs(&runs, 0, 5), vec![runs[0]]);
    assert_eq!(
        slice_runs(&runs, 2, 10),
        vec![
            StyledRun {
                start: 0,
                len: 3,
                style: MdStyle::BOLD,
            },
            StyledRun {
                start: 6,
                len: 2,
                style: MdStyle::CODE,
            },
        ]
    );
    assert!(slice_runs(&runs, 5, 8).is_empty());
}
