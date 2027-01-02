use super::tests::{body, visible};
use super::*;

#[test]
fn blocks_breathe_with_one_air_row_between_them() {
    let lines = render_body(
        &body("# Title\n\nfirst para\n\n- a\n- b\n\n> quoted\n\nlast"),
        78,
    );
    assert_eq!(
        visible(&lines),
        vec![
            "Title",
            "",
            "first para",
            "",
            "• a",
            "• b",
            "",
            "quoted",
            "",
            "last",
        ]
    );
}

#[test]
fn single_blocks_and_plain_lines_gain_no_air() {
    assert_eq!(
        visible(&render_body(&body("just one"), 78)),
        vec!["just one"]
    );
    assert_eq!(
        visible(&render_body(&body("row one\nrow two"), 78)),
        vec!["row one", "row two"],
    );
}

#[test]
fn code_blocks_keep_inner_blanks_and_gain_outer_air() {
    let lines = render_body(&body("before\n\n```\nx = 1;\n\ny = 2;\n```\n\nafter"), 78);
    assert_eq!(
        visible(&lines),
        vec!["before", "", "x = 1;", "", "y = 2;", "", "after"]
    );
}

#[test]
fn tables_render_header_separator_and_rows() {
    let lines = render_body(&body("| a | b |\n|---|---|\n| 1 | 2 |"), 78);
    assert_eq!(
        visible(&lines),
        vec![
            "\u{256d}\u{2500}\u{2500}\u{2500}\u{252c}\u{2500}\u{2500}\u{2500}\u{256e}",
            "\u{2502} a \u{2502} b \u{2502}",
            "\u{251c}\u{2500}\u{2500}\u{2500}\u{253c}\u{2500}\u{2500}\u{2500}\u{2524}",
            "\u{2502} 1 \u{2502} 2 \u{2502}",
            "\u{2570}\u{2500}\u{2500}\u{2500}\u{2534}\u{2500}\u{2500}\u{2500}\u{256f}",
        ]
    );
    // The header row carries the bold style; rules stay plain.
    assert!(lines[1].runs()[0].style.contains(MdStyle::BOLD));
    assert!(lines[2].runs().is_empty());
}

#[test]
fn tables_honor_alignment_markers() {
    let lines = render_body(&body("| l | r | c |\n|:--|--:|:--:|\n| ab | cd | ef |"), 78);
    assert_eq!(
        visible(&lines),
        vec![
            "\u{256d}\u{2500}\u{2500}\u{2500}\u{2500}\u{252c}\u{2500}\u{2500}\u{2500}\u{2500}\u{252c}\u{2500}\u{2500}\u{2500}\u{2500}\u{256e}",
            "\u{2502} l  \u{2502}  r \u{2502} c  \u{2502}",
            "\u{251c}\u{2500}\u{2500}\u{2500}\u{2500}\u{253c}\u{2500}\u{2500}\u{2500}\u{2500}\u{253c}\u{2500}\u{2500}\u{2500}\u{2500}\u{2524}",
            "\u{2502} ab \u{2502} cd \u{2502} ef \u{2502}",
            "\u{2570}\u{2500}\u{2500}\u{2500}\u{2500}\u{2534}\u{2500}\u{2500}\u{2500}\u{2500}\u{2534}\u{2500}\u{2500}\u{2500}\u{2500}\u{256f}",
        ]
    );
}

#[test]
fn tables_shrink_wide_columns_and_wrap_cells() {
    let lines = render_body(&body("| a | b |\n|---|---|\n| 0123456789abcdef | x |"), 20);
    for line in &lines {
        assert!(
            line.visible_len() <= 20,
            "every table row fits: {:?}",
            line.visible_text()
        );
    }
    let text = visible(&lines).join("\n");
    assert!(text.contains("0123456789ab"), "{text:?}");
    assert!(text.contains("\u{2502} cdef"), "{text:?}");
}

