use super::*;

impl Server {
    /// Experimental scoped SSE event projection. Uses the same single
    /// subscriber slot as legacy SSE so two readers can never consume each
    /// other's runtime channel. Events are allowlisted through `Projection`
    /// and delivered only while the grant and live session ownership hold.
    pub(super) fn extension_events_route(
        self: &Arc<Self>,
        request: &Request,
        control: &Arc<nxa_extensions::control::ExtensionControl>,
        stream: &mut TcpStream,
    ) -> Option<Response> {
        if request.header("authorization").is_some() {
            return Some(extension_error(
                nxa_extensions::control::ControlError::Forbidden,
            ));
        }
        if request.path.contains('?') {
            return Some(error_response(400, "invalid extension request"));
        }
        let (Some(grant), Some(installation)) = (
            request.header("x-nxa-grant"),
            request.header("x-nxa-installation"),
        ) else {
            return Some(extension_error(
                nxa_extensions::control::ControlError::Unauthorized,
            ));
        };
        let Some((session, run)) = nxa_extensions::protocol::events_target(request.route_path())
        else {
            return Some(error_response(404, "unknown route"));
        };
        let scoped = match control.authorize_session(
            grant,
            installation,
            nxa_extensions::control::Operation::RunObserve,
            session,
        ) {
            Ok(scoped) => scoped,
            Err(error) => return Some(extension_error(error)),
        };
        let run = match RunId::new(run) {
            Ok(run) => run,
            Err(_) => return Some(error_response(400, "run id is invalid")),
        };
        let Some(entry) = self.session(session) else {
            return Some(extension_error(
                nxa_extensions::control::ControlError::Forbidden,
            ));
        };
        if !Self::extension_owned(&entry, grant)
            || !Self::extension_run_owned(&entry, &run, grant, installation, session)
        {
            return Some(extension_error(
                nxa_extensions::control::ControlError::Forbidden,
            ));
        }
        let admission = entry.inbox.lock().expect("inbox lockable");
        let admitted = admission.stream_pending(&run);
        let request_id = entry.request_id();
        let runtime = entry.runtime.lock().expect("runtime lockable");
        let (reply, _) = self
            .handle
            .block_on(runtime.get_snapshot(GetSnapshotCommand {
                request: request_id,
                run: run.clone(),
            }));
        if reply.reply() != CommandReply::Accepted
            && !admitted
            && !Self::has_retained_event(&entry, &run)
        {
            return Some(error_response(404, "unknown run"));
        }
        drop(runtime);
        if let Some(mode) = request.header("x-nxa-observation") {
            if mode != "independent-v1" {
                return Some(error_response(400, "unsupported observation mode"));
            }
            let authorized = || {
                scoped.recheck().is_ok()
                    && Self::extension_owned(&entry, grant)
                    && Self::extension_run_owned(&entry, &run, grant, installation, session)
                    && self
                        .session(session)
                        .is_some_and(|live| Arc::ptr_eq(&live, &entry))
            };
            drop(admission);
            if !authorized() {
                return Some(extension_error(
                    nxa_extensions::control::ControlError::Forbidden,
                ));
            }
            let projection = {
                let mut retained = entry.projections.lock().expect("projections lockable");
                let Some(index) = retained.iter().position(|(id, projection)| {
                    id == &run && projection.epoch == scoped.generation()
                }) else {
                    return Some(error_response(
                        409,
                        "projection unavailable; recover with snapshot",
                    ));
                };
                retained.remove(index).expect("matched projection").1
            };
            let lifecycle = if projection.lifecycle {
                match control.authorize_session(
                    grant,
                    installation,
                    nxa_extensions::control::Operation::RunLifecycle,
                    session,
                ) {
                    Ok(view) if view.generation() == projection.epoch => Some(view),
                    _ => {
                        return Some(extension_error(
                            nxa_extensions::control::ControlError::Forbidden,
                        ));
                    }
                }
            } else {
                None
            };
            let can_deliver =
                || authorized() && lifecycle.as_ref().is_none_or(|view| view.recheck().is_ok());
            if !can_deliver() || http::write_sse_headers(stream).is_err() {
                return None;
            }
            loop {
                let next = projection.next();
                if !can_deliver() {
                    break;
                }
                let (line, done) = match next {
                    PollOutcome::Next(event) => {
                        (format!("data: {}\n\n", event.to_json()), event.terminal)
                    }
                    PollOutcome::Empty => (": idle\n\n".to_owned(), false),
                    PollOutcome::Gap(_) | PollOutcome::Unknown => (
                        ": projection gap; reconnect with snapshot\n\n".to_owned(),
                        true,
                    ),
                };
                if stream.write_all(line.as_bytes()).is_err() || done {
                    break;
                }
            }
            return None;
        }
        {
            let mut streaming = entry.streaming.lock().expect("stream flag lockable");
            if *streaming {
                return Some(error_response(409, "event stream already attached"));
            }
            let pending = entry.pending.lock().expect("pending lockable");
            if pending.runnable_drain().is_some()
                || pending.deferred_drains.len() >= MAX_STREAM_RECORDS
                || (!pending.can_receive_more() && !pending.has_run(&run))
            {
                return Some(error_response(409, "event drain pending"));
            }
            *streaming = true;
        }
        let mut _subscriber = SubscriberGuard::new(&entry.streaming);
        drop(admission);
        if let Err(error) = scoped.recheck() {
            return Some(extension_error(error));
        }
        if !Self::extension_owned(&entry, grant)
            || !Self::extension_run_owned(&entry, &run, grant, installation, session)
        {
            return Some(extension_error(
                nxa_extensions::control::ControlError::Forbidden,
            ));
        }
        let legacy_retained = entry
            .delivery
            .lock()
            .expect("delivery lockable")
            .iter()
            .any(|state| state.ordering.active_run() == Some(&run));
        if legacy_retained {
            return Some(error_response(
                409,
                "legacy event stream state is retained for this run",
            ));
        }
        if entry
            .scoped_observed
            .lock()
            .expect("scoped observed lockable")
            .contains(&run)
        {
            return Some(error_response(
                409,
                "events for this run were already consumed",
            ));
        }
        if http::write_sse_headers(stream).is_err() {
            return None;
        }
        {
            let mut observed = entry
                .scoped_observed
                .lock()
                .expect("scoped observed lockable");
            let pending = entry.pending.lock().expect("pending lockable");
            while observed.len() >= MAX_STREAM_RECORDS {
                let index = observed
                    .iter()
                    .position(|id| !pending.deferred_drains.contains(id))
                    .expect("admission reserved a scoped observation slot");
                observed.remove(index);
            }
            observed.push_back(run.clone());
        }
        let epoch = scoped.generation();
        let mut ordered = OrderedEventConsumer::new(8);
        ordered.adopt(&run);
        let mut projection = Projection::new(epoch, session, run.as_str());
        let mut terminal_consumed = false;
        let mut delivered_terminal = false;
        {
            let mut data = entry.data.lock().expect("data channel lockable");
            let mut control = entry.control.lock().expect("control channel lockable");
            'stream: loop {
                if scoped.recheck().is_err()
                    || !Self::extension_owned(&entry, grant)
                    || !Self::extension_run_owned(&entry, &run, grant, installation, session)
                    || !self
                        .session(session)
                        .is_some_and(|current| Arc::ptr_eq(&current, &entry))
                {
                    let _ = write!(stream, ": access ended\n\n");
                    let _ = stream.flush();
                    break 'stream;
                }
                let pending_event = {
                    let mut pending = entry.pending.lock().expect("pending lockable");
                    pending.pop_run(&run)
                };
                let event = match pending_event {
                    Some(event) => event,
                    None => {
                        if !entry
                            .pending
                            .lock()
                            .expect("pending lockable")
                            .can_receive_more()
                        {
                            let _ = write!(
                                stream,
                                ": bounded event backlog; reconnect with snapshot\n\n"
                            );
                            let _ = stream.flush();
                            break 'stream;
                        }
                        let next = self.handle.block_on(async {
                            tokio::time::timeout(SSE_IDLE, async {
                                tokio::select! {
                                    event = data.recv() => event,
                                    event = control.recv() => event,
                                }
                            })
                            .await
                        });
                        match next {
                            Ok(Some(event)) => event,
                            Ok(None) => {
                                let _ = write!(stream, ": stream ended\n\n");
                                let _ = stream.flush();
                                break 'stream;
                            }
                            Err(_) => {
                                if scoped.recheck().is_err() {
                                    break 'stream;
                                }
                                if write!(stream, ": ping\n\n").is_err() || stream.flush().is_err()
                                {
                                    break 'stream;
                                }
                                continue;
                            }
                        }
                    }
                };
                if event.run() != &run {
                    let mut pending = entry.pending.lock().expect("pending lockable");
                    if !pending.push(event) {
                        let _ = write!(
                            stream,
                            ": bounded event backlog; reconnect with snapshot\n\n"
                        );
                        let _ = stream.flush();
                        break 'stream;
                    }
                    continue;
                }
                if event.is_terminal() {
                    terminal_consumed = true;
                    #[cfg(test)]
                    if let Some(gate) = &self.extension_after_terminal_consumed {
                        gate();
                    }
                }
                let ready = match ordered.push(event) {
                    Ok(ready) => ready,
                    Err(_) => {
                        let _ = write!(
                            stream,
                            ": bounded event reorder; reconnect with snapshot\n\n"
                        );
                        let _ = stream.flush();
                        break 'stream;
                    }
                };
                for event in ready {
                    match projection.project(epoch, &event) {
                        Ok(ProjectionOutcome::Filtered) | Ok(ProjectionOutcome::Duplicate) => {}
                        Ok(ProjectionOutcome::Emitted(projected)) => {
                            if scoped.recheck().is_err()
                                || !Self::extension_owned(&entry, grant)
                                || !Self::extension_run_owned(
                                    &entry,
                                    &run,
                                    grant,
                                    installation,
                                    session,
                                )
                            {
                                let _ = write!(stream, ": access ended\n\n");
                                let _ = stream.flush();
                                break 'stream;
                            }
                            if projected.terminal {
                                self.record_model_use(run.as_str());
                            }
                            let Ok(encoded) = serde_json::to_string(&projected.to_json()) else {
                                let _ = write!(stream, ": projection encoding failed\n\n");
                                let _ = stream.flush();
                                break 'stream;
                            };
                            if write!(stream, "data: {encoded}\n\n").is_err()
                                || stream.flush().is_err()
                            {
                                break 'stream;
                            }
                            if projected.terminal {
                                delivered_terminal = true;
                                break 'stream;
                            }
                        }
                        Err(_) => {
                            let _ = write!(stream, ": projection gap; reconnect with snapshot\n\n");
                            let _ = stream.flush();
                            break 'stream;
                        }
                    }
                }
            }
        }
        // Once the runtime terminal leaves the channel it cannot be replayed,
        // even if stream failover, revocation or write failure interrupts its
        // delivery. Mark the receipt done in both cases.
        if terminal_consumed || delivered_terminal {
            Self::mark_scoped_stream_done(&entry, &run);
        }
        if !terminal_consumed {
            if self.handoff_scoped_drain(&entry, run.clone(), &mut _subscriber) {
                return None;
            }
            // Thread creation failed: finish draining on this connection
            // before releasing the exclusive subscriber slot.
            self.drain_scoped_run(&entry, &run);
        }
        // Releasing the stream slot may allow a queued follow-up to start;
        // mirror the legacy event route's drain after any stream ends.
        drop(_subscriber);
        self.drain_ready_inbox(&entry);
        None
    }
}
