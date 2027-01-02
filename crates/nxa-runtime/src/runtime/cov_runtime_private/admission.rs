use super::*;

#[tokio::test]
async fn task_gates_follow_the_configuring_parent_handle() {
    use super::tests::FakeProvider;
    use nxa_core::hooks::{HookFailure, HookOutcome, HookRegistration};
    for (point, calls) in [(HookPoint::BeforeTask, 0), (HookPoint::AfterTaskResult, 1)] {
        let (runtime, _streams) = Runtime::new(
            RuntimeConfig {
                limits: Limits::m0_test(),
                policy: Policy::m0_test(),
                has_approval_handler: false,
            },
            Arc::new(NoopProvider),
            Vec::new(),
        );
        let (reports, received) = std::sync::mpsc::sync_channel(4);
        let (entered, mut entered_wait) = tokio::sync::mpsc::unbounded_channel();
        let release = Arc::new(tokio::sync::Notify::new());
        let hold_release = Arc::clone(&release);
        let submitting = runtime
            .clone()
            .with_hook_reports(reports)
            .with_run_hooks(vec![
                RunHook {
                    registration: HookRegistration::with_default_timeout(
                        "task-review",
                        point,
                        true,
                    )
                    .unwrap(),
                    invoke: Arc::new(|_, _, _, _| {
                        Box::pin(async { Err(HookFailure::Disconnected) })
                    }),
                },
                RunHook {
                    registration: HookRegistration::with_default_timeout(
                        "hold-parent",
                        HookPoint::BeforeModelRequest,
                        false,
                    )
                    .unwrap(),
                    invoke: Arc::new(move |_, _, _, _| {
                        let entered = entered.clone();
                        let release = Arc::clone(&hold_release);
                        Box::pin(async move {
                            let _ = entered.send(());
                            release.notified().await;
                            Ok(HookOutcome::Continue)
                        })
                    }),
                },
            ])
            .unwrap();
        let command = SubmitCommand::new(
            RequestId::new(format!("req-parent-{}", point.as_str())).expect("valid request"),
            SessionId::new("sess-parent-review").expect("valid session"),
            "do work",
            "test-profile",
        )
        .expect("submit builds");
        let submitted = submitting.submit(command).await;
        assert_eq!(submitted.reply(), CommandReply::Accepted);
        let parent = submitted.run().cloned().expect("parent run id");
        tokio::time::timeout(Duration::from_secs(2), entered_wait.recv())
            .await
            .expect("parent reaches model gate")
            .expect("parent gate signal");
        let job = RequestId::new(format!("child-{}", point.as_str())).unwrap();
        let provider = Arc::new(FakeProvider::new(vec![FakeProvider::stop_turn(
            "private answer",
        )]));
        runtime
            .start_exploration(&parent, job.clone(), "inspect", provider.clone(), vec![])
            .await
            .unwrap();
        let crate::ExplorationWait::Finished(result) =
            runtime.await_exploration(&parent, &job).await
        else {
            panic!("missing task result");
        };
        assert_eq!(
            provider.calls.load(std::sync::atomic::Ordering::SeqCst),
            calls
        );
        assert_eq!(result.outcome, RunOutcome::Refused);
        assert!(result.text.is_empty());
        let report = received.try_recv().expect("child gate report");
        assert_eq!(report.point, point);
        assert_ne!(report.run, parent);
        assert_eq!(report.diagnostics.len(), 1);
        release.notify_one();
        tokio::time::timeout(Duration::from_secs(2), runtime.wait_for_terminal(&parent))
            .await
            .expect("parent settles");
    }
}
