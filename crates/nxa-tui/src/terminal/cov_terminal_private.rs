//! Coverage hardening for the per-step ownership bookkeeping that the
//! public API cannot reach without a real terminal: the exact `TerminalIo`
//! call sequences, what stays owned when a step or a rollback fails, and
//! the panic window between acquiring a resource and publishing it.
//!
//! Deterministic: every operation runs against a recording `TerminalIo`
//! double, so no TTY, escape sequence, clock, or thread is involved.
//! Every failing and panicking path is settled from the recorded call log
//! and the resulting ownership bits.
//!
//! Scope limit, deliberate: the process-wide ownership flags are never
//! read or written here. The sibling `tests` module publishes them under
//! a lock private to that module, so a second module in the same test
//! binary could not serialize with it and an unserialized publish would
//! race its assertions. `TerminalGuard` is therefore only inspected
//! through `is_active`, on guards that are explicitly forgotten rather
//! than dropped, because `Drop` publishes ownership. The published-flag
//! paths (`publish`, `sync_from_published` after a publish, and
//! `restore_published`) are covered by that module.

use super::*;

/// Operations that acquire the session, in call order.
const SETUP_ORDER: [&str; 5] = [
    "enable_raw",
    "enter_alternate",
    "enable_bracketed_paste",
    "enable_keyboard_enhancement",
    "enable_mouse",
];
/// Operations that release the session, in call order.
const RELEASE_ORDER: [&str; 5] = [
    "disable_mouse",
    "disable_keyboard_enhancement",
    "disable_bracketed_paste",
    "leave_alternate",
    "disable_raw",
];

/// [`TerminalIo`] double that records every call and can fail or panic on
/// a chosen operation.
#[derive(Default)]
struct RecordingIo {
    calls: Vec<&'static str>,
    failures: Vec<&'static str>,
    /// Operation that panics instead of returning, modelling an interrupt
    /// between a terminal write and its result.
    panic_on: Option<&'static str>,
}

