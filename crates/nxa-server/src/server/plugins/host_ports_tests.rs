//! Integration coverage for the host ports composed into one real runtime:
//! a frozen trusted-model catalog provider, a pinned dynamic-tool snapshot,
//! and a registered Plugin v2 manifest tool.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use nxa_config::CredentialRef;
use nxa_core::{
    ApproveCommand, CommandReply, EffectState, ErrorCategory, EventPayload, Evidence,
    ExecutionStatus, Limits, M0_REVISION, ProviderPort, RequestId, RunEvent, RunFinished,
    RunOutcome, SessionId, SubmitCommand, ToolAccess, ToolCall, ToolContext, ToolId, ToolOutcome,
    ToolPort, ToolSpec,
};
use nxa_extensions::dynamic_tools::{DynamicToolRegistry, ToolOwner};
use nxa_extensions::trusted_models::{CatalogError, ModelCatalog, ModelOffer, ProviderLease};
use nxa_fakes::{FakeProvider, candidate, stop_turn, tool_turn};
use nxa_openai::OpenAiProvider;
use nxa_runtime::{Policy, Runtime, RuntimeConfig};
use nxa_tools::SandboxedExecutor;
use nxa_tools::plugins::{Manifest, PluginGrant};
use serde_json::json;
use tokio::sync::mpsc;

#[path = "../../../tests/support/mod.rs"]
mod support;

struct CountingDynamicTool {
    spec: ToolSpec,
    calls: Arc<AtomicUsize>,
}

impl ToolPort for CountingDynamicTool {
    fn describe(&self) -> ToolSpec {
        self.spec.clone()
    }

    fn execute(&self, call: &ToolCall, context: &ToolContext) -> ToolOutcome {
        assert_eq!(call.tool().name(), "dynamic_echo");
        assert_eq!(context.scope().as_str(), "tool:dynamic_echo");
        let call_number = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        ToolOutcome::new(
            ExecutionStatus::Succeeded,
            EffectState::KnownApplied,
            Evidence::HostObserved,
            format!("dynamic-result-{call_number}"),
            false,
        )
        .expect("static dynamic tool outcome is valid")
    }
}

struct Collected {
    data: Vec<RunEvent>,
    control: Vec<RunEvent>,
    finished: Option<RunFinished>,
}

async fn collect_until_approval_or_finished(
    data: &mut mpsc::Receiver<RunEvent>,
    control: &mut mpsc::Receiver<RunEvent>,
) -> Collected {
    let mut collected = Collected {
        data: Vec::new(),
        control: Vec::new(),
        finished: None,
    };
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            tokio::select! {
                event = data.recv() => {
                    if let Some(event) = event {
                        collected.data.push(event);
                    }
                }
                event = control.recv() => {
                    let Some(event) = event else {
                        panic!("control channel closed before approval or terminal");
                    };
                    let approval = matches!(event.payload(), EventPayload::ApprovalRequired(_));
                    let finished = match event.payload() {
                        EventPayload::RunFinished(finished) => Some(finished.clone()),
                        _ => None,
                    };
                    let stop = approval || finished.is_some();
                    if let Some(finished) = finished {
                        collected.finished = Some(finished);
                    }
                    collected.control.push(event);
                    if stop {
                        break;
                    }
                }
            }
        }
    })
    .await
    .expect("approval or terminal arrives promptly");
    collected
}

async fn collect_until_finished(
    data: &mut mpsc::Receiver<RunEvent>,
    control: &mut mpsc::Receiver<RunEvent>,
) -> Collected {
    let mut collected = Collected {
        data: Vec::new(),
        control: Vec::new(),
        finished: None,
    };
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            tokio::select! {
                event = data.recv() => {
                    if let Some(event) = event {
                        collected.data.push(event);
                    }
                }
                event = control.recv() => {
                    let Some(event) = event else {
                        panic!("control channel closed before terminal");
                    };
                    let finished = match event.payload() {
                        EventPayload::RunFinished(finished) => Some(finished.clone()),
                        _ => None,
                    };
                    let stop = finished.is_some();
                    if let Some(finished) = finished {
                        collected.finished = Some(finished);
                    }
                    collected.control.push(event);
                    if stop {
                        break;
                    }
                }
            }
        }
    })
    .await
    .expect("run reaches its terminal promptly");
    while let Ok(event) = data.try_recv() {
        collected.data.push(event);
    }
    collected
}

