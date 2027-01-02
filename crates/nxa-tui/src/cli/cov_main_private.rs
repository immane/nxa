use super::*;
use crossterm::event::{KeyCode, KeyModifiers};
use nxa_core::{AssistantText, PersistenceState, RunFinished, RunOutcome, TurnId};

fn session() -> SessionId {
    SessionId::new("sess-cov").expect("valid")
}

fn run_id(id: &str) -> RunId {
    RunId::new(id).expect("valid")
}

fn request(id: &str) -> RequestId {
    RequestId::new(id).expect("valid")
}

fn started(run: &RunId, seq: u64) -> RunEvent {
    RunEvent::new(
        session(),
        run.clone(),
        seq,
        EventPayload::RunStarted {
            request: request("req-cov"),
        },
    )
}

fn text(run: &RunId, seq: u64, body: &str) -> RunEvent {
    RunEvent::new(
        session(),
        run.clone(),
        seq,
        EventPayload::AssistantTextDelta(
            AssistantText::new(TurnId::new("t1-0").expect("valid"), "item-0", body)
                .expect("fragment builds"),
        ),
    )
}

fn finished(run: &RunId, seq: u64) -> RunEvent {
    RunEvent::new(
        session(),
        run.clone(),
        seq,
        EventPayload::RunFinished(
            RunFinished::new(RunOutcome::Completed, PersistenceState::Ephemeral, None)
                .expect("terminal record builds"),
        ),
    )
}

fn seqs(events: &[RunEvent]) -> Vec<u64> {
    events.iter().map(|event| event.seq()).collect()
}

fn interval() -> tokio::time::Interval {
    let mut interval = tokio::time::interval_at(tokio::time::Instant::now() + TICK, TICK);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    interval
}

/// Receivers whose senders are already gone: every read reports closed.
fn closed_streams() -> EventStreams {
    let (data_tx, data_rx) = mpsc::channel::<RunEvent>(1);
    let (control_tx, control_rx) = mpsc::channel::<RunEvent>(1);
    drop(data_tx);
    drop(control_tx);
    EventStreams {
        data: data_rx,
        control: control_rx,
    }
}

/// A frontend holding a run the runtime never issued, so cancellation can
/// never produce a terminal outcome for it.
fn adopted_orphan() -> (RunId, Frontend) {
    let run = run_id("run-orphan");
    let mut front = Frontend::new(session());
    front.merger.adopt(&run);
    (run, front)
}

fn user_line_count(front: &Frontend) -> usize {
    front
        .state
        .transcript()
        .iter()
        .filter(|line| line.starts_with("[User]"))
        .count()
}

fn press(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::empty())
}

#[test]
fn merger_emits_reversed_cross_channel_traffic_once() {
    let run = run_id("run-reversed");
    let mut merger = EventMerger::new();
    merger.adopt(&run);

    // Fully reversed arrival, as two channels with no shared ordering can
    // deliver it: nothing is emitted until the head sequence shows up.
    let mut emitted = Vec::new();
    for seq in [4, 3, 2, 1, 0] {
        emitted.extend(merger.push(match seq {
            4 => finished(&run, seq),
            _ => text(&run, seq, "fragment"),
        }));
    }

    assert_eq!(seqs(&emitted), vec![0, 1, 2, 3, 4], "contiguous order");
    assert_eq!(
        emitted.iter().filter(|event| event.is_terminal()).count(),
        1,
        "the outcome is emitted exactly once"
    );
    assert_eq!(
        *emitted.last().expect("outcome emitted"),
        finished(&run, 4),
        "the terminal outcome is always last"
    );
    assert_eq!(merger.gaps(), 0);
    assert_eq!(merger.rejected(), 0);
    assert!(merger.is_finalized());
    assert!(!merger.has_pending());
    assert!(!merger.has_terminal());
}

