use super::*;
use nxa_config::{PermissionMode, UserConfig};
use nxa_core::CommandReply;
use nxa_frontend::shared_user_config;
use serde_json::json;

fn ready_with(capabilities: &[&str]) -> ReadyInfo {
    ReadyInfo {
        protocol: 1,
        server: "nxa-headless/test".to_owned(),
        capabilities: capabilities
            .iter()
            .map(|capability| (*capability).to_owned())
            .collect(),
        limits: nxa_wire::Limits {
            max_frame_bytes: 1_048_576,
            max_pending_requests: 64,
            max_sessions: 8,
        },
        workspace: None,
    }
}

fn ready_with_report(capabilities: &[&str], report: Option<ExecutionReport>) -> ReadyInfo {
    let (root, execution) = match report {
        Some(ExecutionReport::None) => (None, Some("local".to_owned())),
        Some(ExecutionReport::Container) => {
            (Some("/workspace".to_owned()), Some("container".to_owned()))
        }
        Some(_) => (Some("/workspace".to_owned()), Some("local".to_owned())),
        None => (None, None),
    };
    ReadyInfo {
        workspace: Some(nxa_wire::WorkspaceInfo {
            root,
            execution,
            report: if capabilities.contains(&EXECUTION_REPORT_CAPABILITY) {
                report
            } else {
                None
            },
        }),
        ..ready_with(capabilities)
    }
}

fn task_config(
    active_model: Option<&str>,
    root: Option<&str>,
    execution: ExecutionMode,
    strict_tools: bool,
    demo: bool,
) -> SessionConfig {
    SessionConfig {
        diagnostics: None,
        user_config: shared_user_config(UserConfig::default_config(), None),
        settings: nxa_config::load_settings(nxa_config::SettingsProfile::Tui, None, &[])
            .expect("test settings load"),
        active_model: active_model.map(str::to_owned),
        tools_root: root.map(std::path::PathBuf::from),
        strict_tools,
        execution,
        gateway_image: None,
        workload_image: None,
        demo,
    }
}

fn task_config_with_mode(
    active_model: Option<&str>,
    root: Option<&str>,
    execution: ExecutionMode,
    strict_tools: bool,
    demo: bool,
    permission_mode: PermissionMode,
) -> SessionConfig {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock after epoch")
        .as_nanos();
    let directory =
        std::env::temp_dir().join(format!("nxa-tui-task-mode-{}-{nonce}", std::process::id()));
    std::fs::create_dir_all(&directory).expect("temporary directory");
    let base = directory.join("base.json");
    std::fs::write(
        &base,
        format!(
            r#"{{"revision":1,"profiles":{{"tui":{{"tools":{{"permission_mode":"{}"}}}}}}}}"#,
            permission_mode.as_str()
        ),
    )
    .expect("temporary settings");
    let settings = nxa_config::load_settings(nxa_config::SettingsProfile::Tui, Some(&base), &[])
        .expect("test settings load");
    std::fs::remove_dir_all(directory).expect("temporary directory removed");
    let mut config = task_config(active_model, root, execution, strict_tools, demo);
    config.settings = settings;
    config
}

#[test]
fn task_views_requested_requires_capability_and_local_development() {
    let capable = ready_with_report(
        &["task-views-v1", EXECUTION_REPORT_CAPABILITY],
        Some(ExecutionReport::Development),
    );
    let old = ready_with(&["helpers"]);
    let unknown = ready_with(&["task-views-v1"]);
    let missing_report = ready_with_report(&["task-views-v1", EXECUTION_REPORT_CAPABILITY], None);
    let local_dev = task_config(
        Some("model-a"),
        Some("/workspace"),
        ExecutionMode::Local,
        false,
        false,
    );
    assert!(task_views_requested(&capable, &local_dev));
    assert!(!task_views_requested(&old, &local_dev));
    assert!(!task_views_requested(&unknown, &local_dev));
    assert!(!task_views_requested(&missing_report, &local_dev));
    for (label, config) in [
        (
            "demo",
            task_config(
                Some("model-a"),
                Some("/workspace"),
                ExecutionMode::Local,
                false,
                true,
            ),
        ),
        (
            "container",
            task_config(
                Some("model-a"),
                Some("/workspace"),
                ExecutionMode::Container,
                false,
                false,
            ),
        ),
        (
            "no root",
            task_config(None, None, ExecutionMode::Local, false, false),
        ),
        (
            "strict tools",
            task_config(
                Some("model-a"),
                Some("/workspace"),
                ExecutionMode::Local,
                true,
                false,
            ),
        ),
        (
            "unrestricted",
            task_config_with_mode(
                Some("model-a"),
                Some("/workspace"),
                ExecutionMode::Local,
                false,
                false,
                PermissionMode::Unrestricted,
            ),
        ),
    ] {
        assert!(!task_views_requested(&capable, &config), "{label}");
    }
}

