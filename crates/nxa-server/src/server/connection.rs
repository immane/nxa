use super::*;

impl Server {
    /// Serves one connection to completion, then returns for the caller to
    /// close the stream (except SSE, which closes its own stream at the
    /// terminal event).
    pub fn handle_connection(self: &Arc<Self>, mut stream: TcpStream) {
        let started = Instant::now();
        let _ = stream.set_write_timeout(Some(http::WRITE_TIMEOUT));
        let port = stream
            .local_addr()
            .map(|address| address.port())
            .unwrap_or(0);
        let (request, response) = match http::read_request(&mut stream) {
            Ok(request) => {
                if request.route_path().starts_with("/extensions/v1/")
                    && let Some(adapter) = self.extension_control.as_ref()
                {
                    #[cfg(unix)]
                    if self.peer_target.is_some() {
                        return write_logged_response(
                            &mut stream,
                            Some(&request),
                            &error_response(404, "unknown route"),
                            started,
                        );
                    }
                    let response = if auth::authorize(&request, port, None, false).is_ok() {
                        adapter.route(self, &request, &mut stream)
                    } else {
                        Some(error_response(403, "host or origin is not allowed"))
                    };
                    if let Some(response) = response {
                        write_logged_response(&mut stream, Some(&request), &response, started);
                    }
                    return;
                }
                #[cfg(not(feature = "web"))]
                if request.method == "GET" && crate::web::requested_ui_path(request.route_path()) {
                    let response =
                        error_response(503, "web interface is unavailable in this build");
                    write_logged_response(&mut stream, Some(&request), &response, started);
                    return;
                }
                let health = request.method == "GET" && request.route_path() == "/health";
                let desktop_login =
                    request.method == "POST" && request.route_path() == "/desktop-login";
                let public = health
                    || desktop_login
                    || (request.method == "GET"
                        && crate::web::asset(request.route_path()).is_some());
                let required = !public
                    && (self.auth_token.is_some()
                        || !matches!(self.tools_mode, ToolsMode::Disabled)
                        || !self.host_tools.is_empty()
                        || !self.host_providers.is_empty()
                        || !self
                            .config
                            .lock()
                            .expect("config lockable")
                            .providers()
                            .is_empty());
                let token = if public {
                    None
                } else {
                    self.auth_token.as_ref()
                };
                let response = match auth::authorize(&request, port, token, required) {
                    Ok(()) => self.route(&request, &mut stream),
                    Err(auth::AccessError::Unauthorized) => {
                        Some(error_response(401, "bearer authentication required"))
                    }
                    Err(auth::AccessError::Forbidden) => {
                        Some(error_response(403, "host or origin is not allowed"))
                    }
                    Err(auth::AccessError::NotReady) => Some(error_response(
                        503,
                        "server authentication is not configured",
                    )),
                };
                (Some(request), response)
            }
            Err(error) => (None, Some(error_response(error.status, error.message))),
        };
        if let Some(response) = response {
            write_logged_response(&mut stream, request.as_ref(), &response, started);
        }
    }
    pub(super) fn write_backpressure_comment(stream: &mut TcpStream) {
        let _ =
            stream.write_all(b": bounded event backlog; reconnect after draining pending runs\n\n");
        let _ = stream.flush();
    }
}