fn tool_outcomes(collected: &Collected) -> Vec<ToolOutcome> {
    collected
        .control
        .iter()
        .filter_map(|event| match event.payload() {
            EventPayload::ToolFinished(info) => Some(info.outcome.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn frozen_model_catalog_dynamic_snapshot_and_plugin_v2_tool_share_runtime() {
    let dynamic_calls = Arc::new(AtomicUsize::new(0));
    let provider = Arc::new(FakeProvider::new(vec![
        tool_turn(vec![candidate(
            "item-1",
            "provider-ref-1",
            "dynamic_echo",
            r#"{"value":"once"}"#,
        )]),
        stop_turn("approved"),
        tool_turn(vec![candidate(
            "item-2",
            "provider-ref-2",
            "dynamic_echo",
            r#"{"value":"twice"}"#,
        )]),
        stop_turn("denied"),
    ]));

    let mut catalog = ModelCatalog::new();
    let _registration = catalog
        .register_provider(
            "trusted-host",
            ProviderLease::new(),
            [ModelOffer::new("frozen-model", provider.clone())],
        )
        .expect("trusted model provider registers");
    let frozen = catalog.select("frozen-model").expect("model freezes");

    let registry = DynamicToolRegistry::new();
    let owner =
        ToolOwner::new("operator", "install-1", "connection-1", 1).expect("tool owner is valid");
    let tool_lease = registry.issue_lease(owner).expect("dynamic tool lease");
    let dynamic_spec = ToolSpec::new(
        ToolId::new("dynamic_echo", M0_REVISION).expect("dynamic tool identity"),
        "Dynamic host tool used to verify runtime admission and removal",
        r#"{"type":"object","properties":{"value":{"type":"string"}},"required":["value"],"additionalProperties":false}"#,
    )
    .expect("dynamic tool schema compiles");
    registry
        .register(
            &tool_lease,
            Arc::new(CountingDynamicTool {
                spec: dynamic_spec,
                calls: Arc::clone(&dynamic_calls),
            }),
            ToolAccess::Mutation,
        )
        .expect("dynamic tool registers");
    let snapshot = registry.snapshot(&tool_lease).expect("dynamic snapshot");
    assert_eq!(snapshot.len(), 1);
    let mut tools = snapshot.into_registrations();

    // The Plugin v2 tool is advertised from a real registration but is never
    // dispatched; its declarative launcher path points at a nonexistent file,
    // so this test cannot start a plugin process.
    let never_run = std::env::temp_dir().join("nxa-host-ports-plugin-never-run");
    let manifest = Manifest::parse(&json!({
        "version": 2,
        "id": "hostports",
        "tools": [{
            "name": "probe",
            "description": "Advertised Plugin v2 tool that is never dispatched",
            "input_schema": {
                "type": "object",
                "properties": {"value": {"type": "string"}},
                "additionalProperties": false
            },
            "exec": {
                "argv": [never_run.to_str().expect("temporary path is UTF-8")],
                "input": "json-stdin"
            }
        }]
    }))
    .expect("Plugin v2 manifest parses");
    let executor = Arc::new(
        SandboxedExecutor::with_root(Path::new(env!("CARGO_MANIFEST_DIR")))
            .expect("sandbox executor warms without launching a process")
            .with_network_access(false),
    );
    let grant = Arc::new(PluginGrant::new(true));
    let plugin_tools: Vec<_> = manifest.register(executor, grant).collect();
    assert_eq!(plugin_tools.len(), 1);
    tools.extend(plugin_tools);

    let runtime_provider: Arc<dyn ProviderPort + Send + Sync> = Arc::new(frozen);
    let (runtime, mut streams) = Runtime::try_new(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::development(Path::new(env!("CARGO_MANIFEST_DIR")))
                .expect("development policy"),
            has_approval_handler: true,
        },
        runtime_provider,
        tools,
    )
    .expect("runtime assembles the frozen provider and both host-port registrations");

    let tokio_runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("test runtime builds");
    tokio_runtime.block_on(async {
        let first = SubmitCommand::new(
            RequestId::new("req-host-ports-once").expect("request id"),
            SessionId::new("sess-host-ports").expect("session id"),
            "invoke the dynamic host tool",
            "host-ports-test",
        )
        .expect("submit command");
        let accepted = runtime.submit(first).await;
        assert_eq!(accepted.reply(), CommandReply::Accepted);
        let first_run = accepted.run().cloned().expect("accepted run");

        let stopped =
            collect_until_approval_or_finished(&mut streams.data, &mut streams.control).await;
        assert!(
            stopped.finished.is_none(),
            "the confirmation-required dynamic tool waits for approval"
        );
        assert_eq!(
            dynamic_calls.load(Ordering::SeqCst),
            0,
            "the dynamic tool must not execute before approval"
        );
        assert!(
            stopped
                .control
                .iter()
                .all(|event| !matches!(event.payload(), EventPayload::ToolStarted(_))),
            "an unapproved call never starts"
        );
        let (approval, call) = stopped
            .control
            .iter()
            .find_map(|event| match event.payload() {
                EventPayload::ApprovalRequired(notice) => {
                    Some((notice.approval.clone(), notice.call.clone()))
                }
                _ => None,
            })
            .expect("dynamic tool approval requested");
        let approved = runtime
            .approve(ApproveCommand {
                request: RequestId::new("req-host-ports-approve").expect("request id"),
                approval,
                run: first_run,
                call,
            })
            .await;
        assert_eq!(approved.reply(), CommandReply::Accepted);

        let first_done = collect_until_finished(&mut streams.data, &mut streams.control).await;
        assert_eq!(
            first_done
                .finished
                .as_ref()
                .expect("first terminal")
                .outcome(),
            RunOutcome::Completed
        );
        assert_eq!(
            dynamic_calls.load(Ordering::SeqCst),
            1,
            "the approved dynamic tool runs exactly once"
        );
        let started: Vec<_> = first_done
            .control
            .iter()
            .filter_map(|event| match event.payload() {
                EventPayload::ToolStarted(info) => Some(info.tool.name().to_owned()),
                _ => None,
            })
            .collect();
        assert_eq!(started, vec!["dynamic_echo".to_owned()]);
        let outcomes = tool_outcomes(&first_done);
        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].status(), ExecutionStatus::Succeeded);
        assert_eq!(outcomes[0].effect(), EffectState::KnownApplied);
        assert_eq!(outcomes[0].content(), "dynamic-result-1");

        let requests = provider.requests();
        assert_eq!(requests.len(), 2);
        let advertised: Vec<&str> = requests[0]
            .tool_definitions()
            .iter()
            .map(|spec| spec.id().name())
            .collect();
        assert_eq!(advertised.len(), 2, "{advertised:?}");
        for expected in ["dynamic_echo", "plugin_hostports_probe"] {
            assert!(
                advertised.contains(&expected),
                "{expected} missing from model request definitions: {advertised:?}"
            );
            assert!(
                requests[0]
                    .enabled_tools()
                    .iter()
                    .any(|id| id.name() == expected),
                "{expected} missing from model request enabled tools"
            );
        }

        assert!(
            registry
                .remove(&tool_lease, "dynamic_echo")
                .expect("dynamic tool removal succeeds")
        );
        assert_eq!(
            registry
                .snapshot(&tool_lease)
                .expect("post-removal snapshot")
                .len(),
            0
        );

        let second = SubmitCommand::new(
            RequestId::new("req-host-ports-repeat").expect("request id"),
            SessionId::new("sess-host-ports").expect("session id"),
            "repeat the removed dynamic host tool",
            "host-ports-test",
        )
        .expect("second submit command");
        let accepted = runtime.submit(second).await;
        assert_eq!(accepted.reply(), CommandReply::Accepted);
        let second_done = collect_until_finished(&mut streams.data, &mut streams.control).await;
        assert_eq!(
            second_done
                .finished
                .as_ref()
                .expect("second terminal")
                .outcome(),
            RunOutcome::Completed
        );
        assert!(
            second_done
                .control
                .iter()
                .all(|event| !matches!(event.payload(), EventPayload::ApprovalRequired(_))),
            "a removed dynamic tool is denied without another approval prompt"
        );
        assert!(
            second_done
                .control
                .iter()
                .all(|event| !matches!(event.payload(), EventPayload::ToolStarted(_))),
            "neither the removed dynamic tool nor the plugin tool ever starts"
        );
        assert_eq!(
            dynamic_calls.load(Ordering::SeqCst),
            1,
            "repeat must not execute the removed dynamic tool"
        );
        let outcomes = tool_outcomes(&second_done);
        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].status(), ExecutionStatus::Denied);
        assert_eq!(outcomes[0].effect(), EffectState::NotStarted);
        assert_eq!(outcomes[0].content(), "tool registration was revoked");
        assert_eq!(provider.call_count(), 4);
    });
}

