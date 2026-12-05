//! Local runtime diagnostics re-exported from the shared session crate.
//!
//! `DiagnosticLog` lives in `nxa-session` so the stdio child can open and
//! attach the same bounded, private sink without depending on the TUI.

pub(crate) use nxa_session::diagnostics::DiagnosticLog;
