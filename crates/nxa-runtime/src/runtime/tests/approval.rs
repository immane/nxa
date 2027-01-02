use super::*;

#[tokio::test]
async fn cancellation_rejects_one_shot_approval_and_denial() {
    let mut tool = FakeTool::succeeding("plugin_test_once", nxa_core::M0_REVISION);
    tool.run_approval = true;
    let tool = Arc::new(tool);
    let (runtime, mut streams) = Runtime::new(
        quick_config(),
        Arc::new(FakeProvider::new(vec![
            FakeProvider::tool_turn(vec![candidate("plugin_test_once", "{}")]),
            FakeProvider::stop_turn("done"),
        ])),
        vec![ToolRegistration::mutation(tool.clone())],
    );
    let submitted = runtime.submit(submit_cmd("cancel-once")).await;
    assert_eq!(submitted.reply(), CommandReply::Accepted);
    let run = submitted.run().cloned().expect("run id");
    let notice = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let event = streams.control.recv().await.expect("control event");
            if let EventPayload::ApprovalRequired(notice) = event.payload() {
                break notice.clone();
            }
        }
    })
    .await
    .expect("approval notice");
    assert_eq!(
        runtime
            .cancel(CancelCommand {
                request: RequestId::new("cancel-once-command").unwrap(),
                run: run.clone(),
            })
            .await
            .reply(),
        CommandReply::Accepted
    );
    assert_eq!(
        runtime
            .approve(ApproveCommand {
                request: RequestId::new("approve-after-cancel").unwrap(),
                run: run.clone(),
                call: notice.call.clone(),
                approval: notice.approval.clone(),
            })
            .await
            .reply(),
        CommandReply::StaleOrUnknownTarget
    );
    assert_eq!(
        runtime
            .deny(DenyCommand {
                request: RequestId::new("deny-after-cancel").unwrap(),
                run: run.clone(),
                call: notice.call,
                approval: notice.approval,
            })
            .await
            .reply(),
        CommandReply::StaleOrUnknownTarget
    );
    let (_, finished) = collect_until_finished(&mut streams.data, &mut streams.control).await;
    assert_eq!(finished.outcome(), RunOutcome::Cancelled);
    assert_eq!(tool.executed.load(Ordering::SeqCst), 0);
}
#[test]
fn run_tool_approval_covers_new_arguments_but_not_other_tools_or_next_run() {
    check_tool_approval_lifetime(false);
}
#[test]
fn session_tool_approval_covers_later_runs_but_not_other_tools_or_sessions() {
    check_tool_approval_lifetime(true);
}
#[cfg(unix)]
#[test]
fn development_directory_grants_cover_queued_calls_and_stay_session_local() {
    let root = std::env::temp_dir();
    let args = r#"{"path":"/etc/hosts"}"#;
    let mut config = quick_config();
    config.policy = Policy::development(&root).unwrap();
    let turn = || {
        FakeProvider::tool_turn(vec![
            CallCandidate::new("item-1", "ref-1", "host_read", args).unwrap(),
            CallCandidate::new("item-2", "ref-2", "host_write", args).unwrap(),
        ])
    };
    let mut bed = bed_with(
        vec![
            turn(),
            FakeProvider::stop_turn("done"),
            turn(),
            FakeProvider::stop_turn("done"),
            turn(),
            FakeProvider::stop_turn("done"),
        ],
        config,
        Duration::ZERO,
    );
    test_rt().block_on(async {
        let first = bed.runtime.submit(submit_cmd("directory-first")).await;
        let notice = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let event = bed.control.recv().await.unwrap();
                if let EventPayload::ApprovalRequired(notice) = event.payload() {
                    break notice.clone();
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(
            notice.session_directory.as_deref(),
            Some(std::fs::canonicalize("/etc").unwrap().to_str().unwrap())
        );
        let command = ApproveCommand {
            request: RequestId::new("directory-grant").unwrap(),
            run: first.run().unwrap().clone(),
            call: notice.call.clone(),
            approval: notice.approval.clone(),
        };
        assert_eq!(
            bed.runtime
                .approve_session_directory(command.clone())
                .await
                .reply(),
            CommandReply::Accepted
        );
        assert_eq!(
            bed.runtime.approve_session_directory(command).await.reply(),
            CommandReply::StaleOrUnknownTarget
        );
        let (events, finished) = collect_until_finished(&mut bed.data, &mut bed.control).await;
        assert_eq!(finished.outcome(), RunOutcome::Completed, "{finished:?}");
        assert!(
            !events
                .control
                .iter()
                .any(|event| matches!(event.payload(), EventPayload::ApprovalRequired(_)))
        );
        assert_eq!(bed.write_tool.executed.load(Ordering::SeqCst), 1);
        bed.runtime.submit(submit_cmd("directory-second")).await;
        let (events, _) = collect_until_finished(&mut bed.data, &mut bed.control).await;
        assert!(
            !events
                .control
                .iter()
                .any(|event| matches!(event.payload(), EventPayload::ApprovalRequired(_)))
        );
        let mut other = submit_cmd("directory-other");
        other.session = SessionId::new("sess-other").unwrap();
        let other = bed.runtime.submit(other).await;
        let approval = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let event = bed.control.recv().await.unwrap();
                if let EventPayload::ApprovalRequired(notice) = event.payload() {
                    break notice.clone();
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(approval.session_directory, notice.session_directory);
        bed.runtime
            .cancel(CancelCommand {
                request: RequestId::new("cancel-other").unwrap(),
                run: other.run().unwrap().clone(),
            })
            .await;
        collect_until_finished(&mut bed.data, &mut bed.control).await;
    });
}
#[cfg(unix)]
#[test]
fn development_allow_once_and_cancelled_approvals_never_cache_directories() {
    let mut config = quick_config();
    config.policy = Policy::development(&std::env::temp_dir()).unwrap();
    let turn = || FakeProvider::tool_turn(vec![candidate("host_read", r#"{"path":"/etc/hosts"}"#)]);
    let mut bed = bed_with(
        vec![turn(), FakeProvider::stop_turn("done"), turn()],
        config,
        Duration::ZERO,
    );
    test_rt().block_on(async {
        let first = bed.runtime.submit(submit_cmd("development-once")).await;
        let events = collect_until_approval_or_finished(&mut bed.data, &mut bed.control).await;
        let (approval, call) = find_approval(&events);
        assert_eq!(
            bed.runtime
                .approve(ApproveCommand {
                    request: RequestId::new("allow-once").unwrap(),
                    run: first.run().unwrap().clone(),
                    approval,
                    call
                })
                .await
                .reply(),
            CommandReply::Accepted
        );
        collect_until_finished(&mut bed.data, &mut bed.control).await;
        assert!(
            bed.runtime
                .shared
                .session_directories
                .lock()
                .unwrap()
                .is_empty()
        );
        let second = bed.runtime.submit(submit_cmd("development-cancel")).await;
        let events = collect_until_approval_or_finished(&mut bed.data, &mut bed.control).await;
        let (approval, call) = find_approval(&events);
        bed.runtime
            .cancel(CancelCommand {
                request: RequestId::new("cancel-directory").unwrap(),
                run: second.run().unwrap().clone(),
            })
            .await;
        let response = bed
            .runtime
            .approve_session_directory(ApproveCommand {
                request: RequestId::new("late-directory").unwrap(),
                run: second.run().unwrap().clone(),
                approval,
                call,
            })
            .await;
        assert_ne!(response.reply(), CommandReply::Accepted);
        assert!(
            bed.runtime
                .shared
                .session_directories
                .lock()
                .unwrap()
                .is_empty()
        );
        collect_until_finished(&mut bed.data, &mut bed.control).await;
    });
}
#[test]
fn development_project_writes_are_automatic_without_an_approval_handler() {
    let mut config = quick_config();
    config.policy = Policy::development(&std::env::temp_dir()).unwrap();
    config.has_approval_handler = false;
    let mut bed = bed_with(
        vec![
            FakeProvider::tool_turn(vec![candidate(
                "host_write",
                r#"{"path":"nxa-automatic-write"}"#,
            )]),
            FakeProvider::stop_turn("done"),
        ],
        config,
        Duration::ZERO,
    );
    test_rt().block_on(async {
        bed.runtime.submit(submit_cmd("development-headless")).await;
        let (events, finished) = collect_until_finished(&mut bed.data, &mut bed.control).await;
        assert_eq!(finished.outcome(), RunOutcome::Completed);
        assert_eq!(bed.write_tool.executed.load(Ordering::SeqCst), 1);
        assert!(
            !events
                .control
                .iter()
                .any(|event| matches!(event.payload(), EventPayload::ApprovalRequired(_)))
        );
    });
}
#[cfg(unix)]
#[test]
fn development_changed_symlink_target_cannot_create_a_directory_grant() {
    let root = std::env::temp_dir().join(format!("nxa-runtime-grant-link-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(root.clone());
    let link = root.join("external");
    std::os::unix::fs::symlink("/etc/hosts", &link).unwrap();
    let mut config = quick_config();
    config.policy = Policy::development(&root).unwrap();
    let mut bed = bed_with(
        vec![
            FakeProvider::tool_turn(vec![candidate("host_read", r#"{"path":"external"}"#)]),
            FakeProvider::stop_turn("done"),
        ],
        config,
        Duration::ZERO,
    );
    test_rt().block_on(async {
        let run = bed
            .runtime
            .submit(submit_cmd("changed-link"))
            .await
            .run()
            .unwrap()
            .clone();
        let events = collect_until_approval_or_finished(&mut bed.data, &mut bed.control).await;
        let (approval, call) = find_approval(&events);
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink("/usr/bin/true", &link).unwrap();
        let reply = bed
            .runtime
            .approve_session_directory(ApproveCommand {
                request: RequestId::new("changed-directory").unwrap(),
                run: run.clone(),
                approval: approval.clone(),
                call: call.clone(),
            })
            .await;
        assert_eq!(reply.reply(), CommandReply::StaleOrUnknownTarget);
        assert!(
            bed.runtime
                .shared
                .session_directories
                .lock()
                .unwrap()
                .is_empty()
        );
        bed.runtime
            .deny(DenyCommand {
                request: RequestId::new("deny-changed").unwrap(),
                run,
                approval,
                call,
            })
            .await;
        collect_until_finished(&mut bed.data, &mut bed.control).await;
        assert_eq!(bed.read_tool.executed.load(Ordering::SeqCst), 0);
    });
}
#[test]
fn approval_exact_tuple_executes() {
    let args = r#"{"path":"src"}"#;
    let mut bed = bed_with(
        vec![
            FakeProvider::tool_turn(vec![candidate("host_write", args)]),
            FakeProvider::stop_turn("done"),
        ],
        quick_config(),
        Duration::ZERO,
    );
    let rt = test_rt();
    rt.block_on(async {
        let submit = bed.runtime.submit(submit_cmd("approve")).await;
        assert_eq!(submit.reply(), CommandReply::Accepted);
        let run = submit.run().cloned().expect("run issued");
        let mut collected =
            collect_until_approval_or_finished(&mut bed.data, &mut bed.control).await;
        let (approval, call) = find_approval(&collected);
        assert_eq!(bed.write_tool.executed.load(Ordering::SeqCst), 0);
        let reply = bed
            .runtime
            .approve(ApproveCommand {
                request: RequestId::new("req-decide").expect("valid"),
                approval,
                run,
                call: call.clone(),
            })
            .await;
        assert_eq!(reply.reply(), CommandReply::Accepted);
        let (rest, finished) = collect_until_finished(&mut bed.data, &mut bed.control).await;
        collected.control.extend(rest.control);
        collected.data.extend(rest.data);
        assert_eq!(finished.outcome(), RunOutcome::Completed);
        assert_eq!(tool_started_calls(&collected), vec![call]);
        let info = collected
            .control
            .iter()
            .find_map(|event| match event.payload() {
                EventPayload::ToolStarted(info) => Some(info),
                _ => None,
            })
            .unwrap();
        assert_eq!(info.tool.name(), "host_write");
        assert_eq!(
            info.args_preview.as_deref(),
            Some(r#"host_write {"path":"src"}"#)
        );
        assert_eq!(bed.write_tool.executed.load(Ordering::SeqCst), 1);
        let seen = bed.write_tool.seen_args.lock().expect("readable");
        assert_eq!(seen.as_slice(), &[args.to_owned()]);
    });
}
#[test]
fn approval_for_wrong_call_is_rejected_without_dispatch() {
    let mut bed = bed_with(
        vec![FakeProvider::tool_turn(vec![candidate(
            "host_write",
            r#"{"path":"src"}"#,
        )])],
        quick_config(),
        Duration::ZERO,
    );
    let rt = test_rt();
    rt.block_on(async {
        let submit = bed.runtime.submit(submit_cmd("wrong-call")).await;
        let run = submit.run().cloned().expect("run issued");
        let collected = collect_until_approval_or_finished(&mut bed.data, &mut bed.control).await;
        let (approval, _) = find_approval(&collected);
        let other_call = CallId::new("c9-9").expect("valid");
        let reply = bed
            .runtime
            .approve(ApproveCommand {
                request: RequestId::new("req-bad").expect("valid"),
                approval,
                run: run.clone(),
                call: other_call,
            })
            .await;
        assert_eq!(reply.reply(), CommandReply::StaleOrUnknownTarget);
        assert_eq!(bed.write_tool.executed.load(Ordering::SeqCst), 0);
        let (approval, call) = find_approval(&collected);
        let retry = bed
            .runtime
            .approve(ApproveCommand {
                request: RequestId::new("req-good").expect("valid"),
                approval,
                run,
                call,
            })
            .await;
        assert_eq!(retry.reply(), CommandReply::Accepted);
        let (_, finished) = collect_until_finished(&mut bed.data, &mut bed.control).await;
        assert_eq!(finished.outcome(), RunOutcome::Completed);
        assert_eq!(bed.write_tool.executed.load(Ordering::SeqCst), 1);
    });
}
#[test]
fn plugin_denials_continue_the_run_and_revocation_invalidates_pending_approval() {
    for args in [r#"{"invalid":true}"#, "{}"] {
        let tool = Arc::new(RevocableTestTool {
            revoked: AtomicBool::new(false),
        });
        let provider = Arc::new(FakeProvider::with_delay(
            vec![
                FakeProvider::tool_turn(vec![candidate("plugin_test_command", args)]),
                FakeProvider::stop_turn("recovered"),
            ],
            Duration::ZERO,
        ));
        let (runtime, mut streams) = Runtime::new(
            quick_config(),
            provider,
            vec![ToolRegistration::process(tool.clone())],
        );
        test_rt().block_on(async {
            let submit = runtime.submit(submit_cmd("plugin-denied")).await;
            assert_eq!(submit.reply(), CommandReply::Accepted);
            if args == "{}" {
                let pending =
                    collect_until_approval_or_finished(&mut streams.data, &mut streams.control)
                        .await;
                let (approval, call) = find_approval(&pending);
                tool.revoked.store(true, Ordering::Release);
                let reply = runtime
                    .approve(ApproveCommand {
                        request: RequestId::new("revoked-approval").unwrap(),
                        approval,
                        run: submit.run().unwrap().clone(),
                        call,
                    })
                    .await;
                assert_eq!(reply.reply(), CommandReply::StaleOrUnknownTarget);
            }
            let (collected, finished) =
                collect_until_finished(&mut streams.data, &mut streams.control).await;
            assert_eq!(finished.outcome(), RunOutcome::Completed);
            assert!(tool_started_calls(&collected).is_empty());
            assert!(
                !collected
                    .control
                    .iter()
                    .any(|event| matches!(event.payload(), EventPayload::ApprovalRequired(_)))
            );
            let outcomes = tool_finished_map(&collected);
            assert_eq!(outcomes.len(), 1);
            let outcome = outcomes.values().next().unwrap();
            assert_eq!(outcome.status(), ExecutionStatus::Denied);
            assert_eq!(outcome.effect(), EffectState::NotStarted);
            assert_eq!(
                outcome.content(),
                if args == "{}" {
                    "tool registration was revoked"
                } else {
                    "invalid invocation"
                },
            );
        });
    }
}
#[test]
fn duplicate_approve_never_redispatches() {
    let mut bed = bed_with(
        vec![
            FakeProvider::tool_turn(vec![candidate("host_write", r#"{"path":"src"}"#)]),
            FakeProvider::stop_turn("done"),
        ],
        quick_config(),
        Duration::ZERO,
    );
    let rt = test_rt();
    rt.block_on(async {
        let submit = bed.runtime.submit(submit_cmd("dup")).await;
        let run = submit.run().cloned().expect("run issued");
        let mut collected =
            collect_until_approval_or_finished(&mut bed.data, &mut bed.control).await;
        let (approval, call) = find_approval(&collected);
        let first = bed
            .runtime
            .approve(ApproveCommand {
                request: RequestId::new("req-first").expect("valid"),
                approval: approval.clone(),
                run: run.clone(),
                call: call.clone(),
            })
            .await;
        assert_eq!(first.reply(), CommandReply::Accepted);
        let second = bed
            .runtime
            .approve(ApproveCommand {
                request: RequestId::new("req-second").expect("valid"),
                approval,
                run,
                call,
            })
            .await;
        assert_eq!(second.reply(), CommandReply::StaleOrUnknownTarget);
        let (rest, _) = collect_until_finished(&mut bed.data, &mut bed.control).await;
        collected.control.extend(rest.control);
        assert_eq!(bed.write_tool.executed.load(Ordering::SeqCst), 1);
        assert_eq!(tool_started_calls(&collected).len(), 1);
    });
}
#[test]
fn expired_approval_denies_without_dispatch() {
    let mut limits = Limits::m0_test();
    limits.approval_expiry = Duration::from_millis(50);
    let mut bed = bed_with(
        vec![FakeProvider::tool_turn(vec![candidate(
            "host_write",
            r#"{"path":"src"}"#,
        )])],
        RuntimeConfig {
            limits,
            policy: Policy::m0_test(),
            has_approval_handler: true,
        },
        Duration::ZERO,
    );
    let rt = test_rt();
    rt.block_on(async {
        let submit = bed.runtime.submit(submit_cmd("expiry")).await;
        assert_eq!(submit.reply(), CommandReply::Accepted);
        let (collected, finished) = collect_until_finished(&mut bed.data, &mut bed.control).await;
        assert_eq!(finished.outcome(), RunOutcome::Completed);
        assert_eq!(bed.write_tool.executed.load(Ordering::SeqCst), 0);
        let outcomes = tool_finished_map(&collected);
        assert_eq!(outcomes.len(), 1);
        let outcome = outcomes.values().next().expect("one outcome");
        assert_eq!(outcome.status(), ExecutionStatus::Denied);
        assert_eq!(outcome.effect(), EffectState::NotStarted);
    });
}
