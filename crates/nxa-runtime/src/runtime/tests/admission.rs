use super::*;

#[test]
fn try_new_rejects_duplicate_names_and_wrong_revision() {
    let provider = Arc::new(FakeProvider::new(vec![]));
    let duplicate = vec![
        ToolRegistration::read(Arc::new(FakeTool::succeeding(
            "host_read",
            nxa_core::M0_REVISION,
        ))),
        ToolRegistration::read(Arc::new(FakeTool::succeeding(
            "host_read",
            nxa_core::M0_REVISION,
        ))),
    ];
    assert!(
        Runtime::try_new(quick_config(), provider.clone(), duplicate).is_err(),
        "duplicate registrations fail explicitly"
    );
    let wrong_revision = vec![ToolRegistration::read(Arc::new(FakeTool::succeeding(
        "host_read",
        nxa_core::M0_REVISION + 1,
    )))];
    assert!(
        Runtime::try_new(quick_config(), provider, wrong_revision).is_err(),
        "non-M0 revisions fail exact equality"
    );
}
#[test]
fn second_submit_while_active_is_busy() {
    let mut bed = bed_with(
        vec![FakeProvider::stop_turn("slow")],
        quick_config(),
        Duration::from_millis(300),
    );
    let rt = test_rt();
    rt.block_on(async {
        let first = bed.runtime.submit(submit_cmd("a")).await;
        assert_eq!(first.reply(), CommandReply::Accepted);
        let second = bed.runtime.submit(submit_cmd("b")).await;
        assert_eq!(second.reply(), CommandReply::Busy);
        assert_eq!(second.run(), first.run());
        let (collected, finished) = collect_until_finished(&mut bed.data, &mut bed.control).await;
        assert_eq!(finished.outcome(), RunOutcome::Completed);
        assert_eq!(bed.provider.calls.load(Ordering::SeqCst), 1);
        let started = collected
            .control
            .iter()
            .filter(|event| matches!(event.payload(), EventPayload::RunStarted { .. }))
            .count();
        assert_eq!(started, 1);
    });
}
#[test]
fn stale_run_identities_are_rejected_on_both_paths() {
    let mut bed = bed_with(
        vec![FakeProvider::stop_turn("done")],
        quick_config(),
        Duration::ZERO,
    );
    let rt = test_rt();
    rt.block_on(async {
        let submit = bed.runtime.submit(submit_cmd("stale")).await;
        let run = submit.run().cloned().expect("run issued");
        let (collected, finished) = collect_until_finished(&mut bed.data, &mut bed.control).await;
        assert_eq!(finished.outcome(), RunOutcome::Completed);
        let approve = bed
            .runtime
            .approve(ApproveCommand {
                request: RequestId::new("req-late").expect("valid"),
                approval: ApprovalId::new("a1-0").expect("valid"),
                run: run.clone(),
                call: CallId::new("c1-0").expect("valid"),
            })
            .await;
        assert_eq!(approve.reply(), CommandReply::AlreadyFinalized);
        let unknown = bed
            .runtime
            .cancel(CancelCommand {
                request: RequestId::new("req-unknown").expect("valid"),
                run: RunId::new("run-999").expect("valid"),
            })
            .await;
        assert_eq!(unknown.reply(), CommandReply::StaleOrUnknownTarget);
        let (snapshot_reply, snapshot) = bed
            .runtime
            .get_snapshot(GetSnapshotCommand {
                request: RequestId::new("req-snap").expect("valid"),
                run: run.clone(),
            })
            .await;
        assert_eq!(snapshot_reply.reply(), CommandReply::Accepted);
        let snapshot = snapshot.expect("finished run has a snapshot");
        assert_eq!(
            snapshot.lifecycle(),
            RunLifecycle::Finalized(RunOutcome::Completed)
        );
        for event in collected.control.iter().chain(collected.data.iter()) {
            assert!(!event_is_live(event, None));
            assert!(!event_is_live(
                event,
                Some(&RunId::new("run-999").expect("valid"))
            ));
        }
        assert!(event_is_live(&collected.control[0], Some(&run)));
    });
}
#[test]
fn run_identities_are_unique_across_runtime_instances() {
    let mut first = bed_with(
        vec![FakeProvider::stop_turn("a")],
        quick_config(),
        Duration::ZERO,
    );
    let mut second = bed_with(
        vec![FakeProvider::stop_turn("b")],
        quick_config(),
        Duration::ZERO,
    );
    let rt = test_rt();
    rt.block_on(async {
        let a = first.runtime.submit(submit_cmd("instance-a")).await;
        let b = second.runtime.submit(submit_cmd("instance-b")).await;
        assert_eq!(a.reply(), CommandReply::Accepted);
        assert_eq!(b.reply(), CommandReply::Accepted);
        assert_ne!(a.run(), b.run(), "recreated runtimes never alias run ids");
        let _ = collect_until_finished(&mut first.data, &mut first.control).await;
        let _ = collect_until_finished(&mut second.data, &mut second.control).await;
    });
}
