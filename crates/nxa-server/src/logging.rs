//! Local, metadata-only server events. Callers supply fixed event names and
//! fields from the operation itself, never raw HTTP paths, headers or bodies.

use std::fmt;
use std::io::{self, Write};
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) fn event(name: &'static str, fields: fmt::Arguments<'_>) {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let _ = writeln!(
        io::stderr().lock(),
        "timestamp_unix_s={timestamp} nxa-server: event={name} {fields}"
    );
}
