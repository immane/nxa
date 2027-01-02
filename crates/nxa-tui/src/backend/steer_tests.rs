use super::*;

fn stdio_session(supports_steer: bool) -> StdioSession {
    StdioSession {
        client: None,
        session: SessionId::new("sess-steer-test").expect("test session id"),
        selection: RunSelection::demo(),
        notice: Arc::new(Mutex::new(None)),
        submit_model: false,
        supports_steer,
        diagnostics: None,
        diagnostics_status: None,
        diagnostics_reported: Arc::new(AtomicBool::new(false)),
        #[cfg(feature = "session-tasks-internal")]
        task_views: false,
        close_recorder: None,
    }
}

#[tokio::test]
async fn stdio_steer_without_capability_is_an_explicit_error() {
    let session = BackendSession::Stdio(stdio_session(false));
    let run = RunId::new("run-steer-test").expect("test run id");
    let request = nxa_core::RequestId::new("req-steer-test").expect("test request id");
    assert_eq!(
        session.steer(&run, request, "continue").await,
        Err(STEER_UNSUPPORTED),
        "an older child must be refused, never queued through submit"
    );
}

#[tokio::test]
async fn stdio_steer_checks_text_bounds_before_using_the_client() {
    let session = stdio_session(true);
    let run = RunId::new("run-steer-test").expect("test run id");
    let request = || nxa_core::RequestId::new("req-steer-test").expect("test request id");
    assert_eq!(
        session.steer(&run, request(), "").await,
        Err("steering input is invalid")
    );
    assert_eq!(
        session
            .steer(
                &run,
                request(),
                &"x".repeat(nxa_core::commands::MAX_INPUT_BYTES + 1),
            )
            .await,
        Err("steering input is invalid")
    );
}

#[test]
fn steer_reply_errors_are_explicit_and_static() {
    let error = |category, code: &str| Reply {
        reply: nxa_core::CommandReply::Rejected,
        error: Some(nxa_wire::WireError {
            category,
            code: code.to_owned(),
            message: None,
            retry: RetryGuidance::DoNotRetry,
        }),
        result: None,
    };
    assert_eq!(
        steer_reply_error(&error(ErrorCategory::UnsupportedCapability, "unsupported")),
        STEER_UNSUPPORTED
    );
    assert_eq!(
        steer_reply_error(&error(ErrorCategory::InvalidInput, "invalid-steer-request")),
        "steering input is invalid"
    );
    assert_eq!(
        steer_reply_error(&error(ErrorCategory::InvalidInput, "unknown-target")),
        "the run no longer accepts steering"
    );
    assert_eq!(
        steer_reply_error(&error(ErrorCategory::Internal, "unexpected")),
        "steering was rejected"
    );
}
