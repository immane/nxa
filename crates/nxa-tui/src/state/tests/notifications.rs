use super::*;

#[test]
fn reduction_notice_does_not_claim_summarization_is_unavailable() {
    let mut state = AppState::new();
    assert!(state.apply_event(&started(0)));
    let (session, run) = session_run();
    assert!(state.apply_event(&RunEvent::new(
        session,
        run,
        1,
        EventPayload::ContextReduced {
            method: nxa_core::ContextReductionMethod::Truncate,
            removed_items: 4,
            retained_items: 3,
            item_limit: 256,
            retained_bytes: 1024,
            byte_limit: 1_048_576,
        }
    )));
    let notice = render_entry_lines(state.entries.back().unwrap(), 200).join("\n");
    assert!(notice.contains("4 earlier items"));
    assert!(notice.contains("re-check earlier facts"));
    assert!(!notice.contains("not a summary"));
}
#[test]
fn refresh_gate_coalesces_saturated_deltas() {
    let mut gate = RefreshGate::new(Duration::from_millis(33));
    let start = Instant::now();
    assert!(!gate.ready(start), "nothing requested");
    gate.request();
    assert!(gate.ready(start), "first redraw is immediate");
    gate.mark_drawn(start);
    gate.request();
    assert!(!gate.ready(start), "second redraw waits for the budget");
    assert!(gate.ready(start + Duration::from_millis(33)));
    gate.mark_drawn(start + Duration::from_millis(33));
    assert!(!gate.ready(start + Duration::from_millis(34)));
}
