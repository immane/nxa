use super::*;

fn final_usage(events: &[ProviderEvent]) -> Usage {
    events
        .iter()
        .find_map(|event| match event {
            ProviderEvent::TurnFinished(finished) => Some(finished.usage()),
            _ => None,
        })
        .expect("terminal usage")
}

#[test]
fn chat_usage_keeps_cache_counters_independent() {
    let usage = serde_json::json!({
        "prompt_tokens": 100,
        "completion_tokens": 5,
        "prompt_tokens_details": {"cached_tokens": 80},
        "cache_creation_input_tokens": 12
    });
    assert_eq!(
        usage_of(&serde_json::json!({ "usage": usage.clone() })),
        (Some(100), Some(5), Some(80), Some(12))
    );
    let events = events_for_json(
        serde_json::json!({
            "choices": [{"message": {"role": "assistant", "content": "ok"}, "finish_reason": "stop"}],
            "usage": usage
        })
        .to_string()
        .as_bytes(),
    );
    let usage = final_usage(&events);
    assert_eq!(usage.input_tokens(), Some(100));
    assert_eq!(usage.cache_read_input_tokens(), Some(80));
    assert_eq!(usage.cache_write_input_tokens(), Some(12));
}

#[test]
fn responses_and_anthropic_parse_their_native_cache_fields() {
    let responses = events_for_responses(&serde_json::json!({
        "status": "completed",
        "output": [{"type": "message", "content": [{"type": "output_text", "text": "ok"}]}],
        "usage": {
            "input_tokens": 50,
            "output_tokens": 4,
            "input_tokens_details": {"cached_tokens": 40}
        }
    }));
    let usage = final_usage(&responses);
    assert_eq!(usage.cache_read_input_tokens(), Some(40));
    assert_eq!(usage.cache_write_input_tokens(), None);

    let anthropic = events_for_anthropic(&serde_json::json!({
        "type": "message",
        "content": [{"type": "text", "text": "ok"}],
        "stop_reason": "end_turn",
        "usage": {
            "input_tokens": 60,
            "output_tokens": 3,
            "cache_read_input_tokens": 30,
            "cache_creation_input_tokens": 20
        }
    }));
    let usage = final_usage(&anthropic);
    assert_eq!(usage.input_tokens(), Some(60));
    assert_eq!(usage.cache_read_input_tokens(), Some(30));
    assert_eq!(usage.cache_write_input_tokens(), Some(20));
}

#[test]
fn deepseek_cache_hit_field_is_an_alternate_read_counter() {
    let usage = serde_json::json!({
        "prompt_tokens": 120,
        "completion_tokens": 8,
        "prompt_cache_hit_tokens": 96,
        "prompt_cache_miss_tokens": 24
    });
    assert_eq!(
        usage_of(&serde_json::json!({ "usage": usage })),
        (Some(120), Some(8), Some(96), None)
    );
    // A native detail field wins; alternate representations are never summed.
    let both = serde_json::json!({
        "prompt_tokens": 120,
        "completion_tokens": 8,
        "prompt_tokens_details": {"cached_tokens": 100},
        "prompt_cache_hit_tokens": 96
    });
    assert_eq!(usage_of(&serde_json::json!({ "usage": both })).2, Some(100));
}

#[test]
fn streaming_usage_keeps_earlier_cache_fields_across_later_chunks() {
    let mut parser = SseLive::new(false, false);
    let seen = std::sync::Mutex::new(Vec::new());
    let sink = |event| seen.lock().unwrap().push(event);
    parser
        .feed(
            b"data: {\"choices\":[],\"usage\":{\"prompt_tokens\":10,\"prompt_tokens_details\":{\"cached_tokens\":7}}}\n",
            &sink,
        )
        .unwrap();
    parser
        .feed(
            b"data: {\"choices\":[],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":2}}\n",
            &sink,
        )
        .unwrap();
    let seen = seen.into_inner().unwrap();
    let usages: Vec<_> = seen
        .iter()
        .filter_map(|event| match event {
            ProviderEvent::Usage(usage) => Some(*usage),
            _ => None,
        })
        .collect();
    assert_eq!(usages.len(), 2);
    assert_eq!(usages[1].cache_read_input_tokens(), Some(7));
    assert_eq!(usages[1].output_tokens(), Some(2));
}

#[test]
fn streaming_provisional_usage_carries_cache_observation() {
    let mut parser = SseLive::new(false, false);
    let seen = std::sync::Mutex::new(Vec::new());
    let sink = |event| seen.lock().unwrap().push(event);
    parser
        .feed(
            b"data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":1,\"prompt_tokens_details\":{\"cached_tokens\":7}}}\n",
            &sink,
        )
        .unwrap();
    let seen = seen.into_inner().unwrap();
    assert!(seen.iter().any(|event| matches!(
        event,
        ProviderEvent::Usage(usage)
            if usage.finality() == UsageFinality::Provisional
                && usage.input_tokens() == Some(10)
                && usage.cache_read_input_tokens() == Some(7)
    )));
}