#[test]
fn session_create_op_selects_task_session_only_when_requested() {
    let ready = ready_with_report(
        &["task-views-v1", "helpers", EXECUTION_REPORT_CAPABILITY],
        Some(ExecutionReport::Development),
    );
    let dev = task_config(
        Some("model-a"),
        Some("/workspace"),
        ExecutionMode::Local,
        false,
        false,
    );
    let (op, requested) = session_create_op(&ready, &dev);
    assert!(requested);
    assert_eq!(
        op,
        Op::TaskSessionCreate {
            model: Some("model-a".to_owned()),
            project_root: None,
            helpers: true,
        }
    );

    let old = ready_with(&["helpers"]);
    let (op, requested) = session_create_op(&old, &dev);
    assert!(!requested);
    assert_eq!(
        op,
        Op::SessionCreate {
            model: Some("model-a".to_owned()),
            project_root: None,
            helpers: true,
        }
    );

    let strict = task_config(
        Some("model-a"),
        Some("/workspace"),
        ExecutionMode::Local,
        true,
        false,
    );
    let (op, requested) = session_create_op(&ready, &strict);
    assert!(!requested);
    assert_eq!(
        op,
        Op::SessionCreate {
            model: Some("model-a".to_owned()),
            project_root: None,
            helpers: true,
        }
    );
}

#[test]
fn negotiated_task_views_require_requested_create_and_boolean_true() {
    assert!(negotiated_task_views(
        true,
        Some(&json!({"task_views": true}))
    ));
    assert!(!negotiated_task_views(
        false,
        Some(&json!({"task_views": true}))
    ));
    for result in [
        None,
        Some(json!({})),
        Some(json!({"task_views": false})),
        Some(json!({"task_views": "true"})),
        Some(json!({"task_views": 1})),
        Some(json!({"task_views": null})),
    ] {
        assert!(!negotiated_task_views(true, result.as_ref()), "{result:?}");
    }
}

#[test]
fn task_inspect_op_binds_its_session_and_arguments() {
    let session = SessionId::new("sess-tasks").expect("test session id");
    assert_eq!(
        task_inspect_op(&session, "output", Some("t1"), Some("stderr"), 42),
        Op::TaskInspect {
            session: session.clone(),
            action: "output".to_owned(),
            task_id: Some("t1".to_owned()),
            stream: Some("stderr".to_owned()),
            offset: 42,
        }
    );
    assert_eq!(
        task_inspect_op(&session, "list", None, None, 0),
        Op::TaskInspect {
            session: session.clone(),
            action: "list".to_owned(),
            task_id: None,
            stream: None,
            offset: 0,
        }
    );
}

