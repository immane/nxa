use super::*;

#[tokio::test]
async fn exploration_steering_claims_only_at_its_parent_boundary() {
    use crate::delegation::Job;

    let (runtime, mut streams) = Runtime::new(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        Arc::new(NoopProvider),
        Vec::new(),
    );
    let parent = RunId::new("steer-parent").unwrap();
    let unrelated = RunId::new("other-run").unwrap();
    let job_id = RequestId::new("child-result").unwrap();
    let job = Job::new();
    let mut active = active_for(&parent);
    active.explorations.insert(
        job_id.clone(),
        job.clone(),
        crate::ExplorationDelivery::Steer,
    );
    runtime.shared.state.lock().await.active = Some(active);
    job.finish(crate::ExplorationResult {
        outcome: RunOutcome::Completed,
        timed_out: false,
        text: "child evidence".into(),
        truncated: false,
        role: crate::ExplorationRole::Explore,
        usage: None,
        edits: Vec::new(),
    });
    assert!(runtime.deliver_steering(&unrelated).await.is_ok());
    assert!(streams.control.try_recv().is_err());
    assert!(runtime.deliver_steering(&parent).await.is_ok());
    assert_eq!(
        runtime.await_exploration(&parent, &job_id).await,
        crate::ExplorationWait::Collected,
    );
    let state = runtime.shared.state.lock().await;
    assert!(matches!(
        state.active.as_ref().unwrap().conversation.last(),
        Some(ModelContextItem::ChildCompletion(result))
            if result.parent() == &parent && result.job() == &job_id && result.text() == "child evidence"
    ));
    drop(state);
    assert!(matches!(
        streams.control.try_recv().unwrap().payload(),
        EventPayload::ChildDelivered(result) if result.job() == &job_id
    ));
    assert!(runtime.deliver_steering(&parent).await.is_ok());
    assert!(streams.control.try_recv().is_err());
}
#[tokio::test]
async fn scoped_child_admission_shares_a_finite_parent_budget_across_handles() {
    use super::tests::FakeProvider;
    let mut limits = Limits::m0_test();
    limits.max_tool_calls_per_run = 1;
    limits.max_tool_calls_per_turn = 1;
    let (runtime, _streams) = Runtime::new(
        RuntimeConfig {
            limits,
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        Arc::new(NoopProvider),
        Vec::new(),
    );
    let parent = RunId::new("scoped-parent").unwrap();
    let mut active = active_for(&parent);
    active.constraints = Some(Arc::new(RunConstraints {
        read_only: true,
        delegate: true,
        tools: Default::default(),
    }));
    runtime.shared.state.lock().await.active = Some(active);
    let provider = Arc::new(FakeProvider::new(vec![FakeProvider::stop_turn("done")]));
    let first = RequestId::new("first").unwrap();
    runtime
        .start_exploration(&parent, first.clone(), "inspect", provider.clone(), vec![])
        .await
        .unwrap();
    assert!(matches!(
        runtime.await_exploration(&parent, &first).await,
        crate::ExplorationWait::Finished(_)
    ));
    let error = runtime
        .clone()
        .start_exploration(
            &parent,
            RequestId::new("second").unwrap(),
            "inspect",
            provider.clone(),
            vec![],
        )
        .await
        .unwrap_err();
    assert_eq!(error.category(), ErrorCategory::ResourceLimit);
    assert_eq!(provider.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
}
#[tokio::test]
async fn exploration_uses_the_parents_model_turn_and_tool_call_limits() {
    use super::tests::{FakeProvider, FakeTool};

    for (turns, calls, expected) in [
        (5, 16, RunOutcome::Completed),
        (4, 16, RunOutcome::LimitReached),
        (5, 12, RunOutcome::LimitReached),
    ] {
        let mut limits = Limits::m0_test();
        limits.max_model_turns_per_run = turns;
        limits.max_tool_calls_per_run = calls;
        let (runtime, _streams) = Runtime::new(
            RuntimeConfig {
                limits,
                policy: Policy::m0_test(),
                has_approval_handler: false,
            },
            Arc::new(NoopProvider),
            Vec::new(),
        );
        let parent = RunId::new("parent-budget").unwrap();
        runtime.shared.state.lock().await.active = Some(active_for(&parent));
        let job = RequestId::new("child-budget").unwrap();
        let mut script = (0..4)
            .map(|turn| {
                FakeProvider::tool_turn(
                    (0..4)
                        .map(|call| {
                            let id = format!("read-{turn}-{call}");
                            CallCandidate::new(&id, &id, "host_read", "{}").unwrap()
                        })
                        .collect(),
                )
            })
            .collect::<Vec<_>>();
        script.push(FakeProvider::stop_turn("child completed"));
        let tools = vec![ToolRegistration::read(Arc::new(FakeTool::succeeding(
            "host_read",
            nxa_core::M0_REVISION,
        )))];
        runtime
            .start_exploration(
                &parent,
                job.clone(),
                "read project files",
                Arc::new(FakeProvider::new(script)),
                tools,
            )
            .await
            .unwrap();
        let crate::ExplorationWait::Finished(result) =
            runtime.await_exploration(&parent, &job).await
        else {
            panic!("expected exploration result");
        };
        assert_eq!(result.outcome, expected, "{turns} turns, {calls} calls");
    }
}
#[test]
fn explorations_overlap_and_deliver_out_of_order_once_to_their_parent() {
    let (runtime, _streams) = Runtime::new(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        Arc::new(NoopProvider),
        Vec::new(),
    );
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    executor.block_on(async {
        let parent = RunId::new("parent-exploration").unwrap();
        let unrelated = RunId::new("unrelated-run").unwrap();
        runtime.shared.state.lock().await.active = Some(active_for(&parent));
        let (tx, mut started) = mpsc::unbounded_channel();
        let gated = |name| {
            let (release, rx) = std::sync::mpsc::channel();
            (
                release,
                Arc::new(GatedExplorationProvider {
                    name,
                    started: tx.clone(),
                    release: StdMutex::new(rx),
                }),
            )
        };
        let a = RequestId::new("job-a").unwrap();
        let b = RequestId::new("job-b").unwrap();
        let c = RequestId::new("job-c").unwrap();
        let (release_a, provider_a) = gated("answer-a");
        let (release_b, provider_b) = gated("answer-b");
        let (release_c, provider_c) = gated("answer-c");
        runtime
            .start_exploration(&parent, a.clone(), "explore a", provider_a, vec![])
            .await
            .unwrap();
        runtime
            .start_exploration(&parent, b.clone(), "explore b", provider_b, vec![])
            .await
            .unwrap();
        assert!(
            runtime
                .start_exploration(
                    &parent,
                    a.clone(),
                    "duplicate",
                    Arc::new(NoopProvider),
                    vec![]
                )
                .await
                .is_err()
        );
        let first = tokio::time::timeout(Duration::from_secs(3), started.recv())
            .await
            .unwrap()
            .unwrap();
        let second = tokio::time::timeout(Duration::from_secs(3), started.recv())
            .await
            .unwrap()
            .unwrap();
        assert_ne!(first, second);
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let a_preview = runtime.exploration_preview(&parent, &a).await.unwrap();
                let b_preview = runtime.exploration_preview(&parent, &b).await.unwrap();
                assert!(a_preview.status.is_none() && b_preview.status.is_none());
                if a_preview.text == "answer-a" && b_preview.text == "answer-b" {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("both previews publish before either child is released");
        assert!(runtime.exploration_preview(&unrelated, &b).await.is_none());
        runtime
            .start_exploration(&parent, c.clone(), "explore c", provider_c, vec![])
            .await
            .unwrap();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(3), started.recv())
                .await
                .unwrap(),
            Some("answer-c")
        );
        assert_eq!(
            runtime.await_exploration(&unrelated, &b).await,
            crate::ExplorationWait::Unknown
        );
        assert!(!runtime.stop_exploration(&unrelated, &c));
        assert!(runtime.stop_exploration(&parent, &c));
        assert!(!runtime.stop_exploration(&parent, &c));
        let stopped = runtime.exploration_preview(&parent, &c).await.unwrap();
        assert_eq!(
            stopped.status,
            Some(nxa_core::provider::ChildStatus::Cancelled)
        );
        assert!(stopped.text.is_empty());
        assert_eq!(
            runtime.await_exploration(&parent, &c).await,
            crate::ExplorationWait::ParentStopped
        );
        assert!(
            runtime
                .exploration_preview(&parent, &a)
                .await
                .unwrap()
                .status
                .is_none()
        );
        release_b.send(()).unwrap();
        let crate::ExplorationWait::Finished(result) = runtime.await_exploration(&parent, &b).await
        else {
            panic!("expected exploration result");
        };
        assert_eq!(result.outcome, RunOutcome::Completed);
        assert_eq!(result.text, "answer-b");
        assert!(!runtime.stop_exploration(&parent, &b));
        let preview = runtime.exploration_preview(&parent, &b).await.unwrap();
        assert_eq!(preview.text, result.text);
        assert_eq!(preview.status, Some(result.status()));
        assert_eq!(
            runtime.await_exploration(&parent, &b).await,
            crate::ExplorationWait::Collected
        );
        runtime
            .cancel(CancelCommand {
                request: RequestId::new("cancel-parent").unwrap(),
                run: parent.clone(),
            })
            .await;
        assert_eq!(
            runtime.await_exploration(&parent, &a).await,
            crate::ExplorationWait::ParentStopped
        );
        assert_eq!(
            runtime.await_exploration(&parent, &c).await,
            crate::ExplorationWait::ParentStopped
        );
        release_a.send(()).unwrap();
        release_c.send(()).unwrap();
    });
}
#[test]
fn text_helpers_ignore_a_stale_run_identity() {
    let (shared, mut data) = shared_with_data();
    let run = RunId::new("run-live").expect("valid run id");
    let stale = RunId::new("run-stale").expect("valid run id");
    let mut active = active_for(&run);

    buffer_text(
        &shared,
        &mut active,
        &stale,
        fragment("turn-1", "item-0", "stale"),
    );
    assert!(active.pending_text.is_none());
    emit_data(
        &shared,
        &mut active,
        &stale,
        EventPayload::ToolCallPreview {
            item_key: "item-0".to_owned(),
        },
    );
    assert!(drain(&mut data).is_empty());
    assert_eq!(active.next_seq, 0);

    buffer_text(
        &shared,
        &mut active,
        &run,
        fragment("turn-1", "item-0", "live"),
    );
    emit_data(
        &shared,
        &mut active,
        &stale,
        EventPayload::ToolCallPreview {
            item_key: "item-0".to_owned(),
        },
    );
    assert_eq!(
        active.pending_text.as_ref().expect("pending").text,
        "live",
        "a refused stale emit must not flush the live pending fragment"
    );
    assert!(drain(&mut data).is_empty());
    assert_eq!(active.next_seq, 0);
}
