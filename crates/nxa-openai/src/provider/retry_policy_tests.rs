use super::*;
use nxa_core::CancellationToken;

#[test]
fn context_discovery_cache_reuses_positive_and_negative_results() {
    let now = Instant::now();
    let key = format!("cache-test-{}", std::process::id());
    assert_eq!(cached_context_window(&key, now), None);
    store_context_window(&key, Some(1_234), now);
    assert_eq!(
        cached_context_window(&key, now + Duration::from_secs(1)),
        Some(Some(1_234))
    );
    assert_eq!(
        cached_context_window(&key, now + CONTEXT_DISCOVERY_TTL + Duration::from_secs(1)),
        None
    );

    let negative = format!("{key}-negative");
    store_context_window(&negative, None, now);
    assert_eq!(
        cached_context_window(&negative, now + Duration::from_secs(1)),
        Some(None)
    );
    assert_eq!(
        cached_context_window(
            &negative,
            now + CONTEXT_DISCOVERY_NEGATIVE_TTL + Duration::from_secs(1)
        ),
        None
    );
}

#[test]
fn discovery_only_shares_definitive_metadata_answers() {
    assert!(ContextDiscovery::found(4096).cacheable);
    assert!(ContextDiscovery::absent().cacheable);
    assert!(!ContextDiscovery::unknown().cacheable);

    let failed = ollama_discovery(None);
    assert_eq!(failed.window, None);
    assert!(!failed.cacheable, "transient failures must stay retryable");

    for body in [
        b"not json".as_slice(),
        b"{}",
        br#"{"error":"unauthorized"}"#,
        br#"{"model_info":{"qwen.context_length":"invalid"}}"#,
    ] {
        let discovery = ollama_discovery(Some(body.to_vec()));
        assert_eq!(discovery.window, None);
        assert!(!discovery.cacheable);
    }

    let found = ollama_discovery(Some(br#"{"parameters":"num_ctx 4096"}"#.to_vec()));
    assert_eq!(found.window, Some(4096));
    assert!(found.cacheable);
}

#[test]
fn address_lookup_capacity_is_released_with_the_slot() {
    static ACTIVE: Mutex<usize> = Mutex::new(0);
    let mut slots = (0..MAX_CONCURRENT_ADDRESS_LOOKUPS)
        .map(|_| {
            SetupWorkerSlot::acquire(&ACTIVE, MAX_CONCURRENT_ADDRESS_LOOKUPS).expect("lookup slot")
        })
        .collect::<Vec<_>>();
    assert!(SetupWorkerSlot::acquire(&ACTIVE, MAX_CONCURRENT_ADDRESS_LOOKUPS).is_none());
    drop(slots.pop());
    assert!(SetupWorkerSlot::acquire(&ACTIVE, MAX_CONCURRENT_ADDRESS_LOOKUPS).is_some());
}

#[test]
fn retry_fits_only_before_the_call_deadline() {
    let now = Instant::now();
    assert!(retry_fits(
        Some(now + Duration::from_secs(5)),
        Duration::from_secs(1)
    ));
    assert!(!retry_fits(
        Some(now + Duration::from_secs(1)),
        Duration::from_secs(2)
    ));
    assert!(retry_fits(None, Duration::from_secs(3_600)));
    assert!(!retry_fits(Some(now), Duration::ZERO));
}

#[test]
fn custom_settings_select_timeouts_and_cap_each_call() {
    let settings = ProviderSettings {
        connect_timeout_seconds: 7,
        context_discovery_timeout_seconds: 11,
        fallback_call_timeout_seconds: 19,
        retry_backoff_seconds: vec![3, 9],
    };
    let provider = OpenAiProvider::new(
        "http://localhost/v1",
        CredentialRef::env_var("NXA_TEST_UNUSED_TOKEN").unwrap(),
        "model",
    )
    .unwrap()
    .with_operational_settings(&settings)
    .unwrap();
    assert_eq!(provider.operational_settings, settings);
    let now = Instant::now();
    assert_eq!(
        call_deadline(None, &settings, now),
        now + Duration::from_secs(19)
    );
    for seconds in [2, 30] {
        let deadline = now + Duration::from_secs(seconds);
        assert_eq!(
            call_deadline(Some(deadline), &settings, now),
            deadline.min(now + Duration::from_secs(19))
        );
        assert_eq!(
            connect_timeout_for(Duration::from_secs(7), Some(deadline), now),
            Duration::from_secs(seconds.min(7))
        );
    }
    assert_eq!(
        connect_timeout_for(Duration::from_secs(7), None, now),
        Duration::from_secs(7)
    );
    assert_eq!(
        connect_timeout_for(Duration::from_secs(7), Some(now), now),
        Duration::ZERO
    );
}

#[test]
fn custom_retry_schedule_is_used_once_and_then_stops() {
    let settings = ProviderSettings {
        retry_backoff_seconds: vec![3, 9],
        fallback_call_timeout_seconds: 17,
        ..ProviderSettings::default()
    };
    let context = ProviderContext::new(Duration::ZERO, false, None);
    let mut attempts = 0;
    let mut waits = Vec::new();
    let events = retry_exchange(
        &settings,
        &context,
        None,
        &|_| {},
        |_| {
            attempts += 1;
            vec![status_error(503)]
        },
        |_, _, delay| {
            waits.push(delay);
            Ok(())
        },
    );
    assert_eq!(attempts, 3);
    assert_eq!(waits, [3, 9].map(Duration::from_secs));
    assert!(
        matches!(events.as_slice(), [ProviderEvent::Failed(error)] if error.retry() == RetryGuidance::RetryAfterBackoff)
    );
    assert_eq!(retry_delay(&settings, 0), Some(Duration::from_secs(3)));
    assert_eq!(retry_delay(&settings, 1), Some(Duration::from_secs(9)));
    assert_eq!(retry_delay(&settings, 2), None);
}

#[test]
fn public_operational_settings_are_validated_defensively() {
    let defaults = ProviderSettings::default();
    assert_eq!(defaults.connect_timeout_seconds, 10);
    assert_eq!(defaults.context_discovery_timeout_seconds, 10);
    assert_eq!(defaults.fallback_call_timeout_seconds, 600);
    assert!(OpenAiProvider::validate_operational_settings(&defaults).is_ok());
    for settings in [
        ProviderSettings {
            connect_timeout_seconds: 0,
            ..defaults.clone()
        },
        ProviderSettings {
            connect_timeout_seconds: 86_401,
            ..defaults.clone()
        },
        ProviderSettings {
            context_discovery_timeout_seconds: 0,
            ..defaults.clone()
        },
        ProviderSettings {
            context_discovery_timeout_seconds: 86_401,
            ..defaults.clone()
        },
        ProviderSettings {
            fallback_call_timeout_seconds: 0,
            ..defaults.clone()
        },
        ProviderSettings {
            fallback_call_timeout_seconds: 86_401,
            ..defaults.clone()
        },
        ProviderSettings {
            retry_backoff_seconds: vec![],
            ..defaults.clone()
        },
        ProviderSettings {
            retry_backoff_seconds: vec![0],
            ..defaults.clone()
        },
        ProviderSettings {
            retry_backoff_seconds: vec![3_601],
            ..defaults.clone()
        },
        ProviderSettings {
            retry_backoff_seconds: vec![2, 1],
            ..defaults.clone()
        },
        ProviderSettings {
            retry_backoff_seconds: vec![1; 9],
            ..defaults.clone()
        },
    ] {
        assert!(OpenAiProvider::validate_operational_settings(&settings).is_err());
    }
}

#[test]
fn retry_schedule_is_bounded_by_the_configured_delays() {
    let settings = ProviderSettings::default();
    assert_eq!(
        (0..6)
            .map(|retry| retry_delay(&settings, retry))
            .collect::<Vec<_>>(),
        vec![
            Some(std::time::Duration::from_secs(1)),
            Some(std::time::Duration::from_secs(2)),
            Some(std::time::Duration::from_secs(5)),
            Some(std::time::Duration::from_secs(10)),
            Some(std::time::Duration::from_secs(30)),
            Some(std::time::Duration::from_secs(60)),
        ]
    );
    for index in [6, 7, 100, usize::MAX] {
        assert_eq!(retry_delay(&settings, index), None);
    }
}

#[test]
fn only_transient_refusals_retry() {
    for status in [408, 425, 429, 500, 502, 503, 504, 520, 599] {
        assert_eq!(
            status_retry_guidance(status),
            RetryGuidance::RetryAfterBackoff,
            "status {status}"
        );
    }
    for status in [200, 301, 400, 401, 402, 403, 404, 413, 422, 431, 600] {
        assert_eq!(
            status_retry_guidance(status),
            RetryGuidance::DoNotRetry,
            "status {status}"
        );
    }
    assert_eq!(status_class(429).0, ErrorCategory::RateLimited);
    assert_eq!(status_class(401).0, ErrorCategory::Authentication);
    assert_eq!(status_class(403).0, ErrorCategory::Authentication);
    assert_eq!(status_class(402).0, ErrorCategory::PermissionDenied);
    assert!(matches!(status_error(402), ProviderEvent::Failed(error)
        if error.category() == ErrorCategory::PermissionDenied
            && error.message() == "provider payment is required"
            && error.retry() == RetryGuidance::DoNotRetry));
}

#[test]
fn connection_refusal_is_retryable_before_a_request_is_sent() {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let context = ProviderContext::new(Duration::ZERO, false, None);
    let error = connect_plain(
        "127.0.0.1",
        port,
        &context,
        Some(Instant::now() + Duration::from_secs(1)),
        None,
        Duration::from_secs(10),
    )
    .expect_err("closed port refuses connections");
    assert!(matches!(
        error,
        ProviderEvent::Failed(error) if error.retry() == RetryGuidance::RetryAfterBackoff
    ));
}

#[test]
fn connect_stage_expiry_is_retryable_while_overall_deadline_stays_timeout() {
    let context = ProviderContext::new(Duration::ZERO, false, None);
    let now = Instant::now();
    let stage = connect_plain(
        "127.0.0.1",
        1,
        &context,
        Some(now + Duration::from_secs(5)),
        Some(now),
        Duration::from_secs(1),
    )
    .expect_err("an expired connect stage fails without connecting");
    assert!(matches!(
        &stage,
        ProviderEvent::Failed(error)
            if error.category() == ErrorCategory::Protocol
                && error.message() == "provider is unreachable"
                && error.retry() == RetryGuidance::RetryAfterBackoff
                && error.correlation().iter().any(|(key, value)| {
                    key == "phase" && value == "connect"
                })
    ));
    let overall = connect_plain(
        "127.0.0.1",
        1,
        &context,
        Some(now - Duration::from_millis(1)),
        Some(now + Duration::from_secs(5)),
        Duration::from_secs(1),
    )
    .expect_err("an expired overall deadline stays a terminal timeout");
    assert!(matches!(
        overall,
        ProviderEvent::Failed(error)
            if error.category() == ErrorCategory::Timeout
                && error.retry() == RetryGuidance::DoNotRetry
    ));
}

#[test]
fn local_socket_failures_are_not_misclassified_as_remote_outages() {
    for kind in [
        std::io::ErrorKind::PermissionDenied,
        std::io::ErrorKind::OutOfMemory,
        std::io::ErrorKind::InvalidInput,
        std::io::ErrorKind::Other,
    ] {
        assert!(!retryable_connection_error(&std::io::Error::from(kind)));
    }
    assert!(retryable_connection_error(&std::io::Error::from(
        std::io::ErrorKind::ConnectionRefused
    )));
}

fn assert_category(events: &[ProviderEvent], category: ErrorCategory) {
    assert!(
        matches!(events, [ProviderEvent::Failed(error)] if error.category() == category),
        "{events:?}"
    );
}

#[test]
fn persistent_failures_stop_after_the_schedule_and_publish_retry_progress() {
    let context = ProviderContext::new(Duration::ZERO, false, None);
    let mut attempts = 0;
    let mut waits = Vec::new();
    let retries = std::sync::Mutex::new(Vec::new());
    let events = retry_exchange(
        &ProviderSettings::default(),
        &context,
        None,
        &|event| {
            if let ProviderEvent::Retrying {
                attempt,
                max_attempts,
                delay_seconds,
                category,
            } = event
            {
                retries.lock().expect("retry capture").push((
                    attempt,
                    max_attempts,
                    delay_seconds,
                    category,
                ));
            }
        },
        |_| {
            attempts += 1;
            vec![status_error(503)]
        },
        |_, deadline, delay| {
            assert!(
                deadline.is_some(),
                "deadline-free callers receive a fallback bound"
            );
            waits.push(delay);
            Ok(())
        },
    );
    assert_eq!(attempts, 7);
    assert_eq!(
        waits,
        (0..6)
            .map(|retry| retry_delay(&ProviderSettings::default(), retry).unwrap())
            .collect::<Vec<_>>()
    );
    let retries = retries.into_inner().expect("retry capture");
    assert_eq!(retries.len(), 6);
    assert_eq!(retries[0], (1, 7, 1, ErrorCategory::Protocol));
    assert_eq!(retries[5], (6, 7, 60, ErrorCategory::Protocol));
    assert!(
        matches!(events.as_slice(), [ProviderEvent::Failed(error)] if error.retry() == RetryGuidance::RetryAfterBackoff)
    );
}

#[test]
fn a_retry_that_cannot_start_before_the_deadline_keeps_the_original_failure() {
    for failure in [
        status_error(503),
        status_error_with_head(429, "retry-after: 3600\r\n"),
    ] {
        let settings = ProviderSettings {
            retry_backoff_seconds: vec![3],
            ..ProviderSettings::default()
        };
        let context = ProviderContext::new(Duration::ZERO, false, None);
        let deadline = Some(Instant::now() + Duration::from_secs(2));
        let mut attempts = 0;
        let retries = Mutex::new(0);
        let events = retry_exchange(
            &settings,
            &context,
            deadline,
            &|event| {
                if matches!(event, ProviderEvent::Retrying { .. }) {
                    *retries.lock().expect("retry capture") += 1;
                }
            },
            |_| {
                attempts += 1;
                vec![failure.clone()]
            },
            |_, _, _| panic!("must not wait past the call deadline"),
        );
        assert_eq!(attempts, 1);
        assert_eq!(*retries.lock().expect("retry capture"), 0);
        let [ProviderEvent::Failed(error)] = events.as_slice() else {
            panic!("expected a terminal provider failure");
        };
        let ProviderEvent::Failed(original) = failure else {
            unreachable!("fixture is a provider failure");
        };
        assert_eq!(error.category(), original.category());
        assert_eq!(error.message(), original.message());
        assert_eq!(error.correlation(), original.correlation());
        assert_eq!(error.retry(), RetryGuidance::DoNotRetry);
    }
}

#[test]
fn emitted_events_prevent_replay_even_for_retryable_failures() {
    let context = ProviderContext::new(Duration::ZERO, false, None);
    let mut attempts = 0;
    let events = retry_exchange(
        &ProviderSettings::default(),
        &context,
        None,
        &|_| {},
        |sink| {
            attempts += 1;
            sink(ProviderEvent::TextDelta {
                item_key: "item-0".to_owned(),
                text: "provisional".to_owned(),
            });
            vec![retryable_provider_error(
                ErrorCategory::Protocol,
                "provider response failed",
            )]
        },
        |_, _, _| panic!("must not retry after provisional delivery"),
    );
    assert_eq!(attempts, 1);
    assert_category(&events, ErrorCategory::Protocol);
}

#[test]
fn cancellation_during_retry_wait_prevents_another_attempt() {
    let token = CancellationToken::new();
    let context = ProviderContext::new(Duration::ZERO, false, None)
        .with_control(token.clone(), Instant::now() + Duration::from_secs(10));
    let mut attempts = 0;
    let events = retry_exchange(
        &ProviderSettings::default(),
        &context,
        context.deadline(),
        &|_| {},
        |_| {
            attempts += 1;
            vec![status_error(503)]
        },
        |context, deadline, delay| {
            let token = token.clone();
            let canceller = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(5));
                token.cancel();
            });
            let result = wait_before_retry(context, deadline, delay);
            canceller.join().unwrap();
            result
        },
    );
    assert_eq!(attempts, 1);
    assert_category(&events, ErrorCategory::Cancelled);
}

