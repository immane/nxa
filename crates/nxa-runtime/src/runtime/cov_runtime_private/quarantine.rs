use super::*;

#[test]
fn dropping_side_question_cancels_blocked_provider_without_detached_watchdog() {
    struct BlockingProvider {
        started: Arc<AtomicBool>,
        canceled: Arc<AtomicBool>,
    }
    impl ProviderPort for BlockingProvider {
        fn capabilities(&self) -> ProviderCapabilities {
            NoopProvider.capabilities()
        }

        fn stream(&self, _: &ModelRequest, context: &ProviderContext) -> Vec<ProviderEvent> {
            self.started.store(true, Ordering::SeqCst);
            while context.check_active().is_ok() {
                std::thread::sleep(Duration::from_millis(5));
            }
            self.canceled.store(true, Ordering::SeqCst);
            Vec::new()
        }
    }
    let started = Arc::new(AtomicBool::new(false));
    let canceled = Arc::new(AtomicBool::new(false));
    let (runtime, _) = Runtime::new(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        Arc::new(BlockingProvider {
            started: Arc::clone(&started),
            canceled: Arc::clone(&canceled),
        }),
        Vec::new(),
    );
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let session = SessionId::new("sess-aside-cancel").unwrap();
    executor.block_on(async {
        let mut future = Box::pin(runtime.side_question(&session, "why?"));
        tokio::select! {
            _ = &mut future => panic!("blocked side question completed unexpectedly"),
            () = async {
                while !started.load(Ordering::SeqCst) {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            } => {}
        }
        drop(future);
        tokio::time::timeout(Duration::from_secs(2), async {
            while !canceled.load(Ordering::SeqCst) || runtime.has_unconfirmed_work().await {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("dropping the future must cancel the provider and clear ownership");
    });
}
