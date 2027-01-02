use super::*;

/// Decodes the machine encoding produced by [`sanitize`]. Bytes that are not
/// `%` escapes pass through unchanged, so the decoder also accepts plain
/// ASCII values. Escapes are accepted in either hex case and validated as
/// UTF-8; a malformed escape or invalid byte sequence is rejected.
pub fn percent_decode(encoded: &str) -> Result<String, PercentDecodeError> {
    let decoded = percent_decode_bytes(encoded.as_bytes())?;
    String::from_utf8(decoded).map_err(|_| PercentDecodeError::InvalidUtf8)
}
/// Writes every report line followed by a newline, then flushes. The caller
/// owns failure mapping; [`std::io::ErrorKind::BrokenPipe`] must not be
/// turned into a panic or a silently swallowed success.
pub fn write_report_lines<W: Write>(writer: &mut W, lines: &[String]) -> std::io::Result<()> {
    for line in lines {
        writeln!(writer, "{line}")?;
    }
    writer.flush()
}
pub(super) fn percent_encode(bytes: &[u8]) -> String {
    let mut encoded = String::with_capacity(bytes.len());
    for &byte in bytes {
        if is_unreserved(byte) {
            encoded.push(char::from(byte));
        } else {
            encoded.push('%');
            encoded.push(hex_digit(byte >> 4));
            encoded.push(hex_digit(byte & 0x0F));
        }
    }
    encoded
}
pub(super) fn percent_decode_bytes(bytes: &[u8]) -> Result<Vec<u8>, PercentDecodeError> {
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'%' {
            let high = bytes
                .get(index + 1)
                .copied()
                .and_then(hex_value)
                .ok_or(PercentDecodeError::MalformedEscape)?;
            let low = bytes
                .get(index + 2)
                .copied()
                .and_then(hex_value)
                .ok_or(PercentDecodeError::MalformedEscape)?;
            decoded.push((high << 4) | low);
            index += 3;
        } else {
            decoded.push(byte);
            index += 1;
        }
    }
    Ok(decoded)
}
pub(super) fn is_unreserved(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~')
}
pub(super) fn hex_digit(nibble: u8) -> char {
    char::from(b"0123456789ABCDEF"[usize::from(nibble & 0x0F)])
}
pub(super) fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}