impl Server {
    /// Streams this run's events as SSE until its terminal event, then
    /// closes. Only events owned by the requested run are forwarded; one
    /// subscriber per session at a time.
    pub(super) fn stream_events(
        &self,
        session: &Arc<Session>,
        run: &str,
        stream: &mut TcpStream,
    ) -> Option<Response> {
        let run = match RunId::new(run) {
            Ok(run) => run,
            Err(_) => return Some(error_response(400, "run id is invalid")),
        };
        if session
            .scoped_observed
            .lock()
            .expect("scoped observed lockable")
            .contains(&run)
        {
            return Some(error_response(
                409,
                "events for this run were consumed by a scoped observer",
            ));
        }
        let admission = session.inbox.lock().expect("inbox lockable");
        let admitted_with_inbox = admission.stream_pending(&run);
        // Refuse unknown/evicted run ids before claiming the subscriber or
        // touching shared event receivers. Only active and most-recent runs
        // remain observable in Runtime's existing snapshot contract.
        let request = GetSnapshotCommand {
            request: session.request_id(),
            run: run.clone(),
        };
        let runtime = session.runtime.lock().expect("runtime lockable");
        let (reply, _) = self.handle.block_on(runtime.get_snapshot(request));
        if reply.reply() != CommandReply::Accepted
            && !admitted_with_inbox
            && !Self::has_retained_event(session, &run)
        {
            return Some(error_response(404, "unknown run"));
        }
        drop(runtime);
        #[cfg(test)]
        if let Some(barrier) = &self.stream_before_attach {
            barrier();
        }
        {
            let mut streaming = session.streaming.lock().expect("stream flag lockable");
            if *streaming {
                return Some(error_response(409, "event stream already attached"));
            }
            *streaming = true;
        }
        let _subscriber = SubscriberGuard::new(&session.streaming);
        if session
            .scoped_observed
            .lock()
            .expect("scoped observed lockable")
            .contains(&run)
        {
            return Some(error_response(
                409,
                "events for this run were consumed by a scoped observer",
            ));
        }
        drop(admission);
        let mut deliveries = session.delivery.lock().expect("delivery lockable");
        let index = match deliveries
            .iter()
            .position(|state| state.ordering.active_run() == Some(&run))
        {
            Some(index) => index,
            None => {
                if deliveries.len() == MAX_RETAINED_STREAMS {
                    if let Some(index) = deliveries
                        .iter()
                        .position(|state| state.ordering.is_finalized())
                    {
                        deliveries.remove(index);
                    } else {
                        return Some(error_response(409, "resume retained event streams first"));
                    }
                }
                deliveries.push(SseDelivery::new(&run));
                deliveries.len() - 1
            }
        };
        let delivery = &mut deliveries[index];
        if http::write_sse_headers(stream).is_err() {
            logging::event(
                "sse.attach_failed",
                format_args!("session={} run={}", session.session.as_str(), run.as_str()),
            );
            return None;
        }
        logging::event(
            "sse.attached",
            format_args!("session={} run={}", session.session.as_str(), run.as_str()),
        );
        let mut data = session.data.lock().expect("data channel lockable");
        let mut control = session.control.lock().expect("control channel lockable");
        let reason = loop {
            if delivery.write_ready(stream).is_err() {
                break "write_failed";
            }
            if delivery.ordering.is_finalized() {
                break "terminal_sent";
            }
            let pending_event = {
                let mut pending = session.pending.lock().expect("pending lockable");
                let expected = delivery.ordering.expected_sequence();
                let has_predecessor = pending
                    .events
                    .iter()
                    .chain(pending.overflow.iter().map(|(event, _)| event))
                    .any(|event| event.run() == &run && event.seq() <= expected);
                if !delivery.pressured() || has_predecessor {
                    pending.pop_run(&run)
                } else {
                    None
                }
            };
            let event = match pending_event {
                Some(event) => event,
                None => {
                    let pending = session.pending.lock().expect("pending lockable");
                    if !pending.can_receive_more()
                        || pending
                            .overflow
                            .as_ref()
                            .is_some_and(|(event, _)| event.run() != &run)
                    {
                        Self::write_backpressure_comment(stream);
                        break "backpressure";
                    }
                    drop(pending);
                    let missing_control = delivery.missing_control();
                    let next = self.handle.block_on(async {
                        tokio::time::timeout(SSE_IDLE, async {
                            tokio::select! {
                                event = data.recv(), if missing_control != Some(true) => event.map(StreamSide::Data),
                                event = control.recv(), if missing_control != Some(false) => event.map(StreamSide::Control),
                            }
                        })
                        .await
                    });
                    match next {
                        Ok(Some(StreamSide::Data(event)))
                        | Ok(Some(StreamSide::Control(event))) => event,
                        Ok(None) => break "channel_closed",
                        Err(_) => {
                            if write!(stream, ": ping\n\n").is_err() || stream.flush().is_err() {
                                break "write_failed";
                            }
                            continue;
                        }
                    }
                }
            };
            if event.run() != &run {
                // Another run's event: stash it for its own waiter
                // instead of dropping it.
                let can_continue = session
                    .pending
                    .lock()
                    .expect("pending lockable")
                    .push(event);
                if !can_continue {
                    Self::write_backpressure_comment(stream);
                    break "backpressure";
                }
                continue;
            }
            let terminal = event.is_terminal();
            // Usage is recorded before the terminal frame is published, not
            // after. A client that reads the terminal event is entitled to
            // observe the recorded usage and the persisted file immediately
            // afterwards; saving afterwards would leave a window in which
            // the run looks finished but its usage is not yet durable.
            if terminal {
                self.record_model_use(run.as_str());
                delivery.terminal = Some(event);
            } else {
                delivery.retain(event);
            }
        };
        let delivered = delivery.ordering.is_finalized();
        drop(control);
        drop(data);
        drop(deliveries);
        logging::event(
            "sse.closed",
            format_args!(
                "session={} run={} reason={reason} terminal_sent={delivered}",
                session.session.as_str(),
                run.as_str(),
            ),
        );
        if delivered {
            session
                .inbox
                .lock()
                .expect("inbox lockable")
                .stream_done(&run);
        }
        None
    }
    pub(super) fn has_retained_event(session: &Session, run: &RunId) -> bool {
        session.delivery.try_lock().ok().is_some_and(|delivery| {
            delivery
                .iter()
                .any(|state| state.ordering.active_run() == Some(run))
        }) || session
            .pending
            .lock()
            .expect("pending lockable")
            .has_run(run)
    }
}

pub(super) fn pending_event_bytes(event: &nxa_core::RunEvent) -> usize {
    serde_json::to_vec(&json::event_json(event))
        .map_or(usize::MAX, |bytes| bytes.len().saturating_add(16))
}
pub(super) fn try_acquire_watcher(watchers: &AtomicUsize) -> bool {
    let mut count = watchers.load(Ordering::Acquire);
    loop {
        if count >= MAX_COMPLETION_WATCHERS {
            return false;
        }
        match watchers.compare_exchange_weak(count, count + 1, Ordering::AcqRel, Ordering::Acquire)
        {
            Ok(_) => return true,
            Err(observed) => count = observed,
        }
    }
}