#[test]
fn merger_rejects_pre_adoption_old_duplicate_and_post_terminal_traffic() {
    let run = run_id("run-guard");
    let stale = run_id("run-previous");
    let mut merger = EventMerger::new();

    // Nothing is adopted yet: events are rejected, never guessed into a run.
    assert!(merger.push(started(&run, 0)).is_empty());
    assert_eq!(merger.rejected(), 1);
    assert!(merger.active_run().is_none());
    assert!(!merger.is_finalized());

    merger.adopt(&run);
    assert_eq!(merger.push(started(&run, 0)).len(), 1);
    assert!(merger.push(started(&stale, 1)).is_empty(), "no other run");
    assert!(
        merger.push(text(&run, 0, "older")).is_empty(),
        "an older sequence never reopens the stream"
    );
    assert!(merger.push(text(&run, 2, "held")).is_empty());
    assert!(
        merger.push(text(&run, 2, "duplicate")).is_empty(),
        "a duplicate inside the window is counted, not merged"
    );
    assert_eq!(
        seqs(&merger.push(started(&run, 1))),
        vec![1, 2],
        "the window drains contiguously"
    );
    assert_eq!(merger.gaps(), 0);
    assert_eq!(
        merger.rejected(),
        4,
        "pre-adoption, other run, older sequence, duplicate"
    );

    assert_eq!(merger.push(finished(&run, 3)).len(), 1);
    assert!(merger.is_finalized());
    assert!(merger.push(finished(&run, 4)).is_empty(), "one outcome");
    assert!(
        merger.push(text(&run, 4, "late")).is_empty(),
        "post-terminal text is rejected"
    );
    assert!(
        merger.push(started(&stale, 5)).is_empty(),
        "a next run is adopted explicitly, never implicitly"
    );
    assert_eq!(merger.rejected(), 7);
    assert!(!merger.has_pending());
    assert_eq!(
        merger.push(started(&stale, 5)).len(),
        0,
        "the rejection is stable, not a retry"
    );
    assert_eq!(merger.rejected(), 8);
}

#[test]
fn adopt_resets_a_held_window_for_the_next_accepted_run() {
    let first = run_id("run-first");
    let second = run_id("run-second");
    let mut merger = EventMerger::new();
    merger.adopt(&first);
    assert_eq!(merger.push(text(&first, 0, "head")).len(), 1);
    assert!(merger.push(text(&first, 2, "held")).is_empty());
    assert!(merger.has_pending());

    merger.adopt(&second);
    assert_eq!(merger.active_run(), Some(&second));
    assert!(!merger.has_pending(), "the reorder window is dropped");
    assert!(!merger.has_terminal());
    assert!(!merger.is_finalized(), "a new accepted run reopens it");
    assert!(
        merger.push(text(&first, 1, "stray")).is_empty(),
        "the previous run can no longer merge"
    );
    assert_eq!(
        merger.push(started(&second, 0)).len(),
        1,
        "the next run starts at sequence 0"
    );
    assert_eq!(merger.gaps(), 0, "a discarded window is not a gap");
}

#[test]
fn flush_counts_missing_sequences_without_reordering() {
    let run = run_id("run-gap");
    let mut merger = EventMerger::new();
    merger.adopt(&run);
    assert_eq!(seqs(&merger.push(text(&run, 0, "head"))), vec![0]);
    assert!(
        merger.push(text(&run, 3, "tail")).is_empty(),
        "sequences 1 and 2 never arrived"
    );
    assert!(merger.has_pending());

    let flushed = merger.flush();
    assert_eq!(
        seqs(&flushed),
        vec![3],
        "only what arrived is emitted, in sequence order"
    );
    assert_eq!(merger.gaps(), 2, "each missing sequence is counted");
    assert!(!merger.has_pending());
    assert!(merger.flush().is_empty(), "an empty flush is a no-op");
    assert_eq!(merger.gaps(), 2, "an empty flush counts nothing");

    // The missing sequences arriving late are rejected, never reordered in.
    assert!(merger.push(text(&run, 1, "late")).is_empty());
    assert!(merger.push(text(&run, 2, "late")).is_empty());
    assert_eq!(merger.rejected(), 2);
    assert_eq!(merger.gaps(), 2, "rejection never rewrites the count");

    // A window whose head is contiguous counts only the real head gap.
    let mut contiguous = EventMerger::new();
    contiguous.adopt(&run);
    assert!(contiguous.push(text(&run, 5, "x")).is_empty());
    assert!(contiguous.push(text(&run, 6, "y")).is_empty());
    assert_eq!(seqs(&contiguous.flush()), vec![5, 6]);
    assert_eq!(contiguous.gaps(), 5, "sequences 0 through 4 never arrived");
    assert!(!contiguous.has_pending());
}

