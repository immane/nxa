use super::{hex_digit, hex_value, is_unreserved, percent_decode_bytes, percent_encode};

/// Every reserved byte encodes to exactly one three-character escape.
#[test]
fn percent_encode_emits_three_characters_per_reserved_byte() {
    for byte in 0u8..=u8::MAX {
        let encoded = percent_encode(&[byte]);
        if is_unreserved(byte) {
            assert_eq!(encoded, char::from(byte).to_string(), "byte {byte:#04X}");
        } else {
            assert_eq!(encoded, format!("%{byte:02X}"), "byte {byte:#04X}");
            assert_eq!(encoded.len(), 3);
        }
        assert!(encoded.is_ascii());
    }
    assert_eq!(percent_encode(&[]), "");
    assert_eq!(percent_encode(b"abc"), "abc");
    assert_eq!(percent_encode("é".as_bytes()), "%C3%A9");
}

/// The passthrough set is exactly RFC 3986 unreserved, nothing more.
#[test]
fn is_unreserved_matches_the_rfc3986_set_exactly() {
    let expected: Vec<u8> = (b'A'..=b'Z')
        .chain(b'a'..=b'z')
        .chain(b'0'..=b'9')
        .chain(*b"-._~")
        .collect();
    assert_eq!(expected.len(), 66, "26+26+10+4 unreserved bytes");
    for byte in 0u8..=u8::MAX {
        assert_eq!(
            is_unreserved(byte),
            expected.contains(&byte),
            "byte {byte:#04X}"
        );
    }
    for reserved in [
        b' ', b'=', b'%', b'+', b'/', b':', b'@', b'\x1b', 0x7F, 0x80,
    ] {
        assert!(!is_unreserved(reserved), "byte {reserved:#04X} is reserved");
    }
}

/// Uppercase hex output, with the low nibble masked off.
#[test]
fn hex_digit_emits_uppercase_and_masks_the_low_nibble() {
    let digits = b"0123456789ABCDEF";
    for nibble in 0u8..=0xFF {
        assert_eq!(
            hex_digit(nibble),
            char::from(digits[usize::from(nibble & 0x0F)])
        );
    }
    assert_eq!(hex_digit(0x00), '0');
    assert_eq!(hex_digit(0x0A), 'A');
    assert_eq!(hex_digit(0x0F), 'F');
    assert_eq!(hex_digit(0x10), '0', "only the low nibble is used");
    assert_eq!(hex_digit(0xFF), 'F');
    assert!(hex_digit(0xAB).is_ascii_uppercase());
}

/// Both hex cases are accepted for decoding; nothing else is.
#[test]
fn hex_value_accepts_exactly_ascii_hex_digits() {
    for byte in 0u8..=u8::MAX {
        let expected = match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        };
        assert_eq!(hex_value(byte), expected, "byte {byte:#04X}");
    }
    for value in 0u8..=0x09 {
        assert_eq!(hex_value(b'0' + value), Some(value), "digit {value}");
    }
    for value in 0u8..=0x05 {
        assert_eq!(hex_value(b'A' + value), Some(10 + value), "upper {value}");
        assert_eq!(hex_value(b'a' + value), Some(10 + value), "lower {value}");
    }
    // The letters immediately after `F` are no longer hex digits.
    for rejected in *b"GHIJKLM" {
        assert_eq!(hex_value(rejected), None, "byte {rejected:#04X}");
        assert_eq!(hex_value(rejected.to_ascii_lowercase()), None);
    }
    for rejected in [b'/', b':', b'@', b'G', b'g', b'z', b' ', 0x80, 0xFF] {
        assert_eq!(hex_value(rejected), None, "byte {rejected:#04X}");
    }
}

/// Byte-level reversibility: every byte value survives encode/decode, so
/// the private decoder is total on well-formed escapes regardless of
/// whether the bytes happen to be valid UTF-8.
#[test]
fn percent_decode_bytes_roundtrips_every_byte_value() {
    let bytes: Vec<u8> = (0u8..=u8::MAX).collect();
    let encoded = percent_encode(&bytes);
    assert!(encoded.is_ascii());
    assert_eq!(
        percent_decode_bytes(encoded.as_bytes()).expect("byte roundtrip"),
        bytes
    );
    for byte in 0u8..=u8::MAX {
        let single = [byte];
        let encoded = percent_encode(&single);
        assert_eq!(
            percent_decode_bytes(encoded.as_bytes()).expect("single byte"),
            single,
            "byte {byte:#04X}"
        );
    }
    assert_eq!(percent_decode_bytes(&[]).expect("empty"), Vec::<u8>::new());
}

/// Malformed escapes are rejected before any UTF-8 validation, and
/// plain bytes pass through untouched.
#[test]
fn percent_decode_bytes_rejects_malformed_and_passes_through_plain() {
    assert_eq!(percent_decode_bytes(b"").expect("empty"), Vec::<u8>::new());
    assert_eq!(percent_decode_bytes(b"plain").expect("plain"), b"plain");
    assert_eq!(percent_decode_bytes(b"a=b c").expect("plain"), b"a=b c");
    assert_eq!(percent_decode_bytes(b"%41").expect("escape"), b"A");
    assert_eq!(percent_decode_bytes(b"%41%42").expect("two"), b"AB");
    assert_eq!(percent_decode_bytes(b"%4a%4A").expect("mixed case"), b"JJ");
    for malformed in [
        &b"%"[..],
        b"%2",
        b"%GG",
        b"%G2",
        b"%2G",
        b"abc%",
        b"abc%4",
        b"%%41",
        b"%41%",
        b"%+0",
        b"% 0",
    ] {
        assert_eq!(
            percent_decode_bytes(malformed).expect_err("malformed"),
            super::PercentDecodeError::MalformedEscape,
            "rejects {:?}",
            String::from_utf8_lossy(malformed)
        );
    }
}

/// Encoding never emits a raw byte that could break `key=value` line
/// framing: every byte outside the passthrough set becomes an escape.
#[test]
fn encoded_output_is_pure_ascii_unreserved_or_escaped() {
    let all_bytes: Vec<u8> = (0u8..=u8::MAX).collect();
    let encoded = percent_encode(&all_bytes);
    assert!(encoded.is_ascii());
    assert!(!encoded.contains([' ', '=', '\n', '\r', '\x1b']));
    let bytes = encoded.as_bytes();
    let mut index = 0;
    let mut escapes = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let pair = &encoded[index + 1..index + 3];
            assert!(
                pair.bytes().all(|byte| byte.is_ascii_hexdigit()),
                "escape uses hex digits: {encoded}"
            );
            assert_eq!(
                pair,
                pair.to_ascii_uppercase(),
                "escape uses uppercase hex: {encoded}"
            );
            escapes += 1;
            index += 3;
        } else {
            assert!(is_unreserved(bytes[index]), "unreserved only: {encoded}");
            index += 1;
        }
    }
    // 66 unreserved bytes stay literal, the other 190 become escapes.
    assert_eq!(escapes, 190);
    assert_eq!(index, encoded.len(), "escape framing is exact");
}
