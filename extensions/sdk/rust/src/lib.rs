#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

pub mod http;
mod run;
pub mod schema;
mod stdio;

pub use run::{Observation, Outcome, RunResult};
pub use stdio::{Launch, Session};

/// Protocol failures intentionally omit raw frames, prompts and credentials.
#[derive(Debug)]
pub enum Error {
    Protocol,
    Unsupported,
    Interrupted,
    Rejected,
    Limit,
    Io(std::io::Error),
}

impl From<std::io::Error> for Error {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Protocol => "invalid extension protocol message",
            Self::Unsupported => "unsupported extension capability or event",
            Self::Interrupted => "extension session interrupted",
            Self::Rejected => "extension request rejected",
            Self::Limit => "extension limit exceeded",
            Self::Io(_) => "extension I/O failure",
        })
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}
