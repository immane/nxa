use super::*;

#[cfg(all(unix, feature = "session-tasks-internal"))]
#[tokio::test]
async fn command_steer_requires_active_parent_and_delivers_once() {
    use nxa_core::provider::{ChildCompletion, ChildStatus};
    use nxa_schedule::command::{Commands, Delivery};
    let (runtime, mut streams) = Runtime::new(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        Arc::new(NoopProvider),
        Vec::new(),
    );
    let commands = Arc::new(Commands::default());
    runtime.bind_commands(Some(commands.clone()));
    let parent = RunId::new("origin").unwrap();
    let other = RunId::new("other").unwrap();
    let notice = commands.register(parent.clone(), Delivery::Steer);
    let result = ChildCompletion::new(
        parent.clone(),
        RequestId::new("command-t1").unwrap(),
        ChildStatus::Completed,
        "exit 7".into(),
        false,
    )
    .unwrap();
    commands.complete(&notice, result.clone(), StdInstant::now());
    runtime.shared.state.lock().await.active = Some(active_for(&other));
    assert!(runtime.deliver_steering(&other).await.is_ok());
    assert!(streams.control.try_recv().is_err());
    runtime.shared.state.lock().await.active = Some(active_for(&parent));
    assert!(runtime.deliver_steering(&parent).await.is_ok());
    assert!(
        matches!(streams.control.try_recv().unwrap().payload(), EventPayload::ChildDelivered(delivered) if delivered == &result)
    );
    assert!(runtime.deliver_steering(&parent).await.is_ok());
    assert!(streams.control.try_recv().is_err());
}
#[test]
fn side_question_uses_accepted_text_without_mutating_the_run_or_starting_tools() {
    struct AsideProvider;
    impl ProviderPort for AsideProvider {
        fn capabilities(&self) -> ProviderCapabilities {
            NoopProvider.capabilities()
        }

        fn stream(&self, request: &ModelRequest, _: &ProviderContext) -> Vec<ProviderEvent> {
            assert!(request.enabled_tools().is_empty());
            assert!(request.continuation().is_none());
            assert_eq!(
                request.session().map(|session| session.as_str()),
                Some("sess-cov-private"),
                "side questions carry the owning session identity"
            );
            assert_eq!(
                request.conversation(),
                [
                    ModelContextItem::user_text("accepted background").unwrap(),
                    ModelContextItem::user_text("why?").unwrap(),
                ]
            );
            vec![
                ProviderEvent::TextDelta {
                    item_key: "item".into(),
                    text: "an aside".into(),
                },
                ProviderEvent::TurnFinished(
                    nxa_core::TurnFinished::try_new(
                        nxa_core::FinishReason::Stop,
                        Usage::new(Some(12), None, nxa_core::UsageFinality::Final),
                        None,
                    )
                    .unwrap(),
                ),
            ]
        }
    }

    let (runtime, _streams) = Runtime::new(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        Arc::new(AsideProvider),
        Vec::new(),
    );
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    executor.block_on(async {
        let run = RunId::new("run-aside-test").unwrap();
        let mut active = active_for(&run);
        let session = active.session.clone();
        let accepted = ModelContextItem::user_text("accepted background").unwrap();
        active.conversation.push(accepted.clone());
        runtime.shared.state.lock().await.active = Some(active);
        let (answer, usage) = runtime.side_question(&session, "why?").await.unwrap();
        assert_eq!(answer, "an aside");
        assert_eq!(usage.input_tokens(), Some(12));
        assert_eq!(usage.output_tokens(), None);
        let state = runtime.shared.state.lock().await;
        let active = state.active.as_ref().unwrap();
        assert_eq!(active.run, run);
        assert_eq!(active.conversation, [accepted]);
        assert_eq!(active.turns_used, 0);
        assert!(state.history.is_empty());
    });
}
#[test]
fn side_question_enforces_authority_and_refuses_model_gates() {
    struct GuardedAsideProvider {
        calls: Arc<AtomicUsize>,
        revoke: Option<Arc<AtomicBool>>,
    }
    impl ProviderPort for GuardedAsideProvider {
        fn capabilities(&self) -> ProviderCapabilities {
            NoopProvider.capabilities()
        }

        fn stream(&self, _: &ModelRequest, _: &ProviderContext) -> Vec<ProviderEvent> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if let Some(live) = &self.revoke {
                live.store(false, Ordering::SeqCst);
            }
            vec![
                ProviderEvent::TextDelta {
                    item_key: "item".into(),
                    text: "an aside".into(),
                },
                ProviderEvent::TurnFinished(
                    nxa_core::TurnFinished::try_new(
                        nxa_core::FinishReason::Stop,
                        Usage::new(Some(2), None, nxa_core::UsageFinality::Final),
                        None,
                    )
                    .unwrap(),
                ),
            ]
        }
    }
    let config = || RuntimeConfig {
        limits: Limits::m0_test(),
        policy: Policy::m0_test(),
        has_approval_handler: false,
    };
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let session = SessionId::new("sess-aside-gates").unwrap();
    executor.block_on(async {
        let calls = Arc::new(AtomicUsize::new(0));
        let live = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&live);
        let (runtime, _) = Runtime::new(
            config(),
            Arc::new(GuardedAsideProvider {
                calls: Arc::clone(&calls),
                revoke: None,
            }),
            Vec::new(),
        );
        let runtime = runtime.with_authority(move || flag.load(Ordering::SeqCst));
        let error = runtime.side_question(&session, "why?").await.unwrap_err();
        assert_eq!(error.category(), ErrorCategory::PermissionDenied);
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        let calls = Arc::new(AtomicUsize::new(0));
        let live = Arc::new(AtomicBool::new(true));
        let flag = Arc::clone(&live);
        let (runtime, _) = Runtime::new(
            config(),
            Arc::new(GuardedAsideProvider {
                calls: Arc::clone(&calls),
                revoke: Some(Arc::clone(&live)),
            }),
            Vec::new(),
        );
        let runtime = runtime.with_authority(move || flag.load(Ordering::SeqCst));
        let error = runtime.side_question(&session, "why?").await.unwrap_err();
        assert_eq!(error.category(), ErrorCategory::PermissionDenied);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let calls = Arc::new(AtomicUsize::new(0));
        let (runtime, _) = Runtime::new(
            config(),
            Arc::new(GuardedAsideProvider {
                calls: Arc::clone(&calls),
                revoke: None,
            }),
            Vec::new(),
        );
        let runtime = runtime.with_authority(|| true);
        let (answer, _) = runtime.side_question(&session, "why?").await.unwrap();
        assert_eq!(answer, "an aside");
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let calls = Arc::new(AtomicUsize::new(0));
        let (runtime, _) = Runtime::new(
            config(),
            Arc::new(GuardedAsideProvider {
                calls: Arc::clone(&calls),
                revoke: None,
            }),
            Vec::new(),
        );
        let hook = RunHook {
            registration: nxa_core::hooks::HookRegistration::with_default_timeout(
                "model-gate",
                HookPoint::BeforeModelRequest,
                true,
            )
            .unwrap(),
            invoke: Arc::new(|_, _, _, _| {
                Box::pin(async { Ok(nxa_core::hooks::HookOutcome::Continue) })
            }),
        };
        let runtime = runtime.with_run_hooks(vec![hook]).unwrap();
        let error = runtime.side_question(&session, "why?").await.unwrap_err();
        assert_eq!(error.category(), ErrorCategory::UnsupportedCapability);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    });
}
