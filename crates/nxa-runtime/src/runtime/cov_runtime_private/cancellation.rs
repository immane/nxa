use super::*;

#[test]
fn queued_side_question_cancels_before_provider_dispatch() {
    struct CountingProvider {
        calls: Arc<AtomicUsize>,
    }
    impl ProviderPort for CountingProvider {
        fn capabilities(&self) -> ProviderCapabilities {
            NoopProvider.capabilities()
        }

        fn stream(&self, _: &ModelRequest, _: &ProviderContext) -> Vec<ProviderEvent> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Vec::new()
        }
    }
    let calls = Arc::new(AtomicUsize::new(0));
    let (runtime, _) = Runtime::new(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        Arc::new(CountingProvider {
            calls: Arc::clone(&calls),
        }),
        Vec::new(),
    );
    let executor = tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let session = SessionId::new("sess-aside-queued").unwrap();
    executor.block_on(async {
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
        let (release_tx, release_rx) = std::sync::mpsc::sync_channel(1);
        let blocker = tokio::task::spawn_blocking(move || {
            ready_tx.send(()).unwrap();
            release_rx.recv().unwrap();
        });
        ready_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("blocking worker started");
        let mut future = Box::pin(runtime.side_question(&session, "why?"));
        tokio::select! {
            _ = &mut future => panic!("queued side question completed unexpectedly"),
            () = tokio::time::sleep(Duration::from_millis(50)) => {}
        }
        drop(future);
        release_tx.send(()).unwrap();
        blocker.await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while runtime.has_unconfirmed_work().await {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("queued side-question ownership clears after cancellation");
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    });
}
#[test]
fn cancelled_run_does_not_project_or_dispatch_another_request() {
    let (runtime, _streams) = Runtime::new(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        Arc::new(NoopProvider),
        Vec::new(),
    );
    let mut active = context_run();
    for n in 0..130 {
        active
            .conversation
            .extend(context_exchange(&active.run, n, 1));
    }
    active.cancelled = true;
    active.token.cancel();
    let run = active.run.clone();
    let before = active.conversation.clone();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    rt.block_on(async {
        runtime.shared.state.lock().await.active = Some(active);
        let terminal = runtime.on_calling_model(&run).await.expect_err("cancelled");
        assert_eq!(terminal.outcome, RunOutcome::Cancelled);
        assert_eq!(
            runtime
                .shared
                .state
                .lock()
                .await
                .active
                .as_ref()
                .expect("active")
                .conversation,
            before
        );
    });
}
