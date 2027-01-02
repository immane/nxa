use super::*;

#[test]
fn transient_http_failure_retries_before_nonretryable_status() {
    let (base, served) = serve_sequence(
        &[503, 400],
        r#"{"error":"temporarily unavailable"}"#,
        Duration::ZERO,
    );
    let started = Instant::now();
    let error = failed(provider(&base).stream(&base_request(), &live_context()));
    assert_eq!(error.0, ErrorCategory::InvalidInput);
    assert_eq!(
        served.hits.load(Ordering::SeqCst),
        2,
        "the retry follows the first transient response"
    );
    assert!(started.elapsed() >= Duration::from_millis(1_000));
}
#[test]
fn authentication_failure_is_terminal_without_another_attempt() {
    let (base, served) = serve(401, r#"{"error":"invalid key"}"#, Duration::ZERO);
    let context = live_context().with_control(
        CancellationToken::new(),
        Instant::now() + Duration::from_secs(5),
    );
    let (category, retry) = failed(provider(&base).stream(&base_request(), &context));
    assert_eq!(category, ErrorCategory::Authentication);
    assert_eq!(retry, RetryGuidance::DoNotRetry);
    assert_eq!(
        served.hits.load(Ordering::SeqCst),
        1,
        "a rejected credential cannot be repaired by replaying the request"
    );
}
#[test]
fn missing_credentials_fail_before_any_network_touch() {
    let (base, served) = serve(200, &stop_body("x"), Duration::ZERO);
    let provider = OpenAiProvider::new(
        &base,
        CredentialRef::env_var("NXA_OPENAI_TEST_ABSENT_ZZZ").expect("valid"),
        "m",
    )
    .expect("provider builds");
    let error = failed(provider.stream(&base_request(), &live_context()));
    assert_eq!(error.0, ErrorCategory::Authentication);
    assert_eq!(
        served.hits.load(Ordering::SeqCst),
        0,
        "no socket opens without a credential"
    );
}
#[test]
fn cancelled_calls_fail_without_network_touch() {
    let (base, served) = serve(200, &stop_body("x"), Duration::ZERO);
    let context = ProviderContext::new(Duration::from_secs(60), true, None);
    let error = failed(provider(&base).stream(&base_request(), &context));
    assert_eq!(error.0, ErrorCategory::Cancelled);
    assert_eq!(
        served.hits.load(Ordering::SeqCst),
        0,
        "no socket opens for a cancelled call"
    );
}
#[test]
fn https_unreachable_peers_retry_until_deadline_not_unsupported() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let provider = OpenAiProvider::new(
        &format!("https://127.0.0.1:{port}/"),
        present_credential(),
        "m",
    )
    .expect("https provider builds");
    let context = live_context().with_control(
        CancellationToken::new(),
        Instant::now() + Duration::from_millis(150),
    );
    let error = failed(provider.stream(&base_request(), &context));
    // Connection refusal can surface directly or exhaust the short deadline.
    assert!(matches!(
        error.0,
        ErrorCategory::Timeout | ErrorCategory::Protocol
    ));
}
