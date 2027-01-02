use super::*;

#[tokio::test]
async fn summary_worker_uses_existing_cancellation_deadline_and_quarantine_lifecycle() {
    for cancelled in [true, false] {
        let started = Arc::new(Notify::new());
        let (release, blocked) = std::sync::mpsc::channel();
        let (runtime, _streams) = Runtime::new(
            RuntimeConfig {
                limits: Limits::m0_test(),
                policy: Policy::m0_test(),
                has_approval_handler: false,
            },
            Arc::new(BlockedSummary {
                started: started.clone(),
                release: StdMutex::new(blocked),
            }),
            Vec::new(),
        );
        let mut active = loaded_history(ContextCompactionStrategy::Summarize);
        if !cancelled {
            active.deadline = StdInstant::now() + Duration::from_millis(100);
        }
        let original = active.conversation.clone();
        let run = active.run.clone();
        let token = active.token.clone();
        let wake = active.wake.clone();
        runtime.shared.state.lock().await.active = Some(active);
        let driver_runtime = runtime.clone();
        let driver_run = run.clone();
        let driver =
            tokio::spawn(async move { driver_runtime.on_calling_model(&driver_run).await });
        tokio::time::timeout(Duration::from_secs(2), started.notified())
            .await
            .expect("summary started");
        if cancelled {
            token.cancel();
            wake.notify_one();
        }
        let terminal = tokio::time::timeout(Duration::from_secs(2), driver)
            .await
            .expect("prompt termination")
            .expect("driver joined")
            .expect_err("terminal");
        assert_eq!(
            terminal.outcome,
            if cancelled {
                RunOutcome::Cancelled
            } else {
                RunOutcome::LimitReached
            }
        );
        {
            let state = runtime.shared.state.lock().await;
            let active = state.active.as_ref().expect("active");
            assert_eq!(active.conversation, original);
            assert!(active.derived_memory.is_none());
            assert_eq!(active.turns_used, 1);
            assert_eq!(state.quarantine.len(), 1, "late provider is still owned");
        }
        release.send(()).expect("release provider");
        tokio::time::timeout(Duration::from_secs(2), async {
            while !runtime.shared.state.lock().await.quarantine.is_empty() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("quarantine clears only after termination");
    }
}
#[tokio::test]
async fn background_pre_summary_is_opt_in_held_and_swapped_at_trigger() {
    let directory = std::env::temp_dir().join(format!(
        "nxa-runtime-background-summary-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
    ));
    let provider = Arc::new(ImmediateHeldSummaryProvider::default());
    let store = open_test_session_store(&directory);
    let (runtime, _streams) = Runtime::try_new_with_session_store(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        provider.clone(),
        Vec::new(),
        ModelInstructions::default(),
        store,
    )
    .expect("runtime with store");
    let active = background_test_active();
    let original = active.conversation.clone();
    let run = active.run.clone();
    runtime.shared.state.lock().await.active = Some(active);
    wait_for_completed_held(&runtime, &run).await;
    {
        let state = runtime.shared.state.lock().await;
        let active = state.active.as_ref().unwrap();
        assert_eq!(active.conversation, original);
        assert!(active.derived_memory.is_none());
        assert_eq!(active.turns_used, 1);
        assert!(active.pending_compaction.is_none());
    }
    // Appending a suffix keeps the held prefix valid and crosses threshold.
    {
        let mut state = runtime.shared.state.lock().await;
        let active = state.active.as_mut().unwrap();
        active
            .conversation
            .push(ModelContextItem::assistant_text("extra", "x".repeat(24_000)).unwrap());
    }
    drive_background_summary(&runtime, &run)
        .await
        .unwrap_or_else(|terminal| panic!("background summary failed: {:?}", terminal.error));
    let state = runtime.shared.state.lock().await;
    let active = state.active.as_ref().unwrap();
    assert_eq!(provider.summary_calls.load(Ordering::SeqCst), 1);
    assert_eq!(provider.task_calls.load(Ordering::SeqCst), 0);
    assert!(active.background_summary.is_none());
    assert_eq!(
        active.derived_memory.as_deref(),
        Some("Background held summary.")
    );
    assert_eq!(
        active.conversation.len(),
        2,
        "old exchanges replaced + suffix kept"
    );
    assert_eq!(
        active.conversation[0],
        ModelContextItem::user_text("current task").unwrap()
    );
    drop(state);
    drop(runtime);
    let _ = std::fs::remove_dir_all(directory);
}
#[tokio::test]
async fn background_summary_dispatch_rechecks_runtime_and_active_authority() {
    for use_active_authority in [false, true] {
        let directory = std::env::temp_dir().join(format!(
            "nxa-runtime-background-authority-{}-{}-{}",
            std::process::id(),
            use_active_authority as u8,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos(),
        ));
        let provider = Arc::new(ImmediateHeldSummaryProvider::default());
        let store = open_test_session_store(&directory);
        let (runtime, mut streams) = Runtime::try_new_with_session_store(
            RuntimeConfig {
                limits: Limits::m0_test(),
                policy: Policy::m0_test(),
                has_approval_handler: false,
            },
            provider.clone(),
            Vec::new(),
            ModelInstructions::default(),
            store,
        )
        .expect("runtime with store");
        let live = Arc::new(AtomicBool::new(false));
        let check = live.clone();
        let runtime = if use_active_authority {
            runtime
        } else {
            runtime.with_authority(move || check.load(Ordering::SeqCst))
        };
        let mut active = background_test_active();
        if use_active_authority {
            let check = live.clone();
            let authority: AuthorityCheck = Arc::new(move || check.load(Ordering::SeqCst));
            active.authority = Some(authority);
        } else {
            active.authority = runtime.authority.clone();
        }
        let original = active.conversation.clone();
        let run = active.run.clone();
        runtime.shared.state.lock().await.active = Some(active);
        let terminal = drive_background_summary(&runtime, &run)
            .await
            .expect_err("revoked dispatch must refuse");
        assert_eq!(terminal.outcome, RunOutcome::Refused);
        assert_eq!(provider.summary_calls.load(Ordering::SeqCst), 0);
        {
            let state = runtime.shared.state.lock().await;
            let active = state.active.as_ref().expect("active run");
            assert_eq!(active.conversation, original);
            assert!(active.derived_memory.is_none());
            assert!(active.background_summary.is_none());
            assert_eq!(active.turns_used, 0);
        }
        while let Ok(event) = streams.control.try_recv() {
            assert!(!matches!(
                event.payload(),
                EventPayload::ModelRequestStarted { .. }
                    | EventPayload::ModelRequestFinished { .. }
            ));
        }
        drop(runtime);
        let _ = std::fs::remove_dir_all(directory);
    }
}
#[tokio::test]
async fn background_summary_ingestion_refuses_revoked_late_result_and_settles() {
    let directory = std::env::temp_dir().join(format!(
        "nxa-runtime-background-ingest-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
    ));
    let (release, blocked) = std::sync::mpsc::channel();
    let started = Arc::new(Notify::new());
    let provider = Arc::new(BlockedSummary {
        started: started.clone(),
        release: StdMutex::new(blocked),
    });
    let store = open_test_session_store(&directory);
    let (runtime, mut streams) = Runtime::try_new_with_session_store(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        provider,
        Vec::new(),
        ModelInstructions::default(),
        store,
    )
    .expect("runtime with store");
    let live = Arc::new(AtomicBool::new(true));
    let check = live.clone();
    let runtime = runtime.with_authority(move || check.load(Ordering::SeqCst));
    let mut active = background_test_active();
    active.authority = runtime.authority.clone();
    let original = active.conversation.clone();
    let run = active.run.clone();
    runtime.shared.state.lock().await.active = Some(active);
    drive_background_summary(&runtime, &run)
        .await
        .unwrap_or_else(|terminal| panic!("background summary refused: {:?}", terminal.outcome));
    tokio::time::timeout(Duration::from_secs(2), started.notified())
        .await
        .expect("background provider started");
    live.store(false, Ordering::SeqCst);
    release.send(()).expect("release provider");
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let done = {
                let state = runtime.shared.state.lock().await;
                state
                    .active
                    .as_ref()
                    .and_then(|active| active.background_summary.as_ref())
                    .and_then(|held| held.handle.as_ref())
                    .is_some_and(|handle| handle.is_finished())
            };
            if done {
                break;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("provider result finished");
    let terminal = drive_background_summary(&runtime, &run)
        .await
        .expect_err("revoked late summary must be refused");
    assert_eq!(terminal.outcome, RunOutcome::Refused);
    {
        let state = runtime.shared.state.lock().await;
        let active = state.active.as_ref().expect("active run");
        assert!(active.background_summary.is_none());
        assert_eq!(active.conversation, original);
        assert!(active.derived_memory.is_none());
        assert_eq!(active.turns_used, 1);
        assert!(state.quarantine.is_empty());
    }
    let mut started_events = 0;
    let mut finished_events = 0;
    while let Ok(event) = streams.control.try_recv() {
        match event.payload() {
            EventPayload::ModelRequestStarted { .. } => started_events += 1,
            EventPayload::ModelRequestFinished { .. } => finished_events += 1,
            _ => {}
        }
    }
    assert_eq!(started_events, 1);
    assert_eq!(finished_events, 1);
    drop(runtime);
    let _ = std::fs::remove_dir_all(directory);
}
#[tokio::test]
async fn summary_map_dispatch_rechecks_runtime_and_active_authority() {
    for use_active_authority in [false, true] {
        let provider = Arc::new(ParallelMapProvider::default());
        let mut limits = Limits::m0_test();
        limits.max_model_turns_per_run = 5;
        let (runtime, mut streams) = Runtime::new(
            RuntimeConfig {
                limits,
                policy: Policy::m0_test(),
                has_approval_handler: false,
            },
            provider.clone(),
            Vec::new(),
        );
        let live = Arc::new(AtomicBool::new(false));
        let check = live.clone();
        let runtime = if use_active_authority {
            runtime
        } else {
            runtime.with_authority(move || check.load(Ordering::SeqCst))
        };
        let mut active = loaded_history(ContextCompactionStrategy::Summarize);
        active.conversation[1] =
            ModelContextItem::assistant_text("old-answer", "old source history ".repeat(410))
                .expect("answer");
        if use_active_authority {
            let check = live.clone();
            let authority: AuthorityCheck = Arc::new(move || check.load(Ordering::SeqCst));
            active.authority = Some(authority);
        } else {
            active.authority = runtime.authority.clone();
        }
        let run = active.run.clone();
        assert!(matches!(
            prepare_context_request_inner(&runtime.shared, &mut active, &turn()),
            Ok(PreparedContextRequest::SummaryMapPending)
        ));
        let original = active.conversation.clone();
        runtime.shared.state.lock().await.active = Some(active);
        let terminal = execute_summary_map_phase(&runtime, &run)
            .await
            .expect_err("revoked map dispatch must refuse");
        assert_eq!(terminal.outcome, RunOutcome::Refused);
        assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
        {
            let state = runtime.shared.state.lock().await;
            let active = state.active.as_ref().expect("active run");
            assert_eq!(active.conversation, original);
            assert!(active.derived_memory.is_none());
            assert_eq!(active.turns_used, 0);
            assert!(
                active
                    .pending_compaction
                    .as_ref()
                    .is_some_and(|stage| stage.summary_map)
            );
        }
        while let Ok(event) = streams.control.try_recv() {
            assert!(!matches!(
                event.payload(),
                EventPayload::ModelRequestStarted { .. }
                    | EventPayload::ModelRequestFinished { .. }
            ));
        }
    }
}
#[tokio::test]
async fn summary_map_ingestion_rechecks_authority_and_settles_requests() {
    let started = Arc::new(Notify::new());
    let release = Arc::new((StdMutex::new(false), std::sync::Condvar::new()));
    let mut limits = Limits::m0_test();
    limits.max_model_turns_per_run = 5;
    let (runtime, mut streams) = Runtime::new(
        RuntimeConfig {
            limits,
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        Arc::new(BlockedMapProvider {
            complete_first: false,
            started: started.clone(),
            release: release.clone(),
        }),
        Vec::new(),
    );
    let live = Arc::new(AtomicBool::new(true));
    let check = live.clone();
    let runtime = runtime.with_authority(move || check.load(Ordering::SeqCst));
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    active.conversation[1] =
        ModelContextItem::assistant_text("old-answer", "old source history ".repeat(410))
            .expect("answer");
    let run = active.run.clone();
    assert!(matches!(
        prepare_context_request_inner(&runtime.shared, &mut active, &turn()),
        Ok(PreparedContextRequest::SummaryMapPending)
    ));
    active.authority = runtime.authority.clone();
    let original = active.conversation.clone();
    runtime.shared.state.lock().await.active = Some(active);
    let driver_runtime = runtime.clone();
    let driver_run = run.clone();
    let worker =
        tokio::spawn(async move { execute_summary_map_phase(&driver_runtime, &driver_run).await });
    tokio::time::timeout(Duration::from_secs(2), started.notified())
        .await
        .expect("map worker started");
    live.store(false, Ordering::SeqCst);
    {
        let (lock, condvar) = &*release;
        *lock.lock().expect("map release lockable") = true;
        condvar.notify_all();
    }
    let terminal = tokio::time::timeout(Duration::from_secs(2), worker)
        .await
        .expect("map phase completes")
        .expect("map task joined")
        .expect_err("revoked map ingestion must refuse");
    assert_eq!(terminal.outcome, RunOutcome::Refused);
    tokio::time::timeout(Duration::from_secs(2), async {
        while !runtime.shared.state.lock().await.quarantine.is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("late map workers cleaned up");
    {
        let state = runtime.shared.state.lock().await;
        let active = state.active.as_ref().expect("active run");
        assert_eq!(active.conversation, original);
        assert!(active.derived_memory.is_none());
        assert_eq!(active.turns_used, 2);
        assert!(
            active
                .pending_compaction
                .as_ref()
                .is_some_and(|stage| stage.summary_map)
        );
    }
    let mut started_events = 0;
    let mut finished_events = 0;
    while let Ok(event) = streams.control.try_recv() {
        match event.payload() {
            EventPayload::ModelRequestStarted { .. } => started_events += 1,
            EventPayload::ModelRequestFinished { .. } => finished_events += 1,
            _ => {}
        }
    }
    assert_eq!(started_events, 2);
    assert_eq!(finished_events, 2);
}
#[tokio::test]
async fn held_background_summary_is_discarded_on_prefix_or_model_change() {
    let directory = std::env::temp_dir().join(format!(
        "nxa-runtime-background-summary-discard-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
    ));
    let provider = Arc::new(ImmediateHeldSummaryProvider::default());
    let store = open_test_session_store(&directory);
    let (runtime, _streams) = Runtime::try_new_with_session_store(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        provider.clone(),
        Vec::new(),
        ModelInstructions::default(),
        store,
    )
    .expect("runtime with store");
    let active = background_test_active();
    let mut original = active.conversation.clone();
    let run = active.run.clone();
    runtime.shared.state.lock().await.active = Some(active);
    wait_for_completed_held(&runtime, &run).await;
    {
        let mut state = runtime.shared.state.lock().await;
        let active = state.active.as_mut().unwrap();
        active.conversation[0] = ModelContextItem::user_text("changed prefix").unwrap();
        active.profile = "switched-model".into();
        original[0] = ModelContextItem::user_text("changed prefix").unwrap();
    }
    drive_background_summary(&runtime, &run)
        .await
        .unwrap_or_else(|terminal| panic!("background summary failed: {:?}", terminal.error));
    wait_for_completed_held(&runtime, &run).await;
    let state = runtime.shared.state.lock().await;
    let active = state.active.as_ref().unwrap();
    assert_eq!(
        provider.summary_calls.load(Ordering::SeqCst),
        2,
        "stale held summary was discarded and a fresh pre-summary started"
    );
    assert!(
        active
            .background_summary
            .as_ref()
            .is_some_and(|held| held.handle.is_none() && held.completed_summary.is_some()),
        "a fresh held summary exists, not the discarded one swapped in"
    );
    assert!(active.derived_memory.is_none());
    assert_eq!(active.conversation, original);
    drop(state);
    drop(runtime);
    let _ = std::fs::remove_dir_all(directory);
}
#[tokio::test]
async fn steering_arriving_during_parallel_map_survives_summary_commit() {
    let started = Arc::new(Notify::new());
    let release = Arc::new((StdMutex::new(false), std::sync::Condvar::new()));
    let mut limits = Limits::m0_test();
    limits.max_model_turns_per_run = 5;
    let (runtime, _streams) = Runtime::new(
        RuntimeConfig {
            limits,
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        Arc::new(BlockedMapProvider {
            complete_first: false,
            started: started.clone(),
            release: release.clone(),
        }),
        Vec::new(),
    );
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    active.conversation[1] =
        ModelContextItem::assistant_text("old-answer", "old source history ".repeat(410)).unwrap();
    let run = active.run.clone();
    runtime.shared.state.lock().await.active = Some(active);
    let driver = runtime.clone();
    let driver_run = run.clone();
    let worker = tokio::spawn(async move { driver.on_calling_model(&driver_run).await });
    tokio::time::timeout(Duration::from_secs(2), started.notified())
        .await
        .expect("map worker started");
    let receipt = runtime
        .steer(
            &run,
            RequestId::new("steer-during-summary").unwrap(),
            "do not overwrite the file",
        )
        .await
        .expect("steer accepted while map is in flight");
    {
        let (lock, condvar) = &*release;
        *lock.lock().unwrap() = true;
        condvar.notify_all();
    }
    let outcome = tokio::time::timeout(Duration::from_secs(2), worker)
        .await
        .expect("summary and steering complete")
        .expect("driver joined");
    match outcome {
        Ok(RunState::CallingModel) => {}
        Ok(other) => panic!("unexpected run state: {other:?}"),
        Err(terminal) => panic!("summary and steering failed: {:?}", terminal.error),
    }
    runtime
        .deliver_steering(&run)
        .await
        .unwrap_or_else(|terminal| panic!("steering delivery failed: {:?}", terminal.error));
    let state = runtime.shared.state.lock().await;
    let active = state.active.as_ref().unwrap();
    assert!(active.derived_memory.is_some());
    assert!(receipt.consumed());
    assert!(
        active
            .conversation
            .contains(&ModelContextItem::user_text("do not overwrite the file").unwrap()),
        "consumed steering disappeared: {:?}",
        active.conversation
    );
}
#[tokio::test]
async fn parallel_map_retries_keep_original_source_order() {
    let provider = Arc::new(RetryingMapProvider {
        first_attempts: AtomicUsize::new(0),
        map_calls: AtomicUsize::new(0),
    });
    let mut limits = Limits::m0_test();
    limits.max_model_turns_per_run = 8;
    let (runtime, _streams) = Runtime::new(
        RuntimeConfig {
            limits,
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        provider.clone(),
        Vec::new(),
    );
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    active.conversation[1] =
        ModelContextItem::assistant_text("old-answer", "old source history ".repeat(410)).unwrap();
    let run = active.run.clone();
    assert!(matches!(
        prepare_context_request_inner(&runtime.shared, &mut active, &turn()),
        Ok(PreparedContextRequest::SummaryMapPending)
    ));
    assert_eq!(
        active
            .pending_compaction
            .as_ref()
            .unwrap()
            .summary_chunks
            .len(),
        2
    );
    runtime.shared.state.lock().await.active = Some(active);
    execute_summary_map_phase(&runtime, &run)
        .await
        .unwrap_or_else(|terminal| panic!("map failed: {:?}", terminal.error));
    let state = runtime.shared.state.lock().await;
    let reduction = &state
        .active
        .as_ref()
        .unwrap()
        .pending_compaction
        .as_ref()
        .unwrap()
        .summary_chunks[0];
    assert_eq!(provider.first_attempts.load(Ordering::SeqCst), 2);
    assert!(provider.map_calls.load(Ordering::SeqCst) >= 3);
    let first = reduction.find("CHUNK-ONE").expect("first summary present");
    let second = reduction.find("CHUNK-TWO").expect("second summary present");
    assert!(
        first < second,
        "retried first chunk was reordered: {reduction}"
    );
}
#[tokio::test]
async fn parallel_map_retry_requires_reserved_reduction_and_task_turns() {
    let provider = Arc::new(RetryingMapProvider {
        first_attempts: AtomicUsize::new(0),
        map_calls: AtomicUsize::new(0),
    });
    let mut limits = Limits::m0_test();
    // Two map calls, one reduction, and one task call already fill this
    // budget; a retry must fail before another provider invocation.
    limits.max_model_turns_per_run = 4;
    let (runtime, _streams) = Runtime::new(
        RuntimeConfig {
            limits,
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        provider.clone(),
        Vec::new(),
    );
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    active.conversation[1] =
        ModelContextItem::assistant_text("old-answer", "old source history ".repeat(410)).unwrap();
    let run = active.run.clone();
    assert!(matches!(
        prepare_context_request_inner(&runtime.shared, &mut active, &turn()),
        Ok(PreparedContextRequest::SummaryMapPending)
    ));
    runtime.shared.state.lock().await.active = Some(active);
    let terminal = match execute_summary_map_phase(&runtime, &run).await {
        Ok(()) => panic!("retry beyond the reserved turn budget must fail"),
        Err(terminal) => terminal,
    };
    assert_eq!(terminal.outcome, RunOutcome::LimitReached);
    assert_eq!(provider.first_attempts.load(Ordering::SeqCst), 1);
    assert_eq!(
        provider.map_calls.load(Ordering::SeqCst),
        2,
        "the retry was never dispatched after reserving reduce and task turns"
    );
}
#[tokio::test]
async fn finished_quarantine_group_preserves_other_provider_workers() {
    let (runtime, _streams) = Runtime::new(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        Arc::new(SummaryRouteProvider::default()),
        Vec::new(),
    );
    let run = context_run().run;
    let release = Arc::new(Notify::new());
    let first_release = release.clone();
    let first = tokio::spawn(async move {
        first_release.notified().await;
        Vec::new()
    });
    runtime.quarantine_provider(&run, first).await;
    runtime
        .quarantine_provider(&run, tokio::spawn(async { Vec::new() }))
        .await;
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if runtime.shared.state.lock().await.quarantine.len() == 1 {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("finished group released only its own quarantine");
    assert_eq!(runtime.shared.state.lock().await.quarantine.len(), 1);
    release.notify_one();
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if runtime.shared.state.lock().await.quarantine.is_empty() {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("last blocking group released after exit");
    assert!(runtime.shared.state.lock().await.quarantine.is_empty());
}
#[tokio::test]
async fn completed_background_summary_is_not_finished_again_at_run_end() {
    let directory = std::env::temp_dir().join(format!(
        "nxa-runtime-background-finished-once-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
    ));
    let provider = Arc::new(ImmediateHeldSummaryProvider::default());
    let store = open_test_session_store(&directory);
    let (runtime, mut streams) = Runtime::try_new_with_session_store(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        provider.clone(),
        Vec::new(),
        ModelInstructions::default(),
        store,
    )
    .expect("runtime with store");
    let active = background_test_active();
    let run = active.run.clone();
    runtime.shared.state.lock().await.active = Some(active);
    wait_for_completed_held(&runtime, &run).await;
    let mut finished_before = 0usize;
    while let Ok(event) = streams.control.try_recv() {
        if matches!(event.payload(), EventPayload::ModelRequestFinished { .. }) {
            finished_before += 1;
        }
    }
    assert_eq!(finished_before, 1, "held summary completion emitted once");
    runtime.finish_run(&run, RunOutcome::Completed, None).await;
    let mut finished_after = 0usize;
    while let Ok(event) = streams.control.try_recv() {
        if matches!(event.payload(), EventPayload::ModelRequestFinished { .. }) {
            finished_after += 1;
        }
    }
    assert_eq!(
        finished_after, 0,
        "run finalization must not emit a duplicate failed completion"
    );
    drop(runtime);
    let _ = std::fs::remove_dir_all(directory);
}
#[tokio::test]
async fn held_background_summary_is_discarded_after_opaque_continuation() {
    let (mut shared, _data) = shared_with_data();
    let directory = attach_archive(&mut shared, "held-continuation");
    let (harness, _streams) = Runtime::new(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        Arc::new(ImmediateHeldSummaryProvider::default()),
        Vec::new(),
    );
    let runtime = Runtime {
        shared,
        provider_override: Some(harness.provider().clone()),
        observer: None,
        decision_provider: None,
        hooks: Arc::default(),
        hook_reports: None,
        task_hooks: Arc::default(),
        context_source: None,
        constraints: None,
        authority: None,
    };
    let active = background_test_active();
    let run = active.run.clone();
    runtime.shared.state.lock().await.active = Some(active);
    wait_for_completed_held(&runtime, &run).await;
    let before = {
        let mut state = runtime.shared.state.lock().await;
        let active = state.active.as_mut().unwrap();
        active.continuation =
            Some(ContinuationData::new("test-adapter", "profile", b"opaque".to_vec()).unwrap());
        active
            .conversation
            .push(ModelContextItem::assistant_text("extra", "x".repeat(24_000)).unwrap());
        active.conversation.clone()
    };
    drive_background_summary(&runtime, &run)
        .await
        .unwrap_or_else(|terminal| panic!("background drive failed: {:?}", terminal.error));
    let state = runtime.shared.state.lock().await;
    let active = state.active.as_ref().unwrap();
    assert!(active.continuation.is_some());
    assert_eq!(active.conversation, before);
    assert!(active.derived_memory.is_none());
    assert!(active.background_summary.is_none());
    drop(state);
    drop(runtime);
    let _ = std::fs::remove_dir_all(directory);
}
#[tokio::test]
async fn multi_chunk_summary_runs_bounded_parallel_map_then_reduction() {
    let provider = Arc::new(ParallelMapProvider::default());
    let mut limits = Limits::m0_test();
    limits.max_model_turns_per_run = 5;
    let (runtime, mut streams) = Runtime::new(
        RuntimeConfig {
            limits,
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        provider.clone(),
        Vec::new(),
    );
    let capture = BudgetCapture::default();
    *runtime.shared.diagnostic_writer.lock().unwrap() = Some(Box::new(capture.clone()));
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    active.conversation[1] =
        ModelContextItem::assistant_text("old-answer", "old source history ".repeat(410))
            .expect("answer");
    let run = active.run.clone();
    runtime.shared.state.lock().await.active = Some(active);
    assert_eq!(
        runtime
            .on_calling_model(&run)
            .await
            .unwrap_or_else(|terminal| panic!("summary failed: {:?}", terminal.error)),
        RunState::CallingModel
    );
    let state = runtime.shared.state.lock().await;
    let active = state.active.as_ref().unwrap();
    assert_eq!(active.turns_used, 3);
    assert_eq!(provider.calls.load(Ordering::SeqCst), 3);
    let log = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
    let mut checked = 0;
    while let Ok(event) = streams.control.try_recv() {
        if let EventPayload::ModelRequestStarted {
            turn,
            estimated_input_tokens: Some(estimate),
            estimate_scale_millis,
            ..
        } = event.payload()
        {
            let line = log
                .lines()
                .find(|line| {
                    line.contains("provider usage telemetry")
                        && line.contains(&format!("turn={} ", turn.as_str()))
                })
                .unwrap();
            assert!(line.contains(&format!("estimated_input_tokens={estimate} estimate_scale_millis={estimate_scale_millis} ")), "{line}");
            checked += 1;
        }
    }
    assert_eq!(checked, 3);
    assert_eq!(
        provider.max_active.load(Ordering::SeqCst),
        2,
        "map chunks run under the bounded concurrency limit"
    );
    assert!(active.pending_compaction.is_none());
    assert_eq!(
        active.derived_memory.as_deref(),
        Some("Reduced checkpoint.")
    );
    assert!(active.conversation.iter().all(|item| !matches!(
        item,
        ModelContextItem::AssistantText { text, .. }
            if text.as_str().contains("old source history")
    )));
}
#[tokio::test]
async fn cancelled_parallel_map_quarantines_workers_without_committing() {
    interrupt_map(false, false).await;
}
#[test]
fn cancelled_map_settles_already_completed_sibling() {
    // With one blocking worker, the second chunk cannot signal until
    // the first chunk has returned its final usage.
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()
        .unwrap();
    executor.block_on(interrupt_map(true, false));
    executor.block_on(interrupt_map(true, true));
}
#[tokio::test]
async fn failed_parallel_map_still_settles_completed_siblings() {
    let (runtime, mut streams) = Runtime::new(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        Arc::new(PartialFailureMapProvider),
        Vec::new(),
    );
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    active.conversation[1] =
        ModelContextItem::assistant_text("old-answer", "old source history ".repeat(410)).unwrap();
    let run = active.run.clone();
    assert!(matches!(
        prepare_context_request_inner(&runtime.shared, &mut active, &turn()),
        Ok(PreparedContextRequest::SummaryMapPending)
    ));
    runtime.shared.state.lock().await.active = Some(active);
    let terminal = match execute_summary_map_phase(&runtime, &run).await {
        Ok(()) => panic!("failing sibling must abort the map phase"),
        Err(terminal) => terminal,
    };
    assert_eq!(terminal.outcome, RunOutcome::Failed);
    let mut finished = 0usize;
    let mut final_usage = 0usize;
    while let Ok(event) = streams.control.try_recv() {
        match event.payload() {
            EventPayload::ModelRequestFinished { .. } => finished += 1,
            EventPayload::UsageUpdated(usage) if usage.finality() == UsageFinality::Final => {
                final_usage += 1;
            }
            _ => {}
        }
    }
    assert_eq!(finished, 2, "both sibling requests must publish completion");
    assert_eq!(
        final_usage, 1,
        "the successful sibling's final usage must still be published"
    );
}
#[tokio::test]
async fn failed_parallel_map_preserves_conversation_and_memory() {
    let mut limits = Limits::m0_test();
    limits.max_model_turns_per_run = 5;
    let (runtime, _streams) = Runtime::new(
        RuntimeConfig {
            limits,
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        Arc::new(FailingMapProvider),
        Vec::new(),
    );
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    active.conversation[1] =
        ModelContextItem::assistant_text("old-answer", "old source history ".repeat(410))
            .expect("answer");
    active.derived_memory = Some("Previous retained memory.".into());
    let original = active.conversation.clone();
    let run = active.run.clone();
    runtime.shared.state.lock().await.active = Some(active);
    assert!(
        runtime.on_calling_model(&run).await.is_err(),
        "a failed map chunk aborts the summary"
    );
    let state = runtime.shared.state.lock().await;
    let active = state.active.as_ref().unwrap();
    assert!(active.pending_compaction.is_none());
    assert_eq!(active.conversation, original);
    assert_eq!(
        active.derived_memory.as_deref(),
        Some("Previous retained memory.")
    );
    assert!(state.quarantine.is_empty());
}
#[tokio::test]
async fn summary_map_reduce_recovers_access_failures_and_commits_atomically() {
    let provider = Arc::new(Scripted {
        requests: StdMutex::new(Vec::new()),
        script: StdMutex::new(
            vec![
                vec![ProviderEvent::Failed(
                    AgentError::new(
                        ErrorCategory::Authentication,
                        "access unavailable",
                        nxa_core::RetryGuidance::RetryAfterBackoff,
                    )
                    .unwrap(),
                )],
                vec![
                    ProviderEvent::TextDelta {
                        item_key: "discarded-summary".into(),
                        text: "private unaccepted summary".into(),
                    },
                    ProviderEvent::Usage(Usage::new(Some(12), Some(3), UsageFinality::Provisional)),
                    ProviderEvent::Usage(Usage::new(Some(12), Some(4), UsageFinality::Final)),
                    ProviderEvent::ToolCallReady(
                        CallCandidate::new("discarded-call", "discarded-ref", "unregistered", "{}")
                            .unwrap(),
                    ),
                    ProviderEvent::Failed(
                        AgentError::new(
                            ErrorCategory::RateLimited,
                            "access unavailable",
                            nxa_core::RetryGuidance::RetryAfterBackoff,
                        )
                        .unwrap(),
                    ),
                ],
                stop("Map checkpoint one."),
                stop("Map checkpoint two."),
                stop("Combined reduction checkpoint."),
            ]
            .into(),
        ),
    });
    let mut limits = Limits::m0_test();
    limits.max_model_turns_per_run = 5;
    let (runtime, mut streams) = Runtime::new(
        RuntimeConfig {
            limits,
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        provider.clone(),
        Vec::new(),
    );
    let mut active = loaded_history(ContextCompactionStrategy::Summarize);
    active.conversation[1] =
        ModelContextItem::assistant_text("old-answer", "old source history ".repeat(410))
            .expect("answer");
    let original = active.conversation.clone();
    let run = active.run.clone();
    runtime.shared.state.lock().await.active = Some(active);
    assert!(matches!(
        runtime.on_calling_model(&run).await,
        Ok(RunState::CallingModel)
    ));
    {
        let state = runtime.shared.state.lock().await;
        let active = state.active.as_ref().unwrap();
        assert_eq!(
            active.turns_used, 3,
            "two mapped chunks plus one final reduction"
        );
        assert!(active.pending_compaction.is_none());
        assert_eq!(
            active.derived_memory.as_deref(),
            Some("Combined reduction checkpoint.")
        );
        assert_eq!(active.conversation, original[2..].to_vec());
        assert!(state.quarantine.is_empty());
        assert_eq!(active.access_failure_attempts, 0);
        assert_eq!(active.calls_used, 0);
        assert!(active.queue.is_empty());
        assert!(
            !active
                .derived_memory
                .as_ref()
                .unwrap()
                .contains("private unaccepted")
        );
    }
    let mut failed_usage_recorded = false;
    let mut started = Vec::new();
    let mut finished = Vec::new();
    while let Ok(event) = streams.control.try_recv() {
        match event.payload() {
            EventPayload::ModelRequestStarted { turn, .. } => started.push(turn.clone()),
            EventPayload::ModelRequestFinished { turn, .. } => finished.push(turn.clone()),
            _ => {}
        }
        if let EventPayload::UsageUpdated(usage) = event.payload() {
            failed_usage_recorded |=
                usage.input_tokens() == Some(12) && usage.output_tokens() == Some(4);
        }
    }
    assert!(
        failed_usage_recorded,
        "failed summary attempt usage remains accounted"
    );
    assert_eq!(started.len(), 5);
    assert_eq!(
        started, finished,
        "each invocation has paired lifecycle events"
    );
    assert_eq!(started.iter().collect::<HashSet<_>>().len(), 5);
    assert!(
        streams.data.try_recv().is_err(),
        "partial summary text never becomes answer text"
    );
    let requests = provider.requests.lock().unwrap();
    assert_eq!(requests.len(), 5);
    assert!(requests.iter().all(|request| {
        request.instructions().agent() == SUMMARY_PROMPT && request.tool_definitions().is_empty()
    }));
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.conversation().iter().any(|item| matches!(
                item,
                ModelContextItem::UserText(text)
                    if text.as_str().contains("Historical chunk 1 checkpoint")
            )))
            .count(),
        1,
        "one final reduction merges mapped checkpoints"
    );
}
#[tokio::test]
async fn incremental_summary_lifecycle_keeps_memory_session_local_and_never_publishes_it_as_answer()
{
    let provider = Arc::new(Scripted {
        requests: StdMutex::new(Vec::new()),
        script: StdMutex::new(
            vec![
                stop(&"old source history ".repeat(300)),
                stop("Derived memory: earlier work."),
                stop("answer"),
                stop("followup"),
                stop("unrelated"),
            ]
            .into(),
        ),
    });
    let (runtime, mut streams) = Runtime::new(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        provider.clone(),
        Vec::new(),
    );
    submit_and_finish(&runtime, &mut streams, "session-a", "old-task").await;
    let events = submit_and_finish(&runtime, &mut streams, "session-a", "current-task").await;
    let text: String = events
        .iter()
        .filter_map(|event| match event.payload() {
            EventPayload::AssistantTextDelta(text) => Some(text.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        text, "answer",
        "derived summary is not a user-facing answer"
    );
    assert!(events.iter().any(|event| matches!(
        event.payload(),
        EventPayload::ContextReduced {
            method: nxa_core::ContextReductionMethod::Summarize,
            removed_items: 2,
            ..
        }
    )));
    let purposes: Vec<_> = events
        .iter()
        .filter_map(|event| match event.payload() {
            EventPayload::ModelRequestStarted { purpose, .. } => Some(*purpose),
            _ => None,
        })
        .collect();
    assert_eq!(
        purposes,
        [
            nxa_core::ModelRequestPurpose::Summary,
            nxa_core::ModelRequestPurpose::Task,
        ]
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(
                event.payload(),
                EventPayload::ModelRequestFinished {
                    response_validated: true,
                    ..
                }
            ))
            .count(),
        2,
        "both the summary and task response were accepted"
    );
    submit_and_finish(&runtime, &mut streams, "session-a", "followup-task").await;
    submit_and_finish(&runtime, &mut streams, "session-b", "other-task").await;
    let requests = provider.requests.lock().expect("requests");
    assert_eq!(requests.len(), 5);
    for request in &requests[..4] {
        assert_eq!(request.session().unwrap().as_str(), "session-a");
    }
    assert_eq!(requests[4].session().unwrap().as_str(), "session-b");
    assert!(requests[1].tool_definitions().is_empty());
    for request in &requests[2..4] {
        assert!(request.conversation().iter().any(|item| matches!(item, ModelContextItem::AssistantText { text, .. } if text.as_str().contains("Derived memory: earlier work."))));
        assert!(!request.conversation().iter().any(|item| matches!(item, ModelContextItem::AssistantText { text, .. } if text.as_str().contains("old source history"))));
    }
    assert!(!requests[4].conversation().iter().any(|item| matches!(item, ModelContextItem::AssistantText { text, .. } if text.as_str().contains("Derived memory:"))));
}