#[test]
fn saturated_presentation_window_counts_gaps_and_rejects_late_predecessors() {
    let run = run_id("run-saturated");
    let mut merger = EventMerger(OrderedEventConsumer::new(2));
    merger.adopt(&run);
    assert!(merger.push(text(&run, 1, "one")).is_empty());
    assert!(merger.push(text(&run, 2, "two")).is_empty());

    assert_eq!(seqs(&merger.push(finished(&run, 3))), vec![1, 2, 3]);
    assert_eq!(merger.gaps(), 1);
    assert!(merger.is_finalized());
    assert!(!merger.has_pending());
    assert!(merger.push(text(&run, 0, "late predecessor")).is_empty());
    assert_eq!(merger.rejected(), 1);
    assert_eq!(merger.gaps(), 1);
}

#[test]
fn reorder_window_holds_the_runtime_backlog_until_the_gap_arrives() {
    let run = run_id("run-window");
    let mut merger = EventMerger::new();
    merger.adopt(&run);

    for seq in 1..=MAX_REORDER_EVENTS as u64 {
        assert!(merger.push(text(&run, seq, "x")).is_empty());
        assert!(
            merger.pending_len() <= MAX_REORDER_EVENTS,
            "the reorder window is finite"
        );
    }
    assert_eq!(
        merger.pending_len(),
        MAX_REORDER_EVENTS,
        "a full window still holds every buffered event"
    );

    // A full reorder buffer is not evidence that the gap is lost: a
    // predecessor may still be queued on the other bounded channel.
    let emitted = seqs(&merger.push(text(&run, 0, "first")));
    assert_eq!(emitted.len(), MAX_REORDER_EVENTS + 1);
    assert_eq!(emitted.first(), Some(&0));
    assert_eq!(emitted.last(), Some(&(MAX_REORDER_EVENTS as u64)));
    assert!(
        emitted.windows(2).all(|pair| pair[0] < pair[1]),
        "emission stays strictly ordered when the gap is filled"
    );
    assert_eq!(merger.gaps(), 0);
    assert!(!merger.has_pending());
}

