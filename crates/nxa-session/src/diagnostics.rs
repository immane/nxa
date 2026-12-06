//! Private runtime diagnostics re-exported from the shared config crate.
//!
//! The bounded log lives in `nxa-config`, which owns the private file I/O, so
//! both the TUI client and the stdio child can attach the same implementation
//! without depending on `nxa-session`.

pub use nxa_config::diagnostics::*;
