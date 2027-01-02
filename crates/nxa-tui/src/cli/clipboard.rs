/// Minimal base64 (RFC 4648 alphabet) for the OSC 52 clipboard write.
/// Hand-rolled so selection adds no dependency.
pub(super) fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let mut word = 0u32;
        for byte in chunk {
            word = (word << 8) | u32::from(*byte);
        }
        word <<= 8 * (3 - chunk.len());
        for _ in 0..chunk.len() + 1 {
            out.push(ALPHABET[(word >> 18) as usize & 63] as char);
            word = (word << 6) & 0xFF_FFFF;
        }
        for _ in chunk.len() + 1..4 {
            out.push('=');
        }
    }
    out
}
/// Copies according to the selected backend, without diagnostics. Auto tries
/// a platform helper before OSC 52; explicit backends never fall back.
/// Disabled mode and empty text never invoke either backend.
pub(super) fn yank_to_clipboard(text: &str, mode: nxa_config::tui_settings::ClipboardMode) -> bool {
    if text.is_empty() {
        return false;
    }
    copy_with(text, mode, write_clipboard_helper, write_osc52)
}
pub(super) fn copy_with(
    text: &str,
    mode: nxa_config::tui_settings::ClipboardMode,
    system: impl FnOnce(&str) -> bool,
    osc52: impl FnOnce(&str) -> bool,
) -> bool {
    use nxa_config::tui_settings::ClipboardMode;
    if text.is_empty() {
        return false;
    }
    match mode {
        ClipboardMode::Auto => system(text) || osc52(text),
        ClipboardMode::System => system(text),
        ClipboardMode::Osc52 => osc52(text),
        ClipboardMode::Disabled => false,
    }
}
/// Selects the platform clipboard helper (program plus argv), or `None`
/// when no known helper is installed. `probe` reports an executable on
/// `PATH`; callers pass the real lookup, tests inject fakes so no process
/// ever spawns there.
pub(super) fn clipboard_command(
    probe: &dyn Fn(&str) -> bool,
) -> Option<(&'static str, &'static [&'static str])> {
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let _ = probe;
    #[cfg(target_os = "macos")]
    if probe("pbcopy") {
        return Some(("pbcopy", &[] as &[&str]));
    }
    #[cfg(target_os = "linux")]
    {
        if probe("wl-copy") {
            return Some(("wl-copy", &[] as &[&str]));
        }
        if probe("xclip") {
            return Some(("xclip", &["-selection", "clipboard"] as &[&str]));
        }
        if probe("xsel") {
            return Some(("xsel", &["--clipboard", "--input"] as &[&str]));
        }
    }
    None
}
/// True when `name` resolves to an executable file on `PATH`.
pub(super) fn executable_on_path(name: &str) -> bool {
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&paths)
        .map(|dir| dir.join(name))
        .any(|path| {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                path.is_file()
                    && path
                        .metadata()
                        .map(|meta| meta.permissions().mode() & 0o111 != 0)
                        .unwrap_or(false)
            }
            #[cfg(not(unix))]
            {
                path.is_file()
            }
        })
}
/// Feeds text to the platform helper's stdin and reaps it. Every failure
/// (missing helper, failed spawn, broken pipe, bad exit) falls through to
/// the OSC 52 fallback via a false return.
pub(super) fn write_clipboard_helper(text: &str) -> bool {
    use std::io::Write as _;
    let Some((program, args)) = clipboard_command(&executable_on_path) else {
        return false;
    };
    let mut child = match std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(_) => return false,
    };
    let wrote = child
        .stdin
        .take()
        .map(|mut stdin| stdin.write_all(text.as_bytes()).is_ok())
        .unwrap_or(false);
    // stdin drops here, so the helper sees EOF and exits; reaping never
    // claims success the helper did not report.
    wrote && child.wait().map(|status| status.success()).unwrap_or(false)
}
/// Writes the OSC 52 clipboard sequence. Returns whether the bytes went
/// out; terminals decide whether to honor them. Silent outside a terminal
/// (notably under test harnesses with piped stdout).
pub(super) fn write_osc52(text: &str) -> bool {
    if !std::io::IsTerminal::is_terminal(&std::io::stdout()) {
        return false;
    }
    use std::io::Write as _;
    let mut stdout = std::io::stdout().lock();
    let encoded = base64_encode(text.as_bytes());
    write!(stdout, "\x1b]52;c;{encoded}\x07").is_ok() && stdout.flush().is_ok()
}
