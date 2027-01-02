//! Unit coverage for the non-default stdio path: flag parsing, sibling
//! resolution, launch-to-child argument mapping, and the control/data
//! split that lets the existing merger and reconciliation run unchanged.

use super::backend::{EventChannel, event_channel};
use super::*;
use nxa_core::{AssistantText, EventPayload, PersistenceState, RunFinished, RunOutcome, TurnId};

fn argv(args: &[&str]) -> Vec<String> {
    let mut argv = vec!["nxa-tui".to_owned()];
    argv.extend(args.iter().map(|arg| (*arg).to_owned()));
    argv
}

fn parsed(args: &[&str]) -> StartupArgs {
    match parse_startup_args(&argv(args)) {
        StartupAction::Run(args) => args,
        _ => panic!("expected a run action for {args:?}"),
    }
}

#[test]
fn backend_flag_defaults_to_in_process_and_accepts_stdio() {
    assert_eq!(parsed(&[]).backend, BackendMode::InProcess);
    assert_eq!(
        parsed(&["--backend", "in-process"]).backend,
        BackendMode::InProcess
    );
    assert_eq!(parsed(&["--backend", "stdio"]).backend, BackendMode::Stdio);
    for invalid in [
        vec!["--backend"],
        vec!["--backend", "remote"],
        vec!["--backend", "stdio", "--backend", "stdio"],
    ] {
        assert!(
            matches!(parse_startup_args(&argv(&invalid)), StartupAction::Usage),
            "{invalid:?} must be usage"
        );
    }
}

#[test]
fn stdio_container_selection_does_not_require_an_in_process_container_build() {
    let mut args = parsed(&[
        "--backend",
        "stdio",
        "--execution",
        "container",
        "--gateway-image",
        "gateway:fixture",
        "--container-image",
        "workload:fixture",
    ]);
    assert!(validate_execution_args(&args, true, false).is_ok());
    assert!(validate_execution_args(&args, false, false).is_err());

    args.backend = BackendMode::InProcess;
    let error = validate_execution_args(&args, true, false).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
}

