/// Whether the terminal is known to implement the kitty keyboard protocol's
/// disambiguate flag without a blocking `CSI ? u` query. The query used by
/// crossterm can wait up to two seconds and consumes terminal input, so gate
/// on stable environment markers instead. Unknown terminals, multiplexers
/// that do not reliably forward the protocol, and Windows stay untouched.
pub(super) fn keyboard_enhancement_supported() -> bool {
    keyboard_enhancement_supported_in(|name| std::env::var(name).ok(), cfg!(windows))
}
pub(super) fn keyboard_enhancement_supported_in(
    lookup: impl Fn(&str) -> Option<String>,
    windows: bool,
) -> bool {
    if windows {
        return false;
    }
    let non_empty = |name: &str| lookup(name).is_some_and(|value| !value.is_empty());
    let term = lookup("TERM").unwrap_or_default();
    let term_lower = term.to_ascii_lowercase();

    // Multiplexers and screen/tmux wrappers do not reliably pass the push/pop
    // stack through; avoid emitting private sequences into them.
    if non_empty("TMUX")
        || non_empty("STY")
        || non_empty("ZELLIJ")
        || term_lower.starts_with("tmux")
        || term_lower.starts_with("screen")
        || term_lower.starts_with("zellij")
    {
        return false;
    }

    if let Some(program) = lookup("TERM_PROGRAM").filter(|value| !value.is_empty()) {
        let program = program.to_ascii_lowercase();
        return match program.as_str() {
            "kitty" | "wezterm" | "foot" | "ghostty" | "alacritty" | "warpterminal" | "rio" => true,
            "iterm.app" => lookup("TERM_PROGRAM_VERSION")
                .is_none_or(|version| version_at_least(&version, 3, 5)),
            "vscode" => lookup("TERM_PROGRAM_VERSION")
                .is_none_or(|version| version_at_least(&version, 1, 109)),
            _ => false,
        };
    }

    // Fall back to environment markers or terminal names when TERM_PROGRAM
    // is absent (for example over a bare SSH session).
    non_empty("KITTY_WINDOW_ID")
        || non_empty("WEZTERM_PANE")
        || non_empty("WEZTERM_EXECUTABLE")
        || non_empty("GHOSTTY_RESOURCES_DIR")
        || matches!(
            term_lower.as_str(),
            "xterm-kitty" | "foot" | "xterm-ghostty" | "alacritty" | "wezterm" | "rio"
        )
        || term_lower.starts_with("foot-")
        || term_lower.starts_with("wezterm-")
}
pub(super) fn version_at_least(version: &str, major: u32, minor: u32) -> bool {
    let mut parts = version
        .split(|character: char| !character.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .map(|part| part.parse::<u32>().unwrap_or(u32::MAX));
    let found_major = parts.next().unwrap_or(0);
    let found_minor = parts.next().unwrap_or(0);
    (found_major, found_minor) >= (major, minor)
}
