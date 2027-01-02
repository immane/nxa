//! Terminal setup/teardown with restoration on every exit path.
//!
//! [`TerminalGuard::setup`] enters raw mode, the alternate screen, and
//! bracketed paste, enables mouse capture, and enables keyboard enhancement
//! (disambiguated escape codes) when the terminal is known to support it.
//! It records ownership of each resource separately.
//! [`TerminalGuard::restore`] attempts every owned step even when an earlier
//! step fails and keeps a failed step owned so a later call (including
//! [`Drop`]) retries it. [`TerminalGuard::teardown`] keeps the previous
//! best-effort behavior for existing callers. [`install_panic_hook`] restores
//! an owned session before delegating to the previous hook and performs no
//! terminal writes when no session is owned, so headless panic output stays
//! free of escape codes.
//!
//! One terminal session per process is supported (M0): the panic path reads
//! the same ownership flags the guard publishes. Ownership acquired before
//! the first publish stays with the guard even if a panic interrupts setup:
//! the panic-path sync is skipped until the guard has published once, so
//! `Drop` still restores it.

mod capabilities;
use capabilities::*;

use std::io::{self, Stdout};
use std::sync::atomic::{AtomicBool, Ordering};

use crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};

/// Process-wide ownership mirrors for the panic path; one session at a time.
static RAW_OWNED: AtomicBool = AtomicBool::new(false);
static ALTERNATE_OWNED: AtomicBool = AtomicBool::new(false);
static MOUSE_OWNED: AtomicBool = AtomicBool::new(false);
static BRACKETED_PASTE_OWNED: AtomicBool = AtomicBool::new(false);
static KEYBOARD_OWNED: AtomicBool = AtomicBool::new(false);

/// Separate ownership of raw mode, the alternate screen, mouse capture,
/// bracketed paste, and keyboard enhancement so cleanup never touches state
/// this guard did not acquire.
#[derive(Debug, Clone, Copy, Default)]
struct Ownership {
    raw: bool,
    alternate: bool,
    mouse: bool,
    bracketed_paste: bool,
    keyboard: bool,
    /// True once these bits have been mirrored into the process-wide flags.
    /// Until the first publish the panic path cannot have released them, so
    /// [`Ownership::sync_from_published`] must leave them alone.
    published: bool,
}

impl Ownership {
    /// Publishes current ownership for the panic path.
    fn publish(&mut self) {
        RAW_OWNED.store(self.raw, Ordering::SeqCst);
        ALTERNATE_OWNED.store(self.alternate, Ordering::SeqCst);
        MOUSE_OWNED.store(self.mouse, Ordering::SeqCst);
        BRACKETED_PASTE_OWNED.store(self.bracketed_paste, Ordering::SeqCst);
        KEYBOARD_OWNED.store(self.keyboard, Ordering::SeqCst);
        self.published = true;
    }

    /// Intersects ownership with the published flags: a resource already
    /// released by the panic path must not be touched again. Before the
    /// first publish nothing was visible to the panic path, so the guard's
    /// own record is authoritative and must never be cleared here.
    fn sync_from_published(&mut self) {
        if !self.published {
            return;
        }
        self.raw &= RAW_OWNED.load(Ordering::SeqCst);
        self.alternate &= ALTERNATE_OWNED.load(Ordering::SeqCst);
        self.mouse &= MOUSE_OWNED.load(Ordering::SeqCst);
        self.bracketed_paste &= BRACKETED_PASTE_OWNED.load(Ordering::SeqCst);
        self.keyboard &= KEYBOARD_OWNED.load(Ordering::SeqCst);
    }
}

/// The terminal operations a guard performs. Production calls
/// crossterm; tests inject failures through this narrow boundary instead of
/// using a terminal or a general mocking framework.
trait TerminalIo {
    fn enable_raw(&mut self) -> io::Result<()>;
    fn disable_raw(&mut self) -> io::Result<()>;
    fn enter_alternate(&mut self) -> io::Result<()>;
    fn leave_alternate(&mut self) -> io::Result<()>;
    fn enable_mouse(&mut self) -> io::Result<()>;
    fn disable_mouse(&mut self) -> io::Result<()>;
    fn enable_bracketed_paste(&mut self) -> io::Result<()>;
    fn disable_bracketed_paste(&mut self) -> io::Result<()>;
    fn enable_keyboard_enhancement(&mut self) -> io::Result<()>;
    fn disable_keyboard_enhancement(&mut self) -> io::Result<()>;
}