#[test]
fn sibling_child_resolution_requires_the_file_beside_the_executable() {
    let directory = std::env::temp_dir().join(format!(
        "nxa-tui-stdio-child-{}-{}",
        std::process::id(),
        SESSION_NONCE.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&directory).unwrap();
    let exe = directory.join("nxa-tui");
    let error = sibling_child_from_exe(&exe).expect_err("missing child is an error");
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    assert!(
        error.to_string().contains("nxa-headless"),
        "clear message names the child: {error}"
    );
    let child = directory.join(child_program_name());
    std::fs::write(&child, b"").unwrap();
    assert_eq!(
        sibling_child_from_exe(&exe).unwrap(),
        std::fs::canonicalize(&child).unwrap()
    );
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn launch_settings_map_to_the_documented_child_arguments() {
    let launch = StdioLaunch {
        child: PathBuf::from("/install/nxa-headless"),
        entry: EntryPoint::Standalone,
        config: Some(PathBuf::from("/config/user.json")),
        base_config: Some(PathBuf::from("/config/base.json")),
        config_overlays: vec![
            PathBuf::from("/config/one.json"),
            PathBuf::from("/config/two.json"),
        ],
        history: Some(PathBuf::from("/data/sessions")),
        diagnostics: Some(PathBuf::from("/data/logs/tui-runtime.log")),
        history_default: false,
        diagnostics_default: false,
        tools_root: Some(PathBuf::from("/workspace")),
        strict_tools: true,
        permission_mode: None,
        execution: ExecutionMode::Local,
        execution_set: false,
        gateway_image: None,
        workload_image: None,
        network: Some(false),
    };
    let args: Vec<String> = stdio_child_args(&launch)
        .into_iter()
        .map(|arg| arg.into_string().expect("test arguments are UTF-8"))
        .collect();
    assert_eq!(
        args,
        [
            "--stdio",
            "--config",
            "/config/user.json",
            "--base-config",
            "/config/base.json",
            "--config-overlay",
            "/config/one.json",
            "--config-overlay",
            "/config/two.json",
            "--tools-root",
            "/workspace",
            "--strict-tools",
            "--network",
            "disabled",
            "--history",
            "/data/sessions",
            "--local-reasoning",
            "--diagnostics-log",
            "/data/logs/tui-runtime.log",
        ]
    );
}

#[test]
fn history_default_is_forwarded_without_an_explicit_history_path() {
    let launch = StdioLaunch {
        child: PathBuf::from("/install/nxa-headless"),
        entry: EntryPoint::Standalone,
        config: None,
        base_config: None,
        config_overlays: Vec::new(),
        history: None,
        diagnostics: None,
        history_default: true,
        diagnostics_default: false,
        tools_root: Some(PathBuf::from("/workspace")),
        strict_tools: true,
        permission_mode: None,
        execution: ExecutionMode::Local,
        execution_set: false,
        gateway_image: None,
        workload_image: None,
        network: None,
    };
    let args: Vec<String> = stdio_child_args(&launch)
        .into_iter()
        .map(|arg| arg.into_string().expect("test arguments are UTF-8"))
        .collect();
    assert_eq!(
        args,
        [
            "--stdio",
            "--tools-root",
            "/workspace",
            "--strict-tools",
            "--history-default",
            "--local-reasoning",
        ]
    );
}

#[test]
fn explicit_permission_mode_is_forwarded_without_synthesizing_legacy_strict() {
    let launch = StdioLaunch {
        child: PathBuf::from("/install/nxa-headless"),
        entry: EntryPoint::Standalone,
        config: None,
        base_config: None,
        config_overlays: Vec::new(),
        history: None,
        diagnostics: None,
        history_default: false,
        diagnostics_default: false,
        tools_root: Some(PathBuf::from("/workspace")),
        strict_tools: false,
        permission_mode: Some(PermissionMode::Strict),
        execution: ExecutionMode::Local,
        execution_set: false,
        gateway_image: None,
        workload_image: None,
        network: None,
    };
    let args: Vec<String> = stdio_child_args(&launch)
        .into_iter()
        .map(|arg| arg.into_string().expect("test arguments are UTF-8"))
        .collect();
    assert_eq!(
        args,
        [
            "--stdio",
            "--tools-root",
            "/workspace",
            "--permission-mode",
            "strict",
            "--local-reasoning",
        ]
    );
    assert!(!args.iter().any(|arg| arg == "--strict-tools"));
}

#[test]
fn container_launch_settings_map_to_execution_and_image_flags() {
    let launch = StdioLaunch {
        child: PathBuf::from("/install/nxa-headless"),
        entry: EntryPoint::Standalone,
        config: None,
        base_config: None,
        config_overlays: Vec::new(),
        history: None,
        diagnostics: None,
        history_default: false,
        diagnostics_default: false,
        tools_root: Some(PathBuf::from("/workspace")),
        strict_tools: false,
        permission_mode: None,
        execution: ExecutionMode::Container,
        execution_set: true,
        gateway_image: Some("sha256:gateway".to_owned()),
        workload_image: Some("sha256:workload".to_owned()),
        network: Some(true),
    };
    let args: Vec<String> = stdio_child_args(&launch)
        .into_iter()
        .map(|arg| arg.into_string().expect("test arguments are UTF-8"))
        .collect();
    assert_eq!(
        args,
        [
            "--stdio",
            "--tools-root",
            "/workspace",
            "--execution",
            "container",
            "--gateway-image",
            "sha256:gateway",
            "--workload-image",
            "sha256:workload",
            "--network",
            "enabled",
            "--local-reasoning",
        ]
    );
}

#[test]
fn explicit_local_execution_override_is_forwarded_while_legacy_argv_is_preserved() {
    let mut launch = StdioLaunch {
        child: PathBuf::from("/install/nxa-headless"),
        entry: EntryPoint::Standalone,
        config: None,
        base_config: None,
        config_overlays: Vec::new(),
        history: None,
        diagnostics: None,
        history_default: false,
        diagnostics_default: false,
        tools_root: Some(PathBuf::from("/workspace")),
        strict_tools: false,
        permission_mode: None,
        execution: ExecutionMode::Local,
        execution_set: true,
        gateway_image: None,
        workload_image: None,
        network: None,
    };
    let args: Vec<String> = stdio_child_args(&launch)
        .into_iter()
        .map(|arg| arg.into_string().expect("test arguments are UTF-8"))
        .collect();
    assert_eq!(
        args,
        [
            "--stdio",
            "--tools-root",
            "/workspace",
            "--execution",
            "local",
            "--local-reasoning",
        ]
    );
    launch.execution_set = false;
    let legacy: Vec<String> = stdio_child_args(&launch)
        .into_iter()
        .map(|arg| arg.into_string().expect("test arguments are UTF-8"))
        .collect();
    assert_eq!(
        legacy,
        ["--stdio", "--tools-root", "/workspace", "--local-reasoning",],
        "legacy/default local startup keeps its existing child argv"
    );
}

#[test]
fn stdio_diagnostics_failure_is_reported_once() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("current-thread runtime");
    let session = backend::StdioSession::for_diagnostics_test(vec![true, true]);
    let backend = BackendSession::Stdio(session);
    assert!(runtime.block_on(backend.report_diagnostics_failure()));
    assert!(
        !runtime.block_on(backend.report_diagnostics_failure()),
        "the same child sink failure is reported once"
    );
}

#[test]
fn in_process_backend_never_reports_child_diagnostics_failure() {
    let (runtime, _streams) =
        backend::build_demo_runtime(tui_runtime_limits()).expect("demo runtime");
    let session = BackendSession::from_runtime(runtime);
    let async_runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("current-thread runtime");
    assert!(!async_runtime.block_on(session.report_diagnostics_failure()));
}

#[test]
fn events_split_into_the_runtime_control_and_data_channels() {
    let session = SessionId::new("sess-split").unwrap();
    let run = RunId::new("run-split").unwrap();
    let text = RunEvent::new(
        session.clone(),
        run.clone(),
        0,
        EventPayload::AssistantTextDelta(
            AssistantText::new(TurnId::new("turn-split").unwrap(), "item", "text").unwrap(),
        ),
    );
    assert_eq!(event_channel(&text), EventChannel::Data);
    let finished = RunEvent::new(
        session,
        run,
        1,
        EventPayload::RunFinished(
            RunFinished::new(RunOutcome::Completed, PersistenceState::Ephemeral, None).unwrap(),
        ),
    );
    assert_eq!(event_channel(&finished), EventChannel::Control);
}

fn helper_session(
    active_model: Option<&str>,
    tools_root: Option<std::path::PathBuf>,
    execution: ExecutionMode,
    demo: bool,
) -> SessionConfig {
    SessionConfig {
        diagnostics: None,
        user_config: shared_user_config(UserConfig::default_config(), None),
        settings: nxa_config::load_settings(nxa_config::SettingsProfile::Tui, None, &[]).unwrap(),
        active_model: active_model.map(str::to_owned),
        tools_root,
        strict_tools: true,
        execution,
        gateway_image: None,
        workload_image: None,
        demo,
    }
}

fn ready_with(capabilities: &[&str]) -> nxa_wire::ReadyInfo {
    nxa_wire::ReadyInfo {
        protocol: 1,
        server: "nxa-headless/0.4.0".to_owned(),
        capabilities: capabilities.iter().map(|name| (*name).to_owned()).collect(),
        limits: nxa_wire::Limits {
            max_frame_bytes: 1_048_576,
            max_pending_requests: 64,
            max_sessions: 8,
        },
        workspace: None,
    }
}

#[test]
fn stdio_session_create_requests_helpers_under_in_process_conditions() {
    let ready = ready_with(&["helpers"]);
    let root = Some(std::path::PathBuf::from("/workspace"));
    assert!(backend::helpers_requested(
        &ready,
        &helper_session(Some("model-a"), root.clone(), ExecutionMode::Local, false),
    ));
    assert!(!backend::helpers_requested(
        &ready,
        &helper_session(Some("model-a"), root.clone(), ExecutionMode::Local, true),
    ));
    assert!(!backend::helpers_requested(
        &ready,
        &helper_session(
            Some("model-a"),
            root.clone(),
            ExecutionMode::Container,
            false
        ),
    ));
    assert!(!backend::helpers_requested(
        &ready,
        &helper_session(None, root.clone(), ExecutionMode::Local, false),
    ));
    assert!(!backend::helpers_requested(
        &ready,
        &helper_session(Some("model-a"), None, ExecutionMode::Local, false),
    ));
    assert!(!backend::helpers_requested(
        &ready_with(&["submit-model"]),
        &helper_session(Some("model-a"), root, ExecutionMode::Local, false),
    ));
}

#[test]
fn stdio_late_helpers_require_all_three_capabilities_and_local_project() {
    let late = ready_with(&["helpers", "submit-model", "helpers-late-model-v1"]);
    let root = Some(std::path::PathBuf::from("/workspace"));
    assert!(late.supports_late_helpers());
    assert!(backend::helpers_requested(
        &late,
        &helper_session(None, root.clone(), ExecutionMode::Local, false),
    ));
    assert!(backend::helpers_requested(
        &late,
        &helper_session(Some("model-a"), root.clone(), ExecutionMode::Local, false),
    ));
    assert!(!backend::helpers_requested(
        &late,
        &helper_session(None, root.clone(), ExecutionMode::Local, true),
    ));
    assert!(!backend::helpers_requested(
        &late,
        &helper_session(None, root.clone(), ExecutionMode::Container, false),
    ));
    assert!(!backend::helpers_requested(
        &late,
        &helper_session(None, None, ExecutionMode::Local, false),
    ));
    for missing in ["helpers", "submit-model", "helpers-late-model-v1"] {
        let capabilities: Vec<&str> = ["helpers", "submit-model", "helpers-late-model-v1"]
            .into_iter()
            .filter(|capability| *capability != missing)
            .collect();
        let ready = ready_with(&capabilities);
        assert!(!ready.supports_late_helpers(), "missing {missing}");
        assert!(
            !backend::helpers_requested(
                &ready,
                &helper_session(None, root.clone(), ExecutionMode::Local, false),
            ),
            "missing {missing} must not request late Helpers"
        );
    }
    // An older child keeps the create-time selected-model path only.
    let old = ready_with(&["helpers"]);
    assert!(!old.supports_late_helpers());
    assert!(backend::helpers_requested(
        &old,
        &helper_session(Some("model-a"), root.clone(), ExecutionMode::Local, false),
    ));
    assert!(!backend::helpers_requested(
        &old,
        &helper_session(None, root, ExecutionMode::Local, false),
    ));
}

#[test]
fn stdio_session_create_encodes_the_helpers_field() {
    let frame = nxa_wire::Frame::Request {
        id: "id-helpers".to_owned(),
        op: nxa_wire::Op::SessionCreate {
            model: Some("model-a".to_owned()),
            project_root: None,
            helpers: true,
        },
    };
    assert_eq!(nxa_wire::encode(&frame)["helpers"], true);
    let frame = nxa_wire::Frame::Request {
        id: "id-no-helpers".to_owned(),
        op: nxa_wire::Op::SessionCreate {
            model: Some("model-a".to_owned()),
            project_root: None,
            helpers: false,
        },
    };
    assert!(
        nxa_wire::encode(&frame).get("helpers").is_none(),
        "the default false value stays implicit"
    );
}

#[test]
fn stdio_helpers_notice_matches_the_child_reply() {
    let capable = ready_with(&["helpers"]);
    let late = ready_with(&["helpers", "submit-model", "helpers-late-model-v1"]);
    let old = ready_with(&["submit-model"]);
    let enabled = serde_json::json!({"helpers": true});
    let disabled = serde_json::json!({"helpers": false});
    let missing = serde_json::json!({});
    assert_eq!(backend::helpers_notice(&capable, Some(&enabled)), None);
    assert_eq!(backend::helpers_notice(&late, Some(&enabled)), None);
    assert_eq!(
        backend::helpers_notice(&capable, Some(&disabled)).as_deref(),
        Some("Helpers are unavailable in stdio mode")
    );
    assert_eq!(
        backend::helpers_notice(&late, Some(&disabled)).as_deref(),
        Some("Helpers are unavailable in stdio mode")
    );
    assert_eq!(
        backend::helpers_notice(&capable, None).as_deref(),
        Some("Helpers are unavailable in stdio mode")
    );
    assert_eq!(
        backend::helpers_notice(&late, Some(&missing)).as_deref(),
        Some("Helpers are unavailable in stdio mode")
    );
    assert_eq!(
        backend::helpers_notice(&old, Some(&enabled)).as_deref(),
        Some("Helpers are unavailable in stdio mode")
    );
}
