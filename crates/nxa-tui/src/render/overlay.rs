use super::*;

/// Renders completion candidates next to the input that owns them. Command
/// suggestions sit immediately above the composer. This keeps both editable
/// text areas and the footer unobscured.
pub(super) fn render_completions(state: &AppState, area: Rect, composer: Rect, buf: &mut Buffer) {
    let theme = &state.settings().theme;
    let items = state.completions();
    if items.is_empty() || area.width < 16 {
        return;
    }
    let command_mode = state.command_line().is_some();
    // Keep both the composer draft and the footer command line unobscured.
    // The popup occupies the viewport immediately above the composer.
    let anchor_y = composer.y;
    let available = anchor_y.saturating_sub(area.y.saturating_add(1));
    if available < 3 {
        return;
    }
    let rows = items.len().min(5).min(available.saturating_sub(2) as usize);
    if rows == 0 {
        return;
    }
    let height = rows as u16 + 2;
    let width = area.width.min(72);
    let popup = Rect::new(area.x, anchor_y.saturating_sub(height), width, height);
    Clear.render(popup, buf);
    for y in popup.top()..popup.bottom() {
        for x in popup.left()..popup.right() {
            buf.get_mut(x, y)
                .set_fg(color(&theme.foreground))
                .set_bg(color(&theme.modal_background))
                .set_symbol(" ");
        }
    }
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(
            Style::default()
                .fg(color(&theme.muted))
                .bg(color(&theme.modal_background)),
        )
        .title(if command_mode {
            " commands "
        } else {
            " project files "
        })
        .title_bottom(" ↑↓ move · Enter/Tab insert · Esc close ");
    let inner = block.inner(popup);
    block.render(popup, buf);
    let first = state.completion_window_start(rows);
    for (row, (index, item)) in items.iter().enumerate().skip(first).take(rows).enumerate() {
        let selected = state.completion_is_selected(index);
        let background = if selected {
            color(&theme.selected_background)
        } else {
            color(&theme.modal_background)
        };
        let mut spans = vec![Span::styled(
            item.label.as_str(),
            Style::default()
                .fg(if selected {
                    color(&theme.completion_match)
                } else {
                    color(&theme.completion_text)
                })
                .bg(background)
                .add_modifier(if selected {
                    Modifier::BOLD
                } else {
                    Modifier::empty()
                }),
        )];
        if !item.info.is_empty() {
            spans.push(Span::styled(
                format!("  ·  {}", item.info),
                Style::default().fg(color(&theme.secondary)).bg(background),
            ));
        }
        Paragraph::new(Line::from(spans)).render(
            Rect::new(inner.x, inner.y + row as u16, inner.width, 1),
            buf,
        );
    }
}
/// Centered modal dialog, painted last so it sits above every region.
/// Dialog geometry clamps to the frame on narrow or short terminals.
pub(super) fn render_overlay(state: &AppState, area: Rect, buf: &mut Buffer) {
    let theme = &state.settings().theme;
    if !state.overlay_open() {
        return;
    }
    if state.help_open() {
        render_help_dialog(state, area, buf);
        return;
    }
    let matches = state.picker_matches();
    let visible = matches
        .len()
        .min(state.settings().display.picker_visible_rows)
        .min(area.height.saturating_sub(5).max(1) as usize);
    state.record_picker_page_rows(
        state
            .settings()
            .display
            .picker_visible_rows
            .min(area.height.saturating_sub(5).max(1) as usize),
    );
    // Prefer a 24..=56-cell dialog, shrinking with the frame on tiny
    // terminals instead of overflowing it.
    let preferred_width = if state.session_picker_open() { 88 } else { 56 };
    let width = match area.width.saturating_sub(4).min(preferred_width) {
        narrow if narrow < 24 => narrow.min(area.width),
        wide => wide,
    };
    // Filter row plus visible matches inside the border; an empty match
    // list still reserves its explicit notice row.
    let height = (visible.max(1) as u16 + 3).min(area.height);
    let popup = Rect::new(
        area.x + area.width.saturating_sub(width) / 2,
        area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    );
    Clear.render(popup, buf);
    // Opaque backdrop: cleared cells would otherwise let a transparent
    // terminal background (wallpaper, compositor blur) show through the
    // dialog, mixing it with the conversation behind it.
    for y in popup.top()..popup.bottom() {
        for x in popup.left()..popup.right() {
            buf.get_mut(x, y)
                .set_fg(color(&theme.foreground))
                .set_bg(color(&theme.modal_background))
                .set_symbol(" ");
        }
    }
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(
            Style::default()
                .fg(color(&theme.accent))
                .bg(color(&theme.modal_background)),
        )
        .title(if state.session_picker_open() {
            " sessions · Ctrl+S "
        } else {
            " model "
        })
        .title_bottom(" ↑↓ navigate · enter select · esc close ");
    let inner = block.inner(popup);
    block.render(popup, buf);
    if inner.height == 0 {
        return;
    }
    let selected = state.picker_selected().min(matches.len().saturating_sub(1));
    let start = selected
        .saturating_add(1)
        .saturating_sub(visible)
        .min(matches.len().saturating_sub(visible));
    let mut rows = Vec::with_capacity(visible + 1);
    rows.push(Line::from(vec![
        Span::raw("> "),
        Span::raw(state.picker_filter().to_owned()),
        Span::raw("▊"),
    ]));
    let active = state.active_model().map(str::to_owned);
    for (row, index) in matches.iter().skip(start).take(visible).enumerate() {
        let mut label = if state.session_picker_open() {
            let Some(choice) = state.session_choices().get(*index) else {
                continue;
            };
            sanitize(&choice.label)
        } else {
            let Some(choice) = state.model_choices().get(*index) else {
                continue;
            };
            let mut label = format!("{} @ {}", choice.id, choice.provider);
            if active.as_deref() == Some(choice.id.as_str()) {
                label.push_str(" ●");
            }
            label
        };
        // Hard-truncate to the popup width so long labels cannot overflow.
        label = label
            .chars()
            .take(inner.width.saturating_sub(2) as usize)
            .collect();
        if start + row == selected {
            rows.push(Line::from(vec![
                Span::raw("▸ "),
                Span::styled(label, Style::default().add_modifier(Modifier::REVERSED)),
            ]));
        } else {
            rows.push(Line::from(vec![Span::raw("  "), Span::raw(label)]));
        }
    }
    if matches.is_empty() {
        rows.push(Line::from(vec![Span::styled(
            "(no matches)",
            Style::default().add_modifier(Modifier::DIM),
        )]));
    }
    Paragraph::new(rows).render(inner, buf);
}