#[tokio::test]
async fn absorb_drains_preceding_text_before_the_terminal_outcome() {
    let run = run_id("run-absorb");
    let (data_tx, data_rx) = mpsc::channel(8);
    let (control_tx, control_rx) = mpsc::channel(8);
    let mut streams = EventStreams {
        data: data_rx,
        control: control_rx,
    };
    let mut front = Frontend::new(session());
    front.merger.adopt(&run);

    // The control channel delivers the outcome first; every earlier send is
    // still queued, and sequence 3 is dropped by the data channel.
    data_tx.try_send(started(&run, 0)).expect("capacity");
    data_tx.try_send(text(&run, 1, "alpha")).expect("capacity");
    data_tx.try_send(text(&run, 2, "omega")).expect("capacity");
    control_tx.try_send(finished(&run, 4)).expect("capacity");

    let outcome = streams.control.recv().await.expect("outcome queued");
    assert!(absorb(&mut front, outcome, &mut streams));

    assert!(front.merger.is_finalized());
    assert!(!front.merger.has_terminal(), "the pending outcome drained");
    assert!(!front.merger.has_pending());
    assert_eq!(front.merger.gaps(), 1, "only sequence 3 was missing");
    assert_eq!(front.state.last_seq(), Some(4));
    assert!(front.state.is_finished());
    assert_eq!(
        front.state_rejected, 0,
        "every drained event belonged to the adopted run"
    );

    // Same-item fragments may coalesce into one entry, so ordering is
    // asserted on the presented byte stream rather than per line.
    let transcript = front.state.transcript().join("\n");
    let at = |needle: &str| {
        transcript
            .find(needle)
            .unwrap_or_else(|| panic!("{needle} is presented"))
    };
    assert!(at("alpha") < at("omega"), "channel order is restored");
    assert!(
        at("omega") < at("finished: Completed"),
        "preceding text is applied before the final outcome"
    );
    assert!(
        transcript.contains("presentation gap: 1 event(s) missing"),
        "a dropped sequence is reported, not hidden"
    );

    // A finalized run never reopens on late traffic.
    let before = front.state.transcript().len();
    assert!(!absorb(&mut front, text(&run, 5, "late"), &mut streams));
    assert!(front.merger.is_finalized());
    assert_eq!(front.state.last_seq(), Some(4), "the run is not extended");
    assert_eq!(
        front.state.transcript().len() - before,
        2,
        "one notice entry records the rejection"
    );
    assert!(
        front
            .state
            .transcript()
            .iter()
            .any(|line| line.contains("1 old, duplicate, or post-terminal event(s) rejected")),
        "the rejection is surfaced explicitly"
    );
}

#[tokio::test]
async fn accepted_submit_adopts_the_run_and_takes_the_draft() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let mut front = Frontend::new(session());
    front.state.composer_type('h');
    front.state.composer_type('i');

    let first = front.next_request();
    assert_eq!(first.as_str(), "req-tui-1", "requests are per frontend");
    let command = submit_command(
        first,
        front.session.clone(),
        front.state.composer(),
        DEMO_PROFILE,
        false,
    )
    .expect("valid submit builds");
    let reply = runtime.handle(command).await;
    assert_eq!(reply.reply(), CommandReply::Accepted);
    assert!(settle_submit(&mut front, "hi", &reply, false));
    assert_eq!(front.merger.active_run(), reply.run());
    assert_eq!(user_line_count(&front), 1, "the accepted draft is recorded");

    let stashed = front.state.composer_take();
    assert_eq!(stashed, "hi", "the recorded draft is the cleared draft");

    // An `Accepted` reply carrying no run identity records the draft but
    // adopts nothing, so no event can be attributed to it.
    front.state.composer_type('?');
    let orphan = CommandResponse::new(front.next_request(), CommandReply::Accepted, None);
    assert!(settle_submit(&mut front, "?", &orphan, false));
    assert_eq!(
        front.merger.active_run(),
        reply.run(),
        "no run identity is invented"
    );
    assert_eq!(user_line_count(&front), 2);
    assert_eq!(front.state.composer(), "?", "the caller owns the clear");
}

