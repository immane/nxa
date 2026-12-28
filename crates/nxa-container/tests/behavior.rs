//! Container protocol integration tests share one executable.

#[cfg(all(feature = "companion-client", unix))]
mod companion;
mod worker_protocol;
