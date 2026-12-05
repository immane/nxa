use nxa_wire::{
    decode, decode_agent_error, decode_command_response, decode_snapshot, encode,
    encode_agent_error, encode_command_response, encode_snapshot,
};
use serde_json::Value;

use crate::support;

fn round_trip(frame: &nxa_wire::Frame) {
    let encoded = encode(frame);
    let Value::Object(map) = encoded else {
        panic!("encoded frame is not an object");
    };
    let decoded = decode(map).expect("encoded frame decodes");
    assert_eq!(&decoded, frame);
}

#[test]
fn every_frame_round_trips() {
    for (name, frame) in support::frames() {
        let encoded = encode(&frame);
        let Value::Object(map) = encoded else {
            panic!("{name} is not an object");
        };
        let decoded = decode(map).unwrap_or_else(|error| panic!("{name} decode: {error}"));
        assert_eq!(decoded, frame, "{name} did not round-trip");
    }
}

#[test]
fn snapshot_round_trips() {
    let snapshot = support::snapshot();
    let decoded = decode_snapshot(&encode_snapshot(&snapshot)).expect("snapshot decodes");
    assert_eq!(decoded, snapshot);
}

#[test]
fn command_response_round_trips() {
    let response = support::command_response();
    let decoded =
        decode_command_response(&encode_command_response(&response)).expect("response decodes");
    assert_eq!(decoded, response);
}

#[test]
fn agent_error_round_trips() {
    let error = support::agent_error();
    let decoded = decode_agent_error(&encode_agent_error(&error)).expect("error decodes");
    assert_eq!(decoded, error);
}

#[test]
fn every_event_payload_round_trips() {
    let events = support::run_events();
    assert_eq!(events.len(), 16, "every EventPayload variant is sampled");
    for event in events {
        round_trip(&nxa_wire::Frame::Event(event));
    }
}
