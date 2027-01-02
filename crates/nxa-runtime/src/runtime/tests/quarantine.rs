use super::*;

#[tokio::test]
async fn cleanup_reviews_run_detached_and_report_after_completion() {
    use nxa_core::hooks::{HookOutcome, HookRegistration};

    let mut bed = bed_with(
        vec![
            FakeProvider::tool_turn(vec![candidate("host_read", r#"{"path":"src"}"#)]),
            FakeProvider::stop_turn("done"),
        ],
        quick_config(),
        Duration::ZERO,
    );
    let (reports, received) = std::sync::mpsc::sync_channel(4);
    let barrier = Arc::new(tokio::sync::Barrier::new(3));
    let cleanup_hook = |point: HookPoint| {
        let barrier = Arc::clone(&barrier);
        RunHook {
            registration: HookRegistration::new(point.as_str(), point, false, 5_000).unwrap(),
            invoke: Arc::new(move |_, _, call, review| {
                if point == HookPoint::ToolCleanup {
                    assert!(call.is_some());
                    assert!(matches!(review, HookReview::Tool { .. }));
                } else {
                    assert!(call.is_none());
                    assert_eq!(review, HookReview::Entry);
                }
                let barrier = Arc::clone(&barrier);
                Box::pin(async move {
                    barrier.wait().await;
                    Ok(HookOutcome::Suggest {
                        text: format!("{} cleanup", point.as_str()),
                    })
                })
            }),
        }
    };
    let runtime = bed
        .runtime
        .clone()
        .with_hook_reports(reports)
        .with_run_hooks(vec![
            cleanup_hook(HookPoint::ToolCleanup),
            cleanup_hook(HookPoint::RunCleanup),
        ])
        .unwrap();
    assert_eq!(
        runtime.submit(submit_cmd("cleanup")).await.reply(),
        CommandReply::Accepted
    );
    let (_, finished) = tokio::time::timeout(
        Duration::from_secs(2),
        collect_until_finished(&mut bed.data, &mut bed.control),
    )
    .await
    .expect("cleanup review must not delay the terminal");
    assert_eq!(finished.outcome(), RunOutcome::Completed);
    assert!(received.try_recv().is_err(), "cleanup is still pending");
    tokio::time::timeout(Duration::from_secs(2), barrier.wait())
        .await
        .expect("release cleanup hooks");
    let mut reports = tokio::time::timeout(
        Duration::from_secs(2),
        tokio::task::spawn_blocking(move || {
            let mut reports = Vec::new();
            for _ in 0..2 {
                reports.push(
                    received
                        .recv_timeout(Duration::from_secs(2))
                        .expect("cleanup report"),
                );
            }
            reports
        }),
    )
    .await
    .expect("cleanup reports arrive")
    .unwrap();
    reports.sort_by_key(|report| report.point);
    assert_eq!(
        reports
            .iter()
            .map(|report| report.point)
            .collect::<Vec<_>>(),
        [HookPoint::RunCleanup, HookPoint::ToolCleanup]
    );
    for report in reports {
        assert_eq!(report.suggestions.len(), 1);
        assert_eq!(
            report.suggestions[0].text(),
            format!("{} cleanup", report.point.as_str())
        );
    }
}
#[test]
fn cancelled_blocked_tool_finalizes_promptly_and_quarantines_until_termination() {
    let (tool, _entered, release) = BlockingTool::new();
    let tool = Arc::new(tool);
    let (provider, next_turn_entered, next_turn_release) = BlockingAfterToolProvider::new();
    let provider = Arc::new(provider);
    let tools = vec![ToolRegistration::read(tool.clone())];
    let (runtime, streams) = Runtime::new(quick_config(), provider, tools);
    let mut data = streams.data;
    let mut control = streams.control;
    let rt = test_rt();
    rt.block_on(async {
        let submit = runtime.submit(submit_cmd("blocked-tool-cancel")).await;
        assert_eq!(submit.reply(), CommandReply::Accepted);
        assert!(runtime.has_unconfirmed_work().await);
        let run = submit.run().cloned().expect("run issued");
        let mut prelude = collect_until_tool_started(&mut data, &mut control).await;
        assert!(
            matches!(
                prelude.control.last().expect("events").payload(),
                EventPayload::ToolStarted(_)
            ),
            "the blocked worker entered execution"
        );
        let cancel = runtime
            .cancel(CancelCommand {
                request: RequestId::new("req-blocked-tool-cancel").expect("valid"),
                run,
            })
            .await;
        assert_eq!(cancel.reply(), CommandReply::Accepted);

        // Prompt terminal: the drain must not wait for the blocked worker.
        let (rest, finished) = collect_until_finished(&mut data, &mut control).await;
        prelude.control.extend(rest.control);
        prelude.data.extend(rest.data);
        assert_eq!(finished.outcome(), RunOutcome::Cancelled);
        let statuses: Vec<ExecutionStatus> = prelude
            .control
            .iter()
            .filter_map(|event| match event.payload() {
                EventPayload::ToolFinished(info) => Some(info.outcome.status()),
                _ => None,
            })
            .collect();
        assert_eq!(statuses, vec![ExecutionStatus::Cancelled]);

        // Quarantine holds ownership: no new run until termination.
        let blocked = runtime.submit(submit_cmd("blocked")).await;
        assert_eq!(blocked.reply(), CommandReply::Busy);
        assert!(
            runtime.has_unconfirmed_work().await,
            "logical finalization does not clear worker quarantine"
        );

        release.send(()).expect("release the blocked worker");
        let accepted = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let response = runtime.submit(submit_cmd("after-blocked")).await;
                if response.reply() == CommandReply::Accepted {
                    break response;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("quarantine clears after termination");
        tokio::task::spawn_blocking(move || {
            next_turn_entered
                .recv_timeout(Duration::from_secs(5))
                .expect("new run reaches its deliberately blocked provider turn");
        })
        .await
        .expect("provider entry waiter completes");
        assert!(
            runtime.has_unconfirmed_work().await,
            "the newly admitted run is active"
        );
        assert_eq!(accepted.reply(), CommandReply::Accepted);
        next_turn_release
            .send(())
            .expect("release the provider turn");
        let _ = collect_until_finished(&mut data, &mut control).await;
        assert_eq!(tool.executions.load(Ordering::SeqCst), 1);
    });
}
#[test]
fn cancelled_blocked_provider_finalizes_promptly_and_quarantines_until_termination() {
    let (provider, entered, release) = BlockingProvider::new();
    let provider = Arc::new(provider);
    let tools = Vec::new();
    let (runtime, streams) = Runtime::new(quick_config(), provider.clone(), tools);
    let mut data = streams.data;
    let mut control = streams.control;
    let rt = test_rt();
    rt.block_on(async {
        let submit = runtime.submit(submit_cmd("blocked-provider-cancel")).await;
        assert_eq!(submit.reply(), CommandReply::Accepted);
        let run = submit.run().cloned().expect("run issued");
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if entered.try_recv().is_ok() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("provider entered");

        let cancel = runtime
            .cancel(CancelCommand {
                request: RequestId::new("req-blocked-provider-cancel").expect("valid"),
                run,
            })
            .await;
        assert_eq!(cancel.reply(), CommandReply::Accepted);

        // Prompt terminal: the drain must not wait for the blocked provider.
        let (_, finished) = collect_until_finished(&mut data, &mut control).await;
        assert_eq!(finished.outcome(), RunOutcome::Cancelled);
        let blocked = runtime.submit(submit_cmd("blocked")).await;
        assert_eq!(blocked.reply(), CommandReply::Busy);

        release.send(()).expect("release the blocked provider");
        let accepted = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let response = runtime.submit(submit_cmd("after-blocked-provider")).await;
                if response.reply() == CommandReply::Accepted {
                    break response;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("quarantine clears after provider termination");
        assert_eq!(accepted.reply(), CommandReply::Accepted);
        let (_, next_finished) = collect_until_finished(&mut data, &mut control).await;
        assert_eq!(next_finished.outcome(), RunOutcome::Completed);
        assert_eq!(provider.calls.load(Ordering::SeqCst), 2);
    });
}
