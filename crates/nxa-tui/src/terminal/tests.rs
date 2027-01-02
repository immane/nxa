use super::*;
use std::sync::Mutex;

/// Serializes the tests that read or write the process-wide ownership
/// flags used by the panic path.
static PUBLISHED_FLAGS: Mutex<()> = Mutex::new(());

#[derive(Default)]
struct FakeIo {
    calls: Vec<&'static str>,
    failures: Vec<&'static str>,
    unsupported: Vec<&'static str>,
}

impl FakeIo {
    fn record(&mut self, operation: &'static str) -> io::Result<()> {
        self.calls.push(operation);
        if self.unsupported.contains(&operation) {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("{operation} unsupported"),
            ))
        } else if self.failures.contains(&operation) {
            Err(io::Error::other(format!("injected {operation} failure")))
        } else {
            Ok(())
        }
    }
}

impl TerminalIo for FakeIo {
    fn enable_raw(&mut self) -> io::Result<()> {
        self.record("enable_raw")
    }

    fn disable_raw(&mut self) -> io::Result<()> {
        self.record("disable_raw")
    }

    fn enter_alternate(&mut self) -> io::Result<()> {
        self.record("enter_alternate")
    }

    fn leave_alternate(&mut self) -> io::Result<()> {
        self.record("leave_alternate")
    }

    fn enable_mouse(&mut self) -> io::Result<()> {
        self.record("enable_mouse")
    }

    fn disable_mouse(&mut self) -> io::Result<()> {
        self.record("disable_mouse")
    }

    fn enable_bracketed_paste(&mut self) -> io::Result<()> {
        self.record("enable_bracketed_paste")
    }

    fn disable_bracketed_paste(&mut self) -> io::Result<()> {
        self.record("disable_bracketed_paste")
    }

    fn enable_keyboard_enhancement(&mut self) -> io::Result<()> {
        self.record("enable_keyboard_enhancement")
    }

    fn disable_keyboard_enhancement(&mut self) -> io::Result<()> {
        self.record("disable_keyboard_enhancement")
    }
}

/// All resources acquired but not yet published (as during setup).
fn owned() -> Ownership {
    Ownership {
        raw: true,
        alternate: true,
        mouse: true,
        bracketed_paste: true,
        keyboard: true,
        published: false,
    }
}

fn set_published(raw: bool, alternate: bool, mouse: bool, bracketed_paste: bool, keyboard: bool) {
    RAW_OWNED.store(raw, Ordering::SeqCst);
    ALTERNATE_OWNED.store(alternate, Ordering::SeqCst);
    MOUSE_OWNED.store(mouse, Ordering::SeqCst);
    BRACKETED_PASTE_OWNED.store(bracketed_paste, Ordering::SeqCst);
    KEYBOARD_OWNED.store(keyboard, Ordering::SeqCst);
}

#[test]
fn disabled_mouse_is_never_acquired_or_released() {
    let mut io = FakeIo::default();
    let mut state = Ownership::default();
    acquire_with_options(&mut io, &mut state, false, true).unwrap();
    assert!(!state.mouse);
    assert!(state.bracketed_paste && state.keyboard);
    restore(&mut io, &mut state).unwrap();
    assert_eq!(
        io.calls,
        [
            "enable_raw",
            "enter_alternate",
            "enable_bracketed_paste",
            "enable_keyboard_enhancement",
            "disable_keyboard_enhancement",
            "disable_bracketed_paste",
            "leave_alternate",
            "disable_raw"
        ]
    );
}

#[test]
fn normal_setup_and_restore_release_both_resources() {
    let mut io = FakeIo::default();
    let mut state = Ownership::default();
    acquire(&mut io, &mut state).expect("acquire succeeds");
    assert!(state.raw && state.alternate && state.mouse && state.bracketed_paste && state.keyboard);
    restore(&mut io, &mut state).expect("restore succeeds");
    assert!(
        !state.raw && !state.alternate && !state.mouse && !state.bracketed_paste && !state.keyboard
    );
    assert_eq!(
        io.calls,
        [
            "enable_raw",
            "enter_alternate",
            "enable_bracketed_paste",
            "enable_keyboard_enhancement",
            "enable_mouse",
            "disable_mouse",
            "disable_keyboard_enhancement",
            "disable_bracketed_paste",
            "leave_alternate",
            "disable_raw"
        ]
    );
}

