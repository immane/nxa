use super::*;
use crossterm::event::{KeyCode, KeyModifiers};
use nxa_core::{AssistantText, PersistenceState, RunFinished, RunOutcome, TurnId};

fn session() -> SessionId {
    SessionId::new("sess-test").expect("valid")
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
            request: request("req-test"),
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

fn interval() -> tokio::time::Interval {
    let mut interval = tokio::time::interval_at(tokio::time::Instant::now() + TICK, TICK);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    interval
}

#[tokio::test]
async fn shutdown_cancels_each_slot_before_waiting_for_events() {
    let mut slots = Vec::new();
    for index in 0..2 {
        let (runtime, streams) = build_runtime().unwrap();
        let run = run_id(&format!("orphan-{index}"));
        let mut front = Frontend::new(session());
        front.merger.adopt(&run);
        match stop_cancel_command(&mut front).unwrap() {
            nxa_core::Command::Cancel(command) => assert_eq!(command.run, run),
            _ => panic!("expected cancellation"),
        }
        slots.push(SessionSlot {
            label: format!("s{index}"),
            backend: runtime,
            streams,
            front,
        });
    }
    let unknown = tokio::time::timeout(
        RECONCILE_TIMEOUT * 2,
        cancel_slots_before_reconcile(&mut slots),
    )
    .await
    .expect("cancellation phase does not wait for terminal events");
    assert_eq!(unknown, vec![false, false]);
    for slot in slots {
        assert!(
            slot.front
                .state
                .transcript()
                .iter()
                .any(|line| line.contains("exit: cancel reply"))
        );
        assert!(!slot.front.merger.is_finalized());
    }
}

#[test]
fn closed_stream_reports_run_completeness() {
    let mut front = Frontend::new(session());
    let (result, warning) = closed_stream_outcome(&front);
    assert!(result.is_ok());
    assert!(warning.is_none());

    let run = run_id("run-close-outcome");
    front.merger.adopt(&run);
    let (result, warning) = closed_stream_outcome(&front);
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("completeness is unknown")
    );
    assert!(warning.is_none());

    let events = front.merger.push(started(&run, 0));
    front.apply_events(events);
    let events = front.merger.push(finished(&run, 1));
    front.apply_events(events);
    let (result, warning) = closed_stream_outcome(&front);
    assert!(result.is_ok());
    assert!(warning.unwrap().contains("completeness is unknown"));

    front.checked_run = Some(run);
    front.snapshot_completeness = SnapshotCompleteness::Clean;
    let (result, warning) = closed_stream_outcome(&front);
    assert!(result.is_ok());
    assert!(warning.is_none());
    front.snapshot_completeness = SnapshotCompleteness::Truncated;
    assert!(
        closed_stream_outcome(&front)
            .1
            .unwrap()
            .contains("truncated")
    );
}

#[test]
fn exit_and_headless_report_unpresented_or_unchecked_runs() {
    let run = run_id("run-exit");
    let mut front = Frontend::new(session());
    assert!(exit_warning(&front).is_none());
    front.merger.adopt(&run);
    assert!(exit_warning(&front).unwrap().contains("unknown"));
    let events = front.merger.push(started(&run, 0));
    front.apply_events(events);
    let events = front.merger.push(finished(&run, 1));
    front.apply_events(events);
    ensure_headless_completeness(&mut front);
    assert!(
        front
            .state
            .transcript()
            .iter()
            .any(|line| line.contains("completeness is unknown"))
    );
    front.checked_run = Some(run.clone());
    front.snapshot_completeness = SnapshotCompleteness::Truncated;
    assert!(exit_warning(&front).unwrap().contains("truncated"));
    // A drawn frame does not prove the notice was visible in the viewport.
    front.incomplete_run_seen = true;
    front.snapshot_completeness = SnapshotCompleteness::Clean;
    assert!(exit_warning(&front).unwrap().contains("run transcripts"));
    front.close_warning = Some("closed warning");
    assert_eq!(exit_warning(&front), Some("closed warning"));
}

