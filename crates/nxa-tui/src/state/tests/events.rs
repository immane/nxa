use super::*;

#[test]
fn configured_blink_uses_the_requested_half_period_and_rejects_invalid_settings() {
    let mut state = AppState::new();
    let mut settings = nxa_config::TuiSettings::default();
    settings.render.caret_blink_interval_ms = 100;
    state.set_settings(settings.clone()).unwrap();
    assert!(state.caret_visible());
    assert!(!state.tick_caret());
    assert!(state.tick_caret());
    assert!(!state.caret_visible());
    settings.render.caret_blink_interval_ms = 0;
    assert!(state.set_settings(settings).is_err());
    assert_eq!(state.settings().render.caret_blink_interval_ms, 100);
}
#[test]
fn failed_finish_names_its_error_while_clean_finish_stays_bare() {
    use nxa_core::{AgentError, ErrorCategory, PersistenceState, RetryGuidance, RunFinished};
    let (session, run) = session_run();
    // Clean finish: the historical bare line, no error suffix.
    let mut state = AppState::new();
    assert!(state.apply_event(&started(0)));
    assert!(state.apply_event(&text(1, "live")));
    assert!(state.apply_event(&finished(2)));
    let lines: Vec<String> = state.transcript();
    assert!(
        lines.iter().any(
            |line| line.contains("finished: Completed (memory-only history)")
                && !line.contains("error=")
        ),
        "a clean finish carries no error detail: {lines:?}"
    );
    // Failed finish with a typed error: category plus static message.
    let mut state = AppState::new();
    assert!(state.apply_event(&started(0)));
    let error = AgentError::new(
        ErrorCategory::Protocol,
        "provider reply tool call arguments are invalid",
        RetryGuidance::DoNotRetry,
    )
    .expect("static diagnostic builds");
    let failed = RunEvent::new(
        session,
        run,
        1,
        EventPayload::RunFinished(
            RunFinished::new(RunOutcome::Failed, PersistenceState::Ephemeral, None)
                .expect("terminal record builds")
                .with_error(error),
        ),
    );
    assert!(state.apply_event(&failed));
    let lines: Vec<String> = state.transcript();
    assert!(
        lines.iter().any(
            |line| line.contains("finished: Failed (memory-only history)")
                && line.contains("error=Protocol")
                && line.contains("provider reply tool call arguments are invalid")
        ),
        "a failed run names its error on the transcript: {lines:?}"
    );
}
#[test]
fn finish_describes_source_persistence_not_a_saved_terminal_record() {
    use nxa_core::{AgentError, ErrorCategory, PersistenceState, RetryGuidance, RunFinished};
    for (persistence, label) in [
        (PersistenceState::Ephemeral, "memory-only history"),
        (PersistenceState::Saved, "source history saved"),
        (PersistenceState::SaveFailed, "source history save failed"),
    ] {
        let mut state = AppState::new();
        assert!(state.apply_event(&started(0)));
        let (session, run) = session_run();
        let error = (persistence == PersistenceState::SaveFailed).then(|| {
            AgentError::new(
                ErrorCategory::Internal,
                "session save failed",
                RetryGuidance::DoNotRetry,
            )
            .unwrap()
        });
        let event = RunEvent::new(
            session,
            run,
            1,
            EventPayload::RunFinished(
                RunFinished::new(RunOutcome::Completed, persistence, error).unwrap(),
            ),
        );
        assert!(state.apply_event(&event));
        let transcript = state.transcript().join("\n");
        assert!(transcript.contains(&format!("finished: Completed ({label})")));
        assert!(!transcript.contains("ephemeral record"));
        assert!(!transcript.contains("terminal record saved"));
    }
}
#[test]
fn aggregate_retained_bytes_are_bounded_by_dropping_oldest() {
    let mut state = AppState::new();
    assert!(state.apply_event(&started(0)));
    let chunk = "x".repeat(MAX_ENTRY_BYTES / 2);
    for index in 0..(MAX_RETAINED_BYTES / (MAX_ENTRY_BYTES / 2) + 8) {
        state.push_tool(format!("tool {index}"), vec![chunk.clone()]);
    }
    assert!(state.retained_bytes() <= MAX_RETAINED_BYTES);
    assert!(state.dropped_entries > 0);
    assert!(
        state.entry_count() < MAX_RETAINED_ENTRIES,
        "aggregate budget drops before the entry count cap"
    );
}
#[test]
fn global_reasoning_visibility_updates_existing_and_future_entries() {
    let mut state = AppState::new();
    assert!(state.apply_event(&started(0)));
    let (session, run) = session_run();
    let fragment =
        nxa_core::AssistantText::new(TurnId::new("t1-0").unwrap(), "reasoning", "thought").unwrap();
    assert!(state.apply_event(&RunEvent::new(
        session.clone(),
        run.clone(),
        1,
        EventPayload::AssistantReasoningDelta(fragment),
    )));
    assert!(state.entries.back().unwrap().folded);
    assert!(state.set_reasoning_visible(true));
    assert!(!state.entries.back().unwrap().folded);
    assert!(!state.set_reasoning_visible(true));
    let next =
        nxa_core::AssistantText::new(TurnId::new("t1-0").unwrap(), "reasoning", "more").unwrap();
    assert!(state.apply_event(&RunEvent::new(
        session,
        run,
        2,
        EventPayload::AssistantReasoningDelta(next),
    )));
    assert!(!state.entries.back().unwrap().folded);
    assert!(state.set_reasoning_visible(false));
    assert!(state.entries.back().unwrap().folded);
}
#[test]
fn interleaved_item_identities_never_merge() {
    let mut state = AppState::new();
    assert!(state.apply_event(&started(0)));
    assert!(state.apply_event(&text_item(1, "t1-0", "item-a", "he")));
    assert!(state.apply_event(&text_item(2, "t1-0", "item-b", "XX")));
    assert!(state.apply_event(&text_item(3, "t1-0", "item-a", "llo")));
    assert!(state.apply_event(&text_item(4, "t2-0", "item-a", "turn two")));
    let rendered: Vec<String> = state
        .visible_lines(80, 20)
        .lines
        .into_iter()
        .filter(|line| !line.starts_with('['))
        .collect();
    assert!(rendered.iter().any(|line| line.contains("he")));
    assert!(rendered.iter().any(|line| line.contains("XX")));
    assert!(rendered.iter().any(|line| line.contains("llo")));
    assert!(
        !rendered.iter().any(|line| line.contains("hello")),
        "interleaved identities must not be joined"
    );
    let last = state.entry(state.entry_count() - 1).expect("entry exists");
    assert_eq!(last.lines, vec!["turn two".to_owned()]);
}
#[test]
fn simple_hello_halves_merge_even_between_status_events() {
    use nxa_core::{Usage, UsageFinality};
    let mut state = AppState::new();
    assert!(state.apply_event(&started(0)));
    assert!(state.apply_event(&text(1, "hel")));
    let usage = {
        let (session, run) = session_run();
        RunEvent::new(
            session,
            run,
            2,
            EventPayload::UsageUpdated(Usage::new(None, None, UsageFinality::Provisional)),
        )
    };
    assert!(state.apply_event(&usage));
    assert!(state.apply_event(&text(3, "lo")));
    let entry = state.entry(state.entry_count() - 1).expect("entry exists");
    assert_eq!(entry.lines, vec!["hello".to_owned()]);
}
#[test]
fn duplicate_and_out_of_order_sequences_are_rejected() {
    let mut state = AppState::new();
    assert!(state.apply_event(&started(0)));
    assert_eq!(state.seq_rejected, 0);
    assert!(state.apply_event(&text(2, "live")), "gaps still apply");
    assert!(!state.apply_event(&text(2, "duplicate")));
    assert!(!state.apply_event(&text(1, "out of order")));
    assert!(!state.apply_event(&started(0)), "replayed lifecycle event");
    assert_eq!(state.seq_rejected, 3);
    assert_eq!(state.stale_rejected, 0);
    assert_eq!(state.last_seq(), Some(2));
    let entry = state.entry(state.entry_count() - 1).expect("entry exists");
    assert_eq!(entry.lines, vec!["live".to_owned()], "state is unchanged");
}
#[test]
fn duplicate_run_started_with_higher_sequence_is_rejected() {
    let mut state = AppState::new();
    assert!(state.apply_event(&started(0)));
    let entries = state.entry_count();
    assert!(
        !state.apply_event(&started(5)),
        "a second RunStarted is a duplicate even with a higher sequence"
    );
    assert_eq!(state.seq_rejected, 1);
    assert_eq!(state.last_seq(), Some(0), "cursor does not move");
    assert_eq!(
        state.entry_count(),
        entries,
        "no second run-started notice is recorded"
    );
    assert!(state.can_cancel(), "the run stays live and streaming");
}
#[test]
fn post_terminal_events_cannot_reopen_the_run() {
    let mut state = AppState::new();
    finish_state(&mut state);
    let entries_after_finish = state.entry_count();
    assert!(state.is_finished());
    assert!(!state.can_cancel());
    assert!(!state.apply_event(&text(3, "late")), "post-final data");
    assert!(!state.apply_event(&finished(2)), "duplicate terminal");
    assert!(!state.apply_event(&started(4)), "same-run restart");
    assert_eq!(state.seq_rejected, 3);
    assert!(state.is_finished(), "terminal outcome is sticky");
    assert!(!state.can_cancel());
    assert_eq!(state.entry_count(), entries_after_finish);
    assert_eq!(state.last_seq(), Some(2), "cursor never rewinds");
}
#[test]
fn a_fresh_run_is_adopted_only_after_the_previous_terminal() {
    let mut state = AppState::new();
    assert!(state.apply_event(&started(0)));
    assert!(
        !state.apply_event(&started_run("run-2", 0)),
        "live run wins"
    );
    assert_eq!(state.stale_rejected, 1);
    assert!(state.apply_event(&finished(1)));
    assert!(state.apply_event(&started_run("run-2", 0)));
    assert_eq!(state.active_run().map(RunId::as_str), Some("run-2"));
    assert!(!state.is_finished(), "a new run reopens the lifecycle");
    assert!(state.can_cancel());
    assert_eq!(state.last_seq(), Some(0));
}
#[test]
fn worst_case_two_byte_format_expansion_fits_the_display_bound() {
    use nxa_core::{ApprovalId, CallId};
    // 512 * 2 raw bytes = the full 1024-byte core notice bound; every
    // character escapes to an 8-byte visible form, the 4x sanitizer
    // worst case. Both must survive uncut and stay approvable.
    for (label, raw) in [
        ("arabic-letter-mark", "\u{061C}".repeat(512)),
        ("soft-hyphen", "\u{00AD}".repeat(512)),
    ] {
        assert_eq!(raw.len(), 1024, "{label}: raw notice is at the bound");
        let expected = sanitize_approval(&raw);
        let mut state = AppState::new();
        assert!(state.apply_event(&started(0)));
        let (session, run) = session_run();
        let notice = ApprovalNotice::new(
            ApprovalId::new("a1-0").expect("valid"),
            CallId::new("c1-0").expect("valid"),
            raw,
            "project scope",
            Duration::from_secs(120),
        )
        .expect("runtime accepts the bounded notice");
        let event = RunEvent::new(session, run, 1, EventPayload::ApprovalRequired(notice));
        assert!(state.apply_event(&event));
        let card = state.pending_approval().expect("card exists");
        assert_eq!(
            card.summary, expected,
            "{label}: stored field is the untruncated sanitized form"
        );
        assert_eq!(
            card.summary.len(),
            MAX_APPROVAL_FIELD_BYTES,
            "{label}: the full 4x expansion is retained"
        );
        assert!(
            !state.approval_detail_truncated(),
            "{label}: a valid notice is never cut"
        );
        let args_bytes = state.approval_args_preview().map_or(0, str::len);
        assert!(
            card.summary.len() + card.scope_summary.len() + args_bytes <= MAX_APPROVAL_CARD_BYTES,
            "{label}: card stays inside the explicit display budget"
        );
        state.set_approval_geometry(ApprovalGeometry {
            inner_width: 78,
            inner_rows: 40,
            detail_rows: 80,
            clipped: false,
        });
        assert!(
            state.approval_decision_allowed(),
            "{label}: valid detail can still be approved"
        );
        // Even a frame too small for the compact card can reach approval
        // by inspecting the full expanded detail.
        state.set_approval_geometry(ApprovalGeometry {
            inner_width: 20,
            inner_rows: 2,
            detail_rows: 200,
            clipped: true,
        });
        assert!(!state.approval_decision_allowed());
        state.inspect_approval();
        state.record_approval_detail_view(0, 512, 200);
        assert!(
            state.approval_detail_seen_all(),
            "{label}: the expanded view displayed every row"
        );
        assert!(
            state.approval_decision_allowed(),
            "{label}: approvable after the expanded-detail flow"
        );
    }
}
#[test]
fn model_display_and_usage_track_explicit_updates_only() {
    use nxa_core::{Usage, UsageFinality};
    let mut state = AppState::new();
    assert_eq!(state.active_model(), None);
    assert_eq!(state.active_provider(), None);
    assert_eq!(state.last_usage(), None);
    state.set_active_model(Some("m0".to_owned()), Some("acme".to_owned()));
    assert_eq!(state.active_model(), Some("m0"));
    assert_eq!(state.active_provider(), Some("acme"));
    state.set_active_model(None, None);
    assert_eq!(state.active_model(), None);

    let usage = |seq, input, output| {
        RunEvent::new(
            SessionId::new("sess-1").expect("valid"),
            RunId::new("run-1").expect("valid"),
            seq,
            EventPayload::UsageUpdated(Usage::new(input, output, UsageFinality::Final)),
        )
    };
    assert!(state.apply_event(&started(0)));
    assert!(state.apply_event(&usage(1, Some(10), None)));
    assert_eq!(
        state.last_usage().expect("usage recorded"),
        Usage::new(Some(10), None, UsageFinality::Final)
    );
    // A new run never wears the previous run's numbers.
    assert!(state.apply_event(&finished(3)));
    assert!(state.apply_event(&started_run("run-2", 4)));
    assert_eq!(state.last_usage(), None);
}
