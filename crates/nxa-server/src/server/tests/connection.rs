use super::*;

#[test]
fn configured_idle_expiry_preserves_streams_and_external_owners() {
    let (mut server, _runtime) = server_with_gated_config();
    server
        .set_server_settings(&ServerSettings {
            session_idle_seconds: 10,
            ..Default::default()
        })
        .unwrap();
    let token = server.create_session().unwrap();
    let session = server.session(&token).unwrap();
    let activity = *session.last_activity.lock().unwrap();
    drop(session);
    server.cleanup_idle_sessions_at(activity + Duration::from_secs(9));
    assert!(server.sessions.lock().unwrap().contains_key(&token));
    let session = Arc::clone(server.sessions.lock().unwrap().get(&token).unwrap());
    server.cleanup_idle_sessions_at(activity + Duration::from_secs(10));
    assert!(server.sessions.lock().unwrap().contains_key(&token));
    *session.streaming.lock().unwrap() = true;
    drop(session);
    server.cleanup_idle_sessions_at(activity + Duration::from_secs(10));
    assert!(server.sessions.lock().unwrap().contains_key(&token));
    *server
        .sessions
        .lock()
        .unwrap()
        .get(&token)
        .unwrap()
        .streaming
        .lock()
        .unwrap() = false;
    server.cleanup_idle_sessions_at(activity + Duration::from_secs(10));
    assert!(!server.sessions.lock().unwrap().contains_key(&token));
}
#[test]
fn delivery_keeps_failed_event_buffered_successors_and_terminal_for_reconnect() {
    let first = delivery_event(0, false, "first");
    let run = first.run().clone();
    let mut delivery = SseDelivery::new(&run);
    delivery.retain(first);
    let mut first_wire = Vec::new();
    delivery.write_ready(&mut first_wire).expect("first write");
    for seq in 1..=3 {
        delivery.retain(delivery_event(seq, false, "queued"));
    }
    delivery.terminal = Some(delivery_event(4, true, ""));
    let first_queued = delivery.ordering.peek_ready().expect("queued event");
    let first_queued_bytes = pending_event_bytes(first_queued);
    let frame_len = format!(
        "id: {}\ndata: {}\n\n",
        first_queued.seq(),
        crate::json::event_json(first_queued)
    )
    .len();
    let bytes = delivery.bytes;
    let mut broken = FailingWriter {
        remaining: frame_len + 7,
        fail_flush: false,
    };
    assert!(delivery.write_ready(&mut broken).is_err());
    assert_eq!(delivery.ordering.expected_sequence(), 2);
    assert_eq!(delivery.ordering.pending_len(), 2);
    assert_eq!(delivery.bytes, bytes - first_queued_bytes);
    assert!(delivery.terminal.is_some());

    let mut resumed = Vec::new();
    delivery.write_ready(&mut resumed).expect("reconnect");
    assert_eq!(written_sequences(&resumed), [2, 3, 4]);
    assert!(delivery.ordering.is_finalized());
    assert_eq!(delivery.bytes, 0);
    assert!(delivery.terminal.is_none());
    let mut again = Vec::new();
    delivery
        .write_ready(&mut again)
        .expect("already acknowledged");
    assert!(again.is_empty());
}
#[test]
fn delivery_does_not_acknowledge_a_failed_flush_or_terminal_write() {
    for fail_flush in [false, true] {
        let terminal = delivery_event(0, true, "");
        let mut delivery = SseDelivery::new(terminal.run());
        delivery.terminal = Some(terminal);
        let mut broken = FailingWriter {
            remaining: if fail_flush { usize::MAX } else { 0 },
            fail_flush,
        };
        assert!(delivery.write_ready(&mut broken).is_err());
        assert!(!delivery.ordering.is_finalized());
        assert_eq!(
            delivery
                .ordering
                .peek_ready()
                .expect("terminal retained")
                .seq(),
            0
        );
        let mut resumed = Vec::new();
        delivery.write_ready(&mut resumed).expect("retry terminal");
        assert_eq!(written_sequences(&resumed), [0]);
        assert!(delivery.ordering.is_finalized());
    }
}
#[test]
fn delivery_pressure_waits_for_the_other_fifo_instead_of_skipping() {
    let first = delivery_event(1, false, "queued");
    let mut delivery = SseDelivery::new(first.run());
    for seq in 1..=SSE_ORDERED_EVENT_BUFFER_CAPACITY as u64 {
        delivery.retain(delivery_event(seq, false, "queued"));
    }
    assert!(delivery.pressured());
    assert_eq!(delivery.missing_control(), Some(true));
    // RunStarted is on control; it still fits the predecessor reserve.
    let mut predecessor = delivery_event(0, false, "first");
    predecessor = nxa_core::RunEvent::new(
        predecessor.session().clone(),
        predecessor.run().clone(),
        0,
        nxa_core::EventPayload::RunStarted {
            request: RequestId::new("delivery-request").expect("valid"),
        },
    );
    delivery.retain(predecessor);
    let mut wire = Vec::new();
    delivery.write_ready(&mut wire).expect("filled predecessor");
    assert_eq!(
        written_sequences(&wire),
        (0..=SSE_ORDERED_EVENT_BUFFER_CAPACITY as u64).collect::<Vec<_>>()
    );
    assert_eq!(delivery.ordering.gaps(), 0);
    assert!(!delivery.pressured());
}
#[test]
fn delivery_byte_pressure_is_bounded_and_survives_a_broken_writer() {
    let text = "x".repeat(nxa_core::commands::MAX_TEXT_FRAGMENT_BYTES);
    let first = delivery_event(1, false, &text);
    let event_bytes = pending_event_bytes(&first);
    let mut delivery = SseDelivery::new(first.run());
    let mut seq = 1;
    while !delivery.pressured() {
        delivery.retain(delivery_event(seq, false, &text));
        seq += 1;
    }
    assert!(delivery.bytes < MAX_PENDING_BYTES + event_bytes);
    assert!(delivery.ordering.pending_len() < SSE_ORDERED_EVENT_BUFFER_CAPACITY);
    assert_eq!(delivery.missing_control(), Some(true));
    delivery.retain(delivery_event(0, false, "predecessor"));
    let mut broken = FailingWriter {
        remaining: 0,
        fail_flush: false,
    };
    assert!(delivery.write_ready(&mut broken).is_err());
    let mut wire = Vec::new();
    delivery
        .write_ready(&mut wire)
        .expect("resumes without pending-store transfer");
    assert_eq!(written_sequences(&wire), (0..seq).collect::<Vec<_>>());
    assert_eq!(delivery.bytes, 0);
}
#[test]
fn legacy_stream_rechecks_scoped_consumption_after_claiming_the_slot() {
    let (mut server, _executor) = server_with_gated_config();
    let token = server.create_session().expect("session");
    let session = server.session(&token).expect("registered session");
    let runtime = session.runtime.lock().expect("runtime");
    let reply = server.handle.block_on(
        runtime.submit(
            SubmitCommand::new(
                session.request_id(),
                session.session.clone(),
                "scoped race",
                WEB_PROFILE,
            )
            .expect("valid submit"),
        ),
    );
    let run = reply.run().expect("accepted run").clone();
    drop(runtime);
    let observed_session = Arc::clone(&session);
    let observed_run = run.clone();
    server.stream_before_attach = Some(Arc::new(move || {
        observed_session
            .scoped_observed
            .lock()
            .expect("scoped observed lockable")
            .push_back(observed_run.clone());
    }));
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("listener");
    let _client = TcpStream::connect(listener.local_addr().expect("address")).expect("connect");
    let (mut socket, _) = listener.accept().expect("accept");
    let response = server
        .stream_events(&session, run.as_str(), &mut socket)
        .expect("race refusal");
    assert_eq!(response.status, 409);
    assert!(String::from_utf8_lossy(&response.body).contains("consumed by a scoped observer"));
    let runtime = session.runtime.lock().expect("runtime");
    server
        .handle
        .block_on(runtime.cancel(nxa_core::CancelCommand {
            request: session.request_id(),
            run,
        }));
}
#[test]
fn stream_admission_never_evicts_suspended_delivery_states() {
    let (server, _executor) = server_with_gated_config();
    let token = server.create_session().expect("session");
    let session = server.session(&token).expect("registered session");
    let runtime = session.runtime.lock().expect("runtime");
    let reply = server.handle.block_on(
        runtime.submit(
            SubmitCommand::new(
                session.request_id(),
                session.session.clone(),
                "third stream",
                WEB_PROFILE,
            )
            .expect("valid submit"),
        ),
    );
    let run = reply.run().expect("accepted run").clone();
    drop(runtime);
    {
        let mut delivery = session.delivery.lock().expect("delivery");
        for id in ["suspended-first", "suspended-second"] {
            delivery.push(SseDelivery::new(&RunId::new(id).expect("valid")));
        }
    }
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("listener");
    let _client = TcpStream::connect(listener.local_addr().expect("address")).expect("connect");
    let (mut socket, _) = listener.accept().expect("accept");
    let response = server
        .stream_events(&session, run.as_str(), &mut socket)
        .expect("admission refusal");
    assert_eq!(response.status, 409);
    let delivery = session.delivery.lock().expect("delivery");
    assert_eq!(delivery.len(), MAX_RETAINED_STREAMS);
    assert_eq!(
        delivery[0].ordering.active_run().expect("run").as_str(),
        "suspended-first"
    );
    assert_eq!(
        delivery[1].ordering.active_run().expect("run").as_str(),
        "suspended-second"
    );
    drop(delivery);
    let runtime = session.runtime.lock().expect("runtime");
    server
        .handle
        .block_on(runtime.cancel(nxa_core::CancelCommand {
            request: session.request_id(),
            run,
        }));
}
#[test]
fn session_gates_refuse_before_publication_and_close_never_waits_for_a_reader() {
    use nxa_core::hooks::{HookFailure, HookPoint, HookRegistration};
    let (mut server, _runtime) = server_with_gated_config();
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let failed = |point| SessionHook {
        registration: HookRegistration::with_default_timeout("session-check", point, true).unwrap(),
        invoke: Arc::new(|_| Box::pin(async { Err(HookFailure::Disconnected) })),
    };
    server.set_session_lifecycle(Arc::new(
        SessionLifecycle::new(vec![failed(HookPoint::BeforeSessionCreate)], tx.clone()).unwrap(),
    ));
    assert!(server.create_session().is_err());
    assert!(server.sessions.lock().unwrap().is_empty());
    assert!(rx.try_recv().is_err());
    let lifecycle =
        Arc::new(SessionLifecycle::new(vec![failed(HookPoint::BeforeSessionRestore)], tx).unwrap());
    server.set_session_lifecycle(lifecycle.clone());
    let token = server.create_session().unwrap();
    let id = SessionId::new(&token).unwrap();
    assert!(lifecycle.check(&server.handle, &id, true).is_err());
    server.sessions.lock().unwrap().remove(&token).unwrap();
    assert_eq!(rx.try_recv().unwrap(), SessionNotice::Created(id));
    assert_eq!(lifecycle.lost_notices(), 1);
}
#[test]
fn closing_a_session_runs_the_close_review_detached() {
    use nxa_core::hooks::{HookOutcome, HookPoint, HookRegistration};

    let (mut server, _runtime) = server_with_gated_config();
    let (reports, received) = std::sync::mpsc::sync_channel(1);
    let hook = SessionHook {
        registration: HookRegistration::new("close", HookPoint::SessionClose, false, 5_000)
            .unwrap(),
        invoke: Arc::new(|_| {
            Box::pin(async {
                Ok(HookOutcome::Suggest {
                    text: "release session".into(),
                })
            })
        }),
    };
    server.set_session_lifecycle(Arc::new(
        SessionLifecycle::new(vec![hook], std::sync::mpsc::sync_channel(2).0)
            .unwrap()
            .with_reports(reports),
    ));
    let token = server.create_session().unwrap();
    let session = server.sessions.lock().unwrap().remove(&token).unwrap();
    let id = session.session.clone();
    drop(session);
    let (target, point, resolution) = received
        .recv_timeout(std::time::Duration::from_secs(2))
        .expect("close report");
    assert_eq!((target, point), (id, HookPoint::SessionClose));
    assert_eq!(resolution.suggestions[0].text(), "release session");
}
#[test]
fn pending_events_respect_the_count_budget_and_use_one_overflow_reserve() {
    let run = RunId::new("pending-cap").expect("valid run");
    let session = SessionId::new("pending-session").expect("valid session");
    let request = RequestId::new("pending-request").expect("valid request");
    let mut pending = PendingEvents::default();
    let mut peak_events = 0;
    let mut peak_bytes = 0;
    for seq in 0..MAX_PENDING_EVENTS as u64 {
        let event = nxa_core::RunEvent::new(
            session.clone(),
            run.clone(),
            seq,
            nxa_core::EventPayload::RunStarted {
                request: request.clone(),
            },
        );
        assert!(pending.push(event), "ordinary event {seq} fits");
        peak_events = peak_events.max(pending.events.len());
        peak_bytes = peak_bytes.max(pending.bytes);
    }
    let reserve = nxa_core::RunEvent::new(
        session,
        run.clone(),
        MAX_PENDING_EVENTS as u64,
        nxa_core::EventPayload::RunFinished(
            nxa_core::RunFinished::new(
                nxa_core::RunOutcome::Completed,
                nxa_core::PersistenceState::Ephemeral,
                None,
            )
            .expect("valid terminal"),
        ),
    );
    assert!(
        !pending.push(reserve),
        "reserve signals stream backpressure"
    );
    assert_eq!(pending.events.len(), MAX_PENDING_EVENTS);
    assert!(pending.overflow.is_some(), "received event is retained");
    assert!(
        pending
            .overflow
            .as_ref()
            .is_some_and(|(_, bytes)| *bytes <= MAX_PENDING_OVERFLOW_BYTES),
        "reserve event fits the declared byte ceiling"
    );
    assert!(
        !pending.can_receive_more(),
        "no more channel reads are permitted"
    );
    let reserve_bytes = pending.overflow.as_ref().unwrap().1;
    peak_events = peak_events.max(pending.events.len() + 1);
    peak_bytes = peak_bytes.max(pending.bytes + reserve_bytes);
    assert_eq!(peak_events, MAX_PENDING_EVENTS + 1);
    assert!(peak_bytes <= MAX_PENDING_BYTES + MAX_PENDING_OVERFLOW_BYTES);
    println!("pending_count_pressure_peak_events={peak_events} peak_bytes={peak_bytes}");

    let mut delivery = SseDelivery::new(&run);
    let mut wire = Vec::new();
    for expected in 0..=MAX_PENDING_EVENTS as u64 {
        let event = pending
            .pop_run(&run)
            .expect("every retained event survives");
        assert_eq!(event.seq(), expected);
        if event.is_terminal() {
            delivery.terminal = Some(event);
        } else {
            delivery.retain(event);
        }
        delivery.write_ready(&mut wire).expect("SSE writer drains");
        assert!(pending.events.len() + usize::from(pending.overflow.is_some()) <= peak_events);
        assert!(
            pending.bytes + pending.overflow.as_ref().map_or(0, |(_, bytes)| *bytes) <= peak_bytes
        );
    }
    assert_eq!(
        written_sequences(&wire),
        (0..=MAX_PENDING_EVENTS as u64).collect::<Vec<_>>()
    );
    assert!(delivery.ordering.is_finalized());
    assert_eq!(delivery.ordering.gaps(), 0);
    assert_eq!(delivery.bytes, 0);
    assert!(pending.pop_run(&run).is_none());
    assert_eq!(pending.bytes, 0);
    assert!(pending.can_receive_more());
}
#[test]
fn pending_event_bytes_respect_the_byte_budget_and_retain_the_overflow() {
    let run = RunId::new("pending-bytes").expect("valid run");
    let session = SessionId::new("pending-byte-session").expect("valid session");
    let turn = TurnId::new("pending-byte-turn").expect("valid turn");
    let text = "x".repeat(nxa_core::commands::MAX_TEXT_FRAGMENT_BYTES);
    let mut pending = PendingEvents::default();
    let mut overflowed = false;
    for seq in 0..MAX_PENDING_EVENTS as u64 {
        let payload = nxa_core::AssistantText::new(turn.clone(), "item", text.clone())
            .expect("maximum permitted fragment builds");
        let event = nxa_core::RunEvent::new(
            session.clone(),
            run.clone(),
            seq,
            nxa_core::EventPayload::AssistantTextDelta(payload),
        );
        if !pending.push(event) {
            overflowed = true;
            break;
        }
    }
    assert!(overflowed, "byte cap activates before the event-count cap");
    assert!(pending.bytes <= MAX_PENDING_BYTES);
    assert!(pending.overflow.is_some(), "overflow event remains owned");
    assert!(!pending.can_receive_more());
    let peak_events = pending.events.len() + 1;
    let peak_bytes = pending.bytes + pending.overflow.as_ref().unwrap().1;
    assert!(peak_events < MAX_PENDING_EVENTS);
    assert!(peak_bytes <= MAX_PENDING_BYTES + MAX_PENDING_OVERFLOW_BYTES);
    println!("pending_byte_pressure_peak_events={peak_events} peak_bytes={peak_bytes}");
    let mut delivery = SseDelivery::new(&run);
    let mut wire = Vec::new();
    for expected in 0..peak_events as u64 {
        let event = pending.pop_run(&run).expect("byte-pressure event retained");
        assert_eq!(event.seq(), expected);
        delivery.retain(event);
        delivery.write_ready(&mut wire).expect("SSE writer drains");
    }
    assert_eq!(
        written_sequences(&wire),
        (0..peak_events as u64).collect::<Vec<_>>()
    );
    assert_eq!(delivery.ordering.gaps(), 0);
    assert_eq!(delivery.bytes, 0);
    assert!(pending.pop_run(&run).is_none());
    assert_eq!(pending.bytes, 0);
    assert!(pending.can_receive_more());
}
