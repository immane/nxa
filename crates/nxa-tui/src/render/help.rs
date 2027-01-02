use super::*;

pub(super) fn help_section_with_theme(title: &str, theme: &ThemeSettings) -> Line<'static> {
    Line::from(Span::styled(
        format!(" {title} "),
        Style::default()
            .fg(color(&theme.accent))
            .add_modifier(Modifier::BOLD),
    ))
}
pub(super) fn help_row_with_theme(
    label: &str,
    description: &str,
    theme: &ThemeSettings,
) -> Line<'static> {
    Line::from(vec![
        Span::styled(
            format!("  {label:<28}"),
            Style::default()
                .fg(color(&theme.info))
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            description.to_owned(),
            Style::default().fg(color(&theme.secondary)),
        ),
    ])
}
/// One help surface for the full command set, keyboard reference, and the
/// runtime/build context useful when reporting issues.
pub(super) fn help_lines(state: &AppState) -> Vec<Line<'static>> {
    let theme = &state.settings().theme;
    let help_section = |title: &str| help_section_with_theme(title, theme);
    let help_row = |label: &str, description: &str| help_row_with_theme(label, description, theme);
    let model = state.active_model().unwrap_or("not selected");
    let session = state.session_label().unwrap_or("default");
    let mut lines = vec![help_section("nxa")];
    lines.push(help_row(
        "Version",
        &format!("nxa-tui {} · M0 test-only build", env!("CARGO_PKG_VERSION")),
    ));
    lines.push(help_row(
        "Platform",
        &format!("{} / {}", std::env::consts::OS, std::env::consts::ARCH),
    ));
    lines.push(help_row("Terminal UI", "Ratatui 0.26.3 · Crossterm 0.27.0"));
    lines.push(help_row("Runtime", "Bounded runs · local history"));
    lines.push(help_row("Model", model));
    lines.push(help_row("Session", session));
    lines.push(Line::default());

    lines.push(help_section("DESKTOP COMMANDS  ·  type : then Enter"));
    lines.push(help_row(
        ":help",
        "Open this command, shortcut, and version guide",
    ));
    lines.push(help_row(
        ":connect",
        "Connect a provider and select a model",
    ));
    lines.push(help_row(
        ":m  ·  :model",
        "Open the configured model picker",
    ));
    lines.push(help_row(":m <id>", "Select the exact configured model ID"));
    lines.push(help_row(
        ":model <id>",
        "Select the exact configured model ID",
    ));
    lines.push(help_row(
        ":model set <id>",
        "Select an exact configured model ID",
    ));
    lines.push(help_row(":usage", "Show the last observed token usage"));
    lines.push(help_row(
        ":skills [user:<name>]",
        "List or preview local Skills",
    ));
    lines.push(help_row(
        ":skills use user:<name> · :skills clear",
        "Select or remove a Skill for the next task",
    ));
    lines.push(help_row(
        "Ctrl+S · :s · :session",
        "Choose a live or saved session",
    ));
    lines.push(help_row(":session show", "Show the active session"));
    lines.push(help_row(
        ":session new",
        "Create and switch to a new session",
    ));
    lines.push(help_row(":session list", "List local sessions"));
    lines.push(help_row(":session delete <id>", "Delete a saved session"));
    lines.push(help_row(
        ":session restore <id>",
        "Restore saved history without replay",
    ));
    lines.push(help_row(
        ":session switch <target>",
        "Switch by index, label, or ID",
    ));
    lines.push(help_row(
        ":session help  ·  usage",
        "Show session command usage",
    ));
    lines.push(help_row(":q  ·  :quit", "Exit nxa"));
    lines.push(Line::default());

    lines.push(help_section("COMPOSER"));
    lines.push(help_row("Enter", "Start a task or steer the active run"));
    lines.push(help_row(
        "Cmd/Ctrl+Enter",
        "Queue after the current run · :queue to inspect",
    ));
    lines.push(help_row("Shift+Enter", "Insert a newline"));
    lines.push(help_row("Ctrl+J / Alt+Enter", "Insert a newline"));
    lines.push(help_row("Left / Right", "Move the text caret"));
    lines.push(help_row(
        "Up / Down",
        "Recall previous / next submitted draft",
    ));
    lines.push(help_row("Tab", "Cycle agent mode (plan / build / custom)"));
    lines.push(help_row(
        "Esc",
        "Return to normal mode; i / o enter composer",
    ));
    lines.push(help_row(
        "@<path>",
        "Suggest a project path; inserts a reference only",
    ));
    lines.push(Line::default());

    lines.push(help_section("CONVERSATION VIEWPORT"));
    lines.push(help_row(
        "j / k  ·  ↑ / ↓",
        "Move through conversation entries",
    ));
    lines.push(help_row(
        "gg / G",
        "Jump to oldest / newest conversation content",
    ));
    lines.push(help_row("H / M / L", "Jump to top / middle / bottom"));
    lines.push(help_row("Ctrl+F / Ctrl+B", "Scroll one page down / up"));
    lines.push(help_row("Ctrl+D / Ctrl+U", "Scroll half a page down / up"));
    lines.push(help_row("PageUp / PageDown", "Scroll one page up / down"));
    lines.push(help_row("i / o", "Edit draft / open a fresh composer line"));
    lines.push(help_row(
        "m  ·  Ctrl+T",
        "Cycle model / cycle model variant",
    ));
    lines.push(help_row("Ctrl+R", "Expand/fold provider reasoning (saved)"));
    lines.push(help_row(":", "Open the editable desktop command line"));
    lines.push(help_row(
        "Tab / Esc",
        "Change focus / park focus in viewport",
    ));
    lines.push(Line::default());

    lines.push(help_section("APPROVALS & CANCEL"));
    lines.push(help_row(
        "a / d",
        "Approve once / deny the selected operation",
    ));
    lines.push(help_row("i", "Inspect full approval details"));
    lines.push(help_row(
        "Ctrl+C",
        "Clear draft, else cancel run, else quit",
    ));
    lines.push(help_row("q", "Ordinary input; does not quit"));
    lines.push(Line::default());
    lines.push(help_row(
        "Help dialog",
        "↑ / ↓ or j / k scroll · PgUp / PgDn page · Esc close",
    ));
    lines
}
pub(super) fn render_help_dialog(state: &AppState, area: Rect, buf: &mut Buffer) {
    let theme = &state.settings().theme;
    if area.width < 12 || area.height < 5 {
        return;
    }
    let width = area.width.saturating_sub(4).min(88);
    let height = area.height.saturating_sub(2).min(30);
    let popup = Rect::new(
        area.x + area.width.saturating_sub(width) / 2,
        area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    );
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
                .fg(color(&theme.accent))
                .bg(color(&theme.modal_background)),
        )
        .title(state.local_document().map_or_else(
            || format!(" nxa · Help · v{} ", env!("CARGO_PKG_VERSION")),
            |(title, _)| format!(" {title} "),
        ))
        .title_bottom(" ↑↓ / j k scroll · PgUp / PgDn page · Enter / Esc close ");
    let inner = block.inner(popup);
    block.render(popup, buf);
    if inner.is_empty() {
        return;
    }
    let content = match state.local_document() {
        Some((_, body)) => body
            .split('\n')
            .flat_map(|line| {
                if line.is_empty() {
                    vec![Line::default()]
                } else {
                    chunks(line, inner.width as usize).map(Line::from).collect()
                }
            })
            .collect(),
        None => help_lines(state),
    };
    let last_offset = content.len().saturating_sub(inner.height as usize);
    state.set_local_document_scroll_limit(last_offset);
    let offset = if state.local_document().is_some() {
        state.help_scroll().min(last_offset)
    } else {
        state.help_scroll()
    };
    let visible: Vec<Line<'_>> = content
        .into_iter()
        .skip(offset)
        .take(inner.height as usize)
        .collect();
    Paragraph::new(visible)
        .style(Style::default().bg(color(&theme.modal_background)))
        .render(inner, buf);
}
