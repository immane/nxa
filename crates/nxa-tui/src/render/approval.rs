use super::*;

/// Builds the bounded, wrapped approval card. The compact card shows all
/// fields when they fit, otherwise the leading detail plus an explicit lock
/// row and no decision affordance. The expanded view shows the full
/// (untruncated) operation detail in a bounded scrollable panel with an
/// explicit scroll indicator and a hint row that keeps deny reachable.
pub(super) fn approval_layout(
    card: &PendingApprovalCard,
    run: Option<&str>,
    args: Option<&str>,
    area: Rect,
    composer_body: u16,
    detail_open: bool,
    detail_scroll: usize,
) -> ApprovalLayout {
    let inner_width = area.width.saturating_sub(2).max(1) as usize;
    // Reserve header, footer, composer chrome, and one body row first; the
    // card may grow into whatever remains, never beyond it.
    let available = area.height.saturating_sub(1 + 1 + (composer_body + 2) + 1);
    let rows_cap = available.max(APPROVAL_MIN_ROWS);
    let detail_fields = approval_detail_fields(card, run, args);
    let detail_rows: usize = detail_fields
        .iter()
        .map(|field| wrapped_height(field, inner_width))
        .sum();
    if detail_open {
        return expanded_approval_layout(
            &detail_fields,
            detail_rows,
            inner_width,
            rows_cap,
            detail_scroll,
        );
    }
    let inner_cap = rows_cap.saturating_sub(2).max(1) as usize;
    let mut fields = detail_fields;
    fields.push("[a] allow once   [d] deny   [i] inspect   [esc] park (no decision)".to_owned());
    fields.push("decisions go through the runtime only; previews never authorize".to_owned());
    let clipped = detail_rows > inner_cap;
    let mut lines = Vec::new();
    if clipped {
        // The lock row replaces the decision affordance; it must be visible.
        let warning_rows = wrapped_height(APPROVAL_LOCK, inner_width).min(inner_cap);
        let budget = inner_cap.saturating_sub(warning_rows);
        push_fields(&fields, inner_width, budget, &mut lines);
        push_wrapped(APPROVAL_LOCK, inner_width, warning_rows, &mut lines);
    } else {
        push_fields(&fields, inner_width, inner_cap, &mut lines);
    }
    let rows = (lines.len() as u16 + 2).max(APPROVAL_MIN_ROWS);
    ApprovalLayout {
        lines,
        rows,
        inner_width,
        detail_rows,
        view_rows: inner_cap,
        scroll: 0,
        clipped,
        expanded: false,
    }
}
/// The expanded view uses every row the frame can spare and materializes
/// only the visible slice of the full detail. The last inner row is the hint
/// row, so deny stays reachable even mid-scroll.
pub(super) fn expanded_approval_layout(
    detail_fields: &[String],
    detail_rows: usize,
    inner_width: usize,
    rows_cap: u16,
    detail_scroll: usize,
) -> ApprovalLayout {
    let rows = rows_cap;
    let inner_rows = rows.saturating_sub(2) as usize;
    let hint_rows = usize::from(inner_rows >= 2);
    let view_rows = inner_rows.saturating_sub(hint_rows).max(1);
    let max_scroll = detail_rows.saturating_sub(view_rows);
    let scroll = detail_scroll.min(max_scroll);
    let mut lines = Vec::new();
    push_detail_range(detail_fields, inner_width, scroll, view_rows, &mut lines);
    if hint_rows == 1 {
        lines.push(
            if detail_rows > 0 && scroll.saturating_add(view_rows) >= detail_rows {
                "[a] allow once  [d] deny  i/esc close (all detail seen)".to_owned()
            } else {
                "[d] deny  i/esc close · allow locked until detail end".to_owned()
            },
        );
    }
    ApprovalLayout {
        lines,
        rows,
        inner_width,
        detail_rows,
        view_rows,
        scroll,
        clipped: detail_rows > view_rows,
        expanded: true,
    }
}
/// Full operation detail shared by the compact and expanded views. The
/// deadline is a monotonic run-elapsed reading from the runtime notice, not
/// a wall-clock or remaining time.
pub(super) fn approval_detail_fields(
    card: &PendingApprovalCard,
    run: Option<&str>,
    args: Option<&str>,
) -> Vec<String> {
    let mut fields = vec![
        format!("operation: {}", card.summary),
        format!("scope: {}", card.scope_summary),
    ];
    if let Some(args) = args {
        fields.push(format!("args: {args}"));
    }
    fields.extend([
        format!("call:{} run:{}", card.call.as_str(), run.unwrap_or("?")),
        format!(
            "grant:{} runtime-bound; deadline {}s run-elapsed (monotonic, rechecked at dispatch)",
            card.approval.as_str(),
            card.expires_at_elapsed.as_secs(),
        ),
    ]);
    fields
}
/// Materializes fields up to `budget` rows, never more.
pub(super) fn push_fields(fields: &[String], width: usize, budget: usize, out: &mut Vec<String>) {
    for field in fields {
        if out.len() >= budget {
            return;
        }
        push_wrapped(field, width, budget, out);
    }
}
/// Materializes only wrapped rows `skip..skip + take` of the full detail.
/// Chunk counts match [`wrapped_height`] so layout and measurement cannot
/// drift, and skipped rows are never allocated.
pub(super) fn push_detail_range(
    fields: &[String],
    width: usize,
    skip: usize,
    take: usize,
    out: &mut Vec<String>,
) {
    if take == 0 {
        return;
    }
    let width = width.max(1);
    let limit = skip.saturating_add(take);
    let mut index = 0usize;
    for field in fields {
        if index >= limit {
            break;
        }
        if field.is_empty() {
            if index >= skip {
                out.push(String::new());
            }
            index += 1;
            continue;
        }
        for chunk in chunks(field, width) {
            if index >= limit {
                break;
            }
            if index >= skip {
                out.push(chunk.to_owned());
            }
            index += 1;
        }
    }
}
/// Hard-wrapped chunks of one logical line, stopped at `budget` rows. Chunk
/// counts match [`wrapped_height`] so layout and measurement cannot drift.
pub(super) fn push_wrapped(text: &str, width: usize, budget: usize, out: &mut Vec<String>) {
    if budget == 0 {
        return;
    }
    if text.is_empty() {
        out.push(String::new());
        return;
    }
    let width = width.max(1);
    for chunk in chunks(text, width) {
        if out.len() >= budget {
            break;
        }
        out.push(chunk.to_owned());
    }
}
#[cfg(test)]
pub(super) fn render_approval(layout: &ApprovalLayout, area: Rect, buf: &mut Buffer) {
    render_approval_with_theme(
        layout,
        area,
        buf,
        &ThemeSettings::default(),
        Focus::ApprovalCard,
    );
}
pub(super) fn render_approval_with_theme(
    layout: &ApprovalLayout,
    area: Rect,
    buf: &mut Buffer,
    theme: &ThemeSettings,
    focus: Focus,
) {
    let title = if focus == Focus::Viewport {
        " approval unfocused · Tab to focus ".to_owned()
    } else if focus == Focus::Composer {
        " approval unfocused · Esc then Tab to focus ".to_owned()
    } else if layout.expanded {
        let end = layout
            .scroll
            .saturating_add(layout.view_rows)
            .min(layout.detail_rows);
        format!(
            " approval detail {}-{}/{} · PgUp/PgDn · i/esc close ",
            layout.scroll.saturating_add(1),
            end,
            layout.detail_rows,
        )
    } else if layout.clipped {
        " approval required (detail clipped · [i] inspect) ".to_owned()
    } else {
        " approval required: allow-once / deny ".to_owned()
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(
            Style::default()
                .fg(color(&theme.danger))
                .add_modifier(Modifier::BOLD),
        )
        .title(Line::from(title));
    let inner = block.inner(area);
    block.render(area, buf);
    let last = layout.lines.len().saturating_sub(1);
    let lines: Vec<Line> = layout
        .lines
        .iter()
        .enumerate()
        .map(|(index, text)| {
            let hint_row = index == last && (layout.expanded || layout.clipped);
            let style = if hint_row && text.starts_with("[a] allow once") {
                Style::default().fg(color(&theme.accent))
            } else if hint_row {
                Style::default()
                    .fg(color(&theme.warning))
                    .add_modifier(Modifier::BOLD)
            } else if text.starts_with("[a] allow once") {
                Style::default().fg(color(&theme.accent))
            } else if text.starts_with("decisions go") {
                Style::default().add_modifier(Modifier::DIM)
            } else {
                Style::default()
            };
            Line::from(Span::styled(text.clone(), style))
        })
        .collect();
    Paragraph::new(lines).render(inner, buf);
}