#[tokio::test]
async fn busy_and_rejected_submits_preserve_the_draft() {
    let mut front = Frontend::new(session());
    front.state.composer_type('h');
    front.state.composer_type('i');
    let draft = front.state.composer().to_owned();
    let live = run_id("run-live");

    let busy = CommandResponse::new(front.next_request(), CommandReply::Busy, Some(live.clone()));
    assert!(!settle_submit(&mut front, &draft, &busy, false));
    assert_eq!(front.state.composer(), "hi", "Busy preserves the draft");
    assert!(
        front.merger.active_run().is_none(),
        "Busy adopts nothing, even with a run attached"
    );
    assert_eq!(user_line_count(&front), 0, "Busy records no submission");
    assert!(
        front
            .state
            .transcript()
            .iter()
            .any(|line| line.contains("submit not accepted (Busy); draft preserved")),
        "the refusal is reported with the preserved draft"
    );

    let rejected = CommandResponse::new(
        front.next_request(),
        CommandReply::Rejected,
        Some(live.clone()),
    );
    assert!(!settle_submit(&mut front, &draft, &rejected, false));
    assert_eq!(front.state.composer(), "hi", "a refusal preserves it too");
    assert!(front.merger.active_run().is_none());
    assert_eq!(user_line_count(&front), 0);
    assert_eq!(
        front.request_counter, 2,
        "each submit attempt has its own request identity"
    );

    // Retyping after a refusal keeps the same draft: only the accepted
    // reply records it, and clearing it stays the caller's job.
    front.state.composer_backspace();
    let retried = front.state.composer().to_owned();
    assert_eq!(retried, "h", "editing after a refusal stays local");
    assert!(!front.adopt_accepted(&busy), "a refusal is not retried");
    let accepted = CommandResponse::new(
        front.next_request(),
        CommandReply::Accepted,
        Some(live.clone()),
    );
    assert!(settle_submit(&mut front, &retried, &accepted, false));
    assert_eq!(front.merger.active_run(), Some(&live));
    assert_eq!(user_line_count(&front), 1, "recorded exactly once");
    assert_eq!(front.state.composer(), "h", "the draft is untouched");
    assert_eq!(front.state.composer_take(), "h");
}

#[tokio::test]
async fn blank_submit_never_reaches_the_runtime_and_quit_keys_exit() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let mut front = Frontend::new(session());
    for _ in 0..3 {
        front.state.composer_type(' ');
    }
    let enter = press(KeyCode::Enter);

    assert!(!handle_key(&mut front, &runtime, enter).await);
    assert_eq!(front.state.composer(), "   ", "a blank draft is untouched");
    assert_eq!(
        front.request_counter, 0,
        "no command is built for a blank draft"
    );
    assert!(front.merger.active_run().is_none());
    assert_eq!(user_line_count(&front), 0);

    // The vim `:q` sequence leaves the loop from the viewport.
    front.focus = Focus::Viewport;
    assert!(
        !handle_key(&mut front, &runtime, press(KeyCode::Char(':'))).await,
        "arming consumes the colon"
    );
    assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('q'))).await);
    assert!(handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);

    // `Ctrl+C` with a non-empty draft clears it first instead of
    // cancelling or quitting; the next press exits when idle.
    assert!(
        !handle_key(
            &mut front,
            &runtime,
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)
        )
        .await
    );
    assert_eq!(front.state.composer(), "", "the draft is cleared first");
    assert!(!front.state.can_cancel());
    assert!(
        handle_key(
            &mut front,
            &runtime,
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)
        )
        .await
    );
    assert_eq!(
        front.request_counter, 0,
        "neither quit path issues a runtime command"
    );
}

#[tokio::test]
async fn persistent_ticks_fire_while_one_channel_stays_permanently_ready() {
    let (data_tx, data_rx) = mpsc::channel(4);
    // Held open and never written, so the control channel stays a pending
    // (never closed, never ready) branch of the select.
    let (_control_tx, control_rx) = mpsc::channel::<RunEvent>(4);
    let run = run_id("run-pressure");
    let flood = tokio::spawn(async move {
        while data_tx.send(text(&run, 0, "flood")).await.is_ok() {
            // Keep the channel permanently ready.
        }
    });

    let mut interval = interval();
    let observed = tokio::time::timeout(Duration::from_secs(3), async move {
        let mut data = data_rx;
        let mut control = control_rx;
        let mut ticks = 0usize;
        let mut events = 0usize;
        // The control channel stays open and empty: only data is ever ready.
        while ticks < 3 {
            match next_loop_step(&mut interval, &mut data, &mut control).await {
                LoopStep::Tick => ticks += 1,
                LoopStep::Event(_) => events += 1,
                LoopStep::Closed => break,
            }
        }
        (ticks, events)
    })
    .await;
    flood.abort();

    let (ticks, events) = observed.expect("the tick deadline keeps arriving");
    assert_eq!(ticks, 3, "a ready channel never starves the tick");
    assert!(events > 0, "events are still applied between ticks");
}