#[test]
fn deadline_interrupts_a_one_minute_wait() {
    let context = ProviderContext::new(Duration::ZERO, false, None);
    let deadline = Some(Instant::now() + Duration::from_millis(10));
    let started = Instant::now();
    let events = wait_before_retry(&context, deadline, Duration::from_secs(60)).unwrap_err();
    assert_category(&[events], ErrorCategory::Timeout);
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn cancellation_takes_priority_over_an_elapsed_deadline() {
    let context = ProviderContext::new(Duration::ZERO, true, None);
    let error =
        wait_before_retry(&context, Some(Instant::now()), Duration::from_secs(60)).unwrap_err();
    assert_category(&[error], ErrorCategory::Cancelled);
}

#[test]
fn liveness_is_rechecked_after_wait_even_if_wait_returns_success() {
    let token = CancellationToken::new();
    let context = ProviderContext::new(Duration::ZERO, false, None)
        .with_control(token.clone(), Instant::now() + Duration::from_secs(10));
    let mut attempts = 0;
    let events = retry_exchange(
        &ProviderSettings::default(),
        &context,
        context.deadline(),
        &|_| {},
        |_| {
            attempts += 1;
            vec![status_error(503)]
        },
        |_, _, _| {
            token.cancel();
            Ok(())
        },
    );
    assert_eq!(attempts, 1);
    assert_category(&events, ErrorCategory::Cancelled);
}

#[test]
fn retry_after_delta_seconds_is_a_minimum_not_an_attempt_limit() {
    let context = ProviderContext::new(Duration::ZERO, false, None);
    let mut attempts = 0;
    retry_exchange(
        &ProviderSettings::default(),
        &context,
        None,
        &|_| {},
        |_| {
            attempts += 1;
            if attempts == 1 {
                vec![status_error_with_head(
                    429,
                    "HTTP/1.1 429 Test\r\nRetry-After: 120\r\n\r\n",
                )]
            } else {
                Vec::new()
            }
        },
        |_, _, delay| {
            assert_eq!(delay, Duration::from_secs(120));
            Ok(())
        },
    );
    assert_eq!(attempts, 2);
}

struct ScriptedSource(std::collections::VecDeque<Vec<u8>>);

impl ChunkSource for ScriptedSource {
    fn next_chunk(
        &mut self,
        _: Duration,
        _: Option<Instant>,
        _: &ProviderContext,
    ) -> Result<Option<Vec<u8>>, ProviderEvent> {
        Ok(self.0.pop_front())
    }
}

#[test]
fn deepseek_idless_sse_keeps_recovery_without_sse_content_type() {
    let context = ProviderContext::new(Duration::ZERO, false, None);
    for reason in ["tool_calls", "length"] {
        let response = format!(
            concat!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/octet-stream\r\n\r\n",
                "data: {{\"choices\":[{{\"delta\":{{\"tool_calls\":[",
                "{{\"index\":0,\"function\":{{\"name\":\"host_read\",\"arguments\":\"{{}}\"}}}}",
                "]}},\"finish_reason\":\"{}\"}}]}}\n\ndata: [DONE]\n\n",
            ),
            reason,
        );
        let mut source = ScriptedSource([response.into_bytes()].into());
        let events = stream_response(
            &mut source,
            None,
            &context,
            &|_| panic!("buffered SSE must not deliver provisional events"),
            ProtocolKind::ChatCompletions,
            true,
        );
        if reason == "tool_calls" {
            assert!(
                matches!(events.as_slice(), [ProviderEvent::Failed(error)]
                if error.category() == ErrorCategory::Protocol
                    && error.retry() == RetryGuidance::SafeToRetry),
                "{events:?}"
            );
        } else {
            assert!(
                matches!(events.as_slice(), [ProviderEvent::ToolCallDelta { assembled_bytes: 2, .. }, ProviderEvent::TurnFinished(finished)]
                if finished.reason() == FinishReason::OutputLimit),
                "{events:?}"
            );
        }
    }
}