#[test]
fn tables_keep_empty_cells_aligned() {
    let lines = render_body(&body("| a | b |\n|---|---|\n|  | 2 |"), 78);
    assert_eq!(
        visible(&lines),
        vec![
            "\u{256d}\u{2500}\u{2500}\u{2500}\u{252c}\u{2500}\u{2500}\u{2500}\u{256e}",
            "\u{2502} a \u{2502} b \u{2502}",
            "\u{251c}\u{2500}\u{2500}\u{2500}\u{253c}\u{2500}\u{2500}\u{2500}\u{2524}",
            "\u{2502}   \u{2502} 2 \u{2502}",
            "\u{2570}\u{2500}\u{2500}\u{2500}\u{2534}\u{2500}\u{2500}\u{2500}\u{256f}",
        ]
    );
}

#[test]
fn tables_measure_columns_in_cells() {
    // "中" needs 2 cells: the column sizes 4 cells, not 2 chars.
    let lines = render_body(&body("| \u{4e2d}\u{6587} | x |\n|---|---|\n| 1 | 2 |"), 78);
    assert_eq!(
        visible(&lines),
        vec![
            "\u{256d}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{252c}\u{2500}\u{2500}\u{2500}\u{256e}",
            "\u{2502} \u{4e2d}\u{6587} \u{2502} x \u{2502}",
            "\u{251c}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{253c}\u{2500}\u{2500}\u{2500}\u{2524}",
            "\u{2502} 1    \u{2502} 2 \u{2502}",
            "\u{2570}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2534}\u{2500}\u{2500}\u{2500}\u{256f}",
        ]
    );
    for line in &lines {
        assert!(line.visible_len() <= 12, "{line:?}");
    }
}

#[test]
fn tables_style_inline_content_inside_cells() {
    let lines = render_body(&body("| a |\n|---|\n| **b** |"), 78);
    assert_eq!(
        visible(&lines),
        vec![
            "\u{256d}\u{2500}\u{2500}\u{2500}\u{256e}",
            "\u{2502} a \u{2502}",
            "\u{251c}\u{2500}\u{2500}\u{2500}\u{2524}",
            "\u{2502} b \u{2502}",
            "\u{2570}\u{2500}\u{2500}\u{2500}\u{256f}",
        ]
    );
    let runs = lines[3].runs();
    assert_eq!(runs.len(), 1);
    assert!(runs[0].style.contains(MdStyle::BOLD));
}

#[test]
fn footnote_reference_links_and_definition_appends() {
    let lines = render_body(&body("see this[^1].\n\n[^1]: the note"), 78);
    assert_eq!(visible(&lines), vec!["see this[^1].", "", "[^1]: the note"]);
    let runs = lines[0].runs();
    assert_eq!(runs.len(), 1);
    assert!(runs[0].style.contains(MdStyle::LINK));
}

#[test]
fn footnote_without_definition_stays_literal() {
    let lines = render_body(&body("see this[^9]."), 78);
    assert_eq!(visible(&lines), vec!["see this[^9]."]);
}

#[test]
fn footnote_definition_continuations_align() {
    let lines = render_body(&body("a[^1]\n\n[^1]: first\n  second"), 78);
    assert_eq!(
        visible(&lines),
        vec!["a[^1]", "", "[^1]: first", "      second"]
    );
}

#[test]
fn math_renders_literally_code_styled() {
    let lines = render_body(&body("solve $x^2$ now"), 78);
    assert_eq!(visible(&lines), vec!["solve $x^2$ now"]);
    assert!(lines[0].runs()[0].style.contains(MdStyle::CODE));
    let block = render_body(&body("$$\nx^2\n$$"), 78);
    assert_eq!(visible(&block), vec!["$$", "x^2", "$$"]);
}

#[test]
fn definition_lists_indent_the_definition() {
    let lines = render_body(&body("term\n: the explanation"), 78);
    assert_eq!(visible(&lines), vec!["term", "  the explanation"]);
}

#[test]
fn admonitions_keep_a_bold_label() {
    let lines = render_body(&body("> [!NOTE]\n> careful"), 78);
    assert_eq!(visible(&lines), vec!["[!NOTE]", "careful"]);
    assert!(lines[0].runs()[0].style.contains(MdStyle::BOLD));
    assert!(lines[1].runs()[0].style.contains(MdStyle::QUOTE));
}

#[test]
fn heading_attributes_are_consumed_not_shown() {
    let lines = render_body(&body("# Title {#custom}"), 78);
    assert_eq!(visible(&lines), vec!["Title"]);
}
