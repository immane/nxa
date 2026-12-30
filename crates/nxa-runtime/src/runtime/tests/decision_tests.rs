use super::*;
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

enum DecisionReply {
    Unavailable,
    Permit {
        consumed: Arc<AtomicUsize>,
        revoked: bool,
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