#[test]
fn presentation_gap_remains_visible_at_exit_after_a_later_clean_run() {
    let first = run_id("run-gap");
    let second = run_id("run-clean");
    let mut front = Frontend::new(session());
    front.merger.adopt(&first);
    let events = front.merger.push(started(&first, 0));
    front.apply_events(events);
    let events = front.merger.push(finished(&first, 2));
    front.apply_events(events);
    let events = front.merger.flush();
    front.apply_events(events);
    front.report_merger();
    assert!(front.incomplete_run_seen);

    front.merger.adopt(&second);
    let events = front.merger.push(started(&second, 0));
    front.apply_events(events);
    let events = front.merger.push(finished(&second, 1));
    front.apply_events(events);
    front.checked_run = Some(second);
    front.snapshot_completeness = SnapshotCompleteness::Clean;
    assert!(exit_warning(&front).unwrap().contains("run transcripts"));
}

#[tokio::test]
async fn finalized_snapshot_reports_real_queue_saturation_once() {
    use nxa_core::{FinishReason, TurnFinished, Usage, UsageFinality};
    let mut limits = Limits::m0_test();
    limits.event_data_capacity = 1;
    let mut script = (0..20)
        .map(|index| ProviderEvent::TextDelta {
            item_key: format!("item-{index}"),
            text: "x".into(),
        })
        .collect::<Vec<_>>();
    script.push(ProviderEvent::TurnFinished(TurnFinished::new(
        FinishReason::Stop,
        Usage::new(None, None, UsageFinality::Final),
        None,
    )));
    let config = RuntimeConfig {
        limits,
        policy: Policy::m0_test(),
        has_approval_handler: true,
    };
    let (runtime, mut streams) =
        Runtime::try_new(config, Arc::new(FakeProvider::new(vec![script])), vec![]).unwrap();
    let runtime = BackendSession::from_runtime(runtime);
    let mut front = Frontend::new(session());
    let command = submit_command(
        front.next_request(),
        front.session.clone(),
        "task",
        DEMO_PROFILE,
        false,
    )
    .unwrap();
    let reply = runtime.handle(command).await;
    assert!(front.adopt_accepted(&reply));
    let terminal = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let event = streams.control.recv().await.unwrap();
            if event.is_terminal() {
                break event;
            }
            absorb(&mut front, event, &mut streams);
        }
    })
    .await
    .unwrap();
    absorb(&mut front, terminal, &mut streams);
    assert!(front.merger.is_finalized());
    assert!(front.check_finalized(&runtime).await);
    assert!(
        front
            .state
            .transcript()
            .iter()
            .any(|line| line.contains("runtime content was truncated"))
    );
    assert!(!front.check_finalized(&runtime).await);
}

#[tokio::test]
async fn real_control_outbox_exhaustion_shows_limit_and_truncation() {
    use nxa_core::{CallCandidate, FinishReason, TurnFinished, Usage, UsageFinality};
    let mut limits = Limits::m0_test();
    limits.event_control_capacity = 4;
    let mut script = (0..8)
        .map(|index| {
            ProviderEvent::ToolCallReady(
                CallCandidate::new(
                    format!("item-{index}"),
                    format!("prov-ref-{index}"),
                    "host_read",
                    r#"{"path":"src"}"#,
                )
                .unwrap(),
            )
        })
        .collect::<Vec<_>>();
    script.push(ProviderEvent::TurnFinished(TurnFinished::new(
        FinishReason::ToolCalls,
        Usage::new(None, None, UsageFinality::Final),
        None,
    )));
    let config = RuntimeConfig {
        limits,
        policy: Policy::m0_test(),
        has_approval_handler: true,
    };
    let tools = vec![ToolRegistration::read(Arc::new(FakeTool::oversized(
        "host_read",
        4 * Limits::M0_TEST_TOOL_OUTPUT_BYTES,
    )))];
    let (runtime, mut streams) =
        Runtime::try_new(config, Arc::new(FakeProvider::new(vec![script])), tools).unwrap();
    let runtime = BackendSession::from_runtime(runtime);
    let mut front = Frontend::new(session());
    let command = submit_command(
        front.next_request(),
        front.session.clone(),
        "task",
        DEMO_PROFILE,
        false,
    )
    .unwrap();
    let reply = runtime.handle(command).await;
    assert!(front.adopt_accepted(&reply));
    let run = reply.run().unwrap().clone();
    // The frontend is paused (e.g. a background slot) until the run ends.
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let (_, snapshot) = runtime
                .get_snapshot(GetSnapshotCommand {
                    request: front.next_request(),
                    run: run.clone(),
                })
                .await;
            if snapshot.is_some_and(|s| s.lifecycle() != RunLifecycle::Active) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let event = streams.control.recv().await.unwrap();
            if absorb(&mut front, event, &mut streams) {
                break;
            }
        }
    })
    .await
    .unwrap();
    assert!(front.merger.is_finalized());
    assert!(front.check_finalized(&runtime).await);
    let transcript = front.state.transcript().join("\n");
    assert!(transcript.contains("LimitReached"), "{transcript}");
    assert!(transcript.contains("runtime content was truncated"));
    assert!(exit_warning(&front).unwrap().contains("truncated"));
}

