mod approval;
mod events;
mod notifications;
mod overlay;
mod transcript;
mod viewport;

use std::time::Duration;

use super::*;
use nxa_core::{ApprovalNotice, RequestId, SessionId};

fn session_run() -> (SessionId, RunId) {
    (
        SessionId::new("sess-1").expect("valid"),
        RunId::new("run-1").expect("valid"),
    )
}

fn started(seq: u64) -> RunEvent {
    let (session, run) = session_run();
    RunEvent::new(
        session,
        run,
        seq,
        EventPayload::RunStarted {
            request: RequestId::new("req-1").expect("valid"),
        },
    )
}

fn started_run(run: &str, seq: u64) -> RunEvent {
    let (session, _) = session_run();
    RunEvent::new(
        session,
        RunId::new(run).expect("valid"),
        seq,
        EventPayload::RunStarted {
            request: RequestId::new("req-1").expect("valid"),
        },
    )
}

fn text(seq: u64, text: &str) -> RunEvent {
    text_item(seq, "t1-0", "item-0", text)
}

fn text_item(seq: u64, turn: &str, item: &str, text: &str) -> RunEvent {
    use nxa_core::{AssistantText, TurnId};
    let (session, run) = session_run();
    RunEvent::new(
        session,
        run,
        seq,
        EventPayload::AssistantTextDelta(
            AssistantText::new(TurnId::new(turn).expect("valid"), item, text)
                .expect("fragment builds"),
        ),
    )
}

fn finished(seq: u64) -> RunEvent {
    use nxa_core::{PersistenceState, RunFinished};
    let (session, run) = session_run();
    RunEvent::new(
        session,
        run,
        seq,
        EventPayload::RunFinished(
            RunFinished::new(RunOutcome::Completed, PersistenceState::Ephemeral, None)
                .expect("terminal record builds"),
        ),
    )
}

fn approval(seq: u64, summary: &str, scope: &str) -> RunEvent {
    use nxa_core::{ApprovalId, CallId};
    let (session, run) = session_run();
    let notice = ApprovalNotice::new(
        ApprovalId::new("a1-0").expect("valid"),
        CallId::new("c1-0").expect("valid"),
        summary,
        scope,
        Duration::from_secs(120),
    )
    .expect("notice builds");
    RunEvent::new(session, run, seq, EventPayload::ApprovalRequired(notice))
}

fn finish_state(state: &mut AppState) {
    assert!(state.apply_event(&started(0)));
    assert!(state.apply_event(&text(1, "live")));
    assert!(state.apply_event(&finished(2)));
}