#[test]
fn premature_eof_before_delivery_retries_and_can_complete() {
    for first in [
        "",
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n",
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\r\n{\"choices\":",
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 100\r\n\r\n{}",
    ] {
        let context = ProviderContext::new(Duration::ZERO, false, None);
        let mut attempts = 0;
        let events = retry_exchange(
            &ProviderSettings::default(),
            &context,
            None,
            &|_| {},
            |sink| {
                attempts += 1;
                let response = if attempts == 1 {
                    first
                } else {
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\r\n{\"choices\":[{\"message\":{\"role\":\"assistant\",\"content\":\"recovered\"},\"finish_reason\":\"stop\"}]}"
                };
                let mut source = ScriptedSource([response.as_bytes().to_vec()].into());
                stream_response(
                    &mut source,
                    None,
                    &context,
                    sink,
                    ProtocolKind::ChatCompletions,
                    false,
                )
            },
            |_, _, _| Ok(()),
        );
        assert_eq!(attempts, 2, "{first}");
        assert!(matches!(
            events.last(),
            Some(ProviderEvent::TurnFinished(_))
        ));
    }
}

#[test]
fn message_start_without_provisional_delivery_does_not_block_retry() {
    let context = ProviderContext::new(Duration::ZERO, false, None);
    let mut attempts = 0;
    let events = retry_exchange(
        &ProviderSettings::default(),
        &context,
        None,
        &|event| {
            assert!(
                matches!(event, ProviderEvent::Retrying { .. }),
                "metadata must not publish provisional output"
            );
        },
        |sink| {
            attempts += 1;
            if attempts == 2 {
                return vec![ProviderEvent::TurnFinished(TurnFinished::new(
                    FinishReason::Stop,
                    Usage::new(None, None, UsageFinality::Final),
                    None,
                ))];
            }
            let response = b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":1}}}\n\n";
            let mut source = ScriptedSource([response.to_vec()].into());
            stream_response(
                &mut source,
                None,
                &context,
                sink,
                ProtocolKind::AnthropicMessages,
                false,
            )
        },
        |_, _, _| Ok(()),
    );
    assert_eq!(attempts, 2);
    assert!(matches!(
        events.last(),
        Some(ProviderEvent::TurnFinished(_))
    ));
}

#[test]
fn transport_eof_after_provisional_text_never_replays() {
    let context = ProviderContext::new(Duration::ZERO, false, None);
    let mut attempts = 0;
    let events = retry_exchange(
        &ProviderSettings::default(),
        &context,
        None,
        &|_| {},
        |sink| {
            attempts += 1;
            let response = b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"partial\"},\"finish_reason\":null}]}\n\n";
            let mut source = ScriptedSource([response.to_vec()].into());
            stream_response(
                &mut source,
                None,
                &context,
                sink,
                ProtocolKind::ChatCompletions,
                false,
            )
        },
        |_, _, _| panic!("must not replay provisional text"),
    );
    assert_eq!(attempts, 1);
    assert_category(&events, ErrorCategory::Protocol);
}

#[test]
fn tls_security_and_local_configuration_diagnostics_are_terminal() {
    for diagnostic in [
        "verify error:num=20:unable to get local issuer certificate",
        "certificate verify failed",
        "Verification error: hostname mismatch",
        "s_client: Unknown option: -verify_hostname",
        "no shared cipher",
    ] {
        assert!(tls_terminal_diagnostic(diagnostic.as_bytes()));
    }
    for diagnostic in [
        "connect:errno=61",
        "unexpected eof while reading",
        "Connection refused",
    ] {
        assert!(!tls_terminal_diagnostic(diagnostic.as_bytes()));
    }
}

#[test]
fn failed_request_write_is_retryable_before_delivery() {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let mut stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (_peer, _) = listener.accept().unwrap();
    stream.shutdown(std::net::Shutdown::Write).unwrap();
    let context = ProviderContext::new(Duration::ZERO, false, None);
    let deadline = Some(Instant::now() + Duration::from_secs(1));
    let error = write_request(&mut stream, b"request", b"body", &context, deadline).unwrap_err();
    assert!(has_retryable_terminal(&[error]));
}