#[tokio::test]
async fn multiline_paste_and_shift_enter_are_draft_edits_only() {
    let (backend, _streams) = build_runtime().unwrap();
    let mut front = Frontend::new(session());
    front.focus = Focus::Composer;
    let mut input = [
        Input::Paste("first\r\nsecond\rthird\n/quit\n".into()),
        Input::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT)),
        Input::Paste("文字\tend\u{1b}\u{202e}".into()),
    ]
    .into_iter();
    let batch = handle_key_batch(&mut front, &backend, || Ok(input.next()), 8)
        .await
        .unwrap();
    assert!(!batch.quit);
    assert!(front.merger.active_run().is_none());
    assert_eq!(
        front.state.composer(),
        "first\nsecond\nthird\n/quit\n\n文字    end"
    );
    front.state.caret_left();
    front.paste("a\nb");
    assert!(front.state.composer().ends_with("ena\nbd"));
    let before = front.state.composer().to_owned();
    front.paste(&"x".repeat(nxa_core::commands::MAX_INPUT_BYTES));
    assert_eq!(front.state.composer(), before);
}

#[tokio::test]
async fn queue_waits_for_reconciliation_and_keeps_new_draft() {
    let (backend, _streams) = build_runtime().unwrap();
    let mut front = Frontend::new(session());
    front.focus = Focus::Composer;
    let run = run_id("previous");
    front.merger.adopt(&run);
    let events = front.merger.push(started(&run, 0));
    front.apply_events(events);
    for (modifier, text) in [
        (KeyModifiers::SUPER, "first"),
        (KeyModifiers::CONTROL, "second"),
    ] {
        front.paste(text);
        handle_key(
            &mut front,
            &backend,
            KeyEvent::new(KeyCode::Enter, modifier),
        )
        .await;
        assert_eq!(front.state.composer(), "");
    }
    assert_eq!(front.state.queued_prompts, 2);
    front.paste("unsent");
    let events = front.merger.push(finished(&run, 1));
    front.apply_events(events);
    assert!(!front.drain_prompt(&backend).await);
    front.checked_run = Some(run);
    front.snapshot_completeness = SnapshotCompleteness::Unknown;
    front.finish_prompts();
    assert!(!front.drain_prompt(&backend).await);
    front.queue_command("resume");
    assert!(front.drain_prompt(&backend).await);
    assert_eq!(front.state.queued_prompts, 1);
    assert_eq!(front.state.composer(), "unsent");
    assert!(!front.drain_prompt(&backend).await);
    front.queue_command("");
    let (_, body) = front.state.local_document().unwrap();
    assert!(body.contains("second") && !body.contains("first"));
    front.queue_command("clear");
    assert_eq!(front.state.queued_prompts, 0);
}