#[test]
fn task_inspect_rejects_unknown_actions_and_malformed_arguments() {
    assert_eq!(validate_task_request("list", None, None, 0), Ok(()));
    assert_eq!(validate_task_request("stop", Some("t1"), None, 0), Ok(()));
    assert_eq!(validate_task_request("output", Some("t1"), None, 7), Ok(()));
    assert_eq!(
        validate_task_request("output", Some("t1"), Some("stdout"), 0),
        Ok(())
    );
    assert_eq!(
        validate_task_request("output", Some("t1"), Some("stderr"), 9),
        Ok(())
    );

    assert_eq!(
        validate_task_request("list", Some("t1"), None, 0),
        Err("invalid task arguments")
    );
    assert_eq!(
        validate_task_request("list", None, Some("stdout"), 0),
        Err("invalid task arguments")
    );
    assert_eq!(
        validate_task_request("list", None, None, 1),
        Err("invalid task arguments")
    );
    assert_eq!(
        validate_task_request("stop", None, None, 0),
        Err("invalid task arguments")
    );
    assert_eq!(
        validate_task_request("stop", Some(""), None, 0),
        Err("invalid task arguments")
    );
    assert_eq!(
        validate_task_request("stop", Some("t\0"), None, 0),
        Err("invalid task arguments")
    );
    assert_eq!(
        validate_task_request("stop", Some("t1"), Some("stdout"), 0),
        Err("invalid task arguments")
    );
    assert_eq!(
        validate_task_request("stop", Some("t1"), None, 1),
        Err("invalid task arguments")
    );
    assert_eq!(
        validate_task_request("output", None, Some("stdout"), 0),
        Err("invalid task arguments")
    );
    assert_eq!(
        validate_task_request("output", Some("t1"), Some("combined"), 0),
        Err("invalid task arguments")
    );
    let long = "x".repeat(MAX_TASK_ID_BYTES + 1);
    assert_eq!(
        validate_task_request("stop", Some(long.as_str()), None, 0),
        Err("invalid task arguments")
    );
    assert_eq!(
        validate_task_request("output", Some(long.as_str()), Some("stdout"), 0),
        Err("invalid task arguments")
    );
    for action in ["", "wait", "LIST", "unknown"] {
        assert_eq!(
            validate_task_request(action, None, None, 0),
            Err("invalid task action"),
            "{action}"
        );
    }
}

#[test]
fn task_inspect_validates_task_list_replies() {
    let valid = json!([
        {"task_id": "t1", "status": "running"},
        {
            "task_id": "t2",
            "status": "exited",
            "exit_code": 0,
            "signal": null,
            "run": "r1",
            "call": "c1"
        }
    ]);
    assert_eq!(
        finish_task_reply(
            "list",
            Reply {
                reply: CommandReply::Accepted,
                error: None,
                result: Some(valid.clone()),
            }
        ),
        Ok(valid.clone())
    );
    assert_eq!(
        finish_task_reply(
            "list",
            Reply {
                reply: CommandReply::Rejected,
                error: None,
                result: Some(valid.clone()),
            }
        ),
        Err("task request rejected")
    );
    assert_eq!(
        finish_task_reply(
            "list",
            Reply {
                reply: CommandReply::Accepted,
                error: None,
                result: None,
            }
        ),
        Err("invalid task response")
    );
    assert_eq!(
        finish_task_reply(
            "list",
            Reply {
                reply: CommandReply::Accepted,
                error: Some(nxa_wire::WireError {
                    category: ErrorCategory::Internal,
                    code: "unexpected".to_owned(),
                    message: None,
                    retry: RetryGuidance::DoNotRetry,
                }),
                result: Some(valid.clone()),
            }
        ),
        Err("invalid task response")
    );
    for bad in [
        json!({}),
        json!([42]),
        json!([{"status": "running"}]),
        json!([{"task_id": "t1"}]),
        json!([{"task_id": "", "status": "running"}]),
        json!([{"task_id": "t1", "status": ""}]),
        json!([{"task_id": "t1", "status": 1}]),
        json!([{"task_id": "t1", "status": "running", "exit_code": "0"}]),
        json!([{"task_id": "t1", "status": "running", "exit_code": -1}]),
        json!([{"task_id": "t1", "status": "running", "run": 7}]),
        json!([{"task_id": "t1", "status": "running", "run": ""}]),
        json!([{"task_id": "t1\n", "status": "running"}]),
    ] {
        assert_eq!(
            validate_task_result("list", &bad),
            Err("invalid task response"),
            "{bad}"
        );
    }
    let too_many = serde_json::Value::Array(
        (0..=MAX_TASK_LIST_ENTRIES)
            .map(|index| json!({"task_id": format!("t{index}"), "status": "running"}))
            .collect(),
    );
    assert_eq!(
        validate_task_result("list", &too_many),
        Err("invalid task response")
    );
}

