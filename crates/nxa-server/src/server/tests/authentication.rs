use super::*;

#[test]
fn desktop_login_codes_are_one_use_and_failed_guesses_do_not_consume_them() {
    let (mut server, _runtime) = server_with_gated_config();
    let token = "a".repeat(64);
    let code = "b".repeat(64);
    let other = "d".repeat(64);
    server.set_auth_token(&token).unwrap();
    server.issue_desktop_login(&code).unwrap();
    server.issue_desktop_login(&other).unwrap();

    assert_eq!(server.redeem_desktop_login(&"c".repeat(64)), None);
    assert_eq!(server.redeem_desktop_login(&code), Some(token.clone()));
    assert_eq!(server.redeem_desktop_login(&code), None);
    assert_eq!(server.redeem_desktop_login(&other), Some(token));
    assert_eq!(server.redeem_desktop_login(&other), None);
    assert!(server.issue_desktop_login("short").is_err());
}
#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn native_selection_cannot_grant_scoped_sessions_or_change_a_live_report() {
    let (mut server, _runtime) = server_with_gated_config();
    let token = server.create_session().unwrap();
    server
        .set_tools_mode(ToolsMode::Unrestricted {
            root: std::env::temp_dir(),
        })
        .unwrap();
    assert_eq!(server.session(&token).unwrap().execution["backend"], "none");
    assert_eq!(server.execution_report()["permission_mode"], "unrestricted");
    let result = server.build_session(
        SessionId::new("scoped-native").unwrap(),
        None,
        None,
        None,
        false,
        false,
        Some(Box::new(|_, _| true)),
        false,
    );
    assert_eq!(result.unwrap_err().status(), 403);
    assert!(server.session("scoped-native").is_none());
}
#[test]
fn free_sessions_require_local_auth_and_a_known_anonymous_binding() {
    let (mut server, _runtime) = server_with_gated_config();
    let provider = Some("@free");
    let model = "free/Vireonix/auto";
    assert!(server.create_session_with(provider, Some(model)).is_err());
    server.set_auth_token(&"a".repeat(64)).unwrap();
    assert!(server.create_session_with(provider, None).is_err());
    assert!(
        server
            .create_session_with(provider, Some("free/Vireonix/other"))
            .is_err()
    );
    assert!(server.create_session_with(provider, Some(model)).is_ok());
    let config = server.config.lock().unwrap();
    assert!(config.provider("@free").is_none());
    assert!(config.model(model).is_none());
}
#[cfg(not(feature = "web"))]
#[test]
fn web_ui_is_explicitly_unavailable_without_web_feature() {
    let (server, _runtime) = server_with_gated_config();
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let mut stream = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let _peer = listener.accept().unwrap().0;
    let request = Request {
        method: "GET".into(),
        path: "/".into(),
        headers: HashMap::new(),
        body: Vec::new(),
    };
    let response = Arc::new(server)
        .route(&request, &mut stream)
        .expect("disabled UI route response");
    assert_eq!(response.status, 503);
    assert!(
        String::from_utf8_lossy(&response.body)
            .contains("web interface is unavailable in this build")
    );
}
#[test]
fn host_composer_provider_and_tools_are_trusted_server_installation_points() {
    use nxa_core::{
        EffectState, Evidence, ExecutionStatus, M0_REVISION, ToolCall, ToolContext, ToolId,
        ToolOutcome, ToolPort, ToolRegistration, ToolSpec,
    };

    struct HostProbeTool {
        spec: ToolSpec,
    }
    impl ToolPort for HostProbeTool {
        fn describe(&self) -> ToolSpec {
            self.spec.clone()
        }
        fn execute(&self, _: &ToolCall, _: &ToolContext) -> ToolOutcome {
            ToolOutcome::new(
                ExecutionStatus::Succeeded,
                EffectState::KnownApplied,
                Evidence::HostObserved,
                "probe",
                false,
            )
            .expect("static outcome")
        }
    }
    let spec = ToolSpec::new(
        ToolId::new("host_probe", M0_REVISION).expect("tool id"),
        "host-injected probe",
        r#"{"type":"object","properties":{},"additionalProperties":false}"#,
    )
    .expect("tool spec");
    let tool = || ToolRegistration::read(Arc::new(HostProbeTool { spec: spec.clone() }));
    let (mut server, runtime_handle) = server_with_gated_config();
    assert!(server.set_host_tools("host-backend", vec![tool()]).is_err());
    server
        .set_tools_mode(ToolsMode::Development {
            root: std::env::temp_dir(),
        })
        .unwrap();
    server
        .set_host_tools("host-backend", vec![tool()])
        .expect("host tools install when tools are enabled");
    let calls = Arc::new(AtomicUsize::new(0));
    let hook_calls = Arc::clone(&calls);
    server.set_runtime_composer(Arc::new(move |session, runtime| {
        assert_eq!(session.as_str(), "host-composed-session");
        hook_calls.fetch_add(1, Ordering::SeqCst);
        runtime
    }));
    let provider_a: Arc<dyn ProviderPort + Send + Sync> =
        Arc::new(FakeProvider::new(vec![nxa_fakes::stop_turn("answer-a")]));
    let provider_b: Arc<dyn ProviderPort + Send + Sync> =
        Arc::new(FakeProvider::new(vec![nxa_fakes::stop_turn("answer-b")]));
    assert!(
        server
            .set_host_provider("host-provider", "", provider_a.clone())
            .is_err()
    );
    assert!(
        server
            .set_host_provider("host-provider", "m\n", provider_a.clone())
            .is_err()
    );
    assert!(
        server
            .set_host_provider("host-provider", "m", provider_a.clone())
            .is_ok()
    );
    assert!(
        server
            .set_host_provider("host-provider-b", "m-b", provider_b.clone())
            .is_ok()
    );
    assert!(
        server
            .set_host_provider("host-provider-alias", "m-alias", provider_a.clone())
            .is_err()
    );
    assert!(
        server
            .set_host_provider("gated", "m", provider_a.clone())
            .is_err()
    );
    assert!(
        server
            .set_host_provider("@free", "m", provider_a.clone())
            .is_err()
    );
    assert!(
        server
            .set_host_provider("", "m", provider_a.clone())
            .is_err()
    );
    let selected_a = match server.host_provider("host-provider", Some("m")) {
        Ok(Some(provider)) => provider,
        Ok(None) => panic!("host provider A is installed"),
        Err(error) => panic!("host provider A lookup failed: {}", error.message()),
    };
    let selected_b = match server.host_provider("host-provider-b", Some("m-b")) {
        Ok(Some(provider)) => provider,
        Ok(None) => panic!("host provider B is installed"),
        Err(error) => panic!("host provider B lookup failed: {}", error.message()),
    };
    assert!(Arc::ptr_eq(&selected_a, &provider_a));
    assert!(Arc::ptr_eq(&selected_b, &provider_b));
    assert!(server.host_provider("host-provider", Some("m-b")).is_err());
    assert!(server.host_provider("host-provider-b", Some("m")).is_err());
    let assembly = server
        .session_assembly(None)
        .unwrap_or_else(|error| panic!("assembly: {}", error.message()));
    assert!(
        assembly
            .tools
            .iter()
            .any(|tool| tool.port().describe().id().name() == "host_probe"),
        "trusted host tool must join session assembly"
    );
    assert_eq!(server.execution_report()["backend"], "external");
    assert_eq!(server.execution_report()["permission_mode"], Value::Null);
    assert_eq!(server.execution_report()["backend_id"], "host-backend");
    let session = SessionId::new("host-composed-session").unwrap();
    assert_eq!(
        server
            .build_session(
                session.clone(),
                Some("host-provider"),
                Some("other"),
                None,
                false,
                false,
                None,
                false,
            )
            .unwrap_err()
            .status(),
        400
    );
    server
        .build_session(
            session,
            Some("host-provider"),
            Some("m"),
            None,
            false,
            false,
            None,
            false,
        )
        .unwrap_or_else(|error| panic!("host provider session builds: {}", error.message()));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let entry = server
        .session("host-composed-session")
        .expect("host session published");
    assert_eq!(entry.provider.as_deref(), Some("host-provider"));
    assert_eq!(entry.model.as_deref(), Some("m"));
    assert_eq!(entry.execution["backend"], "external");
    assert_eq!(entry.execution["permission_mode"], Value::Null);
    assert_eq!(entry.execution["backend_id"], "host-backend");
    let runtime = entry
        .runtime
        .lock()
        .unwrap()
        .with_provider(selected_a)
        .unwrap();
    let (answer, _) = runtime_handle
        .block_on(runtime.side_question(&entry.session, "which provider?"))
        .unwrap();
    assert_eq!(answer, "answer-a");
    assert!(server.set_tools_mode(ToolsMode::Disabled).is_err());
}
#[test]
fn host_provider_requires_authentication_predicate() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_time()
        .build()
        .unwrap();
    let mut server = Server::new(runtime.handle().clone());
    let provider: Arc<dyn ProviderPort + Send + Sync> =
        Arc::new(FakeProvider::new(vec![nxa_fakes::stop_turn("unused")]));
    server
        .set_host_provider("host-provider", "m", provider)
        .unwrap();
    let server = Arc::new(server);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let worker = {
        let server = Arc::clone(&server);
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            server.handle_connection(stream);
        })
    };
    let body = r#"{"provider":"host-provider","model":"m"}"#;
    let mut client = TcpStream::connect(address).unwrap();
    write!(
        client,
        "POST /sessions HTTP/1.1\r\nhost: {address}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut wire = String::new();
    client.read_to_string(&mut wire).unwrap();
    worker.join().unwrap();
    assert!(wire.starts_with("HTTP/1.1 503"), "{wire}");
    assert!(
        wire.contains("server authentication is not configured"),
        "{wire}"
    );
}
/// A session whose selected provider credential cannot resolve fails at
/// creation as a readiness failure, so no run can be minted against it.
#[test]
fn a_session_with_an_unresolvable_credential_is_not_ready() {
    let (server, _runtime) = server_with_gated_config();
    for (provider, model) in [(Some("gated"), Some("gated-fast")), (Some("gated"), None)] {
        let error = server
            .create_session_with(provider, model)
            .expect_err("an unresolvable credential cannot be bound");
        assert_eq!(error.status(), 503, "{provider:?}/{model:?}");
        assert!(
            !error.message().contains("NXA_SERVER_UNIT_ABSENT_7C1E"),
            "carries no credential detail: {}",
            error.message()
        );
    }
}