#[tokio::test]
async fn submit_preserves_draft_until_finalized_snapshot_checked() {
    let (runtime, _) = build_runtime().unwrap();
    let mut front = Frontend::new(session());
    let run = run_id("run-unknown");
    front.merger.adopt(&run);
    for c in "next task".chars() {
        front.state.composer_type(c);
    }
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    handle_key(&mut front, &runtime, enter).await;
    assert_eq!(front.state.composer(), "next task");
    let events = front.merger.push(started(&run, 0));
    front.apply_events(events);
    let events = front.merger.push(finished(&run, 1));
    front.apply_events(events);
    handle_key(&mut front, &runtime, enter).await;
    assert_eq!(front.state.composer(), "next task");
    assert!(front.check_finalized(&runtime).await);
    assert!(
        front
            .state
            .transcript()
            .iter()
            .any(|line| line.contains("completeness is unknown"))
    );
    assert!(!front.check_finalized(&runtime).await);
    handle_key(&mut front, &runtime, enter).await;
    assert_eq!(front.state.composer(), "");
}

#[tokio::test]
async fn clean_finalized_snapshot_has_no_completeness_warning() {
    use nxa_core::{FinishReason, TurnFinished, Usage, UsageFinality};
    let provider = FakeProvider::new(vec![vec![ProviderEvent::TurnFinished(TurnFinished::new(
        FinishReason::Stop,
        Usage::new(None, None, UsageFinality::Final),
        None,
    ))]]);
    let config = RuntimeConfig {
        limits: Limits::m0_test(),
        policy: Policy::m0_test(),
        has_approval_handler: true,
    };
    let (runtime, mut streams) = Runtime::try_new(config, Arc::new(provider), vec![]).unwrap();
    let runtime = BackendSession::from_runtime(runtime);
    let mut front = Frontend::new(session());
    let command = submit_command(
        front.next_request(),
        front.session.clone(),
        "task",
        DEMO_PROFILE,
        false,
    )
    .unwrap();
    let reply = runtime.handle(command).await;
    assert!(front.adopt_accepted(&reply));
    let event = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let event = streams.control.recv().await.unwrap();
            if event.is_terminal() {
                break event;
            }
            absorb(&mut front, event, &mut streams);
        }
    })
    .await
    .unwrap();
    absorb(&mut front, event, &mut streams);
    let mut mismatch = Frontend::new(session());
    let run = front.merger.active_run().unwrap().clone();
    mismatch.merger.adopt(&run);
    let events = mismatch.merger.push(started(&run, 0));
    mismatch.apply_events(events);
    let event = RunEvent::new(
        session(),
        run.clone(),
        1,
        EventPayload::RunFinished(
            RunFinished::new(RunOutcome::Cancelled, PersistenceState::Ephemeral, None).unwrap(),
        ),
    );
    let events = mismatch.merger.push(event);
    mismatch.apply_events(events);
    assert!(mismatch.check_finalized(&runtime).await);
    assert_eq!(
        mismatch.snapshot_completeness,
        SnapshotCompleteness::Unknown
    );
    assert!(front.check_finalized(&runtime).await);
    assert!(
        !front
            .state
            .transcript()
            .iter()
            .any(|line| line.contains("runtime content"))
    );
}

#[test]
fn merger_yields_cross_channel_order_and_rejects_old_and_duplicate() {
    let run = run_id("run-1");
    let mut merger = EventMerger::new();
    merger.adopt(&run);
    // Cross-channel arrival order is arbitrary: terminal first, then a
    // buffered duplicate, a middle fragment, and the opening events.
    let arrivals = vec![
        finished(&run, 3),
        finished(&run, 3),
        text(&run, 2, " second"),
        started(&run, 0),
        text(&run, 1, "first"),
    ];
    let mut emitted = Vec::new();
    for event in arrivals {
        emitted.extend(merger.push(event));
    }
    let seqs: Vec<u64> = emitted.iter().map(|event| event.seq()).collect();
    assert_eq!(seqs, vec![0, 1, 2, 3], "contiguous cross-channel order");
    assert!(merger.is_finalized());
    assert_eq!(merger.gaps(), 0);

    // Older runs, duplicates, and post-terminal events never reopen it.
    assert!(merger.push(text(&run_id("run-0"), 0, "old")).is_empty());
    assert!(merger.push(text(&run, 2, "dup")).is_empty());
    assert!(merger.push(text(&run, 4, "late")).is_empty());
    assert_eq!(
        merger.rejected(),
        4,
        "buffered duplicate, old run, duplicate, and post-final"
    );
    assert_eq!(
        merger.push(finished(&run, 5)).len(),
        0,
        "terminal cannot repeat"
    );
}