#[tokio::test]
async fn key_batches_stop_at_their_bound_and_skip_non_press_kinds() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let mut front = Frontend::new(session());

    // A zero bound never polls the key source at all.
    let mut reads = 0;
    let batch = handle_key_batch(
        &mut front,
        &runtime,
        || {
            reads += 1;
            Ok(Some(Input::Key(press(KeyCode::F(1)))))
        },
        0,
    )
    .await
    .expect("key source never fails");
    assert_eq!(batch.handled, 0);
    assert!(!batch.quit);
    assert_eq!(reads, 0, "a zero bound reads nothing");

    // A burst longer than the bound stops reading and leaves the rest for
    // a later tick.
    let mut index = 0;
    let batch = handle_key_batch(
        &mut front,
        &runtime,
        || {
            index += 1;
            Ok(Some(Input::Key(press(KeyCode::F(1)))))
        },
        4,
    )
    .await
    .expect("key source never fails");
    assert_eq!(batch.handled, 4);
    assert!(!batch.quit);
    assert_eq!(index, 4, "the unread remainder stays queued");

    // Release and autorepeat consume a slot but produce no action.
    let kinds = [
        KeyEvent::new_with_kind(KeyCode::F(2), KeyModifiers::empty(), KeyEventKind::Release),
        KeyEvent::new_with_kind(KeyCode::F(2), KeyModifiers::empty(), KeyEventKind::Repeat),
        press(KeyCode::F(5)),
    ];
    let mut index = 0;
    let batch = handle_key_batch(
        &mut front,
        &runtime,
        || {
            let key = kinds.get(index).copied().map(Input::Key);
            index += 1;
            Ok(key)
        },
        3,
    )
    .await
    .expect("key source never fails");
    assert_eq!(index, 3, "the batch still stops at its bound");
    assert_eq!(batch.handled, 1, "only presses are handled");
    assert!(!batch.quit);

    // A quit ends the batch at once: the rest of the burst is unread.
    front.focus = Focus::Viewport;
    let burst = [
        press(KeyCode::Char(':')),
        press(KeyCode::Char('q')),
        press(KeyCode::Enter),
        press(KeyCode::F(1)),
    ];
    let mut index = 0;
    let batch = handle_key_batch(
        &mut front,
        &runtime,
        || {
            let key = burst.get(index).copied().map(Input::Key);
            index += 1;
            Ok(key)
        },
        8,
    )
    .await
    .expect("key source never fails");
    assert!(batch.quit, "the loop exits on the quit key");
    assert_eq!(batch.handled, 3);
    assert_eq!(index, 3, "no key after the quit is handled");

    // A failing key source surfaces as an error, never a silent empty batch.
    let failed = handle_key_batch(
        &mut front,
        &runtime,
        || Err(io::Error::other("key source failed")),
        4,
    )
    .await;
    let error = match failed {
        Ok(_) => panic!("a failing key source is never an empty batch"),
        Err(error) => error,
    };
    assert_eq!(error.to_string(), "key source failed");
}

#[tokio::test]
async fn quit_key_exits_the_batch_then_reconciles_the_live_run() {
    let (runtime, mut streams) = build_runtime().expect("demo wiring is valid");
    let mut front = Frontend::new(session());
    let submit = submit_command(
        front.next_request(),
        front.session.clone(),
        DEMO_INPUT,
        DEMO_PROFILE,
        false,
    )
    .expect("valid submit builds");
    let reply = runtime.handle(submit).await;
    assert!(settle_submit(&mut front, DEMO_INPUT, &reply, false));
    assert!(front.merger.active_run().is_some());

    // The user quits before any event has been merged.
    front.focus = Focus::Viewport;
    let quit_keys = [
        KeyEvent::new(KeyCode::Char(':'), KeyModifiers::empty()),
        KeyEvent::new(KeyCode::Char('q'), KeyModifiers::empty()),
        KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()),
    ];
    let mut index = 0;
    let batch = handle_key_batch(
        &mut front,
        &runtime,
        || {
            let key = quit_keys.get(index).copied().map(Input::Key);
            index += 1;
            Ok(key)
        },
        MAX_KEYS_PER_TICK,
    )
    .await
    .expect("key source never fails");
    assert!(batch.quit);
    assert_eq!(batch.handled, 3);
    assert!(
        !front.merger.is_finalized(),
        "quitting early leaves the run live"
    );

    let unresolved = reconcile_after_stop(&runtime, &mut streams, &mut front, "quit").await;
    assert!(!unresolved, "the bounded window reconciles the run");
    assert!(front.merger.is_finalized());
    assert!(front.state.is_finished());
    assert!(
        front
            .state
            .transcript()
            .iter()
            .any(|line| line.starts_with("quit: cancel reply")),
        "the reconcile records the cancel reply on the transcript"
    );
}

