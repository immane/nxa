//! Timestamped server diagnostics.
//!
//! Server stderr is a local operator log, not a protocol stream. Every line
//! starts with `timestamp_unix_s=` so HTTP and runtime events can be aligned
//! with a user-visible failure. Messages must stay metadata-only: no request
//! bodies, prompts, headers, or credentials.

use std::io::Write;
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub(crate) fn line_with_timestamp(timestamp: u64, message: std::fmt::Arguments<'_>) -> String {
    format!("timestamp_unix_s={timestamp} {message}\n")
}

pub(crate) fn write_line(message: std::fmt::Arguments<'_>) {
    let line = line_with_timestamp(unix_seconds(), message);
    let stderr = std::io::stderr();
    let _ = stderr.lock().write_all(line.as_bytes());
}

macro_rules! server_log {
    ($($arg:tt)*) => {
        $crate::logging::write_line(format_args!($($arg)*))
    };
}

pub(crate) use server_log;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_log_lines_carry_the_unix_timestamp_prefix() {
        assert_eq!(
            line_with_timestamp(1, format_args!("nxa-server: http status=409")),
            "timestamp_unix_s=1 nxa-server: http status=409\n"
        );
    }
}
