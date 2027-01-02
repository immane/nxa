use super::*;

#[test]
fn help_flag_has_a_successful_help_action() {
    for args in [&["--help"][..], &["-h"][..]] {
        assert!(matches!(
            parse_startup_args(&argv(args)),
            StartupAction::Help
        ));
    }
    usage(&["--unknown"]);
}
#[test]
fn no_arguments_yield_no_explicit_jail() {
    assert_eq!(tools_root(&[]), None);
}
#[test]
fn tools_root_defaults_to_the_working_directory() {
    let explicit = std::path::PathBuf::from("/srv/root");
    assert_eq!(
        resolve_tools_root(Some(explicit.clone())),
        Some(explicit),
        "an explicit flag always wins"
    );
    assert_eq!(
        resolve_tools_root(None),
        std::env::current_dir().ok(),
        "absent, the jail is the working directory"
    );
}
#[test]
fn removed_demo_flag_is_rejected() {
    usage(&["--demo"]);
}
#[test]
fn tools_root_names_the_jail_explicitly() {
    assert_eq!(
        tools_root(&["--tools-root", "/srv/root"]),
        Some(std::path::PathBuf::from("/srv/root"))
    );
}
#[test]
fn unknown_or_incomplete_flags_are_usage_never_silent_defaults() {
    assert!(matches!(
        parse_startup_args(&argv(&["--help"])),
        StartupAction::Help
    ));
    assert!(matches!(
        parse_startup_args(&argv(&["-h"])),
        StartupAction::Help
    ));
    usage(&["--tools-root"]);
    usage(&["--tools-root", ""]);
    usage(&["--tools"]);
    usage(&["--bogus"]);
    usage(&["typed-text-is-not-a-flag"]);
}
#[test]
fn inherited_task_thinking_reaches_live_resolution_without_changing_default_behavior() {
    let mut selected = selection_with(Some("m0"));
    assert!(matches!(
        resolve_live_adapter(&selected, |_, _| Ok("fixture".to_owned())),
        LiveResolve::Live(_)
    ));
    selected
        .config
        .set_task_reasoning_effort(Some(nxa_core::ReasoningEffort::Disabled));
    // This endpoint is deliberately not Ollama. Reject before any connection
    // instead of silently ignoring the inherited task-generation override.
    assert!(matches!(
        resolve_live_adapter(&selected, |_, _| Ok("fixture".to_owned())),
        LiveResolve::Failed(
            ErrorCategory::InvalidInput,
            "global thinking override requires a direct Ollama or official DeepSeek Chat Completions endpoint; change global thinking to Default"
        )
    ));
    let mut latest = selected.clone();
    latest.config.set_task_reasoning_effort(None);
    latest.pending_run = Some(Box::new(selected));
    let binding = Arc::new(Mutex::new(latest));
    let run = RunId::new("thinking-snapshot").unwrap();
    let snapshot = take_selection_for_run(&binding, &run);
    assert_eq!(
        snapshot.config.task_reasoning_effort(),
        Some(nxa_core::ReasoningEffort::Disabled)
    );
    assert!(matches!(
        resolve_live_adapter(&snapshot, |_, _| Ok("fixture".to_owned())),
        LiveResolve::Failed(
            ErrorCategory::InvalidInput,
            "global thinking override requires a direct Ollama or official DeepSeek Chat Completions endpoint; change global thinking to Default"
        )
    ));
    assert_eq!(binding.lock().unwrap().config.task_reasoning_effort(), None);
}
#[test]
fn unknown_model_is_an_explicit_failure_not_a_fake() {
    let selection = selection_with(Some("ghost"));
    assert!(
        matches!(
            resolve_live_adapter(&selection, |_, _| Ok("secret".to_owned())),
            LiveResolve::Failed(ErrorCategory::InvalidInput, _)
        ),
        "a dangling selection must fail loudly instead of serving the demo"
    );
}
#[test]
fn wiring_notice_defers_provider_validation_and_reports_real_writes() {
    let notice = wiring_notice(
        &selection_with(Some("ghost")),
        Some(std::path::Path::new("/project")),
        ExecutionMode::Local,
    );
    assert!(notice.contains("selected model (ghost); provider validated on submission"));
    assert!(!notice.contains("demo script"));
    assert!(notice.contains("real file tools + exec at /project"));
    assert!(notice.contains("approval and sandbox policy depends on permission mode"));
    assert!(!notice.contains("writes/exec require approval"));
}
#[test]
fn execution_report_display_is_mode_accurate_and_never_infers_unknown() {
    let root = std::path::Path::new("/project");
    let strict = execution_report_policy_text(Some(ExecutionReport::Strict), Some(root));
    assert!(strict.contains("permission_mode=strict"));
    assert!(strict.contains("writes/exec require approval"));
    assert!(strict.contains("sandbox required"));
    assert!(!strict.contains("automatic project/temp"));

    let development = execution_report_policy_text(Some(ExecutionReport::Development), Some(root));
    assert!(development.contains("permission_mode=development"));
    assert!(development.contains("automatic project/temp"));
    assert!(development.contains("sandboxed exec"));
    assert!(development.contains("external paths require approval"));
    assert!(!development.contains("writes/exec require approval"));

    let unrestricted =
        execution_report_policy_text(Some(ExecutionReport::Unrestricted), Some(root));
    assert!(unrestricted.contains("permission_mode=unrestricted"));
    assert!(unrestricted.contains("native file access and commands"));
    assert!(unrestricted.contains("without sandbox or approvals"));
    assert!(!unrestricted.contains("sandboxed exec"));
    assert!(!unrestricted.contains("require approval"));

    let container = execution_report_policy_text(Some(ExecutionReport::Container), Some(root));
    assert!(container.contains("UNVALIDATED container tools"));
    assert!(container.contains("isolation is not established"));
    assert_eq!(
        execution_report_policy_text(Some(ExecutionReport::None), Some(root)),
        "workspace tools disabled"
    );
    let unknown = execution_report_policy_text(None, Some(root));
    assert_eq!(unknown, "execution report unavailable (unknown)");
    assert!(!unknown.contains("real file tools"));
    assert!(!unknown.contains("container tools"));
}
#[test]
fn paired_display_uses_reported_execution_and_marks_unknown_without_inference() {
    let defaults = || {
        nxa_config::load_settings(nxa_config::SettingsProfile::Tui, None, &[])
            .expect("default settings load")
    };
    let config = report_config(defaults(), ExecutionMode::Local, Some("/project"), false);
    let mut front = Frontend::with_config(
        SessionId::new("sess-display").expect("valid session"),
        config.clone(),
    );
    // Production keeps the presentation model and shared selection in
    // sync; attach_live mirrors the presentation model into the binding.
    front.active_model = Some("ghost".to_owned());
    front.execution_report = Some(ExecutionReport::Unrestricted);
    let selection = RunSelection::from_handle(Arc::new(Mutex::new(selection_with(Some("ghost")))));
    front.attach_live(
        selection,
        Some(std::path::Path::new("/project")),
        ExecutionMode::Local,
    );
    let text = front.state.transcript().join("\n");
    assert!(text.contains("selected model (ghost)"));
    assert!(text.contains("permission_mode=unrestricted"));
    assert!(text.contains("without sandbox or approvals"));
    assert!(!text.contains("permission_mode=development"));

    let mut unknown = Frontend::with_config(
        SessionId::new("sess-unknown").expect("valid session"),
        config,
    );
    unknown.active_model = Some("ghost".to_owned());
    unknown.execution_report = None;
    let selection = RunSelection::from_handle(Arc::new(Mutex::new(selection_with(Some("ghost")))));
    unknown.attach_live(
        selection,
        Some(std::path::Path::new("/project")),
        ExecutionMode::Local,
    );
    let text = unknown.state.transcript().join("\n");
    assert!(text.contains("execution report unavailable (unknown)"));
    assert!(!text.contains("real file tools + exec"));
    assert!(!text.contains("container tools"));
    assert!(!text.contains("tool network"));
}
#[test]
fn live_wrapper_allows_concurrent_model_requests_for_one_run() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("mock binds");
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    fn read_request(stream: &mut std::net::TcpStream) {
        stream
            .set_nonblocking(false)
            .expect("accepted stream blocks for reads");
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut head = Vec::new();
        let mut byte = [0];
        while !head.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte).unwrap();
            head.push(byte[0]);
        }
        let head = String::from_utf8(head).unwrap();
        let length: usize = head
            .lines()
            .find_map(|line| line.strip_prefix("content-length: "))
            .unwrap()
            .parse()
            .unwrap();
        stream.read_exact(&mut vec![0; length]).unwrap();
    }
    let server = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut streams = Vec::new();
        while streams.len() < 2 {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    read_request(&mut stream);
                    streams.push(stream);
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(
                        Instant::now() < deadline,
                        "second provider call was serialized behind the first"
                    );
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("mock accept failed: {error}"),
            }
        }
        for stream in &mut streams {
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\ndata: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
                )
                .unwrap();
            stream.flush().unwrap();
        }
    });
    let request = ModelRequest::new(
        RunId::new("run-concurrent").unwrap(),
        nxa_core::TurnId::new("turn-concurrent").unwrap(),
        "test-profile",
        Vec::new(),
        None,
        4096,
    )
    .unwrap();
    let wrapper = Arc::new(PerRunProvider::new());
    {
        let mut current = wrapper.current.lock().unwrap();
        current.run = Some(request.run().clone());
        current.provider = ActiveProvider::Live(Box::new(
            OpenAiProvider::new(
                &endpoint,
                nxa_config::CredentialRef::env_var("PATH").unwrap(),
                "test-model",
            )
            .unwrap(),
        ));
    }
    let first = {
        let wrapper = Arc::clone(&wrapper);
        let request = request.clone();
        std::thread::spawn(move || {
            wrapper.stream(
                &request,
                &ProviderContext::new(Duration::from_secs(10), false, None),
            )
        })
    };
    let second = {
        let wrapper = Arc::clone(&wrapper);
        std::thread::spawn(move || {
            wrapper.stream_summary(
                &request,
                &ProviderContext::new(Duration::from_secs(10), false, None),
            )
        })
    };
    let first = first.join().expect("first request joined");
    let second = second.join().expect("second request joined");
    assert!(matches!(first.last(), Some(ProviderEvent::TurnFinished(_))));
    assert!(matches!(
        second.last(),
        Some(ProviderEvent::TurnFinished(_))
    ));
    server.join().expect("mock finishes after both requests");
}
#[test]
fn missing_credential_is_an_explicit_retryable_failure() {
    let selection = selection_with(Some("m0"));
    assert!(
        matches!(
            resolve_live_adapter(&selection, |_, credential| {
                nxa_config::resolve_with(credential, |_| None)
            }),
            LiveResolve::Failed(ErrorCategory::Authentication, _)
        ),
        "without a credential the run fails; it must not silently fake"
    );
    assert!(
        matches!(
            resolve_live_adapter(&selection, |_, credential| {
                nxa_config::resolve_with(credential, |_| Some(String::new()))
            }),
            LiveResolve::Failed(ErrorCategory::Authentication, _)
        ),
        "an empty credential value counts as missing"
    );
}
#[test]
fn present_credential_resolves_the_live_adapter_without_network() {
    let selection = selection_with(Some("m0"));
    match resolve_live_adapter(&selection, |_, _| Ok("secret".to_owned())) {
        LiveResolve::Live(adapter) => {
            assert_eq!(adapter.model(), "demo-model");
            assert!(
                adapter.uses_tls(),
                "the https test endpoint resolves to the TLS bridge"
            );
        }
        LiveResolve::Demo => panic!("a complete selection must not serve the demo"),
        LiveResolve::Failed(_, message) => {
            panic!("a complete selection must resolve: {message}")
        }
    }
}
#[test]
fn unparsable_endpoint_is_an_explicit_failure() {
    // An empty host passes the document shape check but cannot become
    // an adapter: resolution must fail instead of serving the demo.
    let mut config = UserConfig::default_config();
    let profile = nxa_config::ProviderProfile::new(
        "empty-host",
        "Empty host",
        nxa_config::AdapterKind::Direct,
        Some("https://:8080".to_owned()),
        nxa_config::CredentialRef::env_var("NXA_TUI_TEST_KEY")
            .expect("credential reference is valid"),
        "demo-model",
    )
    .expect("the document shape accepts an empty host");
    config.add_provider(profile).expect("provider admits");
    let entry = nxa_config::ModelEntry::new("m0", "empty-host", "demo-model")
        .expect("test model entry is valid");
    config.add_model(entry).expect("model admits");
    let selection = LiveSelection {
        config,
        config_path: None,
        provider_settings: Default::default(),
        active_model: Some("m0".to_owned()),
        demo: true,
        pending_run: None,
        pending_run_id: None,
    };
    assert!(
        matches!(
            resolve_live_adapter(&selection, |_, _| Ok("secret".to_owned())),
            LiveResolve::Failed(ErrorCategory::InvalidInput, _)
        ),
        "an endpoint the adapter rejects fails instead of faking"
    );
}
#[test]
fn live_roots_must_exist_as_directories() {
    let missing = std::path::PathBuf::from("/nonexistent-nxa-tui-jail");
    let session = SessionConfig {
        diagnostics: None,
        user_config: shared_user_config(UserConfig::default_config(), None),
        settings: nxa_config::load_settings(nxa_config::SettingsProfile::Tui, None, &[]).unwrap(),
        active_model: None,
        tools_root: Some(missing),
        demo: false,
        strict_tools: true,
        execution: ExecutionMode::Local,
        gateway_image: None,
        workload_image: None,
    };
    assert!(
        build_live_runtime(&session).is_err(),
        "a missing jail is a startup error, never silent scripted reads"
    );
    let file = std::path::PathBuf::from("/dev/null");
    let session = SessionConfig {
        tools_root: Some(file),
        ..session
    };
    assert!(
        build_live_runtime(&session).is_err(),
        "a non-directory jail is a startup error"
    );
}
#[test]
fn demo_wiring_builds_without_a_jail() {
    let session = SessionConfig {
        diagnostics: None,
        user_config: shared_user_config(UserConfig::default_config(), None),
        settings: nxa_config::load_settings(nxa_config::SettingsProfile::Tui, None, &[]).unwrap(),
        active_model: None,
        tools_root: None,
        demo: false,
        strict_tools: true,
        execution: ExecutionMode::Local,
        gateway_image: None,
        workload_image: None,
    };
    let (_runtime, _streams, live) = build_live_runtime(&session).expect("demo wiring builds");
    drop(live);
}
#[test]
fn permission_mode_flags_are_single_and_resolve_explicit_only() {
    let explicit = match parse_startup_args(&argv(&["--permission-mode", "unrestricted"])) {
        StartupAction::Run(args) => args,
        StartupAction::Help | StartupAction::Usage => panic!("valid mode parses"),
    };
    assert_eq!(explicit.permission_mode, Some(PermissionMode::Unrestricted));
    for invalid in [
        vec!["--permission-mode"],
        vec!["--permission-mode", "normal"],
        vec!["--permission-mode", "strict", "--permission-mode", "strict"],
    ] {
        assert!(
            matches!(parse_startup_args(&argv(&invalid)), StartupAction::Usage),
            "{invalid:?} must be usage"
        );
    }

    let mut settings =
        nxa_config::load_settings(nxa_config::SettingsProfile::Tui, None, &[]).unwrap();
    let args = match parse_startup_args(&argv(&["--permission-mode", "unrestricted"])) {
        StartupAction::Run(args) => args,
        _ => panic!("explicit mode parses"),
    };
    let resolved = resolve_tui_permission_mode(&mut settings, &args, true);
    if cfg!(any(target_os = "macos", target_os = "linux")) {
        assert_eq!(resolved.unwrap(), PermissionMode::Unrestricted);
        assert_eq!(
            settings.permission_mode(),
            Some(PermissionMode::Unrestricted)
        );
    } else {
        assert!(
            resolved.is_err(),
            "unsupported platform must reject Unrestricted"
        );
        assert_eq!(settings.permission_mode(), None);
    }

    let mut legacy =
        nxa_config::load_settings(nxa_config::SettingsProfile::Tui, None, &[]).unwrap();
    let strict = match parse_startup_args(&argv(&["--strict-tools"])) {
        StartupAction::Run(args) => args,
        _ => panic!("legacy strict parses"),
    };
    assert_eq!(
        resolve_tui_permission_mode(&mut legacy, &strict, true).unwrap(),
        PermissionMode::Strict
    );
    assert_eq!(
        legacy.permission_mode(),
        None,
        "legacy strict is not converted into an explicit mode"
    );

    let mut no_network =
        nxa_config::load_settings(nxa_config::SettingsProfile::Tui, None, &[]).unwrap();
    no_network.override_tool_network(Some(false));
    let error = resolve_tui_permission_mode(&mut no_network, &args, true)
        .expect_err("offline Unrestricted must fail");
    if cfg!(any(target_os = "macos", target_os = "linux")) {
        assert!(error.to_string().contains("network"), "{error}");
    }
}
