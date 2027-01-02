use super::*;

#[test]
fn closing_during_finalization_retires_in_flight_and_queued_control_events() {
    let mut limits = Limits::m0_test();
    limits.event_control_capacity = 1;
    let bed = make_bed(limits, true, Vec::new(), None, None);
    let run = run_id("close-during-finalization");
    let rt = test_rt();
    rt.block_on(async {
        install(&bed, active_for(&run)).await;
        let filler = RunEvent::new(session_id(), run.clone(), 0, usage_payload());
        bed.shared
            .control_tx
            .try_reserve()
            .expect("single channel slot accepts filler")
            .send(filler);

        let inflight = RunEvent::new(session_id(), run.clone(), 1, usage_payload());
        bed.shared
            .outbox
            .lock()
            .expect("outbox is readable")
            .push_back(inflight.clone());
        bed.shared.outbox_events.store(1, Ordering::SeqCst);
        bed.shared
            .outbox_bytes
            .store(control_event_bytes(&inflight), Ordering::SeqCst);

        let flusher = tokio::spawn(flush_control(bed.shared.clone()));
        tokio::time::timeout(FLUSH_WAIT, async {
            while !bed
                .shared
                .outbox
                .lock()
                .expect("outbox is readable")
                .is_empty()
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("flusher took ownership of the in-flight event");

        bed.runtime
            .finish_run(&run, RunOutcome::Completed, None)
            .await;
        assert_eq!(bed.shared.outbox_events.load(Ordering::SeqCst), 2);
        drop(bed.control);
        tokio::time::timeout(FLUSH_WAIT, flusher)
            .await
            .expect("flusher observes closure")
            .expect("flusher task completes");

        assert!(
            bed.shared
                .outbox
                .lock()
                .expect("outbox readable")
                .is_empty()
        );
        assert_eq!(bed.shared.outbox_events.load(Ordering::SeqCst), 0);
        assert_eq!(bed.shared.outbox_bytes.load(Ordering::SeqCst), 0);
        let state = bed.shared.state.lock().await;
        let finished = state.last.as_ref().expect("logical terminal is retained");
        assert!(!finished.terminal_delivered);
        assert!(
            finished.truncated,
            "undeliverable control data is observable"
        );
    });
}
