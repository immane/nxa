use super::*;

pub(super) fn render_header(state: &AppState, area: Rect, buf: &mut Buffer, _focus: Focus) {
    let theme = &state.settings().theme;
    let run = state
        .active_run()
        .map(|run| run.as_str())
        .unwrap_or("no run");
    let mut spans = vec![
        Span::styled(" nxa-tui ", Style::default().add_modifier(Modifier::BOLD)),
        Span::raw(HEADER_TAG),
        Span::styled(
            format!("run:{run} "),
            Style::default().fg(color(&theme.info)),
        ),
    ];
    // Keep the directory last so narrow frames preserve run/session identity.
    if let Some(label) = state.session_label() {
        spans.push(Span::raw(format!(" sess:{label}")));
    }
    if state.queued_prompts > 0 {
        spans.push(Span::styled(
            format!(" :queue {}", state.queued_prompts),
            Style::default().fg(color(&theme.info)),
        ));
    }
    #[cfg(feature = "session-tasks-internal")]
    if let Some(count) = state.running_tasks {
        spans.push(Span::styled(
            format!(" :tasks {count}"),
            Style::default().fg(color(&theme.accent)),
        ));
    }
    if let Some(dir) = state.project_dir() {
        spans.push(Span::raw(format!(" dir:{}", abbreviate_home(dir))));
    }
    // A live copy toast rides the top-right corner: right-aligned past the
    // content, shown only when it fits, so narrow frames clip it instead of
    // overlapping text. It lives outside the transcript by construction.
    if let Some(text) = state.toast() {
        let used: usize = spans
            .iter()
            .map(|span| display_width(span.content.as_ref()))
            .sum();
        let mark = text.chars().count();
        if used + mark < area.width as usize {
            spans.push(Span::raw(" ".repeat(area.width as usize - used - mark)));
            spans.push(Span::styled(
                text.to_owned(),
                Style::default()
                    .fg(color(&theme.selected_text))
                    .bg(color(&theme.accent)),
            ));
        }
    }
    let header = Paragraph::new(Line::from(spans));
    header.render(area, buf);
}
pub(super) fn render_body(state: &mut AppState, area: Rect, buf: &mut Buffer) {
    let (width, height) = (area.width as usize, area.height as usize);
    // A one-cell scrollbar appears only when history exceeds the window; the
    // text then wraps one cell narrower so the bar never covers content.
    let needs_bar = state.total_height(width.saturating_sub(1).max(1)) > height;
    let text_width = if needs_bar && width > 1 {
        width - 1
    } else {
        width
    };
    // Reserve one row for the indicator before materializing the window, so
    // the live tail is never the line clipped away. Heights are cached, so
    // this probe neither re-measures nor re-renders history.
    let banner = state.truncation_indicator(text_width, height);
    let content_height = if banner {
        height.saturating_sub(1).max(1)
    } else {
        height
    };
    state.set_viewport(text_width, content_height);
    let view = state.visible_lines(text_width, content_height);
    let truncated = view.hidden_above > 0 || view.retention_truncated;
    let mut lines: Vec<Line> = Vec::with_capacity(content_height + 1);
    // Welcome hero: while the whole conversation fits the window, the logo
    // owns the top of the body and content grows beneath it. Once history
    // exceeds the window the hero yields every row to content, so it scrolls
    // away naturally instead of competing for space.
    let used = view.lines.len() + usize::from(truncated);
    if !truncated
        && text_width >= LOGO_WIDTH as usize
        && text_width >= display_width(EMPTY_SUBTITLE)
        && used + EMPTY_ROWS <= content_height
    {
        lines.extend(hero_lines());
    } else if !truncated && text_width >= WORDMARK.len() && used + WORDMARK_ROWS <= content_height {
        lines.extend(wordmark_lines_with_theme(&state.settings().theme));
    }
    if truncated {
        lines.push(Line::from(Span::styled(
            // Short enough to survive narrow frames: the bound notice must
            // itself never be clipped away.
            format!("… {}↑ presentation-truncated", view.hidden_above),
            Style::default()
                .fg(color(&state.settings().theme.warning))
                .add_modifier(Modifier::DIM),
        )));
    }
    // Drag-selection highlight: window-anchored ranges merge onto the
    // existing runs, so markdown styling survives under the selection.
    let selected = state.selection_body_rows(&view.lines);
    let selected_row = |index: usize| -> Option<(usize, usize)> {
        selected.as_ref().and_then(|rows| {
            rows.iter()
                .find(|(row, _, _)| *row == index)
                .map(|(_, start, len)| (*start, *len))
        })
    };
    for (index, (line, runs)) in view.lines.iter().zip(&view.styles).enumerate() {
        let mut rendered = match selected_row(index) {
            Some((start, len)) => styled_line_with_theme(
                line,
                &merge_selected(runs, start, len),
                &state.settings().theme,
            ),
            None => styled_line_with_theme(line, runs, &state.settings().theme),
        };
        if let Some(kind) = view.titles[index] {
            rendered = rendered.style(entry_title_style_with_theme(kind, &state.settings().theme));
        }
        lines.push(rendered);
    }
    let shown = view.lines.len();
    let content_offset = lines.len().saturating_sub(shown);
    let text_area = Rect {
        width: text_width as u16,
        ..area
    };
    Paragraph::new(lines).render(text_area, buf);
    // Pointer geometry for mouse mapping: body origin, content width, and
    // how many leading rows (hero, truncation notice) sit above the
    // content. Content rows map 1:1 onto the window lines.
    state.set_pointer_geometry(PointerGeometry {
        body_x: area.x,
        body_y: area.y,
        text_width,
        content_offset,
        content_len: shown,
        ..state.pointer_geometry()
    });
    if needs_bar && width > 1 {
        let total = state.total_height(text_width);
        // ratatui places the thumb at the end of the track when `position`
        // reaches `content_length - 1`. The scrollable span is the history
        // above the viewport, not the full history: passing `total` here
        // leaves the thumb short of the bottom by one viewport's worth of
        // content. Adding the viewport back through `viewport_content_length`
        // then maps the thumb across the full track.
        let scrollable = total.saturating_sub(content_height);
        let mut bar = ScrollbarState::new(scrollable + 1)
            .position(view.hidden_above)
            .viewport_content_length(content_height);
        let bar_area = Rect {
            x: area.x + area.width.saturating_sub(1),
            width: 1,
            ..area
        };
        Scrollbar::new(ScrollbarOrientation::VerticalRight)
            .begin_symbol(None)
            .end_symbol(None)
            .track_symbol(None)
            .thumb_symbol("▐")
            .render(bar_area, buf, &mut bar);
    }
}
