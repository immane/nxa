use super::*;
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

enum DecisionReply {
    Unavailable,
    Permit {
        consumed: Arc<AtomicUsize>,
        revoked: bool,
    },
    PermitRevoking {
        consumed: Arc<AtomicUsize>,
        live: Arc<AtomicBool>,
    },
    Pending {
        entered: tokio::sync::oneshot::Sender<()>,
        dropped: Arc<AtomicBool>,
    },
}

struct TestDecisionProvider {
    calls: AtomicUsize,
    reply: StdMutex<Option<DecisionReply>>,
}

impl TestDecisionProvider {
    fn new(reply: DecisionReply) -> Self {
        Self {
            calls: AtomicUsize::new(0),
            reply: StdMutex::new(Some(reply)),
        }
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

struct PendingDropGuard(Arc<AtomicBool>);

impl Drop for PendingDropGuard {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

impl DecisionProvider for TestDecisionProvider {
    fn request(
        &self,
        _session: &SessionId,
        _binding: &ApprovalBinding,
        _access: ToolAccess,
        _deadline: StdInstant,
    ) -> DecisionFuture {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let reply = self.reply.lock().expect("decision reply lock").take();
        match reply {
            Some(DecisionReply::Permit { consumed, revoked }) => Box::pin(async move {
                let permit: DispatchPermit = Box::new(move || {
                    consumed.fetch_add(1, Ordering::SeqCst);
                    !revoked
                });
                Some(permit)
            }),
            Some(DecisionReply::PermitRevoking { consumed, live }) => Box::pin(async move {
                let permit: DispatchPermit = Box::new(move || {
                    consumed.fetch_add(1, Ordering::SeqCst);
                    live.store(false, Ordering::SeqCst);
                    true
                });
                Some(permit)
            }),
            Some(DecisionReply::Pending { entered, dropped }) => Box::pin(async move {
                let _guard = PendingDropGuard(dropped);
                let _ = entered.send(());
                std::future::pending::<Option<DispatchPermit>>().await
            }),
            Some(DecisionReply::Unavailable) | None => Box::pin(async { None::<DispatchPermit> }),
        }
    }
}

fn write_script() -> Vec<Vec<ProviderEvent>> {
    vec![
        FakeProvider::tool_turn(vec![candidate("host_write", r#"{"path":"src"}"#)]),
        FakeProvider::stop_turn("done"),
    ]
}

fn decision_bed(
    script: Vec<Vec<ProviderEvent>>,
    decision: Arc<TestDecisionProvider>,
) -> (
    Runtime,
    mpsc::Receiver<RunEvent>,
    mpsc::Receiver<RunEvent>,
    Arc<FakeTool>,
    Arc<FakeTool>,
) {
    let bed = bed_with(script, quick_config(), Duration::ZERO);
    let Bed {
        runtime,
        data,
        control,
        provider: _model,
        read_tool,
        write_tool,
    } = bed;
    (
        runtime.with_decision_provider(decision),
        data,
        control,
        read_tool,
        write_tool,
    )
}

fn assert_denied_without_notice(collected: &Collected, message: &str) {
    assert!(tool_started_calls(collected).is_empty());
    let outcomes = tool_finished_map(collected);
    assert_eq!(outcomes.len(), 1);
    let outcome = outcomes.values().next().expect("tool outcome");
    assert_eq!(outcome.status(), ExecutionStatus::Denied);
    assert_eq!(outcome.effect(), EffectState::NotStarted);
    assert_eq!(outcome.content(), message);
    assert!(
        !collected
            .control
            .iter()
            .any(|event| matches!(event.payload(), EventPayload::ApprovalRequired(_)))
    );
}

#[test]
fn decision_provider_denial_is_unavailable_and_never_notifies_operator() {
    let provider = Arc::new(TestDecisionProvider::new(DecisionReply::Unavailable));
    let (runtime, mut data, mut control, _read, write) =
        decision_bed(write_script(), provider.clone());
    test_rt().block_on(async {
        assert_eq!(
            runtime.submit(submit_cmd("decision-denied")).await.reply(),
            CommandReply::Accepted
        );
        let (collected, finished) = collect_until_finished(&mut data, &mut control).await;
        assert_eq!(finished.outcome(), RunOutcome::Completed);
        assert_eq!(provider.calls(), 1);
        assert_eq!(write.executed.load(Ordering::SeqCst), 0);
        assert_denied_without_notice(&collected, "delegated approval denied or unavailable");
    });
}

#[test]
fn decision_provider_permit_is_consumed_once_for_dispatch() {
    let consumed = Arc::new(AtomicUsize::new(0));
    let provider = Arc::new(TestDecisionProvider::new(DecisionReply::Permit {
        consumed: consumed.clone(),
        revoked: false,
    }));
    let (runtime, mut data, mut control, _read, write) =
        decision_bed(write_script(), provider.clone());
    test_rt().block_on(async {
        assert_eq!(
            runtime.submit(submit_cmd("decision-permit")).await.reply(),
            CommandReply::Accepted
        );
        let (collected, finished) = collect_until_finished(&mut data, &mut control).await;
        assert_eq!(finished.outcome(), RunOutcome::Completed);
        assert_eq!(provider.calls(), 1);
        assert_eq!(consumed.load(Ordering::SeqCst), 1);
        assert_eq!(write.executed.load(Ordering::SeqCst), 1);
        assert_eq!(tool_started_calls(&collected).len(), 1);
        assert!(
            !collected
                .control
                .iter()
                .any(|event| matches!(event.payload(), EventPayload::ApprovalRequired(_)))
        );
    });
}

#[test]
fn decision_provider_revoked_at_consumption_blocks_dispatch() {
    let consumed = Arc::new(AtomicUsize::new(0));
    let provider = Arc::new(TestDecisionProvider::new(DecisionReply::Permit {
        consumed: consumed.clone(),
        revoked: true,
    }));
    let (runtime, mut data, mut control, _read, write) =
        decision_bed(write_script(), provider.clone());
    test_rt().block_on(async {
        assert_eq!(
            runtime.submit(submit_cmd("decision-revoked")).await.reply(),
            CommandReply::Accepted
        );
        let (collected, finished) = collect_until_finished(&mut data, &mut control).await;
        assert_eq!(finished.outcome(), RunOutcome::Completed);
        assert_eq!(provider.calls(), 1);
        assert_eq!(consumed.load(Ordering::SeqCst), 1);
        assert_eq!(write.executed.load(Ordering::SeqCst), 0);
        assert_denied_without_notice(&collected, "dispatch authority changed during persistence");
    });
}

#[test]
fn decision_provider_revoked_during_true_permit_consumption_blocks_dispatch() {
    let consumed = Arc::new(AtomicUsize::new(0));
    let live = Arc::new(AtomicBool::new(true));
    let provider = Arc::new(TestDecisionProvider::new(DecisionReply::PermitRevoking {
        consumed: consumed.clone(),
        live: live.clone(),
    }));
    let Bed {
        runtime,
        mut data,
        mut control,
        write_tool: write,
        ..
    } = bed_with(write_script(), quick_config(), Duration::ZERO);
    let authority = live.clone();
    let runtime = runtime
        .with_authority(move || authority.load(Ordering::SeqCst))
        .with_decision_provider(provider.clone());
    test_rt().block_on(async {
        assert_eq!(
            runtime
                .submit(submit_cmd("decision-revoke-true"))
                .await
                .reply(),
            CommandReply::Accepted
        );
        let (collected, finished) = collect_until_finished(&mut data, &mut control).await;
        assert_eq!(finished.outcome(), RunOutcome::Refused);
        assert_eq!(provider.calls(), 1);
        assert_eq!(consumed.load(Ordering::SeqCst), 1);
        assert!(!live.load(Ordering::SeqCst));
        assert_eq!(write.executed.load(Ordering::SeqCst), 0);
        assert_denied_without_notice(&collected, "dispatch authority changed during persistence");
    });
}

#[test]
fn revoked_while_waiting_for_a_blocking_worker_never_consumes_or_starts() {
    struct QueueBlocker {
        entered: StdMutex<Option<tokio::sync::oneshot::Sender<()>>>,
        release: StdMutex<Option<std::sync::mpsc::Receiver<()>>>,
        consumed: Arc<AtomicBool>,
    }
    impl DecisionProvider for QueueBlocker {
        fn request(
            &self,
            _: &SessionId,
            _: &ApprovalBinding,
            _: ToolAccess,
            _: StdInstant,
        ) -> DecisionFuture {
            let entered = self.entered.lock().unwrap().take().unwrap();
            let release = self.release.lock().unwrap().take().unwrap();
            let consumed = self.consumed.clone();
            Box::pin(async move {
                tokio::task::spawn_blocking(move || {
                    entered.send(()).unwrap();
                    release.recv_timeout(Duration::from_secs(5)).unwrap();
                });
                let permit: DispatchPermit = Box::new(move || {
                    consumed.store(true, Ordering::SeqCst);
                    true
                });
                Some(permit)
            })
        }
    }
    let (entered, waiting) = tokio::sync::oneshot::channel();
    let (release, blocked) = std::sync::mpsc::channel();
    let consumed = Arc::new(AtomicBool::new(false));
    let live = Arc::new(AtomicBool::new(true));
    let check = live.clone();
    let mut bed = bed_with(write_script(), quick_config(), Duration::ZERO);
    let runtime = bed
        .runtime
        .with_authority(move || check.load(Ordering::SeqCst))
        .with_decision_provider(Arc::new(QueueBlocker {
            entered: StdMutex::new(Some(entered)),
            release: StdMutex::new(Some(blocked)),
            consumed: consumed.clone(),
        }));
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()
        .unwrap()
        .block_on(async {
            assert_eq!(
                runtime.submit(submit_cmd("queued-revoke")).await.reply(),
                CommandReply::Accepted
            );
            tokio::time::timeout(Duration::from_secs(5), waiting)
                .await
                .unwrap()
                .unwrap();
            live.store(false, Ordering::SeqCst);
            release.send(()).unwrap();
            let (events, _) = collect_until_finished(&mut bed.data, &mut bed.control).await;
            assert!(!consumed.load(Ordering::SeqCst));
            assert!(tool_started_calls(&events).is_empty());
            assert_eq!(bed.write_tool.executed.load(Ordering::SeqCst), 0);
        });
}

#[test]
fn decision_provider_pending_request_is_cancelled_without_dispatch() {
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let dropped = Arc::new(AtomicBool::new(false));
    let provider = Arc::new(TestDecisionProvider::new(DecisionReply::Pending {
        entered: entered_tx,
        dropped: dropped.clone(),
    }));
    let (runtime, mut data, mut control, _read, write) =
        decision_bed(write_script(), provider.clone());
    test_rt().block_on(async {
        let submitted = runtime.submit(submit_cmd("decision-cancel")).await;
        assert_eq!(submitted.reply(), CommandReply::Accepted);
        let run = submitted.run().cloned().expect("run");
        tokio::time::timeout(Duration::from_secs(5), entered_rx)
            .await
            .expect("decision provider entered")
            .expect("decision signal delivered");
        assert_eq!(write.executed.load(Ordering::SeqCst), 0);
        let cancelled = runtime
            .cancel(CancelCommand {
                request: RequestId::new("cancel-pending-decision").expect("request"),
                run,
            })
            .await;
        assert_eq!(cancelled.reply(), CommandReply::Accepted);
        let (collected, finished) = collect_until_finished(&mut data, &mut control).await;
        assert_eq!(finished.outcome(), RunOutcome::Cancelled);
        assert_eq!(provider.calls(), 1);
        assert_eq!(write.executed.load(Ordering::SeqCst), 0);
        assert!(dropped.load(Ordering::SeqCst));
        assert_denied_without_notice(&collected, "delegated approval denied or unavailable");
    });
}

fn failing_approval_hook(point: HookPoint, calls: Arc<AtomicUsize>) -> RunHook {
    use nxa_core::hooks::{HookFailure, HookRegistration};
    RunHook {
        registration: HookRegistration::with_default_timeout("approval-review", point, true)
            .unwrap(),
        invoke: Arc::new(move |_, _, call, review| {
            if point == HookPoint::AfterApprovalDecision {
                assert_eq!(review, HookReview::Approval { allowed: true });
            }
            calls.fetch_add(1, Ordering::SeqCst);
            assert_eq!(call.unwrap().tool().name(), "host_write");
            Box::pin(async { Err(HookFailure::Disconnected) })
        }),
    }
}

#[test]
fn manual_before_approval_request_failure_never_publishes_notice_or_dispatches() {
    let calls = Arc::new(AtomicUsize::new(0));
    let mut bed = bed_with(write_script(), quick_config(), Duration::ZERO);
    let runtime = bed
        .runtime
        .with_run_hooks(vec![failing_approval_hook(
            HookPoint::BeforeApprovalRequest,
            calls.clone(),
        )])
        .unwrap();
    test_rt().block_on(async {
        assert_eq!(
            runtime
                .submit(submit_cmd("manual-before-approval-hook"))
                .await
                .reply(),
            CommandReply::Accepted
        );
        let (collected, finished) = collect_until_finished(&mut bed.data, &mut bed.control).await;
        assert_eq!(finished.outcome(), RunOutcome::Refused);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(bed.write_tool.executed.load(Ordering::SeqCst), 0);
        assert!(tool_started_calls(&collected).is_empty());
        assert!(
            !collected
                .control
                .iter()
                .any(|event| matches!(event.payload(), EventPayload::ApprovalRequired(_)))
        );
    });
}

#[test]
fn manual_after_approval_decision_failure_after_exact_approval_is_refused() {
    let calls = Arc::new(AtomicUsize::new(0));
    let mut bed = bed_with(write_script(), quick_config(), Duration::ZERO);
    let runtime = bed
        .runtime
        .with_run_hooks(vec![failing_approval_hook(
            HookPoint::AfterApprovalDecision,
            calls.clone(),
        )])
        .unwrap();
    test_rt().block_on(async {
        let submitted = runtime
            .submit(submit_cmd("manual-after-approval-hook"))
            .await;
        assert_eq!(submitted.reply(), CommandReply::Accepted);
        let run = submitted.run().cloned().expect("run issued");
        let collected = collect_until_approval_or_finished(&mut bed.data, &mut bed.control).await;
        let (approval, call) = find_approval(&collected);
        assert_eq!(bed.write_tool.executed.load(Ordering::SeqCst), 0);
        let approved = runtime
            .approve(ApproveCommand {
                request: RequestId::new("req-manual-after-approval-hook").expect("valid"),
                approval,
                run,
                call: call.clone(),
            })
            .await;
        assert_eq!(approved.reply(), CommandReply::Accepted);
        let (rest, finished) = collect_until_finished(&mut bed.data, &mut bed.control).await;
        assert_eq!(finished.outcome(), RunOutcome::Refused);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(bed.write_tool.executed.load(Ordering::SeqCst), 0);
        assert!(tool_started_calls(&collected).is_empty());
        assert!(tool_started_calls(&rest).is_empty());
    });
}

#[test]
fn approval_hooks_can_block_but_never_consume_a_delegated_permit() {
    use nxa_core::hooks::{HookFailure, HookRegistration};
    for (point, requests) in [
        (HookPoint::BeforeApprovalRequest, 0),
        (HookPoint::AfterApprovalDecision, 1),
    ] {
        let consumed = Arc::new(AtomicUsize::new(0));
        let provider = Arc::new(TestDecisionProvider::new(DecisionReply::Permit {
            consumed: consumed.clone(),
            revoked: false,
        }));
        let (runtime, mut data, mut control, _, write) =
            decision_bed(write_script(), provider.clone());
        let runtime = runtime
            .with_run_hooks(vec![RunHook {
                registration: HookRegistration::with_default_timeout(
                    "approval-review",
                    point,
                    true,
                )
                .unwrap(),
                invoke: Arc::new(|_, _, call, _| {
                    assert_eq!(call.unwrap().tool().name(), "host_write");
                    Box::pin(async { Err(HookFailure::Disconnected) })
                }),
            }])
            .unwrap();
        test_rt().block_on(async {
            assert_eq!(
                runtime.submit(submit_cmd("approval-hook")).await.reply(),
                CommandReply::Accepted
            );
            let (events, finished) = collect_until_finished(&mut data, &mut control).await;
            assert_eq!(finished.outcome(), RunOutcome::Refused);
            assert_eq!(provider.calls(), requests);
            assert_eq!(consumed.load(Ordering::SeqCst), 0);
            assert_eq!(write.executed.load(Ordering::SeqCst), 0);
            assert!(tool_started_calls(&events).is_empty());
        });
    }
}

#[test]
fn decision_provider_cannot_bypass_read_only_denial() {
    let consumed = Arc::new(AtomicUsize::new(0));
    let provider = Arc::new(TestDecisionProvider::new(DecisionReply::Permit {
        consumed: consumed.clone(),
        revoked: false,
    }));
    let (runtime, mut data, mut control, _read, write) =
        decision_bed(write_script(), provider.clone());
    test_rt().block_on(async {
        let submitted = runtime
            .submit(submit_cmd("decision-read-only").with_read_only(true))
            .await;
        assert_eq!(submitted.reply(), CommandReply::Accepted);
        let (collected, finished) = collect_until_finished(&mut data, &mut control).await;
        assert_eq!(finished.outcome(), RunOutcome::Completed);
        assert_eq!(provider.calls(), 0);
        assert_eq!(consumed.load(Ordering::SeqCst), 0);
        assert_eq!(write.executed.load(Ordering::SeqCst), 0);
        assert_denied_without_notice(&collected, "confirmation required but the run is read-only");
    });
}
