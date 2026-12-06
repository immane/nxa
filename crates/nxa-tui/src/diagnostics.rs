//! Local runtime diagnostics re-exported from the shared config crate.
//!
//! `DiagnosticLog` lives in `nxa-config`, which owns the private file I/O, so
//! the TUI client, the in-process backend and the stdio child can open and
//! attach the same bounded, private sink without depending on session storage.

pub(crate) use nxa_config::DiagnosticLog;
