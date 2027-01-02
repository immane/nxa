use super::*;

#[tokio::test]
async fn input_poll_is_independent_of_maintenance_tick() {
    let (_data_tx, mut data) = mpsc::channel(1);
    let (_control_tx, mut control) = mpsc::channel(1);
    let mut maintenance = tokio::time::interval_at(tokio::time::Instant::now() + TICK, TICK);
    let mut input = tokio::time::interval(INPUT_POLL);
    let mut input_ready = InputReady::default();
    assert!(
        next_interactive_step(
            &mut maintenance,
            &mut input,
            &mut data,
            &mut control,
            &mut input_ready
        )
        .await
        .unwrap()
        .is_none()
    );
    assert!(INPUT_POLL < TICK);
}

#[tokio::test]
async fn maintenance_tick_does_not_wait_for_input_poll() {
    let mut input_ready = InputReady::default();
    let (_data_tx, mut data) = mpsc::channel(1);
    let (_control_tx, mut control) = mpsc::channel(1);
    let mut maintenance = tokio::time::interval(TICK);
    let mut input = tokio::time::interval_at(
        tokio::time::Instant::now() + Duration::from_secs(60),
        INPUT_POLL,
    );
    assert!(matches!(
        tokio::time::timeout(
            Duration::from_secs(1),
            next_interactive_step(
                &mut maintenance,
                &mut input,
                &mut data,
                &mut control,
                &mut input_ready
            )
        )
        .await,
        Ok(Ok(Some(LoopStep::Tick)))
    ));
}

#[test]
fn initial_frame_is_immediate_and_later_frames_are_coalesced() {
    let now = Instant::now();
    let mut gate = RefreshGate::new(Duration::from_millis(33));
    let mut frames = 0;
    gate.request();
    draw_pending(&mut gate, now, || {
        frames += 1;
        Ok(())
    })
    .unwrap();
    assert_eq!(frames, 1);
    gate.request();
    draw_pending(&mut gate, now + Duration::from_millis(5), || {
        frames += 1;
        Ok(())
    })
    .unwrap();
    assert_eq!(frames, 1);
    draw_pending(&mut gate, now + Duration::from_millis(33), || {
        frames += 1;
        Ok(())
    })
    .unwrap();
    assert_eq!(frames, 2);
}

#[test]
fn failed_frame_remains_pending() {
    let now = Instant::now();
    let mut gate = RefreshGate::new(TICK);
    gate.request();
    assert!(draw_pending(&mut gate, now, || Err(io::Error::other("draw failed"))).is_err());
    assert!(gate.ready(now));
}

#[test]
fn input_frame_is_immediate_and_restarts_the_streaming_budget() {
    let now = Instant::now();
    let interval = Duration::from_millis(33);
    let mut gate = RefreshGate::new(interval);
    let mut frames = 0;
    gate.request();
    draw_pending(&mut gate, now, || {
        frames += 1;
        Ok(())
    })
    .unwrap();

    let input_at = now + INPUT_POLL;
    gate.request();
    assert!(!gate.ready(input_at), "stream updates remain coalesced");
    gate.request_input();
    gate.request();
    draw_pending(&mut gate, input_at, || {
        frames += 1;
        Ok(())
    })
    .unwrap();
    assert_eq!(frames, 2);
    assert!(
        !gate.ready(input_at),
        "input never leaves a duplicate frame"
    );

    gate.request();
    assert!(!gate.ready(now + interval));
    assert!(gate.ready(input_at + interval));
}

#[test]
fn terminal_feedback_does_not_wait_for_the_preceding_input_frame() {
    let start = Instant::now();
    let mut gate = RefreshGate::new(Duration::from_millis(33));
    gate.request_input();
    draw_pending(&mut gate, start, || Ok(())).unwrap();
    let terminal_at = start + Duration::from_millis(1);
    gate.request_terminal();
    gate.request();
    assert!(
        draw_pending(&mut gate, terminal_at, || Err(io::Error::other(
            "draw failed"
        )))
        .is_err()
    );
    assert!(
        gate.ready(terminal_at),
        "failed terminal frames remain urgent"
    );
    let mut frames = 0;
    draw_pending(&mut gate, terminal_at, || {
        frames += 1;
        Ok(())
    })
    .unwrap();
    draw_pending(&mut gate, terminal_at, || {
        frames += 1;
        Ok(())
    })
    .unwrap();
    assert_eq!(frames, 1, "terminal outcomes draw once");
    gate.request();
    assert!(!gate.ready(terminal_at + Duration::from_millis(32)));
    assert!(gate.ready(terminal_at + Duration::from_millis(33)));
}

#[test]
fn sustained_input_and_output_do_not_duplicate_frames() {
    let start = Instant::now();
    let mut gate = RefreshGate::new(Duration::from_millis(33));
    let mut frames = Vec::new();
    // Model one stream update per millisecond and a processed input batch
    // at each poll. This checks frame coalescing, not scheduler timing.
    for ms in 0..=1000 {
        gate.request();
        if ms % INPUT_POLL.as_millis() as u64 == 0 {
            gate.request_input();
        }
        let now = start + Duration::from_millis(ms);
        draw_pending(&mut gate, now, || {
            frames.push(ms);
            Ok(())
        })
        .unwrap();
        assert!(!gate.ready(now));
    }
    assert_eq!(frames, (0..=1000).step_by(20).collect::<Vec<_>>());

    // Once input stops, pending streaming updates resume the normal budget.
    gate.request();
    assert!(!gate.ready(start + Duration::from_millis(1032)));
    assert!(gate.ready(start + Duration::from_millis(1033)));
}

#[test]
fn failed_input_frame_remains_immediate_until_drawn() {
    let now = Instant::now();
    let mut gate = RefreshGate::new(TICK);
    gate.mark_drawn(now);
    gate.request_input();
    let input_at = now + INPUT_POLL;
    assert!(draw_pending(&mut gate, input_at, || Err(io::Error::other("draw failed"))).is_err());
    assert!(gate.ready(input_at));
    draw_pending(&mut gate, input_at, || Ok(())).unwrap();
    assert!(!gate.ready(input_at));
    gate.request();
    assert!(!gate.ready(input_at + INPUT_POLL));
}
