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
fn steer_binds_session_run_request_text_and_round_trips() {
    let frame = nxa_wire::Frame::Request {
        id: "id-steer".to_owned(),
        op: nxa_wire::Op::Steer {
            session: support::session(),
            run: support::run(),
            request: support::request("req-steer"),
            text: "adjust course".to_owned(),
        },
    };
    let encoded = encode(&frame);
    assert_eq!(encoded["op"], "steer");
    assert_eq!(encoded["session"], support::session().as_str());
    assert_eq!(encoded["run"], support::run().as_str());
    assert_eq!(encoded["request"], "req-steer");
    assert_eq!(encoded["text"], "adjust course");
    round_trip(&frame);
    let Value::Object(map) = encoded else {
        panic!("encoded request is an object");
    };
    for field in ["session", "run", "request", "text"] {
        let mut missing = map.clone();
        missing.remove(field);
        assert_eq!(
            decode(missing),
            Err(DecodeError::MissingField(field)),
            "missing {field}"
        );
    }
    for (field, value) in [
        ("session", Value::from("bad/session")),
        ("run", Value::from("bad/run")),
        ("request", Value::from("bad/request")),
        ("text", Value::from(7)),
    ] {
        let mut broken = map.clone();
        broken.insert(field.to_owned(), value);
        let expected = if field == "text" {
            DecodeError::MissingField(field)
        } else {
            DecodeError::InvalidField(field)
        };
        assert_eq!(decode(broken), Err(expected), "invalid {field}");
    }
}

#[test]
fn task_session_create_is_an_independent_operation_with_create_defaults() {
    for (model, project_root, helpers) in [
        (None, None, false),
        (Some("model-1".to_owned()), None, false),
        (None, Some("/tmp/project".to_owned()), true),
    ] {
        let frame = nxa_wire::Frame::Request {
            id: "id-task-session-create-defaults".to_owned(),
            op: nxa_wire::Op::TaskSessionCreate {
                model: model.clone(),
                project_root: project_root.clone(),
                helpers,
            },
        };
        let encoded = encode(&frame);
        assert_eq!(encoded["op"], "session.create-tasks");
        assert_eq!(
            encoded.get("model").and_then(Value::as_str),
            model.as_deref(),
            "model is encoded only when present"
        );
        assert_eq!(
            encoded.get("project_root").and_then(Value::as_str),
            project_root.as_deref(),
            "project_root is encoded only when present"
        );
        assert_eq!(
            encoded.get("helpers").and_then(Value::as_bool),
            helpers.then_some(true),
            "helpers is encoded only when true"
        );
        round_trip(&frame);
    }
}

#[test]
fn task_inspect_round_trips_and_defaults_optional_fields() {
    for (action, task_id, stream, offset) in [
        ("list", None, None, 0_u64),
        ("stop", Some("task-1".to_owned()), None, 0),
        (
            "output",
            Some("task-1".to_owned()),
            Some("stderr".to_owned()),
            64,
        ),
    ] {
        let frame = nxa_wire::Frame::Request {
            id: "id-task-inspect".to_owned(),
            op: nxa_wire::Op::TaskInspect {
                session: support::session(),
                action: action.to_owned(),
                task_id: task_id.clone(),
                stream: stream.clone(),
                offset,
            },
        };
        let encoded = encode(&frame);
        assert_eq!(encoded["op"], "task.inspect");
        assert_eq!(encoded["session"], support::session().as_str());
        assert_eq!(encoded["action"], action);
        assert_eq!(
            encoded.get("task_id").and_then(Value::as_str),
            task_id.as_deref(),
            "task_id is encoded only when present"
        );
        assert_eq!(
            encoded.get("stream").and_then(Value::as_str),
            stream.as_deref(),
            "stream is encoded only when present"
        );
        assert_eq!(
            encoded.get("offset").and_then(Value::as_u64),
            Some(offset),
            "offset is always encoded"
        );
        round_trip(&frame);
    }
}

#[test]
fn task_inspect_defaults_absent_offset_and_rejects_bad_field_types() {
    let encoded = encode(&nxa_wire::Frame::Request {
        id: "id-task-inspect-default".to_owned(),
        op: nxa_wire::Op::TaskInspect {
            session: support::session(),
            action: "output".to_owned(),
            task_id: Some("task-1".to_owned()),
            stream: Some("stdout".to_owned()),
            offset: 0,
        },
    });
    assert_eq!(
        encoded.get("offset").and_then(Value::as_u64),
        Some(0),
        "{encoded}"
    );
    let Value::Object(map) = encoded else {
        panic!("encoded request is an object");
    };
    let mut absent = map.clone();
    absent.remove("offset");
    assert_eq!(
        decode(absent).expect("absent offset decodes"),
        nxa_wire::Frame::Request {
            id: "id-task-inspect-default".to_owned(),
            op: nxa_wire::Op::TaskInspect {
                session: support::session(),
                action: "output".to_owned(),
                task_id: Some("task-1".to_owned()),
                stream: Some("stdout".to_owned()),
                offset: 0,
            },
        }
    );
    for field in ["task_id", "stream"] {
        let mut broken = map.clone();
        broken.insert(field.to_owned(), Value::from(1));
        assert_eq!(
            decode(broken),
            Err(DecodeError::InvalidField(field)),
            "{field}"
        );
    }
    for offset in [Value::from(-1), Value::from("1"), Value::from(true)] {
        let mut broken = map.clone();
        broken.insert("offset".to_owned(), offset);
        assert_eq!(decode(broken), Err(DecodeError::InvalidField("offset")));
    }
    let mut missing = map;
    missing.remove("action");
    assert_eq!(decode(missing), Err(DecodeError::MissingField("action")));
}

#[test]
fn ready_workspace_is_optional_and_round_trips() {
    for workspace in [
        None,
        Some(nxa_wire::WorkspaceInfo {
            root: None,
            report: None,
            execution: None,
        }),
        Some(nxa_wire::WorkspaceInfo {
            root: Some("/tmp/project".to_owned()),
            execution: None,
            report: None,
        }),
        Some(nxa_wire::WorkspaceInfo {
            root: Some("/tmp/project".to_owned()),
            execution: Some("container".to_owned()),
            report: None,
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
fn ready_execution_requires_capability_and_consistent_workspace() {
    let mut ready = serde_json::json!({
        "v":1, "kind":"ready", "protocol":1, "server":"test",
        "limits":{"max_frame_bytes":4096,"max_pending_requests":1,"max_sessions":1},
        "capabilities":[], "workspace":{"root":"/project","execution":"local"},
        "execution":{"backend":"local","permission_mode":"unrestricted"}
    });
    let parse = |v: &serde_json::Value| decode(v.as_object().unwrap().clone());
    assert!(encode(&parse(&ready).unwrap()).get("execution").is_none());
    ready["capabilities"] = serde_json::json!(["execution-report-v1"]);
    let frame = parse(&ready).unwrap();
    assert_eq!(encode(&frame)["execution"], ready["execution"]);
    ready["execution"]["backend"] = "container".into();
    assert!(parse(&ready).is_err());
    ready["execution"]["permission_mode"] = serde_json::Value::Null;
    assert!(parse(&ready).is_err());
    ready["workspace"]["execution"] = "container".into();
    round_trip(&parse(&ready).unwrap());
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
