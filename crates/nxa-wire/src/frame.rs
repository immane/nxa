//! Bounded newline-delimited JSON framing.

use std::io::{self, BufRead, Write};

use serde_json::{Map, Value};

/// Maximum frame length in bytes, including the terminating newline.
pub const MAX_FRAME_BYTES: usize = 1_048_576;

/// Framing failure. The stream is not resynchronized after any of these.
#[derive(Debug)]
pub enum FrameError {
    /// The frame would exceed [`MAX_FRAME_BYTES`].
    TooLarge,
    /// The frame bytes are not valid UTF-8.
    InvalidUtf8,
    /// The frame is not valid JSON.
    InvalidJson,
    /// The JSON value is not an object.
    NotAnObject,
    /// End of input arrived before the terminating newline.
    Truncated,
    /// The underlying reader or writer failed.
    Io(io::Error),
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLarge => write!(f, "frame exceeds {MAX_FRAME_BYTES} bytes"),
            Self::InvalidUtf8 => write!(f, "frame is not valid UTF-8"),
            Self::InvalidJson => write!(f, "frame is not valid JSON"),
            Self::NotAnObject => write!(f, "frame is not a JSON object"),
            Self::Truncated => write!(f, "frame ended before its newline"),
            Self::Io(error) => write!(f, "frame I/O failed: {error}"),
        }
    }
}

impl std::error::Error for FrameError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for FrameError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Reads one newline-terminated UTF-8 JSON object.
///
/// Returns `Ok(None)` on clean EOF at a frame boundary. The reader is never
/// asked to buffer more than [`MAX_FRAME_BYTES`] frame bytes, including the
/// newline.
pub fn read_frame(reader: &mut impl BufRead) -> Result<Option<Map<String, Value>>, FrameError> {
    let mut bytes = Vec::new();
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return if bytes.is_empty() {
                Ok(None)
            } else {
                Err(FrameError::Truncated)
            };
        }
        if let Some(newline) = available.iter().position(|byte| *byte == b'\n') {
            if bytes.len() + newline + 1 > MAX_FRAME_BYTES {
                return Err(FrameError::TooLarge);
            }
            bytes.extend_from_slice(&available[..newline]);
            reader.consume(newline + 1);
            break;
        }
        if bytes.len() + available.len() >= MAX_FRAME_BYTES {
            return Err(FrameError::TooLarge);
        }
        bytes.extend_from_slice(available);
        let consumed = available.len();
        reader.consume(consumed);
    }

    let text = std::str::from_utf8(&bytes).map_err(|_| FrameError::InvalidUtf8)?;
    let value: Value = serde_json::from_str(text).map_err(|_| FrameError::InvalidJson)?;
    match value {
        Value::Object(map) => Ok(Some(map)),
        _ => Err(FrameError::NotAnObject),
    }
}

/// Writes one compact JSON value followed by a newline, then flushes.
///
/// The encoded frame is checked against [`MAX_FRAME_BYTES`] before any byte is
/// written, so an oversized frame does not leave a partial record.
pub fn write_frame(writer: &mut impl Write, value: &Value) -> Result<(), FrameError> {
    let encoded = serde_json::to_vec(value).map_err(|_| FrameError::InvalidJson)?;
    if encoded.len() + 1 > MAX_FRAME_BYTES {
        return Err(FrameError::TooLarge);
    }
    writer.write_all(&encoded)?;
    writer.write_all(b"\n")?;
    writer.flush()?;
    Ok(())
}