#[test]
fn disconnect_withdraws_active_runtime_gate_without_provider_dispatch() {
    use nxa_core::hooks::{HookPoint, HookRegistration};
    use nxa_extensions::control::{ExtensionControl, GrantSpec, Operation};
    use nxa_runtime::runtime::RunHook;

    let control = Arc::new(ExtensionControl::new());
    let owner = control
        .issue_connection(GrantSpec {
            principal: "planner".into(),
            installation: "a".repeat(64),
            project: "project".into(),
            generation: 1,
            models: vec!["mock".into()],
            operations: [Operation::SessionCreate, Operation::RunSubmit].into(),
            max_sessions: 1,
            max_runs: 1,
            expires_ms: 60_000,
        })
        .unwrap();
    let session = SessionId::new("connection-session").unwrap();
    let lease = owner
        .lease_session(Operation::SessionCreate, session.as_str())
        .unwrap();
    let target = owner
        .authorize_session(Operation::RunSubmit, session.as_str())
        .unwrap();
    let mut reservation = control.reserve_run(&target).unwrap();
    let provider = Arc::new(FakeProvider::new(vec![stop_turn("never dispatched")]));
    let (runtime, mut streams) = Runtime::try_new(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        provider.clone(),
        vec![],
    )
    .unwrap();
    let (entered, mut waiting) = mpsc::channel(1);
    let scoped = runtime
        .with_authority(move || target.recheck().is_ok())
        .with_run_hooks(vec![RunHook {
            registration: HookRegistration::with_default_timeout(
                "wait",
                HookPoint::BeforeModelRequest,
                true,
            )
            .unwrap(),
            invoke: Arc::new(move |_, _, _, _| {
                entered.try_send(()).unwrap();
                Box::pin(std::future::pending())
            }),
        }])
        .unwrap();
    let command = SubmitCommand::new(
        RequestId::new("request").unwrap(),
        session.clone(),
        "inspect",
        "extension",
    )
    .unwrap()
    .with_read_only(true);
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            reservation.admit().unwrap();
            assert_eq!(scoped.submit(command).await.reply(), CommandReply::Accepted);
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(5), waiting.recv())
                    .await
                    .unwrap(),
                Some(())
            );
            drop(owner);
            assert!(!lease.owns(session.as_str(), None));
            let result = tokio::time::timeout(
                Duration::from_secs(2),
                collect_until_finished(&mut streams.data, &mut streams.control),
            )
            .await
            .expect("disconnect interrupts the pending gate before its own timeout");
            assert_eq!(result.finished.unwrap().outcome(), RunOutcome::Refused);
            assert_eq!(provider.call_count(), 0);
        });
}