#[test]
fn failed_enter_rolls_back_a_partial_setup() {
    let mut io = FakeIo {
        failures: vec!["enter_alternate"],
        ..FakeIo::default()
    };
    let mut state = Ownership::default();
    let error = acquire(&mut io, &mut state).expect_err("enter failure propagates");
    assert_eq!(error.kind(), io::ErrorKind::Other);
    // A failed flush may still have written part of the sequence, so
    // rollback attempts the leave as well as disabling raw mode. The
    // enter failure happens before the new modes and mouse capture are
    // attempted.
    assert_eq!(
        io.calls,
        [
            "enable_raw",
            "enter_alternate",
            "disable_mouse",
            "leave_alternate",
            "disable_raw"
        ]
    );
    assert!(
        !state.raw && !state.alternate && !state.mouse && !state.bracketed_paste && !state.keyboard,
        "rollback cleared ownership"
    );
}

#[test]
fn failed_mouse_capture_rolls_back_the_full_setup() {
    let mut io = FakeIo {
        failures: vec!["enable_mouse"],
        ..FakeIo::default()
    };
    let mut state = Ownership::default();
    let error = acquire(&mut io, &mut state).expect_err("mouse failure propagates");
    assert_eq!(error.kind(), io::ErrorKind::Other);
    assert_eq!(
        io.calls,
        [
            "enable_raw",
            "enter_alternate",
            "enable_bracketed_paste",
            "enable_keyboard_enhancement",
            "enable_mouse",
            "disable_mouse",
            "disable_keyboard_enhancement",
            "disable_bracketed_paste",
            "leave_alternate",
            "disable_raw"
        ]
    );
    assert!(
        !state.raw && !state.alternate && !state.mouse && !state.bracketed_paste && !state.keyboard,
        "rollback cleared ownership"
    );
}

#[test]
fn failed_bracketed_paste_rolls_back_after_alternate() {
    let mut io = FakeIo {
        failures: vec!["enable_bracketed_paste"],
        ..FakeIo::default()
    };
    let mut state = Ownership::default();
    let error = acquire(&mut io, &mut state).expect_err("bracketed paste failure propagates");
    assert_eq!(error.kind(), io::ErrorKind::Other);
    assert_eq!(
        io.calls,
        [
            "enable_raw",
            "enter_alternate",
            "enable_bracketed_paste",
            "disable_mouse",
            "disable_bracketed_paste",
            "leave_alternate",
            "disable_raw"
        ]
    );
    assert!(!state.raw && !state.alternate && !state.mouse && !state.bracketed_paste);
}

#[test]
fn failed_keyboard_enhancement_rolls_back_bracketed_paste() {
    let mut io = FakeIo {
        failures: vec!["enable_keyboard_enhancement"],
        ..FakeIo::default()
    };
    let mut state = Ownership::default();
    let error = acquire(&mut io, &mut state).expect_err("keyboard enhancement failure propagates");
    assert_eq!(error.kind(), io::ErrorKind::Other);
    assert_eq!(
        io.calls,
        [
            "enable_raw",
            "enter_alternate",
            "enable_bracketed_paste",
            "enable_keyboard_enhancement",
            "disable_mouse",
            "disable_keyboard_enhancement",
            "disable_bracketed_paste",
            "leave_alternate",
            "disable_raw"
        ]
    );
    assert!(
        !state.raw && !state.alternate && !state.mouse && !state.bracketed_paste && !state.keyboard
    );
}

#[test]
fn unsupported_bracketed_paste_is_skipped_and_not_disabled() {
    let mut io = FakeIo {
        unsupported: vec!["enable_bracketed_paste"],
        ..FakeIo::default()
    };
    let mut state = Ownership::default();
    acquire(&mut io, &mut state).expect("legacy Windows skips bracketed paste");
    assert!(!state.bracketed_paste);
    assert!(state.keyboard && state.mouse);
    restore(&mut io, &mut state).unwrap();
    assert_eq!(
        io.calls,
        [
            "enable_raw",
            "enter_alternate",
            "enable_bracketed_paste",
            "enable_keyboard_enhancement",
            "enable_mouse",
            "disable_mouse",
            "disable_keyboard_enhancement",
            "leave_alternate",
            "disable_raw"
        ]
    );
}