impl RecordingIo {
    fn failing<const N: usize>(failures: [&'static str; N]) -> Self {
        Self {
            calls: Vec::new(),
            failures: failures.to_vec(),
            panic_on: None,
        }
    }

    fn panicking(operation: &'static str) -> Self {
        Self {
            calls: Vec::new(),
            failures: Vec::new(),
            panic_on: Some(operation),
        }
    }

    fn record(&mut self, operation: &'static str) -> io::Result<()> {
        self.calls.push(operation);
        if self.panic_on == Some(operation) {
            panic!("simulated interrupt during {operation}");
        }
        if self.failures.contains(&operation) {
            return Err(io::Error::other(format!("injected {operation} failure")));
        }
        Ok(())
    }
}

impl TerminalIo for RecordingIo {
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

/// All resources acquired but not yet published, as during setup.
fn acquired_unpublished() -> Ownership {
    Ownership {
        raw: true,
        alternate: true,
        mouse: true,
        bracketed_paste: true,
        keyboard: true,
        published: false,
    }
}

#[test]
fn setup_then_restore_releases_both_resources_in_order() {
    let mut io = RecordingIo::default();
    let mut owned = Ownership::default();
    assert!(!owned.published, "setup starts from an unpublished record");

    acquire(&mut io, &mut owned).expect("setup succeeds");
    assert_eq!(io.calls, SETUP_ORDER);
    assert!(
        owned.raw && owned.alternate && owned.mouse && owned.bracketed_paste && owned.keyboard,
        "each step is recorded at the attempt"
    );
    assert!(
        !owned.published,
        "the ownership functions never publish; the guard does"
    );

    restore(&mut io, &mut owned).expect("restore succeeds");
    assert_eq!(io.calls, [SETUP_ORDER, RELEASE_ORDER].concat());
    assert!(
        !owned.raw && !owned.alternate && !owned.mouse && !owned.bracketed_paste && !owned.keyboard,
        "every step released"
    );

    // Releasing an already released session writes nothing.
    restore(&mut io, &mut owned).expect("nothing left to restore");
    assert_eq!(
        io.calls,
        [SETUP_ORDER, RELEASE_ORDER].concat(),
        "a second restore over a released session performs no writes"
    );
}

#[test]
fn a_released_record_can_be_acquired_again() {
    let mut io = RecordingIo::default();
    let mut owned = Ownership::default();
    for _ in 0..2 {
        acquire(&mut io, &mut owned).expect("setup succeeds");
        assert!(
            owned.raw && owned.alternate && owned.mouse && owned.bracketed_paste && owned.keyboard
        );
        restore(&mut io, &mut owned).expect("restore succeeds");
        assert!(
            !owned.raw
                && !owned.alternate
                && !owned.mouse
                && !owned.bracketed_paste
                && !owned.keyboard
        );
    }
    assert_eq!(
        io.calls,
        [SETUP_ORDER, RELEASE_ORDER, SETUP_ORDER, RELEASE_ORDER].concat(),
        "the bookkeeping is per session, not one-shot"
    );
}

#[test]
fn failed_enable_raw_records_no_ownership_and_skips_rollback() {
    let mut io = RecordingIo::failing(["enable_raw"]);
    let mut owned = Ownership::default();
    let error = acquire(&mut io, &mut owned).expect_err("raw-mode failure surfaces");
    assert_eq!(error.kind(), io::ErrorKind::Other);
    assert!(
        error.to_string().contains("enable_raw"),
        "the failing step is named"
    );
    assert_eq!(
        io.calls,
        ["enable_raw"],
        "nothing was acquired, so there is nothing to roll back"
    );
    assert!(
        !owned.raw && !owned.alternate && !owned.mouse && !owned.bracketed_paste && !owned.keyboard,
        "an unacquired resource is never recorded as owned"
    );
}

#[test]
fn failed_enter_rolls_back_the_partial_setup_and_returns_the_enter_error() {
    let mut io = RecordingIo::failing(["enter_alternate"]);
    let mut owned = Ownership::default();
    let error = acquire(&mut io, &mut owned).expect_err("enter failure surfaces");
    assert!(
        error.to_string().contains("enter_alternate"),
        "the caller sees the enter failure, not the rollback's"
    );
    // A failed flush may already have emitted part of the sequence, so
    // rollback covers the alternate screen as well as raw mode. The
    // enter failure happens before mouse capture is attempted.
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
        !owned.raw && !owned.alternate && !owned.mouse && !owned.bracketed_paste && !owned.keyboard,
        "a complete rollback leaves nothing owned"
    );
}

#[test]
fn failed_screen_rollback_keeps_only_the_screen_owned_for_a_retry() {
    let mut io = RecordingIo::failing(["enter_alternate", "leave_alternate"]);
    let mut owned = Ownership::default();
    let error = acquire(&mut io, &mut owned).expect_err("enter failure surfaces");
    assert!(
        error.to_string().contains("enter_alternate"),
        "the rollback error is discarded, not reported as the setup error"
    );
    assert!(!owned.raw, "the raw-mode rollback succeeded");
    assert!(owned.alternate, "the failed leave stays owned");
    assert!(!owned.mouse, "mouse capture was released");
    assert!(
        !owned.bracketed_paste && !owned.keyboard,
        "the unattempted modes were never owned"
    );

    let mut retry = RecordingIo::default();
    restore(&mut retry, &mut owned).expect("the retry succeeds");
    assert_eq!(
        retry.calls,
        ["leave_alternate"],
        "only the step that is still owned is retried"
    );
    assert!(!owned.raw && !owned.alternate && !owned.mouse);
}

#[test]
fn failed_raw_mode_rollback_keeps_raw_mode_owned_and_releases_the_screen() {
    let mut io = RecordingIo::failing(["enter_alternate", "disable_raw"]);
    let mut owned = Ownership::default();
    assert!(acquire(&mut io, &mut owned).is_err());
    assert!(owned.raw, "the failed raw-mode rollback stays owned");
    assert!(!owned.alternate, "the screen rollback succeeded");
    assert!(!owned.mouse, "mouse capture was released");
    assert!(!owned.bracketed_paste && !owned.keyboard);

    let mut retry = RecordingIo::default();
    restore(&mut retry, &mut owned).expect("the retry succeeds");
    assert_eq!(retry.calls, ["disable_raw"]);
    assert!(!owned.raw && !owned.alternate && !owned.mouse);
}

#[test]
fn restore_attempts_every_owned_step_after_a_failure_and_keeps_only_the_failed_one() {
    let mut io = RecordingIo::failing(["leave_alternate"]);
    let mut owned = acquired_unpublished();
    let error = restore(&mut io, &mut owned).expect_err("the failure surfaces");
    assert!(
        error.to_string().contains("leave_alternate"),
        "the failed step's error is reported"
    );
    assert_eq!(
        io.calls, RELEASE_ORDER,
        "a failed step does not skip the step after it"
    );
    assert!(!owned.raw, "the step after the failure still ran");
    assert!(!owned.mouse, "mouse capture was still released");
    assert!(
        !owned.keyboard && !owned.bracketed_paste,
        "the modes before the failure were still released"
    );
    assert!(owned.alternate, "only the failed step stays owned");

    let mut retry = RecordingIo::default();
    restore(&mut retry, &mut owned).expect("the retry succeeds");
    assert_eq!(retry.calls, ["leave_alternate"]);
    assert!(!owned.raw && !owned.alternate && !owned.mouse);
}

#[test]
fn restore_returns_the_first_error_and_retries_every_failed_step() {
    let mut io = RecordingIo::failing(["leave_alternate", "disable_raw"]);
    let mut owned = acquired_unpublished();
    let error = restore(&mut io, &mut owned).expect_err("both steps failed");
    assert!(
        error.to_string().contains("leave_alternate"),
        "the first failure is the one reported"
    );
    assert_eq!(io.calls, RELEASE_ORDER);
    assert!(
        owned.raw && owned.alternate && !owned.mouse && !owned.bracketed_paste && !owned.keyboard,
        "both failed steps stay owned"
    );

    let mut retry = RecordingIo::default();
    restore(&mut retry, &mut owned).expect("the retry succeeds");
    assert_eq!(
        retry.calls,
        ["leave_alternate", "disable_raw"],
        "the retry reattempts every step that is still owned"
    );
    assert!(!owned.raw && !owned.alternate && !owned.mouse);
}

#[test]
fn restore_reports_the_only_owned_step_and_never_touches_the_other_one() {
    // Raw mode still owned: the screen is never written to, and its state
    // cannot be reported because it was never attempted.
    let mut raw_only = RecordingIo::failing(["disable_raw"]);
    let mut owned = Ownership {
        raw: true,
        alternate: false,
        mouse: false,
        bracketed_paste: false,
        keyboard: false,
        published: false,
    };
    let error = restore(&mut raw_only, &mut owned).expect_err("raw-mode failure surfaces");
    assert!(error.to_string().contains("disable_raw"));
    assert_eq!(
        raw_only.calls,
        ["disable_raw"],
        "cleanup never touches state this guard did not acquire"
    );
    assert!(owned.raw, "the failed step stays owned");
    assert!(!owned.alternate);

    // Screen still owned: raw mode is never disabled, not even on failure.
    let mut screen_only = RecordingIo::failing(["leave_alternate"]);
    let mut owned = Ownership {
        raw: false,
        alternate: true,
        mouse: false,
        bracketed_paste: false,
        keyboard: false,
        published: false,
    };
    let error = restore(&mut screen_only, &mut owned).expect_err("leave failure surfaces");
    assert!(error.to_string().contains("leave_alternate"));
    assert_eq!(screen_only.calls, ["leave_alternate"]);
    assert!(owned.alternate, "the failed step stays owned");
    assert!(!owned.raw);
}

#[test]
fn restore_without_ownership_performs_no_writes() {
    let mut io = RecordingIo::default();
    let mut owned = Ownership::default();
    restore(&mut io, &mut owned).expect("nothing to restore is not an error");
    assert!(
        io.calls.is_empty(),
        "a session that owns nothing emits no escape sequences"
    );
    assert!(!owned.raw && !owned.alternate && !owned.published);
}

#[test]
fn panic_during_setup_keeps_acquired_ownership_for_the_teardown_path() {
    let mut io = RecordingIo::panicking("enter_alternate");
    let mut owned = Ownership::default();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        acquire(&mut io, &mut owned)
    }));
    assert!(result.is_err(), "the interrupt propagates");
    assert_eq!(
        io.calls,
        ["enable_raw", "enter_alternate"],
        "the step after the interrupt is never attempted"
    );
    assert!(
        owned.raw && owned.alternate && owned.mouse,
        "resources acquired before the interrupt stay recorded for `Drop`"
    );
    assert!(
        !owned.published,
        "nothing was published, so the panic path cannot have released it"
    );

    // The guard syncs from the published flags before cleaning up:
    // ownership that was never published must survive that sync, or the
    // teardown would silently skip the resources it acquired.
    owned.sync_from_published();
    assert!(
        owned.raw && owned.alternate,
        "unpublished ownership is never lost"
    );
    assert!(!owned.published);

    // A faulted teardown keeps the still-owned steps; mouse capture was
    // already released by the faulted attempt, so the retry covers only
    // the screen and raw mode.
    let mut failing = RecordingIo::failing(["leave_alternate", "disable_raw"]);
    assert!(restore(&mut failing, &mut owned).is_err());
    assert!(
        owned.raw && owned.alternate && !owned.mouse,
        "a failed teardown stays owned"
    );

    let mut healthy = RecordingIo::default();
    restore(&mut healthy, &mut owned).expect("the retry restores");
    assert_eq!(healthy.calls, ["leave_alternate", "disable_raw"]);
    assert!(!owned.raw && !owned.alternate && !owned.mouse);
}