#[test]
fn trusted_external_provider_generates_and_withdrawal_blocks_further_requests() {
    let (base_url, mock) = support::serve_mock();
    let provider = Arc::new(
        OpenAiProvider::new(
            &base_url,
            CredentialRef::env_var("NXA_TEST_UNUSED_TOKEN").expect("credential reference"),
            "mock-upstream-model",
        )
        .expect("real chat-completions adapter builds")
        .with_resolved_credential("fixture-not-a-secret"),
    );
    let lease = ProviderLease::new();
    let mut catalog = ModelCatalog::new();
    let registration = catalog
        .register_provider(
            "trusted-external",
            lease.clone(),
            [ModelOffer::new("trusted-mock", provider)],
        )
        .expect("trusted external provider registers");
    let frozen = catalog
        .select("trusted-mock")
        .expect("trusted model freezes");
    assert_eq!(frozen.registration(), registration);
    assert_eq!(frozen.provider_id(), "trusted-external");
    assert_eq!(frozen.model_id(), "trusted-mock");
    assert_eq!(frozen.adapter_identity(), "openai-chat-completions-v1");
    assert_eq!(mock.hits.load(Ordering::SeqCst), 0);

    let runtime_provider: Arc<dyn ProviderPort + Send + Sync> = Arc::new(frozen);
    let (runtime, mut streams) = Runtime::try_new(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::development(Path::new(env!("CARGO_MANIFEST_DIR")))
                .expect("development policy"),
            has_approval_handler: true,
        },
        runtime_provider,
        Vec::new(),
    )
    .expect("runtime assembles the trusted external provider");

    let tokio_runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("test runtime builds");
    tokio_runtime.block_on(async {
        let first = SubmitCommand::new(
            RequestId::new("req-host-ports-external").expect("request id"),
            SessionId::new("sess-host-ports-external").expect("session id"),
            "generate through the trusted external provider",
            "host-ports-test",
        )
        .expect("submit command");
        let accepted = runtime.submit(first).await;
        assert_eq!(accepted.reply(), CommandReply::Accepted);
        let first_done = collect_until_finished(&mut streams.data, &mut streams.control).await;
        assert_eq!(
            first_done
                .finished
                .as_ref()
                .expect("first terminal")
                .outcome(),
            RunOutcome::Completed
        );
        let text: String = first_done
            .data
            .iter()
            .filter_map(|event| match event.payload() {
                EventPayload::AssistantTextDelta(delta) => Some(delta.text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(text, "mock says hi");
        assert_eq!(
            mock.hits.load(Ordering::SeqCst),
            1,
            "one real provider generation request"
        );
        {
            let raw = mock.request.lock().expect("request log").clone();
            let request = std::str::from_utf8(&raw).expect("request is UTF-8");
            assert!(
                request.starts_with("POST /v1/chat/completions HTTP/1.1\r\n"),
                "real adapter must use the configured Chat Completions path"
            );
            let (_, body) = request.split_once("\r\n\r\n").expect("request body");
            let body: serde_json::Value = serde_json::from_str(body).expect("JSON request body");
            assert_eq!(body["model"].as_str(), Some("mock-upstream-model"));
            assert_eq!(body["stream"].as_bool(), Some(true));
            assert!(
                body["messages"]
                    .to_string()
                    .contains("generate through the trusted external provider"),
                "runtime prompt reaches the real adapter"
            );
        }

        assert!(catalog.withdraw(registration));
        assert!(lease.is_revoked());
        assert!(matches!(
            catalog.select("trusted-mock"),
            Err(CatalogError::Unavailable)
        ));

        let second = SubmitCommand::new(
            RequestId::new("req-host-ports-external-withdrawn").expect("request id"),
            SessionId::new("sess-host-ports-external").expect("session id"),
            "must not reach the withdrawn provider",
            "host-ports-test",
        )
        .expect("second submit command");
        let accepted = runtime.submit(second).await;
        assert_eq!(accepted.reply(), CommandReply::Accepted);
        let second_done = collect_until_finished(&mut streams.data, &mut streams.control).await;
        let finished = second_done.finished.as_ref().expect("second terminal");
        assert_eq!(finished.outcome(), RunOutcome::Failed);
        assert_eq!(
            finished.error().map(|error| error.category()),
            Some(ErrorCategory::Unavailable)
        );
        assert_eq!(
            mock.hits.load(Ordering::SeqCst),
            1,
            "withdrawn frozen provider must make no further HTTP request"
        );
    });
}