#[test]
fn force_flush_counts_gaps_without_reordering() {
    let run = run_id("run-2");
    let mut merger = EventMerger::new();
    merger.adopt(&run);
    assert_eq!(merger.push(text(&run, 0, "a")).len(), 1);
    assert!(
        merger.push(text(&run, 2, "c")).is_empty(),
        "seq 1 missing: held in the finite buffer"
    );
    assert!(merger.has_pending());
    let flushed = merger.flush();
    let seqs: Vec<u64> = flushed.iter().map(|event| event.seq()).collect();
    assert_eq!(seqs, vec![2]);
    assert_eq!(merger.gaps(), 1);
    // The missing sequence arriving late is rejected, never reordered in.
    assert!(merger.push(text(&run, 1, "b")).is_empty());
    assert_eq!(merger.rejected(), 1);
}

#[test]
fn reorder_buffer_holds_a_full_runtime_backlog_without_skipping_gaps() {
    let run = run_id("run-3");
    let mut merger = EventMerger::new();
    merger.adopt(&run);
    let mut emitted = Vec::new();
    for seq in 1..=MAX_REORDER_EVENTS as u64 {
        emitted.extend(merger.push(text(&run, seq, "x")));
    }
    assert_eq!(merger.pending_len(), MAX_REORDER_EVENTS);
    emitted.extend(merger.push(text(&run, 0, "first")));
    assert_eq!(merger.gaps(), 0, "a delayed predecessor is not a gap");
    let seqs: Vec<u64> = emitted.iter().map(|event| event.seq()).collect();
    assert_eq!(seqs.len(), MAX_REORDER_EVENTS + 1);
    assert_eq!(seqs.first(), Some(&0));
    assert!(
        seqs.windows(2).all(|pair| pair[0] < pair[1]),
        "emission order is strictly increasing"
    );
    let flushed = merger.flush();
    let mut all = seqs;
    all.extend(flushed.iter().map(|event| event.seq()));
    assert!(all.windows(2).all(|pair| pair[0] < pair[1]));
}

#[tokio::test]
async fn terminal_drains_preceding_text_before_final_outcome() {
    let run = run_id("run-4");
    let (data_tx, data_rx) = mpsc::channel(8);
    let (control_tx, control_rx) = mpsc::channel(8);
    let mut streams = EventStreams {
        data: data_rx,
        control: control_rx,
    };
    let mut front = Frontend::new(session());
    front.merger.adopt(&run);
    // The preceding sends are still queued when the terminal is received.
    data_tx.try_send(started(&run, 0)).expect("capacity");
    data_tx
        .try_send(text(&run, 1, "before terminal"))
        .expect("capacity");
    control_tx.try_send(finished(&run, 2)).expect("capacity");

    let terminal_event = streams.control.recv().await.expect("terminal queued");
    assert!(absorb(&mut front, terminal_event, &mut streams));
    assert!(front.merger.is_finalized());
    assert_eq!(front.state.last_seq(), Some(2));

    let transcript = front.state.transcript().join("\n");
    let before = transcript
        .find("before terminal")
        .expect("preceding text presented");
    let finish = transcript
        .find("finished: Completed")
        .expect("terminal outcome presented");
    assert!(
        before < finish,
        "preceding text is applied before the final outcome"
    );

    // A finalized run never reopens on late traffic.
    assert!(front.merger.push(text(&run, 3, "late")).is_empty());
    assert!(front.state.is_finished());
    assert_eq!(front.state.last_seq(), Some(2));
}

