use super::*;

#[test]
fn streamed_retry_progress_marks_the_adapter_as_self_managed() {
    let bed = make_bed(Limits::m0_test(), true, Vec::new(), None, None);
    let run = run_id("retry-prefix");
    test_rt().block_on(async {
        install(&bed, active_for(&run)).await;
        let mut prefix = StreamedPrefix::default();
        bed.runtime
            .publish_provisional(
                &run,
                &turn_id("retry"),
                ProviderEvent::Retrying {
                    attempt: 1,
                    max_attempts: 7,
                    delay_seconds: 1,
                    category: ErrorCategory::Protocol,
                },
                &mut prefix,
            )
            .await;
        assert!(prefix.retry_reported);
        assert!(
            adapter_reported_retry(&[], &prefix),
            "a streamed notice alone must suppress fresh-turn recovery"
        );
    });
}
#[test]
fn summary_adapter_retry_exhaustion_preserves_the_provider_failure() {
    let failure = vec![
        ProviderEvent::Retrying {
            attempt: 7,
            max_attempts: 7,
            delay_seconds: 60,
            category: ErrorCategory::RateLimited,
        },
        ProviderEvent::Failed(
            AgentError::new(
                ErrorCategory::RateLimited,
                "provider rate limit reached",
                RetryGuidance::RetryAfterBackoff,
            )
            .unwrap(),
        ),
    ];
    let bed = make_bed(
        Limits::m0_test(),
        true,
        vec![failure, stop_turn("must not run")],
        None,
        None,
    );
    let run = run_id("summary-retry-exhausted");
    test_rt().block_on(async {
        let mut active = active_for(&run);
        active.pending_compaction = Some(context_compaction::PendingCompaction::test_chunk(
            "one historical chunk",
        ));
        install(&bed, active).await;
        let terminal = bed
            .runtime
            .on_calling_model(&run)
            .await
            .expect_err("completed");
        assert_eq!(terminal.outcome, RunOutcome::Failed);
        let error = terminal.error.expect("keeps its cause");
        assert_eq!(error.category(), ErrorCategory::RateLimited);
        assert_eq!(error.message(), "provider rate limit reached");
    });
    assert_eq!(
        bed.provider.requests.lock().unwrap().len(),
        1,
        "a summary must not replay an exhausted adapter schedule"
    );
}
#[test]
fn after_model_response_hook_denies_before_summary_retry_schedule() {
    use nxa_core::hooks::{HookFailure, HookRegistration};

    let failure = vec![ProviderEvent::Failed(
        AgentError::new(
            ErrorCategory::Timeout,
            "summary provider timed out",
            RetryGuidance::RetryAfterBackoff,
        )
        .unwrap(),
    )];
    let bed = make_bed(
        Limits::m0_test(),
        true,
        vec![failure, stop_turn("must not run")],
        None,
        None,
    );
    let hook = RunHook {
        registration: HookRegistration::with_default_timeout(
            "deny-after-response",
            HookPoint::AfterModelResponse,
            true,
        )
        .unwrap(),
        invoke: Arc::new(|_, _, _, review| {
            assert!(matches!(review, HookReview::Model { failed: true, .. }));
            Box::pin(async { Err(HookFailure::Disconnected) })
        }),
    };
    let runtime = bed.runtime.clone().with_run_hooks(vec![hook]).unwrap();
    let run = run_id("summary-response-hook-denial");
    test_rt().block_on(async {
        let mut active = active_for(&run);
        active.pending_compaction = Some(context_compaction::PendingCompaction::test_chunk(
            "one historical chunk",
        ));
        install(&bed, active).await;
        let terminal = runtime
            .on_calling_model(&run)
            .await
            .expect_err("required response review must stop the retry");
        assert_eq!(terminal.outcome, RunOutcome::Refused);
    });
    assert_eq!(
        bed.provider.requests.lock().unwrap().len(),
        1,
        "denied response review must prevent a second summary attempt"
    );
}
#[test]
fn adapter_retry_progress_prevents_another_recovery_schedule() {
    let mut prefix = StreamedPrefix::default();
    assert!(!adapter_reported_retry(&[], &prefix));
    prefix.retry_reported = true;
    assert!(adapter_reported_retry(&[], &prefix));
    let batch = [ProviderEvent::Retrying {
        attempt: 1,
        max_attempts: 7,
        delay_seconds: 1,
        category: ErrorCategory::Protocol,
    }];
    assert!(adapter_reported_retry(&batch, &StreamedPrefix::default()));

    // Summary requests recover for adapters without their own schedule,
    // but never on top of adapter-owned retry progress.
    assert!(provider_recovery_allowed(true, false, 0, false));
    assert!(!provider_recovery_allowed(true, true, 0, false));
    assert!(provider_recovery_allowed(false, false, 1, true));
    assert!(!provider_recovery_allowed(
        false,
        false,
        MAX_PROVIDER_RECOVERY_ATTEMPTS,
        true
    ));
    assert!(!provider_recovery_allowed(false, false, 0, false));
}
#[test]
fn adapter_retry_exhaustion_is_terminal_without_another_runtime_cycle() {
    let failure = || {
        vec![
            ProviderEvent::Retrying {
                attempt: 6,
                max_attempts: 7,
                delay_seconds: 60,
                category: ErrorCategory::Protocol,
            },
            ProviderEvent::Failed(
                AgentError::new(
                    ErrorCategory::Protocol,
                    "access unavailable",
                    RetryGuidance::RetryAfterBackoff,
                )
                .unwrap(),
            ),
        ]
    };
    let bed = make_bed(
        Limits::m0_test(),
        true,
        vec![failure(), stop_turn("must not run")],
        None,
        None,
    );
    let run = run_id("retry-exhausted");
    test_rt().block_on(async {
        install(&bed, active_for(&run)).await;
        let terminal = bed
            .runtime
            .on_calling_model(&run)
            .await
            .expect_err("completed");
        assert_eq!(terminal.outcome, RunOutcome::Failed);
        assert_eq!(
            terminal.error.expect("keeps its cause").category(),
            ErrorCategory::Protocol
        );
    });
    assert_eq!(
        bed.provider.requests.lock().unwrap().len(),
        1,
        "an exhausted adapter schedule must not start another runtime cycle"
    );
}
#[test]
fn access_recovery_reuses_prepared_request_beyond_turn_budget() {
    let mut limits = Limits::m0_test();
    limits.max_model_turns_per_run = 1;
    let failure = |category| {
        vec![ProviderEvent::Failed(
            AgentError::new(
                category,
                "access unavailable",
                RetryGuidance::RetryAfterBackoff,
            )
            .unwrap(),
        )]
    };
    let bed = make_bed(
        limits,
        true,
        vec![
            failure(ErrorCategory::Authentication),
            failure(ErrorCategory::RateLimited),
            stop_turn("recovered"),
        ],
        None,
        None,
    );
    let run = run_id("access-recovery");
    test_rt().block_on(async {
        install(&bed, active_for(&run)).await;
        let terminal = bed
            .runtime
            .on_calling_model(&run)
            .await
            .expect_err("completed");
        assert_eq!(terminal.outcome, RunOutcome::Completed);
        assert_eq!(inspect(&bed, |active| active.turns_used).await, Some(1));
        assert!(bed.shared.state.lock().await.quarantine.is_empty());
    });
    let requests = bed.provider.requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    assert_ne!(requests[0].turn(), requests[1].turn());
    assert_ne!(requests[1].turn(), requests[2].turn());
    assert_eq!(
        requests[0].clone().with_turn(requests[1].turn().clone()),
        requests[1]
    );
    assert_eq!(
        requests[1].clone().with_turn(requests[2].turn().clone()),
        requests[2]
    );
}
#[test]
fn access_recovery_classification_does_not_retry_integrity_or_local_failures() {
    for category in [
        ErrorCategory::InvalidInput,
        ErrorCategory::Internal,
        ErrorCategory::ResourceLimit,
        ErrorCategory::StorageFailure,
        ErrorCategory::PermissionDenied,
        ErrorCategory::Protocol,
        ErrorCategory::Cancelled,
        ErrorCategory::Authentication,
        ErrorCategory::RateLimited,
        ErrorCategory::Timeout,
    ] {
        assert!(!provider_access_failure(&runtime_error(
            category,
            "terminal failure"
        )));
    }
    let transport = AgentError::new(
        ErrorCategory::Protocol,
        "transport unavailable",
        RetryGuidance::RetryAfterBackoff,
    )
    .unwrap();
    assert!(provider_access_failure(&transport));
}
#[test]
fn task_responses_after_deadline_never_complete_or_admit_tools() {
    for events in [
        stop_turn("late answer"),
        vec![
            ProviderEvent::ToolCallReady(
                CallCandidate::new("candidate", "reference", "host_read", "{}").unwrap(),
            ),
            ProviderEvent::TurnFinished(TurnFinished::new(
                FinishReason::ToolCalls,
                Usage::new(None, None, UsageFinality::Final),
                None,
            )),
        ],
    ] {
        let bed = make_bed(Limits::m0_test(), true, Vec::new(), None, None);
        let run = run_id("late-provider-response");
        test_rt().block_on(async {
            let mut active = active_for(&run);
            active.deadline = StdInstant::now();
            let original = active.conversation.clone();
            install(&bed, active).await;
            let terminal = bed
                .runtime
                .ingest_model_batch(
                    &run,
                    &turn_id("late"),
                    events,
                    &mut StreamedPrefix::default(),
                )
                .await
                .expect_err("the run deadline cannot lose to response acceptance");
            assert_eq!(terminal.outcome, RunOutcome::LimitReached);
            assert_eq!(
                inspect(&bed, |active| active.conversation.clone()).await,
                Some(original)
            );
            assert_eq!(
                inspect(&bed, |active| (
                    active.turns_used,
                    active.calls_used,
                    active.queue.len()
                ))
                .await,
                Some((0, 0, 0))
            );
            assert_eq!(bed.read.execution_count(), 0);
        });
    }
}
#[test]
fn repeated_partial_access_failures_share_increasing_backoff_without_spending_turns() {
    assert_eq!(
        (0..8)
            .map(|attempt| provider_recovery_delay(attempt).as_secs())
            .collect::<Vec<_>>(),
        vec![1, 2, 5, 10, 30, 60, 60, 60]
    );
    assert_eq!(provider_recovery_delay(usize::MAX).as_secs(), 60);
    let failure = || {
        let mut correlation = nxa_core::CorrelationData::new();
        correlation
            .push("phase", "response_stream")
            .expect("static phase is safe");
        vec![
            ProviderEvent::TextDelta {
                item_key: "partial".into(),
                text: "private partial output".into(),
            },
            ProviderEvent::Failed(
                AgentError::with_correlation(
                    ErrorCategory::Protocol,
                    "provider stream ended without termination",
                    correlation,
                    RetryGuidance::RetryAfterBackoff,
                )
                .unwrap(),
            ),
        ]
    };
    let mut limits = Limits::m0_test();
    limits.max_model_turns_per_run = 1;
    let bed = make_bed(
        limits,
        true,
        vec![failure(), failure(), stop_turn("recovered")],
        None,
        None,
    );
    let capture = DiagnosticCapture::default();
    let runtime = bed.runtime.clone().with_diagnostic_writer(capture.clone());
    let run = run_id("partial-backoff");
    test_rt().block_on(async {
        install(&bed, active_for(&run)).await;
        for attempt in 1..=2 {
            assert!(matches!(
                runtime.on_calling_model(&run).await,
                Ok(RunState::CallingModel)
            ));
            assert_eq!(
                inspect(&bed, |active| (
                    active.turns_used,
                    active.access_failure_attempts
                ))
                .await,
                Some((0, attempt))
            );
        }
        assert_eq!(
            runtime
                .on_calling_model(&run)
                .await
                .expect_err("completed")
                .outcome,
            RunOutcome::Completed
        );
        assert_eq!(
            inspect(&bed, |active| (
                active.turns_used,
                active.access_failure_attempts
            ))
            .await,
            Some((1, 0))
        );
    });
    let log = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
    assert!(log.contains("attempt=1/3"));
    assert!(log.contains("delay_seconds=1 error_category=Protocol"));
    assert!(log.contains("attempt=2/3"));
    assert!(log.contains("delay_seconds=2 error_category=Protocol"));
    assert!(log.contains(
        "phase=response_stream http_status=none message=provider stream ended without termination"
    ));
    assert!(!log.contains("private"));
    let requests = bed.provider.requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    assert_ne!(
        requests[0], requests[1],
        "recovery is a fresh request, not a replay"
    );
    assert!(requests[1].context_note().contains("discarded"));
}
#[test]
fn reasoning_output_limit_replays_pi_measurements_without_replaying_content() {
    let truncated = |bytes, input| {
        vec![
            ProviderEvent::ReasoningDelta {
                text: "r".repeat(bytes),
            },
            ProviderEvent::TurnFinished(TurnFinished::new(
                FinishReason::OutputLimit,
                Usage::new(Some(input), Some(16_384), UsageFinality::Final),
                None,
            )),
        ]
    };
    for (supported, succeeds, window, cap, expected_cap) in [
        (true, false, 1_000_000, Some(16_384), 16_384),
        (false, false, 1_000_000, Some(16_384), 16_384),
        (true, true, 1_000_000, None, 65_536),
        (true, true, 4096, Some(512), 512),
    ] {
        let limited = if cap == Some(512) {
            vec![
                ProviderEvent::ReasoningDelta {
                    text: "private".into(),
                },
                output_limit_turn().pop().unwrap(),
            ]
        } else {
            truncated(55_221, 1534)
        };
        let second = if succeeds {
            stop_turn("accepted")
        } else {
            truncated(58_294, 1582)
        };
        let mut bed = make_bed(Limits::m0_test(), true, vec![limited, second], None, None);
        bed.provider
            .reduce_reasoning
            .store(supported, Ordering::Relaxed);
        let capture = DiagnosticCapture::default();
        let runtime = bed.runtime.clone().with_diagnostic_writer(capture.clone());
        let run = run_id("reasoning-limit");
        test_rt().block_on(async {
            let mut active = active_for(&run);
            active.context_management.window = Some(
                nxa_core::ContextWindow::new(window, nxa_core::ContextWindowSource::Configured)
                    .unwrap(),
            );
            active.context_management.max_output_tokens = cap;
            active
                .conversation
                .push(ModelContextItem::user_text("task").unwrap());
            install(&bed, active).await;
            let first = runtime.on_calling_model(&run).await;
            let result = if supported {
                assert!(matches!(first, Ok(RunState::CallingModel)));
                runtime.on_calling_model(&run).await
            } else {
                first
            };
            let end = result.unwrap_err();
            if succeeds {
                assert_eq!(end.outcome, RunOutcome::Completed);
            } else {
                assert_eq!(end.outcome, RunOutcome::LimitReached);
                assert!(end.error.unwrap().message().contains("during reasoning"));
            }
            assert_eq!(
                inspect(&bed, |a| a.turns_used).await,
                Some(if supported { 2 } else { 1 })
            );
            assert_eq!(
                inspect(&bed, |a| a.conversation.len()).await,
                Some(if succeeds { 2 } else { 1 })
            );
        });
        let requests = bed.provider.requests.lock().unwrap();
        assert_eq!(requests.len(), if supported { 2 } else { 1 });
        assert_eq!(requests[0].reasoning_effort(), None);
        for request in requests.iter() {
            assert_eq!(request.max_output_tokens(), Some(expected_cap));
            assert_eq!(request.conversation(), requests[0].conversation());
        }
        if supported {
            assert_eq!(
                requests[1].reasoning_effort(),
                Some(nxa_core::ReasoningEffort::Low)
            );
        }
        let mut retries = Vec::new();
        while let Ok(event) = bed.control.try_recv() {
            if let EventPayload::ModelResponseDiscarded {
                output_limit,
                retry,
                ..
            } = event.payload()
            {
                assert_eq!(*output_limit, Some(OutputLimitNotice::Reasoning));
                retries.push(*retry);
            }
        }
        assert_eq!(
            retries,
            if supported && !succeeds {
                vec![true, false]
            } else {
                vec![supported]
            }
        );
        let log = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
        assert!(
            log.contains(if supported {
                "adjustment=lower_reasoning"
            } else {
                "adjustment=stop"
            }),
            "{log}"
        );
        if supported && !succeeds {
            assert!(
                log.contains("reasoning_bytes=58294") && log.contains("previous=Some(Reasoning)")
            );
        }
    }
}
#[test]
fn output_limit_distinguishes_progress_text_and_empty_batches() {
    let text = ProviderEvent::TextDelta {
        item_key: "answer".into(),
        text: "fragment".into(),
    };
    let progress = ProviderEvent::ToolCallDelta {
        item_key: "call".into(),
        assembled_bytes: 21,
    };
    for (kind, mut batch) in [
        (OutputLimitNotice::Empty, vec![]),
        (OutputLimitNotice::Text, vec![text.clone()]),
        (OutputLimitNotice::Tool, vec![progress.clone()]),
        (
            OutputLimitNotice::Tool,
            vec![
                ProviderEvent::ReasoningDelta {
                    text: "private".into(),
                },
                text,
                progress,
            ],
        ),
    ] {
        let mut bed = make_bed(Limits::m0_test(), true, vec![], None, None);
        let run = run_id("limit-kind");
        batch.extend(output_limit_turn());
        test_rt().block_on(async {
            install(&bed, active_for(&run)).await;
            let result = bed
                .runtime
                .ingest_model_batch(&run, &turn_id("cut"), batch, &mut StreamedPrefix::default())
                .await;
            assert!(matches!(result, Ok(RunState::CallingModel)));
            assert_eq!(
                inspect(&bed, |a| a.pending_output_retry).await,
                Some(Some(kind))
            );
            assert_eq!(inspect(&bed, |a| a.call_seq).await, Some(0));
        });
        assert!(std::iter::from_fn(|| bed.control.try_recv().ok()).any(|event| matches!(event.payload(),
            EventPayload::ModelResponseDiscarded {output_limit: Some(actual), retry: true, ..} if *actual == kind)));
    }
}
#[test]
fn repeated_output_limit_recovery_stops_after_one_retry() {
    let mut limits = Limits::m0_test();
    limits.max_model_turns_per_run = 3;
    let bed = make_bed(limits, true, Vec::new(), None, None);
    let run = run_id("repeated-output-limit");
    test_rt().block_on(async {
        install(&bed, active_for(&run)).await;
        for used in 1..=2 {
            let result = bed
                .runtime
                .ingest_model_batch(
                    &run,
                    &turn_id("limited"),
                    output_limit_turn(),
                    &mut StreamedPrefix::default(),
                )
                .await;
            if used == 1 {
                assert!(matches!(result, Ok(RunState::CallingModel)));
            } else {
                assert_limit(result, "model output limit reached");
            }
            assert_eq!(inspect(&bed, |active| active.turns_used).await, Some(used));
            assert_eq!(inspect(&bed, |active| active.calls_used).await, Some(0));
        }
    });
}
#[test]
fn output_limit_diagnostics_correlate_run_turn_and_terminal_without_content() {
    let bed = make_bed(Limits::m0_test(), true, Vec::new(), None, None);
    let capture = DiagnosticCapture::default();
    let runtime = bed.runtime.clone().with_diagnostic_writer(capture.clone());
    let run = run_id("diagnostic-run");
    test_rt().block_on(async {
        let mut active = active_for(&run);
        active
            .conversation
            .push(ModelContextItem::user_text("private-prompt").unwrap());
        install(&bed, active).await;
        let mut events = vec![
            ProviderEvent::TextDelta {
                item_key: "private-item".into(),
                text: "private-response".into(),
            },
            ProviderEvent::ReasoningDelta {
                text: "private-reasoning".into(),
            },
            ProviderEvent::ToolCallReady(
                CallCandidate::new(
                    "private-candidate",
                    "private-provider-reference",
                    "host_read",
                    r#"{"value":"private-payload-and-credential"}"#,
                )
                .unwrap(),
            ),
        ];
        events.extend(output_limit_turn());
        assert!(matches!(
            runtime
                .ingest_model_batch(
                    &run,
                    &turn_id("diagnostic-turn"),
                    events,
                    &mut StreamedPrefix::default()
                )
                .await,
            Ok(RunState::CallingModel)
        ));
        runtime
            .finish_run(
                &run,
                RunOutcome::LimitReached,
                Some(runtime_error(
                    ErrorCategory::ResourceLimit,
                    "model output limit reached",
                )),
            )
            .await;
    });
    let log = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
    assert!(log.contains("model output limit: run=run-diagnostic-run turn=turn-diagnostic-turn text_bytes=16 reasoning_bytes=17"), "{log}");
    assert!(log.contains("recovery_attempted=true"));
    assert!(log.contains("run finished run=run-diagnostic-run outcome=LimitReached error_category=Some(ResourceLimit)"));
    assert!(log.contains("source_persistence=Ephemeral adapter="));
    assert!(log.contains(" turns=1 calls=0 elapsed_ms="));
    assert!(
        log.contains("output_limit_recovery_used=true data_dropped=false terminal_delivery=Sent")
    );
    for private in [
        "private-item",
        "private-response",
        "private-reasoning",
        "private-prompt",
        "private-candidate",
        "private-provider-reference",
        "private-payload-and-credential",
        "model output limit reached",
    ] {
        assert!(!log.contains(private), "diagnostics must exclude content");
    }
}
#[test]
fn output_limit_recovery_never_allocates_calls_or_replays_partial_context() {
    let bed = make_bed(Limits::m0_test(), true, Vec::new(), None, None);
    let run = run_id("output-limit-discard");
    test_rt().block_on(async {
        let active = active_for(&run);
        let conversation = active.conversation.clone();
        install(&bed, active).await;
        let mut events = vec![
            ProviderEvent::TextDelta {
                item_key: "partial".into(),
                text: "unfinished".into(),
            },
            ProviderEvent::ReasoningDelta {
                text: "private unfinished reasoning".into(),
            },
            ProviderEvent::ToolCallDelta {
                item_key: "partial-call".into(),
                assembled_bytes: 9,
            },
            ProviderEvent::ToolCallReady(
                CallCandidate::new("candidate", "ref", "host_read", "{\"partial\":").unwrap(),
            ),
        ];
        events.extend(output_limit_turn());
        assert!(matches!(
            bed.runtime
                .ingest_model_batch(
                    &run,
                    &turn_id("truncated"),
                    events,
                    &mut StreamedPrefix::default()
                )
                .await,
            Ok(RunState::CallingModel)
        ));
        let state = bed.shared.state.lock().await;
        let active = state.active.as_ref().unwrap();
        assert!(active.output_limit_recovery_used);
        assert_eq!(active.turns_used, 1);
        assert_eq!(active.call_seq, 0);
        assert_eq!(active.calls_used, 0);
        assert!(active.queue.is_empty());
        assert!(active.current.is_none());
        assert!(active.pending.is_empty());
        assert_eq!(active.conversation, conversation);
        assert_eq!(active.source_cursor, 0);
        assert!(active.context_note.is_empty());
        assert!(active.continuation.is_none());
        assert_eq!(
            active.last_usage,
            Some(Usage::new(Some(3), Some(4), UsageFinality::Final))
        );
        assert_eq!(bed.read.execution_count(), 0);
    });
}
#[test]
fn consecutive_task_output_limits_stop_after_one_recovery() {
    let bed = make_bed(Limits::m0_test(), true, Vec::new(), None, None);
    let run = run_id("output-limit-consecutive");
    test_rt().block_on(async {
        install(&bed, active_for(&run)).await;
        assert!(matches!(
            bed.runtime
                .ingest_model_batch(
                    &run,
                    &turn_id("first-limit"),
                    output_limit_turn(),
                    &mut StreamedPrefix::default(),
                )
                .await,
            Ok(RunState::CallingModel)
        ));
        let terminal = bed
            .runtime
            .ingest_model_batch(
                &run,
                &turn_id("second-limit"),
                output_limit_turn(),
                &mut StreamedPrefix::default(),
            )
            .await
            .expect_err("second consecutive limit must terminate the run");
        assert_eq!(terminal.outcome, RunOutcome::LimitReached);
        assert_eq!(
            terminal.error.unwrap().category(),
            ErrorCategory::ResourceLimit
        );
        assert_eq!(
            inspect(&bed, |active| active.pending_output_retry).await,
            Some(Some(OutputLimitNotice::Empty))
        );
        assert!(
            inspect(&bed, |active| active.output_limit_recovery_used)
                .await
                .unwrap()
        );
    });
}
#[test]
fn output_limit_recovery_respects_opaque_state_turn_budget_and_controls() {
    for guard in [
        "opaque",
        "response-opaque",
        "incompatible",
        "turns",
        "cancelled",
        "deadline",
    ] {
        let limits = Limits::m0_test();
        let bed = make_bed(limits, true, Vec::new(), None, None);
        let run = run_id("output-limit-guard");
        let mut active = active_for(&run);
        match guard {
            "opaque" => {
                active.continuation = Some(
                    ContinuationData::new(
                        nxa_core::DEFAULT_ADAPTER_IDENTITY,
                        "cov-profile",
                        vec![1, 2],
                    )
                    .unwrap(),
                )
            }
            "turns" => active.turns_used = limits.max_model_turns_per_run - 1,
            "cancelled" => active.token.cancel(),
            "deadline" => active.deadline = StdInstant::now() - Duration::from_secs(1),
            "response-opaque" | "incompatible" => {}
            _ => unreachable!(),
        }
        let continuation = active.continuation.clone();
        test_rt().block_on(async {
            install(&bed, active).await;
            let events = if matches!(guard, "response-opaque" | "incompatible") {
                vec![ProviderEvent::TurnFinished(nxa_core::TurnFinished::new(
                    FinishReason::OutputLimit,
                    Usage::new(Some(3), Some(4), UsageFinality::Final),
                    Some(
                        ContinuationData::new(
                            if guard == "incompatible" {
                                "wrong-adapter"
                            } else {
                                nxa_core::DEFAULT_ADAPTER_IDENTITY
                            },
                            "cov-profile",
                            vec![3, 4],
                        )
                        .unwrap(),
                    ),
                ))]
            } else {
                output_limit_turn()
            };
            let result = bed
                .runtime
                .ingest_model_batch(
                    &run,
                    &turn_id("guard"),
                    events,
                    &mut StreamedPrefix::default(),
                )
                .await;
            match guard {
                "cancelled" => assert_cancelled(result),
                "deadline" => assert_limit(
                    result,
                    "run duration exhausted before accepting provider response",
                ),
                "incompatible" => {
                    let Err(terminal) = result else {
                        panic!("incompatible continuation must fail");
                    };
                    assert_eq!(terminal.outcome, RunOutcome::Failed);
                    assert_eq!(
                        terminal.error.unwrap().category(),
                        ErrorCategory::UnsupportedCapability
                    );
                }
                _ => assert_limit(result, "model output limit reached"),
            }
            assert_eq!(
                inspect(&bed, |active| active.continuation.clone()).await,
                Some(continuation)
            );
            assert_eq!(inspect(&bed, |active| active.calls_used).await, Some(0));
            assert_eq!(bed.provider.call_count(), 0);
        });
    }
}
#[test]
fn recovered_output_limit_rechecks_controls_before_next_request() {
    for cancel in [true, false] {
        let bed = make_bed(
            Limits::m0_test(),
            true,
            vec![stop_turn("unreachable")],
            None,
            None,
        );
        let run = run_id("output-limit-next-request");
        test_rt().block_on(async {
            install(&bed, active_for(&run)).await;
            assert!(matches!(
                bed.runtime
                    .ingest_model_batch(
                        &run,
                        &turn_id("recovery"),
                        output_limit_turn(),
                        &mut StreamedPrefix::default()
                    )
                    .await,
                Ok(RunState::CallingModel)
            ));
            {
                let mut state = bed.shared.state.lock().await;
                let active = state.active.as_mut().unwrap();
                if cancel {
                    active.token.cancel();
                } else {
                    active.deadline = StdInstant::now() - Duration::from_secs(1);
                }
            }
            let result = bed.runtime.on_calling_model(&run).await;
            if cancel {
                assert_cancelled(result);
            } else {
                assert_limit(result, "run duration exhausted");
            }
            assert_eq!(bed.provider.call_count(), 0);
        });
    }
}
#[test]
fn invalid_output_limit_batch_does_not_enable_recovery() {
    let mut limits = Limits::m0_test();
    limits.max_arg_assembly_bytes = 8;
    let bed = make_bed(limits, true, Vec::new(), None, None);
    let run = run_id("invalid-output-limit");
    test_rt().block_on(async {
        install(&bed, active_for(&run)).await;
        let mut events = vec![ProviderEvent::ToolCallDelta {
            item_key: "oversized".into(),
            assembled_bytes: 9,
        }];
        events.extend(output_limit_turn());
        let result = bed
            .runtime
            .ingest_model_batch(
                &run,
                &turn_id("invalid"),
                events,
                &mut StreamedPrefix::default(),
            )
            .await;
        assert!(matches!(
            result,
            Err(Terminal {
                outcome: RunOutcome::Failed,
                ..
            })
        ));
        assert_eq!(
            inspect(&bed, |active| active.output_limit_recovery_used).await,
            Some(false)
        );
        assert_eq!(inspect(&bed, |active| active.turns_used).await, Some(0));
        assert_eq!(bed.provider.call_count(), 0);
    });
}
#[test]
fn an_exhausted_run_deadline_refuses_the_next_step() {
    let bed = make_bed(Limits::m0_test(), true, Vec::new(), None, None);
    let run = run_id("deadline");
    let rt = test_rt();
    rt.block_on(async {
        let mut active = active_for(&run);
        active.started = StdInstant::now() - Duration::from_secs(120);
        active.deadline = StdInstant::now() - Duration::from_secs(60);
        install(&bed, active).await;

        assert_limit(
            bed.runtime.on_preparing(&run).await,
            "run duration exhausted",
        );
        assert_limit(
            bed.runtime.on_calling_model(&run).await,
            "run duration exhausted",
        );
        assert_limit(
            bed.runtime.on_validating(&run).await,
            "run duration exhausted",
        );
        assert_eq!(
            bed.provider.call_count(),
            0,
            "an exhausted run never reaches the provider"
        );
    });
}
#[test]
fn validating_refuses_an_exhausted_concurrent_operation_budget() {
    let mut limits = Limits::m0_test();
    limits.max_concurrent_ops = 1;
    let bed = make_bed(limits, true, Vec::new(), None, None);
    let run = run_id("concurrency");
    let rt = test_rt();
    rt.block_on(async {
        let call = write_call(&run, call_id("queued"));
        let approval = approval_id("pending");
        let mut active = active_for(&run);
        active.queue.push_back(QueuedCall {
            call: call.clone(),
            item_key: "item-0".to_owned(),
            provider_ref: "prov-ref-0".to_owned(),
            needs_approval: true,
            access: ToolAccess::Mutation,
        });
        active.pending.insert(
            approval.clone(),
            PendingApproval {
                binding: binding_for(&run, &call, approval, Duration::from_secs(60)),
                run_tool: false,
                directory: None,
            },
        );
        install(&bed, active).await;

        assert_limit(
            bed.runtime.on_validating(&run).await,
            "concurrent operation budget exhausted",
        );
        assert_eq!(
            inspect(&bed, |active| active.pending.len()).await,
            Some(1),
            "the live grant is neither consumed nor abandoned"
        );
        assert_eq!(
            inspect(&bed, |active| active.outcome_slot.is_none()).await,
            Some(true),
            "a refused validation records no call outcome"
        );
        assert_eq!(bed.write.execution_count(), 0);
    });
}
#[test]
fn awaiting_a_zero_remaining_wait_re_measures_instead_of_sleeping() {
    let bed = make_bed(Limits::m0_test(), true, Vec::new(), None, None);
    let run = run_id("awaiting-zero-wait");
    let rt = test_rt();
    rt.block_on(async {
        // The grant expires at the current reading: the wait measure is
        // zero, so the step re-measures rather than sleeping on nothing.
        let call = read_call(&run, call_id("zero-wait"));
        let approval = approval_id("zero");
        let mut active = active_for(&run);
        active.phase = RunState::AwaitingApproval;
        let now_elapsed = active.started.elapsed();
        active.current = Some(current_call(
            &call,
            Some(binding_for(&run, &call, approval, now_elapsed)),
        ));
        install(&bed, active).await;

        let step = bed.runtime.on_awaiting(&run).await;
        assert!(matches!(step, Ok(RunState::RecordingResult)));
        assert_eq!(
            inspect(&bed, recorded).await,
            Some((
                ExecutionStatus::Denied,
                EffectState::NotStarted,
                "approval expired".to_owned(),
            )),
            "a zero remaining wait resolves the expiry, never a busy loop"
        );
    });
}
#[test]
fn tool_deadline_expiring_during_intent_persistence_never_dispatches_or_ends_run() {
    struct IntentStore(Gate);
    impl SessionStore for IntentStore {
        fn list_sessions(&self, _: usize) -> Result<Vec<nxa_core::SessionMetadata>, AgentError> {
            Ok(Vec::new())
        }
        fn load_session(&self, _: &SessionId) -> Result<SessionCheckpoint, AgentError> {
            unreachable!("test installs an active run")
        }
        fn save_checkpoint(&mut self, _: &SessionCheckpoint) -> Result<(), AgentError> {
            Ok(())
        }
        fn record_intent(&mut self, _: &ToolIntentRecord) -> Result<(), AgentError> {
            self.0.wait();
            Ok(())
        }
        fn record_outcome(&mut self, _: &ToolOutcomeRecord) -> Result<(), AgentError> {
            Ok(())
        }
    }
    let (gate, mut handle) = gate();
    let read = Arc::new(ScriptedTool::new("host_read", None));
    let mut limits = Limits::m0_test();
    limits.per_tool_timeout = Duration::from_millis(50);
    let (runtime, mut streams) = Runtime::try_new_with_session_store(
        RuntimeConfig {
            limits,
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        Arc::new(ScriptedProvider::new(Vec::new())),
        vec![ToolRegistration::read(read.clone())],
        ModelInstructions::default(),
        Box::new(IntentStore(gate)),
    )
    .unwrap();
    let run = run_id("intent-tool-timeout");
    let call = read_call(&run, call_id("not-dispatched"));
    let mut active = active_for(&run);
    active.current = Some(current_call(&call, None));
    test_rt().block_on(async {
        runtime.shared.state.lock().await.active = Some(active);
        let (step, ()) = tokio::join!(runtime.on_executing(&run), async {
            handle.entered.recv().await.unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
            handle.release.send(()).unwrap();
        });
        assert!(matches!(step, Ok(RunState::RecordingResult)));
        assert_eq!(read.execution_count(), 0);
        assert!(
            streams.control.try_recv().is_err(),
            "no ToolStarted before dispatch"
        );
        let state = runtime.shared.state.lock().await;
        let active = state.active.as_ref().unwrap();
        let (_, outcome) = active.outcome_slot.as_ref().unwrap();
        assert_eq!(outcome.status(), ExecutionStatus::TimedOut);
        assert_eq!(outcome.effect(), EffectState::NotStarted);
        assert_eq!(outcome.evidence(), Evidence::HostObserved);
        assert!(
            active.force_terminal.is_none(),
            "only the call deadline expired"
        );
        assert!(!active.current.as_ref().unwrap().dispatched);
        assert!(state.quarantine.is_empty());
    });
}
#[test]
fn delayed_unavailable_backend_wakes_blocked_provider() {
    let (gate, mut provider_gate) = gate();
    let bed = make_bed(Limits::m0_test(), true, Vec::new(), Some(gate), None);
    let run = run_id("delayed-backend-provider");
    test_rt().block_on(async {
        install(&bed, active_for(&run)).await;
        let (result, ()) = tokio::join!(
            tokio::time::timeout(Duration::from_secs(2), bed.runtime.on_calling_model(&run)),
            async {
                provider_gate.entered.recv().await.unwrap();
                let outcome = timeout_outcome("late completion");
                let handle = tokio::spawn(async move { (outcome, BackendState::Unavailable) });
                bed.runtime
                    .quarantine_tool(&run, call_id("delayed"), handle)
                    .await;
            }
        );
        let terminal = match result.expect("provider wait must wake promptly") {
            Err(terminal) => terminal,
            Ok(_) => panic!("unavailable backend must stop the provider wait"),
        };
        assert_eq!(terminal.outcome, RunOutcome::Failed);
        assert_eq!(
            terminal.error.as_ref().map(AgentError::category),
            Some(ErrorCategory::ToolFailure)
        );
        assert!(!bed.shared.state.lock().await.quarantine.is_empty());
        provider_gate.release.send(()).unwrap();
    });
}