#[tokio::test]
async fn reconcile_is_skipped_for_a_finalized_or_absent_run() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");

    // A finalized run needs no cancellation, but its snapshot is checked.
    let done_run = run_id("run-done");
    let mut done = Frontend::new(session());
    done.merger.adopt(&done_run);
    assert_eq!(done.merger.push(started(&done_run, 0)).len(), 1);
    assert_eq!(done.merger.push(finished(&done_run, 1)).len(), 1);
    assert!(done.merger.is_finalized());
    let mut streams = closed_streams();
    assert!(
        !reconcile_after_stop(&runtime, &mut streams, &mut done, "quit").await,
        "an already finalized run needs no cancellation"
    );
    assert!(
        done.state
            .transcript()
            .iter()
            .any(|line| line.contains("completeness is unknown"))
    );
    assert!(
        !done
            .state
            .transcript()
            .iter()
            .any(|line| line.contains("cancel reply"))
    );
    assert!(done.merger.is_finalized());

    // No run was ever adopted and none is live in the state: nothing to
    // cancel, so the stop path reports no outstanding work.
    let mut idle = Frontend::new(session());
    assert!(idle.merger.active_run().is_none());
    assert!(idle.state.active_run().is_none());
    assert!(!idle.state.can_cancel());
    assert!(!reconcile_after_stop(&runtime, &mut streams, &mut idle, "quit").await);
    assert_eq!(
        idle.state.transcript().len(),
        0,
        "an idle session records nothing"
    );
}

#[tokio::test]
async fn reconcile_reports_unresolved_when_no_terminal_outcome_arrives() {
    let (runtime, mut streams) = build_runtime().expect("demo wiring is valid");

    // Closed channels stop the wait at once; the run is still live, so
    // unresolved work is reported instead of claimed clean.
    let (_run, mut front) = adopted_orphan();
    let mut closed = closed_streams();
    let started = Instant::now();
    assert!(
        reconcile_after_stop(&runtime, &mut closed, &mut front, "quit").await,
        "a run with no terminal outcome is reported, not hidden"
    );
    assert!(!front.merger.is_finalized());
    assert!(started.elapsed() < RECONCILE_TIMEOUT, "no window is wasted");
    assert!(
        front
            .state
            .transcript()
            .iter()
            .any(|line| line.starts_with("quit: cancel reply")),
        "the attempted cancellation is still recorded"
    );

    // Open but silent channels wait out the bound, then report unresolved.
    let (_run, mut stalled) = adopted_orphan();
    let started = Instant::now();
    assert!(
        reconcile_after_stop(&runtime, &mut streams, &mut stalled, "quit").await,
        "the reconcile never claims a rollback it did not observe"
    );
    let waited = started.elapsed();
    assert!(
        waited >= RECONCILE_TIMEOUT,
        "the cancellation window is bounded from below, got {waited:?}"
    );
    assert!(
        waited < RECONCILE_TIMEOUT * 4,
        "the window is a bound, not a hang, got {waited:?}"
    );
    assert!(!stalled.merger.is_finalized());
    assert!(!stalled.state.is_finished(), "no outcome is fabricated");
}
