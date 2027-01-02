use super::*;

const CALL_FRAGMENTS: &[u8] = concat!(
    "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"thinking\"}}]}\n\n",
    "data: {\"choices\":[{\"delta\":{\"tool_calls\":[",
    "{\"index\":0,\"id\":\"call_0\",\"function\":{\"name\":\"host_read\",\"arguments\":\"{}\"}},",
    "{\"index\":1,\"function\":{\"name\":\"host_read\",\"arguments\":\"{}\"}}]}}]}\n\n",
)
.as_bytes();

#[test]
fn finished_idless_batch_does_not_release_even_the_valid_tool_call() {
    for (official_deepseek, expected_retry) in [
        (true, RetryGuidance::SafeToRetry),
        (false, RetryGuidance::DoNotRetry),
    ] {
        let mut parser = SseLive::new(false, official_deepseek);
        let sink = |event| assert!(matches!(event, ProviderEvent::ReasoningDelta { .. }));
        assert!(parser.feed(CALL_FRAGMENTS, &sink).unwrap().is_none());
        let batch = parser
            .feed(
                b"data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\ndata: [DONE]\n\n",
                &sink,
            )
            .unwrap()
            .unwrap();
        assert!(matches!(batch.as_slice(), [ProviderEvent::Failed(error)]
            if error.category() == ErrorCategory::Protocol && error.retry() == expected_retry));
    }
}

#[test]
fn a_late_id_fragment_completes_the_second_call() {
    let mut parser = SseLive::new(false, true);
    let sink = |_| {};
    assert!(parser.feed(CALL_FRAGMENTS, &sink).unwrap().is_none());
    let batch = parser
        .feed(
            b"data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":1,\"id\":\"call_1\"}]},\"finish_reason\":\"tool_calls\"}]}\n\ndata: [DONE]\n\n",
            &sink,
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        batch
            .iter()
            .filter(|event| matches!(event, ProviderEvent::ToolCallReady(_)))
            .count(),
        2
    );
}

#[test]
fn a_truncated_idless_batch_keeps_the_output_limit_outcome() {
    let mut parser = SseLive::new(false, true);
    let sink = |_| {};
    assert!(parser.feed(CALL_FRAGMENTS, &sink).unwrap().is_none());
    let batch = parser
        .feed(
            b"data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"length\"}]}\n\ndata: [DONE]\n\n",
            &sink,
        )
        .unwrap()
        .unwrap();
    assert!(matches!(
        batch.as_slice(),
        [ProviderEvent::ReasoningDelta { .. }, ProviderEvent::ToolCallDelta { assembled_bytes: 2, .. }, ProviderEvent::ToolCallDelta { assembled_bytes: 2, .. }, ProviderEvent::TurnFinished(finished)]
            if finished.reason() == FinishReason::OutputLimit
    ));
}