#[test]
fn unsupported_keyboard_enhancement_is_skipped_and_not_disabled() {
    let mut io = FakeIo {
        unsupported: vec!["enable_keyboard_enhancement"],
        ..FakeIo::default()
    };
    let mut state = Ownership::default();
    acquire(&mut io, &mut state).expect("unsupported keyboard enhancement skips");
    assert!(!state.keyboard);
    assert!(state.bracketed_paste && state.mouse);
    restore(&mut io, &mut state).unwrap();
    assert_eq!(
        io.calls,
        [
            "enable_raw",
            "enter_alternate",
            "enable_bracketed_paste",
            "enable_keyboard_enhancement",
            "enable_mouse",
            "disable_mouse",
            "disable_bracketed_paste",
            "leave_alternate",
            "disable_raw"
        ]
    );
}

#[test]
fn unsupported_keyboard_terminal_never_emits_keyboard_sequences() {
    let mut io = FakeIo::default();
    let mut state = Ownership::default();
    acquire_with_options(&mut io, &mut state, true, false).unwrap();
    assert!(state.bracketed_paste && state.mouse);
    assert!(!state.keyboard);
    restore(&mut io, &mut state).unwrap();
    assert_eq!(
        io.calls,
        [
            "enable_raw",
            "enter_alternate",
            "enable_bracketed_paste",
            "enable_mouse",
            "disable_mouse",
            "disable_bracketed_paste",
            "leave_alternate",
            "disable_raw"
        ]
    );
}

#[test]
fn failed_enter_and_failed_rollback_stay_owned_for_retry() {
    let mut io = FakeIo {
        failures: vec!["enter_alternate", "leave_alternate", "disable_raw"],
        ..FakeIo::default()
    };
    let mut state = Ownership::default();
    assert!(acquire(&mut io, &mut state).is_err());
    assert!(
        state.raw && state.alternate && !state.mouse,
        "failed cleanup stays owned; mouse capture was released"
    );
    assert!(!state.bracketed_paste && !state.keyboard);
    io.failures.clear();
    restore(&mut io, &mut state).expect("retry succeeds");
    assert!(
        !state.raw && !state.alternate && !state.mouse && !state.bracketed_paste && !state.keyboard
    );
    assert_eq!(
        io.calls,
        [
            "enable_raw",
            "enter_alternate",
            "disable_mouse",
            "leave_alternate",
            "disable_raw",
            "leave_alternate",
            "disable_raw"
        ]
    );
}

#[test]
fn restore_attempts_every_step_and_keeps_only_failed_steps_owned() {
    let mut io = FakeIo {
        failures: vec!["leave_alternate"],
        ..FakeIo::default()
    };
    let mut state = owned();
    let error = restore(&mut io, &mut state).expect_err("first error surfaces");
    assert_eq!(error.kind(), io::ErrorKind::Other);
    assert_eq!(
        io.calls,
        [
            "disable_mouse",
            "disable_keyboard_enhancement",
            "disable_bracketed_paste",
            "leave_alternate",
            "disable_raw"
        ]
    );
    assert!(!state.raw, "raw mode was still released");
    assert!(!state.mouse, "mouse capture was still released");
    assert!(!state.keyboard, "keyboard enhancement was still released");
    assert!(!state.bracketed_paste, "bracketed paste was still released");
    assert!(state.alternate, "failed step stays owned for retry");
}

#[test]
fn restore_without_ownership_performs_no_writes() {
    // Models the headless panic path: without an acquired session the
    // hook must not emit escape sequences.
    let mut io = FakeIo::default();
    let mut state = Ownership::default();
    restore(&mut io, &mut state).expect("nothing to restore");
    assert!(io.calls.is_empty());
}