#[tokio::test]
async fn persistent_interval_ticks_under_continuously_ready_events() {
    let (data_tx, data_rx) = mpsc::channel(4);
    let (control_tx, control_rx) = mpsc::channel(4);
    let data_task = tokio::spawn(async move {
        loop {
            if data_tx
                .send(started(&run_id("synthetic"), 0))
                .await
                .is_err()
            {
                break;
            }
        }
    });
    let control_task = tokio::spawn(async move {
        loop {
            if control_tx
                .send(started(&run_id("synthetic"), 0))
                .await
                .is_err()
            {
                break;
            }
        }
    });
    let mut interval = interval();
    let observed = tokio::time::timeout(Duration::from_secs(2), async move {
        let mut data = data_rx;
        let mut control = control_rx;
        loop {
            if matches!(
                next_loop_step(&mut interval, &mut data, &mut control).await,
                LoopStep::Tick
            ) {
                return true;
            }
        }
    })
    .await;
    data_task.abort();
    control_task.abort();
    assert_eq!(
        observed,
        Ok(true),
        "a persistent interval must not be starved by ready events"
    );
}

#[tokio::test]
async fn key_batches_are_bounded_and_stop_on_quit() {
    let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
    let mut front = Frontend::new(session());
    let keys: Vec<KeyEvent> = (0..100)
        .map(|_| KeyEvent::new(KeyCode::F(1), KeyModifiers::empty()))
        .collect();
    let mut index = 0;
    let batch = handle_key_batch(
        &mut front,
        &runtime,
        || {
            if index >= keys.len() {
                return Ok(None);
            }
            let key = keys[index];
            index += 1;
            Ok(Some(Input::Key(key)))
        },
        MAX_KEYS_PER_TICK,
    )
    .await
    .expect("key source never fails");
    assert_eq!(batch.handled, MAX_KEYS_PER_TICK);
    assert!(!batch.quit);
    assert_eq!(index, MAX_KEYS_PER_TICK, "the batch stops at the bound");

    // The vim `:q` sequence ends the batch at once.
    front.focus = Focus::Viewport;
    let quit_keys = [
        KeyEvent::new(KeyCode::Char(':'), KeyModifiers::empty()),
        KeyEvent::new(KeyCode::Char('q'), KeyModifiers::empty()),
        KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()),
        KeyEvent::new(KeyCode::F(1), KeyModifiers::empty()),
    ];
    let mut index = 0;
    let batch = handle_key_batch(
        &mut front,
        &runtime,
        || {
            if index >= quit_keys.len() {
                return Ok(None);
            }
            let key = quit_keys[index];
            index += 1;
            Ok(Some(Input::Key(key)))
        },
        MAX_KEYS_PER_TICK,
    )
    .await
    .expect("key source never fails");
    assert!(batch.quit);
    assert_eq!(batch.handled, 3);
}

#[tokio::test]
async fn closed_channels_surface_as_closed_step() {
    let (data_tx, mut data_rx) = mpsc::channel::<RunEvent>(1);
    let (control_tx, mut control_rx) = mpsc::channel::<RunEvent>(1);
    drop(data_tx);
    drop(control_tx);
    let mut interval = interval();
    let step = next_loop_step(&mut interval, &mut data_rx, &mut control_rx).await;
    assert!(matches!(step, LoopStep::Closed));
}