#[test]
fn panic_before_any_acquisition_records_no_ownership() {
    let mut io = RecordingIo::panicking("enable_raw");
    let mut owned = Ownership::default();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        acquire(&mut io, &mut owned)
    }));
    assert!(result.is_err());
    assert_eq!(io.calls, ["enable_raw"], "no later step was attempted");
    assert!(
        !owned.raw && !owned.alternate,
        "nothing was acquired, so nothing is owned"
    );

    let mut teardown = RecordingIo::default();
    restore(&mut teardown, &mut owned).expect("nothing to restore");
    assert!(
        teardown.calls.is_empty(),
        "the teardown of an interrupted setup writes nothing"
    );
}

#[test]
fn panic_during_restore_leaves_the_remaining_steps_owned() {
    // Documented limitation, pinned rather than endorsed: `restore`
    // propagates a panic out of an operation, so the step after it is not
    // attempted in that call. Ownership is left untouched, which is what
    // keeps the retry honest.
    let mut io = RecordingIo::panicking("leave_alternate");
    let mut owned = acquired_unpublished();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        restore(&mut io, &mut owned)
    }));
    assert!(result.is_err(), "the panic propagates out of restore");
    assert_eq!(
        io.calls,
        [
            "disable_mouse",
            "disable_keyboard_enhancement",
            "disable_bracketed_paste",
            "leave_alternate"
        ]
    );
    assert!(owned.alternate, "the interrupted step stays owned");
    assert!(owned.raw, "the unattempted step stays owned");
    assert!(!owned.mouse, "the completed step was released");
    assert!(
        !owned.keyboard && !owned.bracketed_paste,
        "completed modes were released"
    );

    let mut retry = RecordingIo::default();
    restore(&mut retry, &mut owned).expect("the retry restores both");
    assert_eq!(retry.calls, ["leave_alternate", "disable_raw"]);
    assert!(!owned.raw && !owned.alternate && !owned.mouse);
}