#[test]
fn panic_restore_uses_published_ownership() {
    let _lock = PUBLISHED_FLAGS.lock().expect("flag lock");
    set_published(true, true, true, true, true);

    let mut io = FakeIo::default();
    restore_published(&mut io);
    assert_eq!(
        io.calls,
        [
            "disable_mouse",
            "disable_keyboard_enhancement",
            "disable_bracketed_paste",
            "leave_alternate",
            "disable_raw"
        ]
    );
    assert!(!RAW_OWNED.load(Ordering::SeqCst));
    assert!(!ALTERNATE_OWNED.load(Ordering::SeqCst));
    assert!(!MOUSE_OWNED.load(Ordering::SeqCst));
    assert!(!BRACKETED_PASTE_OWNED.load(Ordering::SeqCst));
    assert!(!KEYBOARD_OWNED.load(Ordering::SeqCst));

    // Failed panic cleanup stays published for the guard's Drop retry.
    set_published(true, true, true, true, true);
    let mut failing = FakeIo {
        failures: vec!["leave_alternate"],
        ..FakeIo::default()
    };
    restore_published(&mut failing);
    assert_eq!(
        failing.calls,
        [
            "disable_mouse",
            "disable_keyboard_enhancement",
            "disable_bracketed_paste",
            "leave_alternate",
            "disable_raw"
        ]
    );
    assert!(!RAW_OWNED.load(Ordering::SeqCst), "raw mode released");
    assert!(
        !MOUSE_OWNED.load(Ordering::SeqCst),
        "mouse capture released"
    );
    assert!(
        !KEYBOARD_OWNED.load(Ordering::SeqCst),
        "keyboard enhancement released"
    );
    assert!(
        !BRACKETED_PASTE_OWNED.load(Ordering::SeqCst),
        "bracketed paste released"
    );
    assert!(
        ALTERNATE_OWNED.load(Ordering::SeqCst),
        "failed step kept for retry"
    );

    set_published(false, false, false, false, false);
}

#[test]
fn panic_before_first_publish_keeps_acquired_ownership_and_retries() {
    let _lock = PUBLISHED_FLAGS.lock().expect("flag lock");
    set_published(false, false, false, false, false);

    struct PanickingIo;

    impl TerminalIo for PanickingIo {
        fn enable_raw(&mut self) -> io::Result<()> {
            Ok(())
        }

        fn disable_raw(&mut self) -> io::Result<()> {
            Ok(())
        }

        fn enter_alternate(&mut self) -> io::Result<()> {
            panic!("simulated panic during alternate-screen setup");
        }

        fn leave_alternate(&mut self) -> io::Result<()> {
            Ok(())
        }

        fn enable_mouse(&mut self) -> io::Result<()> {
            Ok(())
        }

        fn disable_mouse(&mut self) -> io::Result<()> {
            Ok(())
        }

        fn enable_bracketed_paste(&mut self) -> io::Result<()> {
            Ok(())
        }

        fn disable_bracketed_paste(&mut self) -> io::Result<()> {
            Ok(())
        }

        fn enable_keyboard_enhancement(&mut self) -> io::Result<()> {
            Ok(())
        }

        fn disable_keyboard_enhancement(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let mut state = Ownership::default();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        acquire(&mut PanickingIo, &mut state)
    }));
    assert!(result.is_err(), "simulated panic propagates");
    assert!(
        state.raw && state.alternate && state.mouse,
        "resources acquired before the panic are recorded"
    );
    assert!(!state.bracketed_paste && !state.keyboard);

    // Drop runs while unwinding: the sync must not intersect the
    // unpublished bits with the still-false published flags.
    state.sync_from_published();
    assert!(
        state.raw && state.alternate && state.mouse,
        "acquired-unpublished ownership is never lost"
    );

    // Faulted cleanup keeps the still-owned steps; mouse capture was
    // already released by the faulted attempt, so the retry covers only
    // the screen and raw mode.
    let mut failing = FakeIo {
        failures: vec!["leave_alternate", "disable_raw"],
        ..FakeIo::default()
    };
    assert!(restore(&mut failing, &mut state).is_err());
    assert!(
        state.raw && state.alternate && !state.mouse,
        "failed cleanup stays owned"
    );
    let mut healthy = FakeIo::default();
    restore(&mut healthy, &mut state).expect("retry restores");
    assert!(
        !state.raw && !state.alternate && !state.mouse && !state.bracketed_paste && !state.keyboard
    );
    assert_eq!(healthy.calls, ["leave_alternate", "disable_raw"]);
}

#[test]
fn published_ownership_tracks_the_panic_release() {
    let _lock = PUBLISHED_FLAGS.lock().expect("flag lock");

    let mut state = owned();
    state.publish();
    assert!(state.published);
    // The panic path released every resource and published that.
    set_published(false, false, false, false, false);
    state.sync_from_published();
    assert!(
        !state.raw && !state.alternate && !state.mouse && !state.bracketed_paste && !state.keyboard,
        "released bits stay released"
    );

    // A partially failed panic release keeps only the failed step.
    let mut state = owned();
    state.publish();
    set_published(false, true, false, false, false);
    state.sync_from_published();
    assert!(!state.raw && state.alternate, "failed step stays owned");
    assert!(!state.mouse, "released mouse capture stays released");
    assert!(
        !state.bracketed_paste && !state.keyboard,
        "released paste and keyboard modes stay released"
    );

    set_published(false, false, false, false, false);
}

