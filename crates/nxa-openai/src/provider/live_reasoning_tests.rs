use super::*;
use std::sync::Mutex;

#[test]
fn streams_both_vendor_fields_and_keeps_one_complete_batch_trace() {
    let mut parser = SseLive::new(false, false);
    let seen = Mutex::new(Vec::new());
    let sink = |event| seen.lock().unwrap().push(event);
    assert!(
        parser
            .feed(
                b"data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"first \"}}]}\n",
                &sink
            )
            .unwrap()
            .is_none()
    );
    assert!(
        parser
            .feed(
                b"data: {\"choices\":[{\"delta\":{\"reasoning\":\"second\"}}]}\n",
                &sink
            )
            .unwrap()
            .is_none()
    );
    assert_eq!(
        *seen.lock().unwrap(),
        vec![
            ProviderEvent::ReasoningDelta {
                text: "first ".into()
            },
            ProviderEvent::ReasoningDelta {
                text: "second".into()
            },
        ]
    );
    parser
        .feed(
            b"data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n",
            &sink,
        )
        .unwrap();
    let batch = parser.feed(b"data: [DONE]\n", &sink).unwrap().unwrap();
    assert!(batch.iter().any(
        |event| matches!(event, ProviderEvent::ReasoningDelta { text } if text == "first second")
    ));
}
