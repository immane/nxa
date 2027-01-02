use super::*;

pub(super) fn split(area: Rect, composer_body: u16, approval_rows: u16) -> Regions {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(approval_rows),
            Constraint::Length(composer_body + 2),
            Constraint::Length(1),
        ])
        .split(area);
    Regions {
        header: chunks[0],
        body: chunks[1],
        approval: (approval_rows > 0).then_some(chunks[2]),
        composer: chunks[3],
        footer: chunks[4],
    }
}
/// Abbreviates a display path by folding a leading home directory to `~`.
/// Pure presentation: the stored directory is never rewritten.
pub(super) fn abbreviate_home(path: &str) -> String {
    abbreviate_home_with(path, std::env::var("HOME").ok().as_deref())
}
/// Folds `home` to `~` when it is a real prefix (a full path component,
/// not a string prefix like `/home/user2` under `/home/user`).
pub(super) fn abbreviate_home_with(path: &str, home: Option<&str>) -> String {
    let Some(home) = home.filter(|home| !home.is_empty()) else {
        return path.to_owned();
    };
    if path == home {
        return "~".to_owned();
    }
    match path.strip_prefix(home) {
        Some(rest) if rest.starts_with('/') => format!("~{rest}"),
        _ => path.to_owned(),
    }
}