#[test]
fn task_inspect_validates_stop_snapshots() {
    let snapshot = json!({
        "task_id": "t1",
        "run": "r1",
        "call": "c1",
        "status": "exited",
        "exit_code": 0,
        "signal": null
    });
    assert_eq!(
        finish_task_reply(
            "stop",
            Reply {
                reply: CommandReply::Accepted,
                error: None,
                result: Some(snapshot.clone()),
            }
        ),
        Ok(snapshot.clone())
    );
    assert_eq!(
        validate_task_result("stop", &json!({"task_id": "t2", "status": "running"})),
        Ok(())
    );
    for bad in [
        json!([]),
        json!({"task_id": "t1"}),
        json!({"status": "running"}),
        json!({"task_id": "t1", "status": null}),
        json!({"task_id": "t1", "status": "running", "signal": "SIGTERM"}),
        json!({"task_id": "t1", "status": "running", "exit_code": 1.5}),
        json!({"task_id": "t1", "status": "running", "call": []}),
    ] {
        assert_eq!(
            validate_task_result("stop", &bad),
            Err("invalid task response"),
            "{bad}"
        );
    }
}

#[test]
fn task_inspect_validates_output_pages() {
    let page = json!({
        "offset": 0,
        "next": 3,
        "end": 10,
        "discarded": 0,
        "truncated": false,
        "text": "abc"
    });
    assert_eq!(
        finish_task_reply(
            "output",
            Reply {
                reply: CommandReply::Accepted,
                error: None,
                result: Some(page.clone()),
            }
        ),
        Ok(page.clone())
    );
    let truncated = json!({
        "offset": 5,
        "next": 8,
        "end": 10,
        "discarded": 5,
        "truncated": true,
        "text": "\u{fffd}xyz"
    });
    assert_eq!(validate_task_result("output", &truncated), Ok(()));
    let at_boundary = json!({
        "offset": 5,
        "next": 5,
        "end": 10,
        "discarded": 5,
        "truncated": false,
        "text": ""
    });
    assert_eq!(validate_task_result("output", &at_boundary), Ok(()));
    let extra = json!({
        "offset": 0,
        "next": 3,
        "end": 10,
        "discarded": 0,
        "truncated": false,
        "text": "abc",
        "extra": true
    });
    assert_eq!(validate_task_result("output", &extra), Ok(()));
    for bad in [
        json!([]),
        json!({"offset": 0, "next": 3, "end": 10, "discarded": 0, "truncated": false}),
        json!({"offset": 4, "next": 3, "end": 10, "discarded": 0, "truncated": false, "text": ""}),
        json!({"offset": 0, "next": 11, "end": 10, "discarded": 0, "truncated": false, "text": ""}),
        json!({"offset": 3, "next": 3, "end": 10, "discarded": 5, "truncated": false, "text": ""}),
        json!({"offset": 2, "next": 5, "end": 10, "discarded": 5, "truncated": true, "text": ""}),
        json!({"offset": 6, "next": 6, "end": 10, "discarded": 5, "truncated": true, "text": ""}),
        json!({"offset": 0, "next": 3, "end": 10, "discarded": 0, "truncated": true, "text": ""}),
        json!({"offset": 0, "next": 3, "end": 10, "discarded": 0, "truncated": false, "text": 7}),
        json!({"offset": 0, "next": 3, "end": 10, "discarded": 0, "truncated": true, "text": "abc"}),
    ] {
        assert_eq!(
            validate_task_result("output", &bad),
            Err("invalid task response"),
            "{bad}"
        );
    }
    let huge = json!({
        "offset": 0,
        "next": 3,
        "end": 10,
        "discarded": 0,
        "truncated": false,
        "text": "x".repeat(MAX_TASK_PAGE_TEXT_BYTES + 1)
    });
    assert_eq!(
        validate_task_result("output", &huge),
        Err("invalid task response")
    );
}

#[test]
fn task_client_is_clone_and_send() {
    fn assert_clone_send<T: Clone + Send + 'static>() {}
    assert_clone_send::<TaskClient>();
}