#[tokio::test]
async fn closed_data_waits_for_delayed_control_terminal_and_permit() {
    let (data_tx, mut data) = mpsc::channel(1);
    let (control_tx, mut control) = mpsc::channel(1);
    let permit = control_tx.reserve().await.expect("capacity");
    drop(data_tx);
    control.close();
    let mut interval = interval();
    let mut pending = Box::pin(next_loop_step(&mut interval, &mut data, &mut control));
    let is_pending = std::future::poll_fn(|cx| {
        std::task::Poll::Ready(std::future::Future::poll(pending.as_mut(), cx).is_pending())
    })
    .await;
    assert!(is_pending, "outstanding permits must keep the channel open");
    drop(pending);
    let run = run_id("permit-terminal");
    permit.send(finished(&run, 0));
    assert!(matches!(
        next_loop_step(&mut interval, &mut data, &mut control).await,
        LoopStep::Event(_)
    ));
    assert!(matches!(
        next_loop_step(&mut interval, &mut data, &mut control).await,
        LoopStep::Closed
    ));
}

#[tokio::test]
async fn both_channels_make_progress_with_competing_traffic() {
    for terminal_on_data in [true, false] {
        let (data_tx, mut data) = mpsc::channel(32);
        let (control_tx, mut control) = mpsc::channel(32);
        let run = run_id("fair-channels");
        let (terminal_tx, busy_tx) = if terminal_on_data {
            (&data_tx, &control_tx)
        } else {
            (&control_tx, &data_tx)
        };
        terminal_tx.try_send(finished(&run, 0)).expect("capacity");
        for seq in 1..=16 {
            busy_tx.try_send(text(&run, seq, "busy")).expect("capacity");
        }
        let mut interval = interval();
        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                match next_loop_step(&mut interval, &mut data, &mut control).await {
                    LoopStep::Event(event)
                        if matches!(event.payload(), EventPayload::RunFinished(_)) =>
                    {
                        break;
                    }
                    LoopStep::Closed => panic!("terminal lost"),
                    _ => {}
                }
            }
        })
        .await
        .expect("terminal is not starved");
    }
}

#[test]
fn busy_submit_keeps_draft_and_accepted_adopts_run() {
    let mut front = Frontend::new(session());
    front.state.composer_type('h');
    front.state.composer_type('i');
    let busy = CommandResponse::new(
        request("req-busy"),
        CommandReply::Busy,
        Some(run_id("run-1")),
    );
    assert!(!settle_submit(&mut front, "hi", &busy, false));
    assert_eq!(front.state.composer(), "hi", "Busy preserves the draft");
    assert!(front.merger.active_run().is_none(), "Busy adopts nothing");
    assert!(
        front
            .state
            .transcript()
            .iter()
            .all(|line| !line.starts_with("[User]")),
        "Busy records no submission"
    );

    let accepted = CommandResponse::new(
        request("req-ok"),
        CommandReply::Accepted,
        Some(run_id("run-2")),
    );
    assert!(settle_submit(&mut front, "hi", &accepted, false));
    assert_eq!(front.merger.active_run(), Some(&run_id("run-2")));
    assert!(
        front
            .state
            .transcript()
            .iter()
            .any(|line| line.starts_with("[User]")),
        "Accepted records the draft"
    );
}

#[tokio::test]
async fn quit_while_approval_awaits_reconciles() {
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

    let mut interval = interval();
    let deadline = Instant::now() + Duration::from_secs(5);
    while front.live_approval.is_none() && Instant::now() < deadline {
        match next_loop_step(&mut interval, &mut streams.data, &mut streams.control).await {
            LoopStep::Closed => break,
            LoopStep::Event(event) => {
                let pushed = front.merger.push(*event);
                front.apply_events(pushed);
            }
            LoopStep::Tick => {}
        }
    }
    assert!(
        front.live_approval.is_some(),
        "the scripted mutation reaches an approval"
    );

    let unresolved = reconcile_after_stop(&runtime, &mut streams, &mut front, "quit").await;
    assert!(
        !unresolved,
        "cancellation reconciles while an approval awaits"
    );
    assert!(front.merger.is_finalized());
}

#[tokio::test]
async fn quit_path_cancels_and_reconciles_within_the_bound() {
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
    let unresolved = reconcile_after_stop(&runtime, &mut streams, &mut front, "quit").await;
    assert!(
        !unresolved,
        "cancellation reconciles while the run awaits approval"
    );
    assert!(front.merger.is_finalized());
    assert!(front.state.is_finished());
}
