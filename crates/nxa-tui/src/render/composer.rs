use super::*;

/// Builds the composer line with a reversed-video selection over
/// `[start, start + len)` draft characters. The caret rides at the head
/// (end) of the selection while focused; newlines split rows exactly as
/// the plain path renders them.
pub(super) fn composer_selected_line(
    draft: &str,
    start: usize,
    len: usize,
    focused: bool,
) -> Line<'static> {
    let end = start + len;
    let selected = Style::default().add_modifier(Modifier::REVERSED);
    let mut spans = Vec::new();
    let mut plain = String::new();
    let mut caret_done = !focused;
    let flush = |plain: &mut String, spans: &mut Vec<Span>| {
        if !plain.is_empty() {
            spans.push(Span::raw(std::mem::take(plain)));
        }
    };
    for (index, char) in draft.chars().enumerate() {
        if focused && !caret_done && index == end {
            flush(&mut plain, &mut spans);
            spans.push(Span::raw("▊"));
            caret_done = true;
        }
        if index >= start && index < end {
            flush(&mut plain, &mut spans);
            spans.push(Span::styled(char.to_string(), selected));
        } else {
            plain.push(char);
        }
    }
    if focused && !caret_done {
        flush(&mut plain, &mut spans);
        spans.push(Span::raw("▊"));
    }
    flush(&mut plain, &mut spans);
    Line::from(spans)
}
pub(super) fn composer_scroll(state: &AppState, area: Rect) -> (usize, usize) {
    let prefix: String = state
        .composer()
        .chars()
        .take(state.composer_caret())
        .collect();
    let row = prefix.bytes().filter(|&byte| byte == b'\n').count();
    let column = display_width(prefix.rsplit('\n').next().unwrap_or(""));
    let height = usize::from(area.height.saturating_sub(2)).max(1);
    let width = usize::from(area.width.saturating_sub(2)).max(1);
    (
        row.saturating_sub(height - 1),
        column.saturating_sub(width - 1),
    )
}
pub(super) fn render_composer(state: &AppState, area: Rect, buf: &mut Buffer, focus: Focus) {
    let theme = &state.settings().theme;
    // The composer border names the active agent mode: read-only modes
    // (plan and read-only customs) render amber, full-capability modes keep
    // the focused green. Unfocused keeps the plain border as before.
    let style = if focus == Focus::Composer {
        if state.mode().read_only {
            Style::default().fg(color(&theme.warning))
        } else {
            Style::default().fg(color(&theme.accent))
        }
    } else {
        Style::default()
    };
    // The selected model rides in the title, after the fixed marker every
    // existing test pins; an unselected model renders the bare title. The
    // mode rides right after the marker so the switch is always labeled.
    // The mode marker rides first; the model follows with its variant in
    // bright yellow inside normally-colored parens (`flash(max)`), hidden
    // entirely for the default variant.
    let mut title = vec![Span::raw(format!(
        " composer (fixed) · {} ",
        state.mode().id
    ))];
    if let Some(model) = state.active_model() {
        title.push(Span::raw(format!("· {model}")));
        if !state.variant().is_empty() {
            title.push(Span::raw("("));
            title.push(Span::styled(
                state.variant().to_owned(),
                Style::default().fg(color(&theme.completion_match)),
            ));
            title.push(Span::raw(")"));
        }
        if let Some(provider) = state.active_provider() {
            title.push(Span::raw(format!(" @ {provider}")));
        }
        title.push(Span::raw(" "));
    }
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(style)
        .title(Line::from(title));
    let inner = block.inner(area);
    block.render(area, buf);
    // An empty focused composer shows a dimmed invitation, but the caret
    // owns column zero either way: the hint never pushes it away.
    // In normal mode, an empty draft instead hints how to enter editing.
    // A nonempty draft remains visible in either mode.
    let draft = state.composer().to_owned();
    let selected = state.composer_selection_range();
    let show_caret = focus == Focus::Composer && state.caret_visible();
    let line = if draft.is_empty() && focus == Focus::Composer {
        // The hint never moves: the caret covers its first character
        // instead of taking a cell of its own, so blinking cannot make
        // the invitation jump back and forth.
        let hint = if state.active_run().is_some() && !state.is_finished() {
            if cfg!(target_os = "macos") {
                "Enter steer · ⌘ Enter queue · Shift+Enter newline"
            } else {
                "Enter steer · Ctrl+Enter queue · Shift+Enter newline"
            }
        } else {
            "Type a task or ask a question · @ project files"
        };
        let dim = Style::default().add_modifier(Modifier::DIM);
        if show_caret {
            let mut chars = hint.chars();
            match chars.next() {
                Some(first) => Line::from(vec![
                    Span::styled(
                        first.to_string(),
                        Style::default()
                            .add_modifier(Modifier::DIM)
                            .add_modifier(Modifier::REVERSED),
                    ),
                    Span::styled(chars.collect::<String>(), dim),
                ]),
                None => Line::from(vec![Span::raw("▊")]),
            }
        } else {
            Line::from(vec![Span::styled(hint, dim)])
        }
    } else if draft.is_empty() && focus == Focus::Viewport {
        Line::from(Span::styled(
            "Type i / o to edit · : commands",
            Style::default().add_modifier(Modifier::DIM),
        ))
    } else if let Some((start, len)) = selected {
        composer_selected_line(&draft, start, len, focus == Focus::Composer)
    } else if show_caret {
        // The caret covers the character it sits on (reversed video), so
        // moving it never reflows the draft; past the last character a
        // block glyph marks the insertion point instead.
        let caret = state.composer_caret().min(draft.chars().count());
        let before: String = draft.chars().take(caret).collect();
        let mut rest = draft.chars().skip(caret);
        let mut spans = vec![Span::raw(before)];
        match rest.next() {
            Some('\n') => {
                spans.push(Span::styled(
                    " ",
                    Style::default().add_modifier(Modifier::REVERSED),
                ));
                spans.push(Span::raw(format!("\n{}", rest.collect::<String>())));
            }
            Some(char) => {
                spans.push(Span::styled(
                    char.to_string(),
                    Style::default().add_modifier(Modifier::REVERSED),
                ));
                spans.push(Span::raw(rest.collect::<String>()));
            }
            None => spans.push(Span::raw("▊")),
        }
        Line::from(spans)
    } else {
        Line::from(draft)
    };
    let (scroll_y, scroll_x) = composer_scroll(state, area);
    let mut lines = vec![Line::default()];
    for span in line.spans {
        for (index, part) in span.content.split('\n').enumerate() {
            if index > 0 {
                lines.push(Line::default());
            }
            lines
                .last_mut()
                .unwrap()
                .spans
                .push(Span::styled(part.to_owned(), span.style));
        }
    }
    Paragraph::new(lines)
        .scroll((
            scroll_y.min(u16::MAX as usize) as u16,
            scroll_x.min(u16::MAX as usize) as u16,
        ))
        .render(inner, buf);
}
pub(super) fn render_footer(state: &AppState, area: Rect, buf: &mut Buffer, _focus: Focus) {
    let theme = &state.settings().theme;
    let animated = matches!(state.status(), "running" | "executing tool");
    let status = if animated {
        const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
        format!("{} {}", SPINNER[state.tool_spinner_frame()], state.status())
    } else {
        state.status().to_owned()
    };
    let status_style = if animated {
        Style::default()
            .fg(color(&theme.info))
            .add_modifier(Modifier::BOLD)
    } else if state.status() == "awaiting approval" {
        Style::default().fg(color(&theme.warning))
    } else {
        Style::default().fg(color(&theme.muted))
    };
    let context = match state.context_estimate() {
        Some((Some(tokens), window)) => {
            let percent = window.filter(|window| *window > 0).map_or_else(
                || "--".to_owned(),
                |window| format!("{}", u128::from(tokens) * 100 / u128::from(window)),
            );
            format!("~{:.1}K ({percent}%)", tokens as f64 / 1000.0)
        }
        _ => "--.-K (--%)".to_owned(),
    };
    let version_width = display_width(FOOTER_TAG).min(area.width as usize) as u16;
    let version_area = Rect::new(
        area.x + area.width.saturating_sub(version_width),
        area.y,
        version_width,
        area.height,
    );
    Paragraph::new(FOOTER_TAG)
        .alignment(Alignment::Right)
        .render(version_area, buf);
    let info = format!("{status}  {context}  ");
    let available = area.width.saturating_sub(version_width);
    let info_width = (display_width(&info).min(available as usize)) as u16;
    let info_area = Rect::new(
        area.x + available.saturating_sub(info_width),
        area.y,
        info_width,
        area.height,
    );
    Paragraph::new(Line::from(vec![
        Span::styled(status, status_style),
        Span::raw(format!("  {context}  ")),
    ]))
    .alignment(Alignment::Right)
    .render(info_area, buf);
    let right_width = info_width + version_width;

    if let Some(command) = state.command_line() {
        let text = format!(":{command}▊");
        let left_width = area.width.saturating_sub(right_width);
        if left_width > 0 {
            Paragraph::new(text)
                .style(Style::default().fg(color(&state.settings().theme.warning)))
                .render(Rect::new(area.x, area.y, left_width, area.height), buf);
        }
    }
}
