use nxa_wire::{
    DecodeError, Frame, decode, decode_agent_error, decode_command_response, decode_snapshot,
    encode, encode_agent_error, encode_command_response, encode_snapshot,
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
fn submit_model_is_optional_and_round_trips() {
    for model in [None, Some("model-1".to_owned())] {
        let frame = nxa_wire::Frame::Request {
            id: "id-submit-model".to_owned(),
            op: nxa_wire::Op::Submit {
                command: nxa_core::SubmitCommand {
                    request: support::request("req-submit-model"),
                    session: support::session(),
                    input: "do the task".to_owned(),
                    images: Vec::new(),
                    profile: "default".to_owned(),
                    read_only: false,
                },
                skill: None,
                model: model.clone(),
            },
        };
        let encoded = encode(&frame);
        assert_eq!(
            encoded.get("model").and_then(Value::as_str),
            model.as_deref(),
            "submit model is encoded only when present"
        );
        round_trip(&frame);
    }
}

#[test]
fn session_create_helpers_is_optional_and_round_trips() {
    for helpers in [false, true] {
        let frame = nxa_wire::Frame::Request {
            id: "id-session-create-helpers".to_owned(),
            op: nxa_wire::Op::SessionCreate {
                model: Some("model-1".to_owned()),
                project_root: None,
                helpers,
            },
        };
        let encoded = encode(&frame);
        assert_eq!(
            encoded.get("helpers").and_then(Value::as_bool),
            helpers.then_some(true),
            "helpers is encoded only when true"
        );
        round_trip(&frame);
    }
    let encoded = encode(&nxa_wire::Frame::Request {
        id: "id-session-create-default".to_owned(),
        op: nxa_wire::Op::SessionCreate {
            model: None,
            project_root: None,
            helpers: false,
        },
    });
    let Value::Object(mut map) = encoded else {
        panic!("encoded request is an object");
    };
    map.remove("helpers");
    let decoded = decode(map).expect("absent helpers decodes");
    assert!(matches!(
        decoded,
        nxa_wire::Frame::Request {
            op: nxa_wire::Op::SessionCreate { helpers: false, .. },
            ..
        }
    ));
}

#[test]
fn ready_workspace_is_optional_and_round_trips() {
    for workspace in [
        None,
        Some(nxa_wire::WorkspaceInfo {
            root: None,
            execution: None,
        }),
        Some(nxa_wire::WorkspaceInfo {
            root: Some("/tmp/project".to_owned()),
            execution: None,
        }),
        Some(nxa_wire::WorkspaceInfo {
            root: Some("/tmp/project".to_owned()),
            execution: Some("container".to_owned()),
        }),
    ] {
        let frame = nxa_wire::Frame::Ready {
            protocol: 1,
            server: "nxa-headless/0.4.0".to_owned(),
            capabilities: vec!["history".to_owned()],
            limits: nxa_wire::Limits {
                max_frame_bytes: 1_048_576,
                max_pending_requests: 64,
                max_sessions: 8,
            },
            workspace: workspace.clone(),
        };
        let encoded = encode(&frame);
        assert_eq!(
            encoded.get("workspace").is_some(),
            workspace.is_some(),
            "workspace is encoded only when the child reports it"
        );
        round_trip(&frame);
    }
}

#[test]
fn history_restore_result_carries_session_and_restored_response() {
    let restored = support::command_response();
    let frame = nxa_wire::Frame::Reply {
        id: "id-history-restore".to_owned(),
        reply: nxa_core::CommandReply::Accepted,
        error: None,
        result: Some(serde_json::json!({
            "session": support::session().as_str(),
            "restored": encode_command_response(&restored),
        })),
    };
    let encoded = encode(&frame);
    assert_eq!(encoded["result"]["session"], support::session().as_str());
    let decoded = decode_command_response(&encoded["result"]["restored"])
        .expect("nested restored response decodes");
    assert_eq!(decoded, restored);
    round_trip(&frame);
}

#[test]
fn history_status_result_carries_legacy_presence() {
    let frame = nxa_wire::Frame::Reply {
        id: "id-history-status".to_owned(),
        reply: nxa_core::CommandReply::Accepted,
        error: None,
        result: Some(serde_json::json!({ "legacy_present": false })),
    };
    let encoded = encode(&frame);
    assert_eq!(encoded["result"]["legacy_present"], false);
    round_trip(&frame);
}

#[test]
fn diagnostics_status_result_carries_write_failure() {
    for write_failed in [false, true] {
        let frame = nxa_wire::Frame::Reply {
            id: "id-diagnostics-status".to_owned(),
            reply: nxa_core::CommandReply::Accepted,
            error: None,
            result: Some(serde_json::json!({ "write_failed": write_failed })),
        };
        let encoded = encode(&frame);
        assert_eq!(encoded["result"]["write_failed"], write_failed);
        round_trip(&frame);
    }
}

#[test]
fn accepted_submit_reply_result_carries_run_and_model() {
    let frame = nxa_wire::Frame::Reply {
        id: "id-reply-submit-model".to_owned(),
        reply: nxa_core::CommandReply::Accepted,
        error: None,
        result: Some(serde_json::json!({
            "run": "run-1",
            "model": "model-1",
        })),
    };
    let encoded = encode(&frame);
    assert_eq!(encoded["result"]["run"], "run-1");
    assert_eq!(encoded["result"]["model"], "model-1");
    round_trip(&frame);
}

#[test]
fn snapshot_round_trips() {
    let snapshot = support::snapshot();
    let decoded = decode_snapshot(&encode_snapshot(&snapshot)).expect("snapshot decodes");
    assert_eq!(decoded, snapshot);
}

#[test]
fn config_snapshot_round_trips() {
    let snapshot = support::config_snapshot();
    let encoded = nxa_wire::encode_config_snapshot(&snapshot);
    let decoded = nxa_wire::decode_config_snapshot(&encoded).expect("config snapshot decodes");
    assert_eq!(decoded, snapshot);
}

#[test]
fn skills_and_project_completion_results_round_trip() {
    let list = support::skill_list();
    assert_eq!(
        nxa_wire::decode_skill_list(&nxa_wire::encode_skill_list(&list)).unwrap(),
        list
    );
    let preview = support::skill_preview();
    assert_eq!(
        nxa_wire::decode_skill_preview(&nxa_wire::encode_skill_preview(&preview)).unwrap(),
        preview
    );
    let completion = support::project_completion();
    assert_eq!(
        nxa_wire::decode_project_completion(&nxa_wire::encode_project_completion(&completion))
            .unwrap(),
        completion
    );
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
    assert_eq!(events.len(), 17, "every EventPayload variant is sampled");
    for event in events {
        round_trip(&nxa_wire::Frame::Event(event));
    }
}

#[test]
fn discarded_response_preserves_legacy_shape_and_validates_limit_details() {
    use nxa_core::{EventPayload, OutputLimitNotice, RunEvent, TurnId};
    let frame = |output_limit, retry| {
        Frame::Event(RunEvent::new(
            support::session(),
            support::run(),
            8,
            EventPayload::ModelResponseDiscarded {
                turn: TurnId::new("turn-1").unwrap(),
                output_limit,
                retry,
            },
        ))
    };
    let legacy = frame(None, false);
    assert_eq!(
        encode(&legacy)["payload"],
        serde_json::json!({"type":"model-response-discarded", "turn":"turn-1"})
    );
    round_trip(&legacy);
    for kind in [
        OutputLimitNotice::Reasoning,
        OutputLimitNotice::Text,
        OutputLimitNotice::Tool,
        OutputLimitNotice::OversizedEdit,
        OutputLimitNotice::Empty,
    ] {
        for retry in [false, true] {
            round_trip(&frame(Some(kind), retry));
        }
    }
    let mut encoded = encode(&legacy);
    encoded["payload"]["output_limit"] = Value::from("reasoning");
    let parse = |value: &Value| decode(value.as_object().unwrap().clone());
    assert_eq!(
        parse(&encoded),
        Ok(frame(Some(OutputLimitNotice::Reasoning), false))
    );
    encoded["payload"]["retry"] = Value::from("yes");
    assert_eq!(parse(&encoded), Err(DecodeError::InvalidField("retry")));
    encoded["payload"]["retry"] = Value::from(false);
    encoded["payload"]["output_limit"] = Value::from("unknown");
    assert_eq!(
        parse(&encoded),
        Err(DecodeError::InvalidField("output_limit"))
    );
}
