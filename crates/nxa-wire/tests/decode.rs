use nxa_wire::{DecodeError, Frame, decode, encode};
use serde_json::{Value, json};

fn object(frame: &Frame) -> serde_json::Map<String, Value> {
    match encode(frame) {
        Value::Object(map) => map,
        _ => panic!("frame is not an object"),
    }
}

#[test]
fn wrong_version_is_rejected() {
    let mut map = object(&Frame::Hello {
        min: 1,
        max: 1,
        client: "client".to_owned(),
    });
    map.insert("v".to_owned(), json!(2));
    assert_eq!(decode(map), Err(DecodeError::InvalidVersion));
}

#[test]
fn unknown_kind_is_rejected() {
    let mut map = object(&Frame::ProtocolError {
        code: "unsupported-version".to_owned(),
        message: None,
        supported: None,
    });
    map.insert("kind".to_owned(), json!("mystery"));
    assert_eq!(
        decode(map),
        Err(DecodeError::UnknownKind("mystery".to_owned()))
    );
}

#[test]
fn unknown_op_carries_request_id() {
    let mut map = object(&Frame::Request {
        id: "req-unknown".to_owned(),
        op: nxa_wire::Op::HistoryImport,
    });
    map.insert("op".to_owned(), json!("mystery.op"));
    assert_eq!(
        decode(map),
        Err(DecodeError::UnknownOp {
            id: "req-unknown".to_owned()
        })
    );
}

#[test]
fn request_id_must_be_one_to_128_bytes() {
    let mut empty = object(&Frame::Request {
        id: "req".to_owned(),
        op: nxa_wire::Op::HistoryImport,
    });
    empty.insert("id".to_owned(), json!(""));
    assert_eq!(decode(empty), Err(DecodeError::InvalidField("id")));

    let mut long = object(&Frame::Request {
        id: "req".to_owned(),
        op: nxa_wire::Op::HistoryImport,
    });
    long.insert("id".to_owned(), json!("a".repeat(129)));
    assert_eq!(decode(long), Err(DecodeError::InvalidField("id")));

    let mut boundary = object(&Frame::Request {
        id: "req".to_owned(),
        op: nxa_wire::Op::HistoryImport,
    });
    boundary.insert("id".to_owned(), json!("a".repeat(128)));
    assert!(decode(boundary).is_ok(), "128 bytes is accepted");
}

#[test]
fn invalid_session_and_run_ids_are_rejected() {
    let mut session = object(&Frame::Request {
        id: "req-1".to_owned(),
        op: nxa_wire::Op::SessionClose {
            session: nxa_core::SessionId::new("ok").expect("valid"),
        },
    });
    session.insert("session".to_owned(), json!("bad/id"));
    assert_eq!(decode(session), Err(DecodeError::InvalidField("session")));

    let mut run = object(&Frame::Request {
        id: "req-2".to_owned(),
        op: nxa_wire::Op::Snapshot(nxa_core::GetSnapshotCommand {
            request: nxa_core::RequestId::new("req-snapshot").expect("valid"),
            run: nxa_core::RunId::new("run-1").expect("valid"),
        }),
    });
    run.insert("run".to_owned(), json!("run 1"));
    assert_eq!(decode(run), Err(DecodeError::InvalidField("run")));
}

#[test]
fn unknown_event_payload_is_rejected() {
    let event = support_event();
    let mut value = encode(&event);
    value["payload"]["type"] = json!("mystery-event");
    let Value::Object(map) = value else {
        panic!("event is an object");
    };
    assert_eq!(
        decode(map),
        Err(DecodeError::UnknownPayload("mystery-event".to_owned()))
    );
}

fn support_event() -> Frame {
    Frame::Event(nxa_core::RunEvent::new(
        nxa_core::SessionId::new("sess-1").expect("valid"),
        nxa_core::RunId::new("run-1").expect("valid"),
        0,
        nxa_core::EventPayload::RunStarted {
            request: nxa_core::RequestId::new("req-run").expect("valid"),
        },
    ))
}
