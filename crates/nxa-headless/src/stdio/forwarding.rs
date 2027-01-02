use super::*;

pub(super) async fn forward_event(
    data: &mpsc::Sender<WriterMsg>,
    active: &ActiveState,
    live: Option<&LiveRunProvider>,
    session: &SessionId,
    event: RunEvent,
) -> bool {
    let terminal = event.is_terminal();
    let run = event.run().clone();
    let frame = encode(&Frame::Event(event));
    if data.send(WriterMsg::Frame(frame)).await.is_err() {
        return false;
    }
    if terminal {
        active.finish(session, &run);
        if let Some(live) = live {
            live.release(&run);
        }
    }
    true
}
pub(super) fn spawn_forwarder(
    session: SessionId,
    mut streams: EventStreams,
    active: Arc<ActiveState>,
    data: mpsc::Sender<WriterMsg>,
    live: Option<Arc<LiveRunProvider>>,
) {
    tokio::spawn(async move {
        let live = live.as_deref();
        let mut control_open = true;
        let mut data_open = true;
        let mut consumer = OrderedEventConsumer::new(ORDERED_EVENT_BUFFER_CAPACITY);
        // At most one refused event is retained; the runtime's bounded
        // channels provide the remaining backpressure.
        let mut retry: Option<(bool, RunEvent)> = None;
        loop {
            while let Some(event) = consumer.peek_ready() {
                let event = event.clone();
                consumer.pop_ready();
                if !forward_event(&data, &active, live, &session, event).await {
                    return;
                }
            }
            if let Some((from_control, event)) = retry.take() {
                match consumer.enqueue(event) {
                    Ok(()) => continue,
                    Err(event) => retry = Some((from_control, *event)),
                }
            }
            if !control_open && !data_open {
                // The runtime is gone. Flush sorted retained events once so a
                // closing producer cannot strand a terminal behind a gap.
                for event in consumer.flush() {
                    if !forward_event(&data, &active, live, &session, event).await {
                        return;
                    }
                }
                if let Some((_, event)) = retry.take()
                    && consumer.enqueue(event).is_ok()
                {
                    for event in consumer.flush() {
                        if !forward_event(&data, &active, live, &session, event).await {
                            return;
                        }
                    }
                }
                return;
            }
            // Both runtime channels are FIFO. Only when read-ahead is full
            // can the missing predecessor be known to be on the other side.
            let pressured =
                retry.is_some() || consumer.pending_len() >= ORDERED_EVENT_BUFFER_CAPACITY;
            let missing_control = if pressured {
                let lowest_is_control = match (&retry, consumer.first_pending()) {
                    (Some((from_control, retry_event)), Some(pending)) => {
                        if retry_event.seq() < pending.seq() {
                            *from_control
                        } else {
                            is_control_payload(pending.payload())
                        }
                    }
                    (Some((from_control, _)), None) => *from_control,
                    (None, Some(pending)) => is_control_payload(pending.payload()),
                    (None, None) => false,
                };
                Some(!lowest_is_control)
            } else {
                None
            };
            let next = tokio::select! {
                biased;
                event = streams.control.recv(), if control_open && missing_control != Some(false) => (true, event),
                event = streams.data.recv(), if data_open && missing_control != Some(true) => (false, event),
                else => {
                    // The only permitted side is closed. Release retained
                    // events and re-evaluate without the reservation.
                    if let Some((_, event)) = retry.take() {
                        let _ = consumer.enqueue(event);
                    }
                    for event in consumer.flush() {
                        if !forward_event(&data, &active, live, &session, event).await {
                            return;
                        }
                    }
                    continue;
                }
            };
            let (from_control, event) = match next {
                (true, None) => {
                    control_open = false;
                    continue;
                }
                (false, None) => {
                    data_open = false;
                    continue;
                }
                (from_control, Some(event)) => (from_control, event),
            };
            if consumer.active_run() != Some(event.run()) {
                // A run cannot overlap its predecessor, so flush any retained
                // predecessor events before adopting the next run.
                for event in consumer.flush() {
                    if !forward_event(&data, &active, live, &session, event).await {
                        return;
                    }
                }
                consumer.adopt(event.run());
            }
            if let Err(event) = consumer.enqueue(event) {
                retry = Some((from_control, *event));
            }
        }
    });
}