#[test]
fn is_active_reports_any_retained_resource() {
    // `mem::forget` keeps `Drop` — which publishes ownership — out of
    // this module; see the scope limit above.
    fn active(raw: bool, alternate: bool, mouse: bool, paste: bool, keyboard: bool) -> bool {
        let guard = TerminalGuard {
            owned: Ownership {
                raw,
                alternate,
                mouse,
                bracketed_paste: paste,
                keyboard,
                published: false,
            },
            stdout: io::stdout(),
        };
        let active = guard.is_active();
        std::mem::forget(guard);
        active
    }
    assert!(
        !active(false, false, false, false, false),
        "an unowned guard is inactive"
    );
    assert!(
        active(true, false, false, false, false),
        "retained raw mode keeps it active"
    );
    assert!(
        active(false, true, false, false, false),
        "a retained alternate screen keeps it active"
    );
    assert!(
        active(false, false, true, false, false),
        "retained mouse capture keeps it active"
    );
    assert!(
        active(false, false, false, true, false),
        "retained bracketed paste keeps it active"
    );
    assert!(
        active(false, false, false, false, true),
        "retained keyboard enhancement keeps it active"
    );
    assert!(active(true, true, true, true, true));
}

#[test]
fn ownership_copies_are_independent_and_default_to_nothing_owned() {
    let mut owned = acquired_unpublished();
    let copy = owned;
    assert!(copy.raw && copy.alternate && !copy.published);
    owned.raw = false;
    assert!(copy.raw, "a copy keeps the value it was taken from");
    assert!(!owned.raw);
    assert!(
        !Ownership::default().published,
        "a fresh record is unpublished, so `setup` owns nothing yet"
    );
}
