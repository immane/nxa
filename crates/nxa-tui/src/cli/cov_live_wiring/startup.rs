use super::*;

#[test]
fn startup_tool_network_is_explicit_and_rejects_invalid_or_duplicate_flags() {
    for (flags, expected) in [
        (vec![], None),
        (vec!["--network", "enabled"], Some(true)),
        (vec!["--network", "disabled", "--strict-tools"], Some(false)),
    ] {
        let StartupAction::Run(args) = parse_startup_args(&argv(&flags)) else {
            panic!("valid network flag");
        };
        assert_eq!(args.network_access, expected);
    }
    for flags in [
        vec!["--network"],
        vec!["--network", "true"],
        vec!["--network", "disabled", "--network", "enabled"],
    ] {
        assert!(matches!(
            parse_startup_args(&argv(&flags)),
            StartupAction::Usage
        ));
    }
}
#[test]
fn run_alias_selects_container_and_mode_flags_remain_single_use() {
    let parsed = match parse_startup_args(&argv(&["--run", "container"])) {
        StartupAction::Run(parsed) => parsed,
        StartupAction::Help | StartupAction::Usage => panic!("alias should parse"),
    };
    assert_eq!(parsed.execution, ExecutionMode::Container);
    usage(&["--run", "container", "--execution", "container"]);
    usage(&["--execution", "local", "--run", "container"]);
    usage(&["--run", "container", "--run", "local"]);
}
#[test]
fn local_startup_ignores_saved_images_but_rejects_explicit_image_flags() {
    let mut config = UserConfig::default_config();
    config
        .set_container_images(Some("gateway:saved".into()), Some("workload:saved".into()))
        .expect("valid saved images");
    let args = match parse_startup_args(&argv(&[])) {
        StartupAction::Run(args) => args,
        StartupAction::Help | StartupAction::Usage => panic!("default startup parses"),
    };
    let (gateway, workload) = merge_startup_images(&args, &config);
    assert_eq!((gateway, workload), (None, None));
    let mut args = args;
    args.gateway_image = Some("gateway:explicit".into());
    assert!(validate_execution_args(&args, true, cfg!(feature = "container")).is_err());
}
#[test]
fn container_startup_merges_cli_and_saved_images() {
    let mut config = UserConfig::default_config();
    config
        .set_container_images(Some("gateway:saved".into()), Some("workload:saved".into()))
        .expect("valid saved images");
    let mut args = match parse_startup_args(&argv(&["--execution", "container"])) {
        StartupAction::Run(args) => args,
        StartupAction::Help | StartupAction::Usage => {
            panic!("container startup parses")
        }
    };
    args.gateway_image = Some("gateway:cli".into());
    assert_eq!(
        merge_startup_images(&args, &config),
        (Some("gateway:cli".into()), Some("workload:saved".into()))
    );
}
#[test]
fn container_wiring_notice_does_not_claim_isolation() {
    let notice = wiring_notice(
        &selection_with(None),
        Some(std::path::Path::new("/project")),
        ExecutionMode::Container,
    );
    assert!(notice.contains("UNVALIDATED container tools"));
    assert!(notice.contains("isolation is not established"));
    assert!(!notice.contains("real file tools + exec"));
}
#[test]
fn effective_config_includes_resolved_execution_after_launch_validation() {
    let defaults = || {
        nxa_config::load_settings(nxa_config::SettingsProfile::Tui, None, &[])
            .expect("default settings load")
    };
    let doc = |config: &SessionConfig| -> serde_json::Value {
        serde_json::from_str(&effective_config_json(config)).expect("effective JSON")
    };
    assert_eq!(
        doc(&report_config(
            defaults(),
            ExecutionMode::Local,
            Some("/project"),
            false
        ))["execution"],
        serde_json::json!({"backend": "local", "permission_mode": "development"})
    );
    assert_eq!(
        doc(&report_config(
            defaults(),
            ExecutionMode::Local,
            Some("/project"),
            true
        ))["execution"],
        serde_json::json!({"backend": "local", "permission_mode": "strict"})
    );
    assert_eq!(
        doc(&report_config(
            defaults(),
            ExecutionMode::Container,
            Some("/project"),
            false
        ))["execution"],
        serde_json::json!({"backend": "container", "permission_mode": null})
    );
    assert_eq!(
        doc(&report_config(
            defaults(),
            ExecutionMode::Local,
            None,
            false
        ))["execution"],
        serde_json::json!({"backend": "none", "permission_mode": null})
    );

    let directory = test_directory("effective-permission-mode");
    let base = directory.join("base.json");
    std::fs::write(
        &base,
        r#"{"revision":1,"profiles":{"tui":{"tools":{"permission_mode":"unrestricted"}}}}"#,
    )
    .expect("settings fixture writes");
    let explicit = nxa_config::load_settings(nxa_config::SettingsProfile::Tui, Some(&base), &[])
        .expect("explicit settings load");
    let explicit_doc = doc(&report_config(
        explicit,
        ExecutionMode::Local,
        Some("/project"),
        false,
    ));
    assert_eq!(
        explicit_doc["execution"],
        serde_json::json!({"backend": "local", "permission_mode": "unrestricted"})
    );
    assert_eq!(explicit_doc["tools"]["permission_mode"], "unrestricted");
    std::fs::remove_dir_all(directory).expect("temporary directory removed");
}
#[test]
fn stored_credential_beside_a_non_default_config_path_resolves_the_main_adapter() {
    let directory = test_directory("stored-credential");
    let config_path = directory.join("provider.json");
    std::fs::write(
        directory.join("credentials.json"),
        r#"{"demo-provider":"from-file"}"#,
    )
    .expect("credentials file written");
    let mut config = UserConfig::default_config();
    let profile = nxa_config::ProviderProfile::new(
        "demo-provider",
        "Demo provider",
        nxa_config::AdapterKind::Direct,
        Some("https://example.invalid".to_owned()),
        nxa_config::CredentialRef::stored("demo-provider").expect("credential reference"),
        "demo-model",
    )
    .expect("test provider profile is valid");
    config.add_provider(profile).expect("provider admits");
    config
        .add_model(
            nxa_config::ModelEntry::new("m0", "demo-provider", "demo-model")
                .expect("test model entry is valid"),
        )
        .expect("model admits");
    let selection = LiveSelection {
        config,
        config_path: Some(config_path),
        provider_settings: Default::default(),
        active_model: Some("m0".to_owned()),
        demo: false,
        pending_run: None,
        pending_run_id: None,
    };
    match resolve_live_adapter_with_config(&selection) {
        LiveResolve::Live(adapter) => assert_eq!(adapter.model(), "demo-model"),
        LiveResolve::Demo => panic!("a configured selection is not the demo"),
        LiveResolve::Failed(_, message) => {
            panic!("the stored credential beside the document must resolve: {message}")
        }
    }
    std::fs::remove_dir_all(directory).expect("temporary directory removed");
}
#[tokio::test]
async fn configured_tool_bounds_execute_in_strict_and_development_runtimes() {
    use std::io::{Read, Write};

    for strict_tools in [true, false] {
        let root = std::env::temp_dir().join(format!(
            "nxa-tui-tool-settings-{}-{strict_tools}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a"), "prefix needle\n").unwrap();
        std::fs::write(root.join("b"), "prefix needle\n").unwrap();
        let settings_path = root.join("settings.json");
        std::fs::write(&settings_path, r#"{"revision":1,"defaults":{"runtime":{"run_timeout_seconds":5,"tool_timeout_seconds":3},"provider":{"connect_timeout_seconds":1,"fallback_call_timeout_seconds":5,"retry_backoff_seconds":[1]},"tools":{"list_entry_limit":1,"search_file_bytes":4}}}"#).unwrap();
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
        let mock = std::thread::spawn(move || {
            for turn in 0..2 {
                let deadline = Instant::now() + Duration::from_secs(15);
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(error)
                            if error.kind() == io::ErrorKind::WouldBlock
                                && Instant::now() < deadline =>
                        {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(error) => panic!("mock accept failed: {error}"),
                    }
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(10)))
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
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .map(|value| value.trim().parse().unwrap())
                    })
                    .unwrap_or(0);
                stream.read_exact(&mut vec![0; length]).unwrap();
                let body = if turn == 0 {
                    r#"{"choices":[{"message":{"role":"assistant","tool_calls":[{"id":"list","type":"function","function":{"name":"host_list","arguments":"{\"path\":\".\"}"}},{"id":"search","type":"function","function":{"name":"host_search","arguments":"{\"path\":\".\",\"query\":\"needle\"}"}}]},"finish_reason":"tool_calls"}]}"#
                } else {
                    r#"{"choices":[{"message":{"role":"assistant","content":"done"},"finish_reason":"stop"}]}"#
                };
                write!(stream, "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        let mut user_config = UserConfig::default_config();
        user_config
            .add_provider(
                nxa_config::ProviderProfile::new_with_protocol(
                    "mock",
                    "Mock",
                    nxa_config::AdapterKind::Direct,
                    nxa_config::ProtocolKind::ChatCompletions,
                    Some(endpoint),
                    nxa_config::CredentialRef::env_var("PATH").unwrap(),
                    "mock-model",
                )
                .unwrap(),
            )
            .unwrap();
        user_config
            .add_model(nxa_config::ModelEntry::new("mock", "mock", "mock-model").unwrap())
            .unwrap();
        let config = SessionConfig {
            diagnostics: None,
            user_config: shared_user_config(user_config, None),
            settings: nxa_config::load_settings(
                nxa_config::SettingsProfile::Tui,
                Some(&settings_path),
                &[],
            )
            .unwrap(),
            active_model: Some("mock".to_owned()),
            tools_root: Some(root.clone()),
            demo: false,
            strict_tools,
            execution: ExecutionMode::Local,
            gateway_image: None,
            workload_image: None,
        };
        let (runtime, mut streams, _live) = build_live_runtime(&config).unwrap();
        let runtime = BackendSession::from_runtime(runtime);
        let reply = runtime
            .handle(
                submit_command(
                    RequestId::new("req-tool-settings").unwrap(),
                    SessionId::new("sess-tool-settings").unwrap(),
                    "inspect files",
                    DEMO_PROFILE,
                    false,
                )
                .unwrap(),
            )
            .await;
        assert_eq!(reply.reply(), CommandReply::Accepted);
        let mut outcomes = Vec::new();
        let mut finished = false;
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let event = tokio::select! {
                    Some(event) = streams.data.recv() => event,
                    Some(event) = streams.control.recv() => event,
                };
                match event.payload() {
                    EventPayload::ToolFinished(info) => outcomes.push(info.outcome.clone()),
                    EventPayload::RunFinished(_) => finished = true,
                    _ => {}
                }
                if finished && outcomes.len() == 2 {
                    break;
                }
            }
        })
        .await
        .unwrap();
        mock.join().unwrap();
        assert_eq!(outcomes.len(), 2);
        assert!(
            outcomes
                .iter()
                .all(|outcome| { outcome.status() == nxa_core::ExecutionStatus::Succeeded })
        );
        assert!(outcomes.iter().all(|outcome| outcome.is_truncated()));
        assert!(outcomes.iter().any(|outcome| outcome.content().is_empty()));
        assert!(
            outcomes
                .iter()
                .any(|outcome| outcome.content().lines().count() == 1)
        );
        drop(runtime);
        std::fs::remove_dir_all(root).unwrap();
    }
}
#[test]
fn startup_defaults_to_development_and_accepts_strict_tools() {
    let args = vec!["nxa-tui".to_owned()];
    assert!(matches!(
        parse_startup_args(&args),
        StartupAction::Run(StartupArgs {
            strict_tools: false,
            ..
        })
    ));
    let args = vec!["nxa-tui".to_owned(), "--strict-tools".to_owned()];
    assert!(matches!(
        parse_startup_args(&args),
        StartupAction::Run(StartupArgs {
            strict_tools: true,
            ..
        })
    ));
}
#[test]
fn launch_defaults_apply_but_explicit_cli_values_win() {
    let launch = nxa_config::LaunchSettings {
        execution: Some(nxa_config::ExecutionMode::Container),
        strict_tools: Some(true),
        tools_root: Some("configured-workspace".into()),
        ..Default::default()
    };
    let mut configured = match parse_startup_args(&["nxa-tui".into()]) {
        StartupAction::Run(args) => args,
        _ => panic!("default arguments parse"),
    };
    apply_tui_launch_defaults(&mut configured, &launch);
    assert_eq!(configured.execution, ExecutionMode::Container);
    assert!(!configured.execution_set);
    assert!(configured.strict_tools);
    assert_eq!(
        configured.tools_root.as_deref(),
        Some(std::path::Path::new("configured-workspace"))
    );

    let mut explicit = match parse_startup_args(&[
        "nxa-tui".into(),
        "--execution".into(),
        "local".into(),
        "--tools-root".into(),
        "cli-workspace".into(),
    ]) {
        StartupAction::Run(args) => args,
        _ => panic!("explicit arguments parse"),
    };
    apply_tui_launch_defaults(&mut explicit, &launch);
    assert_eq!(explicit.execution, ExecutionMode::Local);
    assert!(explicit.execution_set);
    assert_eq!(
        explicit.tools_root.as_deref(),
        Some(std::path::Path::new("cli-workspace"))
    );
    assert!(explicit.strict_tools, "configuration may tighten tool mode");
}
#[test]
fn configured_permission_modes_reject_conflicts_before_startup_and_printing() {
    let directory = test_directory("permission-modes");
    let base = directory.join("base.json");
    std::fs::write(
        &base,
        r#"{"revision":1,"profiles":{"tui":{"tools":{"permission_mode":"development"}}}}"#,
    )
    .unwrap();
    let mut conflict =
        nxa_config::load_settings(nxa_config::SettingsProfile::Tui, Some(&base), &[]).unwrap();
    let strict = match parse_startup_args(&argv(&["--strict-tools"])) {
        StartupAction::Run(args) => args,
        _ => panic!("strict flag parses"),
    };
    assert!(resolve_tui_permission_mode(&mut conflict, &strict, true).is_err());

    let mut agreed =
        nxa_config::load_settings(nxa_config::SettingsProfile::Tui, Some(&base), &[]).unwrap();
    let explicit = match parse_startup_args(&argv(&["--permission-mode", "development"])) {
        StartupAction::Run(args) => args,
        _ => panic!("explicit mode parses"),
    };
    let resolved = resolve_tui_permission_mode(&mut agreed, &explicit, true);
    if cfg!(any(target_os = "macos", target_os = "linux")) {
        assert_eq!(resolved.unwrap(), PermissionMode::Development);
        assert_eq!(agreed.permission_mode(), Some(PermissionMode::Development));
    } else {
        assert!(
            resolved.is_err(),
            "unsupported platform must reject Development"
        );
        assert_eq!(agreed.permission_mode(), Some(PermissionMode::Development));
    }

    let mut container =
        nxa_config::load_settings(nxa_config::SettingsProfile::Tui, None, &[]).unwrap();
    let explicit_container = match parse_startup_args(&argv(&[
        "--permission-mode",
        "development",
        "--execution",
        "container",
    ])) {
        StartupAction::Run(args) => args,
        _ => panic!("container mode parses"),
    };
    assert!(resolve_tui_permission_mode(&mut container, &explicit_container, false).is_err());
    std::fs::remove_dir_all(directory).unwrap();
}
#[test]
fn launcher_mixed_legacy_strict_resolves_without_user_settings_and_forwards_strict() {
    let directory = test_directory("mixed-legacy-strict");
    let user_config_path = directory.join("config.json");
    let base = directory.join("base.json");
    let overlay = directory.join("overlay.json");
    let workspace = directory.join("workspace");
    std::fs::create_dir_all(&workspace).expect("workspace directory");
    std::fs::write(
        &user_config_path,
        nxa_config::UserConfig::default_config().to_json(),
    )
    .expect("explicit user config fixture");
    std::fs::write(
        &base,
        r#"{"revision":1,"defaults":{"launch":{"strict_tools":true}}}"#,
    )
    .expect("strict base fixture");
    std::fs::write(
        &overlay,
        r#"{"revision":1,"profiles":{"tui":{"launch":{"strict_tools":false}}}}"#,
    )
    .expect("active overlay fixture");
    let user_config = user_config_path.to_str().expect("UTF-8 path").to_owned();
    let base = base.to_str().expect("UTF-8 path").to_owned();
    let overlay = overlay.to_str().expect("UTF-8 path").to_owned();
    let workspace = workspace.to_str().expect("UTF-8 path").to_owned();
    let prepare = |extra: &[&str]| {
        let mut flags = vec![
            "--backend",
            "stdio",
            "--base-config",
            base.as_str(),
            "--config-overlay",
            overlay.as_str(),
            "--tools-root",
            workspace.as_str(),
        ];
        flags.extend_from_slice(extra);
        let StartupAction::Run(mut args) = parse_startup_args(&argv(&flags)) else {
            panic!("launcher flags parse: {flags:?}");
        };
        let loaded = load_tui_configuration(
            Some(user_config.clone()),
            args.network_access,
            args.base_config.clone(),
            args.config_overlays.clone(),
        )
        .expect("launcher settings load with explicit fixture files");
        let mut session = session_config_from_loaded(&loaded);
        apply_tui_launch_defaults(&mut args, session.settings.launch());
        session.tools_root = resolve_tools_root(args.tools_root.clone());
        (loaded, args, session)
    };
    let child_args = |args: &StartupArgs, session: &SessionConfig| {
        let launch = StdioLaunch {
            child: PathBuf::from("/install/nxa-headless"),
            entry: EntryPoint::Standalone,
            config: Some(PathBuf::from(user_config.as_str())),
            base_config: args.base_config.clone(),
            config_overlays: args.config_overlays.clone(),
            history: None,
            diagnostics: None,
            history_default: true,
            diagnostics_default: true,
            tools_root: session.tools_root.clone(),
            strict_tools: args.strict_tools,
            permission_mode: session.settings.permission_mode(),
            execution: session.execution,
            execution_set: args.execution_set,
            gateway_image: session.gateway_image.clone(),
            workload_image: session.workload_image.clone(),
            network: args.network_access,
        };
        stdio_child_args(&launch)
            .into_iter()
            .map(|arg| arg.into_string().expect("UTF-8 child arg"))
            .collect::<Vec<_>>()
    };

    let (loaded, args, mut session) = prepare(&[]);
    assert!(loaded.settings().legacy_strict_tools_required());
    assert_eq!(loaded.settings().launch().strict_tools, Some(false));
    assert!(!args.strict_tools);
    let resolved = resolve_tui_permission_mode(&mut session.settings, &args, true)
        .expect("legacy mixed strict resolves");
    assert_eq!(resolved, PermissionMode::Development);
    assert_eq!(
        session.settings.permission_mode(),
        None,
        "legacy-only layers must not synthesize an explicit mode"
    );
    session.strict_tools = resolved == PermissionMode::Strict;
    let forwarded = child_args(&args, &session);
    assert!(!forwarded.iter().any(|arg| arg == "--strict-tools"));
    assert!(!forwarded.iter().any(|arg| arg == "--permission-mode"));

    for mode in ["development", "unrestricted"] {
        let (_, args, mut session) = prepare(&["--permission-mode", mode]);
        let error = resolve_tui_permission_mode(&mut session.settings, &args, true)
            .expect_err("strict legacy layer must reject explicit non-strict modes");
        assert_eq!(
            error.to_string(),
            "permission mode conflicts with strict tools",
            "{mode}"
        );
    }

    let (_, args, mut session) = prepare(&["--strict-tools", "--network", "disabled"]);
    let resolved = resolve_tui_permission_mode(&mut session.settings, &args, true)
        .expect("legacy strict with disabled network remains valid");
    assert_eq!(resolved, PermissionMode::Strict);
    assert_eq!(session.settings.permission_mode(), None);
    session.strict_tools = true;
    let forwarded = child_args(&args, &session);
    assert!(forwarded.iter().any(|arg| arg == "--strict-tools"));
    assert!(!forwarded.iter().any(|arg| arg == "--permission-mode"));

    let (_, args, mut session) = prepare(&["--permission-mode", "strict"]);
    let resolved = resolve_tui_permission_mode(&mut session.settings, &args, true)
        .expect("explicit strict resolves");
    assert_eq!(resolved, PermissionMode::Strict);
    assert_eq!(
        session.settings.permission_mode(),
        Some(PermissionMode::Strict)
    );
    session.strict_tools = true;
    let forwarded = child_args(&args, &session);
    assert!(
        forwarded
            .windows(2)
            .any(|pair| pair[0] == "--permission-mode" && pair[1] == "strict")
    );
    assert!(!forwarded.iter().any(|arg| arg == "--strict-tools"));

    std::fs::remove_dir_all(directory).expect("temporary directory removed");
}
