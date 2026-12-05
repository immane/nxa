use std::io::Cursor;

use nxa_wire::{FrameError, MAX_FRAME_BYTES, read_frame, write_frame};
use serde_json::json;

fn exact_frame() -> Vec<u8> {
    let padding = "a".repeat(MAX_FRAME_BYTES - 9);
    format!("{{\"x\":\"{padding}\"}}\n").into_bytes()
}

#[test]
fn exactly_max_frame_bytes_is_accepted() {
    let bytes = exact_frame();
    assert_eq!(bytes.len(), MAX_FRAME_BYTES);
    let frame = read_frame(&mut Cursor::new(bytes))
        .expect("exact frame reads")
        .expect("frame present");
    assert_eq!(
        frame["x"].as_str().expect("string field").len(),
        MAX_FRAME_BYTES - 9
    );
}

#[test]
fn one_byte_over_max_is_rejected() {
    let padding = "a".repeat(MAX_FRAME_BYTES - 8);
    let bytes = format!("{{\"x\":\"{padding}\"}}\n").into_bytes();
    assert_eq!(bytes.len(), MAX_FRAME_BYTES + 1);
    assert!(matches!(
        read_frame(&mut Cursor::new(bytes)),
        Err(FrameError::TooLarge)
    ));
}

#[test]
fn invalid_utf8_is_rejected() {
    let bytes = b"{\"x\":\"\xff\"}\n";
    assert!(matches!(
        read_frame(&mut Cursor::new(bytes)),
        Err(FrameError::InvalidUtf8)
    ));
}

#[test]
fn invalid_json_is_rejected() {
    assert!(matches!(
        read_frame(&mut Cursor::new(b"{not json}\n")),
        Err(FrameError::InvalidJson)
    ));
}

#[test]
fn non_object_json_is_rejected() {
    assert!(matches!(
        read_frame(&mut Cursor::new(b"[1,2,3]\n")),
        Err(FrameError::NotAnObject)
    ));
}

#[test]
fn truncated_final_frame_is_rejected() {
    assert!(matches!(
        read_frame(&mut Cursor::new(b"{\"x\":1}")),
        Err(FrameError::Truncated)
    ));
}

#[test]
fn clean_eof_returns_none() {
    assert!(
        read_frame(&mut Cursor::new(Vec::new()))
            .expect("clean EOF")
            .is_none()
    );
}

#[test]
fn two_frames_read_back_to_back() {
    let mut reader = Cursor::new(b"{\"a\":1}\n{\"b\":2}\n".to_vec());
    let first = read_frame(&mut reader)
        .expect("first frame")
        .expect("present");
    let second = read_frame(&mut reader)
        .expect("second frame")
        .expect("present");
    assert_eq!(first["a"], json!(1));
    assert_eq!(second["b"], json!(2));
    assert!(read_frame(&mut reader).expect("clean EOF").is_none());
}

#[test]
fn oversized_write_is_rejected_before_writing() {
    let value = json!({ "x": "a".repeat(MAX_FRAME_BYTES) });
    let mut output = Vec::new();
    assert!(matches!(
        write_frame(&mut output, &value),
        Err(FrameError::TooLarge)
    ));
    assert!(output.is_empty(), "nothing is written on rejection");
}

#[test]
fn write_then_read_round_trips() {
    let value = json!({ "hello": "world" });
    let mut output = Vec::new();
    write_frame(&mut output, &value).expect("frame writes");
    assert!(output.ends_with(b"\n"));
    let decoded = read_frame(&mut Cursor::new(output))
        .expect("frame reads")
        .expect("frame present");
    assert_eq!(serde_json::Value::Object(decoded), value);
}