/// Crossterm-backed [`TerminalIo`] over stdout.
struct CrosstermIo<'a>(&'a mut Stdout);

impl TerminalIo for CrosstermIo<'_> {
    fn enable_raw(&mut self) -> io::Result<()> {
        enable_raw_mode()
    }

    fn disable_raw(&mut self) -> io::Result<()> {
        disable_raw_mode()
    }

    fn enter_alternate(&mut self) -> io::Result<()> {
        execute!(self.0, EnterAlternateScreen)
    }

    fn leave_alternate(&mut self) -> io::Result<()> {
        execute!(self.0, LeaveAlternateScreen)
    }

    fn enable_mouse(&mut self) -> io::Result<()> {
        execute!(self.0, EnableMouseCapture)
    }

    fn disable_mouse(&mut self) -> io::Result<()> {
        execute!(self.0, DisableMouseCapture)
    }

    fn enable_bracketed_paste(&mut self) -> io::Result<()> {
        execute!(self.0, EnableBracketedPaste)
    }

    fn disable_bracketed_paste(&mut self) -> io::Result<()> {
        execute!(self.0, DisableBracketedPaste)
    }

    fn enable_keyboard_enhancement(&mut self) -> io::Result<()> {
        execute!(
            self.0,
            PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
        )
    }

    fn disable_keyboard_enhancement(&mut self) -> io::Result<()> {
        execute!(self.0, PopKeyboardEnhancementFlags)
    }
}

/// Acquires raw mode, the alternate screen, bracketed paste, optional keyboard
/// enhancement, and mouse capture, recording each resource at the attempt: a
/// write that fails while flushing can still have emitted part of the
/// sequence, so rollback must cover it. On failure the partial acquisition is
/// rolled back; steps whose rollback fails stay owned. Bracketed paste and
/// keyboard enhancement treat `Unsupported` (legacy Windows) as skipped
/// rather than failing setup.
#[cfg(test)]
fn acquire(io: &mut impl TerminalIo, owned: &mut Ownership) -> io::Result<()> {
    acquire_with_options(io, owned, true, true)
}

fn acquire_with_mouse(
    io: &mut impl TerminalIo,
    owned: &mut Ownership,
    mouse_capture: bool,
) -> io::Result<()> {
    acquire_with_options(io, owned, mouse_capture, keyboard_enhancement_supported())
}

fn acquire_with_options(
    io: &mut impl TerminalIo,
    owned: &mut Ownership,
    mouse_capture: bool,
    keyboard_enhancement: bool,
) -> io::Result<()> {
    io.enable_raw()?;
    owned.raw = true;
    owned.alternate = true;
    owned.mouse = mouse_capture;
    if let Err(error) = io.enter_alternate() {
        let _ = restore(io, owned);
        return Err(error);
    }

    owned.bracketed_paste = true;
    match io.enable_bracketed_paste() {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::Unsupported => {
            owned.bracketed_paste = false;
        }
        Err(error) => {
            let _ = restore(io, owned);
            return Err(error);
        }
    }

    if keyboard_enhancement {
        owned.keyboard = true;
        match io.enable_keyboard_enhancement() {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::Unsupported => {
                owned.keyboard = false;
            }
            Err(error) => {
                let _ = restore(io, owned);
                return Err(error);
            }
        }
    }

    if mouse_capture && let Err(error) = io.enable_mouse() {
        let _ = restore(io, owned);
        return Err(error);
    }
    Ok(())
}

