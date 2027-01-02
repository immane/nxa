use super::*;

#[test]
fn container_selection_is_explicit_and_requires_a_workspace_and_images() {
    let incomplete = match parse_startup_args(&argv(&["--execution", "container"])) {
        StartupAction::Run(parsed) => parsed,
        StartupAction::Help | StartupAction::Usage => {
            panic!("syntactically valid flags should parse")
        }
    };
    assert!(validate_execution_args(&incomplete, true, cfg!(feature = "container")).is_err());
    let incomplete_images = match parse_startup_args(&argv(&[
        "--execution",
        "container",
        "--tools-root",
        "/workspace",
        "--gateway-image",
        "gateway@sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    ])) {
        StartupAction::Run(parsed) => parsed,
        StartupAction::Help | StartupAction::Usage => {
            panic!("syntactically valid flags should parse")
        }
    };
    assert!(
        validate_execution_args(&incomplete_images, true, cfg!(feature = "container")).is_err()
    );
    match parse_startup_args(&argv(&[
        "--execution",
        "container",
        "--tools-root",
        "/workspace",
        "--gateway-image",
        "gateway@sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "--container-image",
        "worker@sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
    ])) {
        StartupAction::Run(parsed) => {
            assert_eq!(parsed.execution, ExecutionMode::Container);
            assert!(validate_execution_args(&parsed, true, true).is_ok());
        }
        StartupAction::Help | StartupAction::Usage => {
            panic!("complete container options should parse")
        }
    }
    let current_directory_default = match parse_startup_args(&argv(&[
        "--execution",
        "container",
        "--gateway-image",
        "gateway@sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "--container-image",
        "worker@sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
    ])) {
        StartupAction::Run(parsed) => parsed,
        StartupAction::Help | StartupAction::Usage => {
            panic!("container images should parse without a root flag")
        }
    };
    assert!(validate_execution_args(&current_directory_default, true, true).is_ok());
}
#[test]
fn discovery_is_prepared_from_the_pending_model_not_the_current_selection() {
    let mut selected = selection_with(Some("m0"));
    selected.config = UserConfig::from_json(
        r#"{
        "revision": 2,
        "providers": [{
            "id": "demo-provider", "display_name": "Demo", "adapter": "direct",
            "protocol": "chat_completions", "endpoint": "http://ollama.invalid/v1",
            "credential": {"env": "NXA_TUI_TEST_KEY"}, "default_model": "demo-model"
        }],
        "models": [{"id": "m0", "provider": "demo-provider", "name": "demo-model"}],
        "favourites": [], "recent": []
    }"#,
    )
    .unwrap();
    let mut current = selected.clone();
    current.active_model = None;
    current.pending_run = Some(Box::new(selected));
    let binding = Arc::new(Mutex::new(current));
    let provider = PerRunProvider::live(binding.clone());
    let (settings, discovery) = provider.context_management_for_run();
    assert!(settings.window.is_none());
    assert!(discovery.is_some(), "pending model owns discovery");
    binding.lock().unwrap().pending_run = None;
    assert!(provider.context_management_for_run().1.is_none());
}
#[test]
fn no_selection_without_demo_fails_instead_of_serving_fakes() {
    let mut selection = LiveSelection {
        config: UserConfig::default_config(),
        config_path: None,
        provider_settings: Default::default(),
        active_model: None,
        demo: false,
        pending_run: None,
        pending_run_id: None,
    };
    let resolved = resolve_live_adapter(&selection, |_, _| Ok("secret".to_owned()));
    assert!(
        matches!(resolved, LiveResolve::Failed(_, _)),
        "unconfigured dev runs fail instead of demoing"
    );
    if let LiveResolve::Failed(_, message) = resolved {
        assert!(message.contains("no model configured"));
        assert!(!message.contains("--demo"));
    }
    // The same selection with the flag serves the scripted demo.
    selection.demo = true;
    assert!(matches!(
        resolve_live_adapter(&selection, |_, _| Ok("secret".to_owned())),
        LiveResolve::Demo
    ));
}
#[test]
fn no_selection_serves_the_demo_script() {
    let selection = LiveSelection {
        config: UserConfig::default_config(),
        config_path: None,
        provider_settings: Default::default(),
        active_model: None,
        demo: true,
        pending_run: None,
        pending_run_id: None,
    };
    assert!(
        matches!(
            resolve_live_adapter(&selection, |_, _| Ok("secret".to_owned())),
            LiveResolve::Demo
        ),
        "nothing selected resolves to the demo, never a network call"
    );
}
