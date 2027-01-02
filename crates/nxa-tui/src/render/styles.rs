use super::*;

/// Maps width-neutral Markdown style bits to terminal styling. Only color
/// and modifiers change; the visible text (and its measured width) is
/// untouched.
pub(super) fn markdown_style_with_theme(style: MdStyle, theme: &ThemeSettings) -> Style {
    let mut out = Style::default();
    if style.contains(MdStyle::BOLD) || style.contains(MdStyle::HEADING) {
        out = out.add_modifier(Modifier::BOLD);
    }
    if style.contains(MdStyle::ITALIC) || style.contains(MdStyle::QUOTE) {
        out = out.add_modifier(Modifier::ITALIC);
    }
    if style.contains(MdStyle::STRIKE) {
        out = out.add_modifier(Modifier::CROSSED_OUT);
    }
    if style.contains(MdStyle::LINK) {
        out = out.add_modifier(Modifier::UNDERLINED);
    }
    if style.contains(MdStyle::SELECTED) {
        out = out.add_modifier(Modifier::REVERSED);
    }
    if style.contains(MdStyle::CODE) {
        out = out.fg(color(&theme.markdown_code));
    } else if style.contains(MdStyle::HEADING) {
        out = out.fg(color(&theme.markdown_heading));
    } else if style.contains(MdStyle::LINK) {
        out = out.fg(color(&theme.markdown_link));
    } else if style.contains(MdStyle::LINK_URL) || style.contains(MdStyle::QUOTE) {
        out = out.add_modifier(Modifier::DIM);
    }
    out
}
/// Builds one body row from its visible text and style runs. Runs hold
/// character offsets in line coordinates; gaps stay unstyled. An empty run
/// list takes the plain fast path with identical output.
/// Overlays one `(start, len)` highlight window onto sorted,
/// non-overlapping style runs, splitting at every boundary so the
/// output stays sorted and non-overlapping with combined styles.
/// Unstyled gaps inside the window gain the overlay style on a plain
/// base, so the highlight never drops characters.
pub(super) fn merge_selected(runs: &[StyledRun], start: usize, len: usize) -> Vec<StyledRun> {
    if len == 0 {
        return runs.to_vec();
    }
    let end = start + len;
    let mut bounds = vec![start, end];
    for run in runs {
        let (rs, re) = (run.start, run.start + run.len);
        if re <= start || rs >= end {
            continue;
        }
        bounds.push(rs.max(start));
        bounds.push(re.min(end));
    }
    bounds.sort_unstable();
    bounds.dedup();
    let style_at = |pos: usize| -> MdStyle {
        runs.iter()
            .find(|run| pos >= run.start && pos < run.start + run.len)
            .map(|run| run.style)
            .unwrap_or(MdStyle::PLAIN)
    };
    // Runs outside the window pass through; straddling runs keep their
    // outer slices; the window itself rebuilds from the boundaries.
    let mut merged = Vec::with_capacity(runs.len() + bounds.len());
    for run in runs {
        let (rs, re) = (run.start, run.start + run.len);
        if re <= start || rs >= end {
            merged.push(*run);
        } else {
            if rs < start {
                merged.push(StyledRun {
                    start: rs,
                    len: start - rs,
                    style: run.style,
                });
            }
            if re > end {
                merged.push(StyledRun {
                    start: end,
                    len: re - end,
                    style: run.style,
                });
            }
        }
    }
    let mut pieces: Vec<StyledRun> = Vec::with_capacity(bounds.len());
    for pair in bounds.windows(2) {
        let (from, to) = (pair[0], pair[1]);
        if from < to {
            pieces.push(StyledRun {
                start: from,
                len: to - from,
                style: style_at(from).union(MdStyle::SELECTED),
            });
        }
    }
    // Splice the rebuilt window between the untouched runs.
    let mut out = Vec::with_capacity(merged.len() + pieces.len());
    out.extend(
        merged
            .iter()
            .filter(|run| run.start + run.len <= start)
            .copied(),
    );
    out.extend(pieces);
    out.extend(merged.iter().filter(|run| run.start >= end).copied());
    out
}
#[cfg(test)]
pub(super) fn styled_line(text: &str, runs: &[StyledRun]) -> Line<'static> {
    styled_line_with_theme(text, runs, &ThemeSettings::default())
}
pub(super) fn styled_line_with_theme(
    text: &str,
    runs: &[StyledRun],
    theme: &ThemeSettings,
) -> Line<'static> {
    if runs.is_empty() {
        return Line::from(text.to_owned());
    }
    // Character offsets to byte offsets (runs never split UTF-8).
    let bytes: Vec<usize> = text
        .char_indices()
        .map(|(offset, _)| offset)
        .chain(std::iter::once(text.len()))
        .collect();
    let byte_at =
        |char_index: usize| -> usize { bytes.get(char_index).copied().unwrap_or(text.len()) };
    let mut spans = Vec::with_capacity(runs.len() * 2 + 1);
    let mut cursor = 0usize;
    for run in runs {
        let from = byte_at(run.start);
        let to = byte_at(run.start + run.len);
        if from > byte_at(cursor) {
            spans.push(Span::raw(text[byte_at(cursor)..from].to_owned()));
        }
        if from < to {
            spans.push(Span::styled(
                text[from..to].to_owned(),
                markdown_style_with_theme(run.style, theme),
            ));
        }
        cursor = cursor.max(run.start + run.len);
    }
    if cursor < text.chars().count() {
        spans.push(Span::raw(text[byte_at(cursor)..].to_owned()));
    }
    Line::from(spans)
}
#[cfg(test)]
pub(super) fn entry_title_style(kind: EntryKind) -> Style {
    entry_title_style_with_theme(kind, &ThemeSettings::default())
}
pub(super) fn entry_title_style_with_theme(kind: EntryKind, theme: &ThemeSettings) -> Style {
    match kind {
        EntryKind::User => Style::default()
            .fg(color(&theme.user_title))
            .add_modifier(Modifier::BOLD),
        EntryKind::Assistant => Style::default()
            .fg(color(&theme.assistant_title))
            .add_modifier(Modifier::BOLD),
        EntryKind::Reasoning => Style::default()
            .fg(Color::Rgb(192, 132, 252))
            .add_modifier(Modifier::BOLD),
        EntryKind::Tool => Style::default()
            .fg(color(&theme.tool_title))
            .add_modifier(Modifier::BOLD),
        EntryKind::System => Style::default().fg(color(&theme.system_title)),
    }
}
/// Welcome hero rows: the scaled nxa mark plus breathing room and the
/// subtitle, left-aligned in a `width`-wide body. The caller guarantees the
/// fit, so no row exceeds `width`.
pub(super) fn hero_lines() -> Vec<Line<'static>> {
    let mut lines = Vec::with_capacity(EMPTY_ROWS);
    lines.push(Line::from(""));
    for row in LOGO {
        // The first six cells are the chevron; the rest is the wordmark.
        // Match the preview: chevron in #39FF88, letters in the terminal's
        // default foreground.
        let split = row
            .char_indices()
            .nth(LOGO_LEAD_CELLS)
            .map(|(offset, _)| offset)
            .unwrap_or(row.len());
        let (lead, rest) = row.split_at(split);
        lines.push(Line::from(vec![
            Span::styled(lead.to_owned(), Style::default().fg(LOGO_GREEN)),
            Span::styled(rest.to_owned(), Style::default()),
        ]));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        EMPTY_SUBTITLE.to_owned(),
        Style::default().add_modifier(Modifier::DIM),
    )));
    lines
}
/// Small-terminal hero: the wordmark plus subtitle, left-aligned. Two rows.
pub(super) fn wordmark_lines_with_theme(theme: &ThemeSettings) -> Vec<Line<'static>> {
    vec![
        Line::from(Span::styled(
            WORDMARK.to_owned(),
            Style::default()
                .fg(color(&theme.accent))
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            EMPTY_SUBTITLE.to_owned(),
            Style::default().add_modifier(Modifier::DIM),
        )),
    ]
}