/// Attempts every owned restoration step even when an earlier step fails,
/// and clears ownership only for steps that succeeded. A failed step stays
/// owned so the next `restore` (or `Drop`) retries it. Returns the first
/// error.
fn restore(io: &mut impl TerminalIo, owned: &mut Ownership) -> io::Result<()> {
    let mut first_error = None;
    if owned.mouse {
        match io.disable_mouse() {
            Ok(()) => owned.mouse = false,
            Err(error) => first_error = Some(error),
        }
    }
    if owned.keyboard {
        match io.disable_keyboard_enhancement() {
            Ok(()) => owned.keyboard = false,
            Err(error) => {
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
        }
    }
    if owned.bracketed_paste {
        match io.disable_bracketed_paste() {
            Ok(()) => owned.bracketed_paste = false,
            Err(error) => {
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
        }
    }
    if owned.alternate {
        match io.leave_alternate() {
            Ok(()) => owned.alternate = false,
            Err(error) => {
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
        }
    }
    if owned.raw {
        match io.disable_raw() {
            Ok(()) => owned.raw = false,
            Err(error) => {
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
        }
    }
    match first_error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

/// RAII terminal session. Setup and teardown are explicit; dropping the
/// guard always attempts teardown, and a failed step stays owned so the
/// next attempt can retry it.
#[derive(Debug)]
pub struct TerminalGuard {
    owned: Ownership,
    stdout: Stdout,
}
impl TerminalGuard {
    /// Enters raw mode, the alternate screen, bracketed paste, supported
    /// keyboard enhancement, and mouse capture.
    pub fn setup() -> io::Result<Self> {
        Self::setup_with_mouse(true)
    }

    /// Enters the terminal, optionally leaving mouse handling to the terminal.
    pub fn setup_with_mouse(mouse_capture: bool) -> io::Result<Self> {
        let mut guard = Self {
            owned: Ownership::default(),
            stdout: io::stdout(),
        };
        let result = {
            let mut io = CrosstermIo(&mut guard.stdout);
            acquire_with_mouse(&mut io, &mut guard.owned, mouse_capture)
        };
        guard.owned.publish();
        result?;
        Ok(guard)
    }

    /// Leaves the alternate screen, bracketed paste, keyboard enhancement,
    /// mouse capture, and raw mode, attempting every owned step even when an
    /// earlier step fails. A failed step stays owned so a later call retries
    /// it. Returns the first error.
    pub fn restore(&mut self) -> io::Result<()> {
        self.owned.sync_from_published();
        let result = {
            let mut io = CrosstermIo(&mut self.stdout);
            restore(&mut io, &mut self.owned)
        };
        self.owned.publish();
        result
    }

    /// Best-effort restoration for existing callers and [`Drop`]: identical
    /// to [`TerminalGuard::restore`] but the error is discarded. A failed
    /// step stays owned and is retried on the next call.
    pub fn teardown(&mut self) {
        let _ = self.restore();
    }

    /// Whether this guard still owns terminal state.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.owned.raw
            || self.owned.alternate
            || self.owned.mouse
            || self.owned.bracketed_paste
            || self.owned.keyboard
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        self.teardown();
    }
}

/// Restores whatever ownership is currently published, performing no
/// terminal writes when none is (headless runs).
fn restore_published(io: &mut impl TerminalIo) {
    let mut owned = Ownership {
        raw: RAW_OWNED.load(Ordering::SeqCst),
        alternate: ALTERNATE_OWNED.load(Ordering::SeqCst),
        mouse: MOUSE_OWNED.load(Ordering::SeqCst),
        bracketed_paste: BRACKETED_PASTE_OWNED.load(Ordering::SeqCst),
        keyboard: KEYBOARD_OWNED.load(Ordering::SeqCst),
        published: true,
    };
    let _ = restore(io, &mut owned);
    owned.publish();
}

/// Best-effort restoration for the panic path: no allocation, no panics,
/// errors ignored. A step that fails stays published so the guard's `Drop`
/// can retry it; with no owned session this writes nothing.
pub fn restore_for_panic() {
    let mut stdout = io::stdout();
    restore_published(&mut CrosstermIo(&mut stdout));
}

/// Installs a panic hook that restores an owned terminal session before
/// delegating to the previously installed hook. Headless runs own nothing,
/// so the hook emits no escape sequences there.
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_for_panic();
        previous(info);
    }));
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod cov_terminal_private;