#[test]
fn teardown_is_idempotent_for_an_inactive_guard() {
    let _lock = PUBLISHED_FLAGS.lock().expect("flag lock");
    set_published(false, false, false, false, false);
    let mut guard = TerminalGuard {
        owned: Ownership::default(),
        stdout: io::stdout(),
    };
    assert!(!guard.is_active());
    guard.teardown();
    guard.teardown();
    assert!(!guard.is_active());
}

fn env_supports_keyboard(pairs: &[(&str, &str)]) -> bool {
    keyboard_enhancement_supported_in(
        |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        },
        false,
    )
}

#[test]
fn keyboard_enhancement_is_gated_by_known_terminal_markers() {
    for pairs in [
        &[("TERM", "xterm-kitty")][..],
        &[("TERM", "xterm-256color"), ("KITTY_WINDOW_ID", "1")][..],
        &[("TERM_PROGRAM", "WezTerm")][..],
        &[("TERM", "wezterm")][..],
        &[("TERM", "xterm-256color"), ("WEZTERM_PANE", "0")][..],
        &[("TERM_PROGRAM", "ghostty")][..],
        &[("TERM", "xterm-ghostty")][..],
        &[("TERM", "foot")][..],
        &[("TERM", "foot-extra")][..],
        &[("TERM_PROGRAM", "kitty")][..],
        &[("TERM", "alacritty")][..],
        &[
            ("TERM_PROGRAM", "iTerm.app"),
            ("TERM_PROGRAM_VERSION", "3.5.10"),
        ][..],
        &[
            ("TERM_PROGRAM", "vscode"),
            ("TERM_PROGRAM_VERSION", "1.109.0"),
        ][..],
    ] {
        assert!(env_supports_keyboard(pairs), "supported: {pairs:?}");
    }
}

#[test]
fn keyboard_enhancement_is_skipped_for_unsupported_terminals_and_wrappers() {
    for pairs in [
        &[] as &[(&str, &str)],
        &[("TERM", "dumb")][..],
        &[("TERM", "xterm-256color")][..],
        &[
            ("TERM", "xterm-256color"),
            ("TERM_PROGRAM", "Apple_Terminal"),
        ][..],
        &[("TERM_PROGRAM", "Apple_Terminal"), ("TERM", "xterm-kitty")][..],
        &[
            ("TERM_PROGRAM", "iTerm.app"),
            ("TERM_PROGRAM_VERSION", "3.4.9"),
        ][..],
        &[
            ("TERM_PROGRAM", "vscode"),
            ("TERM_PROGRAM_VERSION", "1.108.0"),
        ][..],
        &[("TERM", "xterm-kitty"), ("TMUX", "1")][..],
        &[("TERM_PROGRAM", "WezTerm"), ("TMUX", "1")][..],
        &[("TERM", "xterm-kitty"), ("STY", "1.pts")][..],
        &[("TERM", "xterm-kitty"), ("ZELLIJ", "0")][..],
        &[("TERM", "tmux-256color")][..],
        &[("TERM", "screen-256color")][..],
        &[("TERM", "zellij")][..],
    ] {
        assert!(!env_supports_keyboard(pairs), "unsupported: {pairs:?}");
    }
}

#[test]
fn keyboard_enhancement_is_never_enabled_on_windows() {
    let env = [("TERM", "xterm-kitty"), ("TERM_PROGRAM", "WezTerm")];
    assert!(!keyboard_enhancement_supported_in(
        |name| env
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| (*value).to_owned()),
        true,
    ));
}

#[test]
fn crossterm_commands_emit_expected_sequences() {
    use crossterm::Command;

    fn sequence(command: impl Command) -> String {
        let mut output = String::new();
        command.write_ansi(&mut output).expect("format ANSI");
        output
    }

    assert_eq!(sequence(EnableBracketedPaste), "\x1b[?2004h");
    assert_eq!(sequence(DisableBracketedPaste), "\x1b[?2004l");
    assert_eq!(
        sequence(PushKeyboardEnhancementFlags(
            KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
        )),
        "\x1b[>1u"
    );
    assert_eq!(sequence(PopKeyboardEnhancementFlags), "\x1b[<1u");
}
